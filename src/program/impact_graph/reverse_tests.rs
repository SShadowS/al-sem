//! The reverse walker's contract (agent-tasks design §3.7, R0-1..R0-9).
//! Hand-built worlds state every precondition literally; the fixture tests
//! read `tests/fixtures/test-selection-graph` through a real build.

use std::collections::HashSet;
use std::path::PathBuf;

use al_syntax::ir::ObjectKind;

use super::*;
use crate::program::impact_graph::project::tests::{World, sited_of, unknown_route};
use crate::program::impact_graph::{RoutineFacts, SitedGraph};
use crate::program::node::{AppRef, RoutineNodeId};
use crate::program::node_extract::Access;
use crate::program::resolve::edge::{DispatchShape, EdgeKind};
use crate::snapshot::TrustTier;

fn walk(g: &SitedGraph, roots: &[NodeIx], opts: &WalkOptions<'_>) -> Recorder {
    let mut rec = Recorder::default();
    walk_multi(g, roots, opts, &mut WalkScratch::default(), &mut rec);
    rec
}

fn node(g: &SitedGraph, r: &RoutineNodeId) -> NodeIx {
    g.routine_node(r).expect("the routine is a node")
}

fn mask(kinds: &[&str]) -> u16 {
    kinds
        .iter()
        .map(|k| crate::engine::root_classification::root_kind_bit(k).expect("a kind"))
        .fold(0, |m, b| m | b)
}

/// A workspace app `W` and a dependency `D` (embedded source).
fn two_apps(w: &mut World) -> (AppRef, AppRef) {
    let a = w.app("W");
    let d = w.app("D");
    w.deps.push((a, d));
    (a, d)
}

/// R0-5: a node reached by a local path (3 hops) and by a shorter path
/// through dependency code (2 hops) has a `Local` state with the local hop
/// count and a `ThroughDependency` state with its own.
///
/// DISCRIMINATION (2026-11-05): keying `WalkScratch::insert` on the node
/// alone (`let bit = 1u8;`, one state per node) fails "a Local state": the
/// node keeps only the first-found (dependency) state.
#[test]
fn a_node_keeps_a_state_per_tier() {
    let mut w = World::default();
    let (a, d) = two_apps(&mut w);
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let dep = w.obj(d, ObjectKind::Codeunit, 2, "Dep", TrustTier::EmbeddedSource);
    let r = w.rtn(&cu, "R");
    let a1 = w.rtn(&cu, "A1");
    let a2 = w.rtn(&cu, "A2");
    let p = w.rtn(&dep, "P");
    let x = w.rtn(&cu, "X");
    w.call(&x, &a2, 1);
    w.call(&a2, &a1, 2);
    w.call(&a1, &r, 3);
    w.call(&x, &p, 4);
    w.call(&p, &r, 5);
    let g = sited_of(&w, a, &[]);
    let rec = walk(&g, &[node(&g, &r)], &WalkOptions::known_calls());
    let xs = rec.of(node(&g, &x));
    let local = xs.iter().find(|(s, _)| s.tier == Tier::Local);
    let dep_state = xs.iter().find(|(s, _)| s.tier == Tier::ThroughDependency);
    assert_eq!(local.map(|x| x.1), Some(3), "a Local state, 3 hops: {xs:?}");
    assert_eq!(
        dep_state.map(|x| x.1),
        Some(2),
        "a ThroughDependency state, 2 hops"
    );
    assert_eq!(xs.len(), 2);
    let ps = rec.of(node(&g, &p));
    assert_eq!(ps, vec![(ps[0].0, 1)]);
    assert_eq!(ps[0].0.tier, Tier::ThroughDependency);
    // `skip_covered` keeps both too. DISCRIMINATION: `WalkState::covers` without its tier part loses the Local one.
    let roots = [vec![node(&g, &r)]];
    crate::program::impact_graph::multi_walk::tests::assert_traces_equal(
        &g,
        &roots,
        &WalkOptions::known_calls(),
    );
}

/// R0-2: a dependency leaf called only from the workspace is absent from the
/// pruned export, and its cone holds its workspace caller.
#[test]
fn a_dependency_leaf_the_export_prunes_has_a_cone() {
    let mut w = World::default();
    let (a, d) = two_apps(&mut w);
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let dep = w.obj(d, ObjectKind::Codeunit, 2, "Dep", TrustTier::EmbeddedSource);
    let leaf = w.rtn(&dep, "Leaf");
    let c = w.rtn(&cu, "C");
    w.call(&c, &leaf, 1);
    let g = sited_of(&w, a, &[]);
    let exported: HashSet<String> = w
        .with_inputs(a, crate::program::impact_graph::project)
        .nodes
        .into_iter()
        .map(|n| n.id)
        .collect();
    let l = node(&g, &leaf);
    assert!(
        !exported.contains(&g.node_id(l)),
        "the export prunes the leaf"
    );
    let rec = walk(&g, &[l], &WalkOptions::known_calls());
    let cs = rec.of(node(&g, &c));
    assert_eq!(cs.len(), 1);
    assert_eq!(cs[0].1, 1);
    // The path passes the dependency leaf itself: not local.
    assert_eq!(cs[0].0.tier, Tier::ThroughDependency);
}

/// ENG-124: the graph's sorted node index finds every node by its key and nothing else:
/// each routine node by `routine_node`, the universal hub by `universal_hub`, and a routine
/// the graph lacks as `None`, in a world whose node order is not the key order.
/// DISCRIMINATION: leaving the index unsorted (node order, not key order) makes the hub's
/// binary search miss ("an edge names h:any"); an off-by-one in the answer (`p` for
/// `node_ix[p]`) answers the wrong node.
#[test]
fn every_node_is_found_by_its_key() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let names = ["Zeta", "Alpha", "Mid", "Beta", "Omega", "Gamma"];
    let rs: Vec<RoutineNodeId> = names.iter().map(|n| w.rtn(&cu, n)).collect();
    for (i, pair) in rs.windows(2).enumerate() {
        w.call(&pair[0], &pair[1], i as u32 + 1);
    }
    // The build registers the routines first, in key order, then meets the other nodes as
    // their edges come. `Aaa` (first) names the universal hub, then `Bbb` runs a page: the hub
    // node is met before the page's object node, though an object key sorts before a hub key.
    let u = w.rtn(&cu, "Aaa");
    w.edge(
        &u,
        EdgeKind::Call,
        DispatchShape::Exact,
        vec![unknown_route()],
        9,
    );
    let page = w.obj(a, ObjectKind::Page, 2, "Pg", TrustTier::Workspace);
    let runner = w.rtn(&cu, "Bbb");
    let ob = w.edge(&runner, EdgeKind::Call, DispatchShape::Exact, vec![], 10);
    w.site_facts.insert(
        ob,
        crate::program::resolve::full::SiteFacts::from(
            crate::program::resolve::full::RareSiteFacts {
                run_target: Some(page.clone()),
                ..Default::default()
            },
        ),
    );
    let g = sited_of(&w, a, &[]);
    assert!(
        !g.nodes.windows(2).all(|p| p[0] <= p[1]),
        "precondition: the node order is not the key order (else an unsorted index finds them too)"
    );
    let mut found = 0usize;
    for (i, key) in g.nodes.iter().enumerate() {
        if let crate::program::impact_graph::project::Key::Routine(r) = key {
            assert_eq!(g.routine_node(r), Some(i as u32), "{r:?}: its own node");
            found += 1;
        }
    }
    assert!(found >= 7, "precondition: the routines are nodes ({found})");
    let hub = g.universal_hub().expect("an edge names h:any");
    assert!(
        matches!(
            g.nodes[hub as usize],
            crate::program::impact_graph::project::Key::Hub(_)
        ),
        "the hub's own node"
    );
    let absent = w.rtn(&cu, "NotInTheGraph");
    assert_eq!(g.routine_node(&absent), None, "a routine the graph lacks");
}

/// R0-4: an `h:any` caller. The hub is reached once, one hop from the roots,
/// as an `OnlyOpen` state; its caller once, two hops; the hub is reported
/// once as the universal hidden channel, for one root or two.
///
/// DISCRIMINATION (2026-11-05): deleting the universal hub's seeding in
/// `walk_multi` (`universal.filter(|_| false)`) fails "the hub once": the
/// hub and its caller are dropped.
#[test]
fn the_universal_hub_is_walked_once_as_only_open() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let r = w.rtn(&cu, "R");
    let r2 = w.rtn(&cu, "R2");
    let c = w.rtn(&cu, "C");
    let u = w.rtn(&cu, "U");
    w.call(&c, &r, 1);
    w.call(&c, &r2, 2);
    w.edge(
        &u,
        EdgeKind::Call,
        DispatchShape::Exact,
        vec![unknown_route()],
        3,
    );
    let g = sited_of(&w, a, &[]);
    let hub = g.universal_hub().expect("an edge names h:any");
    for roots in [vec![node(&g, &r)], vec![node(&g, &r), node(&g, &r2)]] {
        let rec = walk(&g, &roots, &WalkOptions::known_calls());
        let hubs = rec.of(hub);
        assert_eq!(hubs.len(), 1, "the hub once");
        assert_eq!((hubs[0].0.tier, hubs[0].1), (Tier::OnlyOpen, 1));
        let us = rec.of(node(&g, &u));
        assert_eq!(us.len(), 1, "the hub's caller is walked, once");
        assert_eq!((us[0].0.tier, us[0].1), (Tier::OnlyOpen, 2));
        let universal: Vec<_> = rec
            .hidden
            .iter()
            .filter(|h| h.2 == HiddenChannel::Universal)
            .collect();
        assert_eq!(universal.len(), 1, "one universal hidden channel");
        assert!(
            rec.states
                .iter()
                .any(|s| s.1.node == hub && s.3 == Via::Universal)
        );
    }
    // Without open sites the hub is not walked.
    let rec = walk(
        &g,
        &[node(&g, &r)],
        &WalkOptions {
            follow_open: false,
            ..WalkOptions::known_calls()
        },
    );
    assert!(rec.of(hub).is_empty() && rec.of(node(&g, &u)).is_empty());
}

/// Counts the reversed sites a walk steps over, per site.
#[derive(Default)]
struct Steps(Vec<SiteIx>);

impl ConeVisitor for Steps {
    fn step(&mut self, _: &SitedGraph, from: WalkState, site: SiteIx) -> Option<u8> {
        self.0.push(site);
        Some(from.ext)
    }
}

/// R0-7: two calls `A -> R` in one routine (one before a `Modify`, one
/// after, under different guards: their own anchors) are two reverse sites
/// with their own ids and anchors, each stepped over by the walk.
///
/// DISCRIMINATION (2026-11-05): keeping only the first site per `(from, to)`
/// in the reverse index (`finish`: skip a site whose `(from, to)` an earlier
/// site had) fails `assert_ne!(anchors[0], anchors[1])`: the walk sees one
/// site twice, never the second call's.
#[test]
fn two_calls_between_the_same_routines_are_two_reverse_sites() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let r = w.rtn(&cu, "R");
    let caller = w.rtn(&cu, "A");
    w.call(&caller, &r, 10);
    w.call(&caller, &r, 14);
    let g = sited_of(&w, a, &[]);
    let into: Vec<SiteIx> = g
        .sites_into(node(&g, &r))
        .iter()
        .copied()
        .filter(|s| g.sites()[*s as usize].from == node(&g, &caller))
        .collect();
    assert_eq!(into.len(), 2, "two reverse sites");
    let anchors: Vec<_> = into.iter().map(|s| g.sites()[*s as usize].anchor).collect();
    assert_ne!(anchors[0], anchors[1]);
    let mut steps = Steps::default();
    walk_one(
        &g,
        node(&g, &r),
        &WalkOptions::known_calls(),
        &mut WalkScratch::default(),
        &mut steps,
    );
    for s in &into {
        assert!(steps.0.contains(s), "site {s} stepped over");
    }
}

/// R0-8: a page action's trigger that a lifecycle site reaches is still a
/// `page-action` entry; a public procedure with an internal caller is still
/// external (`public`). Graph sources are reported apart.
///
/// DISCRIMINATION (2026-11-05): reporting entries only for nodes with no
/// reversed site (`if !kinds.is_empty() && g.sites_into(s.node).is_empty()`
/// in `report`) fails "the action trigger is a page-action entry".
#[test]
fn entries_come_from_source_not_from_indegree() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let page = w.obj(a, ObjectKind::Page, 2, "Card", TrustTier::Workspace);
    let r = w.rtn_with(&cu, "R", |x| x.access = Access::Local);
    let action = w.rtn_with(&page, "OnAction", |x| {
        x.is_trigger = true;
        x.id.enclosing_member_lc = Some("post".into());
    });
    let public = w.rtn(&cu, "Pub");
    let other = w.rtn_with(&cu, "Other", |x| x.access = Access::Local);
    w.call(&action, &r, 1);
    w.call(&public, &r, 2);
    w.call(&other, &public, 3);
    w.facts.routines.insert(
        action.clone(),
        RoutineFacts {
            root_kinds: mask(&["trigger-page", "page-action"]),
            ..Default::default()
        },
    );
    let g = sited_of(&w, a, &[]);
    let act = node(&g, &action);
    assert!(
        !g.sites_into(act).is_empty(),
        "precondition: a lifecycle site reaches the action trigger"
    );
    let rec = walk(&g, &[node(&g, &r)], &WalkOptions::known_calls());
    let e = rec
        .entries
        .iter()
        .find(|e| e.1 == act)
        .expect("the action trigger is a page-action entry");
    assert_eq!(e.2, vec![EntryKind::PageAction, EntryKind::TriggerPage]);
    let p = node(&g, &public);
    assert!(
        rec.external
            .iter()
            .any(|x| x.1 == p && x.2 == ExternalWhy::Public),
        "a public procedure with an internal caller is external"
    );
    assert!(
        !rec.external.iter().any(|x| x.1 == node(&g, &other)),
        "a local procedure is not external"
    );
    // `Other` has no caller: a graph source, not an entry.
    let o = node(&g, &other);
    assert!(rec.sources.iter().any(|s| s.1.node == o));
    assert!(!rec.entries.iter().any(|e| e.1 == o));
}

/// F3: the codeunit object a static background start enters (a
/// `Background` site) is a `background-start` entry, from the graph; the
/// walk goes on over the start site to the starter (R0 stops nowhere; a
/// consumer's `step` does). The starter itself is no such entry.
///
/// DISCRIMINATION (2026-11-05): dropping the `is_background_target` arm in
/// `report` fails "the started codeunit is a background-start entry".
#[test]
fn a_background_start_target_is_an_entry() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let bg = w.obj(a, ObjectKind::Codeunit, 2, "Bg", TrustTier::Workspace);
    let starter = w.rtn_with(&cu, "Starter", |x| x.access = Access::Local);
    let on_run = w.trigger(&bg, "OnRun");
    let r = w.rtn_with(&cu, "R", |x| x.access = Access::Local);
    w.call(&on_run, &r, 1);
    w.background(
        &starter,
        vec![crate::program::resolve::edge::Route {
            target: crate::program::resolve::edge::RouteTarget::Routine(on_run.clone()),
            evidence: crate::program::resolve::edge::Evidence::Source,
            conditions: vec![],
            witness: crate::program::resolve::edge::Witness::None,
            receiver_tier: None,
        }],
        2,
    );
    let g = sited_of(&w, a, &[]);
    let rec = walk(&g, &[node(&g, &r)], &WalkOptions::known_calls());
    let object = (0..g.node_count() as u32)
        .find(|&n| g.object_node(n).as_ref() == Some(&bg))
        .expect("the started codeunit's object node");
    let e = rec
        .entries
        .iter()
        .find(|e| e.1 == object)
        .expect("the started codeunit is a background-start entry");
    assert_eq!(e.2, vec![EntryKind::BackgroundStart]);
    let s = node(&g, &starter);
    assert!(
        rec.states.iter().any(|x| x.1.node == s),
        "the walk reaches the starter"
    );
    assert!(!rec.entries.iter().any(|e| e.1 == s));
}

/// R0-9: an internal procedure of an app with a friend is external (reason
/// `friend`); without a friend it is not; with `assumeNoDependents` nothing
/// is external.
///
/// DISCRIMINATION (2026-11-05): dropping the friend check in `finish` (an
/// internal routine always `0`) fails "friend".
#[test]
fn internal_routines_are_external_only_with_a_friend() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let r = w.rtn_with(&cu, "R", |x| x.access = Access::Local);
    let i = w.rtn_with(&cu, "I", |x| x.access = Access::Internal);
    w.call(&i, &r, 1);
    let external_of = |g: &SitedGraph, opts: &WalkOptions<'_>| -> Vec<ExternalWhy> {
        walk(g, &[node(g, &r)], opts)
            .external
            .iter()
            .filter(|x| x.1 == node(g, &i))
            .map(|x| x.2)
            .collect()
    };
    let friended = sited_of(&w, a, &[a]);
    assert_eq!(
        external_of(&friended, &WalkOptions::known_calls()),
        vec![ExternalWhy::Friend],
        "friend"
    );
    assert!(
        external_of(
            &friended,
            &WalkOptions {
                assume_no_dependents: true,
                ..WalkOptions::known_calls()
            }
        )
        .is_empty(),
        "assumeNoDependents"
    );
    let alone = sited_of(&w, a, &[]);
    assert!(
        external_of(&alone, &WalkOptions::known_calls()).is_empty(),
        "no friend"
    );
}

/// ENG-1243: a call of which the build chooses the target is neither lost nor certain, in each reader
/// of the graph: a walk that marks no possible call reaches the caller as `OnlyOpen`, one that does by
/// its own tier; it is a code call; and as a raiser of its target it is not exact.
///
/// DISCRIMINATION: `is_by_build_call` always `false` loses the code call; without `is_open`'s test of
/// it the marking walk says `OnlyOpen`; with `Conf::OverApprox` for it in `project.rs`, the other says
/// `Local`.
#[test]
fn a_call_of_which_the_build_chooses_the_target_is_neither_lost_nor_certain() {
    use crate::program::resolve::edge::{Condition, Evidence, Route, RouteTarget, Witness};
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let [say, caller, above] = ["Say", "Caller", "Above"].map(|n| w.rtn(&cu, n));
    let route = Route {
        target: RouteTarget::Routine(say.clone()),
        evidence: Evidence::Source,
        conditions: vec![Condition::SomeBuilds],
        witness: Witness::None,
        receiver_tier: None,
    };
    w.edge(
        &caller,
        EdgeKind::Call,
        DispatchShape::OverloadByBuild,
        vec![route],
        1,
    );
    w.call(&above, &caller, 2);
    let g = sited_of(&w, a, &[]);
    let say = node(&g, &say);
    for (opts, tier) in [
        (WalkOptions::known_calls(), Tier::OnlyOpen),
        (WalkOptions::with_possible_calls(), Tier::Local),
    ] {
        let rec = walk(&g, &[say], &opts);
        for r in [&caller, &above] {
            let states = rec.of(node(&g, r));
            assert_eq!(states.len(), 1, "{states:?}");
            assert_eq!(states[0].0.tier, tier, "{states:?}");
        }
    }
    let [site] = g.sites_into(say) else {
        panic!("one site into `Say`");
    };
    assert!(is_code_call_site(&g, *site));
    assert_eq!(tier_over(&g, *site, Tier::Local), Tier::Local);
    let raisers = crate::engine::test_select::events::raise_callers(&g, &[say]);
    assert_eq!(raisers, [(node(&g, &caller), false)].into());
}

/// Counts the states each root label gets.
#[derive(Default)]
struct PerRoot(std::collections::HashMap<u32, usize>, usize);

impl ConeVisitor for PerRoot {
    fn reach(&mut self, root: u32, _: WalkState, _: u32, _: Via, _: Option<WalkState>) {
        *self.0.entry(root).or_default() += 1;
        self.1 += 1;
    }
}

/// TLS-67: a scratch serves any number of walks (`WalkScratch`'s doc), and
/// impact's `Scratches` (`engine/impact/up.rs`) and the cone probe reuse one,
/// so a walk on a used scratch must answer as on a fresh one. Two roots share a
/// caller; the first walk marks it seen, and the second must still reach it.
/// Run on the dense visited set and on the hash fallback (`seen_ext`).
///
/// DISCRIMINATION (2026-11-15): `WalkScratch::reset` without its `touched`
/// drain -> the second walk finds the shared caller already seen and counts
/// 1 state, not 2.
#[test]
fn a_reused_scratch_walks_as_a_fresh_one() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let shared = w.rtn(&cu, "Shared");
    let r0 = w.rtn(&cu, "R0");
    let r1 = w.rtn(&cu, "R1");
    w.call(&shared, &r0, 0);
    w.call(&shared, &r1, 1);
    let g = sited_of(&w, a, &[]);
    let walk = |scratch: &mut WalkScratch, r: &RoutineNodeId| {
        let mut per = PerRoot::default();
        let stats = walk_one(
            &g,
            node(&g, r),
            &WalkOptions::known_calls(),
            scratch,
            &mut per,
        );
        (stats.states, per.1)
    };
    for make in [WalkScratch::default, WalkScratch::hash_only] {
        let fresh = walk(&mut make(), &r1);
        assert_eq!(fresh, (2, 2), "R1 and its caller");
        let mut used = make();
        assert_eq!(
            walk(&mut used, &r0),
            (2, 2),
            "R0 and the shared caller, now seen"
        );
        assert_eq!(walk(&mut used, &r1), fresh);
    }
}

/// R0-6: a 1,000-root `walk_multi` labels each state once, with its nearest
/// root (ties by root order), and its scratch stays O(states): a caller
/// shared by every root is one state, labelled root 0.
///
/// DISCRIMINATION (2026-11-05): resetting the visited set per root (a
/// `walk_one` per root into one visitor) reports the shared caller 1,000
/// times and fails "each state once".
#[test]
fn a_multi_root_walk_keeps_one_state_per_state_not_per_root() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let shared = w.rtn(&cu, "Shared");
    let roots: Vec<RoutineNodeId> = (0..1000).map(|i| w.rtn(&cu, &format!("R{i}"))).collect();
    for (i, r) in roots.iter().enumerate() {
        w.call(&shared, r, i as u32);
    }
    let g = sited_of(&w, a, &[]);
    let ixs: Vec<NodeIx> = roots.iter().map(|r| node(&g, r)).collect();
    let mut per = PerRoot::default();
    let mut scratch = WalkScratch::default();
    let stats = walk_multi(
        &g,
        &ixs,
        &WalkOptions::known_calls(),
        &mut scratch,
        &mut per,
    );
    assert_eq!(
        per.1, 1001,
        "each state once: 1,000 roots and the shared caller"
    );
    assert_eq!(stats.states, 1001);
    assert_eq!(per.0[&0], 2, "the shared caller is labelled with root 0");
    // The scratch is a bounded constant per state and per node, whatever the
    // root count.
    let bound = 64 * g.node_count() + 128 * stats.states + 4096;
    assert!(
        scratch.bytes() <= bound,
        "scratch {} > {bound}",
        scratch.bytes()
    );
    // And it is reused: a second walk of one root keeps the same capacity.
    let before = scratch.bytes();
    walk_one(
        &g,
        ixs[0],
        &WalkOptions::known_calls(),
        &mut scratch,
        &mut PerRoot::default(),
    );
    assert!(scratch.bytes() <= before);
}

/// The state budget stops a walk and says so.
#[test]
fn the_state_budget_is_a_limit() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let r = w.rtn(&cu, "R");
    let c = w.rtn(&cu, "C");
    let d = w.rtn(&cu, "D");
    w.call(&c, &r, 1);
    w.call(&d, &c, 2);
    let g = sited_of(&w, a, &[]);
    let rec = walk(
        &g,
        &[node(&g, &r)],
        &WalkOptions {
            state_budget: 2,
            ..WalkOptions::known_calls()
        },
    );
    assert_eq!(rec.limits, vec![Limit::StateBudget(2)]);
    assert_eq!(rec.states.len(), 2);
}

// ── Fixture tests (a real build) ────────────────────────────────────────────

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test-selection-graph")
}

fn fixture_graph() -> (
    SitedGraph,
    std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
) {
    graph_of(&fixture())
}

fn graph_of(
    ws: &std::path::Path,
) -> (
    SitedGraph,
    std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
) {
    let inputs = crate::program::inputs::WorkspaceInputs::read(
        ws,
        &crate::engine::resident::session::REVISION_READ,
    );
    let p = crate::program::resolved::ResolvedProgram::build(
        &inputs,
        crate::program::resolved::ProgramScope::CrossApp,
    )
    .expect("the fixture builds");
    let g = crate::program::impact_graph::sited_from_program(&p, &|| false).expect("built");
    (g, inputs)
}

fn named(g: &SitedGraph, name_lc: &str) -> NodeIx {
    let ns = g.routines_named(name_lc);
    assert_eq!(ns.len(), 1, "{name_lc}: one routine");
    ns[0]
}

/// R0-1: the cone of `ApplyDecay` holds the test `NightlyRecalcDecays`,
/// tier `Local`, at the hop count counted by hand: ApplyDecay <- OnRun
/// (call) <- the `Acc Nightly Recalc` object (lifecycle) <- RecalcNightly
/// (`Codeunit.Run`) <- NightlyRecalcDecays (call) = 4 hops.
///
/// DISCRIMINATION (2026-11-05): stepping to the site's callee instead of its
/// caller (`node: st.to` in `walk_multi`) fails "the test is in the cone".
#[test]
fn apply_decay_is_reached_by_its_test_locally_in_four_hops() {
    let (g, _) = fixture_graph();
    let root = named(&g, "applydecay");
    let test = named(&g, "nightlyrecalcdecays");
    assert!(g.flags(test) & flag::TEST != 0, "precondition: a [Test]");
    let rec = walk(&g, &[root], &WalkOptions::known_calls());
    let ts = rec.of(test);
    assert!(!ts.is_empty(), "the test is in the cone");
    let best = ts
        .iter()
        .min_by_key(|(s, h)| (s.tier, *h))
        .expect("a state");
    assert_eq!((best.0.tier, best.1), (Tier::Local, 4));
    assert!(
        rec.entries
            .iter()
            .any(|e| e.1 == test && e.2 == vec![EntryKind::TestProcedure]),
        "a test-procedure entry"
    );
}

/// The node table's StableRoutineIds equal the export's (`stableRoutineId`)
/// for every exported routine, and each looks its node up again.
#[test]
fn stable_ids_in_the_node_table_equal_the_exports() {
    let (g, inputs) = fixture_graph();
    let p = crate::program::resolved::ResolvedProgram::build(
        &inputs,
        crate::program::resolved::ProgramScope::CrossApp,
    )
    .expect("the fixture builds");
    let export = crate::program::impact_graph::export_from_program(&p).expect("exported");
    let by_id: std::collections::HashMap<String, NodeIx> = (0..g.node_count() as u32)
        .map(|i| (g.node_id(i), i))
        .collect();
    let mut checked = 0;
    for n in &export.nodes {
        let Some(sid) = &n.stable_routine_id else {
            continue;
        };
        let ix = by_id[&n.id];
        assert_eq!(g.stable_id(ix).as_deref(), Some(sid.as_str()), "{}", n.id);
        assert!(g.nodes_with_stable_id(sid).contains(&ix));
        checked += 1;
    }
    assert!(
        checked > 20,
        "the fixture's routines were checked: {checked}"
    );
    assert!(g.nodes_with_stable_id("no#such").is_empty());
}

/// The sited graph's root kinds equal the model's AST root classification
/// for every workspace routine (one classifier, two input shapes).
///
/// DISCRIMINATION (2026-11-05): building the IR shape with
/// `default_access: true` in `facts.rs` fails on the fixture's `local`
/// procedures (`public-procedure` appears; the first is `RoundToNickel`).
#[test]
fn root_kinds_equal_the_models_classification() {
    let checked = check_root_kinds(&fixture());
    assert!(checked > 10, "checked {checked}");
    // ENG-348: the object kinds the fixture lacks, and a type that only a later `#if` arm has.
    let ws = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(ws.path().join(name), text).unwrap();
    write(
        "app.json",
        r#"{"id":"0a5e0000-0000-0000-0000-00000000a348","name":"Kinds","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{"from":50100,"to":50199}]}"#,
    );
    write(
        "T.al",
        "table 50100 \"K T\"\n{\n    fields { field(1; No; Code[20]) { } }\n}\n",
    );
    write(
        "Q.al",
        "query 50101 \"K Query\"\n{\n#if CLEAN27\n    QueryType = Normal;\n#else\n    QueryType = API;\n#endif\n    elements { dataitem(T; \"K T\") { column(No; No) { } } }\n    \
         trigger OnBeforeOpen()\n    begin\n    end;\n}\n",
    );
    write(
        "X.al",
        "xmlport 50102 \"K Port\"\n{\n    schema { textelement(Root) { } }\n    trigger OnPreXmlPort()\n    begin\n    end;\n}\n",
    );
    write(
        "R.al",
        "report 50103 \"K Report\"\n{\n}\n\nreportextension 50104 \"K Ext\" extends \"K Report\"\n{\n    \
         trigger OnPreReport()\n    begin\n    end;\n}\n",
    );
    assert_eq!(check_root_kinds(ws.path()), 3);
    // ENG-1178: public in one build is an entry, in both readings: the word alone in an `#if`, and
    // two copies, the first `local`.
    write(
        "W.al",
        "codeunit 50105 \"K Word\"\n{\n#if OLD\n    local\n#endif\n    procedure P()\n    begin\n    end;\n\n\
         #if OLD\n    local procedure Q()\n#else\n    procedure Q()\n#endif\n    begin\n    end;\n\n\
         #if OLD\n    local procedure R()\n    begin\n    end;\n#else\n    procedure R()\n    begin\n    end;\n#endif\n}\n",
    );
    assert_eq!(check_root_kinds(ws.path()), 6);
}

/// Compares the graph's kinds with the model's; the number of routines compared.
fn check_root_kinds(ws: &std::path::Path) -> usize {
    let (g, inputs) = graph_of(ws);
    let model = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
        &inputs,
        true,
        crate::program::model::workspace::AssemblyNeeds::BASE,
    )
    .expect("the model builds");
    let stable = crate::engine::l4::summary::build_routine_stable_map(&model.workspace.routines);
    let mut checked = 0;
    for rc in &model.root_classifications {
        let Some(id) = stable.get(&rc.routine_id) else {
            continue;
        };
        let want = rc
            .kinds
            .iter()
            .filter_map(|k| crate::engine::root_classification::root_kind_bit(k))
            .fold(0u16, |m, b| m | b);
        for n in g.nodes_with_stable_id(id) {
            assert_eq!(g.root_kinds(n), want, "{}", g.display(n));
            checked += 1;
        }
    }
    // And no workspace routine has kinds the model does not.
    let classified: HashSet<&str> = model
        .root_classifications
        .iter()
        .filter_map(|rc| stable.get(&rc.routine_id).map(String::as_str))
        .collect();
    for n in 0..g.node_count() as u32 {
        if g.node_app(n) == Some(g.primary_app())
            && g.root_kinds(n) != 0
            && let Some(id) = g.stable_id(n)
        {
            assert!(classified.contains(id.as_str()), "{}", g.display(n));
        }
    }
    checked
}

/// A recorder whose consumer bits come from the sites it steps over: the
/// site id's low bits, OR-ed along the path, masked by `mask`. With mask 7
/// every state fits the dense visited set; with mask 15 some reach `ext` 8
/// and above and take the hash fallback.
struct Bits {
    rec: Recorder,
    mask: u8,
}

impl ConeVisitor for Bits {
    fn reach(&mut self, root: u32, s: WalkState, hops: u32, via: Via, from: Option<WalkState>) {
        self.rec.reach(root, s, hops, via, from);
    }
    fn hidden(&mut self, root: u32, n: NodeIx, ch: HiddenChannel) {
        self.rec.hidden(root, n, ch);
    }
    fn entry(&mut self, root: u32, n: NodeIx, kinds: &[EntryKind], s: WalkState, hops: u32) {
        self.rec.entry(root, n, kinds, s, hops);
    }
    fn external(&mut self, root: u32, n: NodeIx, why: ExternalWhy, s: WalkState, hops: u32) {
        self.rec.external(root, n, why, s, hops);
    }
    fn source(&mut self, root: u32, s: WalkState, hops: u32) {
        self.rec.source(root, s, hops);
    }
    fn step(&mut self, _: &SitedGraph, from: WalkState, site: SiteIx) -> Option<u8> {
        Some((from.ext | (1u8 << (site % 4))) & self.mask)
    }
}

/// The bits that [`Marked`] gives a call, by its two ends; every bit of the path is kept.
struct Marked<'a> {
    rec: Recorder,
    bits: &'a [(NodeIx, NodeIx, u8)],
}

impl ConeVisitor for Marked<'_> {
    fn reach(&mut self, root: u32, s: WalkState, hops: u32, via: Via, from: Option<WalkState>) {
        self.rec.reach(root, s, hops, via, from);
    }
    fn step(&mut self, g: &SitedGraph, from: WalkState, site: SiteIx) -> Option<u8> {
        let st = &g.sites()[site as usize];
        let own = (self.bits.iter()).find(|b| (b.0, b.1) == (st.from, st.to));
        Some(from.ext | own.map_or(0, |b| b.2))
    }
}

/// [`WalkOptions::skip_covered`]: `T` calls `R` directly and by way of `B`, `Up` calls `T`. What is left of `T` and
/// `Up`, as (bits, hops), by the bits of the calls `T` -> `R` and `T` -> `B`.
///
/// DISCRIMINATION, each red, then green: `covers` without its `ext` part fails "neither better" (the later way with
/// another bit is lost), with that part turned round "as good and nearer", by the number of bits "neither better".
#[test]
fn a_skipping_walk_keeps_every_way_that_is_better_in_some_respect() {
    let mut w = World::default();
    let a = w.app("W");
    let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
    let [r, b, t, up] = ["R", "B", "T", "Up"].map(|n| w.rtn(&cu, n));
    w.call(&t, &r, 1);
    w.call(&b, &r, 2);
    w.call(&t, &b, 3);
    w.call(&up, &t, 4);
    let g = sited_of(&w, a, &[]);
    let [r, b, t, up] = [&r, &b, &t, &up].map(|x| node(&g, x));
    for (what, direct, by_b, of_t) in [
        ("as good and nearer", 0, 1, vec![(0, 1)]),
        ("as good, and the same bit", 1, 1, vec![(1, 1)]),
        ("nearer, but worse", 1, 0, vec![(1, 1), (0, 2)]),
        ("neither better", 1, 2, vec![(1, 1), (2, 2)]),
        ("one bit more", 1, 3, vec![(1, 1)]),
        ("one bit less", 3, 1, vec![(3, 1), (1, 2)]),
        ("past the dense set", 1, 9, vec![(1, 1)]),
        (
            "past the dense set, neither better",
            8,
            4,
            vec![(8, 1), (4, 2)],
        ),
    ] {
        for scratch in [WalkScratch::default, WalkScratch::hash_only] {
            let mut v = Marked {
                rec: Recorder::default(),
                bits: &[(t, r, direct), (t, b, by_b)],
            };
            let opts = WalkOptions {
                skip_covered: true,
                ..WalkOptions::known_calls()
            };
            walk_multi(&g, &[r], &opts, &mut scratch(), &mut v);
            let left = |n| -> Vec<(u8, u32)> {
                (v.rec.of(n).into_iter()).map(|(s, h)| (s.ext, h)).collect()
            };
            assert_eq!(left(t), of_t, "{what}: T");
            let above: Vec<(u8, u32)> = of_t.iter().map(|&(e, h)| (e, h + 1)).collect();
            assert_eq!(left(up), above, "{what}: Up, which is walked from each");
        }
    }
}

/// Round-2 r2 §2.1 Cost (a): the dense visited set (`ext` 0–7, one `u64`
/// per node) keeps exactly the states the hash fallback keeps. Every walk
/// of the fixture, from every routine at once, gives the same reports with
/// the dense set as with every state in the hash set, for bits that all fit
/// the dense set (mask 7) and for bits that partly need the fallback
/// (mask 15).
///
/// DISCRIMINATION (2026-11-07): dropping the `ext` term from the dense bit
/// (`(s.tier as u32) * 2 + crossed`, so two states of one node that differ
/// only in `ext` share a bit) fails "the dense set keeps every state" for
/// mask 7: the dense walk loses states the hash walk keeps.
#[test]
fn the_dense_visited_set_keeps_what_the_hash_set_keeps() {
    let (g, _) = fixture_graph();
    let roots: Vec<NodeIx> = (0..g.node_count() as u32)
        .filter(|&n| g.stable_id(n).is_some())
        .collect();
    assert!(roots.len() > 10, "precondition: many roots");
    for mask in [7u8, 15] {
        let run = |mut scratch: WalkScratch| {
            let mut v = Bits {
                rec: Recorder::default(),
                mask,
            };
            let stats = walk_multi(
                &g,
                &roots,
                &WalkOptions::known_calls(),
                &mut scratch,
                &mut v,
            );
            (stats, v.rec)
        };
        let (ds, dense) = run(WalkScratch::default());
        let (hs, hash) = run(WalkScratch::hash_only());
        let mixed = dense.states.iter().filter(|x| x.1.ext != 0).count();
        assert!(mixed > 0, "precondition: states carry consumer bits");
        if mask == 15 {
            assert!(
                dense.states.iter().any(|x| x.1.ext >= DENSE_EXT),
                "precondition: some states take the hash fallback"
            );
        }
        assert_eq!(ds, hs, "mask {mask}: the walk's stats");
        assert_eq!(
            dense.states.len(),
            hash.states.len(),
            "mask {mask}: the dense set keeps every state"
        );
        assert_eq!(dense.states, hash.states, "mask {mask}: states");
        assert_eq!(dense.entries, hash.entries, "mask {mask}: entries");
        assert_eq!(dense.external, hash.external, "mask {mask}: external");
        assert_eq!(dense.sources, hash.sources, "mask {mask}: sources");
        assert_eq!(dense.hidden, hash.hidden, "mask {mask}: hidden");
    }
}
