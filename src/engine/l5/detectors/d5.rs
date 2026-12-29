//! D5 — loop-and-Modify could be ModifyAll. Port of al-sem
//! `src/detectors/d5-set-based-opportunity.ts`.
//!
//! Detects a repeat/until loop whose only DB write is exactly one `Modify` on
//! the iterating record variable (identified via `Next()` inside the loop), no
//! callSites inside the loop, and all other ops are filter/load-state setters.
//!
//! ENG-758: and only when a set-based `ModifyAll` per field could do the same
//! work ([`judge`]): every row gets the SAME values (constants, or locals and
//! by-value parameters the loop does not change, fields of another record), the loop does nothing else per
//! row, an optional guard is a filter on fields the loop does not write, and the
//! set is the whole set a `FindSet` started. The loop body comes from
//! `ModelRoutine::loop_row_work` (`program::body::loop_row_work`).
//!
//! Within-detector sort by `compareStrings(a.id, b.id)` (byte order).

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::detectors::{is_known_temp, whole_set_advance, whole_set_break};
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::PLoop;
use crate::program::body::features::{PAnchor, PCFNNode, PCallSite, PCallee};
use crate::program::body::loop_row_work::{
    CmpOp, Entry, GuardLeaf, RowWork, SESSION_VALUES, Step, Target, Value,
};
use crate::program::model::calls::CallEdge;
use crate::program::model::taxonomy::Resolution;
use crate::program::model::workspace::{
    FieldOf, ModelField, ModelRecordOperation, ModelRecordVariable, ModelTable,
    table_by_id_preferring_real,
};
use crate::program::model::workspace::{Model, ModelRoutine};
use al_syntax::IdentifierFoldExt;

pub(crate) const DETECTOR: &str = "d5-set-based-opportunity";

/// Ops that are allowed alongside a Modify without disqualifying the pattern.
const ALLOWED_OTHER_OPS: &[&str] = &[
    "SetRange",
    "SetFilter",
    "SetLoadFields",
    "AddLoadFields",
    "SetCurrentKey",
    "Next",
];

fn anchor_of_loop(l: &PLoop, routine: &ModelRoutine) -> crate::engine::l5::finding::SourceAnchor {
    // Delegate to the shared helper — PLoop.source_anchor is a PAnchor.
    anchor_of(&l.source_anchor, routine)
}

pub fn detect_d5(resolved: &Model, ctx: &DetectorContext) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_other = 0u64;
    let mut skipped_traversal = 0u64;
    // ENG-758: one entry per loop [`judge`] refused, under its first failing reason.
    let mut stats_skip: Vec<&'static str> = Vec::new();
    let jcx = JudgeCx::new(resolved);

    for routine in &ws.routines {
        // roleOf(routine) !== "primary" → skip. Source-only: every routine is
        // primary, so this never skips (mirrors al-sem semantics).
        if !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            continue;
        }
        candidates_considered += 1;
        let findings_before = findings.len();

        // Map loopId → record variable that drives the loop (identified via Next()).
        // Next() is always emitted inside the loop body (loopStack non-empty);
        // FindSet/FindFirst appear in the `if` guard before `repeat` (loopStack=[]).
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
                .or_insert_with(|| al_syntax::fold_identifier(&op.record_variable_name));
        }

        for loop_info in &routine.loops {
            let driver = match loop_driver.get(&loop_info.id) {
                Some(d) => d.clone(),
                None => continue,
            };

            // All record ops inside this loop.
            let ops_in_loop: Vec<_> = routine
                .record_operations
                .iter()
                .filter(|op| op.loop_stack.contains(&loop_info.id))
                .collect();

            // No callSites inside the loop — interprocedural calls could hide DB ops.
            // `Today()` and its like are calls by spelling only ([`SESSION_VALUES`]).
            let callsites_in_loop = routine.call_sites.iter().any(|cs| {
                cs.loop_stack.contains(&loop_info.id) && !reads_session_value(&jcx, routine, cs)
            });
            if callsites_in_loop {
                continue;
            }

            // Must have exactly one Modify on the iterating record variable inside the loop.
            let modify_ops: Vec<_> = ops_in_loop
                .iter()
                .filter(|op| {
                    op.op == "Modify" && op.record_variable_name.fold_identifier() == driver
                })
                .collect();
            if modify_ops.len() != 1 {
                continue;
            }
            let modify = modify_ops[0];

            // All other ops must be filter/load-state setters or Next.
            //
            // This gate is by op NAME and stays exactly as it was: it is what
            // rejects `Delete`/`Insert`/`Validate`/`Get`, and its scope is ALL
            // ops in the loop, not only the driver's.
            let all_allowed = ops_in_loop
                .iter()
                .filter(|op| op.id != modify.id)
                .all(|op| ALLOWED_OTHER_OPS.contains(&op.op.as_str()));
            if !all_allowed {
                continue;
            }

            // issue #21: a name is not enough. `Next(1)` and `Next(2)` share
            // one, and a `SetRange` on a literal differs from one on the
            // current row — so the ops that PASSED the list above still have
            // to be judged by what they do to the traversal. These checks only
            // ever remove candidates.
            //
            // Scoped to the DRIVER's ops: a filter on some other record
            // variable does not change this loop's selected set.
            let Some(advance_id) = whole_set_advance(&ops_in_loop, &driver, loop_info) else {
                skipped_traversal += 1;
                continue;
            };
            let traversal_broken = ops_in_loop.iter().any(|op| {
                op.id != modify.id
                    && op.id != advance_id
                    && op.record_variable_name.fold_identifier() == driver
                    && whole_set_break(op, &loop_info.id).is_some()
            });
            if traversal_broken {
                skipped_traversal += 1;
                continue;
            }

            // ENG-758: whether ModifyAll could do this loop's work.
            let judged = match judge(&jcx, routine, loop_info, &driver, modify, &ops_in_loop) {
                Ok(j) => j,
                Err(why) => {
                    stats_skip.push(why);
                    continue;
                }
            };

            // Find the associated retrieval op for this record variable OUTSIDE the loop
            // (FindSet/FindFirst/FindLast/Find — they live before the repeat with loopStack=[]).
            let retrieval_op = routine.record_operations.iter().find(|op| {
                (op.op == "FindSet"
                    || op.op == "FindFirst"
                    || op.op == "FindLast"
                    || op.op == "Find")
                    && op.record_variable_name.fold_identifier() == driver
                    && op.loop_stack.is_empty()
            });

            // Display name: first op's original casing for this record var.
            let record_var_display = routine
                .record_operations
                .iter()
                .find(|op| op.record_variable_name.fold_identifier() == driver)
                .map(|op| op.record_variable_name.clone())
                .unwrap_or_else(|| driver.clone());

            let id = format!("d5/{}/{}", routine.id, loop_info.id);
            let root_cause_key = id.clone();

            let mut path: Vec<EvidenceStep> = Vec::new();
            if let Some(ret) = retrieval_op {
                path.push(EvidenceStep {
                    routine_id: routine.id.clone(),
                    operation_id: Some(ret.id.clone()),
                    callsite_id: None,
                    loop_id: None,
                    source_anchor: anchor_of(&ret.source_anchor, routine),
                    note: format!("{} on {} — loop entry", ret.op, record_var_display),
                });
            }
            path.push(EvidenceStep {
                routine_id: routine.id.clone(),
                operation_id: None,
                callsite_id: None,
                loop_id: Some(loop_info.id.clone()),
                source_anchor: anchor_of_loop(loop_info, routine),
                note: format!("{} loop on {}", loop_info.loop_type, record_var_display),
            });
            path.push(EvidenceStep {
                routine_id: routine.id.clone(),
                operation_id: Some(modify.id.clone()),
                callsite_id: None,
                loop_id: None,
                source_anchor: anchor_of(&modify.source_anchor, routine),
                note: format!("Modify on {} — consider ModifyAll", record_var_display),
            });

            let affected_objects = vec![routine.object_id.clone()];
            let affected_tables: Vec<String> = match &modify.table_id {
                Some(t) => vec![t.clone()],
                None => Vec::new(),
            };

            let confidence: FindingConfidence = to_confidence(&[], "possible");

            // ENG-758: the measured fact (BC 28.4), with the conditions the code cannot see:
            // database triggers turned on at run time, and subscribers in apps not loaded.
            let guard_text = if judged.guard_fields.is_empty() {
                String::new()
            } else {
                format!(" for the rows where {}", judged.guard_fields.join(", "))
            };
            let root_cause = format!(
                "{} loops over {} and writes the same value to {} on every row{} — a ModifyAll \
                 ({}) on the same filter runs as one SQL statement instead of one per row, on a \
                 database where no installed app subscribes to this table's modify or turns on \
                 database triggers for it (the change log, for example).",
                routine.name,
                record_var_display,
                judged.fields.join(", "),
                guard_text,
                if judged.fields.len() == 1 {
                    "one call"
                } else {
                    "one call per field"
                }
            );

            let mut finding = Finding {
                id,
                root_cause_key,
                detector: DETECTOR.to_string(),
                title: "Loop-and-Modify could be ModifyAll".into(),
                root_cause,
                severity: "info".to_string(),
                confidence,
                primary_location: anchor_of(&modify.source_anchor, routine),
                evidence_path: path,
                additional_paths: None,
                affected_objects: id_list(affected_objects),
                affected_tables: id_list(affected_tables),
                fix_options: vec![FixOption {
                    description: fix_text(&judged).into(),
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
        if findings.len() == findings_before {
            skipped_other += 1;
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("other", skipped_other);
    stats.add_skip("traversal", skipped_traversal);
    let mut by_reason: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
    for why in stats_skip {
        *by_reason.entry(why).or_default() += 1;
    }
    for (why, n) in by_reason {
        stats.add_skip(why, n);
    }
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}

// ── ENG-758: whether ModifyAll could do the loop's work ──────────────────────────────────────

/// What [`judge`] reads besides the routine.
struct JudgeCx<'m> {
    tables: std::collections::HashMap<&'m str, &'m ModelTable>,
    /// Every declaration of each table: `#if` arms may each declare it whole, with other fields
    /// and keys (`tables` holds the last).
    declarations: std::collections::HashMap<&'m str, Vec<&'m ModelTable>>,
    /// The call edges of each call site.
    calls_by_site: std::collections::HashMap<&'m str, Vec<&'m CallEdge>>,
    /// The global-trigger decider (an index over the inventory), built at the first loop that
    /// reaches rule 13.
    triggers: std::cell::OnceCell<crate::program::model::global_triggers::GlobalTriggers<'m>>,
    model: &'m Model,
}

impl<'m> JudgeCx<'m> {
    fn new(model: &'m Model) -> Self {
        let mut calls_by_site: std::collections::HashMap<&str, Vec<&CallEdge>> =
            std::collections::HashMap::new();
        for e in model.calls.kept_edges() {
            calls_by_site
                .entry(e.callsite_id.as_str())
                .or_default()
                .push(e);
        }
        let mut declarations: std::collections::HashMap<&str, Vec<&ModelTable>> =
            std::collections::HashMap::new();
        for t in &model.workspace.tables {
            declarations.entry(t.id.as_str()).or_default().push(t);
        }
        JudgeCx {
            tables: table_by_id_preferring_real(&model.workspace.tables),
            declarations,
            calls_by_site,
            triggers: std::cell::OnceCell::new(),
            model,
        }
    }

    fn declarations(&self, table_id: &str) -> impl Iterator<Item = &'m ModelTable> {
        self.declarations
            .get(table_id)
            .into_iter()
            .flatten()
            .copied()
    }

    /// The field `name_lc` of the table; where its declarations differ, the one d5 refuses.
    fn field(&self, table_id: &str, name_lc: &str) -> Option<&'m ModelField> {
        let is_it = |f: &ModelField| f.name.fold_identifier() == name_lc;
        self.declarations(table_id)
            .flat_map(|t| match t.find_field(is_it) {
                // Each one: two `#if` arms of the table may both declare the name.
                FieldOf::Own(_) => t.fields.iter().filter(|f| is_it(f)).collect(),
                // ENG-1201: in doubt no finding: it may be a call.
                FieldOf::Possible(p) if p.iter().any(|p| p.or_procedure) => Vec::new(),
                FieldOf::Possible(p) => p.iter().map(|p| &p.field).collect(),
                FieldOf::No => Vec::new(),
            })
            .max_by_key(|f| !is_stored(f) || f.is_blob_like)
    }
}

/// What a loop ModifyAll could replace writes, for the finding's text.
struct Judged {
    /// The fields it writes, as the table names them.
    fields: Vec<String>,
    /// The fields its guard filters on, as the table names them (empty: no guard).
    guard_fields: Vec<String>,
}

/// The fix option's text, with the conditions the routine alone does not show: a filter that came
/// in with the record (a parameter, a global, the implicit `Rec`).
fn fix_text(j: &Judged) -> String {
    let mut t = if j.guard_fields.is_empty() {
        "Replace the FindSet+repeat+Modify pattern with ModifyAll on the same filter.".to_string()
    } else {
        "Add the loop's condition as a filter (SetRange/SetFilter) on the same record, in a \
         FilterGroup of its own if the record can already carry a filter on that field, then \
         replace the FindSet+repeat+Modify pattern with ModifyAll."
            .to_string()
    };
    if j.fields.len() > 1 {
        t.push_str(
            " Run the ModifyAll of a field the filter names last: it moves rows \
             out of the filter. If the filter names two of them, keep the loop.",
        );
    }
    t
}

/// Whether one set-based `ModifyAll` per field could do loop `lp`'s work on `driver` (the
/// module doc), or the first reason it could not: a skip key of d5's stats.
fn judge(
    cx: &JudgeCx<'_>,
    r: &ModelRoutine,
    lp: &PLoop,
    driver: &str,
    modify: &ModelRecordOperation,
    ops_in_loop: &[&ModelRecordOperation],
) -> Result<Judged, &'static str> {
    // 1. A Record, not a RecordRef: RecordRef has no ModifyAll.
    let rv = r
        .record_variables
        .iter()
        .find(|v| v.name.fold_identifier() == driver)
        .ok_or("recordref")?;
    let implicit = rv.is_implicit_rec;
    if !implicit
        && !r
            .variables
            .find(|v| v.name.fold_identifier() == driver)
            .is_some_and(|v| is_record_type(&v.declared_type))
    {
        return Err("recordref");
    }
    // 2. `with` rebinds bare names anywhere in the routine.
    if r.names_opaque {
        return Err("opaque");
    }
    // 11. A temporary record is in memory: no round trip to save.
    if is_known_temp(modify, r) {
        return Err("temporary");
    }
    let table = modify
        .table_id
        .as_deref()
        .and_then(|t| cx.tables.get(t).copied())
        .ok_or("table")?;
    // 4. The body, as the walk read it.
    let row = r
        .loop_row_work()
        .at(&lp.source_anchor)
        .ok_or("not-judged")?;
    let return_name = r.loop_row_work().return_name.as_deref();
    let body = match &row.work {
        RowWork::Supported(b) => b,
        RowWork::Unsupported(_) => return Err("shape"),
    };
    let is_driver = |receiver: &Option<String>| match receiver {
        Some(n) => n == driver,
        None => implicit,
    };
    // 3. The set a FindSet (FindFirst, Find('-')) on the driver started, nothing moving the
    // driver between that find and the loop.
    entry_proven(cx, r, lp, driver, rv, row.entry.as_ref(), &is_driver)?;
    // 5. Only the driver's Modify and its whole-set advance in the loop (the caller proved the
    // advance); any other record operation, on the driver or another record, is other work.
    let advance = lp.exhausting_advance.as_ref().map(|(_, id)| id.as_str());
    if ops_in_loop
        .iter()
        .any(|o| o.id != modify.id && Some(o.id.as_str()) != advance)
    {
        return Err("other-cursor");
    }
    // 6, 7, 8, 12. Assignments to the driver's fields, then one Modify, then at most the
    // advance flag.
    let field_of = |name: &str| cx.field(&table.id, name);
    let is_var = |name: &str| {
        return_name == Some(name)
            || r.variables
                .find(|v| v.name.fold_identifier() == name)
                .is_some()
    };
    // A bare name that is a field of the implicit `Rec` (and no variable).
    let bare_field = |name: &str| implicit && !is_var(name) && field_of(name).is_some();
    let mut written: Vec<String> = Vec::new();
    let mut flag: Option<&str> = None;
    let mut modified = false;
    let mut run_trigger = false;
    for step in &body.steps {
        match step {
            Step::Assign {
                target: Target::Var(n),
                value: Value::NextEqZero { receiver },
                compound: false,
            } if modified && is_driver(receiver) => {
                // The flag is the loop's own: a local nothing outside the loop reads. Any other
                // (a `var` parameter, a global, the return value) is a result ModifyAll drops.
                let local = return_name != Some(n.as_str())
                    && r.variables
                        .find(|v| v.name.fold_identifier() == *n)
                        .is_some_and(|v| v.scope.as_deref() == Some("local"));
                if !local || row.flag_read_outside {
                    return Err("flag");
                }
                flag = Some(n.as_str());
            }
            Step::Assign {
                target,
                value,
                compound,
            } => {
                if modified || flag.is_some() {
                    return Err("order");
                }
                let field = match target {
                    Target::Field { root, field } if root == driver => field.as_str(),
                    Target::Var(n) if bare_field(n) => n.as_str(),
                    _ => return Err("other-work"),
                };
                if *compound {
                    return Err("row-dependent");
                }
                let f = field_of(field).ok_or("other-work")?;
                if !is_stored(f) || f.is_blob_like {
                    return Err("field-kind");
                }
                if !written.contains(&f.name) {
                    written.push(f.name.clone());
                }
                let _ = value; // judged below, once every written field is known
            }
            Step::Call {
                receiver,
                method,
                args,
            } if is_driver(receiver) && method == "modify" => {
                if modified || flag.is_some() {
                    return Err("order");
                }
                // RunTrigger omitted or a literal: ModifyAll(true) runs OnModify once per row
                // (measured, ENG-758 probe), so `true` is judged with the table's triggers
                // (rule 13); a non-literal may be either.
                run_trigger = match args.as_slice() {
                    [] | [Value::Bool(false)] => false,
                    [Value::Bool(true)] => true,
                    _ => return Err("run-trigger"),
                };
                modified = true;
            }
            Step::Call { .. } => return Err("other-work"),
        }
    }
    if !modified {
        return Err("order");
    }
    if written.is_empty() {
        return Err("no-assignment");
    }
    // 8. One ModifyAll per field, one after the other: the first may not empty the filter of the
    // next, nor leave two fields of one key half changed (a unique key can reject that; the model
    // does not know which keys are unique).
    let is_written = |name: &str| written.iter().any(|w| w.eq_fold_identifier(name));
    if written
        .iter()
        .filter(|w| filtered_before(r, lp, driver, w))
        .count()
        > 1
    {
        return Err("filter-overlap");
    }
    if cx
        .declarations(&table.id)
        // ENG-1201: in doubt no advice, so a key that the table may have counts.
        .flat_map(|t| t.keys.iter().chain(&t.possible_keys))
        .any(|k| k.members.iter().filter(|m| is_written(m)).count() > 1)
    {
        return Err("shared-key");
    }
    // 9. Every value the same for every row.
    let values = ValueCx {
        cx,
        r,
        driver: rv,
        driver_lc: driver,
        flag,
        return_name,
    };
    let invariant = |v: &Value| values.invariant(v, &bare_field);
    for step in &body.steps {
        if let Step::Assign {
            value,
            target: Target::Field { .. } | Target::Var(_),
            ..
        } = step
            && !matches!(value, Value::NextEqZero { .. })
            && !invariant(value)
        {
            return Err("row-dependent");
        }
    }
    // 10. A guard filters on driver fields the loop does not write and nothing filtered before.
    let mut guard_fields = Vec::new();
    for leaf in body.guard.iter().flatten() {
        let field = match leaf {
            GuardLeaf::Cmp { lhs, rhs, .. } => {
                match (
                    driver_field(lhs, driver, &bare_field),
                    driver_field(rhs, driver, &bare_field),
                ) {
                    (Some(f), None) if invariant(rhs) => f,
                    (None, Some(f)) if invariant(lhs) => f,
                    _ => return Err("row-dependent"),
                }
            }
            GuardLeaf::Truth { value, .. } => {
                driver_field(value, driver, &bare_field).ok_or("row-dependent")?
            }
        };
        let f = field_of(&field).ok_or("row-dependent")?;
        // A FlowField in the loop is blank until CalcFields; as a filter the database computes it.
        if !is_stored(f) {
            return Err("field-kind");
        }
        if is_written(&f.name) {
            return Err("row-dependent");
        }
        // Every row of the open set passes a leaf the filter already implies (ENG-821):
        // `SetRange(F, X)` and `if R.F = X` adds no filter, so it is no guard.
        if leaf_value(leaf).is_some_and(|v| {
            pinned_value(cx, r, lp, driver, rv, &f.name).is_some_and(|p| same_literal(&p, &v))
        }) {
            continue;
        }
        if filtered_before(r, lp, driver, &f.name) {
            return Err("filter-overlap");
        }
        guard_fields.push(f.name.clone());
    }
    // 13. Nothing runs per row on Modify that ModifyAll would also run per row.
    subscribers_unseen(cx, table, run_trigger)?;
    Ok(Judged {
        fields: written,
        guard_fields,
    })
}

/// `Record "X"` (not `RecordRef`, not `RecordId`).
fn is_record_type(declared: &str) -> bool {
    let t = declared.trim().fold_identifier();
    t.strip_prefix("record")
        .is_some_and(|rest| rest.starts_with(' ') || rest.starts_with('"'))
}

/// The driver field `v` names (`R.F`, or a bare field of the implicit `Rec`), folded.
fn driver_field(v: &Value, driver: &str, bare_field: &dyn Fn(&str) -> bool) -> Option<String> {
    match v {
        Value::Field { root, field } if root == driver => Some(field.clone()),
        Value::Var(n) if bare_field(n) => Some(n.clone()),
        _ => None,
    }
}

/// A field the database stores (not a FlowField or a FlowFilter).
fn is_stored(f: &ModelField) -> bool {
    f.field_class != "FlowField" && f.field_class != "FlowFilter"
}

/// Whether only the routine itself reaches record variable `v`: a local or a by-value parameter.
/// Any other (a `var` parameter, a global, the implicit `Rec`) other code can change by itself.
fn is_own(r: &ModelRoutine, v: &ModelRecordVariable) -> bool {
    // The scope is on the variable row: a record row marks only a global's.
    let scope = r
        .variables
        .find(|x| x.name.eq_fold_identifier(&v.name))
        .and_then(|x| x.scope.as_deref());
    !v.is_implicit_rec
        && (scope == Some("local") || scope == Some("parameter") && !is_var_parameter(r, v))
}

fn is_var_parameter(r: &ModelRoutine, v: &ModelRecordVariable) -> bool {
    r.parameters
        .iter()
        .any(|p| p.is_var && p.name.eq_fold_identifier(&v.name))
}

/// What rule 9 of [`judge`] reads.
struct ValueCx<'a, 'm> {
    cx: &'a JudgeCx<'m>,
    r: &'a ModelRoutine,
    driver: &'a ModelRecordVariable,
    driver_lc: &'a str,
    flag: Option<&'a str>,
    return_name: Option<&'a str>,
}

impl ValueCx<'_, '_> {
    /// Whether `v` is the same on every row: a constant, one of the session's values, or built
    /// from locals, by-value parameters, global labels and stored fields of other records. The
    /// loop assigns only driver fields and its advance flag (`judge`), and makes no call, so
    /// each keeps its value across rows.
    fn invariant(&self, v: &Value, bare_field: &dyn Fn(&str) -> bool) -> bool {
        let r = self.r;
        match v {
            Value::Const(_) | Value::Bool(_) => true,
            Value::Var(n) => {
                if n == self.driver_lc
                    || self.flag == Some(n.as_str())
                    || self.return_name == Some(n.as_str())
                    || bare_field(n)
                    || n == "xrec"
                {
                    return false;
                }
                // The first variable of that name in scope (parameters, locals, then globals).
                let Some(var) = r.variables.find(|x| x.name.fold_identifier() == *n) else {
                    // A field of the implicit `Rec` while another record drives the loop.
                    let rec = r.record_variables.iter().find(|v| v.is_implicit_rec);
                    if let Some(rec) = rec
                        && self.field(rec, n).is_some()
                    {
                        return false;
                    }
                    // A platform function written without parentheses, or a name the model does
                    // not know. A user procedure is a call site, refused before `judge`.
                    return self.session_value(n, true);
                };
                match var.scope.as_deref() {
                    Some("local") => true,
                    Some("parameter") => r
                        .parameters
                        .iter()
                        .find(|p| p.name.fold_identifier() == *n)
                        .is_some_and(|p| !p.is_var),
                    // A global or a `var` parameter: only a label (a constant). Rule 13 sees no
                    // code the Modify runs, but a database trigger turned on at run time may
                    // write one.
                    _ => {
                        let t = var.declared_type.trim().fold_identifier();
                        t.starts_with("label") || t.starts_with("textconst")
                    }
                }
            }
            // The platform's: any other call in the loop was refused before `judge`.
            Value::BareCall(n) => self.session_value(n, false),
            Value::Mixed(parts) => parts.iter().all(|p| self.invariant(p, bare_field)),
            Value::Field { root, field } => {
                *root != self.driver_lc
                    && root != "xrec"
                    && r.record_variables
                        .iter()
                        .find(|v| v.name.fold_identifier() == *root)
                        .is_some_and(|v| {
                            self.field(v, field).is_some_and(|f| self.keeps_field(v, f))
                        })
            }
            Value::NextEqZero { .. } | Value::Opaque => false,
        }
    }

    /// A [`SESSION_VALUES`] name no declaration takes; `bare` for `Today`, not `Today()` (whose
    /// binding the resolver gave: `reads_session_value`). Outside a plain codeunit the name may
    /// also be a procedure of the object extended or, with an implicit `Rec` (a page, a table, a
    /// `TableNo` codeunit, a report's data item), of its table. The resolver drops a bare read it
    /// could not bind, so any table's procedure of the name refuses it, and so does a package
    /// that is not loaded, or too old, and may hold one.
    fn session_value(&self, n: &str, bare: bool) -> bool {
        if !SESSION_VALUES.contains(&n) {
            return false;
        }
        let (r, model) = (self.r, self.cx.model);
        if r.object_type == "Codeunit" && !r.record_variables.iter().any(|v| v.is_implicit_rec) {
            return true;
        }
        let inv = model.events.tables();
        let packages_missing = model.dependency_package_not_loaded
            || inv
                .apps
                .iter()
                .any(|a| a.dependency_missing && a.guid.eq_fold_identifier(&r.app_guid));
        let may_be_taken =
            packages_missing || bare && inv.session_names_taken.iter().any(|t| t == n);
        !may_be_taken
    }

    /// The field `name` of record variable `v`'s table; `None` for a RecordRef, an unknown table
    /// or another member.
    fn field(&self, v: &ModelRecordVariable, name: &str) -> Option<&ModelField> {
        self.cx.field(v.table_id.as_deref()?, name)
    }

    /// Whether field `f` of `v`, a record variable other than the driver, keeps its value while
    /// the loop runs. The loop itself does not touch `v`: an operation on it (`other-cursor`), an
    /// assignment to it (`other-work`) and any call are refused. A global or the implicit `Rec`
    /// is refused as a global variable is (a database trigger turned on at run time may write
    /// it); a `var` parameter, when it may be the driver under another name.
    fn keeps_field(&self, v: &ModelRecordVariable, f: &ModelField) -> bool {
        let (r, driver) = (self.r, self.driver);
        let holds = is_own(r, v) || is_var_parameter(r, v) && !may_be_same(r, v, driver);
        holds && is_stored(f) && !f.is_blob_like
    }
}

/// Whether record variables `a` and `b` may be one record: of one table, at least one a `var`
/// parameter (it is whatever the caller passed), and neither the routine's own.
fn may_be_same(r: &ModelRoutine, a: &ModelRecordVariable, b: &ModelRecordVariable) -> bool {
    a.table_id == b.table_id
        && (is_var_parameter(r, a) || is_var_parameter(r, b))
        && !is_own(r, a)
        && !is_own(r, b)
}

/// Rule 3 of [`judge`]: the loop's set is the whole set a find started on the driver.
fn entry_proven(
    cx: &JudgeCx<'_>,
    r: &ModelRoutine,
    lp: &PLoop,
    driver: &str,
    rv: &ModelRecordVariable,
    entry: Option<&Entry>,
    is_driver: &dyn Fn(&Option<String>) -> bool,
) -> Result<(), &'static str> {
    let e = entry.ok_or("entry")?;
    if !is_driver(&e.receiver) {
        return Err("entry");
    }
    // FindLast with a forward Next visits one row; Find('+') too. Find() searches with '='.
    let starts_at_first = match e.method.as_str() {
        "findset" | "findfirst" => true,
        "find" => e.first_arg.as_deref() == Some("-"),
        _ => false,
    };
    if !starts_at_first {
        return Err("entry");
    }
    // The platform's find, not a procedure of the table with its name: the record operation is
    // there, and no call that may run instead of it (ENG-173).
    let at = |a: &PAnchor| (a.start_line, a.start_column) == e.at;
    if !r.record_operations.iter().any(|o| {
        at(&o.source_anchor)
            && o.op.eq_fold_identifier(&e.method)
            && o.record_variable_name.fold_identifier() == driver
    }) || r.call_sites.iter().any(|c| at(&c.source_anchor))
    {
        return Err("entry");
    }
    let from = e.from;
    let to = (lp.source_anchor.start_line, lp.source_anchor.start_column);
    let between = |a: &PAnchor| {
        let at = (a.start_line, a.start_column);
        from <= at && at < to
    };
    // The driver, and any `var` parameter that may be it under another name.
    let names: Vec<String> = r
        .record_variables
        .iter()
        .filter(|v| may_be_same(r, v, rv))
        .map(|v| v.name.fold_identifier())
        .chain([driver.to_string()])
        .collect();
    let is_it = |n: &str| names.contains(&n.fold_identifier());
    // A record operation on the driver moves or changes it. A write to any record can change the
    // driver's table, whose rows the open set and a ModifyAll would then see differently: it may
    // be one of that table, and it runs triggers and subscribers.
    let runs_code = |op: &str| {
        crate::engine::l5::op_classification::is_db_write(op) || op.eq_fold_identifier("Validate")
    };
    if r.record_operations
        .iter()
        .any(|o| between(&o.source_anchor) && (is_it(&o.record_variable_name) || runs_code(&o.op)))
    {
        return Err("entry");
    }
    // A field written into the first row's buffer would be saved for that row only; one read
    // there needs the find the fix removes.
    if r.field_access_sites()
        .any(|(fa, _)| between(&fa.source_anchor) && is_it(&fa.record_variable_name))
    {
        return Err("entry");
    }
    if r.var_assignments
        .iter()
        .any(|a| between(&a.source_anchor) && is_it(&a.lhs_name))
    {
        return Err("entry");
    }
    // A call that may change the record: a method on it (a procedure of its table), or the
    // record given to a call that may write that argument (`RecRef.GetTable(R)` does not). Any
    // call but the platform's may write the driver's table (a `FieldRef.Validate` is a record
    // operation, refused above).
    for c in r.call_sites.iter().filter(|c| between(&c.source_anchor)) {
        if !is_platform_call(cx, r, c) {
            return Err("entry");
        }
        if let PCallee::Member { receiver, .. } = &c.callee
            && (is_it(receiver) || (rv.is_implicit_rec && receiver.is_empty()))
        {
            return Err("entry");
        }
        for (i, a) in c.argument_texts.iter().enumerate() {
            let t = a.trim().fold_identifier();
            let named = names.iter().any(|n| {
                t.strip_prefix(n.as_str())
                    .is_some_and(|x| x.is_empty() || x.starts_with('.'))
            });
            if named && argument_may_change(cx, r, c, i) {
                return Err("entry");
            }
        }
    }
    Ok(())
}

/// Whether every reading of call `c` of routine `r` is the platform's own function. ENG-835:
/// where the model does not keep `r`'s calls (dependency code), the resolver's platform sites
/// (both halves of the split) decide.
fn is_platform_call(cx: &JudgeCx<'_>, r: &ModelRoutine, c: &PCallSite) -> bool {
    if !cx.model.calls.keeps(r) {
        return cx.model.calls.platform_sites.contains(&c.id);
    }
    cx.calls_by_site.get(c.id.as_str()).is_some_and(|edges| {
        !edges.is_empty()
            && edges
                .iter()
                .all(|e| matches!(e.resolution, Resolution::Builtin))
    })
}

/// `Today()`, `UserId()`, ...: a [`SESSION_VALUES`] call with no argument that is the
/// platform's, not a procedure of that name.
fn reads_session_value(cx: &JudgeCx<'_>, r: &ModelRoutine, c: &PCallSite) -> bool {
    matches!(&c.callee, PCallee::Bare { name }
        if SESSION_VALUES.contains(&name.fold_identifier().as_str()))
        && c.argument_texts.is_empty()
        && is_platform_call(cx, r, c)
}

/// Whether call `c` may change its argument `i`: anything but a platform method the AL
/// compiler's table says does not write it.
fn argument_may_change(cx: &JudgeCx<'_>, r: &ModelRoutine, c: &PCallSite, i: usize) -> bool {
    if !is_platform_call(cx, r, c) {
        return true;
    }
    let method = match &c.callee {
        PCallee::Bare { name } => name.as_str(),
        PCallee::Member { method, .. } => method.as_str(),
        _ => return true,
    };
    crate::program::resolve::platform_writes::may_write_arg(method, i as u32)
}

/// The literal a guard leaf requires of its driver field: `F = X` (either side), `F` (true),
/// `not F` (false). `None` for any other leaf, or a constant with no text (an enum value).
fn leaf_value(leaf: &GuardLeaf) -> Option<String> {
    let lit = |v: &Value| match v {
        Value::Const(Some(t)) => Some(t.clone()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    match leaf {
        GuardLeaf::Cmp {
            lhs,
            op: CmpOp::Eq,
            rhs,
        } => lit(rhs).or_else(|| lit(lhs)),
        GuardLeaf::Truth { negated, .. } => Some((!negated).to_string()),
        GuardLeaf::Cmp { .. } => None,
    }
}

/// Two literals' source texts name the same value: equal text, `true`/`false` in any case.
/// Strict on purpose: a mismatch only refuses (keeps the guard). It misses equal values written
/// differently (`5` and `5.0`; on a Code field BC compares `'a'` and `'A'` as equal).
fn same_literal(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    a == b
        || ["true", "false"]
            .iter()
            .any(|k| a.eq_fold_identifier(k) && b.eq_fold_identifier(k))
}

/// The one value the filters before the loop pin `field` of the driver to: the last
/// `SetRange`/`SetFilter` on it is `SetRange(F, X)` with one value, and nothing before the loop
/// may replace, widen or move filters wholesale (`Reset`, `Copy`, `SetView`, `CopyFilters`,
/// `SetRecFilter`, `FilterGroup`, `CopyFilter` into it, `Clear` or an assignment of the record).
/// A `SetRange`/`SetFilter` whose field the model does not name counts as one on `field`.
/// The pin must run on every way to the loop (no branch or loop around it that is not also
/// around the loop), the loop must sit in no other loop (a later filter would run before its
/// next pass), and every call between the pin and the loop must be the platform's and leave
/// the record alone (a procedure of its table may `Reset` it).
fn pinned_value(
    cx: &JudgeCx<'_>,
    r: &ModelRoutine,
    lp: &PLoop,
    driver: &str,
    rv: &ModelRecordVariable,
    field: &str,
) -> Option<String> {
    const WHOLESALE: [&str; 7] = [
        "reset",
        "copy",
        "setview",
        "copyfilters",
        "setrecfilter",
        "filtergroup",
        "clear",
    ];
    let to = (lp.source_anchor.start_line, lp.source_anchor.start_column);
    let before = |a: &PAnchor| (a.start_line, a.start_column) < to;
    let on_driver = |n: &str| n.fold_identifier() == driver;
    let arg_is_driver = |a: &String| a.trim().fold_identifier() == driver;
    let wholesale = r.record_operations.iter().any(|o| {
        before(&o.source_anchor)
            && on_driver(&o.record_variable_name)
            && WHOLESALE.contains(&o.op.fold_identifier().as_str())
    }) || r.call_sites.iter().any(|c| {
        before(&c.source_anchor)
            && match &c.callee {
                PCallee::Member { receiver, method } => {
                    let m = method.fold_identifier();
                    (on_driver(receiver) && WHOLESALE.contains(&m.as_str()))
                        || (m == "copyfilter"
                            && c.argument_texts.get(1).is_some_and(|a| {
                                a.trim()
                                    .fold_identifier()
                                    .strip_prefix(driver)
                                    .is_some_and(|x| x.starts_with('.'))
                            }))
                }
                _ => c.argument_texts.first().is_some_and(arg_is_driver),
            }
    }) || r
        .var_assignments
        .iter()
        .any(|a| before(&a.source_anchor) && on_driver(&a.lhs_name));
    if wholesale {
        return None;
    }
    let last = r
        .record_operations
        .iter()
        .filter(|o| {
            before(&o.source_anchor)
                && on_driver(&o.record_variable_name)
                && matches!(o.op.as_str(), "SetRange" | "SetFilter")
                && o.field_arguments.as_ref().is_none_or(|fs| {
                    fs.first()
                        .is_none_or(|f| f.trim().trim_matches('"').eq_fold_identifier(field))
                })
        })
        .max_by_key(|o| (o.source_anchor.start_line, o.source_anchor.start_column))?;
    let value = match (last.op.as_str(), last.field_arguments.as_deref()) {
        ("SetRange", Some([f, v])) if f.trim().trim_matches('"').eq_fold_identifier(field) => {
            v.trim().to_string()
        }
        _ => return None,
    };
    let pin = (
        last.source_anchor.start_line,
        last.source_anchor.start_column,
    );
    if !runs_on_every_way(r.statement_tree.as_deref()?, pin, to) {
        return None;
    }
    let names: Vec<String> = r
        .record_variables
        .iter()
        .filter(|v| may_be_same(r, v, rv))
        .map(|v| v.name.fold_identifier())
        .chain([driver.to_string()])
        .collect();
    let named = |t: &str| {
        let t = t.trim().fold_identifier();
        names.iter().any(|n| {
            t.strip_prefix(n.as_str())
                .is_some_and(|x| x.is_empty() || x.starts_with('.'))
        })
    };
    let between = |a: &PAnchor| (pin..to).contains(&(a.start_line, a.start_column));
    let moved = r
        .call_sites
        .iter()
        .filter(|c| between(&c.source_anchor))
        .any(|c| {
            !is_platform_call(cx, r, c)
                || matches!(&c.callee, PCallee::Member { receiver, .. }
                if named(receiver) || receiver.is_empty())
                || c.argument_texts
                    .iter()
                    .enumerate()
                    .any(|(i, a)| named(a) && argument_may_change(cx, r, c, i))
        });
    (!moved).then_some(value)
}

/// Whether a statement at `pin` runs on every way to the loop at `lp`: every node of the
/// control tree around it (starting before it, ending after it) is around the loop too, and no
/// loop but `lp` itself is around `lp`.
fn runs_on_every_way(node: &PCFNNode, pin: (u32, u32), lp: (u32, u32)) -> bool {
    if let Some((sl, sc, el, ec)) = node.source_range {
        let around = |p: (u32, u32)| (sl, sc) < p && p < (el, ec);
        if around(pin) && !around(lp) {
            return false;
        }
        if matches!(node.kind.as_str(), "repeat" | "while" | "for" | "foreach") && around(lp) {
            return false;
        }
    }
    [&node.children, &node.else_children]
        .into_iter()
        .flatten()
        .flatten()
        .all(|k| runs_on_every_way(k, pin, lp))
}

/// Whether the routine may have put a filter on `field` of the driver before the loop: a filter on
/// the guard's field would replace it, not narrow it. A `SetRange`/`SetFilter` names its field;
/// `SetView`, `CopyFilters`, `SetRecFilter`, `Copy` and `S.CopyFilter(F, R.G)` may filter any.
/// (A filter that came in with the record is [`fix_text`]'s condition.)
fn filtered_before(r: &ModelRoutine, lp: &PLoop, driver: &str, field: &str) -> bool {
    let to = (lp.source_anchor.start_line, lp.source_anchor.start_column);
    let before = |a: &PAnchor| (a.start_line, a.start_column) < to;
    r.record_operations.iter().any(|o| {
        before(&o.source_anchor)
            && o.record_variable_name.fold_identifier() == driver
            && match o.op.as_str() {
                "Copy" => true,
                "SetRange" | "SetFilter" => o.field_arguments.as_ref().is_none_or(|fs| {
                    fs.first()
                        .is_none_or(|f| f.trim().trim_matches('"').eq_fold_identifier(field))
                }),
                _ => false,
            }
    }) || r.call_sites.iter().any(|c| {
        let PCallee::Member { receiver, method } = &c.callee else {
            return false;
        };
        before(&c.source_anchor)
            && match method.fold_identifier().as_str() {
                "setview" | "copyfilters" | "setrecfilter" => receiver.fold_identifier() == driver,
                "copyfilter" => c.argument_texts.get(1).is_some_and(|a| {
                    a.trim()
                        .fold_identifier()
                        .strip_prefix(driver)
                        .is_some_and(|x| x.starts_with('.'))
                }),
                _ => false,
            }
    })
}

/// Rules 12 and 13 of [`judge`], over the whole loaded program (the table-event inventory,
/// `substrate::TABLE_EVENTS`): what would make ModifyAll run row by row too.
///
/// Measured (ENG-758 probes, BC 28.4, a database with no app that turns on database triggers):
/// ModifyAll(false) is one statement even on a table with an OnModify trigger; ModifyAll(true) is
/// one on a table with no OnModify, and row by row with one. A database trigger turned on for the
/// table (the test libraries do it for every table) makes every ModifyAll row by row.
///
/// - The global database trigger for the table's modify (`global_triggers`, the one decider):
///   `On` or `Unknown` skips; `Conditional` skips unless only the Base Application's codeunit 49
///   setups give it (they are in every database and defer to run-time settings: the finding text
///   states that condition instead).
/// - A Modify table-event subscriber (OnBefore/OnAfterModifyEvent) anywhere in the program skips:
///   one such subscriber makes ModifyAll(false) row by row too (measured, ENG-758 probe 2: the
///   subscriber runs per row even with RunTrigger false). So does one the engine could not bind to
///   a table and that may be this one's, or code that did not parse.
/// - An app loaded from symbols only that has a codeunit and sees the table (its dependencies,
///   followed transitively, hold the table's app, or one of them is not loaded) may subscribe to
///   it: skips. One that does not see the table cannot name it in a subscription. It can still turn
///   on database triggers for every table, a `GetDatabaseTableTriggerSetup` subscriber needing no
///   reference to the table: the decider does not see that either, and the finding text states it
///   as a condition ("no installed app ... turns on database triggers for it").
/// - `Modify(true)` (`run_trigger`): an OnModify on the table or a table extension, or triggers
///   the engine cannot all see, skip.
fn subscribers_unseen(
    cx: &JudgeCx<'_>,
    table: &ModelTable,
    run_trigger: bool,
) -> Result<(), &'static str> {
    use crate::program::model::global_triggers::{DbOp, GlobalTriggers, Verdict};
    use crate::program::model::table_events::is_base_global_trigger_management;
    let lost = &cx.model.events.graph.lost_code;
    if lost.anywhere() || lost.tables_lc.contains(&table.name.fold_identifier()) {
        return Err("subscribers");
    }
    let inv = cx.model.events.tables();
    let gt = cx.triggers.get_or_init(|| GlobalTriggers::new(inv));
    let t = gt.table(&table.id).ok_or("subscribers")?;
    let v = gt.verdict(t, DbOp::Modify);
    match &v.verdict {
        Verdict::Off => {}
        Verdict::Conditional(_)
            if !v.setups.is_empty() && v.setups.iter().all(is_base_global_trigger_management) => {}
        _ => return Err("global-triggers"),
    }
    let scope = cx.model.table_scope.as_deref();
    if inv
        .unseen_code_apps()
        .any(|a| a.dependency_missing || scope.is_none_or(|s| s.sees(&a.guid, &table.app_guid)))
    {
        return Err("subscribers");
    }
    // A possible OnModify (in an `#if` arm its app's symbols do not decide) is listed here too,
    // and refuses `Modify(false)` as well: the list does not say which it is.
    if inv.unreadable.iter().any(|u| {
        ["onbeforemodifyevent", "onaftermodifyevent"]
            .iter()
            .any(|e| u.may_match(t, e))
    }) {
        return Err("subscribers");
    }
    if inv.subscribers_of(t).any(|s| {
        s.presence != crate::program::model::table_events::Presence::No
            && matches!(
                s.event.fold_identifier().as_str(),
                "onbeforemodifyevent" | "onaftermodifyevent"
            )
    }) {
        return Err("subscribers");
    }
    if run_trigger
        && (inv.triggers_unseen(t)
            || inv.triggers_of(t).any(|tr| {
                matches!(
                    tr.name.fold_identifier().as_str(),
                    "onmodify" | "onbeforemodify" | "onaftermodify"
                )
            }))
    {
        return Err("run-trigger");
    }
    Ok(())
}

#[cfg(test)]
mod eng758_tests {
    //! ENG-758: d5 fires only when ModifyAll could do the loop's work. Each silent row
    //! differs from a firing row in the one thing its guard reads.
    use std::collections::BTreeMap;

    const TABLE: &str = r#"table 50100 "T Row"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Val; Integer) { }
        field(3; Flag; Boolean) { }
        field(4; Status; Option) { OptionMembers = Open,Closed; }
        field(5; Other; Integer) { }
        field(6; Day; Date) { }
        field(7; Txt; Text[100]) { }
        field(8; At; DateTime) { }
        field(9; Clock; Time) { }
        field(10; A; Integer) { }
        field(11; B; Integer) { }
        field(12; Sum; Integer) { FieldClass = FlowField; CalcFormula = count("T Row"); }
        field(13; Pic; Blob) { }
    }
    keys { key(PK; K) { } key(AB; A, B) { } }
}
"#;

    /// d5's findings and skip counts for `procs` (procedures of one codeunit) beside the
    /// table, plus `extra` objects.
    fn run(procs: &str, extra: &str) -> (usize, BTreeMap<String, u64>) {
        let cu = format!("codeunit 50101 \"T Loops\"\n{{\n{procs}\n}}\n");
        let files = vec![
            ("src/Row.Table.al".to_string(), format!("{TABLE}\n{extra}")),
            ("src/Loops.Codeunit.al".to_string(), cu),
        ];
        let m = crate::program::model::program_calls::assemble_and_resolve_inline_program(
            &files,
            "11111111-0000-0000-0000-0000000e0758",
        );
        let d5: Vec<_> = crate::engine::l5::detectors::registered_detectors()
            .into_iter()
            .filter(|d| d.name == super::DETECTOR)
            .collect();
        let out = crate::engine::l5::registry::run_detectors(&m, &d5);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        let stats = out
            .detector_stats
            .iter()
            .find(|s| s.detector == super::DETECTOR)
            .expect("d5 stats");
        (out.findings.len(), stats.skipped.clone())
    }

    /// One procedure `P` with `vars` and `body`.
    fn one(vars: &str, body: &str) -> (usize, BTreeMap<String, u64>) {
        run(
            &format!("procedure P()\nvar\n    R: Record \"T Row\";\n{vars}\nbegin\n{body}\nend;"),
            "",
        )
    }

    const LOOP_HEAD: &str = "R.SetRange(K, 1, 10);\nif R.FindSet() then\nrepeat\n";
    const LOOP_TAIL: &str = "until R.Next() = 0;";

    fn lp(vars: &str, row: &str) -> (usize, BTreeMap<String, u64>) {
        one(vars, &format!("{LOOP_HEAD}{row}\n{LOOP_TAIL}"))
    }

    #[track_caller]
    fn fires(r: (usize, BTreeMap<String, u64>)) {
        assert_eq!(r.0, 1, "expected one finding, skips {:?}", r.1);
    }

    #[track_caller]
    fn silent(r: (usize, BTreeMap<String, u64>), why: &str) {
        assert_eq!(r.0, 0, "expected no finding");
        assert!(r.1.contains_key(why), "expected skip {why}, got {:?}", r.1);
    }

    // ── fires ──

    #[test]
    fn fires_on_constants_locals_enums_and_guards() {
        fires(lp("", "R.Val := 7;\nR.Modify();"));
        fires(lp("", "R.Status := R.Status::Closed;\nR.Modify();"));
        fires(lp("", "R.Val := 7;\nR.Other := 8;\nR.Modify(false);"));
        fires(one(
            "    V: Integer;",
            &format!("V := 5;\n{LOOP_HEAD}R.Val := V;\nR.Modify();\n{LOOP_TAIL}"),
        ));
        fires(lp(
            "",
            "if R.Other <> 3 then begin\nR.Val := 7;\nR.Modify();\nend;",
        ));
        fires(lp(
            "",
            "if R.Flag then begin\nR.Val := 7;\nR.Modify();\nend;",
        ));
        fires(one(
            "",
            "R.SetRange(K, 1, 10);\nif not R.FindSet() then\nexit;\nrepeat\nR.Val := 7;\nR.Modify();\nuntil R.Next() = 0;",
        ));
    }

    #[test]
    fn fires_on_a_done_flag_advance() {
        fires(one(
            "    Done: Boolean;",
            "R.SetRange(K, 1, 10);\nif R.FindSet() then\nrepeat\nR.Val := 7;\nR.Modify();\nDone := R.Next() = 0;\nuntil Done;",
        ));
    }

    #[test]
    fn fires_on_modify_true_without_on_modify() {
        fires(lp("", "R.Val := 7;\nR.Modify(true);"));
    }

    // ── row-dependent values ──

    #[test]
    fn silent_when_the_value_differs_per_row() {
        silent(lp("", "R.Val := R.Val + 1;\nR.Modify();"), "row-dependent");
        silent(lp("", "R.Val := R.Other;\nR.Modify();"), "row-dependent");
        silent(lp("", "R.Val += 1;\nR.Modify();"), "row-dependent");
        silent(
            lp("    I: Integer;", "I := I + 1;\nR.Val := I;\nR.Modify();"),
            "other-work",
        );
        silent(
            run(
                "procedure P(var V: Integer)\nvar\n    R: Record \"T Row\";\nbegin\nR.SetRange(K, 1, 10);\nif R.FindSet() then\nrepeat\nR.Val := V;\nR.Modify();\nuntil R.Next() = 0;\nend;",
                "",
            ),
            "row-dependent",
        );
        // Platform functions that move while the loop runs.
        silent(
            lp("", "R.At := CurrentDateTime;\nR.Modify();"),
            "row-dependent",
        );
        silent(lp("", "R.Clock := Time;\nR.Modify();"), "row-dependent");
    }

    // ── the session's values ──

    #[test]
    fn fires_on_a_session_value() {
        for row in [
            "R.Day := Today;",
            "R.Day := Today();",
            "R.Day := WorkDate;",
            "R.Day := WorkDate();",
            "R.Txt := UserId;",
            "R.Txt := UserId();",
            "R.Txt := CompanyName;",
            "R.Txt := CompanyName();",
        ] {
            let (n, skips) = lp("", &format!("{row}\nR.Modify();"));
            assert_eq!(n, 1, "{row}: {skips:?}");
        }
        // A field of another table's record does not take the name.
        fires(run(
            &format!(
                "procedure P()\nvar\n    R: Record \"T Row\";\n    N: Record \"T Named\";\nbegin\n{LOOP_HEAD}R.Txt := UserId;\nR.Modify();\n{LOOP_TAIL}\nend;"
            ),
            &named("UserId"),
        ));
        // `UserId()` is the platform's even where the implicit `Rec` has a field of the name:
        // a field is not callable (alc).
        fires(run("", &named("UserId()")));
    }

    /// A table with a field `UserId`, looping over its own implicit `Rec` to write `value`
    /// (the record calls say `Rec.`: the traversal check drops a bare `Next()` before `judge`).
    fn named(value: &str) -> String {
        NAMED.replace("<value>", value)
    }

    const NAMED: &str = r#"table 50103 "T Named"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; UserId; Text[100]) { }
        field(3; Txt; Text[100]) { }
    }
    keys { key(PK; K) { } }

    procedure Stamp()
    begin
        Rec.SetRange(K, 1, 10);
        if Rec.FindSet() then
            repeat
                Rec.Txt := <value>;
                Rec.Modify();
            until Rec.Next() = 0;
    end;
}
"#;

    #[test]
    fn silent_when_the_session_value_name_is_taken() {
        // A global, and a `var` parameter.
        silent(
            run(
                &format!(
                    "var\n    UserId: Text;\nprocedure P()\nvar\n    R: Record \"T Row\";\nbegin\n{LOOP_HEAD}R.Txt := UserId;\nR.Modify();\n{LOOP_TAIL}\nend;"
                ),
                "",
            ),
            "row-dependent",
        );
        silent(
            run(
                &format!(
                    "procedure P(var Today: Date)\nvar\n    R: Record \"T Row\";\nbegin\n{LOOP_HEAD}R.Day := Today;\nR.Modify();\n{LOOP_TAIL}\nend;"
                ),
                "",
            ),
            "row-dependent",
        );
        // A field of the implicit `Rec`.
        silent(run("", &named("UserId")), "row-dependent");
        // A procedure of the object, either spelling: a call, so no candidate at all.
        for call in ["Today", "Today()"] {
            let (n, _) = run(
                &format!(
                    "procedure Today(): Date\nbegin\nexit(0D);\nend;\nprocedure P()\nvar\n    R: Record \"T Row\";\nbegin\n{LOOP_HEAD}R.Day := {call};\nR.Modify();\n{LOOP_TAIL}\nend;"
                ),
                "",
            );
            assert_eq!(n, 0, "{call}");
        }
        // `WorkDate(D)` sets the work date.
        let (n, _) = lp("", "R.Day := WorkDate(R.Day);\nR.Modify();");
        assert_eq!(n, 0, "WorkDate with an argument");
        // A local of the name, written on every row.
        silent(
            lp(
                "    Today: Date;",
                "Today := R.Day;\nR.Day := Today;\nR.Modify();",
            ),
            "other-work",
        );
    }

    // ── shape and order ──

    #[test]
    fn silent_on_shapes_modifyall_cannot_copy() {
        silent(
            lp("", "case R.Flag of\ntrue:\nR.Val := 1;\nend;\nR.Modify();"),
            "shape",
        );
        silent(
            lp(
                "",
                "if R.Flag then\nR.Val := 1\nelse\nR.Val := 2;\nR.Modify();",
            ),
            "shape",
        );
        silent(lp("", "R.Modify();\nR.Val := 7;"), "order");
        silent(lp("", "R.Val := 7;\nR.Modify();\nCommit();"), "other-work");
        // A filter change on the cursor mid-loop: the older traversal check already drops it.
        silent(
            lp("", "R.Val := 7;\nR.SetRange(Flag, true);\nR.Modify();"),
            "traversal",
        );
        // Another record's operation in the loop (one the older name list lets through).
        silent(
            lp(
                "    S: Record \"T Row\";",
                "S.SetRange(K, 1);\nR.Val := 7;\nR.Modify();",
            ),
            "other-cursor",
        );
    }

    // ── guards ──

    #[test]
    fn silent_on_guards_a_filter_cannot_state() {
        silent(
            lp(
                "",
                "if R.Val <> 7 then begin\nR.Val := 7;\nR.Modify();\nend;",
            ),
            "row-dependent",
        );
        // A guard the filter contradicts (one it implies is no guard: ENG-821).
        silent(
            one(
                "",
                &format!(
                    "R.SetRange(Flag, false);\n{LOOP_HEAD}if R.Flag then begin\nR.Val := 7;\nR.Modify();\nend;\n{LOOP_TAIL}"
                ),
            ),
            "filter-overlap",
        );
    }

    // ── entry, record kind ──

    #[test]
    fn silent_off_a_whole_set_entry_or_in_memory() {
        silent(
            one(
                "",
                "if R.FindLast() then\nrepeat\nR.Val := 7;\nR.Modify();\nuntil R.Next() = 0;",
            ),
            "entry",
        );
        silent(
            run(
                "procedure P()\nvar\n    R: Record \"T Row\" temporary;\nbegin\nR.SetRange(K, 1, 10);\nif R.FindSet() then\nrepeat\nR.Val := 7;\nR.Modify();\nuntil R.Next() = 0;\nend;",
                "",
            ),
            "temporary",
        );
    }

    #[test]
    fn silent_when_names_are_rebound_or_the_driver_is_a_recordref() {
        // A `with` anywhere in the routine rebinds bare names.
        silent(
            one(
                "",
                &format!(
                    "with R do\nSetRange(K, 1, 10);\n{LOOP_HEAD}R.Val := 7;\nR.Modify();\n{LOOP_TAIL}"
                ),
            ),
            "opaque",
        );
        // RecordRef has no ModifyAll.
        silent(
            one(
                "    RR: RecordRef;",
                "RR.Open(50100);\nif RR.FindSet() then\nrepeat\nRR.Modify();\nuntil RR.Next() = 0;",
            ),
            "recordref",
        );
    }

    // ── what runs on modify (rules 12, 13) ──

    #[test]
    fn silent_when_modify_runs_code_per_row() {
        silent(
            lp("    B: Boolean;", "R.Val := 7;\nR.Modify(B);"),
            "run-trigger",
        );
        let on_modify = r#"tableextension 50102 "T Row Ext" extends "T Row"
{
    trigger OnModify()
    begin
    end;
}
"#;
        let modify_true = "procedure P()\nvar\n    R: Record \"T Row\";\nbegin\nR.SetRange(K, 1, 10);\nif R.FindSet() then\nrepeat\nR.Val := 7;\nR.Modify(true);\nuntil R.Next() = 0;\nend;";
        silent(run(modify_true, on_modify), "run-trigger");
        // Modify(false) runs no OnModify: the trigger alone does not stop it.
        let modify_false = modify_true.replace("Modify(true)", "Modify(false)");
        assert_eq!(run(&modify_false, on_modify).0, 1);
        let subscriber = r#"codeunit 50103 "T Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"T Row", 'OnAfterModifyEvent', '', false, false)]
    local procedure AfterModify(var Rec: Record "T Row"; var xRec: Record "T Row"; RunTrigger: Boolean)
    begin
    end;
}
"#;
        silent(run(&modify_false, subscriber), "subscribers");
        // The platform's own setup event (codeunit 2000000002): with no Base Application
        // loaded, nothing raises GlobalTriggerManagement's re-published one.
        let setup = r#"codeunit 50104 "T Setup"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure Setup(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        if TableId = Database::"T Row" then
            OnDatabaseModify := true;
    end;

    // The runner (the Base Application's codeunit 49 is one in every real database).
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseModify', '', false, false)]
    local procedure DbModify(RecRef: RecordRef)
    begin
    end;
}
"#;
        silent(run(&modify_false, setup), "global-triggers");
    }

    // ── review round 1 ──

    /// Codeunit members `decls`, then `P` over a driver `R` of its own unless `sig` declares it.
    fn procs(decls: &str, sig: &str, vars: &str, body: &str) -> String {
        format!("{decls}\nprocedure P({sig})\nvar\n    I: Integer;\n{vars}\nbegin\n{body}\nend;")
    }

    const LOOP: &str = "repeat\nR.Val := 7;\nR.Modify();\nuntil R.Next() = 0;";
    const LOCAL: &str = "    R: Record \"T Row\";";
    const GLOBAL: &str = "var\n    R: Record \"T Row\";";
    const HELPER: &str = "procedure Helper()\nbegin\nend;";

    #[test]
    fn silent_when_the_rows_can_change_before_the_loop() {
        let gap = |call: &str| format!("if R.FindSet() then begin\n{call}\n{LOOP}\nend;");
        // The helper may insert or delete rows; a platform call does not.
        silent(
            run(&procs(HELPER, "", LOCAL, &gap("Helper();")), ""),
            "entry",
        );
        for stmt in [
            "F.Validate(5);",
            "S.K := 0;\nS.Insert();",
            "S.DeleteAll();",
            "S.Validate(Val, 5);",
            "I := R.Other;",
        ] {
            let vars = format!("{LOCAL}\n    S: Record \"T Row\";\n    F: FieldRef;");
            let (n, skips) = run(&procs("", "", &vars, &gap(stmt)), "");
            assert_eq!((n, skips.get("entry")), (0, Some(&1)), "{stmt}");
        }
        fires(run(&procs("", "", LOCAL, &gap("I := 5;")), ""));
        fires(run(
            &procs(&format!("{GLOBAL}\n{HELPER}"), "", "", &gap("Commit();")),
            "",
        ));
        // A global, and a `var` parameter that may be one.
        silent(
            run(
                &procs(&format!("{GLOBAL}\n{HELPER}"), "", "", &gap("Helper();")),
                "",
            ),
            "entry",
        );
        silent(
            run(
                &procs(HELPER, "var R: Record \"T Row\"", "", &gap("Helper();")),
                "",
            ),
            "entry",
        );
        // On the record itself: an operation, a field, an assignment, an argument.
        for (decls, stmt) in [
            ("", "R.Next();"),
            ("", "R.Other := 5;"),
            ("", "R := S;"),
            (
                "procedure Set(var X: Record \"T Row\")\nbegin\nend;",
                "Set(R);",
            ),
        ] {
            let vars = format!("{LOCAL}\n    S: Record \"T Row\";");
            let (n, skips) = run(&procs(decls, "", &vars, &gap(stmt)), "");
            assert_eq!((n, skips.get("entry")), (0, Some(&1)), "{stmt}");
        }
    }

    #[test]
    fn the_find_is_the_platforms() {
        // Parentheses are optional, and the guard may return a value.
        fires(one("", &format!("if R.FindSet then\n{LOOP}")));
        fires(run(
            &format!(
                "procedure P(): Boolean\nvar\n{LOCAL}\nbegin\nif not R.FindSet() then\nexit(false);\n{LOOP}\nexit(true);\nend;"
            ),
            "",
        ));
        // A procedure of the table with that name.
        let own = r#"tableextension 50102 "T Row Ext" extends "T Row"
{
    procedure FindSet(Mode: Text): Boolean
    begin
        exit(Rec.FindLast());
    end;
}
"#;
        silent(
            run(
                &procs("", "", LOCAL, &format!("if R.FindSet('last') then\n{LOOP}")),
                own,
            ),
            "entry",
        );
    }

    #[test]
    fn silent_when_one_modifyall_per_field_is_not_the_same() {
        let two = |filters: &str, row: &str| {
            one(
                "",
                &format!(
                    "{filters}\nif R.FindSet() then\nrepeat\n{row}\nR.Modify();\nuntil R.Next() = 0;"
                ),
            )
        };
        let row = "R.Val := 7;\nR.Other := 8;";
        fires(two("R.SetRange(Val, 1);", row));
        silent(
            two("R.SetRange(Val, 1);\nR.SetRange(Other, 1);", row),
            "filter-overlap",
        );
        silent(two("R.SetView('x');", row), "filter-overlap");
        // Two fields of one key; one of them alone is one statement.
        silent(two("", "R.A := 1;\nR.B := 0;"), "shared-key");
        fires(two("", "R.A := 1;\nR.Val := 0;"));
        // A field the database does not store as a column value ModifyAll can set.
        silent(two("", "R.Sum := 1;"), "field-kind");
    }

    #[test]
    fn silent_on_a_guard_a_new_filter_would_change() {
        let guarded = |before: &str, guard: &str| {
            one(
                "    S: Record \"T Row\";",
                &format!(
                    "{before}\nif R.FindSet() then\nrepeat\nif {guard} then begin\nR.Val := 7;\nR.Modify();\nend;\nuntil R.Next() = 0;"
                ),
            )
        };
        fires(guarded("", "R.Flag"));
        for before in [
            "R.CopyFilters(S);",
            "R.SetView('x');",
            "R.Copy(S);",
            "S.CopyFilter(Flag, R.Flag);",
        ] {
            let (n, skips) = guarded(before, "R.Flag");
            assert_eq!((n, skips.get("filter-overlap")), (0, Some(&1)), "{before}");
        }
        silent(guarded("", "R.Sum = 1"), "field-kind");
    }

    /// ENG-821: a guard every row of the open set passes is no guard. `SetRange(F, X)` pins F to
    /// X, so `if R.F = X` (or the flag itself for `true`) filters nothing. Every other overlap,
    /// and a pin that something before the loop may replace or widen, stays refused.
    #[test]
    fn a_guard_the_filter_already_implies_is_no_guard() {
        let guarded = |before: &str, guard: &str| {
            one(
                "    S: Record \"T Row\";",
                &format!(
                    "{before}\nif R.FindSet() then\nrepeat\nif {guard} then begin\nR.Val := 7;\nR.Modify();\nend;\nuntil R.Next() = 0;"
                ),
            )
        };
        for (before, guard) in [
            ("R.SetRange(Flag, true);", "R.Flag"),
            ("R.SetRange(Flag, false);", "not R.Flag"),
            ("R.SetRange(Flag, TRUE);", "R.Flag = true"),
            ("R.SetRange(Other, 5);", "R.Other = 5"),
            ("R.SetRange(Other, 5);", "5 = R.Other"),
            ("R.SetRange(Txt, 'a');", "R.Txt = 'a'"),
            (
                "R.SetRange(Other, 6);\nR.SetRange(Other, 5);",
                "R.Other = 5",
            ),
            ("R.SetRange(Other, 5);\nR.SetRange(Val, 1);", "R.Other = 5"),
            ("R.SetRange(Flag, true);", "R.Flag = TRUE"),
            // Between the pin and the loop: a branch of its own, the platform's calls.
            (
                "R.SetRange(Other, 5);\nif S.IsEmpty() then\nexit;",
                "R.Other = 5",
            ),
        ] {
            let (n, _) = guarded(before, guard);
            assert_eq!(n, 1, "{before} / {guard}");
        }
        for (before, guard) in [
            ("R.SetRange(Flag, true);", "not R.Flag"),
            ("R.SetRange(Other, 5);", "R.Other = 6"),
            ("R.SetRange(Other, 5);", "R.Other <> 5"),
            ("R.SetRange(Other, 5);", "R.Other >= 5"),
            // A range starting at the guard's value: only one-value pins count.
            ("R.SetRange(Other, 5, 9);", "R.Other = 5"),
            ("R.SetFilter(Other, '5');", "R.Other = 5"),
            (
                "R.SetRange(Other, 5);\nR.SetRange(Other, 6);",
                "R.Other = 5",
            ),
            (
                "R.SetRange(Other, 5);\nR.SetFilter(Other, '<>0');",
                "R.Other = 5",
            ),
            ("R.SetRange(Other, 5);\nR.Reset();", "R.Other = 5"),
            ("R.SetRange(Other, 5);\nR.CopyFilters(S);", "R.Other = 5"),
            ("R.SetRange(Other, 5);\nR.FilterGroup(2);", "R.Other = 5"),
            ("R.SetRange(Other, 5);\nR := S;", "R.Other = 5"),
            ("R.SetRange(Other, 5);\nClear(R);", "R.Other = 5"),
            (
                "R.SetRange(Status, R.Status::Open);",
                "R.Status = R.Status::Open",
            ),
            // A pin that does not run on every way to the loop.
            ("if S.IsEmpty() then\nR.SetRange(Other, 5);", "R.Other = 5"),
            (
                "if S.IsEmpty() then\nR.SetRange(Other, 6)\nelse\nR.SetRange(Other, 5);",
                "R.Other = 5",
            ),
            (
                "if S.FindSet() then\nrepeat\nR.SetRange(Other, 5);\nuntil S.Next() = 0;",
                "R.Other = 5",
            ),
            // A call between the pin and the loop that may filter the record again.
            ("R.SetRange(Other, 5);\nR.ApplyMine();", "R.Other = 5"),
            ("R.SetRange(Other, 5);\nApply(R);", "R.Other = 5"),
        ] {
            let (n, _) = guarded(before, guard);
            assert_eq!(n, 0, "{before} / {guard}");
        }
        // A loop in another loop: a filter after it runs before its next pass.
        let (n, _) = one(
            "    I: Integer;",
            "R.SetRange(Other, 5);\nfor I := 1 to 2 do begin\nif R.FindSet() then\nrepeat\nif R.Other = 5 then begin\nR.Val := 7;\nR.Modify();\nend;\nuntil R.Next() = 0;\nR.SetRange(Other, 6);\nend;",
        );
        assert_eq!(n, 0, "outer loop");
    }

    #[test]
    fn the_advance_flag_is_the_loops_own() {
        let body = "Done := false;\nif R.FindSet() then\nrepeat\nR.Val := 7;\nR.Modify();\nDone := R.Next() = 0;\nuntil Done;";
        let done = format!("{LOCAL}\n    Done: Boolean;");
        fires(run(&procs("", "", &done, body), ""));
        silent(
            run(&procs("", "var Done: Boolean", LOCAL, body), ""),
            "flag",
        );
        silent(
            run(
                &procs("", "", &done, &format!("{body}\nif Done then\nI := 1;")),
                "",
            ),
            "flag",
        );
        silent(
            run(
                &format!("procedure P() Done: Boolean\nvar\n{LOCAL}\nbegin\n{body}\nend;"),
                "",
            ),
            "flag",
        );
    }

    #[test]
    fn a_field_of_another_record_is_the_same_on_every_row() {
        let set = |value: &str| format!("{LOOP_HEAD}R.Val := {value};\nR.Modify();\n{LOOP_TAIL}");
        let h = |name: &str| format!("{name}: Record \"T Row\"");
        // A local, a by-value parameter, a `var` parameter beside a local driver.
        fires(run(
            &procs(
                "",
                "",
                &format!("{LOCAL}\n    {};", h("H")),
                &set("H.Other"),
            ),
            "",
        ));
        fires(run(&procs("", &h("H"), LOCAL, &set("H.Other")), ""));
        fires(run(
            &procs("", &format!("var {}", h("H")), LOCAL, &set("H.Other + 1")),
            "",
        ));
        // A global: a database trigger turned on at run time may write it.
        silent(
            run(
                &procs(&format!("var\n    {};", h("H")), "", LOCAL, &set("H.Other")),
                "",
            ),
            "row-dependent",
        );
        // The caller may pass one record for both, or the object's own global.
        silent(
            run(
                &procs(
                    "",
                    &format!("var {}; var {}", h("R"), h("H")),
                    "",
                    &set("H.Other"),
                ),
                "",
            ),
            "row-dependent",
        );
        silent(
            run(
                &procs(GLOBAL, &format!("var {}", h("H")), "", &set("H.Other")),
                "",
            ),
            "row-dependent",
        );
        // Two `var` parameters of different tables are two records.
        fires(run(
            &procs(
                "",
                &format!("var {}; var H: Record \"T Named\"", h("R")),
                "",
                &set("H.K"),
            ),
            &named("Rec.Txt"),
        ));
        // A FlowField, `xRec`, another record operation (skipped before `judge`).
        for (v, why) in [
            ("H.Sum", "row-dependent"),
            ("xRec.Other", "row-dependent"),
            ("H.Count", "other"),
        ] {
            let vars = format!("{LOCAL}\n    {};\n    {};", h("H"), h("xRec"));
            let (n, skips) = run(&procs("", "", &vars, &set(v)), "");
            assert!(n == 0 && skips.contains_key(why), "{v}: {n} {skips:?}");
        }
    }

    #[test]
    fn a_bare_field_of_rec_beside_another_driver() {
        // In the table's own code, `UserId` is `Rec`'s field, not the session's value.
        let table = |sig: &str, var: &str| {
            NAMED.replace(
                "    procedure Stamp()\n    begin\n        Rec.SetRange(K, 1, 10);\n        if Rec.FindSet() then\n            repeat\n                Rec.Txt := <value>;\n                Rec.Modify();\n            until Rec.Next() = 0;\n    end;",
                &format!("    procedure Stamp({sig})\n{var}\n    begin\n        if R.FindSet() then\n            repeat\n                R.Txt := UserId;\n                R.Modify();\n            until R.Next() = 0;\n    end;"),
            )
        };
        let own = table("", "    var\n        R: Record \"T Named\";");
        assert!(own.contains("R.Txt := UserId"), "the replacement applied");
        silent(run("", &own), "row-dependent");
    }

    #[test]
    fn a_named_return_value_takes_the_name() {
        // `Txt` is the return value here, not `Rec`'s field: the loop writes no field.
        let t = named("'x'")
            .replace("procedure Stamp()", "procedure Stamp() Txt: Text")
            .replace("Rec.Txt := 'x'", "Txt := 'x'");
        silent(run("", &t), "other-work");
        fires(run(
            "",
            &named("'x'").replace("Rec.Txt := 'x'", "Txt := 'x'"),
        ));
    }

    #[test]
    fn silent_on_a_subscription_the_engine_cannot_bind() {
        let sub = |event: &str| {
            format!(
                "codeunit 50103 \"T Subs\"\n{{\n    [EventSubscriber(ObjectType::Table, Database::\"No Such\", '{event}', '', false, false)]\n    local procedure S(var Rec: Record \"T Row\")\n    begin\n    end;\n}}\n"
            )
        };
        // Bound to another name it cannot be this table's.
        fires(run(
            &procs("", "", LOCAL, &format!("if R.FindSet() then\n{LOOP}")),
            &sub("OnAfterModifyEvent"),
        ));
        // Two tables of the name: which one it means is not known.
        let twin = format!(
            "{}\n{}",
            sub("OnAfterModifyEvent").replace("No Such", "T Row"),
            "table 50109 \"T Row\"\n{\n    fields { field(1; K; Integer) { } }\n}\n"
        );
        let by_number = "    R: Record 50100;";
        let body = format!("if R.FindSet() then\n{LOOP}");
        silent(run(&procs("", "", by_number, &body), &twin), "subscribers");
    }

    // ── review round 2 ──

    #[test]
    fn silent_on_modify_true_when_an_on_modify_may_be_compiled() {
        let ext = |condition: &str| {
            format!(
                "tableextension 50108 \"T Ext\" extends \"T Row\"\n{{\n#if {condition}\n    trigger OnModify()\n    begin\n    end;\n#endif\n}}\n"
            )
        };
        let body = format!("if R.FindSet() then\n{LOOP}").replace("Modify()", "Modify(true)");
        let p = procs("", "", LOCAL, &body);
        silent(run(&p, &ext("(FEATURE or OTHER)")), "subscribers");
        // The app's symbols say this one is not compiled.
        fires(run(&p, &ext("FEATURE")));
    }

    #[test]
    fn a_division_only_by_a_number_that_is_not_0() {
        let d = |v: &str| lp("    D: Integer;", &format!("R.Val := {v};\nR.Modify();"));
        for v in ["100 div 4", "100 div (-4)", "100 / 0.5", "D * 2"] {
            fires(d(v));
        }
        for v in [
            "100 div D",
            "100 / D",
            "100 mod D",
            "1 + 100 div D",
            "100 div 0",
            "100 / 0.0",
            "100 div R.Status::Open",
        ] {
            let (n, skips) = d(v);
            assert_eq!((n, skips.get("row-dependent")), (0, Some(&1)), "{v}");
        }
    }

    #[test]
    fn silent_when_another_name_for_the_record_moves_it() {
        let body = |stmt: &str| format!("if R.FindSet() then begin\n{stmt}\n{LOOP}\nend;");
        let two = "var R: Record \"T Row\"; var S: Record \"T Row\"";
        let missed: Vec<&str> = ["S.Next();", "S.Other := 5;", "S := T;"]
            .into_iter()
            .filter(|stmt| {
                let vars = "    T: Record \"T Row\";";
                let (n, skips) = run(&procs("", two, vars, &body(stmt)), "");
                (n, skips.get("entry")) != (0, Some(&1))
            })
            .collect();
        assert!(missed.is_empty(), "{missed:?}");
        let one = "var R: Record \"T Row\"";
        let other = "    S: Record \"T Row\";";
        // A local beside it is another record.
        fires(run(&procs("", one, other, &body("S.Next();")), ""));
    }

    #[test]
    fn a_key_of_any_declaration_of_the_table_counts() {
        let table = |keys: &str| {
            format!(
                "table 50105 \"T Twin\"\n{{\n    fields\n    {{\n        field(1; K; Integer) {{ }}\n        field(2; A; Integer) {{ }}\n        field(3; B; Integer) {{ }}\n    }}\n    keys {{ key(PK; K) {{ }} {keys} }}\n}}\n"
            )
        };
        let body =
            "if R.FindSet() then\nrepeat\nR.A := 1;\nR.B := 0;\nR.Modify();\nuntil R.Next() = 0;";
        let p = procs("", "", "    R: Record \"T Twin\";", body);
        let arms = |first: &str| format!("#if TWIN\n{}#else\n{}#endif\n", table(first), table(""));
        fires(run(&p, &arms("")));
        silent(
            run(&p, &arms("key(AB; A, B) { Unique = true; }")),
            "shared-key",
        );
    }

    #[test]
    fn a_field_of_any_declaration_of_the_table_counts() {
        // `Sum` is stored in the last declaration, a FlowField in the first.
        let table = |class: &str| {
            format!(
                "table 50105 \"T Twin\"\n{{\n    fields\n    {{\n        field(1; K; Integer) {{ }}\n        field(2; Sum; Integer) {{ {class} }}\n    }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
            )
        };
        let body = "if R.FindSet() then\nrepeat\nR.Sum := 1;\nR.Modify();\nuntil R.Next() = 0;";
        let p = procs("", "", "    R: Record \"T Twin\";", body);
        let arms = |first: &str| format!("#if TWIN\n{}#else\n{}#endif\n", table(first), table(""));
        fires(run(&p, &arms("")));
        silent(
            run(
                &p,
                &arms("FieldClass = FlowField; CalcFormula = count(\"T Row\");"),
            ),
            "field-kind",
        );
    }

    #[test]
    fn a_bare_session_name_in_a_tableno_codeunit_may_be_the_tables_procedure() {
        // `OnRun` has the table's record as its implicit `Rec`; the loop is over another record.
        let extra = |procedure: &str| {
            format!(
                "table 50106 \"T Host\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n{procedure}\n}}\ncodeunit 50107 \"T Run\"\n{{\n    TableNo = \"T Host\";\n\n    trigger OnRun()\n    var\n        R: Record \"T Row\";\n    begin\n        if R.FindSet() then\n            repeat\n                R.Day := Today;\n                R.Modify();\n            until R.Next() = 0;\n    end;\n}}\n"
            )
        };
        fires(run("", &extra("")));
        let (n, skips) = run(
            "",
            &extra(
                "    procedure Today(): Date\n    begin\n        exit(WorkDate(WorkDate() + 1));\n    end;",
            ),
        );
        assert_eq!(n, 0, "{skips:?}");
    }

    #[test]
    fn a_session_name_some_object_declares_is_refused_where_an_object_is_in_scope() {
        let table = named("CompanyName");
        fires(run("", &table));
        let taken = "procedure CompanyName(): Text\nbegin\nend;";
        silent(run(taken, &table), "row-dependent");
    }

    #[test]
    fn the_fix_text_says_when_to_keep_the_loop() {
        let judged = |fields: &[&str]| super::Judged {
            fields: fields.iter().map(|f| (*f).to_string()).collect(),
            guard_fields: vec![],
        };
        assert!(super::fix_text(&judged(&["A", "B"])).contains("names two of them, keep the loop"));
        assert!(!super::fix_text(&judged(&["A"])).contains("keep the loop"));
    }

    // ── the declaration ──

    #[test]
    fn the_default_set_declares_the_table_event_inventory() {
        assert!(crate::engine::l5::registry::default_assembly_needs().table_events);
        assert!(crate::engine::batch::job::ViewNeeds::default_set().table_events);
        assert!(
            crate::engine::batch::job::ViewNeeds::analyze_for(
                &crate::engine::l5::detectors::default_detectors()
            )
            .table_events
        );
    }
}
