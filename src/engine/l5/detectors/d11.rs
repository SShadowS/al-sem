//! D11 — Modify without Get. Port of al-sem
//! `src/detectors/d11-modify-without-get.ts`.
//!
//! Flags `Modify` on a record variable that was never loaded
//! earlier in the same routine (no prior load before the mutating op: the
//! `text_loads` operations of `engine::record_state`). Which records need no load of
//! their own (a parameter, a platform-loaded `Rec`, a load that reaches the op,
//! the caller-owned receiver `Rec`, #299: stats key `callerOwnedRec`, checked
//! last) is one answer d11 and d21 share: `detectors::record_loaded` (ENG-179).
//!
//! `ModifyAll` is intentionally excluded — it operates on the filtered set,
//! not the current record, and the standard pattern is `SetRange(…);
//! ModifyAll(field, value)` with no prior Get/Find.
//!
//! Within-detector sort by `compareStrings(a.id, b.id)` (byte order).

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::detectors::record_loaded::{NoLoadNeeded, no_load_needed};
use crate::engine::l5::detectors::validate_writes::{
    RecordPersists, routes_by_op, validate_write_path,
};
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::fingerprint::FingerprintIndex;
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::model::workspace::{Model, ModelRecordOperation, ModelRoutine};
use std::collections::HashSet;
pub(crate) const DETECTOR: &str = "d11-modify-without-get";

/// ENG-185 (design step 3): not `Validate`. It runs the field's OnValidate on the record in memory and writes no
/// row, so a record built for an `Insert` (`R."No." := X; R.Validate(F, Y); R.Insert()`) needs no load; a later
/// `Modify` on the record is still reported.
const MUTATING_OPS: &[&str] = &["Modify"];

pub fn detect_d11(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_parameter = 0u64;
    let mut skipped_trigger_rec = 0u64;
    let mut skipped_caller_owned_rec = 0u64;
    let mut skipped_global_loaded_elsewhere = 0u64;
    let mut validates: Vec<(&ModelRoutine, &ModelRecordOperation)> = Vec::new();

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

        for op in &routine.record_operations {
            // ENG-499: a `Validate` on a record d11 would report for a `Modify` is reported when its
            // field's OnValidate (or a validate-event subscriber) may write the record; decided below,
            // once every candidate is known.
            if op.op == "Validate" {
                // Fable r1: a `FieldRef.Validate` is named after the FieldRef, not a record: its record's load
                // is not this variable's to judge.
                // sol r1 (6): nor is a function's returned record (`GetLoaded().Validate(..)`, a
                // `{site}/callresult` operation): no variable holds it whose loads could be seen.
                // sol r2: nor is a `Validate` in a routine split by `#if` (one id over its arm rows): its
                // operation ids, and so its routes, may be shared with the other arm's `Validate`.
                if !op.receiver_is_record_ref
                    && !ctx.arm_rows.is_collided(&routine.id)
                    && !op
                        .id
                        .ends_with(crate::program::model::workspace::CALL_RESULT_OP_SUFFIX)
                    && no_load_needed(routine, ctx, op).is_none()
                {
                    validates.push((routine, op));
                }
                continue;
            }
            if !MUTATING_OPS.contains(&op.op.as_str()) {
                continue;
            }
            // ENG-1005: the platform's own write (an XmlPort import's `AutoUpdate`), on a record no
            // code here holds: nothing the caller loads could reach it.
            if op.dataset_reason.is_some() {
                continue;
            }
            // ENG-179: the one answer d11 and d21 share (a parameter, a
            // platform-loaded `Rec`, a load that reaches the op, a caller-owned
            // `Rec`; `record_loaded`).
            match no_load_needed(routine, ctx, op) {
                Some(NoLoadNeeded::Parameter) => {
                    skipped_parameter += 1;
                    continue;
                }
                Some(NoLoadNeeded::PlatformLoaded) => {
                    skipped_trigger_rec += 1;
                    continue;
                }
                Some(NoLoadNeeded::Loaded | NoLoadNeeded::NeverRuns) => continue,
                Some(NoLoadNeeded::CallerOwned) => {
                    skipped_caller_owned_rec += 1;
                    continue;
                }
                Some(NoLoadNeeded::GlobalLoadedElsewhere) => {
                    skipped_global_loaded_elsewhere += 1;
                    continue;
                }
                None => {}
            }

            let path = vec![first_step(
                routine,
                op,
                format!(
                    "{} on {} with no prior Get/Find in this routine",
                    op.op, op.record_variable_name
                ),
            )];
            let root_cause = format!(
                "{} calls {} on {} but never loaded it — the record's state may be stale or partial.",
                routine.name, op.op, op.record_variable_name
            );
            findings.push(finding(routine, op, path, root_cause, MODIFY, fp_index));
        }
    }

    // ENG-499: the `Validate`s whose field trigger or validate subscriber may write the record.
    let wanted: HashSet<&str> = validates.iter().map(|(_, op)| op.id.as_str()).collect();
    let routes = routes_by_op(resolved, &wanted);
    if !routes.is_empty() {
        let persists = RecordPersists::build(resolved, ctx);
        for (routine, op) in validates {
            let Some(r) = routes.get(op.id.as_str()) else {
                continue;
            };
            let Some(rest) = validate_write_path(ctx, &persists, r) else {
                continue;
            };
            let mut path = vec![first_step(
                routine,
                op,
                format!(
                    "Validate on {} with no prior Get/Find in this routine runs code that writes the record",
                    op.record_variable_name
                ),
            )];
            path.extend(rest);
            let root_cause = format!(
                "{} validates a field of {}, which it never loaded, and the field's validation writes the \
                 record — the row is saved from a partial or default record.",
                routine.name, op.record_variable_name
            );
            findings.push(finding(routine, op, path, root_cause, VALIDATE, fp_index));
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("other", skipped_parameter);
    stats.add_skip("triggerRec", skipped_trigger_rec);
    stats.add_skip("callerOwnedRec", skipped_caller_owned_rec);
    stats.add_skip("globalLoadedElsewhere", skipped_global_loaded_elsewhere);
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}

fn first_step(routine: &ModelRoutine, op: &ModelRecordOperation, note: String) -> EvidenceStep {
    EvidenceStep {
        routine_id: routine.id.clone(),
        operation_id: Some(op.id.clone()),
        callsite_id: None,
        loop_id: None,
        source_anchor: anchor_of(&op.source_anchor, routine),
        note,
    }
}

/// A finding's title and fix text, by the operation it is reported on.
struct Wording {
    title: &'static str,
    fix: &'static str,
}

const MODIFY: Wording = Wording {
    title: "Modify without Get",
    fix: "Load the record with Get / FindFirst before mutating, or pass it in \
          as a var parameter from a caller that loaded it.",
};

/// ENG-499 (Fable r1: the `Modify` wording on a `Validate` site misled).
const VALIDATE: Wording = Wording {
    title: "Validate writes a record never loaded",
    fix: "Load the record with Get / FindFirst before validating, or pass it in \
          as a var parameter from a caller that loaded it.",
};

fn finding(
    routine: &ModelRoutine,
    op: &ModelRecordOperation,
    path: Vec<EvidenceStep>,
    root_cause: String,
    wording: Wording,
    fp_index: &FingerprintIndex,
) -> Finding {
    let id = format!("d11/{}/{}", routine.id, op.id);
    let affected_tables: Vec<String> = op.table_id.iter().cloned().collect();
    let confidence: FindingConfidence = to_confidence(&[], "likely");
    let mut finding = Finding {
        root_cause_key: id.clone(),
        id,
        detector: DETECTOR.to_string(),
        title: wording.title.into(),
        root_cause,
        severity: "medium".to_string(),
        confidence,
        primary_location: anchor_of(&op.source_anchor, routine),
        evidence_path: path,
        additional_paths: None,
        affected_objects: id_list(vec![routine.object_id.clone()]),
        affected_tables: id_list(affected_tables),
        fix_options: vec![FixOption {
            description: wording.fix.into(),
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
    finding
}
