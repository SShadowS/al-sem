//! Native oracles for the event-flow substrate. Ground-truth-free: each builds a
//! synthetic `EventGraph` directly and asserts the index/query/fan-out/chain
//! output (correct + SORTED + unresolved-excluded), mirroring al-sem's probe-style
//! soundness oracles (not a byte-diff golden).

#![cfg(test)]

use std::collections::{BTreeSet, HashMap};

use super::*;
use crate::engine::l4::combined_graph::CombinedEdge;
use crate::engine::l5::test_support::{coverage, routine, summary};
use crate::program::model::events::{EventEdge, EventGraph, EventSymbol, Evidence};

fn ev(id: &str, publisher_routine: Option<&str>, name: &str, kind: &str) -> EventSymbol {
    EventSymbol {
        id: id.to_string(),
        publisher_object_id: "app/Codeunit/1".to_string(),
        publisher_routine_id: publisher_routine.map(|s| s.to_string()),
        publisher_stable_routine_id: publisher_routine.map(|s| format!("stable::{s}")),
        event_name: name.to_string(),
        event_kind: kind.to_string(),
        element_name: None,
        signature_hash: String::new(),
        parameters: Vec::new(),
        isolated: None,
        provenance: vec![Evidence {
            source: "tree-sitter".to_string(),
            note: None,
        }],
        publisher_ref: None,
    }
}

fn edge(event_id: &str, subscriber: &str, resolution: &str) -> EventEdge {
    EventEdge {
        event_id: event_id.to_string(),
        subscriber_routine_id: subscriber.to_string(),
        subscriber_stable_routine_id: format!("stable::{subscriber}"),
        subscriber_app_id: "app".to_string(),
        resolution: resolution.to_string(),
        provenance: vec![Evidence {
            source: "tree-sitter".to_string(),
            note: None,
        }],
        conditional: false,
        mixed_readings: false,
    }
}

fn no_deps() -> BTreeSet<String> {
    BTreeSet::new()
}

// ---------------------------------------------------------------------------
// event_kind_of
// ---------------------------------------------------------------------------

#[test]
fn event_kind_of_passes_business_and_internal_else_integration() {
    assert_eq!(event_kind_of("business"), "business");
    assert_eq!(event_kind_of("internal"), "internal");
    assert_eq!(event_kind_of("integration"), "integration");
    assert_eq!(event_kind_of("trigger"), "integration");
    assert_eq!(event_kind_of("unknown"), "integration");
    assert_eq!(event_kind_of(""), "integration");
    assert_eq!(event_kind_of("anything-else"), "integration");
}

// ---------------------------------------------------------------------------
// build_event_flow_indexes
// ---------------------------------------------------------------------------

/// 1 publisher `P`, 2 events `E1`/`E2`; resolved edges (s2→E1, s1→E1) + an
/// unresolved edge (s3→E2). The unresolved edge must be EXCLUDED from
/// subscribers/publishers, and every list must be sorted.
fn synthetic_graph() -> EventGraph {
    EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("P"), "OnBar", "business"),
        ],
        edges: vec![
            edge("E1", "s2", "resolved"),
            edge("E1", "s1", "resolved"),
            edge("E2", "s3", "maybe"), // unresolved → excluded
        ],
    }
}

#[test]
fn build_indexes_publisher_and_events_by_publisher() {
    let g = synthetic_graph();
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());

    // events_by_publisher sorted: E1, E2.
    assert_eq!(
        ix.events_by_publisher.get("P"),
        Some(&vec!["E1".to_string(), "E2".to_string()])
    );
    assert_eq!(ix.event_name_by_event.get("E1"), Some(&"OnFoo".to_string()));
    assert_eq!(ix.event_name_by_event.get("E2"), Some(&"OnBar".to_string()));
}

#[test]
fn build_indexes_subscribers_sorted_and_unresolved_excluded() {
    let g = synthetic_graph();
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());

    // E1 has resolved subs s1, s2 — SORTED (input was s2, s1).
    assert_eq!(
        ix.subscribers_by_event.get("E1"),
        Some(&vec!["s1".to_string(), "s2".to_string()])
    );
    // E2's only edge was unresolved → NOT present.
    assert_eq!(ix.subscribers_by_event.get("E2"), None);
}

/// ENG-495: one event id with two publishers (`#if` arms with different signatures; alc compiles each build,
/// /work/.al-sem/engine-notes/eng495/probe-if, and the model lists both, as `events fanout` shows) keeps both in
/// `events_by_publisher`.
#[test]
fn build_indexes_keeps_every_publisher_of_a_shared_event_id() {
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("PInt"), "OnIf", "integration"),
            ev("E1", Some("PText"), "OnIf", "integration"),
        ],
        edges: vec![edge("E1", "s1", "resolved")],
    };
    let ix = build_event_flow_indexes(&g, &[], &no_deps());
    let publishers: Vec<&str> = ix
        .events_by_publisher
        .iter()
        .filter(|(_, evs)| evs.iter().any(|e| e == "E1"))
        .map(|(p, _)| p.as_str())
        .collect();
    assert_eq!(publishers, ["PInt", "PText"]);
    // The shared id's subscriber is listed once, whichever arm it binds in a build.
    assert_eq!(
        ix.subscribers_by_event.get("E1"),
        Some(&vec!["s1".to_string()])
    );
}

#[test]
fn primary_routines_excludes_dep_set() {
    let g = synthetic_graph();
    let rs = vec![
        routine("P", "event-publisher"),
        routine("s1", "event-subscriber"),
        routine("dep1", "procedure"),
    ];
    let mut deps = BTreeSet::new();
    deps.insert("dep1".to_string());
    let ix = build_event_flow_indexes(&g, &rs, &deps);

    assert!(ix.primary_routines.contains("P"));
    assert!(ix.primary_routines.contains("s1"));
    assert!(!ix.primary_routines.contains("dep1"));
}

// ---------------------------------------------------------------------------
// query helpers
// ---------------------------------------------------------------------------

#[test]
fn get_subscribers_of_publisher_unions_sorted() {
    // P publishes E1 {s1,s2} and E2 {s2,s4}; union sorted dedup = s1,s2,s4.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("P"), "OnBar", "integration"),
        ],
        edges: vec![
            edge("E1", "s2", "resolved"),
            edge("E1", "s1", "resolved"),
            edge("E2", "s4", "resolved"),
            edge("E2", "s2", "resolved"),
        ],
    };
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    assert_eq!(
        get_subscribers_of_publisher("P", &ix),
        vec!["s1".to_string(), "s2".to_string(), "s4".to_string()]
    );
    // Unknown publisher → empty.
    assert!(get_subscribers_of_publisher("nope", &ix).is_empty());
}

#[test]
fn get_subscribers_of_event_sorted_and_unresolved_excluded() {
    let g = synthetic_graph();
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());

    assert_eq!(
        get_subscribers_of_event("E1", &ix),
        vec!["s1".to_string(), "s2".to_string()]
    );
    assert!(get_subscribers_of_event("E2", &ix).is_empty());
}

// ---------------------------------------------------------------------------
// compute_fanout
// ---------------------------------------------------------------------------

#[test]
fn compute_fanout_counts_and_coverage_states() {
    let g = synthetic_graph();
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());

    // Summaries: s1 complete, s2 partial → E1 capabilityComposition = partial.
    let mut summaries: HashMap<String, FullRoutineSummary> = HashMap::new();
    summaries.insert(
        "s1".to_string(),
        summary("s1", vec![], vec![], Some(coverage("complete"))),
    );
    summaries.insert(
        "s2".to_string(),
        summary("s2", vec![], vec![], Some(coverage("partial"))),
    );

    let fan = compute_fanout(&g, &ix, &summaries);
    assert_eq!(fan.len(), 2);

    // Sorted by (publisher, eventName, eventId): OnBar(E2) before OnFoo(E1).
    let e2 = &fan[0];
    assert_eq!(e2.event_id, "E2");
    assert_eq!(e2.event_name, "OnBar");
    assert_eq!(e2.event_kind, "business");
    // E2: only an unresolved edge → 0 resolved subscribers.
    assert_eq!(e2.direct_subscriber_count, 0);
    // 1 total edge, 1 unresolved → dispatch partial; 0 subs → capability unknown.
    assert_eq!(e2.coverage.dispatch_edges, "partial");
    assert_eq!(e2.coverage.subscriber_discovery, "partial");
    assert_eq!(e2.coverage.capability_composition, "unknown");

    let e1 = &fan[1];
    assert_eq!(e1.event_id, "E1");
    assert_eq!(e1.event_name, "OnFoo");
    assert_eq!(e1.event_kind, "integration");
    assert_eq!(e1.direct_subscriber_count, 2);
    // 2 edges all resolved → dispatch complete; one subscriber partial → partial.
    assert_eq!(e1.coverage.dispatch_edges, "complete");
    assert_eq!(e1.coverage.capability_composition, "partial");
}

#[test]
fn compute_fanout_missing_summary_is_unknown() {
    // E1 has resolved subs but NO summary for one → capabilityComposition unknown.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![ev("E1", Some("P"), "OnFoo", "integration")],
        edges: vec![edge("E1", "s1", "resolved")],
    };
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let summaries: HashMap<String, FullRoutineSummary> = HashMap::new(); // none
    let fan = compute_fanout(&g, &ix, &summaries);
    assert_eq!(fan[0].coverage.capability_composition, "unknown");

    // With a summary that HAS coverage=complete → complete.
    let mut summaries2: HashMap<String, FullRoutineSummary> = HashMap::new();
    summaries2.insert(
        "s1".to_string(),
        summary("s1", vec![], vec![], Some(coverage("complete"))),
    );
    let fan2 = compute_fanout(&g, &ix, &summaries2);
    assert_eq!(fan2[0].coverage.capability_composition, "complete");

    // Summary present but NO coverage record → undefined status → unknown.
    let mut summaries3: HashMap<String, FullRoutineSummary> = HashMap::new();
    summaries3.insert("s1".to_string(), summary("s1", vec![], vec![], None));
    let fan3 = compute_fanout(&g, &ix, &summaries3);
    assert_eq!(fan3[0].coverage.capability_composition, "unknown");
}

#[test]
fn compute_fanout_report_scope_and_summary() {
    let g = synthetic_graph();
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let summaries: HashMap<String, FullRoutineSummary> = HashMap::new();

    let rep = compute_fanout_report(&g, &ix, &summaries, Scope::All);
    assert_eq!(rep.total_events, 2);
    assert_eq!(rep.total_publishers, 1);
    // E2 has 0 resolved subs → zeroSubscriberEvents counts it.
    assert_eq!(rep.zero_subscriber_events, 1);
    assert_eq!(rep.hot_events, 0);
    // E2 dispatch partial → coverage_partial_events counts it.
    assert_eq!(rep.coverage_partial_events, 1);
}

// ---------------------------------------------------------------------------
// walk_event_chain
// ---------------------------------------------------------------------------

#[test]
fn walk_event_chain_two_hop() {
    // P --E1--> s1 ; s1 --E2--> s2. Chain: root(P) -> dispatch(E1) -> sub(s1)
    //                                      -> dispatch(E2) -> sub(s2).
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("s1"), "OnBar", "integration"),
        ],
        edges: vec![edge("E1", "s1", "resolved"), edge("E2", "s2", "resolved")],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("s1", "event-publisher"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let tree = walk_event_chain("P", &ix, &ChainWalkOptions::default());

    assert_eq!(tree.kind, "root");
    assert_eq!(tree.routine_id, Some("P".to_string()));
    assert_eq!(tree.children.len(), 1);

    let disp_e1 = &tree.children[0];
    assert_eq!(disp_e1.kind, "event-dispatch");
    assert_eq!(disp_e1.event_id, Some("E1".to_string()));
    assert_eq!(disp_e1.event_name, Some("OnFoo".to_string()));
    assert_eq!(disp_e1.children.len(), 1);

    let sub_s1 = &disp_e1.children[0];
    assert_eq!(sub_s1.kind, "subscriber");
    assert_eq!(sub_s1.routine_id, Some("s1".to_string()));
    assert_eq!(sub_s1.children.len(), 1);

    let disp_e2 = &sub_s1.children[0];
    assert_eq!(disp_e2.kind, "event-dispatch");
    assert_eq!(disp_e2.event_id, Some("E2".to_string()));
    assert_eq!(disp_e2.children.len(), 1);

    let sub_s2 = &disp_e2.children[0];
    assert_eq!(sub_s2.kind, "subscriber");
    assert_eq!(sub_s2.routine_id, Some("s2".to_string()));
    assert!(sub_s2.children.is_empty());
}

#[test]
fn walk_event_chain_cycle_terminates() {
    // P --E1--> Q ; Q --E2--> P. Walking from P must detect the cycle when E2's
    // subscriber P is already on the active path — no infinite loop.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("Q"), "OnBar", "integration"),
        ],
        edges: vec![edge("E1", "Q", "resolved"), edge("E2", "P", "resolved")],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("Q", "event-publisher"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let tree = walk_event_chain("P", &ix, &ChainWalkOptions::default());

    // root(P) -> dispatch(E1) -> sub(Q) -> dispatch(E2) -> sub(P){cycleDetected}
    let q = &tree.children[0].children[0];
    assert_eq!(q.routine_id, Some("Q".to_string()));
    let p_again = &q.children[0].children[0];
    assert_eq!(p_again.routine_id, Some("P".to_string()));
    assert!(p_again.cycle_detected);
    assert!(p_again.children.is_empty());
}

#[test]
fn walk_event_chain_depth_bound_truncates() {
    // P --E1--> s1 ; s1 --E2--> s2. With max_depth = 1, the subscribers of E1 would
    // land at depth 1 (>= max_depth) → the dispatch node is depth_truncated and has
    // NO subscriber children.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("s1"), "OnBar", "integration"),
        ],
        edges: vec![edge("E1", "s1", "resolved"), edge("E2", "s2", "resolved")],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("s1", "event-publisher"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let tree = walk_event_chain(
        "P",
        &ix,
        &ChainWalkOptions {
            max_depth: Some(1),
            max_nodes: None,
        },
    );
    let disp = &tree.children[0];
    assert_eq!(disp.event_id, Some("E1".to_string()));
    assert!(disp.depth_truncated);
    assert!(disp.children.is_empty());
}

#[test]
fn walk_event_chain_node_budget_bounds() {
    // max_nodes = 1: root consumes the only node; expand sees budget <= 0 and emits
    // nothing.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![ev("E1", Some("P"), "OnFoo", "integration")],
        edges: vec![edge("E1", "s1", "resolved")],
    };
    let rs = vec![routine("P", "event-publisher")];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let tree = walk_event_chain(
        "P",
        &ix,
        &ChainWalkOptions {
            max_depth: None,
            max_nodes: Some(1),
        },
    );
    assert!(tree.children.is_empty());
    // ENG-257: the cut is marked on the root, whose events the cap left out.
    assert!(tree.node_truncated && !tree.depth_truncated);
}

/// ENG-257: the node cap's cuts are marked where they happen and counted. DISCRIMINATION (2026-12-08):
/// each mark's assignment in `walk_event_chain` made `false`/`Cut::None` fails its assert: `node_trunc` on
/// the event-dispatch node ("E1's subscriber loop was cut"), `cut = Cut::Nodes` in the event loop ("E2 was
/// cut"), the early `Cut::Nodes` return ("s1's E2 was cut", and `walk_event_chain_node_budget_bounds`'s
/// root); reverted, green. A dispatch marked whenever its loop ends on an empty budget (`node_trunc ||
/// (!subs.is_empty() && self.node_budget <= 0)`) fails "E1's subscribers were all walked"; reverted, green.
#[test]
fn walk_event_chain_node_cap_cuts_are_marked() {
    // P --E1--> {s1, s2, s3}; s1 publishes nothing. max_nodes = 3: root, E1, s1; s2 and s3 are cut.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![ev("E1", Some("P"), "OnFoo", "integration")],
        edges: vec![
            edge("E1", "s1", "resolved"),
            edge("E1", "s2", "resolved"),
            edge("E1", "s3", "resolved"),
        ],
    };
    let ix = build_event_flow_indexes(&g, &[routine("P", "event-publisher")], &no_deps());
    let opts = ChainWalkOptions {
        max_depth: None,
        max_nodes: Some(3),
    };
    let tree = walk_event_chain("P", &ix, &opts);
    let e1 = &tree.children[0];
    assert!(e1.node_truncated, "E1's subscriber loop was cut");
    assert_eq!(e1.children.len(), 1);
    let s1 = &e1.children[0];
    assert!(
        !s1.node_truncated && !s1.depth_truncated,
        "s1 publishes nothing: no cut"
    );
    assert!(!tree.node_truncated, "the root's one event was walked");
    let rep = compute_chain_report(&ix, &opts, Scope::All);
    assert_eq!(rep.node_truncated_nodes, 1);
    assert_eq!(rep.depth_truncated_nodes, 0);

    // P publishes E1 (no subscribers) and E2. max_nodes = 2: root, E1; the root's event loop is cut.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("P"), "OnBar", "integration"),
        ],
        edges: vec![edge("E2", "s1", "resolved")],
    };
    let ix = build_event_flow_indexes(&g, &[routine("P", "event-publisher")], &no_deps());
    let tree = walk_event_chain(
        "P",
        &ix,
        &ChainWalkOptions {
            max_depth: None,
            max_nodes: Some(2),
        },
    );
    assert_eq!(tree.children.len(), 1);
    assert!(tree.node_truncated, "E2 was cut");
    assert!(
        !tree.children[0].node_truncated,
        "E1 has no subscriber to cut"
    );

    // P --E1--> s1; s1 publishes E2. max_nodes = 3: root, E1, s1; s1's own events are cut.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("s1"), "OnBar", "integration"),
        ],
        edges: vec![edge("E1", "s1", "resolved"), edge("E2", "s2", "resolved")],
    };
    let ix = build_event_flow_indexes(
        &g,
        &[
            routine("P", "event-publisher"),
            routine("s1", "event-publisher"),
        ],
        &no_deps(),
    );
    let tree = walk_event_chain(
        "P",
        &ix,
        &ChainWalkOptions {
            max_depth: None,
            max_nodes: Some(3),
        },
    );
    let s1 = &tree.children[0].children[0];
    assert!(
        s1.children.is_empty() && s1.node_truncated,
        "s1's E2 was cut"
    );
    // s1, E1's last subscriber, took the budget's last slot: E1 left nothing out.
    assert!(
        !tree.children[0].node_truncated,
        "E1's subscribers were all walked"
    );
}

/// ENG-257: the depth cap on a subscriber's own events is marked on that subscriber, and only when it
/// publishes something. DISCRIMINATION (2026-12-08): the `Cut::Depth` return in `expand` made `Cut::None`
/// fails the first assert; the `events.is_empty()` guard removed fails the second (and
/// `walk_event_chain_node_cap_cuts_are_marked`'s "s1 publishes nothing"); reverted, green.
#[test]
fn walk_event_chain_subscriber_depth_cut_is_marked() {
    // P --E1--> {s1, t}; s1 publishes E2 (--> s2), t publishes nothing. max_depth = 2: s1's E2 would land at
    // depth 2.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("s1"), "OnBar", "integration"),
        ],
        edges: vec![
            edge("E1", "s1", "resolved"),
            edge("E1", "t", "resolved"),
            edge("E2", "s2", "resolved"),
        ],
    };
    let ix = build_event_flow_indexes(
        &g,
        &[
            routine("P", "event-publisher"),
            routine("s1", "event-publisher"),
        ],
        &no_deps(),
    );
    let opts = ChainWalkOptions {
        max_depth: Some(2),
        max_nodes: None,
    };
    let tree = walk_event_chain("P", &ix, &opts);
    let subs = &tree.children[0].children;
    let s1 = subs
        .iter()
        .find(|n| n.routine_id.as_deref() == Some("s1"))
        .unwrap();
    let t = subs
        .iter()
        .find(|n| n.routine_id.as_deref() == Some("t"))
        .unwrap();
    assert!(
        s1.depth_truncated && s1.children.is_empty(),
        "s1's E2 was cut"
    );
    assert!(!t.depth_truncated, "t publishes nothing: no cut");
    let rep = compute_chain_report(&ix, &opts, Scope::All);
    // Root P's tree marks s1; root s1's own tree (E2 at depth 0, s2 at 1) is whole.
    assert_eq!(rep.depth_truncated_nodes, 1);
    assert_eq!(rep.node_truncated_nodes, 0);
}

#[test]
fn compute_chain_report_stats() {
    // P --E1--> Q ; Q --E2--> P (cycle). Stats: 1 root, max depth, 1 cycle.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("Q"), "OnBar", "integration"),
        ],
        edges: vec![edge("E1", "Q", "resolved"), edge("E2", "P", "resolved")],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("Q", "event-publisher"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let rep = compute_chain_report(&ix, &ChainWalkOptions::default(), Scope::All);

    // Two publisher roots (P, Q) each produce a chain.
    assert_eq!(rep.total_roots, 2);
    assert_eq!(rep.roots_with_events, 2);
    // At least one cycle detected across the two roots.
    assert!(rep.cycles_detected >= 1);
}

// ---------------------------------------------------------------------------
// collect_relay_subscribers — direct oracles
// ---------------------------------------------------------------------------

/// Build a minimal `CombinedEdge` (direct call) from `from` to `to`.
fn call_edge(from: &str, to: &str) -> CombinedEdge {
    CombinedEdge {
        from: from.to_string(),
        to: to.to_string(),
        kind: "direct".to_string(),
        callsite_id: None,
        operation_id: None,
        event_id: None,
        subscriber_app_id: None,
        dispatch: None,
        resolution: "resolved".to_string(),
    }
}

/// Build the `edges_by_from` map from a list of `(from, to)` pairs.
fn edges_map(pairs: &[(&str, &str)]) -> HashMap<String, Vec<CombinedEdge>> {
    let mut m: HashMap<String, Vec<CombinedEdge>> = HashMap::new();
    for &(f, t) in pairs {
        m.entry(f.to_string()).or_default().push(call_edge(f, t));
    }
    m
}

/// Oracle 1: relay cycle terminates.
///
/// Setup: publisher P publishes E1; subscriber Sub1 subscribes to E1.
/// Sub1's body calls relay publisher RelayP. RelayP publishes E2.
/// Sub2 subscribes to E2. Sub2's body calls back to P (cycle back to the root).
/// The `visited_pubs` guard must prevent infinite re-expansion of P.
/// Expected result: {Sub1 → depth 1, Sub2 → depth 2} — the cycle edge back to P
/// is silently dropped (P is already in `visited_pubs` from the start).
#[test]
fn collect_relay_subscribers_cycle_terminates() {
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("RelayP"), "OnBar", "integration"),
        ],
        edges: vec![
            edge("E1", "Sub1", "resolved"),
            edge("E2", "Sub2", "resolved"),
        ],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("RelayP", "event-publisher"),
        routine("Sub1", "event-subscriber"),
        routine("Sub2", "event-subscriber"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());

    // Sub1 calls RelayP (relay hop); Sub2 calls P (cycle — P already visited).
    let edges = edges_map(&[("Sub1", "RelayP"), ("Sub2", "P")]);

    let result = collect_relay_subscribers("P", &ix, &edges, &RelayWalkOptions::default());

    // Sub1 is a direct subscriber of P at depth 1.
    assert_eq!(result.get("Sub1"), Some(&1), "Sub1 must be at depth 1");
    // Sub2 is reached via RelayP at depth 2.
    assert_eq!(result.get("Sub2"), Some(&2), "Sub2 must be at depth 2");
    // P itself must NOT appear as a subscriber (it is visited_pubs, not a result entry).
    assert!(
        !result.contains_key("P"),
        "cycle back to P must be suppressed"
    );
    // Exactly two subscribers discovered.
    assert_eq!(result.len(), 2, "exactly Sub1 and Sub2 in result");
}

/// Oracle 2: MAX_DEPTH=4 truncation — subscribers beyond depth 4 are absent.
///
/// Setup: a linear relay chain of depth 5.
///   P --E1--> S1 ; S1 calls R2 --E2--> S2 ; S2 calls R3 --E3--> S3 ;
///   S3 calls R4 --E4--> S4 ; S4 calls R5 --E5--> S5.
/// With the default max_depth=4: S1(1), S2(2), S3(3), S4(4) are collected;
/// S5 would land at depth 5 > 4 and must be absent.
#[test]
fn collect_relay_subscribers_max_depth_truncates() {
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnE1", "integration"),
            ev("E2", Some("R2"), "OnE2", "integration"),
            ev("E3", Some("R3"), "OnE3", "integration"),
            ev("E4", Some("R4"), "OnE4", "integration"),
            ev("E5", Some("R5"), "OnE5", "integration"),
        ],
        edges: vec![
            edge("E1", "S1", "resolved"),
            edge("E2", "S2", "resolved"),
            edge("E3", "S3", "resolved"),
            edge("E4", "S4", "resolved"),
            edge("E5", "S5", "resolved"),
        ],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("R2", "event-publisher"),
        routine("R3", "event-publisher"),
        routine("R4", "event-publisher"),
        routine("R5", "event-publisher"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());

    // Relay chain: each subscriber Si calls the next relay publisher Ri+1.
    let edges = edges_map(&[("S1", "R2"), ("S2", "R3"), ("S3", "R4"), ("S4", "R5")]);

    let opts = RelayWalkOptions {
        max_depth: 4,
        max_nodes: 256,
        follow_relays: true,
    };
    let result = collect_relay_subscribers("P", &ix, &edges, &opts);

    // S1..S4 must be present at their respective depths.
    assert_eq!(result.get("S1"), Some(&1), "S1 at depth 1");
    assert_eq!(result.get("S2"), Some(&2), "S2 at depth 2");
    assert_eq!(result.get("S3"), Some(&3), "S3 at depth 3");
    assert_eq!(result.get("S4"), Some(&4), "S4 at depth 4");
    // S5 would be at depth 5 — must be absent (max_depth guard).
    assert!(
        !result.contains_key("S5"),
        "S5 beyond max_depth must be absent"
    );
}

/// Oracle 3: min-depth-on-shorter-path update.
///
/// A subscriber reachable via two paths — one longer, one shorter — must be
/// recorded at the SHORTER depth.
///
/// Setup:
///   P --E1--> DirectSub (depth 1, direct subscriber).
///   P --E1--> RelaySub1 (depth 1, also a direct subscriber).
///   RelaySub1 calls RelayP --E2--> DirectSub (depth 2, longer path).
///
/// DirectSub is reachable at depth 1 (directly) AND depth 2 (via relay).
/// The result must record depth 1, not 2.
#[test]
fn collect_relay_subscribers_records_min_depth() {
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("RelayP"), "OnBar", "integration"),
        ],
        edges: vec![
            // DirectSub is a direct (depth-1) subscriber of E1.
            edge("E1", "DirectSub", "resolved"),
            // RelaySub1 is also a direct subscriber; its body relays to RelayP.
            edge("E1", "RelaySub1", "resolved"),
            // DirectSub is ALSO a subscriber of E2 (depth-2 path via RelayP).
            edge("E2", "DirectSub", "resolved"),
        ],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("RelayP", "event-publisher"),
        routine("RelaySub1", "event-subscriber"),
        routine("DirectSub", "event-subscriber"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());

    // RelaySub1 relays to RelayP.
    let edges = edges_map(&[("RelaySub1", "RelayP")]);

    let result = collect_relay_subscribers("P", &ix, &edges, &RelayWalkOptions::default());

    // DirectSub must be at depth 1 (the shorter path wins).
    assert_eq!(
        result.get("DirectSub"),
        Some(&1),
        "DirectSub must be recorded at depth 1 (min-depth), not 2"
    );
    // RelaySub1 is at depth 1 too.
    assert_eq!(result.get("RelaySub1"), Some(&1), "RelaySub1 at depth 1");
}

/// ENG-494: consecutive relays. B and C are each a subscriber that is also an event: A --EA--> B,
/// B raises EB each time it runs --EB--> C, C raises EC --EC--> W. The combined graph carries each
/// publisher's dispatch edges in `edges_by_from`; they are not calls, so C lands one hop below B and
/// W one below C.
#[test]
fn collect_relay_subscribers_consecutive_relays_keep_their_depth() {
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("EA", Some("A"), "OnA", "integration"),
            ev("EB", Some("B"), "OnB", "integration"),
            ev("EC", Some("C"), "OnC", "integration"),
        ],
        edges: vec![
            edge("EA", "B", "resolved"),
            edge("EB", "C", "resolved"),
            edge("EC", "W", "resolved"),
        ],
    };
    let rs = vec![
        routine("A", "event-publisher"),
        routine("B", "event-subscriber"),
        routine("C", "event-subscriber"),
        routine("W", "event-subscriber"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let mut edges: HashMap<String, Vec<CombinedEdge>> = HashMap::new();
    for (from, to, event) in [("A", "B", "EA"), ("B", "C", "EB"), ("C", "W", "EC")] {
        edges
            .entry(from.to_string())
            .or_default()
            .push(CombinedEdge {
                kind: "event-dispatch".to_string(),
                event_id: Some(event.to_string()),
                ..call_edge(from, to)
            });
    }

    let result = collect_relay_subscribers("A", &ix, &edges, &RelayWalkOptions::default());
    let got: Vec<(&str, usize)> = result.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(got, [("B", 1), ("C", 2), ("W", 3)]);

    let capped = collect_relay_subscribers(
        "A",
        &ix,
        &edges,
        &RelayWalkOptions {
            max_depth: 2,
            max_nodes: 256,
            follow_relays: true,
        },
    );
    assert!(
        !capped.contains_key("W"),
        "W is three hops down: {capped:?}"
    );
}

/// ENG-494: a table-event dispatch edge is not a call either. B (subscriber of A's event) writes a record
/// whose trigger event R subscribes to; R is also an event with subscriber W. This walk does not follow
/// table events, so neither R nor W is placed (R would otherwise be skipped and W put one hop too high).
#[test]
fn collect_relay_subscribers_does_not_follow_table_event_edges() {
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("EA", Some("A"), "OnA", "integration"),
            ev("ER", Some("R"), "OnR", "integration"),
        ],
        edges: vec![edge("EA", "B", "resolved"), edge("ER", "W", "resolved")],
    };
    let rs = vec![
        routine("A", "event-publisher"),
        routine("B", "event-subscriber"),
        routine("R", "event-subscriber"),
        routine("W", "event-subscriber"),
    ];
    let ix = build_event_flow_indexes(&g, &rs, &no_deps());
    let edges: HashMap<String, Vec<CombinedEdge>> = HashMap::from([(
        "B".to_string(),
        vec![CombinedEdge {
            kind: "table-event".to_string(),
            ..call_edge("B", "R")
        }],
    )]);

    let result = collect_relay_subscribers("A", &ix, &edges, &RelayWalkOptions::default());
    let got: Vec<(&str, usize)> = result.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(got, [("B", 1)]);
}

#[test]
fn compute_chain_report_primary_scope_filters() {
    // P primary, dep1 a dependency publisher with a dep-only subtree. scope=Primary
    // keeps only chains touching a primary routine.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("P"), "OnFoo", "integration"),
            ev("E2", Some("dep1"), "OnBar", "integration"),
        ],
        edges: vec![
            edge("E1", "P_sub", "resolved"),
            edge("E2", "dep2", "resolved"),
        ],
    };
    let rs = vec![
        routine("P", "event-publisher"),
        routine("P_sub", "event-subscriber"),
        routine("dep1", "event-publisher"),
        routine("dep2", "event-subscriber"),
    ];
    let mut deps = BTreeSet::new();
    deps.insert("dep1".to_string());
    deps.insert("dep2".to_string());
    let ix = build_event_flow_indexes(&g, &rs, &deps);

    let all = compute_chain_report(&ix, &ChainWalkOptions::default(), Scope::All);
    assert_eq!(all.total_roots, 2);

    let primary = compute_chain_report(&ix, &ChainWalkOptions::default(), Scope::Primary);
    // dep1's chain touches no primary routine → dropped; P's chain kept.
    assert_eq!(primary.total_roots, 1);
    assert_eq!(primary.chains[0].routine_id, Some("P".to_string()));
}

/// ENG-257 (Fable and gpt-6.2-sol review): a dependency root whose only workspace subscriber the node cap cut
/// stays in `scope = Primary`, marked, instead of vanishing with its cut. DISCRIMINATION (2026-12-08): the
/// scope read back on the walked tree (master's `tree_touches_primary`) fails `total_roots` (1: only dep3);
/// `routines_reaching_primary` stopped after one step back (no `todo.extend` past the primary routines'
/// direct publishers) fails it too; reverted, green.
#[test]
fn compute_chain_report_primary_scope_keeps_a_cut_tree() {
    // dep1 --E1--> {dep2, dep3}, dep3 --E2--> p1; only p1 is primary, two steps from dep1. max_nodes = 3:
    // dep1's walk is root, E1, dep2, and dep3 is cut; dep3's own root walks whole.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("dep1"), "OnFoo", "integration"),
            ev("E2", Some("dep3"), "OnBar", "integration"),
        ],
        edges: vec![
            edge("E1", "dep2", "resolved"),
            edge("E1", "dep3", "resolved"),
            edge("E2", "p1", "resolved"),
        ],
    };
    let rs = vec![
        routine("dep1", "event-publisher"),
        routine("dep2", "event-subscriber"),
        routine("dep3", "event-publisher"),
        routine("p1", "event-subscriber"),
    ];
    let deps: BTreeSet<String> = ["dep1", "dep2", "dep3"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let ix = build_event_flow_indexes(&g, &rs, &deps);
    let rep = compute_chain_report(
        &ix,
        &ChainWalkOptions {
            max_depth: None,
            max_nodes: Some(3),
        },
        Scope::Primary,
    );
    assert_eq!(rep.total_roots, 2, "the cut tree must stay");
    assert_eq!(rep.chains[0].routine_id.as_deref(), Some("dep1"));
    assert_eq!(rep.node_truncated_nodes, 1);
    assert!(rep.chains[0].children[0].node_truncated);
}

/// ENG-257 (gpt-6.2-sol r3): two publishers of one event id (`#if` arms with different signatures share it;
/// alc refuses overloaded events, AL0155, ENG-495) both stay in `scope =
/// Primary`, as on master, with no cap. DISCRIMINATION (2026-12-08): the backward pass over
/// `publishers_by_subscriber` (one publisher per event id; the map ENG-495 removed) kept only depB and failed
/// `total_roots` (1); reverted, green.
#[test]
fn compute_chain_report_primary_scope_keeps_every_publisher_of_a_shared_event() {
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E1", Some("depA"), "OnFoo", "integration"),
            ev("E1", Some("depB"), "OnFoo", "integration"),
        ],
        edges: vec![edge("E1", "p1", "resolved")],
    };
    let rs = vec![
        routine("depA", "event-publisher"),
        routine("depB", "event-publisher"),
        routine("p1", "event-subscriber"),
    ];
    let deps: BTreeSet<String> = ["depA", "depB"].iter().map(|s| s.to_string()).collect();
    let ix = build_event_flow_indexes(&g, &rs, &deps);
    let rep = compute_chain_report(&ix, &ChainWalkOptions::default(), Scope::Primary);
    let roots: Vec<_> = rep.chains.iter().map(|c| c.routine_id.as_deref()).collect();
    assert_eq!(roots, [Some("depA"), Some("depB")]);
    assert_eq!(rep.total_roots, 2);
}

/// ENG-257 (review): the depth cap marks only what it left out. An event with no subscriber at the cap is not
/// marked; a root cut at `max_depth = 0` is. DISCRIMINATION (2026-12-08): `depth_trunc = true` (master's)
/// fails the first assert; the root's `cut == Cut::Depth` made `false` fails the second; reverted, green.
#[test]
fn walk_event_chain_depth_marks_only_what_was_left_out() {
    // P publishes E1 (subscriber s1) and E0 (none). max_depth = 1: E1's subscriber is cut, E0 has none.
    let g = EventGraph {
        lost_code: Default::default(),
        expression_runs: Default::default(),
        events: vec![
            ev("E0", Some("P"), "OnNone", "integration"),
            ev("E1", Some("P"), "OnFoo", "integration"),
        ],
        edges: vec![edge("E1", "s1", "resolved")],
    };
    let ix = build_event_flow_indexes(&g, &[routine("P", "event-publisher")], &no_deps());
    let walk = |max_depth| {
        walk_event_chain(
            "P",
            &ix,
            &ChainWalkOptions {
                max_depth: Some(max_depth),
                max_nodes: None,
            },
        )
    };
    let tree = walk(1);
    let marks: Vec<(Option<&str>, bool)> = tree
        .children
        .iter()
        .map(|n| (n.event_id.as_deref(), n.depth_truncated))
        .collect();
    assert_eq!(marks, [(Some("E0"), false), (Some("E1"), true)]);

    let tree = walk(0);
    assert!(
        tree.children.is_empty() && tree.depth_truncated && !tree.node_truncated,
        "max_depth 0 cuts the root's events"
    );
}

/// TLS-43 review sol r3: a raw parameter name matches like its folded spelling
/// (an assignment's name); d43 and `publisher_branch_facts` call this on raw
/// parameter names. ENG-131: the compiler keeps a dotted capital `İ` apart from
/// `I` (alc 18.0.41), so `İsHandled` is another name, not IsHandled-shaped.
/// Since then no non-ASCII char folds onto ASCII, so the fold cannot change this
/// answer (measured 2026-11-19: `is_handled_re` on the unfolded name passes
/// too); the test pins the answers, not the fold.
#[test]
fn is_handled_names_match_as_the_compiler_folds_them() {
    for n in ["ishandled", "IsHandled", "Is_Handled", "ISHANDLED"] {
        assert!(is_handled_re(n), "{n}");
    }
    for n in ["İsHandled", "İs_Handled", "IsHandledX2"] {
        assert!(!is_handled_re(n), "{n}");
    }
}
