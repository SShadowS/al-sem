//! D7 — recursive event expansion. Port of al-sem
//! `src/detectors/d7-recursive-event-expansion.ts`.
//!
//! The SCCs of the COMBINED graph (`ctx.graph.edges_by_from`, following `e.to`, every edge kind).
//! Keep an SCC of size >= 2 IFF it has an `event-dispatch` edge WITHIN the SCC AND a
//! primary member. Reports an event-subscriber cycle that can recurse unboundedly.
//!
//! ## The SCCs: the relation's, not a search of d7's own
//! `ctx.graph_sccs()` is `rel.scc()` (checked to be `ctx.graph`'s): `ExecRelation::new` computes it once (`analysis::graph_scc`, the
//! iterative `l4::scc::tarjan_scc`) over the same `nodes` and every edge's `to`, so its SCC
//! sets are exactly the ones d7's own recursive Tarjan found. ENG-692 removed that search: it
//! repeated the work and recursed once per DFS level. Neither SCC order nor member order reaches
//! a finding: members are sorted by the INTERNAL RoutineId string (`[...scc].sort()`), which is
//! what `id = d7/{members.join(",")}` keys on, and the findings are sorted by id; the projection
//! then rewrites each internal id to stable form. The old search is the tests' reference.
//!
//! `candidatesConsidered = (sccs of size>=2).length`. confidence
//! `to_confidence(&[], "likely")`. severity high.

use std::collections::{BTreeSet, HashSet};

use crate::engine::l4::combined_graph::CombinedEdge;
use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, LooseSubject, SourceAnchor,
    id_list,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::PAnchor;
use crate::program::model::workspace::{Model, ModelRoutine};

pub(crate) const DETECTOR: &str = "d7-recursive-event-expansion";

/// The fallback anchor for a routine missing from `routine_by_id` — al-sem's
/// `{ sourceUnitId: "", range: 0s, enclosingRoutineId: id, syntaxKind: "routine" }`.
fn fallback_anchor(id: &str) -> SourceAnchor {
    SourceAnchor {
        source_unit_id: String::new(),
        start_line: 0,
        start_column: 0,
        end_line: 0,
        end_column: 0,
        enclosing_routine_id: id.to_string(),
        syntax_kind: "routine".to_string(),
        normalized_text_hash: None,
        leading_context_hash: None,
        trailing_context_hash: None,
    }
}

/// Build a routine's own `SourceAnchor` (`routine.sourceAnchor`) in internal form.
fn routine_anchor(a: &PAnchor, routine: &ModelRoutine) -> SourceAnchor {
    super::anchor_of(a, routine)
}

pub fn detect_d7(
    _resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let sccs: Vec<&Vec<String>> = ctx
        .graph_sccs()
        .sccs
        .iter()
        .map(|s| &s.members)
        .filter(|members| members.len() >= 2)
        .collect();
    Ok(d7_of_sccs(ctx, sccs))
}

/// d7's findings for the combined graph's SCCs of size >= 2 (in any order; see the module doc).
fn d7_of_sccs(ctx: &DetectorContext, sccs: Vec<&Vec<String>>) -> DetectorOutput {
    let fp_index = &ctx.fingerprint_index;
    let graph = &ctx.graph;

    let candidates_considered = sccs.len();
    let mut findings: Vec<Finding> = Vec::new();

    let empty: Vec<CombinedEdge> = Vec::new();

    for scc in sccs {
        let in_set: HashSet<&str> = scc.iter().map(|s| s.as_str()).collect();
        let has_event_edge = scc.iter().any(|from| {
            graph
                .edges_by_from
                .get(from)
                .unwrap_or(&empty)
                .iter()
                .any(|e| e.kind == "event-dispatch" && in_set.contains(e.to.as_str()))
        });
        if !has_event_edge {
            continue;
        }
        // roleOf(routine) === "primary": source-only ⇒ any indexed routine is
        // primary. The SCC contains only combined-graph nodes (workspace routines),
        // so a member that resolves in routine_by_id is primary.
        let has_primary = scc
            .iter()
            .any(|id| ctx.routine_by_id.contains_key(id.as_str()));
        if !has_primary {
            continue;
        }

        // `[...scc].sort()` — sort by the INTERNAL RoutineId string.
        let mut sorted_scc: Vec<String> = scc.clone();
        sorted_scc.sort();

        let path: Vec<EvidenceStep> = sorted_scc
            .iter()
            .map(|id| {
                // The id's last row, as on master. Preferring an event's own `#if` arm could cite an
                // arm that is not in the cycle (sol r4 #3; the arm-aware citation is ENG-525).
                let routine = ctx.routine_by_id.get(id.as_str()).copied();
                let (anchor, note) = match routine {
                    Some(r) => (
                        routine_anchor(&r.source_anchor, r),
                        format!("participant: {}", r.name),
                    ),
                    None => (fallback_anchor(id), format!("participant: {id}")),
                };
                EvidenceStep {
                    routine_id: id.clone(),
                    operation_id: None,
                    callsite_id: None,
                    loop_id: None,
                    source_anchor: anchor,
                    note,
                }
            })
            .collect();

        let Some(first_id) = sorted_scc.first() else {
            continue;
        };
        let Some(anchor_routine) = ctx.routine_by_id.get(first_id.as_str()).copied() else {
            continue;
        };

        // rootCause: "Routines A → B → ... → first.name form an event-dispatch cycle ..."
        let chain: Vec<String> = sorted_scc
            .iter()
            .map(|id| {
                ctx.routine_by_id
                    .get(id.as_str())
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| id.clone())
            })
            .collect();
        let root_cause = format!(
            "Routines {} → {} form an event-dispatch cycle — invoking any of them at runtime can \
             trigger unbounded recursion.",
            chain.join(" → "),
            anchor_routine.name
        );

        // affectedObjects: sorted-deduped member objectIds (over the SORTED scc).
        let mut affected_objects: Vec<String> = Vec::new();
        {
            let mut seen: HashSet<String> = HashSet::new();
            for id in &sorted_scc {
                if let Some(r) = ctx.routine_by_id.get(id.as_str())
                    && seen.insert(r.object_id.clone())
                {
                    affected_objects.push(r.object_id.clone());
                }
            }
            affected_objects.sort();
        }

        let confidence: FindingConfidence = to_confidence(&[], "likely");

        let id = format!("d7/{}", sorted_scc.join(","));
        let root_cause_key = id.clone();

        // #252: the cycle's events and objects, on its first object. Event and
        // object ids name no routine, and the anchor (first member by internal id)
        // can move to another object on a rename, so the loose object is fixed here.
        let event_ids: BTreeSet<&str> = sorted_scc
            .iter()
            .flat_map(|from| graph.edges_by_from.get(from).unwrap_or(&empty))
            .filter(|e| e.kind == "event-dispatch" && in_set.contains(e.to.as_str()))
            .filter_map(|e| e.event_id.as_deref())
            .collect();
        let loose_subject = LooseSubject {
            object_id: affected_objects.first().cloned(),
            key: format!(
                "d7/{}|{}",
                event_ids.into_iter().collect::<Vec<_>>().join(","),
                affected_objects.join(",")
            ),
            own_table: false,
        };

        let mut finding = Finding {
            id,
            root_cause_key,
            detector: DETECTOR.to_string(),
            title: "Event subscriber chain forms a cycle".into(),
            root_cause,
            severity: "high".to_string(),
            confidence,
            primary_location: routine_anchor(&anchor_routine.source_anchor, anchor_routine),
            evidence_path: path,
            additional_paths: None,
            affected_objects: id_list(affected_objects),
            affected_tables: Vec::new(),
            fix_options: vec![FixOption {
                description:
                    "Break the cycle: either remove one of the event publishes from a subscriber, \
                     or gate the publish on a 'currently-processing' flag."
                        .into(),
                safety: "low".into(),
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
            loose_subject: Some(loose_subject),
        };
        finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
        findings.push(finding);
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));

    let emitted = findings.len();
    DetectorOutput {
        findings,
        stats: DetectorStats::new(DETECTOR, candidates_considered, emitted),
        diagnostics: vec![],
        d1_cohort_index: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l4::combined_graph::PrimaryGraph;
    use crate::engine::l5::test_support::{edge_kind, empty_artifacts, graph_from_edges, routine};
    use std::collections::HashMap;

    /// d7's own recursive Tarjan before ENG-692, verbatim: the reference.
    struct Tarjan<'a> {
        edges_by_from: &'a HashMap<String, Vec<CombinedEdge>>,
        index: usize,
        indices: HashMap<String, usize>,
        lowlink: HashMap<String, usize>,
        on_stack: HashSet<String>,
        stack: Vec<String>,
        sccs: Vec<Vec<String>>,
    }

    impl<'a> Tarjan<'a> {
        fn strongconnect(&mut self, v: &str) {
            self.indices.insert(v.to_string(), self.index);
            self.lowlink.insert(v.to_string(), self.index);
            self.index += 1;
            self.stack.push(v.to_string());
            self.on_stack.insert(v.to_string());

            let empty: Vec<CombinedEdge> = Vec::new();
            let tos: Vec<String> = self
                .edges_by_from
                .get(v)
                .unwrap_or(&empty)
                .iter()
                .map(|e| e.to.clone())
                .collect();
            for w in &tos {
                if !self.indices.contains_key(w) {
                    self.strongconnect(w);
                    let lvl = *self.lowlink.get(v).unwrap_or(&0);
                    let lwl = *self.lowlink.get(w).unwrap_or(&0);
                    self.lowlink.insert(v.to_string(), lvl.min(lwl));
                } else if self.on_stack.contains(w) {
                    let lvl = *self.lowlink.get(v).unwrap_or(&0);
                    let iwl = *self.indices.get(w).unwrap_or(&0);
                    self.lowlink.insert(v.to_string(), lvl.min(iwl));
                }
            }

            if self.lowlink.get(v) == self.indices.get(v) {
                let mut scc: Vec<String> = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack.remove(&w);
                    let is_root = w == v;
                    scc.push(w);
                    if is_root {
                        break;
                    }
                }
                self.sccs.push(scc);
            }
        }
    }

    fn reference_sccs(graph: &PrimaryGraph) -> Vec<Vec<String>> {
        let mut t = Tarjan {
            edges_by_from: &graph.edges_by_from,
            index: 0,
            indices: HashMap::new(),
            lowlink: HashMap::new(),
            on_stack: HashSet::new(),
            stack: Vec::new(),
            sccs: Vec::new(),
        };
        for v in &graph.nodes {
            if !t.indices.contains_key(v) {
                t.strongconnect(v);
            }
        }
        t.sccs
    }

    /// d7 as it ran before ENG-692: its own search, then the same body.
    fn reference_d7(ctx: &DetectorContext) -> DetectorOutput {
        let sccs = reference_sccs(&ctx.graph);
        d7_of_sccs(ctx, sccs.iter().filter(|s| s.len() >= 2).collect())
    }

    /// A small deterministic generator (no new dependency).
    struct Lcg(u64);
    impl Lcg {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
    }

    /// d7 on the relation's SCCs gives exactly the old output: random combined graphs with
    /// event-dispatch and plain edges, self-loops, duplicate edges, targets outside `nodes`,
    /// and members with and without a routine (primary or not).
    #[test]
    fn d7_on_the_relation_sccs_equals_its_old_recursive_search() {
        let mut rng = Lcg(692);
        let mut findings_seen = 0;
        for case in 0..1500 {
            let n = 1 + rng.below(24) as usize;
            let names: Vec<String> = (0..n + 3).map(|i| format!("r{i:02}")).collect();
            let mut edges = Vec::new();
            for e in 0..rng.below(3 * n as u64 + 1) {
                // Either end may lie outside `nodes` (the last 3 names): a target outside is
                // searched with its own edges, so a cycle can pass through it (Opus/sol r1).
                let from = &names[rng.below(names.len() as u64) as usize];
                let to = &names[rng.below(names.len() as u64) as usize];
                let kind = if rng.below(3) == 0 {
                    "event-dispatch"
                } else {
                    "direct"
                };
                edges.push(edge_kind(from, to, &format!("c{e}"), kind));
            }
            let nodes: Vec<&str> = names[..n].iter().map(String::as_str).collect();
            let routines: Vec<ModelRoutine> = names
                .iter()
                .filter(|_| rng.below(2) == 0)
                .map(|id| routine(id, "procedure"))
                .collect();
            let art = empty_artifacts(graph_from_edges(&nodes, &edges), HashMap::new());
            let ctx = DetectorContext::new(&routines, &[], &[], &art, None, None);
            let new = detect_d7(&crate::engine::l5::test_support::empty_resolved(), &ctx)
                .expect("d7 runs");
            let old = reference_d7(&ctx);
            assert_eq!(new, old, "case {case}: {edges:#?}");
            findings_seen += new.findings.len();
        }
        assert!(
            findings_seen > 100,
            "precondition: the cases make findings ({findings_seen})"
        );
    }

    /// SCCs set for one graph are refused for another (sol r1 on ENG-692: with `graph` replaced
    /// after the artifacts were built, d7 would read the old graph's SCCs and miss this cycle).
    #[test]
    #[should_panic(expected = "`scc` was computed for another graph")]
    fn d7_refuses_sccs_of_another_graph() {
        let routines = vec![routine("a", "procedure"), routine("b", "procedure")];
        let mut art = empty_artifacts(graph_from_edges(&["a", "b"], &[]), HashMap::new());
        art.graph = std::sync::Arc::new(graph_from_edges(
            &["a", "b"],
            &[
                edge_kind("a", "b", "c1", "event-dispatch"),
                edge_kind("b", "a", "c2", "direct"),
            ],
        ));
        let ctx = DetectorContext::new(&routines, &[], &[], &art, None, None);
        let _ = detect_d7(&crate::engine::l5::test_support::empty_resolved(), &ctx);
    }

    /// A 200,000-routine event-dispatch cycle: d7 finds it on a default test thread. The old
    /// recursive search used one stack frame per routine of the chain and overflowed here
    /// (run by hand on ENG-692, recorded in its notes).
    #[test]
    fn d7_finds_a_200k_routine_cycle_without_recursing() {
        const N: usize = 200_000;
        let names: Vec<String> = (0..N).map(|i| format!("r{i:06}")).collect();
        let edges: Vec<CombinedEdge> = (0..N)
            .map(|i| {
                edge_kind(
                    &names[i],
                    &names[(i + 1) % N],
                    &format!("c{i}"),
                    "event-dispatch",
                )
            })
            .collect();
        let nodes: Vec<&str> = names.iter().map(String::as_str).collect();
        let routines = vec![routine(&names[0], "procedure")];
        let art = empty_artifacts(graph_from_edges(&nodes, &edges), HashMap::new());
        let ctx = DetectorContext::new(&routines, &[], &[], &art, None, None);
        let out =
            detect_d7(&crate::engine::l5::test_support::empty_resolved(), &ctx).expect("d7 runs");
        assert_eq!(out.stats.candidates_considered, 1);
        assert_eq!(out.findings.len(), 1);
    }
}
