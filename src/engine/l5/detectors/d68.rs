//! D68 — existence check that reads a row (ENG-719 phase 1, CentralGauge Q-3 (a)). A
//! `FindFirst`, `FindLast`, `FindSet` or `Find('-')`/`Find('+')` whose only use is its Boolean
//! result, on a local record the routine never reads afterwards: `IsEmpty()` answers the same
//! question.
//!
//! **Sites** come from the statement tree (`ModelRoutine.statement_tree`), never `result_tested`
//! (a call-site field; `Find*` are record operations): a top-level condition leaf of an `if` or a
//! `while` that carries `missed_on` (the branch depends on the operation's result,
//! `ir_walk::mark_tested_ops`), or the one condition leaf of an `exit(..)` (`exit(R.FindFirst())`).
//! `Find()` with no argument and `Find('=')` search with the record's key values, which `IsEmpty`
//! ignores (probe 2): only a literal `'-'` or `'+'` argument counts.
//!
//! **Record.** A local, non-parameter variable (not the implicit `Rec`, a receiver or a global:
//! those are read outside the routine), not known temporary (`tempRecord` skip). A routine with a
//! `with` is skipped (`withBody`): a bare name there may be one of the record's fields.
//!
//! **"Not read afterwards"** is this detector's own predicate ([`read_later`]), not d10's
//! `a_call_takes` (that one answers "may change"). After the site in source order, or anywhere in
//! a loop enclosing it (a later iteration), any of these is a read: a field access of the record,
//! a record operation on it other than [`NO_READ_OPS`], a call on it or taking it (or text naming
//! it) as any argument, `R2.Copy(R)` / `R2.TransferFields(R)`, `R2 := R.M`; and anywhere in the
//! routine a whole-record assignment from it (`V := R`) or `exit(R)`. Whatever the engine cannot
//! tell counts as a read: missed findings, never false ones.
//!
//! **Severity** low: on BC 28.4 Linux each form ran one SQL statement and read at most one row
//! (/work/.al-sem/engine-notes/eng718-719-probe/RESULTS.md); the cost difference is inside SQL
//! Server and was not measured, so the text names no magnitude.

use std::collections::BTreeSet;

use al_syntax::IdentifierFoldExt;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{anchor_of, anchor_within, is_known_temp};
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, id_list};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{FlowExpr, FlowFact, PAnchor, PCFNNode, PCallee};
use crate::program::model::role::Role;
use crate::program::model::workspace::{
    Model, ModelRecordOperation, ModelRoutine, table_by_id_preferring_real,
};

pub(crate) const DETECTOR: &str = "d68-existence-check-reads-row";

/// Record operations that neither read the row nor hand it on: after them the record may still
/// be replaced by `IsEmpty()`.
const NO_READ_OPS: &[&str] = &[
    "SetRange",
    "SetFilter",
    "Reset",
    "SetCurrentKey",
    "SetLoadFields",
];

/// A name or text folded, with its quotes removed, for comparison.
fn norm(s: &str) -> String {
    s.trim().fold_identifier().replace('"', "")
}

/// Whether `text` names the variable `var` (as [`norm`] gives it) as a whole word: `R`,
/// `R.Name`, `Format(R)`, `"My Rec"."No."`. A superset on purpose: a false match only hides a
/// finding.
fn mentions(text: &str, var: &str) -> bool {
    let t = norm(text);
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    t.match_indices(var)
        .any(|(i, _)| !word(t[..i].chars().next_back()) && !word(t[i + var.len()..].chars().next()))
}

/// The operation as written for the finding (`FindFirst()`, `Find('-')`), when it is one D68
/// reads (module doc), else `None`.
fn existence_form(op: &ModelRecordOperation) -> Option<String> {
    match op.op.as_str() {
        "FindFirst" | "FindLast" | "FindSet" => Some(format!("{}()", op.op)),
        "Find" => match op.field_arguments.as_deref() {
            Some([a]) if matches!(a.trim(), "'-'" | "'+'") => Some(format!("Find({})", a.trim())),
            _ => None,
        },
        _ => None,
    }
}

/// The operation ids the statement tree uses only for their Boolean result (module doc).
fn tested_ops(n: &PCFNNode, out: &mut BTreeSet<String>) {
    let leaves = n.condition_leaves.iter().flatten();
    let leaves: Vec<_> = leaves.filter(|l| !l.is_division()).collect();
    match n.kind.as_str() {
        "if" | "while" => {
            for l in leaves {
                if l.kind == "op" && l.missed_on().is_some() {
                    out.extend(l.operation_id.clone());
                }
            }
        }
        "exit" => {
            if let [l] = leaves[..]
                && l.kind == "op"
                && l.condition_leaves.is_none()
            {
                out.extend(l.operation_id.clone());
            }
        }
        _ => {}
    }
    for c in n
        .children
        .iter()
        .chain(n.else_children.iter())
        .chain(n.condition_leaves.iter())
        .flatten()
    {
        tested_ops(c, out);
    }
}

/// Whether the tree assigns `var` as a whole (`V := R`, `A[i] := R`) or returns it (`exit(R)`).
fn copies_whole(n: &PCFNNode, var: &str) -> bool {
    let is_var = |e: &FlowExpr| matches!(e, FlowExpr::Var(v) if norm(v) == var);
    let here = match n.flow.as_deref() {
        Some(FlowFact::Assign { value, .. }) => is_var(value),
        Some(FlowFact::ExitValue { expr, .. }) => is_var(expr),
        _ => false,
    };
    here || n
        .children
        .iter()
        .chain(n.else_children.iter())
        .chain(n.condition_leaves.iter())
        .flatten()
        .any(|c| copies_whole(c, var))
}

/// Whether `r` may read `var`'s row after `site` (module doc): `None` when it does not.
fn read_later(r: &ModelRoutine, site: &ModelRecordOperation, var: &str) -> Option<&'static str> {
    let end = (site.source_anchor.end_line, site.source_anchor.end_column);
    let loops: Vec<&PAnchor> = site
        .loop_stack
        .iter()
        .filter_map(|id| r.loops.iter().find(|l| l.id == *id))
        .map(|l| &l.source_anchor)
        .collect();
    // A loop on the stack that the routine does not list: any read counts.
    let unknown_loop = loops.len() != site.loop_stack.len();
    let later = |a: &PAnchor| {
        unknown_loop
            || (a.start_line, a.start_column) >= end
            || loops.iter().any(|l| anchor_within(a, l))
    };
    if r.field_access_sites()
        .any(|(fa, _)| norm(&fa.record_variable_name) == var && later(&fa.source_anchor))
    {
        return Some("field");
    }
    if r.record_operations.iter().any(|o| {
        o.id != site.id
            && later(&o.source_anchor)
            && ((norm(&o.record_variable_name) == var && !NO_READ_OPS.contains(&o.op.as_str()))
                || o.transfer_fields_source
                    .as_deref()
                    .is_some_and(|s| mentions(s, var)))
    }) {
        return Some("operation");
    }
    if r.call_sites.iter().any(|c| {
        later(&c.source_anchor)
            && (matches!(&c.callee, PCallee::Member { receiver, .. } if mentions(receiver, var))
                || c.argument_texts.iter().any(|a| mentions(a, var)))
    }) {
        return Some("call");
    }
    if r.var_assignments.iter().any(|a| {
        later(&a.source_anchor) && a.rhs_member.as_ref().is_some_and(|(v, _)| norm(v) == var)
    }) {
        return Some("assignment");
    }
    // Position-free: a whole copy (`V := R`) or return anywhere (the tree's flow facts carry no
    // anchor).
    if r.statement_tree
        .as_deref()
        .is_some_and(|t| copies_whole(t, var))
    {
        return Some("copy");
    }
    None
}

/// Whether `var` is a local record variable of `r` (module doc).
fn is_local_record(r: &ModelRoutine, var: &str) -> bool {
    let Some(rv) = r.record_variables.iter().find(|rv| norm(&rv.name) == var) else {
        return false;
    };
    // The routine's own variable list holds the scope (as d10's `watched_set` reads it).
    let local = r
        .variables
        .find(|v| norm(&v.name) == var)
        .is_some_and(|v| !v.is_parameter && v.scope.as_deref() == Some("local"));
    local && !rv.is_parameter && !rv.is_implicit_rec && !rv.is_receiver
}

pub fn detect_d68(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let tables = table_by_id_preferring_real(&ws.tables);

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_not_local = 0u64;
    let mut skipped_temp = 0u64;
    let mut skipped_with = 0u64;
    let mut skipped_read_later = 0u64;

    for routine in &ws.routines {
        if resolved.routine_role(routine) != Role::Primary || !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            skipped_parse_incomplete += 1;
            continue;
        }
        let Some(tree) = routine.statement_tree.as_deref() else {
            continue;
        };
        let mut ids = BTreeSet::new();
        tested_ops(tree, &mut ids);
        for op in routine
            .record_operations
            .iter()
            .filter(|o| ids.contains(&o.id))
        {
            let Some(form) = existence_form(op) else {
                continue;
            };
            candidates += 1;
            let var = norm(&op.record_variable_name);
            if var.is_empty() || !is_local_record(routine, &var) {
                skipped_not_local += 1;
                continue;
            }
            if is_known_temp(op, routine) {
                skipped_temp += 1;
                continue;
            }
            if routine.names_opaque {
                skipped_with += 1;
                continue;
            }
            if read_later(routine, op, &var).is_some() {
                skipped_read_later += 1;
                continue;
            }
            let table = op
                .table_id
                .as_deref()
                .and_then(|t| tables.get(t))
                .map_or(op.record_variable_name.as_str(), |t| t.name.as_str());
            let anchor = anchor_of(&op.source_anchor, routine);
            let mut finding = Finding {
                id: format!("d68/{}/{}", routine.id, op.id),
                root_cause_key: format!("d68/exists/{}/{}", routine.id, op.id),
                detector: DETECTOR.to_string(),
                title: "Existence check reads a row".into(),
                root_cause: format!(
                    "{} checks whether {table} has a record with {form} and never reads it: \
                     {form} reads more than an existence check needs.",
                    routine.name
                ),
                severity: "low".to_string(),
                confidence: to_confidence(&[], "likely"),
                primary_location: anchor.clone(),
                evidence_path: vec![EvidenceStep {
                    routine_id: routine.id.clone(),
                    operation_id: Some(op.id.clone()),
                    callsite_id: None,
                    loop_id: None,
                    source_anchor: anchor,
                    note: format!(
                        "{}.{form} used only for its result",
                        op.record_variable_name
                    ),
                }],
                additional_paths: None,
                affected_objects: id_list(vec![routine.object_id.clone()]),
                affected_tables: id_list(op.table_id.iter().cloned().collect::<Vec<_>>()),
                fix_options: vec![FixOption {
                    description: format!(
                        "Use `not {0}.IsEmpty()` (or `{0}.IsEmpty()` for a negated check).",
                        op.record_variable_name
                    )
                    .into(),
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
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("notLocal", skipped_not_local);
    stats.add_skip("tempRecord", skipped_temp);
    stats.add_skip("withBody", skipped_with);
    stats.add_skip("readLater", skipped_read_later);
    Ok(DetectorOutput::no_diag(findings, stats))
}
