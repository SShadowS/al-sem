//! ENG-179: ONE answer, for d11 (Modify without Get) and d21 (read without load), to "does this
//! record operation's record need a load of its own in this routine?". The two detectors had their
//! own copies of the skips and drifted: d21 never got d11's caller-owned `Rec` skip (#299), so on
//! CDO its default-scope findings were mostly the implicit `Rec` of a table procedure (the caller's
//! record) -- 16 of 22 sampled `CalcFields` findings.
//!
//! The answer, checked in this order (the last two only for operations that would otherwise be
//! reported, so their counters mean what they say):
//! - [`NoLoadNeeded::Parameter`]: a parameter, by-var or by-value, a RecordRef included: the
//!   caller loaded it.
//! - [`NoLoadNeeded::PlatformLoaded`]: the implicit `Rec` the platform loaded before the trigger
//!   ran ([`is_platform_loaded_trigger_rec`]: page triggers, table field and table-level
//!   triggers), a report or XMLport dataitem's `OnAfterGetRecord` (the platform fetched the row)
//!   and a page's `OnNewRecord` (the platform hands it a new, initialised record). Those two are
//!   NOT in `is_platform_loaded_trigger_rec`, which d37's "persisted by the platform" question
//!   reads too.
//! - [`NoLoadNeeded::Loaded`]: a recognised load, a loading call or a copy of a loaded record
//!   before the operation ([`record_loaded_by_call_before`], [`record_loaded_by_assignment_before`])
//!   that reaches it on some path ([`record_may_be_loaded_at`], ENG-177).
//! - [`NoLoadNeeded::CallerOwned`]: the implicit receiver `Rec` of a Table / TableExtension
//!   routine (#299, [`is_table_receiver_rec`]), of a Page / PageExtension procedure (the page's
//!   current record, handed by the page's own triggers and actions; not a procedure the page's
//!   `OnInit` or `OnOpenPage` reaches, which runs before the page has a row: sol r1) or of a
//!   `TableNo` codeunit's `OnRun` (the record handed to `Codeunit.Run`), unless the routine replaced
//!   it itself (a bare `Rec := Other`, [`bare_rec_assignments`]) before the operation.
//! - [`NoLoadNeeded::GlobalLoadedElsewhere`]: a global record ANOTHER routine of its object may
//!   load ([`GlobalLoads`], the object-wide rule), when this routine has no evidence of its own
//!   before the operation (a load, a copy, a call handed it): its state is the object's. A global
//!   nothing else in its object loads (a `Clear` or a copy of a never-loaded local does not count)
//!   is still reported, and so is one this routine itself unloads.
//!
//! The copy rule asks the same question of a copy's source (`Cust := Rec` on a page, a copy of a
//! global its object loads), and a table procedure called ON the record that loads its own `Rec`
//! is a loading call (`detectors::call_site_loads`).
//!
//! **The rule across routines is "may", as within one (ENG-177's walk).** d11 and d21 stay silent
//! when a load MAY reach the operation on some path: within the routine
//! (`if B then A.Get(1); A.Modify()` is silent), and across routines the same way. A global
//! another routine of its object loads may be loaded here, whatever order the object's entry
//! points run in; a table procedure whose body loads its `Rec` on some path may load the caller's
//! record, whatever arguments the call passes (`MaybeLoad(false)`). The ordered,
//! argument-sensitive answer needs the order of the object's entry points: ENG-240 (sol r1 on
//! ENG-179, items 1 and 3; orchestrator decision 2026-11-28).

use std::collections::{HashMap, HashSet};

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::may_load::{
    call_may_load, op_never_runs, rec_may_be_loaded_at_call, record_may_be_loaded_at,
};
use crate::engine::l5::detectors::{
    RECORD_LOAD_OPS, bare_rec_assignments, before_anchor, is_platform_loaded_trigger_rec,
    is_table_receiver_rec, record_loaded_by_assignment_before, record_loaded_by_call_before,
};
use crate::program::body::features::{PAnchor, PCallSite, PCallee};
use crate::program::model::workspace::{ModelRecordOperation, ModelRoutine};

/// Why the record of an operation needs no load of its own here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoLoadNeeded {
    Parameter,
    PlatformLoaded,
    Loaded,
    CallerOwned,
    /// A global record some routine of its object loads, assigns, passes on or calls a
    /// procedure on: its state here is the object's, not "never loaded".
    GlobalLoadedElsewhere,
    /// The operation never runs: no path reaches it (sol r2 on ENG-179).
    NeverRuns,
}

/// The routines of each object that may leave one of its globals loaded (ENG-179 (c), the
/// object-wide rule), keyed by (object id, global): a load or `TransferFields` on it, a whole
/// assignment to it from a value that may be loaded (not a local that routine never loads), a
/// call that may load it ([`call_may_load`]: handed it by `var`, called on it; not `Clear`, which
/// empties it). A global nothing in its object loads stays a finding ("nobody ever loads this
/// global"). Built once per run, on the context.
pub(crate) type GlobalLoads = HashMap<(String, String), HashSet<String>>;

/// The run's [`GlobalLoads`], built on first use (Fable r1 on ENG-179: it was built per
/// detector, and scanned every call site once per global).
pub(crate) fn global_loads<'a>(ctx: &'a DetectorContext) -> &'a GlobalLoads {
    ctx.global_loads.get_or_init(|| {
        let mut out: GlobalLoads = HashMap::new();
        for r in ctx.routine_by_id.values() {
            let globals: HashSet<String> = r
                .variables
                .iter()
                .filter(|v| v.scope.as_deref() == Some("global"))
                .map(|v| v.name.fold_identifier())
                .collect();
            if globals.is_empty() {
                continue;
            }
            let mut touched: HashSet<String> = HashSet::new();
            for o in &r.record_operations {
                let n = o.record_variable_name.fold_identifier();
                if globals.contains(&n)
                    && (RECORD_LOAD_OPS.contains(&o.op.as_str()) || o.op == "TransferFields")
                {
                    touched.insert(n);
                }
            }
            let unloaded_local = |x: &str| {
                r.variables.own().iter().any(|v| {
                    !v.is_parameter
                        && v.scope.as_deref() == Some("local")
                        && v.name.fold_identifier() == x
                }) && !r.record_operations.iter().any(|o| {
                    RECORD_LOAD_OPS.contains(&o.op.as_str())
                        && o.record_variable_name.fold_identifier() == x
                })
                    // Loaded through a call (a `var` helper, a table procedure on it,
                    // `SetTable`): Fable r2 on ENG-179.
                    && !r.call_sites.iter().any(|c| call_may_load(ctx, c, x))
            };
            for a in &r.var_assignments {
                if globals.contains(&a.lhs_name)
                    && !a.lhs_is_member
                    && !a.rhs_identifier.as_deref().is_some_and(unloaded_local)
                {
                    touched.insert(a.lhs_name.clone());
                }
            }
            for c in &r.call_sites {
                if matches!(&c.callee, PCallee::Bare { name } if name.eq_fold_identifier("clear")) {
                    continue;
                }
                // Only the names this call can touch: its receiver and its arguments.
                let receiver = match &c.callee {
                    PCallee::Member { receiver, .. } => Some(receiver.as_str()),
                    _ => None,
                };
                for t in receiver
                    .into_iter()
                    .chain(c.argument_texts.iter().map(String::as_str))
                {
                    let n = crate::record_ops::receiver_key_text(t)
                        .trim_matches('"')
                        .fold_identifier();
                    if globals.contains(&n) && !touched.contains(&n) && call_may_load(ctx, c, &n) {
                        touched.insert(n);
                    }
                }
            }
            for g in touched {
                out.entry((r.object_id.clone(), g))
                    .or_default()
                    .insert(r.id.clone());
            }
        }
        out
    })
}

/// Whether `v` (lowercased) names a global of `routine`'s object (no parameter or local shadows
/// it) that ANOTHER routine of the object may load: this routine's own evidence is the path
/// walk's to judge (Fable r1: `B.Get(1); B := Unloaded; B.TestField(..)` stays a finding).
fn loaded_elsewhere(globals: &GlobalLoads, routine: &ModelRoutine, v: &str) -> bool {
    routine
        .variables
        .iter()
        .any(|mv| mv.scope.as_deref() == Some("global") && mv.name.fold_identifier() == v)
        && globals
            .get(&(routine.object_id.clone(), v.to_string()))
            .is_some_and(|rs| rs.iter().any(|id| *id != routine.id))
}

/// Whether the routine itself sets the variable `v` (lowercased) before `anchor` -- loads it,
/// copies another variable into it, or `Clear`s it: then its own path decides, not the
/// object-wide rule. Text order, not paths: a `Clear` on one branch counts for the other too
/// (ENG-188). Handing it to a call is no such evidence: a call cannot unload it (CDO's Base App
/// `FinChrgMemoIssue.OnRun` hands its global to an event and to `CheckVATDate(..)` by value
/// before reading it; another routine, `Set`, fills it).
fn own_evidence_before(routine: &ModelRoutine, v: &str, anchor: &PAnchor) -> bool {
    routine.record_operations.iter().any(|o| {
        o.record_variable_name.fold_identifier() == v
            && before_anchor(&o.source_anchor, anchor)
            && RECORD_LOAD_OPS.contains(&o.op.as_str())
    }) || routine.var_assignments.iter().any(|a| {
        // A copy from a variable (whose state the path walk can judge); a function result or an
        // expression is unknown, no evidence (Fable r2 on ENG-179: `G := GetIt()`).
        a.lhs_name == v
            && !a.lhs_is_member
            && a.rhs_identifier.is_some()
            && before_anchor(&a.source_anchor, anchor)
    }) || routine.call_sites.iter().any(|c| {
        before_anchor(&c.source_anchor, anchor)
            && matches!(&c.callee, PCallee::Bare { name } if name.eq_fold_identifier("clear"))
            && c.argument_texts.iter().any(|t| {
                crate::record_ops::receiver_key_text(t)
                    .trim_matches('"')
                    .fold_identifier()
                    == v
            })
    })
}

/// See the module doc. `None`: the record may never have been loaded where `op` runs.
pub(crate) fn no_load_needed(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    op: &ModelRecordOperation,
) -> Option<NoLoadNeeded> {
    let globals = global_loads(ctx);
    let name = op.record_variable_name.as_str();
    let var = name.fold_identifier();
    // Any parameter, a RecordRef included (ENG-179 (ii): `RecRef.Modify()` on the caller's
    // RecordRef): the record rows hold only record parameters, the variable list every one.
    if routine
        .record_variables
        .iter()
        .any(|rv| rv.is_parameter && rv.name.fold_identifier() == var)
        || routine
            .variables
            .own()
            .iter()
            .any(|mv| mv.is_parameter && mv.name.fold_identifier() == var)
    {
        return Some(NoLoadNeeded::Parameter);
    }
    if is_platform_loaded_trigger_rec(routine, name)
        || is_dataitem_row_rec(routine, name)
        || is_new_record_rec(routine, name)
    {
        return Some(NoLoadNeeded::PlatformLoaded);
    }
    // ENG-179 (a): a copy's source asks the same question (`Cust := Rec` on a page), at the copy
    // (`at`): a `Rec := N` after it does not void it, and a page procedure that runs only before
    // the page has a row owns no row (sol r2).
    let owned = |v: &str, at: &PAnchor| {
        is_dataitem_row_rec(routine, v)
            || ((is_table_receiver_rec(routine, v)
                || (is_page_procedure_rec(routine, v) && !only_before_a_row(ctx, routine))
                || is_run_rec(routine, v))
                && !bare_rec_assignments(routine).any(|a| before_anchor(a, at)))
            || loaded_elsewhere(globals, routine, v)
    };
    let loaded_textually =
        routine.record_operations.iter().any(|other| {
            RECORD_LOAD_OPS.contains(&other.op.as_str())
                && other.record_variable_name.fold_identifier() == var
                && before_anchor(&other.source_anchor, &op.source_anchor)
        }) || record_loaded_by_call_before(routine, ctx, name, &op.source_anchor)
            || record_loaded_by_assignment_before(routine, ctx, name, &op.source_anchor, &owned);
    if loaded_textually && record_may_be_loaded_at(routine, ctx, op) {
        return Some(NoLoadNeeded::Loaded);
    }
    if (is_table_receiver_rec(routine, name)
        || (is_page_procedure_rec(routine, name) && !only_before_a_row(ctx, routine))
        || is_run_rec(routine, name))
        && !bare_rec_assignments(routine).any(|a| before_anchor(a, &op.source_anchor))
    {
        return Some(NoLoadNeeded::CallerOwned);
    }
    if loaded_elsewhere(globals, routine, &var)
        && !own_evidence_before(routine, &var, &op.source_anchor)
    {
        return Some(NoLoadNeeded::GlobalLoadedElsewhere);
    }
    // sol r2: an operation no path reaches (after an `exit`, a terminating `Error`) never runs.
    if op_never_runs(routine, ctx, op) {
        return Some(NoLoadNeeded::NeverRuns);
    }
    None
}

/// A report or XMLport dataitem's `OnAfterGetRecord`: the platform fetched the row into the
/// implicit `Rec` before the trigger runs.
fn is_dataitem_row_rec(routine: &ModelRoutine, name: &str) -> bool {
    name.eq_fold_identifier("rec")
        && routine.kind == "trigger"
        && matches!(
            routine.object_type.as_str(),
            "Report" | "ReportExtension" | "XmlPort"
        )
        && routine.name.eq_fold_identifier("OnAfterGetRecord")
        && implicit_rec(routine)
}

/// A page's `OnNewRecord`: the platform hands the trigger a new record, initialised (as `Init`
/// leaves it), before the user fills it (ENG-179 (iii)). Not in `is_platform_loaded_trigger_rec`,
/// which d37's "persisted by the platform" question reads too.
fn is_new_record_rec(routine: &ModelRoutine, name: &str) -> bool {
    name.eq_fold_identifier("rec")
        && routine.kind == "trigger"
        && matches!(routine.object_type.as_str(), "Page" | "PageExtension")
        && routine.name.eq_fold_identifier("OnNewRecord")
        && implicit_rec(routine)
}

/// The implicit `Rec` of a codeunit's `OnRun` (a codeunit with `TableNo`): the record the caller
/// handed to `Codeunit.Run`, its state the caller's, as a table method's `Rec` is (ENG-179 (r2)).
/// Only a seeded implicit row: a codeunit without `TableNo` has none.
fn is_run_rec(routine: &ModelRoutine, name: &str) -> bool {
    name.eq_fold_identifier("rec")
        && routine.kind == "trigger"
        && routine.object_type == "Codeunit"
        && routine.name.eq_fold_identifier("OnRun")
        && implicit_rec(routine)
}

/// The implicit `Rec` of a Page / PageExtension procedure: the page's current record, whose state
/// is the page's (its triggers and actions call the procedure), as a table method's `Rec` is its
/// caller's (#299). Not a page trigger: those the platform rules above decide, and `OnOpenPage`
/// runs before any record is loaded.
fn is_page_procedure_rec(routine: &ModelRoutine, name: &str) -> bool {
    name.eq_fold_identifier("rec")
        && routine.kind != "trigger"
        && matches!(routine.object_type.as_str(), "Page" | "PageExtension")
        && implicit_rec(routine)
}

/// ENG-179 (sol r1-r3): whether a page procedure runs ONLY before its page has a current record:
/// every known caller is in the page and is its `OnInit` or `OnOpenPage`, or another page
/// procedure that itself runs only before a row; no load or replacement of `Rec` reaches the call
/// on any path; and at least one of those paths starts in `OnInit`/`OnOpenPage` (a cycle among
/// page procedures with no such root, a public procedure calling itself, is decided as "no known
/// caller"). Then no path brings it a row and its `Rec` is not caller-owned. The "may" rule decides
/// the rest: no known caller, a caller outside the page, any other trigger or action, or a load
/// that may reach the call keeps it caller-owned (`Check` called after `Rec.Get` in `OnOpenPage`,
/// or also from an action, is silent; one after a `Get` on a branch that exits is not).
fn only_before_a_row(ctx: &DetectorContext, routine: &ModelRoutine) -> bool {
    /// `(every caller runs before a row, some path is rooted in OnInit/OnOpenPage)`.
    fn go<'a>(
        ctx: &DetectorContext<'a>,
        r: &'a ModelRoutine,
        seen: &mut HashSet<&'a str>,
    ) -> (bool, bool) {
        let callers =
            crate::engine::l5::reverse_call_graph::callers_of(&ctx.reverse_call_graph, &r.id);
        if callers.is_empty() {
            return (false, false);
        }
        let mut rooted = false;
        for e in callers {
            let Some(c) = ctx.routine_by_id.get(e.from.as_str()).copied() else {
                return (false, false);
            };
            let Some(cs) = e
                .callsite_id
                .as_deref()
                .and_then(|id| c.call_sites.iter().find(|cs| cs.id == id))
            else {
                return (false, false);
            };
            if c.object_id != r.object_id || rec_set_before(ctx, c, cs) {
                return (false, false);
            }
            if c.kind == "trigger" {
                if !(c.name.eq_fold_identifier("OnInit") || c.name.eq_fold_identifier("OnOpenPage"))
                {
                    return (false, false);
                }
                rooted = true;
                continue;
            }
            // A cycle among page procedures: neither a yes nor a no; the others decide.
            if !seen.insert(c.id.as_str()) {
                continue;
            }
            if !is_page_procedure_rec(c, "rec") {
                return (false, false);
            }
            let (ok, r) = go(ctx, c, seen);
            if !ok {
                return (false, false);
            }
            rooted |= r;
        }
        (true, rooted)
    }
    go(ctx, routine, &mut HashSet::from([routine.id.as_str()])) == (true, true)
}

/// Whether `caller` loads, replaces or hands on its `Rec` before call site `cs` on a path that
/// reaches it (sol r3: a `Get` on a branch that exits does not): textually before, and the walk
/// from an unloaded `Rec` finds it may be loaded where the call runs.
fn rec_set_before(ctx: &DetectorContext, caller: &ModelRoutine, cs: &PCallSite) -> bool {
    let at = &cs.source_anchor;
    let textual = caller.record_operations.iter().any(|o| {
        RECORD_LOAD_OPS.contains(&o.op.as_str())
            && o.record_variable_name.eq_fold_identifier("rec")
            && before_anchor(&o.source_anchor, at)
    }) || record_loaded_by_call_before(caller, ctx, "rec", at)
        || bare_rec_assignments(caller).any(|a| before_anchor(a, at));
    textual && rec_may_be_loaded_at_call(caller, ctx, &cs.id)
}

/// Whether the routine's `Rec` is the object's implicit one (no declared `Rec` shadows it).
fn implicit_rec(routine: &ModelRoutine) -> bool {
    routine
        .record_variables
        .iter()
        .any(|rv| rv.is_implicit_rec && rv.name.eq_fold_identifier("rec"))
}
