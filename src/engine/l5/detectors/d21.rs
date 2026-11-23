//! D21 — read on uninitialised record. Port of al-sem
//! `src/detectors/d21-read-without-load.ts`.
//!
//! Read-side sibling of D11. Flags `TestField` / `CalcFields` on a record
//! variable that was never loaded earlier in the same routine (`CalcSums` reads
//! no current record: not a read here, ENG-179). Which records need no load of
//! their own (a parameter, a platform-loaded `Rec`, a load that reaches the op,
//! the caller-owned receiver `Rec`) is one answer d11 and d21 share:
//! `detectors::record_loaded` (ENG-179).
//!
//! Within-detector sort by `compareStrings(a.id, b.id)` (byte order).

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::detectors::record_loaded::{GlobalLoads, NoLoadNeeded, no_load_needed};
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::model::workspace::Model;
pub(crate) const DETECTOR: &str = "d21-read-without-load";

/// The reads that need the current record. Not `CalcSums` (ENG-179): it totals the records the
/// filters select into the record's fields and reads no current record (`SetRange(..);
/// X.CalcSums(F); T := X.F` is the standard shape; 138 of 138 such CDO findings, 15 sampled,
/// were that).
const READING_OPS: &[&str] = &["TestField", "CalcFields"];

pub fn detect_d21(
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
    let globals = GlobalLoads::build(&ws.routines, ctx);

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
            if !READING_OPS.contains(&op.op.as_str()) {
                continue;
            }
            // ENG-179: the one answer d11 and d21 share (`record_loaded`); d21
            // used to lack the caller-owned `Rec` (#299).
            match no_load_needed(routine, ctx, op, &globals) {
                Some(NoLoadNeeded::Parameter) => {
                    skipped_parameter += 1;
                    continue;
                }
                Some(NoLoadNeeded::PlatformLoaded) => {
                    skipped_trigger_rec += 1;
                    continue;
                }
                Some(NoLoadNeeded::Loaded) => continue,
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
                    "{} on {} with no prior Get/Find/Init in this routine",
                    op.op, op.record_variable_name
                ),
            }];

            let id = format!("d21/{}/{}", routine.id, op.id);
            let root_cause_key = id.clone();

            let affected_objects = vec![routine.object_id.clone()];
            let affected_tables: Vec<String> = match &op.table_id {
                Some(t) => vec![t.clone()],
                None => Vec::new(),
            };

            let confidence: FindingConfidence = to_confidence(&[], "likely");

            let root_cause = format!(
                "{} calls {} on {} but never loaded it — the call operates on a default record \
                 and may silently succeed or always raise.",
                routine.name, op.op, op.record_variable_name
            );

            let mut finding = Finding {
                id,
                root_cause_key,
                detector: DETECTOR.to_string(),
                title: "Read on uninitialised record".into(),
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
                        "Load the record with Get / FindFirst before TestField/CalcFields, or \
                         pass it in as a var parameter from a caller that loaded it."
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
    stats.add_skip("parameter", skipped_parameter);
    stats.add_skip("triggerRec", skipped_trigger_rec);
    stats.add_skip("callerOwnedRec", skipped_caller_owned_rec);
    stats.add_skip("globalLoadedElsewhere", skipped_global_loaded_elsewhere);
    Ok(DetectorOutput::no_diag(findings, stats))
}
