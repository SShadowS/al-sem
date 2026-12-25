//! D45 — event transitive table exposure. Port of al-sem
//! `src/detectors/d45-event-transitive-table-exposure.ts`.
//!
//! For each primary event PUBLISHER — and, since engine-switch S8.4, each
//! DEPENDENCY publisher with a primary routine in its chain, anchored on that
//! routine — walk the transitive subscriber chain
//! (`collect_relay_subscribers` — bridges event-graph dispatches + call-graph relays)
//! and surface every table written by a chain subscriber. One finding per
//! (publisher, table); id `d45/{publisher}|{table}`, severity info.
//!
//! Builds evidence as `EvidenceStep[]` from the WRITER SUBSCRIBER set (NOT a raw
//! ChainNode dump — d45 uses `collect_relay_subscribers`'s depth map, not
//! `walk_event_chain`'s tree). Sets `event_kind` (publisher's first event) and
//! `cross_extension_subscribers` (same first event). Output capped per-publisher
//! (`D45_MAX_PER_PUBLISHER = 16`, counted with the arms, ENG-762), then sorted by
//! `compareStrings(id)`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::engine::l5::capability_query::reachable_coverage;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::event_flow::{RelayWalkOptions, collect_relay_subscribers, event_kind_of};
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, LooseSubject,
};
use crate::engine::l5::registry::{CONFIGURED_ONLY, DetectorError, DetectorOutput, DetectorStats};
use crate::program::model::workspace::Model;

use super::anchor_of;

pub(crate) const DETECTOR: &str = "d45-event-transitive-table-exposure";
const D45_MAX_DEPTH: usize = 4;
const D45_MAX_NODES: usize = 256;
const D45_MAX_PER_PUBLISHER: usize = 16;

/// `publisherAlsoWrites`. "no" says that a write does NOT happen, so an arm's write rules it out
/// (ENG-762): the answer is then "unknown", as it is for incomplete coverage.
fn also_writes(by_code: bool, with_arms: bool, coverage: &str) -> &'static str {
    if by_code {
        "yes"
    } else if coverage == "complete" && !with_arms {
        "no"
    } else {
        "unknown"
    }
}

pub fn detect_d45(
    _resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let fp_index = &ctx.fingerprint_index;
    let ix = &ctx.event_flow_indexes;

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    // Findings code backs that the per-publisher cap hides.
    let mut truncated = 0u64;
    // Relay walks that may have stopped at `D45_MAX_NODES` (TLS-106: an
    // internal incompleteness signal; a walk that fills the cap exactly counts).
    let mut relay_caps = 0u64;
    let mut skipped_configured_only = 0u64;

    // eventKind per internal eventId.
    let mut event_kind_by_id: HashMap<&str, &'static str> = HashMap::new();
    for ev in &ctx.event_graph.events {
        event_kind_by_id.insert(ev.id.as_str(), event_kind_of(&ev.event_kind));
    }
    // Cross-extension subscriber lookup per event — shared, built once in ctx.
    let cross_ext_by_event = &ctx.cross_extension_subscribers;

    // events_by_publisher keys iterate in byte order (BTreeMap) — deterministic.
    for publisher in ix.events_by_publisher.keys() {
        // ENG-494: the `#if` arm that declares the event, not the id's last row.
        let Some(pub_routine) = ctx
            .event_row(publisher.as_str())
            .or_else(|| ctx.routine_by_id.get(publisher.as_str()).copied())
        else {
            continue;
        };
        let Some(pub_summary) = ctx.summaries.get(&pub_routine.id) else {
            continue;
        };
        let publisher_is_primary = ix.primary_routines.contains(publisher);
        let pub_cone = ctx.cone_derived.code_and_arms();
        let pub_fills = ctx.fills_only(&pub_summary.routine_id);
        let pub_writes: BTreeSet<String> = pub_cone
            .code
            .writes_physical_tables_of(&pub_summary.routine_id)
            .into_iter()
            .filter(|t| !pub_fills.contains(t))
            .collect();
        // ENG-762: "the publisher does not write it" counts its arms.
        let pub_with_arms = ctx
            .stored_with_arms(&pub_summary.routine_id)
            .physical_writes;
        let pub_cov = reachable_coverage(pub_summary, None).to_string();

        // Walk the full subscriber chain (N hops via event + call graph).
        let subscribers_by_depth = collect_relay_subscribers(
            publisher,
            ix,
            &ctx.graph.edges_by_from,
            &RelayWalkOptions {
                max_depth: D45_MAX_DEPTH,
                max_nodes: D45_MAX_NODES,
                follow_relays: true,
            },
        );
        if subscribers_by_depth.len() >= D45_MAX_NODES {
            relay_caps += 1;
        }
        // Sol r4 #4: master's walk (no ENG-494 relay hop). A table only ENG-494 reaches is one no
        // writer here writes but a routine every row of which is an event: such a routine has no
        // body (AL0286), so on master, where it was not an event, its cone wrote nothing.
        let master_walk = collect_relay_subscribers(
            publisher,
            ix,
            &ctx.graph.edges_by_from,
            &RelayWalkOptions {
                max_depth: D45_MAX_DEPTH,
                max_nodes: D45_MAX_NODES,
                follow_relays: false,
            },
        );
        let writes_on_master = |w: &str| {
            master_walk.contains_key(w)
                && ctx.routine_by_id.get(w).is_some_and(|r| {
                    !ctx.arm_rows
                        .rows_or(w, r)
                        .iter()
                        .all(|q| q.kind == "event-subscriber" && q.declares_event())
                })
        };

        // A dependency publisher is a root only when a PRIMARY routine is in its
        // subscriber chain (engine-switch S8.4, owner decision 2026-10-06): the
        // workspace then takes part in that event. The finding anchors on the first
        // such primary subscriber, the code the user owns. Single-app: every routine
        // is primary, so nothing changes.
        let primary_anchor = if publisher_is_primary {
            None
        } else {
            match subscribers_by_depth
                .keys()
                .find(|s| ix.primary_routines.contains(*s))
                .and_then(|s| ctx.routine_by_id.get(s.as_str()).copied())
            {
                Some(r) => Some(r),
                None => continue,
            }
        };

        // Aggregate subscriber-induced writes; track worst coverage + writer sets.
        let mut writer_subs_by_table: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        // ENG-762: the tables a counted subscriber writes, arms included, each with whether
        // master's walk reaches one of those writers (`writes_on_master`).
        let mut written_with_arms: BTreeMap<String, bool> = BTreeMap::new();
        let mut sub_cov_worst: &str = "complete";

        for sub in subscribers_by_depth.keys() {
            let Some(r) = ctx.routine_by_id.get(sub.as_str()).copied() else {
                sub_cov_worst = "unknown";
                continue;
            };
            let Some(summary) = ctx.summaries.get(&r.id) else {
                sub_cov_worst = "unknown";
                continue;
            };
            let status = reachable_coverage(summary, None);
            if status == "unknown" {
                sub_cov_worst = "unknown";
            } else if status == "partial" && sub_cov_worst != "unknown" {
                sub_cov_worst = "partial";
            }
            let cone = ctx.cone_derived.code_and_arms();
            let fills = ctx.fills_only(&summary.routine_id);
            let by_code = cone.code.writes_physical_tables_of(&summary.routine_id);
            for t in by_code.into_iter().filter(|t| !fills.contains(t)) {
                writer_subs_by_table
                    .entry(t)
                    .or_default()
                    .insert(sub.clone());
            }
            if primary_anchor.is_none() || ix.primary_routines.contains(sub) {
                let on_master = writes_on_master(sub);
                let stored = ctx.stored_with_arms(&summary.routine_id);
                for t in stored.physical_writes.into_keys() {
                    *written_with_arms.entry(t).or_default() |= on_master;
                }
            }
        }
        // The per-publisher cap: the first `D45_MAX_PER_PUBLISHER` tables, those only ENG-494's
        // relays reach last (sol r4 #4: they never push out a finding master reported). ENG-762:
        // of the tables written by code OR through an arm, so that a finding that went away
        // never makes room for one the cap hid before.
        let shown: BTreeSet<&str> = written_with_arms
            .iter()
            .map(|(t, on_master)| (!on_master, t.as_str()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .take(D45_MAX_PER_PUBLISHER)
            .map(|(_, t)| t)
            .collect();
        skipped_configured_only += written_with_arms
            .keys()
            .filter(|t| {
                !writer_subs_by_table.get(*t).is_some_and(|w| {
                    primary_anchor.is_none() || w.iter().any(|w| ix.primary_routines.contains(w))
                })
            })
            .count() as u64;

        // publisher's first event (sorted) → eventKind + crossExt.
        let publisher_events: Vec<&String> = ix
            .events_by_publisher
            .get(publisher)
            .map(|v| v.iter().collect())
            .unwrap_or_default();
        // events_by_publisher value lists are already sorted (BTreeMap freeze).
        let first_event = publisher_events.first().copied();
        let publisher_event_kind = first_event
            .and_then(|e| event_kind_by_id.get(e.as_str()))
            .map(|s| s.to_string());

        // #252: the publisher's events, on the publisher's object; one per publisher.
        // The anchor IS the publisher for a primary one; for a dependency publisher it
        // is the first primary subscriber, which a rename can move.
        let loose_subject = LooseSubject {
            object_id: Some(pub_routine.object_id.clone()),
            key: if publisher_events.is_empty() {
                format!("d45/{publisher}")
            } else {
                format!(
                    "d45/{}",
                    publisher_events
                        .iter()
                        .map(|e| e.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                )
            },
            // ENG-154: one finding per exposed table (`affected_tables`, one table), so the
            // table is the subject's own: without it every table of one publisher shares a key.
            own_table: true,
        };

        for (table, writer_set) in &writer_subs_by_table {
            // For a dependency publisher, only a table a PRIMARY subscriber writes is
            // the workspace's exposure; another dependency's subscriber writing its
            // own tables is not the workspace's to act on (most CDO findings
            // before were on Continia Core's own tables).
            if primary_anchor.is_some()
                && !writer_set.iter().any(|w| ix.primary_routines.contains(w))
            {
                continue;
            }
            candidates += 1;
            if !shown.contains(table.as_str()) {
                truncated += 1;
                continue;
            }
            let publisher_also_writes = also_writes(
                pub_writes.contains(table),
                pub_with_arms.contains_key(table),
                &pub_cov,
            );
            let writer_subs: Vec<&str> = writer_set.iter().map(|s| s.as_str()).collect();
            // direct = at least one writer is at chain depth <= 1.
            let mut coverage_reach = "transitive";
            for sub in &writer_subs {
                if let Some(&d) = subscribers_by_depth.get(*sub)
                    && d <= 1
                {
                    coverage_reach = "direct";
                    break;
                }
            }

            let root_cause_key = format!("d45/{publisher}|{table}");
            let evidence: Vec<EvidenceStep> = writer_subs
                .iter()
                .map(|sub| {
                    let anchor = match ctx.routine_by_id.get(*sub) {
                        Some(r) => anchor_of(&r.source_anchor, r),
                        None => anchor_of(&pub_routine.source_anchor, pub_routine),
                    };
                    EvidenceStep {
                        routine_id: (*sub).to_string(),
                        operation_id: None,
                        callsite_id: None,
                        loop_id: None,
                        source_anchor: anchor,
                        note: format!("subscriber writes {table}"),
                    }
                })
                .collect();
            let cross_ext = first_event
                .and_then(|e| cross_ext_by_event.get(e))
                .filter(|v| !v.is_empty())
                .cloned();

            let mut finding = Finding {
                id: root_cause_key.clone(),
                root_cause_key: root_cause_key.clone(),
                detector: DETECTOR.to_string(),
                title: "Event subscribers expose table transitively from publisher".into(),
                root_cause: format!(
                    "Publisher {publisher} dispatches to {} subscriber(s) that write table {table}; reach={coverage_reach}; publisherAlsoWrites={publisher_also_writes}; subscriberCoverage={sub_cov_worst}",
                    writer_subs.len()
                ),
                severity: "info".to_string(),
                confidence: FindingConfidence {
                    level: "likely".to_string(),
                    capped_by: None,
                    evidence: Vec::new(),
                },
                primary_location: match primary_anchor {
                    Some(r) => anchor_of(&r.source_anchor, r),
                    None => anchor_of(&pub_routine.source_anchor, pub_routine),
                },
                evidence_path: evidence,
                additional_paths: None,
                affected_objects: Vec::new(),
                affected_tables: vec![table.as_str().into()],
                fix_options: vec![FixOption {
                    description: format!(
                        "Treat {table} as part of this event's effect surface for permission/transaction reasoning."
                    ).into(),
                    safety: "high".into(),
                }],
                provenance: vec![Evidence {
                    source: "tree-sitter",
                    note: None,
                }],
                actionable_anchor: None,
                fingerprint: None,
                event_kind: publisher_event_kind.clone(),
                cross_extension_subscribers: cross_ext,
                cohort_contexts: None,
                loose_subject: Some(loose_subject.clone()),
            };
            finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
            findings.push(finding);
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    // Was computed and silently discarded — surface it so a capped publisher's
    // dropped-finding count is visible instead of vanishing. `add_skip` only
    // inserts when > 0, so this is additive: byte-identical output whenever no
    // publisher exceeds `D45_MAX_PER_PUBLISHER`.
    stats.add_skip("outputCapped", truncated);
    stats.add_skip(CONFIGURED_ONLY, skipped_configured_only);
    stats.add_cut("relayNodeCap", relay_caps);
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}

#[cfg(test)]
mod tests {
    use super::also_writes;

    /// By hand, because no workspace gives a "no" here: the publisher's cone follows the same
    /// subscribers whose writes are reported.
    #[test]
    fn an_arms_write_makes_publisher_also_writes_unknown() {
        assert_eq!(also_writes(false, false, "complete"), "no");
        assert_eq!(also_writes(false, true, "complete"), "unknown");
        assert_eq!(also_writes(false, false, "partial"), "unknown");
        assert_eq!(also_writes(true, true, "partial"), "yes");
    }
}
