//! G-19 (docs/engine-gaps.md) — closed-world temp inference for `local` routines.
//!
//! A keyword-less `var Record X` parameter carries `temp_state =
//! ParameterDependent(i)`: its temporariness is the CALLER's choice, so an
//! intra-callee finding (no caller frame on the path) collapses to `Unknown`
//! and fires. That is OPEN-WORLD CORRECT for a `public`/`internal` routine —
//! some other (or future) caller could pass a physical record. But there is a
//! provably-sound CLOSED-WORLD subset, and this module computes exactly it:
//!
//! `(routine R, param i)` is proven `Known(true)` temporary iff ALL of:
//!   1. R is a `local` **procedure** (AL: callable ONLY within its owning
//!      object — a language rule, not an app-wide heuristic). Triggers,
//!      event subscribers and publishers (runtime-invoked with args the source
//!      cannot see) are excluded by `kind`, and entry points by id.
//!   2. The closed world is COMPLETE: no same-object call site that could name
//!      R is unresolved. Concretely, every call site in every routine of R's
//!      object whose callee name (bare or member-method, quotes stripped,
//!      case-insensitive) matches R's name — or whose callee shape is
//!      `unknown` — must appear on a resolved combined-graph edge; and no
//!      same-object routine is `parse_incomplete` (a broken body could hide a
//!      call); and no expression outside a routine, nor lost code, may call R
//!      (ENG-312). Any gap → no proof.
//!   3. R has at least ONE resolved caller (a dead `local` routine is NOT
//!      vacuously proven — suppression-direction discipline: keep firing).
//!   4. EVERY resolved caller edge into R is a binding-carrying kind
//!      (`direct` | `method` — the same positive allowlist as
//!      `summary_runner::substitute_pd_temp_state`), and its caller's argument
//!      binding for param `i` has `source_temp_state` `Known(true)` — or
//!      `ParameterDependent(j)` where `(caller, j)` is ITSELF closed-world
//!      proven (recursive; a cycle grounds to NOT-proven).
//!   5. Neither R's id nor any caller's id is DUPLICATED in the workspace (the
//!      RE-11 same-name-trigger id collision conflates sibling bodies' edges —
//!      caller attribution would be unreliable).
//!
//! EVERY uncertainty — non-`local`, unresolved or unclassifiable same-object
//! call, non-allowlisted edge kind, missing caller/callsite/binding, physical
//! or unknown argument, recursion cycle, id collision — fails the proof, which
//! leaves the param `ParameterDependent`/`Unknown` (the FIRING direction).
//! `Known(false)` is deliberately NOT inferred: only the suppression-useful
//! `Known(true)` requires a proof; everything else already fires.

use std::collections::{BTreeSet, HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use crate::engine::l4::combined_graph::PrimaryGraph;
use crate::engine::l4::effect_lattice::TempStateKind;
use crate::engine::l5::d1_graph::edge_kind_binding_ok;
use crate::engine::l5::path_temp_resolve::step_one_frame;
use crate::engine::l5::reverse_call_graph::{ReverseCallGraph, callers_of};
use crate::program::body::features::{PCallee, PTempState, RECEIVER_PARAM_INDEX};
use crate::program::model::calls::PlatformSites;
use crate::program::model::workspace::{ModelObject, ModelRoutine, ModelTable};

/// The proven set: `(internal RoutineId, parameter index)` pairs whose
/// keyword-less by-var record param is closed-world proven `Known(true)`.
pub type ClosedWorldTempParams = HashSet<(String, u32)>;

/// `true` iff `ts` is `ParameterDependent(i)` AND `(routine_id, i)` is in the
/// closed-world proven set — i.e. the op/variable may be treated EXACTLY like a
/// `Known(true)` temporary. Any other state (including `None`) → `false`.
pub fn pd_state_proven_temp(
    ts: Option<&PTempState>,
    routine_id: &str,
    proven: &ClosedWorldTempParams,
) -> bool {
    let Some(ts) = ts else {
        return false;
    };
    if ts.kind != "parameter-dependent" {
        return false;
    }
    let Some(i) = ts.parameter_index else {
        return false;
    };
    proven.contains(&(routine_id.to_string(), i))
}

/// The call sites that appear on any edge of the combined graph.
fn resolved_callsites(graph: &PrimaryGraph) -> HashSet<&str> {
    graph
        .edges_by_from
        .values()
        .flatten()
        .filter_map(|e| e.callsite_id.as_deref())
        .collect()
}

/// The workspace calls the graph has no edge for, which may call a routine nobody names: an
/// ambiguous overload, an unknown receiver (`unresolved`: the folded name in the call -> the
/// objects that make one), or a call that could not be classified (`unknown_from`: its objects).
pub(crate) struct UnresolvedCalls<'a> {
    unresolved: HashMap<String, HashSet<&'a str>>,
    unknown_from: HashSet<&'a str>,
}

impl<'a> UnresolvedCalls<'a> {
    pub(crate) fn of(
        routines: &'a [ModelRoutine],
        dep_routine_ids: &BTreeSet<String>,
        graph: &PrimaryGraph,
        platform_sites: &PlatformSites,
    ) -> Self {
        let resolved = resolved_callsites(graph);
        let mut out = Self {
            unresolved: HashMap::new(),
            unknown_from: HashSet::new(),
        };
        for r in routines.iter().filter(|r| !dep_routine_ids.contains(&r.id)) {
            for cs in &r.call_sites {
                let name = match &cs.callee {
                    PCallee::Bare { name } => name,
                    PCallee::Member { method, .. } => method,
                    PCallee::Unknown if !resolved.contains(cs.id.as_str()) => {
                        out.unknown_from.insert(&r.object_id);
                        continue;
                    }
                    _ => continue,
                };
                if !resolved.contains(cs.id.as_str()) && !platform_sites.contains(&cs.id) {
                    let name = al_syntax::fold_identifier(strip_quotes(name));
                    out.unresolved.entry(name).or_default().insert(&r.object_id);
                }
            }
        }
        out
    }

    /// Whether one of them may call `r`: only code of its own object calls a `local` routine.
    pub(crate) fn may_call(&self, r: &ModelRoutine) -> bool {
        let object = r.object_id.as_str();
        let local = r.access_modifier.as_deref() == Some("local");
        let from = self
            .unresolved
            .get(&al_syntax::fold_identifier(strip_quotes(&r.name)));
        if local {
            self.unknown_from.contains(object) || from.is_some_and(|f| f.contains(object))
        } else {
            !self.unknown_from.is_empty() || from.is_some()
        }
    }
}

/// ENG-541: the `(routine, parameter)` pairs (a table method's `Rec` is [`RECEIVER_PARAM_INDEX`]) that hold a
/// record of a table in `expecting` and to which no known caller passes a real record. NOT a
/// proof of temporary: a caller that is not loaded may pass anything, so a finding may only be
/// lowered on it. A pair is cleared only when al-sem can name every way the routine is called:
/// a procedure with at least one caller, none it cannot see (`unseen`: an expression outside a
/// routine, lost code; a subscriber, an interface, a call that did not resolve or could not be
/// classified), and each caller passes a proven temporary record or its own cleared parameter.
/// Only workspace routines: a dependency's own callers are not in the graph.
#[allow(clippy::too_many_arguments)]
pub fn expected_temp_params(
    routines: &[ModelRoutine],
    objects: &[ModelObject],
    expecting: &HashMap<&str, &ModelTable>,
    dep_routine_ids: &BTreeSet<String>,
    graph: &PrimaryGraph,
    reverse: &ReverseCallGraph,
    platform_sites: &PlatformSites,
    unseen: &dyn Fn(&ModelRoutine) -> bool,
) -> HashSet<(String, u32)> {
    if expecting.is_empty() {
        return HashSet::new();
    }
    let mut by_id: HashMap<&str, &ModelRoutine> = HashMap::new();
    let mut dup_ids: HashSet<&str> = HashSet::new();
    for r in routines {
        if by_id.insert(r.id.as_str(), r).is_some() {
            dup_ids.insert(r.id.as_str());
        }
    }
    type Pair<'a> = (&'a str, u32);
    let mut asked: HashSet<Pair> = HashSet::new();
    for r in routines {
        for op in &r.record_operations {
            if op
                .table_id
                .as_deref()
                .is_some_and(|t| expecting.contains_key(t))
                && let Some(ts) = op.temp_state.get(r)
                && let TempStateKind::ParameterDependent(i) = TempStateKind::from_p_temp_state(ts)
            {
                asked.insert((r.id.as_str(), i));
            }
        }
    }

    // Tables of which a page, report or XmlPort holds a real record, by name or number.
    let on_screen: HashSet<String> = objects
        .iter()
        .flat_map(|o| &o.real_record_tables)
        .map(|t| al_syntax::fold_identifier(t))
        .collect();
    let object_by_id: HashMap<&str, &ModelObject> =
        objects.iter().map(|o| (o.id.as_str(), o)).collect();
    let unresolved = UnresolvedCalls::of(routines, dep_routine_ids, graph, platform_sites);
    // A loaded caller the graph has no edge for, which may pass a real record: the platform (an
    // event it raises, an edit on a page, an expression in a page or report), dependency code (an
    // operation that fires a table extension's trigger, an interface), and a call that did not
    // resolve. Only code of its own object calls a `local` procedure.
    let unseen_caller = |r: &ModelRoutine, i: u32| {
        let Some(&o) = object_by_id.get(r.object_id.as_str()) else {
            return true;
        };
        let record = r.record_variables.iter().find(|v| match i {
            RECEIVER_PARAM_INDEX => v.is_receiver,
            _ => v.parameter_index == Some(i),
        });
        let Some(&t) = record
            .and_then(|v| v.table_id.as_deref())
            .and_then(|t| expecting.get(t))
        else {
            return true;
        };
        let local = r.access_modifier.as_deref() == Some("local");
        let has_expressions = matches!(
            o.object_type.as_str(),
            "Page" | "PageExtension" | "Report" | "ReportExtension" | "XmlPort"
        );
        r.kind != "procedure"
            || unseen(r)
            || unresolved.may_call(r)
            || (!local
                && o.implements_interfaces
                    .as_ref()
                    .is_some_and(|l| !l.is_empty()))
            || (i == RECEIVER_PARAM_INDEX && t.app_guid != r.app_guid)
            || ((!local || has_expressions)
                && (on_screen.contains(&al_syntax::fold_identifier(&t.name))
                    || on_screen.contains(&t.table_number.to_string())))
    };

    // The caller parameters a pair takes its record from; `None`: a real record, or not followed.
    let sources = |(rid, i): Pair<'_>| -> Option<Vec<Pair<'_>>> {
        let r = by_id.get(rid)?;
        if dup_ids.contains(rid) || dep_routine_ids.contains(rid) || unseen_caller(r, i) {
            return None;
        }
        let callers = callers_of(reverse, rid);
        if callers.is_empty() {
            return None; // no caller named: nothing shows what it is handed
        }
        let mut forwarded = Vec::new();
        for e in callers {
            let caller = by_id.get(e.from.as_str()).copied();
            if !edge_kind_binding_ok(&e.kind)
                || dup_ids.contains(e.from.as_str())
                || caller.is_none_or(|c| c.parse_incomplete)
            {
                return None;
            }
            match step_one_frame(caller, e.callsite_id.as_deref(), i, Some(&e.kind)) {
                TempStateKind::Known(true) => {}
                TempStateKind::ParameterDependent(j) => forwarded.push((e.from.as_str(), j)),
                _ => return None,
            }
        }
        Some(forwarded)
    };

    // Walk up every chain, then spread "not cleared" back down to whoever gets the record.
    let mut passes_to: HashMap<Pair, Vec<Pair>> = HashMap::new();
    let mut not_cleared: Vec<Pair> = Vec::new();
    let mut seen: HashSet<Pair> = asked.clone();
    let mut todo: Vec<Pair> = asked.iter().copied().collect();
    while let Some(pair) = todo.pop() {
        let Some(from) = sources(pair) else {
            not_cleared.push(pair);
            continue;
        };
        for f in from {
            passes_to.entry(f).or_default().push(pair);
            if seen.insert(f) {
                todo.push(f);
            }
        }
    }
    let mut real: HashSet<Pair> = HashSet::new();
    while let Some(pair) = not_cleared.pop() {
        if real.insert(pair) {
            not_cleared.extend(passes_to.get(&pair).into_iter().flatten().copied());
        }
    }
    asked
        .difference(&real)
        .map(|&(rid, i)| (rid.to_string(), i))
        .collect()
}

fn strip_quotes(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(s)
}

fn name_matches(callee_name: &str, routine_name: &str) -> bool {
    strip_quotes(callee_name).eq_fold_identifier(strip_quotes(routine_name))
}

struct ProofEnv<'a> {
    routine_by_id: HashMap<&'a str, &'a ModelRoutine>,
    /// Internal routine ids that occur MORE THAN ONCE in the workspace (the
    /// RE-11 trigger-id collision) — proof-disqualifying on either side.
    dup_ids: HashSet<&'a str>,
    /// Callsite ids that appear on ANY resolved combined-graph edge.
    resolved_callsites: HashSet<&'a str>,
    routines_by_object: HashMap<&'a str, Vec<&'a ModelRoutine>>,
    reverse: &'a ReverseCallGraph,
    entry_points: &'a BTreeSet<String>,
    unseen_caller: &'a dyn Fn(&ModelRoutine) -> bool,
}

/// Compute the full closed-world proven set for a workspace (see module docs).
/// Pure + deterministic: a set lookup table built once in the detector context.
/// `unseen_caller`: [`crate::program::model::workspace::Model::may_have_unseen_caller`].
pub fn prove_closed_world_temp_params(
    routines: &[ModelRoutine],
    graph: &PrimaryGraph,
    reverse: &ReverseCallGraph,
    entry_points: &BTreeSet<String>,
    unseen_caller: &dyn Fn(&ModelRoutine) -> bool,
) -> ClosedWorldTempParams {
    let mut routine_by_id: HashMap<&str, &ModelRoutine> = HashMap::new();
    let mut dup_ids: HashSet<&str> = HashSet::new();
    for r in routines {
        if routine_by_id.insert(r.id.as_str(), r).is_some() {
            dup_ids.insert(r.id.as_str());
        }
    }

    let resolved_callsites = resolved_callsites(graph);

    let mut routines_by_object: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
    for r in routines {
        routines_by_object
            .entry(r.object_id.as_str())
            .or_default()
            .push(r);
    }

    // Candidate queries: every PD param record variable on a `local` procedure.
    let mut queries: Vec<(String, u32)> = Vec::new();
    for r in routines {
        if r.kind != "procedure" || r.access_modifier.as_deref() != Some("local") {
            continue;
        }
        for rv in &r.record_variables {
            if rv.is_parameter
                && rv.temp_state.kind == "parameter-dependent"
                && let Some(i) = rv.temp_state.parameter_index
            {
                queries.push((r.id.clone(), i));
            }
        }
    }

    let env = ProofEnv {
        routine_by_id,
        dup_ids,
        resolved_callsites,
        routines_by_object,
        reverse,
        entry_points,
        unseen_caller,
    };
    let mut memo: HashMap<(String, u32), bool> = HashMap::new();
    let mut proven: ClosedWorldTempParams = HashSet::new();
    for q in queries {
        let mut visiting: HashSet<(String, u32)> = HashSet::new();
        if prove(&env, &q.0, q.1, &mut memo, &mut visiting) {
            proven.insert(q);
        }
    }
    proven
}

/// Memoized + cycle-grounded driver around [`prove_inner`]. A recursion cycle
/// (`A` forwards to `B` forwards back to `A`) has no temp ground truth → NOT
/// proven (fires). Memoizing the conservative `false` is sound: it can only
/// ever under-prove, never suppress.
fn prove(
    env: &ProofEnv,
    rid: &str,
    i: u32,
    memo: &mut HashMap<(String, u32), bool>,
    visiting: &mut HashSet<(String, u32)>,
) -> bool {
    let key = (rid.to_string(), i);
    if let Some(&v) = memo.get(&key) {
        return v;
    }
    if visiting.contains(&key) {
        return false; // cycle — ungrounded, not proven
    }
    visiting.insert(key.clone());
    let ok = prove_inner(env, rid, i, memo, visiting);
    visiting.remove(&key);
    memo.insert(key, ok);
    ok
}

fn prove_inner(
    env: &ProofEnv,
    rid: &str,
    i: u32,
    memo: &mut HashMap<(String, u32), bool>,
    visiting: &mut HashSet<(String, u32)>,
) -> bool {
    // (5) id collision — caller attribution unreliable.
    if env.dup_ids.contains(rid) {
        return false;
    }
    let Some(&r) = env.routine_by_id.get(rid) else {
        return false;
    };
    // (1) `local` PROCEDURE only. Triggers / event subscribers / publishers are
    // runtime-invoked; entry points doubly excluded by id.
    if r.kind != "procedure" {
        return false;
    }
    if r.access_modifier.as_deref() != Some("local") {
        return false;
    }
    if env.entry_points.contains(rid) {
        return false;
    }
    // (2, ENG-312) A page field's expression may pass its own record.
    if (env.unseen_caller)(r) {
        return false;
    }
    // The param must exist (sanity — a stale PD index proves nothing).
    if !r.parameters.iter().any(|p| p.index == i) {
        return false;
    }

    // (2) Closed-world completeness: `local` ⇒ callable only within the owning
    // object. Every same-object call site that could name R must be resolved.
    let Some(siblings) = env.routines_by_object.get(r.object_id.as_str()) else {
        return false;
    };
    for q in siblings {
        if q.parse_incomplete {
            return false; // a broken sibling body could hide a call to R
        }
        for cs in &q.call_sites {
            if env.resolved_callsites.contains(cs.id.as_str()) {
                continue; // resolved — if it targets R it shows up as an edge
            }
            match &cs.callee {
                PCallee::Bare { name } if name_matches(name, &r.name) => return false,
                PCallee::Member { method, .. } if name_matches(method, &r.name) => return false,
                // An unclassifiable callee could be anything — incl. R.
                PCallee::Unknown => return false,
                _ => {}
            }
        }
    }

    // (3) + (4) Every resolved caller edge proves its argument temp.
    let edges = callers_of(env.reverse, rid);
    if edges.is_empty() {
        return false; // dead local routine — refuse the vacuous proof
    }
    for e in edges {
        // Positive edge-kind allowlist (mirrors substitute_pd_temp_state's
        // binding-carrying kinds for procedure calls).
        if e.kind != "direct" && e.kind != "method" {
            return false;
        }
        if env.dup_ids.contains(e.from.as_str()) {
            return false; // colliding caller id — callsite attribution unreliable
        }
        let Some(cs_id) = e.callsite_id.as_deref() else {
            return false;
        };
        let Some(&caller) = env.routine_by_id.get(e.from.as_str()) else {
            return false;
        };
        if caller.parse_incomplete {
            return false;
        }
        let Some(cs) = caller.call_sites.iter().find(|c| c.id == cs_id) else {
            return false;
        };
        let Some(binding) = cs.argument_bindings.iter().find(|b| b.parameter_index == i) else {
            return false;
        };
        let Some(src) = &binding.source_temp_state else {
            return false;
        };
        match TempStateKind::from_p_temp_state(src) {
            TempStateKind::Known(true) => {}
            // The caller forwards its OWN keyword-less by-var param — proven
            // only if the caller's param is itself closed-world proven.
            TempStateKind::ParameterDependent(j) => {
                if !prove(env, e.from.as_str(), j, memo, visiting) {
                    return false;
                }
            }
            _ => return false, // Known(false) / Unknown — no proof
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l5::detector_context::build_detector_context;
    use crate::engine::l5::registry::substrate;
    use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;

    /// ENG-541: one temporary caller clears `Walk`'s parameter; each doubt about the caller, the
    /// edge or the ids, stated by hand, takes the clearance back.
    #[test]
    fn a_caller_that_cannot_be_trusted_clears_nothing() {
        let source = r#"
table 50900 "E541 T"
{
    fields { field(1; "No."; Code[20]) { } }
    trigger OnInsert()
    begin
        if not Rec.IsTemporary() then
            Error('refused');
    end;
}
codeunit 50901 "E541 C"
{
    procedure Walk(var R: Record "E541 T")
    begin
        R.FindFirst();
    end;

    procedure Go()
    var
        X: Record "E541 T" temporary;
    begin
        Walk(X);
    end;
}
"#;
        let m = assemble_and_resolve_inline_program_default(
            &[("src/T.al".to_string(), source.to_string())],
            "11111111-0000-0000-0000-000000000541",
        );
        let owned = build_detector_context(&m, substrate::ALL);
        let ctx = owned.ctx();
        let routines = &m.workspace.routines;
        let row = |name: &str| {
            routines
                .iter()
                .position(|r| r.name == name)
                .expect("declared")
        };
        let (walk, go) = (row("Walk"), row("Go"));
        let walk_id = routines[walk].id.clone();
        let table = m.workspace.tables.iter().find(|t| t.expects_temporary);
        let table = table.expect("guarded");
        let expecting = HashMap::from([(table.id.as_str(), table)]);
        let cleared_if = |routines: &[ModelRoutine],
                          deps: &BTreeSet<String>,
                          reverse: &ReverseCallGraph,
                          unseen: &dyn Fn(&ModelRoutine) -> bool| {
            let objects = &m.workspace.objects;
            let sites = &m.calls.platform_sites;
            expected_temp_params(
                routines, objects, &expecting, deps, &ctx.graph, reverse, sites, unseen,
            )
            .contains(&(walk_id.clone(), 0))
        };
        let cleared =
            |routines: &[ModelRoutine], deps: &BTreeSet<String>, reverse: &ReverseCallGraph| {
                cleared_if(routines, deps, reverse, &|r| m.may_have_unseen_caller(r))
            };
        let none = BTreeSet::new();
        let reverse = &ctx.reverse_call_graph;
        assert!(cleared(routines, &none, reverse), "the precondition");
        assert!(
            !cleared_if(routines, &none, reverse, &|r| r.id == walk_id),
            "a caller al-sem cannot see"
        );

        let mut incomplete = routines.clone();
        incomplete[go].parse_incomplete = true;
        assert!(!cleared(&incomplete, &none, reverse), "incomplete caller");

        for (name, twice) in [("routine", walk), ("caller", go)] {
            let mut rows = routines.clone();
            rows.push(routines[twice].clone());
            assert!(!cleared(&rows, &none, reverse), "the {name}'s id twice");
        }

        let dependency = BTreeSet::from([walk_id.clone()]);
        assert!(!cleared(routines, &dependency, reverse), "dependency");

        let mut unclassified = routines.clone();
        let mut site = unclassified[go].call_sites[0].clone();
        site.id = "an unclassified call".to_string();
        site.callee = PCallee::Unknown;
        unclassified[go].call_sites.push(site);
        assert!(!cleared(&unclassified, &none, reverse), "unclassified call");

        let mut other_kind = reverse.clone();
        other_kind.get_mut(&walk_id).expect("called")[0].kind = "interface".to_string();
        assert!(!cleared(routines, &none, &other_kind), "edge kind");

        let mut unknown_caller = reverse.clone();
        unknown_caller.get_mut(&walk_id).expect("called")[0].from = "not loaded".to_string();
        assert!(!cleared(routines, &none, &unknown_caller), "unknown caller");
    }
}
