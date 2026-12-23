//! D37 — `Validate(...)` on a record variable with no subsequent `Modify` /
//! `Insert` to persist the change. Port of al-sem
//! `src/detectors/d37-validate-without-persist.ts`.
//!
//! Detection (intra-routine, source-ordered): for each `Validate` op V on record-var
//! R, walk subsequent ops on R; if a Modify/Insert appears before any
//! state-overwriting op (Init/Reset/Get/Find*/Next/Copy/TransferFields) it is
//! persisted — skip; otherwise the Validate is unpersisted — flag.
//!
//! Detector-audit d37 FN-1: `ModifyAll` is NOT a persist of R's CURRENT record.
//! `R.ModifyAll(Field, Value)` issues a set-based UPDATE across R's filtered set
//! with a literal value — it never writes R's in-memory `Validate`'d fields, so a
//! `Validate` followed only by `ModifyAll` silently discards the change. It is
//! therefore excluded from the persist set (only a genuine `Modify`/`Insert` on R
//! persists the Validate).
//!
//! Suppressions, in check order: temporary records; every parameter record, by-var
//! and by-value; the G-9 platform-loaded trigger `Rec`
//! ([`is_platform_loaded_trigger_rec`], checked BEFORE the walk, so a reset after
//! the Validate does not matter there); a later persist on R; calls forwarding R
//! to a helper whose summary MAY persist (persistsCurrentRecord = "yes") or is
//! opaque/unresolved (conservative); and last (#299, stats key `callerOwnedRec`)
//! the receiver `Rec` of a Table / TableExtension routine
//! ([`is_table_receiver_rec`]) when d39's Table owner rule says its owner persists
//! it ([`table_rec_persisted_by_owner`]: not a tableext
//! OnAfterInsert / OnAfterModify / OnAfterRename) and the routine does not put
//! `Rec` in a new state after the Validate ([`receiver_reset_after`]: a reload,
//! a `var` helper that loads it, or a bare `Rec := Other`).
//!
//! ENG-751 adds a skip and a downgrade. Stats key `pagePersistsRec`, checked right
//! after G-9: the implicit `Rec` of a Page / PageExtension trigger after which the
//! platform writes `Rec` itself (`OnNewRecord`, ...), d39's owner rule
//! ([`implicit_rec_persisted_by_owner`]: `PAGE_TRIGGERS_REC_PERSISTED` on a page
//! that is not `Editable = false` / `ModifyAllowed = false`), unless the trigger
//! puts `Rec` in a new state after the Validate ([`receiver_reset_after`]).
//!
//! And last, an object-GLOBAL record whose state outlives the routine still fires,
//! DOWNGRADED to `info`, when the validating routine neither resets nor reloads it
//! after the Validate ([`After::Nothing`], and no call that may load it or `G := ...`
//! after it) and ANOTHER routine of its object that the object exposes (a trigger
//! or a non-`local` procedure), with no load or reset of the same global before
//! that point, nor a call that may load it (ENG-906: one that takes it `var` and may load it
//! ([`LoadPoint::proven`]), a procedure called on it, or one of the object's own, whatever it
//! does), hands it out (stats key `downgradedHandedOut`: `exit(G)`, or `R := G`
//! / `R.TransferFields(G)` with `R` a `var` parameter) or persists it
//! (`downgradedPersistedElsewhere`: `G.Modify` / `G.Insert`). The two routines run
//! in an order the caller decides, so the finding says so and names the witness
//! routine (one, the smallest routine id, then source position) in its root cause
//! and as a second evidence step; id, rootCauseKey and fingerprint stay those of
//! the plain finding. Same global = the same object-level variable id
//! (`{object_id}/grv/{name}`), so another variable of the same table never counts.
//! A routine opaque to names (a `with`) gives no witness and gets no downgrade, and
//! `R := G` into a named return value is not seen (ENG-529): both keep `medium`.
//!
//! Reads the CORE `RoutineSummary.parameterRoles` via
//! `ctx.parameter_roles_by_routine`, and the post-upgrade per-callsite bindings via
//! `ctx.upgraded_bindings_by_callsite` joined positionally with
//! `call_site.argument_bindings`.
//!
//! [`LoadPoint::proven`]: crate::engine::l5::detectors::LoadPoint::proven

use crate::engine::l4::field_touches::field_key;
use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{
    LoadPointCache, anchor_of, before_anchor, branch_exclusive, implicit_rec_persisted_by_owner,
    is_platform_call, is_platform_loaded_trigger_rec, is_table_receiver_rec, names_implicit_rec,
    receiver_reset_after, record_load_points, table_rec_persisted_by_owner,
};
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, id_list};
use crate::engine::l5::fingerprint::FingerprintIndex;
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{FlowExpr, FlowFact, PAnchor, PCFNNode, PCallee};
use crate::program::model::calls::UpgradedBinding;
use crate::program::model::symbol_table::SymbolTable;
use crate::program::model::workspace::{Model, ModelRecordOperation, ModelRoutine, VarScope};
use al_syntax::IdentifierFoldExt;
use std::collections::HashMap;

pub(crate) const DETECTOR: &str = "d37-validate-without-persist";

// ModifyAll is intentionally EXCLUDED — it does not persist R's current record
// (see the module doc, d37 FN-1). Only Modify / Insert write R's Validate'd state.
const PERSIST_OPS: &[&str] = &["Modify", "Insert"];
const RESET_LIKE_OPS: &[&str] = &[
    "Init",
    "Reset",
    "Get",
    "FindFirst",
    "FindLast",
    "FindSet",
    "Find",
    "Next",
    "Copy",
    "TransferFields",
];

pub fn detect_d37(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_persisted = 0u64;
    let mut skipped_helper_may_persist = 0u64;
    let mut skipped_helper_persists_unknown = 0u64;
    let mut skipped_temp_record = 0u64;
    let mut skipped_parameter = 0u64;
    let mut skipped_trigger_rec = 0u64;
    let mut skipped_caller_owned_rec = 0u64;
    let mut skipped_page_persists_rec = 0u64;
    let mut downgraded_handed_out = 0u64;
    let mut downgraded_persisted_elsewhere = 0u64;
    // Each routine's load points, built only for a receiver `Validate`, once.
    let mut load_points = LoadPointCache::default();
    // ENG-751: built on first need, once. The owner rule finds a pageext's base page by name.
    let mut symbols: Option<SymbolTable> = None;
    let mut global_exits: Option<GlobalExits> = None;
    // A collided id's call sites, each with its LAST OWNING row (#160 step 11b
    // §4.6): `site_pick` reads that row's callee and bindings.
    let site_owners = crate::program::model::projection::site_owners(
        &crate::program::model::projection::RowsOfId::build(&ws.routines),
        &ws.routines,
    );
    for (ri, routine) in ws.routines.iter().enumerate() {
        if !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            continue;
        }

        let param_record_names: std::collections::HashSet<String> = routine
            .record_variables
            .iter()
            .filter(|rv| rv.is_parameter)
            .map(|rv| rv.name.fold_identifier())
            .collect();

        for op in &routine.record_operations {
            if op.op != "Validate" {
                continue;
            }
            candidates_considered += 1;
            let var_key = op.record_variable_name.fold_identifier();
            // op.tempState.kind === "known" && op.tempState.value === true
            if super::is_known_temp(op, routine) {
                skipped_temp_record += 1;
                continue;
            }
            if param_record_names.contains(&var_key) {
                skipped_parameter += 1;
                continue;
            }
            // G-9: `Validate` on the implicit `Rec` inside a page/table field
            // trigger is normal field-chain validation — persisting is the
            // (platform) caller's job, not the trigger's.
            if is_platform_loaded_trigger_rec(routine, &op.record_variable_name) {
                skipped_trigger_rec += 1;
                continue;
            }
            // ENG-751: the implicit `Rec` of a page trigger after which the
            // platform writes `Rec` itself (OnNewRecord, ...): d39's owner rule.
            if routine.kind == "trigger"
                && matches!(routine.object_type.as_str(), "Page" | "PageExtension")
                && names_implicit_rec(routine, &op.record_variable_name)
                && implicit_rec_persisted_by_owner(
                    routine,
                    ctx,
                    symbols.get_or_insert_with(|| SymbolTable::build(&ws.objects, &[])),
                )
                // sol r1: a reset after the Validate (`Rec.Init`, a reload) discards it
                // before the platform writes `Rec`, as in the table-owner rule below.
                && !receiver_reset_after(
                    routine,
                    load_points.get(routine, ctx),
                    &op.record_variable_name,
                    &op.source_anchor,
                    &op.id,
                )
            {
                skipped_page_persists_rec += 1;
                continue;
            }

            // Walk subsequent ops in source order, persistence vs reset.
            let after = later_persisted(&routine.record_operations, &var_key, op);
            if after == After::Persisted {
                skipped_persisted += 1;
                continue;
            }

            // Phase 3: precise verdict using callee.persistsCurrentRecord summary.
            let source_variable_name_lc = al_syntax::fold_identifier(&op.record_variable_name);
            let source_record_variable_id = op.record_variable_id.as_deref();
            let helper_verdict = post_validate_helper_verdict(
                routine,
                &routine
                    .call_sites
                    .iter()
                    .map(|cs| {
                        let own = site_owners
                            .get(cs.id.as_str())
                            .is_none_or(|o| o.get() == ri);
                        (cs, own)
                    })
                    .collect::<Vec<_>>(),
                source_record_variable_id,
                &source_variable_name_lc,
                &op.source_anchor,
                ctx,
            );
            if helper_verdict == "suppress-may-persist" {
                skipped_helper_may_persist += 1;
                continue;
            }
            if helper_verdict == "suppress-unknown" {
                skipped_helper_persists_unknown += 1;
                continue;
            }
            // "do-not-suppress". #299: a `Validate` on the receiver `Rec` of a
            // Table / TableExtension routine is persisted by its owner (d39's Table
            // owner rule), unless this routine puts `Rec` in a new state after it.
            // Checked last, so the counter holds only would-be findings.
            if is_table_receiver_rec(routine, &op.record_variable_name)
                && table_rec_persisted_by_owner(routine)
                && !receiver_reset_after(
                    routine,
                    load_points.get(routine, ctx),
                    &op.record_variable_name,
                    &op.source_anchor,
                    &op.id,
                )
            {
                skipped_caller_owned_rec += 1;
                continue;
            }
            // ENG-751: an object-global record outlives this routine when nothing here
            // resets or reloads it after the Validate (Opus r1 B1); another exposed
            // routine of its object that hands the same global out or persists it
            // (with no load of it before) DOWNGRADES the finding and is named in it.
            // A call before the witness point that may load G, or that the engine cannot
            // judge, rules the witness out (ENG-906: Base App's
            // `SalesLine.AsmToOrderExists(AsmHeader)` before `TempAsmHeader := AsmHeader`).
            let mut witness = None;
            if after == After::Nothing
                && !routine.names_opaque
                && let Some(global) = op.record_variable_id.as_deref().filter(|id| {
                    routine
                        .record_variables
                        .iter()
                        .any(|rv| rv.id.as_str() == *id && rv.scope == Some(VarScope::Global))
                })
                && !reset_after_validate(routine, load_points.get(routine, ctx), op)
            {
                let exits =
                    global_exits.get_or_insert_with(|| GlobalExits::build(&ws.routines, ctx));
                if let Some(w) = pick_witness(&exits.handed_out, global, routine) {
                    downgraded_handed_out += 1;
                    witness = Some((w, Witnessed::HandedOut));
                } else if let Some(w) = pick_witness(&exits.persisted, global, routine) {
                    downgraded_persisted_elsewhere += 1;
                    witness = Some((w, Witnessed::Persisted));
                }
            }

            emit(routine, op, witness, ctx, &mut findings, fp_index);
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("persisted", skipped_persisted);
    stats.add_skip("helperMayPersist", skipped_helper_may_persist);
    stats.add_skip("helperPersistsUnknown", skipped_helper_persists_unknown);
    stats.add_skip("tempRecord", skipped_temp_record);
    stats.add_skip("parameter", skipped_parameter);
    stats.add_skip("triggerRec", skipped_trigger_rec);
    stats.add_skip("callerOwnedRec", skipped_caller_owned_rec);
    stats.add_skip("pagePersistsRec", skipped_page_persists_rec);
    // Not skips: these findings are emitted, at `info` (d1's `downgradedSetupSingleton` precedent).
    stats.add_skip("downgradedHandedOut", downgraded_handed_out);
    stats.add_skip(
        "downgradedPersistedElsewhere",
        downgraded_persisted_elsewhere,
    );
    Ok(DetectorOutput::no_diag(findings, stats))
}

/// A source position `(line, column)`, compared in source order.
type Pos = (u32, u32);

fn pos(a: &PAnchor) -> Pos {
    (a.start_line, a.start_column)
}

/// A hand-out or persist found in a routine: the global `(name, id)`, where, and
/// the shape ([`Witness::how`]).
type Exit<'m> = ((&'m str, &'m str), Pos, &'m str);

/// ENG-751: one routine that hands a global out or persists it, at `at`.
struct Witness<'m> {
    routine: &'m ModelRoutine,
    at: Pos,
    /// The shape: `exit`, an assignment or `TransferFields` into a `var`
    /// parameter, or the persisting op's name (`Modify` / `Insert`).
    how: &'m str,
}

/// Which list a [`Witness`] came from: it picks the stats key and the wording.
#[derive(Clone, Copy)]
enum Witnessed {
    HandedOut,
    Persisted,
}

/// ENG-751: the object-global record variables (by their object-level id,
/// `{object_id}/grv/{name}`) that an entry of their object hands out or persists
/// with no load or reset of the global before that point in the entry, each with
/// its witnesses. An entry is a trigger or a procedure that is not `local`; a
/// `local` helper never counts.
#[derive(Default)]
struct GlobalExits<'m> {
    handed_out: HashMap<&'m str, Vec<Witness<'m>>>,
    persisted: HashMap<&'m str, Vec<Witness<'m>>>,
}

impl<'m> GlobalExits<'m> {
    fn build(routines: &'m [ModelRoutine], ctx: &DetectorContext) -> Self {
        let mut exits = Self::default();
        for s in routines {
            // `names_opaque` (ENG-906): in a `with`, `G` may be a field and a call's arguments
            // are not read, so neither what it hands out nor what loads G before is known.
            if !s.body_available
                || s.names_opaque
                || s.parse_incomplete
                || (s.kind != "trigger" && s.access_modifier.as_deref() == Some("local"))
            {
                continue;
            }
            // The globals `s`'s names reach: the promoted rows (a record param or
            // local of the name is never promoted), less one a scalar param or
            // local of the name hides.
            let globals: Vec<(&'m str, &'m str)> = s
                .record_variables
                .iter()
                .filter(|rv| rv.scope == Some(VarScope::Global))
                .filter(|rv| {
                    !s.variables
                        .own()
                        .iter()
                        .any(|v| v.name.eq_fold_identifier(&rv.name))
                })
                .map(|rv| (rv.name.as_str(), rv.id.as_str()))
                .collect();
            if globals.is_empty() {
                continue;
            }
            let by_name = |name: &str| {
                globals
                    .iter()
                    .find(|(n, _)| n.eq_fold_identifier(name))
                    .copied()
            };
            let by_id = |id: Option<&str>| globals.iter().find(|&&(_, g)| Some(g) == id).copied();
            let var_param = |name: &str| {
                s.parameters
                    .iter()
                    .any(|p| p.is_var && p.name.eq_fold_identifier(name))
            };
            let mut persists: Vec<Exit<'m>> = Vec::new();
            let mut out: Vec<Exit<'m>> = Vec::new();
            for op in &s.record_operations {
                let at = pos(&op.source_anchor);
                if PERSIST_OPS.contains(&op.op.as_str()) {
                    persists.extend(
                        by_id(op.record_variable_id.as_deref()).map(|g| (g, at, op.op.as_str())),
                    );
                } else if op.op == "TransferFields"
                    && var_param(&field_key(&op.record_variable_name))
                {
                    // `R.TransferFields(G)` into a `var` parameter `R`. Not `R.Copy(G)`
                    // (sol r1: not shown to copy the field values).
                    out.extend(
                        op.transfer_fields_source
                            .as_deref()
                            .and_then(|src| by_name(&field_key(src)))
                            .map(|g| (g, at, "TransferFields into a var parameter")),
                    );
                }
            }
            // `exit(G)`, `R := G` into a `var` parameter `R`.
            if let Some(tree) = s.statement_tree.as_deref() {
                tree_hands_out(tree, &by_name, &var_param, &mut out);
            }
            if persists.is_empty() && out.is_empty() {
                continue;
            }
            // Opus r1 I1: a load or reset of the global (name, id) before `at` in `s`
            // (its own Get / Find* / Next / Init / Reset / Copy / TransferFields, a
            // `var` helper that may load it, an assignment to it, or a call that reaches
            // it without taking it) means what `s` hands out or persists may not be the
            // record another routine Validated.
            // Source order, any arm.
            let points = record_load_points(s, ctx);
            let loaded_before = |(name, id): (&str, &str), at: Pos| {
                s.record_operations.iter().any(|o| {
                    o.record_variable_id.as_deref() == Some(id)
                        && RESET_LIKE_OPS.contains(&o.op.as_str())
                        && pos(&o.source_anchor) < at
                }) || points.get(&name.fold_identifier()).is_some_and(|ps| {
                    ps.iter()
                        .any(|p| p.is_variable(Some(id)) && pos(p.anchor) < at)
                }) || assignments_to(s, name).any(|a| pos(a) < at)
                    || calls_reaching(s, name, ctx).any(|a| pos(a) < at)
            };
            for (map, list) in [
                (&mut exits.persisted, persists),
                (&mut exits.handed_out, out),
            ] {
                for (g, at, how) in list {
                    if !loaded_before(g, at) {
                        map.entry(g.1).or_default().push(Witness {
                            routine: s,
                            at,
                            how,
                        });
                    }
                }
            }
        }
        exits
    }
}

/// The whole-value hand-outs of a global in the statement tree: `exit(G)` and a
/// plain `R := G` with `R` a `var` parameter, each at its statement's start. A
/// node with no source range gives none.
fn tree_hands_out<'m>(
    n: &PCFNNode,
    global: &dyn Fn(&str) -> Option<(&'m str, &'m str)>,
    var_param: &dyn Fn(&str) -> bool,
    out: &mut Vec<Exit<'m>>,
) {
    let at = n.source_range.map(|(l, c, _, _)| (l, c));
    match (n.flow.as_deref(), at) {
        (
            Some(FlowFact::Assign {
                target: Some(t),
                value: FlowExpr::Var(v),
                compound: false,
            }),
            Some(at),
        ) if var_param(t.as_str()) => {
            out.extend(global(v.as_str()).map(|g| (g, at, "assignment to a var parameter")))
        }
        (
            Some(FlowFact::ExitValue {
                expr: FlowExpr::Var(v),
                ..
            }),
            Some(at),
        ) => out.extend(global(v.as_str()).map(|g| (g, at, "exit"))),
        _ => {}
    }
    for c in n
        .children
        .iter()
        .chain(n.else_children.iter())
        .chain(n.condition_leaves.iter())
        .flatten()
    {
        tree_hands_out(c, global, var_param, out);
    }
}

/// The anchors of `routine`'s whole-variable assignments to `name` (`G := X`, any
/// value; a field write `G.F := X` is not one).
fn assignments_to<'r>(routine: &'r ModelRoutine, name: &str) -> impl Iterator<Item = &'r PAnchor> {
    let name = name.to_string();
    let assigned = routine
        .var_assignments
        .iter()
        .filter({
            let name = name.clone();
            move |a| !a.lhs_is_member && a.lhs_name.eq_fold_identifier(&name)
        })
        .map(|a| &a.source_anchor);
    // sol r2: a firm built-in `Clear(G)`, or `ClearAll()` (every global of the object), also
    // replaces the whole record (record_loaded.rs reads `Clear` the same way, ENG-382).
    let cleared = routine
        .call_sites
        .iter()
        .filter(move |c| {
            c.platform_firm()
                && match &c.callee {
                    PCallee::Bare { name: f } if f.eq_fold_identifier("clearall") => true,
                    PCallee::Bare { name: f } if f.eq_fold_identifier("clear") => {
                        c.argument_texts.iter().any(|t| {
                            crate::record_ops::receiver_key_text(t)
                                .trim_matches('"')
                                .eq_fold_identifier(&name)
                        })
                    }
                    _ => false,
                }
        })
        .map(|c| &c.source_anchor);
    assigned.chain(cleared)
}

/// ENG-906: the anchors of `routine`'s calls that may load its object's global `name` without
/// taking it as an argument: a procedure called ON it (`G.Reload()`), or one of the object's own
/// (`LoadG()`, `this.LoadG()`, a table's `Rec.LoadG()`). What the procedure does is not asked.
/// No platform method.
fn calls_reaching<'r>(
    routine: &'r ModelRoutine,
    name: &str,
    ctx: &DetectorContext,
) -> impl Iterator<Item = &'r PAnchor> {
    routine
        .call_sites
        .iter()
        .filter(move |cs| {
            let reaches = match &cs.callee {
                PCallee::Bare { .. } | PCallee::Unknown => true,
                PCallee::Member { receiver, .. } => {
                    let receiver = receiver.fold_identifier();
                    let on = receiver.strip_prefix("this.").unwrap_or(&receiver);
                    let table = matches!(routine.object_type.as_str(), "Table" | "TableExtension");
                    on == "this" || (table && on == "rec") || field_key(on).eq_fold_identifier(name)
                }
                PCallee::ObjectRun { .. } => false,
            };
            reaches && !is_platform_call(ctx, cs)
        })
        .map(|cs| &cs.source_anchor)
}

/// Opus r1 B1: does the validating routine put the record in a new state after the
/// Validate, beyond the ops [`later_persisted`] reads? A `var` helper that loads it, or may
/// load it (ENG-906: a "yes" here only keeps the severity), or an assignment to it. A point in
/// the other arm of a branch holding the Validate does not count.
fn reset_after_validate(
    routine: &ModelRoutine,
    points: &HashMap<String, Vec<crate::engine::l5::detectors::LoadPoint<'_>>>,
    op: &ModelRecordOperation,
) -> bool {
    let name = field_key(&op.record_variable_name);
    let tree = routine.statement_tree.as_deref();
    points.get(&name).is_some_and(|ps| {
        ps.iter().any(|p| {
            p.is_variable(op.record_variable_id.as_deref())
                && before_anchor(&op.source_anchor, p.anchor)
                && !branch_exclusive(tree, &op.id, p.node_id)
        })
    }) || assignments_to(routine, &name).any(|a| before_anchor(&op.source_anchor, a))
}

/// The witness for `global` in a routine other than `routine` (other by id): the
/// smallest routine id, then the earliest position.
fn pick_witness<'a, 'm>(
    map: &'a HashMap<&'m str, Vec<Witness<'m>>>,
    global: &str,
    routine: &ModelRoutine,
) -> Option<&'a Witness<'m>> {
    map.get(global)?
        .iter()
        .filter(|w| w.routine.id != routine.id)
        .min_by_key(|w| (w.routine.id.as_str(), w.at))
}

/// What follows a Validate on its record, in source order ([`later_persisted`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    /// A Modify / Insert comes first.
    Persisted,
    /// A reset-like op (`RESET_LIKE_OPS`) comes first.
    Reset,
    /// Neither.
    Nothing,
}

/// Iterate ops in source order on the same record var, after the Validate; the first
/// persist OR reset wins.
fn later_persisted(
    ops: &[ModelRecordOperation],
    var_key: &str,
    validate_op: &ModelRecordOperation,
) -> After {
    let mut sorted: Vec<&ModelRecordOperation> = ops
        .iter()
        .filter(|o| o.record_variable_name.fold_identifier() == var_key)
        .filter(|o| before_anchor(&validate_op.source_anchor, &o.source_anchor))
        .collect();
    sorted.sort_by(|a, b| {
        if before_anchor(&a.source_anchor, &b.source_anchor) {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    for o in sorted {
        if PERSIST_OPS.contains(&o.op.as_str()) {
            return After::Persisted;
        }
        if RESET_LIKE_OPS.contains(&o.op.as_str()) {
            return After::Reset;
        }
    }
    After::Nothing
}

/// After the Validate op, walk callsites in source order. If any post-Validate helper
/// might persist (yes or unknown) the Validate is suppressed; only when EVERY
/// forwarding helper provably doesn't persist do we fall through to emit.
/// `sites` are the row's OWN call sites: a collided id's other arm sits at
/// other source positions, so "after this `Validate`" means nothing across
/// arms (#160 step 11b, final panel FP-14). Each site's callee and bindings
/// come from `site_pick`, i.e. from the site's LAST OWNING row; the flag says
/// whether that is this row. A site another row owns last is read as
/// `suppress-unknown` when it takes our record (final panel NEW-1): its callee
/// and bindings are that row's, and R5 keeps no bindings of this row.
fn post_validate_helper_verdict(
    routine: &ModelRoutine,
    sites: &[(&crate::program::body::features::PCallSite, bool)],
    source_record_variable_id: Option<&str>,
    source_variable_name_lc: &str,
    validate_anchor: &PAnchor,
    ctx: &DetectorContext,
) -> &'static str {
    for &(cs, own) in sites {
        if !before_anchor(validate_anchor, &cs.source_anchor) {
            continue;
        }
        // The site's resolved callee and its upgraded bindings, both from one
        // row, through `site_pick` (#160 step 11b §4.6).
        let pick = crate::program::model::projection::site_pick(
            &ctx.graph,
            &routine.id,
            &cs.id,
            ctx.upgraded_bindings_by_callsite(),
        );
        let upgraded = pick.bindings;
        for (i, binding) in cs.argument_bindings.iter().enumerate() {
            let up: Option<&UpgradedBinding> = upgraded.and_then(|u| u.get(i));
            let binding_resolution = up.map(|u| u.binding_resolution.as_str());
            let callee_parameter_is_var = up.map(|u| u.callee_parameter_is_var).unwrap_or(false);

            // Match by stable id when both sides have one; fall back to name.
            let matches_by_id = binding.source_record_variable_id.is_some()
                && source_record_variable_id.is_some()
                && binding.source_record_variable_id.as_deref() == source_record_variable_id;
            let matches_by_name =
                binding.source_variable_name.as_deref() == Some(source_variable_name_lc);
            if !matches_by_id && !matches_by_name {
                continue;
            }
            // Our record goes to a site whose callee and bindings are another
            // row's: nothing of this row says what the callee does with it.
            if !own {
                return "suppress-unknown";
            }
            // Literals / non-record expressions can't forward a record — skip.
            if binding_resolution == Some("non-record-arg") {
                continue;
            }
            // Unresolved-callee / ambiguous: preserve the old conservatism for
            // unresolved bindings that DO target our record.
            if binding_resolution != Some("resolved") {
                return "suppress-unknown";
            }
            // By-value callees can't persist the caller's record.
            if !callee_parameter_is_var {
                continue;
            }
            let edge_to = match pick.callee {
                Some(t) => t,
                None => return "suppress-unknown",
            };
            let callee = ctx.routine_by_id.get(edge_to).copied();
            let callee_role = callee.and_then(|c| {
                ctx.parameter_roles_by_routine.get(&c.id).and_then(|roles| {
                    roles
                        .iter()
                        .find(|r| r.parameter_index == binding.parameter_index)
                })
            });
            let callee_role = match callee_role {
                Some(r) => r,
                None => return "suppress-unknown",
            };
            // callee?.bodyAvailable === false → suppress-unknown
            if callee.map(|c| !c.body_available).unwrap_or(true) {
                return "suppress-unknown";
            }
            match callee_role.persists_current_record {
                crate::engine::l4::effect_lattice::EffectPresence::Yes => {
                    return "suppress-may-persist";
                }
                crate::engine::l4::effect_lattice::EffectPresence::Unknown => {
                    return "suppress-unknown";
                }
                // "no" — helper provably doesn't persist; keep walking.
                crate::engine::l4::effect_lattice::EffectPresence::No => {}
            }
        }
    }
    "do-not-suppress"
}

/// `witness`: ENG-751's downgrade. The finding keeps its id, rootCauseKey and
/// fingerprint inputs; it gets severity `info`, the witness in its root cause, and a
/// second evidence step at the witness routine.
fn emit(
    routine: &ModelRoutine,
    op: &ModelRecordOperation,
    witness: Option<(&Witness<'_>, Witnessed)>,
    ctx: &DetectorContext,
    findings: &mut Vec<Finding>,
    fp_index: &FingerprintIndex,
) {
    let g = &op.record_variable_name;
    let mut path = vec![EvidenceStep {
        routine_id: routine.id.clone(),
        operation_id: Some(op.id.clone()),
        callsite_id: None,
        loop_id: None,
        source_anchor: anchor_of(&op.source_anchor, routine),
        note: format!(
            "Validate on {g} with no later Modify/Insert before the record is reloaded or the routine exits"
        ),
    }];
    let mut root_cause = format!(
        "{} calls Validate on {g} but never persists the change with Modify / Insert before the record is reloaded or the routine returns — the field write is discarded",
        routine.name
    );
    if let Some((w, kind)) = witness {
        let object = ctx
            .declaring
            .of(w.routine)
            .map_or(w.routine.object_id.as_str(), |o| o.name.as_str());
        let r = &w.routine.name;
        let (tail, note) = match kind {
            Witnessed::HandedOut => (
                format!(
                    " — but {object} hands {g} out through {r} ({}); the caller may save it",
                    w.how
                ),
                format!(
                    "{r} hands {g} out ({}) with no load of {g} before it",
                    w.how
                ),
            ),
            Witnessed::Persisted => (
                format!(
                    " — but {object} persists {g} in {r} ({g}.{}); a caller may run it after this routine",
                    w.how
                ),
                format!(
                    "{r} persists {g} ({g}.{}) with no load of {g} before it",
                    w.how
                ),
            ),
        };
        root_cause.push_str(&tail);
        path.push(EvidenceStep {
            routine_id: w.routine.id.clone(),
            operation_id: None,
            callsite_id: None,
            loop_id: None,
            source_anchor: anchor_of(&w.routine.source_anchor, w.routine),
            note,
        });
    }
    root_cause.push('.');

    let id = format!("d37/{}/{}", routine.id, op.id);
    let affected_tables: Vec<String> = match &op.table_id {
        Some(t) => vec![t.clone()],
        None => Vec::new(),
    };

    let mut finding = Finding {
        id: id.clone(),
        root_cause_key: id,
        detector: DETECTOR.to_string(),
        title: "Validate changes are not persisted".into(),
        root_cause,
        severity: if witness.is_some() { "info" } else { "medium" }.to_string(),
        confidence: to_confidence(&[], "possible"),
        primary_location: anchor_of(&op.source_anchor, routine),
        evidence_path: path,
        additional_paths: None,
        affected_objects: vec![routine.object_id.as_str().into()],
        affected_tables: id_list(affected_tables),
        fix_options: vec![FixOption {
            description: format!(
                "Add {0}.Modify() after the Validate (or {0}.Insert() if the record is new). If the Validate is intentional (only running validation logic, not persisting), document the intent.",
                op.record_variable_name
            ).into(),
            safety: "high".into(),
        }],
        provenance: vec![Evidence {
            source: "tree-sitter",
            note: None,
        }],
        actionable_anchor: None,
        fingerprint: None,
        event_kind: None,
        cross_extension_subscribers: None,
        cohort_contexts: None,
        loose_subject: None,
    };
    finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
    findings.push(finding);
}
