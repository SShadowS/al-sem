//! ENG-255 lib guards (design §8): 13 (the shared event walk equals select's own per-root
//! walk), 17 and 27 (the agreement check, on hand-built graphs), and the event-select argument
//! grammar. The CLI guards are in `tests/cli/cli_tests_events.rs`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::engine::test_select::events_render::{raiser_args, status};
use crate::engine::test_select::render::Part;
use crate::engine::test_select::select::RootWalk;
use crate::program::impact_graph::project::tests::{World, sited_of};
use crate::program::impact_graph::sited_from_program;
use crate::program::inputs::WorkspaceInputs;
use crate::program::resolved::{ProgramScope, ResolvedProgram};
use crate::snapshot::TrustTier;
use al_syntax::ir::ObjectKind;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The sited graph of the test universe of `test` (app id `test_id`) over the production app
/// `prod` (app id `prod_id`), as an event-select part builds it.
fn universe_graph(test: &str, test_id: &str, prod: &str, prod_id: &str) -> SitedGraph {
    let u = TestUniverse::new(
        &fixtures().join(test),
        test_id,
        &fixtures().join(prod),
        prod_id,
        "auto",
    );
    let inputs = WorkspaceInputs::read_scoped(&u.test_root, &Default::default(), &u.injected());
    let p = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).expect("builds");
    sited_from_program(&p, &|| false).expect("not cancelled")
}

/// A root's walk facts as select's per-root walk states them: per test (tier, hops) and its
/// relation class with (tier, hops) in it; whether the cone is incomplete; whether it stopped.
type Summary = (BTreeMap<NodeIx, (Tier, u32, Class, Tier, u32)>, bool, bool);

/// `universal`: count a reach of `h:any` as incomplete, as select's walk does (the sink keeps
/// it apart, design §3); folded in for the CDO oracle, whose test universe has `h:any`.
fn summary_of_facts(g: &SitedGraph, f: &RootFacts, universal: bool) -> Summary {
    let mut best: BTreeMap<NodeIx, (Tier, u32)> = BTreeMap::new();
    let mut by_class: BTreeMap<(NodeIx, Class), (Tier, u32)> = BTreeMap::new();
    for (&(n, class, _), &(t, h, _)) in &f.tests {
        let b = best.entry(n).or_insert((t, h));
        if (t, h) < *b {
            *b = (t, h);
        }
        let c = by_class.entry((n, class)).or_insert((t, h));
        if (t, h) < *c {
            *c = (t, h);
        }
    }
    let tests = best
        .into_iter()
        .map(|(n, (t, h))| {
            let (c, ct, ch) = [Class::Code, Class::Navigation, Class::Candidate]
                .into_iter()
                .find_map(|c| by_class.get(&(n, c)).map(|b| (c, b.0, b.1)))
                .expect("a class");
            (n, (t, h, c, ct, ch))
        })
        .collect();
    (
        tests,
        f.limited || !f.hidden_relevant(g).is_empty() || (universal && f.any),
        f.limited,
    )
}

fn summary_of_walk(w: &RootWalk) -> Summary {
    let tests = w
        .mine
        .iter()
        .zip(&w.ways)
        .map(|(m, ways)| {
            let r = (ways.iter().flatten().flatten())
                .min_by_key(|w| (w.class(), w.tier(), w.hops()))
                .expect("a way");
            (m.0, (m.1, m.2, r.class(), r.tier(), r.hops() as u32))
        })
        .collect();
    (tests, w.incomplete, w.limited)
}

/// Guard 13 (design §8, r2 P3-6): the shared event walk ([`walk_roots`], one `multi_walk` for
/// every root into [`EventReach`]) gives each root exactly the walk facts of select's EXISTING
/// per-root walk ([`RootWalk::of`], its own `Sel`): every test with its tier, hops and relation,
/// whether the cone is incomplete, whether the budget stopped it. Over every production routine
/// of copy A's two test universes and of `tests/fixtures/test-universe`, at the default budget and
/// at a small one (the limit path). No universe here has `h:any`, so the hub bit never fires and
/// both walks count the same states (asserted). `TUE2 Hidden` (ProdTest2) is the hidden-channel
/// shape: an unbound subscriber reached over a dynamic run and over a decided way.
///
/// Red proof (ENG-1205): with a sink that leaves out a hidden node reached over an undecided call,
/// or a select walk that counts none, the comparison fails.
#[test]
fn the_shared_event_walk_equals_selects_own_walk() {
    let universes = [
        (
            "test-universe-events/ProdTest",
            "e5e70000-0000-4000-8000-000000000002",
            "test-universe-events/Prod",
            "e5e70000-0000-4000-8000-000000000001",
        ),
        (
            "test-universe-events/ProdTest2",
            "e5e70000-0000-4000-8000-000000000003",
            "test-universe-events/Prod",
            "e5e70000-0000-4000-8000-000000000001",
        ),
        (
            "test-universe/Test",
            "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a02",
            "test-universe/App",
            "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a01",
        ),
    ];
    let mut hidden_shape_seen = false;
    for (test, tid, prod, pid) in universes {
        let g = universe_graph(test, tid, prod, pid);
        assert!(
            g.universal_hub().is_none_or(|u| g.sites_into(u).is_empty()),
            "{test}: no h:any here"
        );
        let roots: Vec<NodeIx> = (0..g.node_count() as u32)
            .filter(|&n| {
                g.routine_object(n).is_some()
                    && g.flags(n) & flag::SYMBOL_ONLY == 0
                    && g.node_app(n)
                        .is_some_and(|a| g.app_identity(a).0.eq_ignore_ascii_case(pid))
            })
            .collect();
        assert!(roots.len() > 5, "{test}: production routines");
        let specs: Vec<RootSpec> = roots
            .iter()
            .map(|&n| RootSpec {
                publisher: 0,
                class: PRODUCT_EXACT,
                inexact: false,
                lanes: vec![n],
                raisers: vec![String::new()],
                own: None,
            })
            .collect();
        let nav = Arc::new(nav_mask(&g));
        for budget in [DEFAULT_STATE_BUDGET, 6] {
            let (facts, stats) = walk_roots(&g, &specs, budget);
            for (spec, f) in specs.iter().zip(&facts) {
                assert_eq!(f.any_states, 0, "no state carries the hub bit");
                let w = RootWalk::of(&g, &spec.lanes, &nav, &HashSet::new(), budget);
                assert_eq!(
                    summary_of_facts(&g, f, false),
                    summary_of_walk(&w),
                    "{test}, budget {budget}: root {}",
                    display(&g, spec.lanes[0])
                );
                if display(&g, spec.lanes[0]).contains("QRunner")
                    && budget == DEFAULT_STATE_BUDGET
                    && w.incomplete
                {
                    hidden_shape_seen = true;
                }
            }
            assert!(stats.states > 0);
        }
    }
    assert!(
        hidden_shape_seen,
        "precondition: TUE QRunner's cone holds the relevant hidden channel"
    );
}

/// Design §9.3 (code review r1 P2-2): guard 13 on CDO, the kept oracle of the shared walk on
/// real data, in the `lib_cdo` phase (`cdo` in its name, gated by `cdo_ws_or_enforce`; skipped
/// without `CDO_WS`). Every test universe the workspace's scope finds, every raise caller of an
/// event publisher in the production app (a publisher: a node with an event-dispatch site) as a
/// root, at the default budget. CDO's test universe likely has `h:any`, where the sink walks
/// more `onlyOpen` states than select's walk (the hub bit), so the comparison folds the bit away:
/// per test the best (tier, hops) over both kinds, per relation class likewise, and a reach of
/// `h:any` counted as incomplete as select counts it. The fixtures, with no `h:any`, compare
/// unfolded and at a small budget too (`the_shared_event_walk_equals_selects_own_walk`).
#[test]
fn the_shared_event_walk_equals_selects_own_walk_on_cdo() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    crate::big_stack::run_with_big_stack(move || {
        let scope = super::super::scope::discover(&ws, &ScopeRequest::default());
        let prod_inputs =
            WorkspaceInputs::read(&ws, &crate::engine::resident::session::REVISION_READ);
        let prod_id = prod_inputs
            .app_json_value
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .and_then(|v| v["id"].as_str().map(str::to_string))
            .expect("the workspace's app id");
        assert!(!scope.apps.is_empty(), "CDO's scope finds its test app");
        for app in &scope.apps {
            let u = TestUniverse::new(&app.root, &app.app_id, &ws, &prod_id, "auto");
            let inputs =
                WorkspaceInputs::read_scoped(&u.test_root, &Default::default(), &u.injected());
            let p = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).expect("builds");
            let g = sited_from_program(&p, &|| false).expect("not cancelled");
            // One pass over the sites (code review r2: linear on CDO).
            let publishers: Vec<NodeIx> = g
                .sites()
                .iter()
                .filter(|s| {
                    s.boundary == crate::program::impact_graph::sited::Boundary::EventDispatch
                })
                .map(|s| s.from)
                .collect::<BTreeSet<NodeIx>>()
                .into_iter()
                .collect();
            let specs: Vec<RootSpec> = raise_callers(&g, &publishers)
                .into_keys()
                .filter(|&n| {
                    g.node_app(n)
                        .is_some_and(|a| g.app_identity(a).0.eq_ignore_ascii_case(&prod_id))
                })
                .map(|n| RootSpec {
                    publisher: 0,
                    class: PRODUCT_EXACT,
                    inexact: false,
                    lanes: vec![n],
                    raisers: vec![String::new()],
                    own: None,
                })
                .collect();
            assert!(!specs.is_empty(), "{}: raise callers", app.name);
            let nav = Arc::new(nav_mask(&g));
            let (facts, _) = walk_roots(&g, &specs, DEFAULT_STATE_BUDGET);
            for (spec, f) in specs.iter().zip(&facts) {
                let w = RootWalk::of(&g, &spec.lanes, &nav, &HashSet::new(), DEFAULT_STATE_BUDGET);
                assert_eq!(
                    summary_of_facts(&g, f, true),
                    summary_of_walk(&w),
                    "{}: root {}",
                    app.name,
                    display(&g, spec.lanes[0])
                );
            }
        }
    });
}

/// A hand-built world for the agreement guards: one app `A` (production and test universe at
/// once), publishers `P1`, `P2`, `P3`; `R1a`/`R1b` are the two nodes of raiser `r1` (two `#if`
/// arms), only `R1a` calls `P1`; `R2` is a raiser of `P2` that calls nothing; `C` calls `P3` but
/// the roots part names no raiser of `P3`. Every fact is stated by hand; the stable ids are
/// labels mapped by hand (a hand-built graph has none).
fn agreement_world() -> (SitedGraph, HashMap<&'static str, Vec<NodeIx>>) {
    let mut w = World::default();
    let a = w.app("A");
    let pubs = w.obj(a, ObjectKind::Codeunit, 1, "Pubs", TrustTier::Workspace);
    let mgt = w.obj(a, ObjectKind::Codeunit, 2, "Mgt", TrustTier::Workspace);
    let p1 = w.rtn(&pubs, "P1");
    let p2 = w.rtn(&pubs, "P2");
    let p3 = w.rtn(&pubs, "P3");
    let r1a = w.rtn(&mgt, "R1a");
    let r1b = w.rtn(&mgt, "R1b");
    let r2 = w.rtn(&mgt, "R2");
    let c = w.rtn(&mgt, "C");
    w.call(&r1a, &p1, 1);
    w.call(&c, &p3, 2);
    // `Maybe` only may call P1 (ENG-1222): no caller that the roots part has to name.
    use crate::program::resolve::edge::{DispatchShape, EdgeKind, OpenBound};
    use crate::program::resolve::full::{RareSiteFacts, SiteFacts};
    let maybe = w.rtn(&mgt, "Maybe");
    let site = w.edge(&maybe, EdgeKind::Call, DispatchShape::Exact, vec![], 3);
    w.site_facts.insert(
        site,
        SiteFacts::from(RareSiteFacts {
            open: vec![OpenBound::Own(p1.clone())],
            ..Default::default()
        }),
    );
    let g = sited_of(&w, a, &[]);
    let ix = |r: &crate::program::node::RoutineNodeId| g.routine_node(r).expect("a node");
    let map: HashMap<&'static str, Vec<NodeIx>> = [
        ("p1", vec![ix(&p1)]),
        ("p2", vec![ix(&p2)]),
        ("p3", vec![ix(&p3)]),
        ("r1", vec![ix(&r1a), ix(&r1b)]),
        ("r2", vec![ix(&r2)]),
        ("c", vec![ix(&c)]),
    ]
    .into_iter()
    .collect();
    (g, map)
}

/// The roots part of the agreement world: P1 raised by `r1`, P2 by `r2`, P3 by nobody.
fn agreement_roots() -> Value {
    let publisher = |k: &str, raisers: Value| {
        json!({"eventId": format!("e{k}"), "event": format!("On{k}"), "kind": "integration",
               "publisher": format!("P{k}"), "publisherStableIds": [format!("p{k}")],
               "agreement": [], "dependencyCallbacks": false, "raisers": raisers})
    };
    let raiser =
        |id: &str| json!([{"class": PRODUCT_EXACT, "stableId": id, "display": id.to_uppercase()}]);
    json!({
        "appId": "A-guid",
        "workspaceTests": 1,
        "scope": {"apps": [], "complete": true},
        "productionSourceStamp": "s",
        "productionGraph": true,
        "productAnyCallers": [],
        "publishers": [publisher("1", raiser("r1")), publisher("2", raiser("r2")), publisher("3", json!([])),
                       publisher("9", json!([]))],
    })
}

/// The agreement world's event-select part, asked as the orchestration asks it.
fn agreement_part(g: &SitedGraph, map: &HashMap<&'static str, Vec<NodeIx>>, roots: &Value) -> Part {
    let echo = raiser_args(roots);
    let publishers = parse_ask(
        &["p1".into(), "p2".into(), "p3".into(), "p9".into()],
        &[],
        &echo,
    )
    .expect("the roots part's own arguments");
    let nodes = |id: &str| map.get(id).cloned().unwrap_or_default();
    let id = |n: NodeIx| {
        map.iter()
            .find(|(_, v)| v.contains(&n))
            .map(|(k, _)| (*k).to_string())
    };
    let v = event_select_mapped(
        g,
        &EventSelectArgs {
            publishers: &publishers,
            universe_key: "workspace",
            test_app_id: "A-guid",
            production_app_id: "A-guid",
            production_stamp: Some("s".into()),
            declared: &[],
            echo: &echo,
            state_budget: DEFAULT_STATE_BUDGET,
        },
        &Ids {
            nodes: &nodes,
            id: &id,
        },
    );
    Part {
        app: json!({"name": "workspace", "found": "workspace"}),
        result: Ok(v),
    }
}

/// Guard 27 (agreement (b), P2-2, r2 P3-2): a mapped `product-exact` raiser must have AT LEAST
/// ONE node with a site into its publisher. `r1`'s two nodes: one calls P1 (passes: P1 reads
/// `no-known-path`, no test anywhere); `r2` calls P2 nowhere (fails: P2 reads
/// `analysis-incomplete`, never a flagged "no path").
///
/// Red proofs (red-proofs.md, guard 27): (i) direction (b) dropped -> P2 reads `no-known-path`;
/// (ii) "every node" instead of "at least one" -> P1 reads `analysis-incomplete`.
#[test]
fn agreement_b_wants_one_node_with_a_site() {
    let (g, map) = agreement_world();
    let roots = agreement_roots();
    let parts = [agreement_part(&g, &map, &roots)];
    let part = parts[0].result.as_ref().unwrap();
    assert!(
        g.has_possible_calls(),
        "precondition: `Maybe` may call `P1`"
    );
    assert_eq!(part["publishers"][0]["agreement"], json!([]), "{part:#}");
    assert_eq!(status(&roots, 0, &parts), "no-known-path", "P1");
    assert_eq!(status(&roots, 1, &parts), "analysis-incomplete", "P2");
}

/// Guard 17 (agreement (a), P2-2): a production caller of P3 that the roots part does not name
/// as a raiser (a call the raise rule did not take) makes P3 `analysis-incomplete`, never
/// `never-raised-in-product`. A hand-built graph states the precondition literally (the lane's
/// answer r2 (3)).
///
/// Red proof (red-proofs.md, guard 17): direction (a) dropped -> P3 reads
/// `never-raised-in-product`.
#[test]
fn agreement_a_unnamed_caller_blocks_never_raised() {
    let (g, map) = agreement_world();
    let roots = agreement_roots();
    let parts = [agreement_part(&g, &map, &roots)];
    assert_eq!(status(&roots, 2, &parts), "analysis-incomplete", "P3");
    let part = parts[0].result.as_ref().unwrap();
    assert_eq!(
        part["publishers"][2]["agreement"][0]["problem"], "caller-not-a-raiser",
        "{part:#}"
    );
}

/// Code review r1 P3-4: a publisher with no node in the universe (`p9`, mapped to nothing)
/// would pass every check (no caller, no agreement failure); it is `analysis-incomplete`, never
/// `never-raised-in-product`.
///
/// Red proof (red-proofs.md, r1-P3-4): the `publisher-not-in-graph` push dropped -> P9 reads
/// `never-raised-in-product`.
#[test]
fn a_publisher_missing_from_the_graph_is_incomplete() {
    let (g, map) = agreement_world();
    let roots = agreement_roots();
    let parts = [agreement_part(&g, &map, &roots)];
    assert_eq!(status(&roots, 3, &parts), "analysis-incomplete", "P9");
}

/// Code review r1 P3-4, the production half (r2): `event_roots` over the `Prod` model with a
/// production graph that does not hold its publishers (`tests/fixtures/test-universe`'s graph:
/// none of `TUE Events`) names `publisher-not-in-graph` on the publisher, so it can never read
/// "never raised" from an empty graph; over a graph that holds them (the ProdTest universe, where
/// `Prod` is loaded), no such failure.
///
/// Red proof (red-proofs.md, row 44): the production-side push made false -> no agreement
/// failure on `OnC`.
#[test]
fn a_publisher_missing_from_the_production_graph_is_an_agreement_failure() {
    let ws = fixtures().join("test-universe-events/Prod");
    let inputs = WorkspaceInputs::read(&ws, &crate::engine::resident::session::REVISION_READ);
    let model = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
        &inputs,
        true,
        crate::program::model::workspace::AssemblyNeeds::BASE,
    )
    .expect("the Prod model builds");
    let rel = crate::engine::l4::exec_relation::ExecRelation::single_app(&model);
    let problems = |g: &SitedGraph| -> Vec<Value> {
        let v = event_roots(&model, rel.cone_shared(), Some(g), &["OnC".to_string()]);
        v["publishers"][0]["agreement"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let other = universe_graph(
        "test-universe/Test",
        "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a02",
        "test-universe/App",
        "7d3c1a20-5b8e-4f61-9a2d-0c4e6b1f8a01",
    );
    let missing = problems(&other);
    assert!(
        missing
            .iter()
            .any(|a| a["problem"] == "publisher-not-in-graph"),
        "{missing:?}"
    );
    let own = universe_graph(
        "test-universe-events/ProdTest",
        "e5e70000-0000-4000-8000-000000000002",
        "test-universe-events/Prod",
        "e5e70000-0000-4000-8000-000000000001",
    );
    assert_eq!(problems(&own), Vec::<Value>::new(), "OnC is in this graph");
}

/// The event-select arguments (P3-5): a raiser's stable id keeps every `:` after the first two;
/// an arm joins its publisher; an index past the publishers or an unknown class is refused.
#[test]
fn event_select_arguments() {
    let p = parse_ask(
        &["a#1".into(), "b#2".into()],
        &["1:b#3".into()],
        &["product-exact:0:X::Y#ab".into(), "test-code:1:T#cd".into()],
    )
    .unwrap();
    assert_eq!(p[0].arms, vec!["a#1".to_string()]);
    assert_eq!(p[1].arms, vec!["b#2".to_string(), "b#3".to_string()]);
    assert_eq!(
        p[0].raisers,
        vec![("product-exact".to_string(), "X::Y#ab".to_string())]
    );
    assert_eq!(
        p[1].raisers,
        vec![("test-code".to_string(), "T#cd".to_string())]
    );
    assert!(parse_ask(&["a".into()], &[], &["product-exact:3:X".into()]).is_err());
    assert!(parse_ask(&["a".into()], &[], &["nope:0:X".into()]).is_err());
}
