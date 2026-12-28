//! What [`super::way_tests`] asks: a small program, built as a graph, and every answer that names its tests.

use serde_json::{Value, json};

use super::render::{Part, RenderOpts, Rendered, TierPick, render};
use super::select::{SelectArgs, display, select_mapped};
use crate::program::impact_graph::project::tests::{World, sited_of};
use crate::program::impact_graph::{RoutineFacts, RunTarget};
use crate::program::resolve::edge::{DispatchShape, EdgeKind, OpenBound};
use crate::program::resolve::full::{RareSiteFacts, SiteFacts};
use crate::snapshot::TrustTier;
use al_syntax::ir::ObjectKind;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Test,
    Local,
    Dependency,
    Action,
    Page { dependency: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Known,
    Opens,
    RunsAction,
    Possible,
    /// Over the hub of the callee's name. A possible step has one beside it: they are one call.
    Undecided,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Local,
    Dependency,
    All,
}

/// `kinds[i]` is node i; `steps` are (from, to, how); `changed` are the changed routines, asked in this order.
#[derive(Clone, Debug)]
pub struct Program {
    pub kinds: Vec<Kind>,
    pub changed: Vec<usize>,
    pub steps: Vec<(usize, usize, Step)>,
    /// The pages that may be read-only: each step out of one is a candidate.
    pub may_be_read_only: Vec<usize>,
}

/// Node `i`'s name as every answer prints it.
pub fn name(p: &Program, i: usize) -> String {
    match p.kinds[i] {
        Kind::Test => format!("Codeunit Tests::N{i}"),
        Kind::Local => format!("Codeunit Mgt::N{i}"),
        // An object of a dependency has its number.
        Kind::Dependency => format!("Codeunit Lib (3)::N{i}"),
        Kind::Page { dependency: false } => format!("Page G{i}"),
        Kind::Page { dependency: true } => format!("Page G{i} ({})", 20 + i),
        Kind::Action => format!("{}.action(go)::OnAction", name(p, page_of(p, i))),
    }
}

pub fn page_of(p: &Program, action: usize) -> usize {
    let mut steps = p.steps.iter();
    let runs = steps.find(|s| s.1 == action && s.2 == Step::RunsAction);
    runs.expect("an action has a page").0
}

pub struct Answer {
    pub json: Value,
    /// The same answer in schemas 1 and 2; `alsem impact --format json` holds a schema 1 one.
    pub older: [Value; 2],
    pub human: String,
    pub summary: Value,
    pub impact: String,
}

pub fn ask(p: &Program, pick: Pick, max_tests: Option<usize>) -> Answer {
    let mut w = World::default();
    // The test app asks; the changed code is in a source folder beside it.
    let [t, a, d] = ["T", "A", "D"].map(|n| w.app(n));
    let (source, package) = (TrustTier::LocalSourceVerified, TrustTier::EmbeddedSource);
    let tests = w.obj(t, ObjectKind::Codeunit, 1, "Tests", TrustTier::Workspace);
    let mgt = w.obj(a, ObjectKind::Codeunit, 2, "Mgt", source);
    let lib = w.obj(d, ObjectKind::Codeunit, 3, "Lib", package);
    let pages: Vec<_> = (p.kinds.iter().enumerate())
        .map(|(i, kind)| match kind {
            Kind::Page { dependency } => {
                let (app, tier) = if *dependency {
                    (d, package)
                } else {
                    (a, source)
                };
                Some(w.obj(app, ObjectKind::Page, 20 + i as i64, &format!("G{i}"), tier))
            }
            _ => None,
        })
        .collect();
    let nodes: Vec<_> = (p.kinds.iter().enumerate())
        .map(|(i, kind)| match kind {
            Kind::Test => Some(w.rtn(&tests, &format!("N{i}"))),
            Kind::Local => Some(w.rtn(&mgt, &format!("N{i}"))),
            Kind::Dependency => Some(w.rtn(&lib, &format!("N{i}"))),
            Kind::Page { .. } => None,
            Kind::Action => {
                let page = pages[page_of(p, i)].as_ref().expect("a page");
                Some(w.rtn_with(page, "OnAction", |r| {
                    r.is_trigger = true;
                    r.id.enclosing_member_lc = Some("go".into());
                }))
            }
        })
        .collect();
    let node = |i: usize| nodes[i].as_ref().expect("a routine");
    for (line, &(from, to, step)) in (1..).zip(&p.steps) {
        match step {
            Step::Known => {
                w.call(node(from), node(to), line);
            }
            // The page's run; the tests' pages, below; a part of the undecided call.
            Step::RunsAction | Step::Opens | Step::Possible => {}
            Step::Undecided => {
                let name = OpenBound::Name {
                    name_lc: format!("n{to}"),
                    arity: 0,
                };
                let own = (p.steps.contains(&(from, to, Step::Possible)))
                    .then(|| OpenBound::Own(node(to).clone()));
                let (kind, shape) = (EdgeKind::Call, DispatchShape::Exact);
                let site = w.edge(node(from), kind, shape, vec![], line);
                let facts = RareSiteFacts {
                    open: [name].into_iter().chain(own).collect(),
                    ..Default::default()
                };
                w.site_facts.insert(site, SiteFacts::from(facts));
            }
        }
    }
    for i in (0..p.kinds.len()).filter(|&i| p.kinds[i] == Kind::Test) {
        let opens = p.steps.iter().filter(|s| s.0 == i && s.2 == Step::Opens);
        let facts = RoutineFacts {
            test: true,
            test_pages: opens
                .map(|s| RunTarget::Object(pages[s.1].clone().expect("a page")))
                .collect(),
            ..Default::default()
        };
        w.facts.routines.insert(node(i).clone(), facts);
    }
    let mut g = sited_of(&w, t, &[]);
    for &i in &p.may_be_read_only {
        let page = |n: &u32| display(&g, *n) == name(p, i);
        let page = (0..g.node_count() as u32).find(page).expect("a page");
        g.make_ui_candidates(page);
        assert!(
            (0u32..)
                .zip(g.sites())
                .any(|(s, x)| x.from == page && g.is_ui_candidate(s))
        );
    }
    let ix = |i: usize| g.routine_node(node(i)).expect("a node");
    for i in (0..p.kinds.len()).filter(|&i| nodes[i].is_some()) {
        assert_eq!(display(&g, ix(i)), name(p, i));
    }

    let roots: Vec<String> = p.changed.iter().map(|i| format!("changed {i}")).collect();
    let args = SelectArgs {
        roots: &roots,
        universe_key: "u",
        test_app_id: "t",
        production_app_id: "A-guid",
        production_stamp: None,
        declared: &[],
        probes: &[],
    };
    let mapped: Vec<_> = p.changed.iter().map(|&i| vec![ix(i)]).collect();
    let mut part = select_mapped(&g, &args, &mapped);
    // A routine of a hand-built program has no stable id; the cut tells two tests apart by it.
    for t in part["tests"].as_array_mut().expect("tests") {
        t["stableId"] = t["display"].clone();
    }
    let main = json!({
        "roots": (p.changed.iter().zip(&roots))
            .map(|(&i, id)| json!({"stableId": id, "display": name(p, i)}))
            .collect::<Vec<_>>(),
        "scope": {"apps": [], "summary": "none", "complete": true},
        "workspaceTests": p.kinds.iter().filter(|k| **k == Kind::Test).count(),
    });
    let answer = |tier: TierPick, max_tests: Option<usize>, json: bool, schema: u32| -> Rendered {
        let part = Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(part.clone()),
        };
        let opts = RenderOpts {
            tier,
            max_tests,
            json,
            surface: Default::default(),
            single_app: false,
            schema,
        };
        render(&main, &[part], opts)
    };
    let tier = match pick {
        Pick::Local => TierPick::Local,
        Pick::Dependency => TierPick::Dependency,
        Pick::All => TierPick::All,
    };
    let of = |text: &str| serde_json::from_str::<Value>(text).expect("JSON");
    let json = answer(tier, max_tests, true, 3);
    let block = of(&answer(TierPick::Local, None, true, 1).text);
    Answer {
        json: of(&json.text),
        older: [1, 2].map(|schema| of(&answer(tier, max_tests, true, schema).text)),
        human: answer(tier, max_tests, false, 3).text,
        summary: json.summary,
        impact: crate::engine::impact::render::tests_line(&block, Default::default()),
    }
}
