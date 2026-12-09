//! D54 — Event published inside a `[TryFunction]` cone. A try boundary swallows
//! errors raised by SUBSCRIBERS of any event published under it — third-party
//! subscriber failures are silenced and their partial writes survive.
//! BCQuality-adjacent; the transitive form is unique to this engine's call graph.
//!
//! For each [TryFunction] routine: BFS over the combined graph's CALL edges
//! (never `event-dispatch` — the cone is the routine's own synchronous closure;
//! never `dynamic` — unresolved). Every reachable `event-publisher` routine is
//! one finding; the BFS parent chain is the evidence path. An event's own body is
//! empty (AL0286), but ENG-494: an `#if` arm or an event attribute under `#if`
//! can make the same routine a plain procedure in another build, so the walk goes
//! on through every reached routine.
//!
//! Severity: medium. Confidence: likely when the publisher is called directly
//! from the try body (2-node chain), possible otherwise. One finding per
//! (try routine, publisher), uncapped (ENG-101: until then capped at 5 per try
//! routine, skip bucket `cappedPerTryRoutine`).

use std::collections::{HashMap, HashSet, VecDeque};

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::{anchor_of, dedupe_alternate_declarations};
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::attributes::has_attribute;
use crate::program::model::workspace::Model;

pub(crate) const DETECTOR: &str = "d54-publish-in-tryfunction-cone";

pub fn detect_d54(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;
    let mut skipped_no_publisher_reached = 0u64;

    for routine in &ws.routines {
        if !has_attribute(&routine.attributes_parsed, "TryFunction") {
            continue;
        }
        if !routine.body_available || routine.parse_incomplete {
            continue;
        }
        candidates_considered += 1;

        // Each reached id's caller and the call site it was reached through.
        let mut parent: HashMap<&str, (&str, Option<&str>)> = HashMap::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut queue: VecDeque<&str> = VecDeque::new();
        seen.insert(routine.id.as_str());
        queue.push_back(routine.id.as_str());
        let mut reached: Vec<&crate::program::model::workspace::ModelRoutine> = Vec::new();

        while let Some(cur) = queue.pop_front() {
            let Some(edges) = ctx.graph.edges_by_from.get(cur) else {
                continue;
            };
            for e in edges {
                // Never cross INTO subscribers (event-dispatch) or through
                // unresolved dynamic edges.
                if crate::engine::l4::combined_graph::is_subscriber_edge(&e.kind)
                    || e.kind == "dynamic"
                {
                    continue;
                }
                if seen.contains(e.to.as_str()) {
                    continue;
                }
                seen.insert(e.to.as_str());
                parent.insert(e.to.as_str(), (cur, e.callsite_id.as_deref()));
                let Some(target) = ctx.routine_by_id.get(e.to.as_str()) else {
                    continue;
                };
                // ENG-494: an event is reached when any row of the id declares one (a dual-role
                // subscriber, an `#if` arm). The walk goes on through the id only as master's did:
                // when its row is not an event publisher. Walking through an event that is a plain
                // procedure in another build joined hops from builds that exclude each other (sol r4
                // #2: a call guarded by `#if X` into a routine whose own call is under `#if not X`);
                // the `#if`-aware walk is ENG-525.
                if let Some(event) = ctx.event_row(&target.id) {
                    reached.push(event);
                }
                if target.kind != "event-publisher" {
                    queue.push_back(e.to.as_str());
                }
            }
        }

        if reached.is_empty() {
            skipped_no_publisher_reached += 1;
            continue;
        }

        for publisher in reached {
            // Chain: try routine -> ... -> publisher (via BFS parents).
            // Each step with the call site that leaves it (none for the publisher).
            let mut chain: Vec<(&str, Option<&str>)> = vec![(publisher.id.as_str(), None)];
            let mut cur = publisher.id.as_str();
            while let Some(&(p, site)) = parent.get(cur) {
                chain.push((p, site));
                cur = p;
            }
            chain.reverse();
            let direct = chain.len() == 2;

            // The try routine's own row, not `routine_by_id`'s: a routine declared in
            // several `#if` arms has one id and one row per arm (sol r1).
            let path: Vec<EvidenceStep> = chain
                .iter()
                .filter_map(|&(rid, site)| {
                    if rid == routine.id {
                        Some(routine)
                    } else if rid == publisher.id {
                        // ENG-494: the arm that declares the event.
                        Some(publisher)
                    } else if let Some(site) = site {
                        // ENG-494: a hop is the arm whose body makes the next call.
                        ctx.routine_for_site(rid, site)
                    } else {
                        ctx.routine_by_id.get(rid).copied()
                    }
                })
                .map(|r| EvidenceStep {
                    routine_id: r.id.clone(),
                    operation_id: None,
                    callsite_id: None,
                    loop_id: None,
                    source_anchor: anchor_of(&r.source_anchor, r),
                    // The last step only: a hop that is also an event in another build runs as a procedure here.
                    note: if std::ptr::eq(r, publisher) {
                        format!("event publisher {}", r.name)
                    } else if has_attribute(&r.attributes_parsed, "TryFunction") {
                        format!("[TryFunction] {}", r.name)
                    } else {
                        r.name.clone()
                    },
                })
                .collect();

            let confidence: FindingConfidence =
                to_confidence(&[], if direct { "likely" } else { "possible" });
            let mut finding = Finding {
                id: format!("d54/{}/{}", routine.id, publisher.id),
                // ENG-101 (owner decision 2026-11-18): the publisher is part of the
                // root cause. Each publisher is its own hazard (its own subscribers,
                // its own fix), so it gets its own fingerprint; keyed by the try
                // routine alone, the five publishers of one TryFunction shared one,
                // and suppressing one suppressed all. Its internal routine id is
                // swapped for its stable id before hashing (`fingerprint_of`).
                root_cause_key: format!("d54/{}/{}", routine.id, publisher.id),
                detector: DETECTOR.to_string(),
                title: format!(
                    "Event published inside TryFunction cone{}",
                    if direct { "" } else { " (via callee)" }
                )
                .into(),
                root_cause: format!(
                    "{} is a TryFunction that {} the event publisher {} — errors raised by \
                     subscribers are swallowed by the try boundary, silencing third-party \
                     failures.",
                    routine.name,
                    if direct {
                        "directly calls"
                    } else {
                        "transitively reaches"
                    },
                    publisher.name
                ),
                severity: "medium".to_string(),
                confidence,
                primary_location: anchor_of(&routine.source_anchor, routine),
                evidence_path: path,
                additional_paths: None,
                affected_objects: id_list([
                    routine.object_id.as_str(),
                    publisher.object_id.as_str(),
                ]),
                affected_tables: Vec::new(),
                fix_options: vec![FixOption {
                    description: "Move the event publish outside the TryFunction boundary, or \
                                  document that subscriber errors are intentionally suppressed \
                                  on this path."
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

    // No cap (ENG-101 review r1): each publisher is its own finding with its own
    // fingerprint, so a cap would decide which fingerprints exist (a new publisher
    // could evict a baselined one, or stay invisible to the baseline). A TryFunction
    // declared in several `#if` arms (one routine id) emits each pair once per arm.
    let mut findings = dedupe_alternate_declarations(findings);
    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates_considered, emitted);
    stats.add_skip("noPublisherReached", skipped_no_publisher_reached);
    Ok(DetectorOutput::no_diag(findings, stats))
}
