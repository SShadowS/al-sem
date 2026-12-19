//! D10 — self-modifying loop. Port of al-sem
//! `src/detectors/d10-self-modifying-loop.ts`.
//!
//! Detects a mutating op (`Modify`, `ModifyAll`, `Validate`, `Delete`,
//! `DeleteAll`, `Rename`) on the SAME record variable that is driving the loop cursor
//! (identified via `Next()` inside the loop body). The cursor's snapshot may
//! be corrupted when the iterating record is mutated inside its own loop.
//!
//! Within-detector sort by `compareStrings(a.id, b.id)` (byte order).
//!
//! G-13: ops whose record is `Known(true)` TEMPORARY are skipped — an
//! in-memory cursor self-modify is safe (cursor corruption only applies to
//! physical SQL cursors). Mirrors the d33 temp gate. Physical/Unknown keep
//! firing (suppression-direction safe).
//!
//! ENG-720 (CentralGauge Q-6): only the writes that move the record in the loop's order fire,
//! as measured on BC 28.4 Linux (/work/.al-sem/engine-notes/eng720/probe/RESULTS.md; to be
//! confirmed on a Windows Cronus): a field of the key the loop walks (the whole key its
//! `SetCurrentKey` selects, its arguments, the primary key), a primary-key field before `Modify`
//! (a runtime error), `Rename`, `DeleteAll`, `ModifyAll` of a filter or key field. A field that
//! only leaves the filter, `Delete`, and `ModifyAll` of a plain field are safe and do not fire.
//! Whatever the engine cannot see keeps the old firing: the key of a parameter, global or
//! implicit `Rec` (the caller's), a record passed to a call or copied, writes inside a `with`,
//! a trigger or subscriber that makes calls ([`Risk::KeyUnknown`], [`Risk::WritesUnknown`]).

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::field_writers::field_key;
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{FieldAccessKind, PAnchor, PCallee};
use crate::program::model::calls::CallEdge;
use crate::program::model::taxonomy::DispatchKind;
use crate::program::model::workspace::{
    Model, ModelRecordOperation, ModelRoutine, ModelTable, table_by_id_preferring_real,
};
use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeSet, HashMap};

pub(crate) const DETECTOR: &str = "d10-self-modifying-loop";

// Rename moves the driving record to a new key, the strongest self-modify.
const MUTATING_OPS: &[&str] = &[
    "Modify",
    "ModifyAll",
    "Validate",
    "Delete",
    "DeleteAll",
    "Rename",
];

/// ENG-720: why a write to the iterating record inside its own loop disturbs the cursor, measured
/// on BC 28.4 Linux (/work/.al-sem/engine-notes/eng720/probe/RESULTS.md; to be confirmed on a
/// Windows Cronus). `Next()` continues from the cursor's position in the CURRENT key's order: a
/// field that only leaves the filter is safe (S2, T2, S9), a field of the current key moves the
/// row (S3, T3: 999 of 1000 rows skipped; T11: the key's second member too).
enum Risk {
    /// A field of the key the loop walks (or of the primary key) changes.
    KeyField(String),
    /// A primary-key field is assigned, then `Modify`: a runtime error (S8).
    PrimaryKey(String),
    /// `ModifyAll` of a field the loop filters on: the whole set leaves the filter (S7).
    ModifyAllFiltered(String),
    Rename,
    DeleteAll,
    /// The engine cannot see which key the loop walks.
    KeyUnknown(&'static str),
    /// The loop body re-reads, re-filters or advances its own record (`Get`, `Find`, `Reset`,
    /// `SetRange`, a second `Next`, ...): not measured (ENG-726), so it keeps the old firing.
    Repositions(String),
    /// The engine cannot see which fields change.
    WritesUnknown(&'static str),
}

impl Risk {
    fn root_cause(&self, routine: &str, op: &str, var: &str) -> String {
        let safe = "a field that only leaves the loop's filter is safe";
        match self {
            Risk::KeyField(f) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop after \
                 changing {f}, a field of the key the loop walks: Next() continues from the \
                 record's new position, so rows are skipped or visited again ({safe})."
            ),
            Risk::PrimaryKey(f) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop after \
                 changing {f}, a primary key field: Modify finds no record with the new key \
                 (a runtime error); use Rename, outside the loop."
            ),
            Risk::ModifyAllFiltered(f) => format!(
                "{routine} runs ModifyAll on {f}, a field the loop over {var} filters on, inside \
                 that loop: every record leaves the filter, so the loop ends after one record."
            ),
            Risk::Rename => format!(
                "{routine} renames the iterating record {var} inside its own loop: the record \
                 moves to its new key and Next() continues from there, so rows are skipped or \
                 visited again ({safe})."
            ),
            Risk::DeleteAll => format!(
                "{routine} runs DeleteAll on the iterating record {var} inside its own loop: \
                 the set the loop walks is deleted, so the loop ends after one record."
            ),
            Risk::Repositions(by) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 loop also runs {by} on {var}: Next() continues from wherever that leaves the \
                 cursor, so rows may be skipped or visited again."
            ),
            Risk::KeyUnknown(why) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 engine cannot see which key the loop walks ({why}): a change to a field of \
                 that key makes Next() skip rows or visit them again ({safe})."
            ),
            Risk::WritesUnknown(why) => format!(
                "{routine} runs {op} on the iterating record {var} inside its own loop, and the \
                 engine cannot see which fields change ({why}): a change to a field of the key \
                 the loop walks makes Next() skip rows or visit them again ({safe})."
            ),
        }
    }
}

/// Whether `a` lies within `outer` (same source unit, by line and column).
fn within(a: &PAnchor, outer: &PAnchor) -> bool {
    a.source_unit_id == outer.source_unit_id
        && (a.start_line, a.start_column) >= (outer.start_line, outer.start_column)
        && (a.end_line, a.end_column) <= (outer.end_line, outer.end_column)
}

/// The field id (`${tableId}/${fieldNumber}`) `text` names in `table`: a field name, quoted or
/// not, or one qualified by a record (`Line."Posting Date"`). `None` when it names none.
fn field_id(table: &ModelTable, text: &str) -> Option<String> {
    let find = |name: &str| {
        let k = field_key(name);
        table
            .fields
            .iter()
            .find(|f| field_key(&f.name) == k)
            .map(|f| f.id.clone())
    };
    let t = text.trim();
    find(t).or_else(|| {
        // A qualifier before the last `.` outside quotes.
        let mut quoted = false;
        let mut dot = None;
        for (i, c) in t.char_indices() {
            match c {
                '"' => quoted = !quoted,
                '.' if !quoted => dot = Some(i),
                _ => {}
            }
        }
        dot.and_then(|i| find(&t[i + 1..]))
    })
}

/// What d10 reads of the model besides the routine (ENG-720).
struct Cx<'m> {
    tables: HashMap<&'m str, &'m ModelTable>,
    routines: HashMap<&'m str, &'m ModelRoutine>,
    /// The trigger and table-event edges of each record operation, by (routine, operation).
    effects: HashMap<(&'m str, &'m str), Vec<&'m CallEdge>>,
    /// Tables whose triggers are not all seen (declared or extended by an app loaded from
    /// symbols only), by folded table id.
    unseen_triggers: std::collections::HashSet<String>,
    /// The apps loaded from symbols only that declare a codeunit: their subscribers are not seen.
    unseen_code_apps: Vec<&'m str>,
    /// Which app sees which (`None`: a model without a program build, where every app counts).
    scope: Option<&'m crate::program::model::symbol_table::TableScope>,
}

/// Whether code the engine cannot read may run when a record of `table` is validated or modified:
/// a trigger of an app loaded from symbols only, or a subscriber in such an app that can see the
/// table's app.
fn effects_unseen(cx: &Cx<'_>, table: &ModelTable) -> bool {
    cx.unseen_triggers.contains(&table.id.fold_identifier())
        || cx
            .unseen_code_apps
            .iter()
            .any(|app| cx.scope.is_none_or(|s| s.sees(app, &table.app_guid)))
}

/// Whether call site argument `text` is the record variable `var` or one of its fields.
fn names_var(text: &str, var: &str) -> bool {
    let t = text.trim().fold_identifier();
    t == var
        || t.strip_prefix(var)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// ENG-720: the record operation ids of `var` in `r`, to tell a record method from a call to a
/// procedure of the record's table.
fn record_op_ids<'m>(r: &'m ModelRoutine, var: &str) -> BTreeSet<&'m str> {
    r.record_operations
        .iter()
        .filter(|o| o.record_variable_name.fold_identifier() == var)
        .map(|o| o.id.as_str())
        .collect()
}

/// Whether a call site in `r` takes `var`: as an argument (the record or one of its fields:
/// `Clear(R)`, `Evaluate(R.Amount, ..)`, a by-`var` setup call), or as the receiver of a procedure
/// of its table (`R.UpdateAmounts()`), which may set its key or change any field.
fn a_call_takes(r: &ModelRoutine, var: &str) -> bool {
    let ops = record_op_ids(r, var);
    r.call_sites.iter().any(|c| {
        c.argument_texts.iter().any(|a| names_var(a, var))
            || matches!(&c.callee, PCallee::Member { receiver, .. }
                    if receiver.fold_identifier() == var
                        && !ops.contains(c.operation_id.as_str())
                        && !ops.contains(c.id.as_str()))
    })
}

/// The fields of the key `var`'s loop walks, plus the primary key, as field ids: every member of
/// each table key its `SetCurrentKey` arguments start (the union over the routine: sequential calls
/// and `Reset` need no path, the primary key being in it anyway), and the arguments themselves.
/// `Err` when the engine cannot know it.
fn watched_set(
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
) -> Result<BTreeSet<String>, &'static str> {
    let rv = r
        .record_variables
        .iter()
        .find(|rv| rv.name.fold_identifier() == var)
        .ok_or("the record variable is not known")?;
    // The routine's own variable list holds the scope (`ModelRecordVariable::scope` is not
    // filled in): only a local's key is set in this routine.
    let local = r
        .variables
        .find(|v| v.name.fold_identifier() == var)
        .is_some_and(|v| v.scope.as_deref() == Some("local"));
    if rv.is_parameter || rv.is_implicit_rec || rv.is_receiver || !local {
        return Err("the caller sets it");
    }
    for o in r
        .record_operations
        .iter()
        .filter(|o| o.record_variable_name.fold_identifier() == var)
    {
        // `Copy` carries the source's key (T13); `R := Other` does not (T12).
        if matches!(
            o.op.as_str(),
            "Copy" | "SetView" | "CopyFilters" | "FilterGroup"
        ) {
            return Err("the record copies another record's key or view");
        }
    }
    if a_call_takes(r, var) {
        return Err("the record is passed to a call");
    }
    let key_ids =
        |k: &crate::program::model::workspace::ModelKey| -> Result<Vec<String>, &'static str> {
            if k.conditional {
                return Err("a key differs between builds");
            }
            k.resolved()
                .map(|v| v.into_iter().map(str::to_string).collect())
                .ok_or("a key member does not resolve")
        };
    let pk = table.keys.first().ok_or("the table's keys are not known")?;
    let mut out: BTreeSet<String> = key_ids(pk)?.into_iter().collect();
    for o in r
        .record_operations
        .iter()
        .filter(|o| o.op == "SetCurrentKey" && o.record_variable_name.fold_identifier() == var)
    {
        let args = o
            .field_arguments
            .as_ref()
            .ok_or("a SetCurrentKey field is not a literal")?;
        let mut ids = Vec::with_capacity(args.len());
        for a in args {
            ids.push(field_id(table, a).ok_or("a SetCurrentKey field does not resolve")?);
        }
        for k in &table.keys {
            let members = key_ids(k);
            let starts = match &members {
                Ok(m) => m.len() >= ids.len() && m[..ids.len()] == ids[..],
                // A key that does not resolve may be the one selected.
                Err(_) => k.members.len() >= ids.len(),
            };
            if starts {
                out.extend(members?);
            }
        }
        out.extend(ids);
    }
    Ok(out)
}

/// The literal filter fields `var` is filtered on anywhere in `r` (`SetRange`/`SetFilter`), as field
/// ids. `Err` when the engine cannot know them.
fn filter_fields(
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
) -> Result<BTreeSet<String>, &'static str> {
    let mut out = BTreeSet::new();
    for o in r.record_operations.iter().filter(|o| {
        matches!(o.op.as_str(), "SetRange" | "SetFilter")
            && o.record_variable_name.fold_identifier() == var
    }) {
        let f = o
            .field_arguments
            .as_ref()
            .and_then(|a| a.first())
            .ok_or("a filter field is not a literal")?;
        out.insert(field_id(table, f).ok_or("a filter field does not resolve")?);
    }
    Ok(out)
}

/// The fields the triggers and subscribers that `op` runs write on its record (ENG-720: an
/// `OnValidate` in the table or an extension, `OnBefore/AfterValidateEvent`, `OnModify`,
/// `OnBeforeModifyEvent`), as field ids. `Err` when one may change anything: a call inside it, a
/// `with`, a target the engine has no body for.
fn effect_writes(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    table: &ModelTable,
) -> Result<BTreeSet<String>, &'static str> {
    if effects_unseen(cx, table) {
        return Err("a trigger or subscriber loaded from symbols only may run");
    }
    let mut out = BTreeSet::new();
    let Some(edges) = cx.effects.get(&(r.id.as_str(), op.id.as_str())) else {
        return Ok(out);
    };
    for e in edges {
        let t =
            e.to.as_deref()
                .and_then(|to| cx.routines.get(to))
                .ok_or("a trigger or subscriber it runs is not known")?;
        if !t.body_available || t.parse_incomplete || t.names_opaque {
            return Err("a trigger or subscriber it runs cannot be read");
        }
        if !t.call_sites.is_empty() {
            return Err("a trigger or subscriber it runs makes calls");
        }
        for (fa, _) in t.field_access_sites() {
            if matches!(
                fa.access,
                FieldAccessKind::Write | FieldAccessKind::ReadWrite
            ) && fa.record_variable_name.fold_identifier() == "rec"
            {
                out.insert(
                    field_id(table, &fa.field_name)
                        .ok_or("a field a trigger writes does not resolve")?,
                );
            }
        }
    }
    Ok(out)
}

/// The fields the loop body (`scope`) changes on `var`, as (field id, name as written): its
/// assignments (direct or through the implicit record), each `Validate`'s field, and the writes
/// of the triggers and subscribers its `Validate`/`Modify`/`ModifyAll` run. `Err` when the engine
/// cannot see them all.
fn changed_fields(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    var: &str,
    table: &ModelTable,
    scope: &PAnchor,
) -> Result<Vec<(String, String)>, &'static str> {
    if r.names_opaque {
        return Err("the routine uses `with`");
    }
    // A call taking the record or a field of it (`Evaluate(R.F, ..)`, `Clear(R)`) is ruled out
    // already: `watched_set` reads the key as not known for any such call in the routine.
    if r.var_assignments
        .iter()
        .any(|a| a.lhs_name.fold_identifier() == var && within(&a.source_anchor, scope))
    {
        return Err("the record is assigned as a whole");
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |id: String, name: &str| {
        if !out.iter().any(|(i, _)| *i == id) {
            out.push((id, name.to_string()));
        }
    };
    for (fa, _) in r.field_access_sites() {
        if matches!(
            fa.access,
            FieldAccessKind::Write | FieldAccessKind::ReadWrite
        ) && fa.record_variable_name.fold_identifier() == var
            && within(&fa.source_anchor, scope)
        {
            let id = field_id(table, &fa.field_name).ok_or("a field it writes does not resolve")?;
            push(id, &fa.field_name);
        }
    }
    for o in r.record_operations.iter().filter(|o| {
        o.record_variable_name.fold_identifier() == var && within(&o.source_anchor, scope)
    }) {
        match o.op.as_str() {
            "Init" | "TransferFields" | "Copy" | "Clear" => {
                return Err("the record is reset or copied in the loop");
            }
            "Validate" => {
                let f = o
                    .field_arguments
                    .as_ref()
                    .and_then(|a| a.first())
                    .ok_or("a Validate field is not a literal")?;
                push(
                    field_id(table, f).ok_or("a Validate field does not resolve")?,
                    f,
                );
            }
            _ => {}
        }
        if matches!(o.op.as_str(), "Validate" | "Modify" | "ModifyAll") {
            for id in effect_writes(cx, r, o, table)? {
                let name = table.field_name(&id).unwrap_or(&id).to_string();
                push(id, &name);
            }
        }
    }
    Ok(out)
}

/// ENG-720: the risk of mutating op `op` on the driving record `var` inside the loop at `scope`,
/// or `None` when the measured rule says it is safe.
fn risk_of(
    cx: &Cx<'_>,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    var: &str,
    scope: &PAnchor,
) -> Option<Risk> {
    match op.op.as_str() {
        // S4, T10: deleting the current record leaves the cursor in place, so `Delete` reads as
        // `Modify` below: it fires only when the loop moved the record's key fields first.
        "DeleteAll" => return Some(Risk::DeleteAll),
        "Rename" => return Some(Risk::Rename),
        _ => {}
    }
    // The loop body moves or re-filters its own record: not measured (ENG-726), keep firing. The
    // loop's own advance is the `Next` in its `until` condition.
    if let Some(o) = r.record_operations.iter().find(|o| {
        o.record_variable_name.fold_identifier() == var
            && within(&o.source_anchor, scope)
            && (matches!(
                o.op.as_str(),
                "Get"
                    | "Find"
                    | "FindFirst"
                    | "FindLast"
                    | "FindSet"
                    | "Reset"
                    | "SetRange"
                    | "SetFilter"
                    | "SetCurrentKey"
                    | "SetView"
                    | "CopyFilters"
                    | "FilterGroup"
                    | "Copy"
            ) || (o.op == "Next" && !o.in_until_condition))
    }) {
        return Some(Risk::Repositions(o.op.clone()));
    }
    let Some(table) = op.table_id.as_deref().and_then(|t| cx.tables.get(t)) else {
        return Some(Risk::KeyUnknown("the record's table is not known"));
    };
    let pk: BTreeSet<String> = table
        .keys
        .first()
        .and_then(|k| k.resolved())
        .map(|v| v.into_iter().map(str::to_string).collect())
        .unwrap_or_default();
    if op.op == "ModifyAll" {
        let Some(f) = op.modify_all_field.as_deref() else {
            return Some(Risk::WritesUnknown(
                "the field ModifyAll sets is not a literal",
            ));
        };
        let Some(id) = field_id(table, f) else {
            return Some(Risk::WritesUnknown(
                "the field ModifyAll sets does not resolve",
            ));
        };
        // T8 vs S7: a plain field is safe; a filter field takes the whole set out of the filter.
        match filter_fields(r, var, table) {
            Ok(filters) if filters.contains(&id) => return Some(Risk::ModifyAllFiltered(f.into())),
            Ok(_) => {}
            Err(why) => return Some(Risk::KeyUnknown(why)),
        }
        let watched = match watched_set(r, var, table) {
            Ok(w) => w,
            Err(why) => return Some(Risk::KeyUnknown(why)),
        };
        if watched.contains(&id) {
            return Some(Risk::KeyField(f.into()));
        }
        return match effect_writes(cx, r, op, table) {
            Ok(w) => w
                .iter()
                .find(|id| watched.contains(*id))
                .map(|id| Risk::KeyField(table.field_name(id).unwrap_or(id).to_string())),
            Err(why) => Some(Risk::WritesUnknown(why)),
        };
    }
    // `Modify` / `Validate`.
    let watched = match watched_set(r, var, table) {
        Ok(w) => w,
        Err(why) => return Some(Risk::KeyUnknown(why)),
    };
    let changed = match changed_fields(cx, r, var, table, scope) {
        Ok(c) => c,
        Err(why) => return Some(Risk::WritesUnknown(why)),
    };
    if op.op == "Modify"
        && let Some((_, name)) = changed.iter().find(|(id, _)| pk.contains(id))
    {
        return Some(Risk::PrimaryKey(name.clone()));
    }
    changed
        .iter()
        .find(|(id, _)| watched.contains(id))
        .map(|(_, name)| Risk::KeyField(name.clone()))
}

pub fn detect_d10(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_temp_record = 0u64;
    let mut skipped_measured_safe = 0u64;
    let cx = Cx {
        tables: table_by_id_preferring_real(&ws.tables),
        routines: ws.routines.iter().map(|r| (r.id.as_str(), r)).collect(),
        effects: {
            let mut m: HashMap<(&str, &str), Vec<&CallEdge>> = HashMap::new();
            for e in &resolved.calls.edges {
                if matches!(
                    e.dispatch_kind,
                    DispatchKind::ImplicitTrigger | DispatchKind::TableEvent
                ) {
                    m.entry((e.from.as_str(), e.operation_id.as_str()))
                        .or_default()
                        .push(e);
                }
            }
            m
        },
        // Always built for every model (`ProgramEvents::unseen`): d10 declares no need for it.
        unseen_triggers: resolved
            .events
            .unseen
            .unseen_triggers
            .iter()
            .map(|(t, _)| t.id().fold_identifier())
            .collect(),
        unseen_code_apps: resolved
            .events
            .unseen
            .unseen_code_apps()
            .map(|a| a.guid.as_str())
            .collect(),
        scope: resolved.table_scope.as_deref(),
    };

    for routine in &ws.routines {
        // roleOf(routine) !== "primary" → skip. Source-only: every routine is
        // primary, so this never skips (mirrors al-sem semantics).
        if !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            skipped_parse_incomplete += 1;
            continue;
        }
        candidates_considered += 1;

        // Map loopId → record variable that drives the loop.
        // We use Next() as the signal: it is always emitted inside the repeat/until body
        // (loopStack is non-empty), whereas FindSet/FindFirst appear in the `if` guard
        // before the `repeat` keyword and therefore have loopStack === [].
        let mut loop_driver: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for op in &routine.record_operations {
            if op.op != "Next" {
                continue;
            }
            let loop_id = op.loop_stack.last().cloned();
            let Some(loop_id) = loop_id else { continue };
            loop_driver
                .entry(loop_id)
                .or_insert_with(|| op.record_variable_name.fold_identifier());
        }

        for op in &routine.record_operations {
            if !MUTATING_OPS.contains(&op.op.as_str()) {
                continue;
            }
            let loop_id = op.loop_stack.last().cloned();
            let Some(loop_id) = loop_id else { continue };
            let driver = match loop_driver.get(&loop_id) {
                Some(d) => d.clone(),
                None => continue,
            };
            if op.record_variable_name.fold_identifier() != driver {
                continue;
            }

            // G-13: skip Known(true) TEMPORARY records — no SQL cursor to
            // corrupt when the iterating record is in-memory (same gate as d33).
            if super::is_known_temp(op, routine) {
                skipped_temp_record += 1;
                continue;
            }
            // G-19: a ParameterDependent record (keyword-less by-var param)
            // whose `(routine, param)` is CLOSED-WORLD PROVEN temp — a `local`
            // routine all of whose resolved callers pass a Known(true) temp —
            // is treated exactly like Known(true). Any unproven PD keeps firing.
            if crate::engine::l5::closed_world_temp::pd_state_proven_temp(
                op.temp_state.get(routine),
                &routine.id,
                &ctx.closed_world_temp_params,
            ) {
                skipped_temp_record += 1;
                continue;
            }

            let loop_node = routine.loops.iter().find(|l| l.id == loop_id);
            // ENG-720: only a write that moves the record in the loop's order (measured).
            let risk = match loop_node {
                Some(l) => risk_of(&cx, routine, op, &driver, &l.source_anchor),
                None => Some(Risk::WritesUnknown("the loop is not known")),
            };
            let Some(risk) = risk else {
                skipped_measured_safe += 1;
                continue;
            };

            let mut path: Vec<EvidenceStep> = Vec::new();
            if let Some(l) = loop_node {
                path.push(EvidenceStep {
                    routine_id: routine.id.clone(),
                    operation_id: None,
                    callsite_id: None,
                    loop_id: Some(l.id.clone()),
                    source_anchor: anchor_of(&l.source_anchor, routine),
                    note: format!("{} loop iterating {}", l.loop_type, op.record_variable_name),
                });
            }
            path.push(EvidenceStep {
                routine_id: routine.id.clone(),
                operation_id: Some(op.id.clone()),
                callsite_id: None,
                loop_id: None,
                source_anchor: anchor_of(&op.source_anchor, routine),
                note: format!("{} on iterating record {}", op.op, op.record_variable_name),
            });

            let id = format!("d10/{}/{}", routine.id, op.id);
            let root_cause_key = id.clone();

            let affected_objects = vec![routine.object_id.clone()];
            let affected_tables: Vec<String> = match &op.table_id {
                Some(t) => vec![t.clone()],
                None => Vec::new(),
            };

            let confidence: FindingConfidence = to_confidence(&[], "likely");

            let root_cause = risk.root_cause(&routine.name, &op.op, &op.record_variable_name);

            let mut finding = Finding {
                id,
                root_cause_key,
                detector: DETECTOR.to_string(),
                title: "Self-modifying loop".into(),
                root_cause,
                severity: "high".to_string(),
                confidence,
                primary_location: anchor_of(&op.source_anchor, routine),
                evidence_path: path,
                additional_paths: None,
                affected_objects: id_list(affected_objects),
                affected_tables: id_list(affected_tables),
                fix_options: vec![FixOption {
                    description: "Collect the keys first, then iterate a fresh recordset to \
                                  perform the modifications; or use ModifyAll with a filter."
                        .into(),
                    safety: "medium".into(),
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
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("tempRecord", skipped_temp_record);
    stats.add_skip("measuredSafe", skipped_measured_safe);
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}
