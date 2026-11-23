//! ENG-179: ONE answer, for d11 (Modify without Get) and d21 (read without load), to "does this
//! record operation's record need a load of its own in this routine?". The two detectors had their
//! own copies of the skips and drifted: d21 never got d11's caller-owned `Rec` skip (#299), so on
//! CDO its default-scope findings were mostly the implicit `Rec` of a table procedure (the caller's
//! record) -- 16 of 22 sampled `CalcFields` findings.
//!
//! The answer, checked in this order (the last one only for operations that would otherwise be
//! reported, so its counter means what it says):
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
//!   current record, handed by the page's own triggers and actions) or of a `TableNo` codeunit's
//!   `OnRun` (the record handed to `Codeunit.Run`), unless the routine replaced
//!   it itself (a bare `Rec := Other`, [`bare_rec_assignments`]) before the operation.
//! - [`NoLoadNeeded::GlobalLoadedElsewhere`]: a global record some routine of its object may load
//!   ([`GlobalLoads`], the object-wide rule): its state is the object's. A global nothing in its
//!   object ever loads is still reported.
//!
//! The copy rule asks the same question of a copy's source (`Cust := Rec` on a page, a copy of a
//! global its object loads), and a table procedure called ON the record that loads its own `Rec`
//! is a loading call (`detectors::call_site_loads`).

use std::collections::HashSet;

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::may_load::{call_may_load, record_may_be_loaded_at};
use crate::engine::l5::detectors::{
    RECORD_LOAD_OPS, bare_rec_assignments, before_anchor, is_platform_loaded_trigger_rec,
    is_table_receiver_rec, record_loaded_by_assignment_before, record_loaded_by_call_before,
};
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
}

/// The globals each object touches in a way that may leave them loaded (ENG-179 (c), the
/// object-wide rule): a load or `TransferFields` on it, a whole assignment to it, a call that is
/// handed it or is called on it, in ANY routine of the object. A global nothing in its object
/// ever loads stays a finding ("nobody ever loads this global"). Built once per detector run.
pub(crate) struct GlobalLoads(HashSet<(String, String)>);

impl GlobalLoads {
    pub(crate) fn build(routines: &[ModelRoutine], ctx: &DetectorContext) -> Self {
        let mut set = HashSet::new();
        for r in routines {
            for g in r
                .variables
                .iter()
                .filter(|v| v.scope.as_deref() == Some("global"))
            {
                let g = g.name.fold_identifier();
                let touched = r.record_operations.iter().any(|o| {
                    (RECORD_LOAD_OPS.contains(&o.op.as_str()) || o.op == "TransferFields")
                        && o.record_variable_name.fold_identifier() == g
                }) || r
                    .var_assignments
                    .iter()
                    .any(|a| a.lhs_name == g && !a.lhs_is_member)
                    || r.call_sites.iter().any(|c| call_may_load(ctx, c, &g));
                if touched {
                    set.insert((r.object_id.clone(), g));
                }
            }
        }
        Self(set)
    }

    /// Whether `v` (lowercased) names a global of `routine`'s object (no parameter or local
    /// shadows it) that its object may load.
    fn loaded_elsewhere(&self, routine: &ModelRoutine, v: &str) -> bool {
        routine
            .variables
            .iter()
            .any(|mv| mv.scope.as_deref() == Some("global") && mv.name.fold_identifier() == v)
            && self.0.contains(&(routine.object_id.clone(), v.to_string()))
    }
}

/// See the module doc. `None`: the record may never have been loaded where `op` runs.
pub(crate) fn no_load_needed(
    routine: &ModelRoutine,
    ctx: &DetectorContext,
    op: &ModelRecordOperation,
    globals: &GlobalLoads,
) -> Option<NoLoadNeeded> {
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
    // ENG-179 (a): a copy's source asks the same question (`Cust := Rec` on a page).
    let owned = |v: &str| {
        is_dataitem_row_rec(routine, v)
            || ((is_table_receiver_rec(routine, v)
                || is_page_procedure_rec(routine, v)
                || is_run_rec(routine, v))
                && bare_rec_assignments(routine).next().is_none())
            || globals.loaded_elsewhere(routine, v)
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
        || is_page_procedure_rec(routine, name)
        || is_run_rec(routine, name))
        && !bare_rec_assignments(routine).any(|a| before_anchor(a, &op.source_anchor))
    {
        return Some(NoLoadNeeded::CallerOwned);
    }
    if globals.loaded_elsewhere(routine, &var) {
        return Some(NoLoadNeeded::GlobalLoadedElsewhere);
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

/// Whether the routine's `Rec` is the object's implicit one (no declared `Rec` shadows it).
fn implicit_rec(routine: &ModelRoutine) -> bool {
    routine
        .record_variables
        .iter()
        .any(|rv| rv.is_implicit_rec && rv.name.eq_fold_identifier("rec"))
}
