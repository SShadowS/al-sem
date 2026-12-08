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
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::model::workspace::Model;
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
            if !MUTATING_OPS.contains(&op.op.as_str()) {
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

            let path = vec![EvidenceStep {
                routine_id: routine.id.clone(),
                operation_id: Some(op.id.clone()),
                callsite_id: None,
                loop_id: None,
                source_anchor: anchor_of(&op.source_anchor, routine),
                note: format!(
                    "{} on {} with no prior Get/Find in this routine",
                    op.op, op.record_variable_name
                ),
            }];

            let id = format!("d11/{}/{}", routine.id, op.id);
            let root_cause_key = id.clone();

            let affected_objects = vec![routine.object_id.clone()];
            let affected_tables: Vec<String> = match &op.table_id {
                Some(t) => vec![t.clone()],
                None => Vec::new(),
            };

            let confidence: FindingConfidence = to_confidence(&[], "likely");

            let root_cause = format!(
                "{} calls {} on {} but never loaded it — the record's state may be stale or partial.",
                routine.name, op.op, op.record_variable_name
            );

            let mut finding = Finding {
                id,
                root_cause_key,
                detector: DETECTOR.to_string(),
                title: "Modify without Get".into(),
                root_cause,
                severity: "medium".to_string(),
                confidence,
                primary_location: anchor_of(&op.source_anchor, routine),
                evidence_path: path,
                additional_paths: None,
                affected_objects: id_list(affected_objects),
                affected_tables: id_list(affected_tables),
                fix_options: vec![FixOption {
                    description:
                        "Load the record with Get / FindFirst before mutating, or pass it in \
                         as a var parameter from a caller that loaded it."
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
