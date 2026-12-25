//! Closed-world temporary records through `local` events (engine-switch S8).
//!
//! An event subscriber's keyword-less `var Record` parameter is the record the
//! RAISER passed: its temp state is `ParameterDependent`, and every consumer
//! that reads the subscriber on its own (d44/d45 read subscribers' cones)
//! counts its writes as physical. When the publisher is a `local` procedure,
//! the language fixes who can raise it: only routines of the publisher's own
//! object. If every such raise is resolved and passes a `temporary` record for
//! that parameter, each subscriber's same-named parameter (AL binds subscriber
//! parameters by NAME) is temporary whenever this event runs it. Not asked: whether
//! another event or a direct call runs the subscriber too. Continia Core's
//! `OnRequestAppFeatureInformation` is this shape: one raise, a
//! `TempAppFeature` buffer.
//!
//! The proof is a model fact, so it is written into the model: the
//! subscriber's parameter record variable, its record operations, and the call
//! bindings and receivers that read it become `Known(true)`. Every rule below
//! that cannot be checked fails the proof and leaves the parameter as it was
//! (the firing direction):
//!   1. the publisher is an `event-publisher` with `local` access, and no
//!      routine of its object is `parse_incomplete`;
//!   2. no call site in its object that could name it is unresolved or holds an `#if`, and no raise is
//!      missing: the object lost no code, and no caller is left out of a cross-app model (ENG-1091);
//!   3. it is raised at least once, and every raise binds the parameter to a
//!      `Known(true)` source.
//!
//! ENG-1026: a raise may also pass its own `var` parameter declared `temporary`. That proves nothing,
//! so the state stays; the subscriber's parameter counts as declared `temporary` instead. A raise from
//! a body that `#if` splits proves neither.

use al_syntax::IdentifierFoldExt;
use std::collections::{HashMap, HashSet};

use crate::fxhash::{FxHashMap, FxHashSet};

use super::workspace::{Model, ModelRoutine};
use crate::program::body::features::{PCallee, PTempState};

fn unq(s: &str) -> &str {
    s.trim().trim_matches('"')
}

/// The ONE event-parameter name match (#107 Design 1): AL binds publisher and
/// subscriber parameters by NAME, ASCII case-insensitively, quotes and
/// surrounding whitespace ignored. Both directions of the mapping call this.
pub(crate) fn event_param_names_match(a: &str, b: &str) -> bool {
    unq(a).eq_fold_identifier(unq(b))
}

fn is_pd(ts: &PTempState, j: u32) -> bool {
    ts.kind == "parameter-dependent" && ts.parameter_index == Some(j)
}

fn is_known_temp(ts: Option<&PTempState>) -> bool {
    crate::program::body::features::temp_state_suppresses(ts)
}

fn known_temp() -> PTempState {
    crate::program::body::scope::ts_known(true)
}

/// Every row index of each object id, in row order: the `complete(p)` index
/// (context-server design §6.8 L8).
fn rows_by_object(routines: &[ModelRoutine]) -> FxHashMap<&str, Vec<usize>> {
    let mut by_object: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    for (i, r) in routines.iter().enumerate() {
        by_object.entry(r.object_id.as_str()).or_default().push(i);
    }
    by_object
}

/// Prove and write the temporary subscriber parameters (see the module docs). `callers_left_out`: the
/// ids of `Demand::callers_left_out`.
pub fn prove_event_param_temps(resolved: &mut Model, callers_left_out: &HashSet<String>) {
    let (calls, events) = (resolved.calls.clone(), resolved.events.clone());
    // Row, parameter, and whether it is proven (else only declared).
    let rewrites: Vec<(usize, u32, bool)> = {
        let routines = &resolved.workspace.routines;
        // #17 (#160 step 11b §4.6): the publisher is read through its LAST row
        // (class P); each raise at its own row (`CallEdge.from_ix`); a proof
        // rewrites EVERY row of a subscriber id.
        let rows = super::projection::RowsOfId::build(routines);
        let index: HashMap<&str, usize> =
            super::projection::last_per_id_borrowed(&rows, (0..routines.len()).map(Some).collect());
        // Resolved per `(row, site)`: the rows of a collided id share site ids, so
        // one row's resolved site must not vouch for another row's.
        // FxHash (TLS-66): `complete` asks this for every call site of an object.
        // Sized up front: at most one entry per edge (a filtered `collect`
        // cannot know, so it grew and rehashed).
        // ENG-835: at assembly, before any cut: every raise is read.
        let all = calls
            .all_edges()
            .expect("event parameter temps are proved before the cross-app cut");
        let mut resolved_sites: FxHashSet<(usize, &str)> =
            FxHashSet::with_capacity_and_hasher(all.len(), Default::default());
        // ENG-691: a builtin's platform-event edge (keyed by the builtin's call site) and a
        // test's handler edge resolve no call site to its callee and raise nothing by name.
        let by_call = |e: &&crate::program::model::calls::CallEdge| {
            !matches!(
                e.dispatch_kind,
                crate::program::model::taxonomy::DispatchKind::PlatformEvent
                    | crate::program::model::taxonomy::DispatchKind::TestHandler
            )
        };
        resolved_sites.extend(
            all.iter()
                .filter(by_call)
                .filter(|e| e.to.is_some())
                .map(|e| (e.from_ix.get(), e.callsite_id.as_str())),
        );
        let mut raises: FxHashMap<&str, Vec<(usize, &str)>> = FxHashMap::default();
        for e in all.iter().filter(by_call) {
            if let Some(to) = &e.to {
                raises
                    .entry(to.as_str())
                    .or_default()
                    .push((e.from_ix.get(), e.callsite_id.as_str()));
            }
        }
        let routine = |id: &str| index.get(id).map(|&i| &routines[i]);
        // The rows of each object, in row order (context-server design §6.8 L8):
        // `complete(p)` reads only the rows of `p`'s object, so it scans those
        // instead of every row of the model per publisher. The predicate is
        // pure, so the visiting order cannot change the answer.
        let by_object = rows_by_object(routines);
        let complete = |p: &ModelRoutine| {
            if callers_left_out.contains(&p.id) || events.graph.lost_code.may_call(p) {
                return false;
            }
            by_object
                .get(p.object_id.as_str())
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|&qi| (qi, &routines[qi]))
                .all(|(qi, q)| {
                    !q.parse_incomplete
                        && q.call_sites.iter().all(|cs| {
                            let mut varying = cs.varying_names().iter();
                            if varying.any(|n| unq(n).eq_fold_identifier(unq(&p.name))) {
                                return false;
                            }
                            resolved_sites.contains(&(qi, cs.id.as_str()))
                                || match &cs.callee {
                                    PCallee::Bare { name } => {
                                        !unq(name).eq_fold_identifier(unq(&p.name))
                                    }
                                    PCallee::Member { method, .. } => {
                                        !unq(method).eq_fold_identifier(unq(&p.name))
                                    }
                                    PCallee::Unknown => false,
                                    _ => true,
                                }
                        })
                })
        };
        let mut out = Vec::new();
        for ev in &events.graph.events {
            let Some(p) = ev.publisher_routine_id.as_deref().and_then(routine) else {
                continue;
            };
            // `kind`, not `declares_event()` (ENG-494): an event that is also a subscriber is raised by the
            // platform each time the event it subscribes to is, from outside its object, so rule 1 fails for it.
            if p.kind != "event-publisher"
                || p.access_modifier.as_deref() != Some("local")
                || !complete(p)
            {
                continue;
            }
            let Some(sites) = raises.get(p.id.as_str()) else {
                continue;
            };
            for pv in p.record_variables.iter().filter(|rv| rv.is_parameter) {
                let Some(i) = pv.parameter_index else {
                    continue;
                };
                let mut proven = true;
                let all_temp = sites.iter().all(|&(from_ix, cs_id)| {
                    let Some(r) = routines.get(from_ix).filter(|r| !r.body_is_split()) else {
                        return false;
                    };
                    let site = r.call_sites.iter().find(|c| c.id == cs_id);
                    let ts = site.and_then(|cs| cs.source_temp_state_for(i));
                    if is_known_temp(ts) {
                        return true;
                    }
                    proven = false;
                    let mut params = r.parameters.iter();
                    ts.is_some_and(|t| params.any(|p| p.declared_temporary && is_pd(t, p.index)))
                });
                if !all_temp {
                    continue;
                }
                for edge in events.graph.edges.iter().filter(|e| e.event_id == ev.id) {
                    for &six in rows.rows(edge.subscriber_routine_id.as_str()) {
                        let si = six.get();
                        let s = &routines[si];
                        let Some(sp) = s
                            .parameters
                            .iter()
                            .find(|sp| event_param_names_match(&sp.name, &pv.name))
                        else {
                            continue;
                        };
                        if s.record_variables.iter().any(|rv| {
                            rv.is_parameter
                                && rv.parameter_index == Some(sp.index)
                                && is_pd(&rv.temp_state, sp.index)
                        }) {
                            out.push((si, sp.index, proven));
                        }
                    }
                }
            }
        }
        out
    };
    for (si, j, proven) in rewrites {
        let s = &mut resolved.workspace.routines[si];
        if !proven {
            for p in s.parameters.iter_mut().filter(|p| p.index == j) {
                p.declared_temporary = true;
            }
            continue;
        }
        for rv in &mut s.record_variables {
            if rv.is_parameter && rv.parameter_index == Some(j) {
                // A parameter row is the routine's own; `make_mut` copies it only if shared.
                std::sync::Arc::make_mut(rv).temp_state = known_temp();
            }
        }
        let opaque = s.names_opaque;
        for op in &mut s.record_operations {
            if op.temp_state.get_with(opaque).is_some_and(|t| is_pd(t, j)) {
                op.temp_state.set(Some(known_temp()));
            }
        }
        for cs in &mut s.call_sites {
            for b in &mut cs.argument_bindings {
                if b.source_temp_state.as_ref().is_some_and(|t| is_pd(t, j)) {
                    b.source_temp_state = Some(known_temp());
                }
            }
            if cs.receiver_temp_state.as_ref().is_some_and(|t| is_pd(t, j)) {
                cs.receiver_temp_state = Some(known_temp());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::program::model::program_calls::assemble_and_resolve_inline_program;

    /// Rule 2 reads the publisher's OWN object only (`complete(p)` over the
    /// `object_id → rows` index). Hand-stated: another codeunit holds an
    /// unresolved bare call named like the publisher, `OnX(Rec)`; the
    /// publisher's object raises it once with a temporary record. The proof
    /// still holds. Break: index every row under one key (the scan then sees
    /// the other object's unresolved `OnX`) -> the subscriber stays unproven.
    #[test]
    fn complete_reads_only_the_publishers_object() {
        let src = r#"
table 50890 "EI T"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50890 "EI Pub"
{
    [IntegrationEvent(false, false)]
    local procedure OnX(var Rec: Record "EI T")
    begin
    end;

    procedure Raise()
    var
        Rec: Record "EI T" temporary;
    begin
        OnX(Rec);
    end;
}

codeunit 50891 "EI Other"
{
    procedure Unrelated()
    var
        Rec: Record "EI T";
    begin
        OnX(Rec);
    end;
}

codeunit 50892 "EI Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"EI Pub", 'OnX', '', false, false)]
    local procedure Handle(var Rec: Record "EI T")
    begin
        Rec.Insert();
    end;
}
"#;
        let m = assemble_and_resolve_inline_program(
            &[("Ei.al".to_string(), src.to_string())],
            "22222222-0000-0000-0000-0000000e1a01",
        );
        let routine = |name: &str| {
            m.workspace
                .routines
                .iter()
                .find(|r| r.name == name)
                .unwrap_or_else(|| panic!("routine {name}"))
        };
        let other = routine("Unrelated");
        assert!(
            !m.calls
                .kept_edges()
                .iter()
                .any(|e| e.from == other.id && e.to.is_some()),
            "precondition: the other object's OnX call is unresolved"
        );
        assert!(
            !m.events.graph.edges.is_empty(),
            "precondition: Handle subscribes to OnX"
        );
        let handle = routine("Handle");
        let params: Vec<_> = handle
            .record_variables
            .iter()
            .filter(|rv| rv.is_parameter)
            .collect();
        assert!(
            !params.is_empty(),
            "precondition: Handle has a record parameter"
        );
        assert!(
            params.iter().all(|rv| {
                crate::program::body::features::temp_state_suppresses(Some(&rv.temp_state))
            }),
            "another object's unresolved OnX does not block the proof: {params:?}"
        );
    }

    /// ENG-1091: a raise that is not read, or is another call in another build, may pass a stored record.
    /// Breaks: without `lost_code.may_call`, "lost procedure" is proven; without `varying_names`, a row
    /// whose `#if` picks the callee is.
    #[test]
    fn a_raise_in_lost_code_or_under_an_if_proves_nothing() {
        let proven = |raiser: &str| {
            let publisher = format!(
                r#"codeunit 50890 "EI Pub"
{{
    [IntegrationEvent(false, false)]
    local procedure OnX(var Rec: Record "EI T"; A: Integer)
    begin
    end;

    procedure Raise()
    var
        Rec: Record "EI T" temporary;
    begin
        OnX(Rec, 1);
    end;

    local procedure Quiet(var Rec: Record "EI T"; A: Integer)
    begin
    end;

{raiser}
}}
"#
            );
            let rest = r#"table 50890 "EI T"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}
codeunit 50892 "EI Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"EI Pub", 'OnX', '', false, false)]
    local procedure Handle(var Rec: Record "EI T")
    begin
        Rec.Insert();
    end;
}
"#;
            let m = assemble_and_resolve_inline_program(
                &[
                    ("Pub.al".to_string(), publisher),
                    ("Rest.al".to_string(), rest.to_string()),
                ],
                "22222222-0000-0000-0000-0000000e1a02",
            );
            let handle = m.workspace.routines.iter().find(|r| r.name == "Handle");
            let rv = handle.expect("Handle").record_variables.iter();
            let rv = rv.clone().find(|rv| rv.is_parameter).expect("its Rec");
            crate::program::body::features::temp_state_suppresses(Some(&rv.temp_state))
        };
        let other = |body: &str| {
            format!(
                "    procedure Other()\n    var\n        Rec: Record \"EI T\";\n    begin\n{body}\n    end;"
            )
        };
        let picks = |first: &str, second: &str| {
            other(&format!(
                "#if CLEAN\n{first}(Rec,\n#else\n{second}(Rec,\n#endif\n1);"
            ))
        };
        let lost = format!(
            "    [IntegrationEvent(\n#if OLD\n    false, false\n#else\n    true, false\n#endif\n{}",
            other("OnX(Rec, 1);")
        );
        let rows = [
            ("one raise, a temporary record", String::new(), true),
            ("the other call is no raise", other("Quiet(Rec, 1);"), true),
            ("a stored record", other("OnX(Rec, 1);"), false),
            ("the raise in the first arm", picks("OnX", "Quiet"), false),
            ("the raise in the last arm", picks("Quiet", "OnX"), false),
            ("lost procedure", lost, false),
        ];
        let wrong = rows.iter().filter(|(_, code, want)| proven(code) != *want);
        let wrong: Vec<_> = wrong.map(|(name, ..)| name).collect();
        assert!(wrong.is_empty(), "wrong rows: {wrong:?}");
    }
}
