//! ENG-255: **which tests reach an event's raise through product code**
//! (`alsem tests --events`; design `/work/.al-sem/engine-notes/eng255/design.md`, Fable r1-r3).
//!
//! Many event tests call the publisher themselves, so they stay green when the product stops
//! raising the event. Per workspace publisher, this answer names the tests that reach one of its
//! raise sites THROUGH PRODUCT CODE, apart from tests that raise it from test code, and flags a
//! publisher no test reaches so.
//!
//! Two parts, as `alsem tests` has (the facts here; [`super::events_render`] orchestrates and
//! renders):
//!
//! - **event-roots** ([`EventRootsJob`], production universe, the model and the production sited
//!   graph, `ViewNeeds::MODEL_SITED`): every workspace publisher (one per event id; those
//!   declared in a `Subtype = Test` codeunit are counted, not listed) and its **raisers** in
//!   classes: `product-exact` and `product-inexact` (ENG-254's [`raise_sites`] and
//!   [`inexact_raise_sites`], the one owner of the fact, with a product caller), `product-open`
//!   (a product routine whose call reaches the publisher only through a named hub, read off the
//!   production sited graph), and `test-code` (a raise from a workspace `Subtype = Test`
//!   codeunit). Also the product callers of the universal hub `h:any` (while there is one, no
//!   publisher reads "never raised in product"), a publisher a dependency's callbacks hub may
//!   raise (`dependencyCallbacks`), and the production side of the agreement check.
//! - **event-select** ([`EventSelectJob`], each test universe, its sited graph alone): per
//!   publisher up to five logical roots, one per raiser class (the test app's and the
//!   dependencies' raise callers found here: [`raise_callers`]), walked at once
//!   ([`multi_walk`], ENG-125) into the [`EventReach`] sink, which keeps per root and test the
//!   best (tier, hops, lane) per (relation class, reach kind). A product root that reached its
//!   own publisher is walked again with the sites out of the publisher cut (re-entry: a path
//!   through the publisher begins with another raise of it), and that walk replaces its result.
//!
//! **Reach kinds** (design §2): `resolved` (a state of tier local or throughDependency),
//! `namedOpen` (only `onlyOpen` states, some not below `h:any`), `anyOnly` (every state below
//! `h:any`). The sink tells the last two apart by [`ext::ANY`], set when the walk steps out of the
//! universal hub, so a path through `h:any` and a path through a named hub are two states.
//!
//! [`raise_sites`]: crate::engine::l5::raise_sites::raise_sites
//! [`inexact_raise_sites`]: crate::engine::l5::raise_sites::inexact_raise_sites
//! [`multi_walk`]: crate::program::impact_graph::multi_walk::multi_walk

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use al_syntax::IdentifierFoldExt;
use serde_json::{Value, json};

use crate::engine::batch::job::{
    Doc, HandOff, Job, JobFailure, PlanPart, ResolveCx, SideDoc, SideIx, ViewCx, ViewDemand,
    ViewFailure, ViewNeeds, WorkspaceRead,
};
use crate::engine::batch::output::JobOutput;
use crate::engine::l4::combined_graph::TypedEdge;
use crate::engine::l5::raise_sites::{inexact_raise_sites, raise_sites};
use crate::engine::l5::routine_rollup::RoutineNames;
use crate::program::impact_graph::SitedGraph;
use crate::program::impact_graph::multi_walk::{MultiSink, MultiStats, multi_walk, ones};
use crate::program::impact_graph::project::{Hub, Key};
use crate::program::impact_graph::reverse::{
    DEFAULT_STATE_BUDGET, Limit, NodeIx, SiteIx, Tier, Via, WalkOptions, WalkState,
};
use crate::program::impact_graph::sited::{Boundary, flag};
use crate::program::model::projection::ArmRows;
use crate::program::model::role::Role;
use crate::program::model::workspace::{Model, ModelRoutine};

use super::jobs::{declared_dependencies, part_output, production_header};
use super::scope::ScopeRequest;
use super::select::{
    Class, class_step, display, ext, hidden_class, nav_mask, object_number, tier_name,
};
use super::universe::{TestUniverse, production_source_stamp};

/// The event-roots part's schema.
pub const ROOTS_SCHEMA: &str = "al-sem.tests-event-roots";
/// The event-select part's schema.
pub const SELECT_SCHEMA: &str = "al-sem.tests-event-select";

/// A raise of the publisher in the production app, outside its test codeunits, bound to it.
pub const PRODUCT_EXACT: &str = "product-exact";
/// A product call that may raise it (an ambiguous overload, an interface dispatch).
pub const PRODUCT_INEXACT: &str = "product-inexact";
/// A product call that reaches it only through a named hub.
pub const PRODUCT_OPEN: &str = "product-open";
/// A raise from test code (a workspace `Subtype = Test` codeunit, or a test app).
pub const TEST_CODE: &str = "test-code";
/// Any other raiser in a universe (dependency code).
pub const DEPENDENCY: &str = "dependency";
/// The raiser classes, in root order.
pub const CLASSES: [&str; 5] = [
    PRODUCT_EXACT,
    PRODUCT_INEXACT,
    PRODUCT_OPEN,
    TEST_CODE,
    DEPENDENCY,
];

/// Whether `class` is a product raiser class (its cone decides the publisher's status).
#[must_use]
pub fn is_product(class: &str) -> bool {
    matches!(class, PRODUCT_EXACT | PRODUCT_INEXACT | PRODUCT_OPEN)
}

// ── event-roots ─────────────────────────────────────────────────────────────

/// The routine nodes that raise one of `p` (a publisher's nodes) in `g`: every routine with a
/// site into it of boundary `Sync` or `Run` and `via` call, interface or run (design §5: the
/// filter of [`super::select::direct_callers`] without its two counting exclusions; the boundary
/// is checked because `via: run` also marks an event dispatch and a trigger run). Each caller
/// maps to whether one of its sites is EXACT (a resolved call or run, `Conf::Resolved`, not an
/// interface dispatch): an interface dispatch or an ambiguous overload (`OverApprox`) only MAY
/// raise P, as `product-inexact` says on the product side (code review r1 P3-3).
#[must_use]
pub fn raise_callers(g: &SitedGraph, p: &[NodeIx]) -> BTreeMap<NodeIx, bool> {
    let mut out: BTreeMap<NodeIx, bool> = BTreeMap::new();
    for &n in p {
        for &s in g.sites_into(n) {
            let st = &g.sites()[s as usize];
            if matches!(st.boundary, Boundary::Sync | Boundary::Run)
                && matches!(st.via(), "call" | "interface" | "run")
                && g.routine_object(st.from).is_some()
                && g.flags(st.from) & flag::HUB == 0
                // As `walk_options`: the hub beside it gives the open raiser.
                && !g.is_possible_call(s)
            {
                let exact = st.via() != "interface"
                    && st.conf == crate::program::impact_graph::project::Conf::Resolved;
                *out.entry(st.from).or_insert(false) |= exact;
            }
        }
    }
    out
}

/// The nodes of a routine (`all`: every node with its stable id) in `g`, without symbol-only
/// ones (as select maps roots), and the routine's presence: `in-graph`, `not-loaded` or
/// `not-in-projection`.
fn mapped(g: &SitedGraph, all: Vec<NodeIx>) -> (Vec<NodeIx>, &'static str) {
    let nodes: Vec<NodeIx> = all
        .iter()
        .copied()
        .filter(|&n| g.flags(n) & flag::SYMBOL_ONLY == 0)
        .collect();
    let status = if !nodes.is_empty() {
        "in-graph"
    } else if all.is_empty() {
        "not-in-projection"
    } else {
        "not-loaded"
    };
    (nodes, status)
}

fn is_name_hub(g: &SitedGraph, n: NodeIx) -> bool {
    matches!(g.nodes.get(n as usize), Some(Key::Hub(Hub::Name { .. })))
}

fn is_callbacks_hub(g: &SitedGraph, n: NodeIx) -> bool {
    matches!(g.nodes.get(n as usize), Some(Key::Hub(Hub::Callbacks(_))))
}

/// A site's `(file, 1-based line)`.
fn site_place(g: &SitedGraph, s: SiteIx) -> (Option<String>, Option<u32>) {
    let st = &g.sites()[s as usize];
    (
        st.anchor.map(|a| g.unit(a.unit).to_string()),
        st.anchor.map(|a| a.start_line + 1),
    )
}

/// The event-roots part's facts (module doc) over `model`, the view's exec relation's typed
/// edges `cone` and the production sited graph `g` (`None`: not built). `filter` keeps the
/// events whose name or id it names.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn event_roots(
    model: &Model,
    cone: &[TypedEdge],
    g: Option<&SitedGraph>,
    filter: &[String],
) -> Value {
    let names = RoutineNames::new(model, &[]);
    let routines = &model.workspace.routines;
    let mut routine_by_id: HashMap<&str, &ModelRoutine> = HashMap::new();
    for r in routines {
        routine_by_id.entry(r.id.as_str()).or_insert(r);
    }
    let arm_rows = ArmRows::build(routines);
    let graph = &model.events.graph;
    let exact = raise_sites(cone, graph, &arm_rows, &routine_by_id);
    let (inexact, unplaced) =
        inexact_raise_sites(cone, &model.calls, graph, &arm_rows, &routine_by_id);
    // Product code = the workspace app without its `Subtype = Test` codeunits (decision 5; alc
    // rejects `[Test]` outside a test codeunit, AL0243).
    let test_objects: HashSet<&str> = model
        .workspace
        .objects
        .iter()
        .filter(|o| {
            o.object_subtype
                .as_deref()
                .is_some_and(|s| s.eq_fold_identifier("Test"))
        })
        .map(|o| o.id.as_str())
        .collect();
    // A workspace routine's stable id -> product (true) or test code (false).
    let mut product_of: HashMap<&str, bool> = HashMap::new();
    for r in routines
        .iter()
        .filter(|r| model.routine_role(r) == Role::Primary)
    {
        product_of
            .entry(r.stable_routine_id.as_str())
            .or_insert(!test_objects.contains(r.object_id.as_str()));
    }
    let class_of_caller = |r: &ModelRoutine, product: &'static str| -> Option<&'static str> {
        match product_of.get(r.stable_routine_id.as_str()) {
            Some(true) if model.routine_role(r) == Role::Primary => Some(product),
            Some(false) if model.routine_role(r) == Role::Primary => Some(TEST_CODE),
            _ => None,
        }
    };
    let is_product_node = |g: &SitedGraph, n: NodeIx| {
        g.node_app(n) == Some(g.primary_app())
            && g.routine_object(n).is_some()
            && g.flags(n) & flag::SYMBOL_ONLY == 0
            && g.stable_id(n)
                .is_some_and(|id| product_of.get(id.as_str()) == Some(&true))
    };
    // Every symbol of an event id (its `#if` arms).
    let mut arms_of: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for e in &graph.events {
        if let Some(s) = &e.publisher_stable_routine_id {
            arms_of.entry(e.id.as_str()).or_default().insert(s.as_str());
        }
    }
    let wanted = |name: &str, id: &str| {
        filter.is_empty() || filter.iter().any(|f| f == id || f.eq_fold_identifier(name))
    };
    let mut known: Vec<(&str, &str)> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut test_code_publishers = 0usize;
    let mut test_code_named: Vec<&str> = Vec::new();
    let mut publishers: Vec<Value> = Vec::new();
    for e in &graph.events {
        let (Some(pr), Some(stable)) = (&e.publisher_routine_id, &e.publisher_stable_routine_id)
        else {
            continue;
        };
        if !names.is_primary(stable) || !seen.insert(e.id.as_str()) {
            continue;
        }
        known.push((e.event_name.as_str(), e.id.as_str()));
        if !wanted(&e.event_name, &e.id) {
            continue;
        }
        let arms: Vec<&str> = arms_of
            .get(e.id.as_str())
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        // A publisher in a test codeunit is test code (P2-5): counted, not a row.
        let in_test = arms.iter().any(|a| product_of.get(a) == Some(&false))
            || routine_by_id
                .get(pr.as_str())
                .is_some_and(|r| test_objects.contains(r.object_id.as_str()));
        if in_test {
            test_code_publishers += 1;
            // An `--event` naming it gets a word, not silence (code review r1 P3-9).
            if !filter.is_empty() {
                test_code_named.push(e.event_name.as_str());
            }
            continue;
        }
        // (class, stable id) -> the raiser row; the first call site per pair.
        let mut raisers: BTreeMap<(usize, String), Value> = BTreeMap::new();
        let rank = |c: &str| CLASSES.iter().position(|x| *x == c).unwrap_or(9);
        let mut add = |class: &'static str, stable: &str, row: Value| {
            raisers
                .entry((rank(class), stable.to_string()))
                .or_insert(row);
        };
        let display_of = |stable: &str| {
            names
                .display_with(stable, false)
                .unwrap_or_else(|| stable.to_string())
        };
        for s in exact.iter().filter(|s| s.event_id == e.id) {
            let Some(class) = class_of_caller(s.caller, PRODUCT_EXACT) else {
                continue;
            };
            let a = &s.call_site.source_anchor;
            let id = &s.caller.stable_routine_id;
            add(
                class,
                id,
                json!({"stableId": id, "display": display_of(id), "class": class,
                       "resolution": "exact", "file": a.source_unit_id.to_string(),
                       "line": a.start_line + 1}),
            );
        }
        for x in inexact.iter().filter(|x| x.event_id == e.id) {
            let Some(class) = class_of_caller(x.caller, PRODUCT_INEXACT) else {
                continue;
            };
            let a = &x.call_site.source_anchor;
            let id = &x.caller.stable_routine_id;
            add(
                class,
                id,
                json!({"stableId": id, "display": display_of(id), "class": class,
                       "resolution": x.resolution, "file": a.source_unit_id.to_string(),
                       "line": a.start_line + 1}),
            );
        }
        let mut dependency_callbacks = false;
        let mut agreement: Vec<Value> = Vec::new();
        if let Some(g) = g {
            let p_nodes: Vec<NodeIx> = arms
                .iter()
                .flat_map(|a| g.nodes_with_stable_id(a))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            // Open raisers (r2 P2-4): a product routine whose call reaches P only through a
            // named hub the projection expands into P.
            for &p in &p_nodes {
                for &s in g.sites_into(p) {
                    let st = &g.sites()[s as usize];
                    if st.via() != "hubExpansion" {
                        continue;
                    }
                    if is_callbacks_hub(g, st.from) {
                        dependency_callbacks = true;
                    }
                    if !is_name_hub(g, st.from) {
                        continue;
                    }
                    let hub = st.from;
                    for &t in g.sites_into(hub) {
                        let c = g.sites()[t as usize].from;
                        if !is_product_node(g, c) {
                            continue;
                        }
                        let id = g.stable_id(c).unwrap_or_default();
                        let (file, line) = site_place(g, t);
                        add(
                            PRODUCT_OPEN,
                            &id,
                            json!({"stableId": id, "display": display(g, c), "class": PRODUCT_OPEN,
                                   "resolution": "named-hub", "hub": g.node_id(hub),
                                   "file": file, "line": line}),
                        );
                    }
                }
            }
            // Agreement (a) on the production side (r3 review P3-2): every product caller of P
            // in the graph is a raiser the model names.
            let named: HashSet<&str> = raisers.keys().map(|(_, id)| id.as_str()).collect();
            // A publisher with no node in the graph would pass every check here (no caller, no
            // hub): it cannot read "never raised" (code review r1 P3-4).
            if p_nodes.is_empty() {
                agreement.push(json!({"routine": stable, "stableId": stable,
                                      "problem": "publisher-not-in-graph"}));
            }
            for c in raise_callers(g, &p_nodes).into_keys() {
                if g.node_app(c) != Some(g.primary_app()) {
                    continue;
                }
                let id = g.stable_id(c);
                if !id.as_deref().is_some_and(|i| named.contains(i)) {
                    agreement.push(json!({"routine": display(g, c), "stableId": id,
                                          "problem": "caller-not-a-raiser"}));
                }
            }
        }
        let display = names
            .display_with(stable, false)
            .unwrap_or_else(|| stable.clone());
        // Each class's raisers in source order.
        let mut raisers: Vec<(usize, Value)> =
            raisers.into_iter().map(|((r, _), v)| (r, v)).collect();
        raisers.sort_by(|a, b| {
            (a.0, a.1["file"].as_str(), a.1["line"].as_u64()).cmp(&(
                b.0,
                b.1["file"].as_str(),
                b.1["line"].as_u64(),
            ))
        });
        publishers.push(json!({
            "eventId": e.id,
            "event": e.event_name,
            "kind": e.event_kind,
            "publisher": display,
            "publisherStableIds": arms,
            "dependencyCallbacks": dependency_callbacks,
            "agreement": agreement,
            "raisers": raisers.into_iter().map(|x| x.1).collect::<Vec<_>>(),
        }));
    }
    publishers.sort_by(|a, b| {
        (a["publisher"].as_str(), a["eventId"].as_str())
            .cmp(&(b["publisher"].as_str(), b["eventId"].as_str()))
    });
    // The product callers of `h:any` (r2 P2-4), once per answer.
    let mut any_callers: BTreeSet<(String, String, &'static str)> = BTreeSet::new();
    if let Some(g) = g
        && let Some(u) = g.universal_hub()
    {
        for &s in g.sites_into(u) {
            let st = &g.sites()[s as usize];
            // ENG-593: every routine has a `codeLost` site; `parseErrors` says it once.
            if is_product_node(g, st.from) && st.via() != "codeLost" {
                any_callers.insert((
                    display(g, st.from),
                    g.stable_id(st.from).unwrap_or_default(),
                    st.via(),
                ));
            }
        }
    }
    let unknown: Vec<&String> = filter
        .iter()
        .filter(|f| {
            !known
                .iter()
                .any(|(n, id)| f.as_str() == *id || f.eq_fold_identifier(n))
        })
        .collect();
    json!({
        "productionGraph": g.is_some(),
        "inexactUnplaced": unplaced,
        // ENG-835: a cut model reads no dependency caller's ambiguous raises.
        "inexactDependencyRaisersRead": !model.calls.is_cut(),
        "testCodePublishers": test_code_publishers,
        "testCodeEventsNamed": test_code_named,
        "productAnyCallers": any_callers.into_iter().map(|(r, id, via)| json!({"routine": r, "stableId": id, "via": via})).collect::<Vec<_>>(),
        "unknownEvents": unknown,
        "publishers": publishers,
    })
}

/// The event-roots part (module doc).
pub struct EventRootsJob<'a> {
    pub inputs: &'a HandOff,
    pub single_app: bool,
    /// `--event`: names or ids; empty: every publisher.
    pub events: Vec<String>,
    pub scope: ScopeRequest,
}

impl Job for EventRootsJob<'_> {
    fn name(&self) -> &'static str {
        "tests"
    }

    fn demands(&self) -> Vec<ViewDemand> {
        // The model and the production universe's sited graph (r3: the open raisers and the
        // product callers of `h:any` rest on the production side), as prove and query effects
        // declare it.
        ViewDemand::one(self.inputs, self.single_app, false, ViewNeeds::MODEL_SITED)
    }

    fn resolve(&self, _: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        // No tree, no run: the part reads the model and the graph in `compute` (P3-12).
        Ok(PlanPart {
            plan: crate::engine::session::Plan::merge(std::iter::empty()),
            reads: vec![],
            carry: None,
        })
    }

    fn compute(&self, _: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        let g = cx.sited();
        let view = cx.view();
        let model = view.model();
        let deps = view.target().dependencies();
        // The view's own exec relation (cross-app: the base's), as ENG-254's job reads it.
        let rel = crate::engine::session::relation_of(view.target());
        let mut doc = production_header(model, cx.inputs(), &self.scope);
        doc["schema"] = json!(ROOTS_SCHEMA);
        doc["dependencies"] = deps.to_json();
        doc["dependenciesLine"] = json!(deps.human_line());
        doc["singleApp"] = json!(self.single_app);
        let facts = event_roots(model, rel.cone_shared(), g, &self.events);
        if let Value::Object(m) = facts {
            for (k, v) in m {
                doc[k] = v;
            }
        }
        Ok(SideDoc::new(Ok::<Value, String>(doc)))
    }

    fn view_failed(&self, _: SideIx, failure: &ViewFailure) -> Result<SideDoc, JobFailure> {
        Ok(SideDoc::new(Err::<Value, String>(
            failure.target.message("tests"),
        )))
    }

    fn serialize(&self, doc: Doc) -> JobOutput {
        part_output(doc)
    }
}

// ── the walk ────────────────────────────────────────────────────────────────

/// How a test is reached in one root's walk (design §2), best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A state of tier local or throughDependency.
    Resolved,
    /// Only `onlyOpen` states, at least one not below `h:any`.
    NamedOpen,
    /// Only states below `h:any`.
    AnyOnly,
}

impl Kind {
    /// The kind of one state.
    #[must_use]
    pub fn of(s: &WalkState) -> Kind {
        if s.tier != Tier::OnlyOpen {
            Kind::Resolved
        } else if s.ext & ext::ANY == 0 {
            Kind::NamedOpen
        } else {
            Kind::AnyOnly
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Resolved => "resolved",
            Kind::NamedOpen => "namedOpen",
            Kind::AnyOnly => "anyOnly",
        }
    }
}

/// A relation class's name in this answer.
#[must_use]
pub(crate) fn relation_name(c: Class) -> &'static str {
    match c {
        Class::Code => "code",
        Class::Navigation => "ui-navigation",
        Class::Candidate => "candidate",
    }
}

/// What one logical root's walk leaves (design §5, the sink's per-root facts).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RootFacts {
    /// Per (test node, relation class, reach kind): the best (tier, hops) and the lane of that
    /// state. One table keyed by the pair (r3 review P3-1).
    pub(crate) tests: BTreeMap<(NodeIx, Class, Kind), (Tier, u32, u32)>,
    /// The nodes with a hidden channel that a state without the hub bit reached, over an undecided
    /// call too (ENG-1205). What only `h:any` leads to is left out: that hub leads to every routine,
    /// so nearly every event would be incomplete.
    pub hidden: BTreeSet<NodeIx>,
    /// The walk stopped at its state budget.
    pub limited: bool,
    /// The hubs other than `h:any` reached by a state without the hub bit (`openSites`).
    pub hubs: BTreeSet<NodeIx>,
    /// The walk reached `h:any`.
    pub any: bool,
    /// The root reached a node of its own publisher (re-entry).
    pub reentry: bool,
    /// States carrying [`ext::ANY`] (the hub bit's extra states, §9).
    pub any_states: usize,
}

impl RootFacts {
    /// A selection-relevant hidden channel other than `h:any` in the cone (select's rule,
    /// with the universal term off; r3 review P3-8).
    #[must_use]
    pub fn hidden_relevant(&self, g: &SitedGraph) -> Vec<(NodeIx, &'static str)> {
        (self.hidden.iter())
            .flat_map(|&n| g.hidden_callers(n).iter().map(move |&c| (n, c)))
            .filter(|&(n, c)| hidden_class(g, n, c).1)
            .collect()
    }
}

/// The event walk's sink (module doc). Its `step` depends on `(from, site)` alone (the shared
/// walk's contract): select's [`class_step`], plus [`ext::ANY`] out of `h:any`, plus the re-entry
/// cut ([`EventReach::block`], a walk of one root).
pub struct EventReach<'g> {
    g: &'g SitedGraph,
    nav: &'g [bool],
    universal: Option<NodeIx>,
    /// Per root: its publisher's nodes, for a product root (re-entry).
    own: Vec<Option<HashSet<NodeIx>>>,
    /// The re-entry walk: no site out of these nodes is followed.
    block: Option<HashSet<NodeIx>>,
    /// The nodes a reach of which this sink records anything for (a test, a hidden channel, a
    /// hub, a publisher's node), so every other state costs one look-up, not one per root (code
    /// review r1 P3-5; ENG-125 counted 81.5 M (state, root) pairs for impact on CDO).
    kept: Vec<bool>,
    pub roots: Vec<RootFacts>,
}

impl<'g> EventReach<'g> {
    #[must_use]
    pub fn new(
        g: &'g SitedGraph,
        nav: &'g [bool],
        own: Vec<Option<HashSet<NodeIx>>>,
        block: Option<HashSet<NodeIx>>,
    ) -> EventReach<'g> {
        let mut kept: Vec<bool> = (0..g.node_count() as u32)
            .map(|n| {
                g.flags(n) & (flag::TEST | flag::HUB | flag::UNIVERSAL) != 0
                    || !g.hidden_callers(n).is_empty()
            })
            .collect();
        for &n in own.iter().flatten().flatten() {
            kept[n as usize] = true;
        }
        EventReach {
            g,
            nav,
            universal: g.universal_hub(),
            roots: vec![RootFacts::default(); own.len()],
            own,
            block,
            kept,
        }
    }
}

impl MultiSink for EventReach<'_> {
    fn reach(
        &mut self,
        lane: u32,
        s: WalkState,
        hops: u32,
        _: Via,
        _: Option<WalkState>,
        roots: &[u64],
    ) {
        if !self.kept[s.node as usize] && s.ext & ext::ANY == 0 {
            return;
        }
        let g = self.g;
        let f = g.flags(s.node);
        let hidden = s.ext & ext::ANY == 0 && !g.hidden_callers(s.node).is_empty();
        let named_hub = f & flag::HUB != 0 && f & flag::UNIVERSAL == 0 && s.ext & ext::ANY == 0;
        for k in ones(roots) {
            let r = &mut self.roots[k];
            if s.ext & ext::ANY != 0 {
                r.any_states += 1;
            }
            if f & flag::TEST != 0 {
                let key = (s.node, Class::of(s.ext), Kind::of(&s));
                if r.tests
                    .get(&key)
                    .is_none_or(|b| (s.tier, hops) < (b.0, b.1))
                {
                    r.tests.insert(key, (s.tier, hops, lane));
                }
            }
            if hidden {
                r.hidden.insert(s.node);
            }
            if named_hub {
                r.hubs.insert(s.node);
            }
            if f & flag::UNIVERSAL != 0 {
                r.any = true;
            }
            if self.own[k].as_ref().is_some_and(|p| p.contains(&s.node)) {
                r.reentry = true;
            }
        }
    }

    fn limit(&mut self, root: usize, _: Limit) {
        self.roots[root].limited = true;
    }

    fn step(&mut self, g: &SitedGraph, from: WalkState, site: SiteIx, _: &[u64]) -> Option<u8> {
        if self.block.as_ref().is_some_and(|b| b.contains(&from.node)) {
            return None;
        }
        let bits = class_step(g, self.nav, from, site)?;
        Some(if Some(from.node) == self.universal {
            bits | ext::ANY
        } else {
            bits
        })
    }
}

/// The walk's options: no external callers (a test is in the program), every open site
/// followed, as select's per-root walks. No possible call is (ENG-1222): the answer couldn't tell it
/// from a known one, and the open site beside it reaches the test as `namedOpen`.
fn walk_options(state_budget: usize) -> WalkOptions<'static> {
    WalkOptions {
        assume_no_dependents: true,
        state_budget,
        ..WalkOptions::known_calls()
    }
}

/// One logical root: its lanes and, per lane, the raiser it stands for.
#[derive(Clone, Debug, Default)]
pub struct RootSpec {
    pub publisher: usize,
    pub class: &'static str,
    /// A test-code or dependency root whose raisers only MAY call the publisher (an interface
    /// dispatch, an ambiguous overload): its reaches are conditional (code review r1 P3-3).
    pub inexact: bool,
    pub lanes: Vec<NodeIx>,
    /// Per lane: the raiser's stable id (its display when it has none).
    pub raisers: Vec<String>,
    /// The publisher's nodes, for a product root (re-entry).
    pub own: Option<HashSet<NodeIx>>,
}

/// Walks every root of `specs` at once, then each product root that re-entered its publisher
/// alone with the sites out of the publisher cut (design §5 re-entry: its result replaces the
/// root's whole result). Returns each root's facts and the shared walk's stats.
#[must_use]
pub fn walk_roots(
    g: &SitedGraph,
    specs: &[RootSpec],
    state_budget: usize,
) -> (Vec<RootFacts>, MultiStats) {
    let nav = nav_mask(g);
    let opts = walk_options(state_budget);
    let lanes: Vec<Vec<NodeIx>> = specs.iter().map(|s| s.lanes.clone()).collect();
    let mut sink = EventReach::new(g, &nav, specs.iter().map(|s| s.own.clone()).collect(), None);
    let stats = multi_walk(g, &lanes, &opts, &mut sink);
    let mut facts = sink.roots;
    for (k, spec) in specs.iter().enumerate() {
        if !facts[k].reentry {
            continue;
        }
        let Some(own) = &spec.own else {
            continue;
        };
        let mut again = EventReach::new(g, &nav, vec![None], Some(own.clone()));
        multi_walk(g, std::slice::from_ref(&spec.lanes), &opts, &mut again);
        let mut f = again.roots.pop().expect("one root");
        f.reentry = true;
        facts[k] = f;
    }
    (facts, stats)
}

// ── event-select ────────────────────────────────────────────────────────────

/// One publisher as an event-select part is asked about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublisherAsk {
    /// Its stable ids (every `#if` arm).
    pub arms: Vec<String>,
    /// `(class, stable id)` of each raiser the roots part names.
    pub raisers: Vec<(String, String)>,
}

/// The publishers of `--publisher=<id>` (publisher k by position), `--publisher-arm=<k>:<id>`
/// (another arm of publisher k) and `--raiser=<class>:<k>:<id>` (the line splits on its first two
/// `:`, so the stable id keeps any character; P3-5).
pub fn parse_ask(
    publishers: &[String],
    arms: &[String],
    raisers: &[String],
) -> Result<Vec<PublisherAsk>, String> {
    let mut out: Vec<PublisherAsk> = publishers
        .iter()
        .map(|p| PublisherAsk {
            arms: vec![p.clone()],
            raisers: Vec::new(),
        })
        .collect();
    let index = |k: &str, out: &[PublisherAsk]| -> Result<usize, String> {
        k.parse::<usize>()
            .ok()
            .filter(|&k| k < out.len())
            .ok_or_else(|| format!("tests: no publisher {k} for this argument"))
    };
    for a in arms {
        let (k, id) = a
            .split_once(':')
            .ok_or_else(|| format!("tests: --publisher-arm '{a}': expected <k>:<stableId>"))?;
        let k = index(k, &out)?;
        out[k].arms.push(id.to_string());
    }
    for r in raisers {
        let mut it = r.splitn(3, ':');
        let (Some(class), Some(k), Some(id)) = (it.next(), it.next(), it.next()) else {
            return Err(format!(
                "tests: --raiser '{r}': expected <class>:<k>:<stableId>"
            ));
        };
        if !CLASSES.contains(&class) {
            return Err(format!("tests: --raiser '{r}': unknown class '{class}'"));
        }
        let k = index(k, &out)?;
        out[k].raisers.push((class.to_string(), id.to_string()));
    }
    Ok(out)
}

/// What an event-select part is asked.
pub struct EventSelectArgs<'a> {
    pub publishers: &'a [PublisherAsk],
    pub universe_key: &'a str,
    pub test_app_id: &'a str,
    pub production_app_id: &'a str,
    pub production_stamp: Option<String>,
    pub declared: &'a [(String, String, String)],
    /// The `--raiser` arguments as given (echoed: design §7 step 3).
    pub echo: &'a [String],
    pub state_budget: usize,
}

/// How an event-select part maps stable ids to nodes and back: the graph's own lookup
/// ([`Ids::of`]), or one a hand-built graph's test states (a hand-built graph has no stable ids).
pub struct Ids<'a> {
    pub nodes: &'a dyn Fn(&str) -> Vec<NodeIx>,
    pub id: &'a dyn Fn(NodeIx) -> Option<String>,
}

/// A test node's row key: its stable id, else its display.
fn test_key(g: &SitedGraph, ids: &Ids<'_>, n: NodeIx) -> String {
    (ids.id)(n).unwrap_or_else(|| display(g, n))
}

/// The roots of every publisher of `args` in `g`, with what the part reports per publisher
/// before the walk (presence of each raiser, the raisers found here, the agreement check).
#[allow(clippy::too_many_lines)]
fn plan_roots(
    g: &SitedGraph,
    args: &EventSelectArgs<'_>,
    ids: &Ids<'_>,
) -> (Vec<RootSpec>, Vec<Value>) {
    let primary = g.primary_app();
    let is_production = |n: NodeIx| {
        g.node_app(n).is_some_and(|a| {
            g.app_identity(a)
                .0
                .eq_ignore_ascii_case(args.production_app_id)
        })
    };
    let mut specs: Vec<RootSpec> = Vec::new();
    let mut pre: Vec<Value> = Vec::new();
    for (k, p) in args.publishers.iter().enumerate() {
        let p_nodes: Vec<NodeIx> = p
            .arms
            .iter()
            .flat_map(|a| (ids.nodes)(a.as_str()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let callers = raise_callers(g, &p_nodes);
        let asked: HashSet<&str> = p.raisers.iter().map(|(_, id)| id.as_str()).collect();
        // Per (class, inexact): (lane node, raiser id), deduplicated by node. A test-code or
        // dependency lane whose every site into P is an interface dispatch or an ambiguous
        // overload is inexact (code review r1 P3-3): its own root, so an exact path of the same
        // class is never hidden behind it.
        let mut lanes: BTreeMap<(&'static str, bool), Vec<(NodeIx, String)>> = BTreeMap::new();
        let mut push = |class: &'static str, n: NodeIx, id: String| {
            let inexact = !is_product(class) && callers.get(&n) == Some(&false);
            let l = lanes.entry((class, inexact)).or_default();
            if !l.iter().any(|(x, _)| *x == n) {
                l.push((n, id));
            }
        };
        let mut raisers_out: Vec<Value> = Vec::new();
        let mut agreement: Vec<Value> = Vec::new();
        for (class, id) in &p.raisers {
            let class = CLASSES
                .iter()
                .copied()
                .find(|c| *c == class.as_str())
                .unwrap_or(DEPENDENCY);
            let (nodes, status) = mapped(g, (ids.nodes)(id.as_str()));
            raisers_out.push(json!({"class": class, "stableId": id, "status": status}));
            for &n in &nodes {
                push(class, n, id.clone());
            }
            // Agreement (b) (P2-2, r2 P3-2): an exact product raiser has at least one node with
            // a site into P.
            if class == PRODUCT_EXACT
                && !nodes.is_empty()
                && !nodes.iter().any(|n| callers.contains_key(n))
            {
                agreement.push(json!({"routine": display(g, nodes[0]), "stableId": id,
                                      "problem": "raiser-without-site"}));
            }
        }
        // The raise callers found here: the production app's must be named (agreement (a));
        // the test app's are test code; any other is dependency code.
        let mut found: Vec<Value> = Vec::new();
        // A publisher this universe does not have passes every check (no caller, no
        // agreement failure): its answer here is no answer (code review r1 P3-4).
        if p_nodes.is_empty() {
            agreement.push(
                json!({"routine": p.arms.first(), "stableId": p.arms.first(),
                                  "problem": "publisher-not-in-graph"}),
            );
        }
        for &c in callers.keys() {
            let id = (ids.id)(c);
            if is_production(c) {
                if !id.as_deref().is_some_and(|i| asked.contains(i)) {
                    agreement.push(json!({"routine": display(g, c), "stableId": id,
                                          "problem": "caller-not-a-raiser"}));
                }
                continue;
            }
            let class = if g.node_app(c) == Some(primary) {
                TEST_CODE
            } else {
                DEPENDENCY
            };
            let key = id.clone().unwrap_or_else(|| display(g, c));
            found.push(json!({"class": class, "stableId": id, "routine": display(g, c)}));
            push(class, c, key);
        }
        let own: HashSet<NodeIx> = p_nodes.iter().copied().collect();
        for (class, inexact) in CLASSES.iter().flat_map(|c| [(*c, false), (*c, true)]) {
            let Some(l) = lanes.remove(&(class, inexact)) else {
                continue;
            };
            if l.is_empty() {
                continue;
            }
            specs.push(RootSpec {
                publisher: k,
                class,
                inexact,
                lanes: l.iter().map(|x| x.0).collect(),
                raisers: l.into_iter().map(|x| x.1).collect(),
                own: is_product(class).then(|| own.clone()),
            });
        }
        pre.push(json!({
            "raisers": raisers_out,
            "found": found,
            "agreement": agreement,
        }));
    }
    (specs, pre)
}

/// The event-select part over `g` (module doc): its JSON.
#[must_use]
pub fn event_select(g: &SitedGraph, args: &EventSelectArgs<'_>) -> Value {
    event_select_mapped(
        g,
        args,
        &Ids {
            nodes: &|id| g.nodes_with_stable_id(id),
            id: &|n| g.stable_id(n),
        },
    )
}

/// [`event_select`] with the id mapping given ([`Ids`]).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn event_select_mapped(g: &SitedGraph, args: &EventSelectArgs<'_>, ids: &Ids<'_>) -> Value {
    let primary = g.primary_app();
    let (specs, mut pre) = plan_roots(g, args, ids);
    let (facts, stats) = walk_roots(g, &specs, args.state_budget);
    let key = |n: NodeIx| (object_number(g, n).unwrap_or(i64::MAX), display(g, n));
    let mut publishers: Vec<Value> = Vec::new();
    for (k, mut doc) in pre.drain(..).enumerate() {
        // test key -> (node, reaches)
        let mut tests: BTreeMap<String, (NodeIx, Vec<Value>)> = BTreeMap::new();
        let mut hidden: BTreeSet<(NodeIx, &'static str)> = BTreeSet::new();
        let (mut limited, mut any) = (false, false);
        let mut hubs: BTreeSet<NodeIx> = BTreeSet::new();
        let mut reentry: Vec<&str> = Vec::new();
        let mut any_states = 0usize;
        // A budget stop on a test-code or dependency root: its lists may be short (r1 P3-6).
        let mut limited_other: BTreeSet<&str> = BTreeSet::new();
        for (spec, f) in specs.iter().zip(&facts).filter(|(s, _)| s.publisher == k) {
            any_states += f.any_states;
            if f.limited && !is_product(spec.class) {
                limited_other.insert(spec.class);
            }
            if is_product(spec.class) {
                limited |= f.limited;
                any |= f.any;
                hidden.extend(f.hidden_relevant(g));
                hubs.extend(f.hubs.iter().copied());
                if f.reentry {
                    reentry.push(spec.class);
                }
            }
            for (&(n, class, kind), &(tier, hops, lane)) in &f.tests {
                tests
                    .entry(test_key(g, ids, n))
                    .or_insert_with(|| (n, Vec::new()))
                    .1
                    .push(json!({
                        "class": spec.class,
                        "inexact": spec.inexact,
                        "relation": relation_name(class),
                        "kind": kind.as_str(),
                        "tier": tier_name(tier),
                        "hops": hops,
                        "raiser": spec.raisers.get(lane as usize),
                        "raiserRoutine": spec.lanes.get(lane as usize).map(|&l| display(g, l)),
                    }));
            }
        }
        let mut rows: Vec<(NodeIx, String, Vec<Value>)> =
            tests.into_iter().map(|(id, (n, r))| (n, id, r)).collect();
        rows.sort_by_cached_key(|r| key(r.0));
        doc["tests"] = json!(
            rows.into_iter()
                .map(|(n, id, reaches)| {
                    let app = g.node_app(n).map(|a| g.app_identity(a).1);
                    json!({"stableId": id, "test": display(g, n), "app": app, "reaches": reaches})
                })
                .collect::<Vec<_>>()
        );
        doc["limited"] = json!(limited);
        doc["limitedOther"] = json!(limited_other);
        doc["hidden"] = json!(
            hidden
                .iter()
                .map(|&(n, ch)| {
                    let (class, _, reason) = hidden_class(g, n, ch);
                    json!({"node": display(g, n), "channel": ch, "class": class, "reason": reason})
                })
                .collect::<Vec<_>>()
        );
        doc["openSites"] = json!(hubs.iter().map(|&h| g.node_id(h)).collect::<Vec<_>>());
        doc["anyHub"] = json!(any);
        doc["reentry"] = json!(reentry);
        doc["anyBitStates"] = json!(any_states);
        publishers.push(doc);
    }
    let tests_loaded = (0..g.node_count() as u32)
        .filter(|&n| g.flags(n) & flag::TEST != 0 && g.node_app(n) == Some(primary))
        .count();
    // The sites into `h:any` by `via` (code review r1 P2-1): what the universal hub stands for.
    let mut any_sites: BTreeMap<&'static str, usize> = BTreeMap::new();
    if let Some(u) = g.universal_hub() {
        for &s in g.sites_into(u) {
            *any_sites.entry(g.sites()[s as usize].via()).or_default() += 1;
        }
    }
    // ENG-593: not a site of its own, and `parseErrors` names the file.
    any_sites.remove("codeLost");
    let mut part = json!({
        "schema": SELECT_SCHEMA,
        "version": 1,
        "universe": args.universe_key,
        "testAppId": args.test_app_id,
        "productionSourceStamp": args.production_stamp,
        "testsLoaded": tests_loaded,
        "universalHub": g.universal_hub().is_some_and(|u| !g.sites_into(u).is_empty()),
        "universalHubSites": {"total": any_sites.values().sum::<usize>(), "byVia": any_sites},
        "unresolvedTestCalls": super::select::unresolved_test_calls(g),
        "missingDependencies": super::select::missing_dependencies(g, args.declared),
        "raisersAsked": args.echo,
        // Each publisher's first stable id, by position (r1 P3-7: the parts are read by position).
        "publishersAsked": args.publishers.iter().map(|p| p.arms.first()).collect::<Vec<_>>(),
        "walk": {"roots": specs.len(), "states": stats.states, "peakBytes": stats.peak_bytes},
        "publishers": publishers,
    });
    if let Some(files) = &g.parse_errors {
        part["parseErrors"] = json!(files);
    }
    part
}

/// The event-select part (module doc).
pub struct EventSelectJob<'a> {
    inputs: &'a HandOff,
    universe: TestUniverse,
    publishers: Vec<PublisherAsk>,
    echo: Vec<String>,
    declared: Vec<(String, String, String)>,
    stamp: Option<String>,
}

impl<'a> EventSelectJob<'a> {
    /// The part over the read `inputs` (made with the universe's injected inputs).
    #[must_use]
    pub fn new(
        inputs: &'a HandOff,
        universe: TestUniverse,
        publishers: Vec<PublisherAsk>,
        echo: Vec<String>,
    ) -> EventSelectJob<'a> {
        let read = inputs.get();
        let declared = declared_dependencies(&read);
        let stamp = production_source_stamp(&read, &universe.production_app_id);
        EventSelectJob {
            inputs,
            universe,
            publishers,
            echo,
            declared,
            stamp,
        }
    }
}

impl Job for EventSelectJob<'_> {
    fn name(&self) -> &'static str {
        "tests-select"
    }

    fn demands(&self) -> Vec<ViewDemand> {
        ViewDemand::one(self.inputs, false, false, ViewNeeds::SITED)
    }

    fn resolve(&self, _: SideIx, _: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        unreachable!("the event-select part reads only the sited graph")
    }

    fn compute(&self, _: SideIx, _: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        unreachable!("the event-select part reads only the sited graph")
    }

    fn view_failed(&self, _: SideIx, failure: &ViewFailure) -> Result<SideDoc, JobFailure> {
        Ok(SideDoc::new(Err::<Value, String>(
            failure.target.message("tests"),
        )))
    }

    fn sited(
        &self,
        _: SideIx,
        g: Result<&SitedGraph, &str>,
        _: &crate::engine::l5::digest_cli::ReachWorkers,
    ) -> Result<SideDoc, JobFailure> {
        let g = match g {
            Ok(g) => g,
            Err(e) => {
                return Ok(SideDoc::new(Err::<Value, String>(format!(
                    "tests: the test universe of {} did not build: {e}",
                    self.universe.test_root.display()
                ))));
            }
        };
        let key = self.universe.key();
        let started = std::time::Instant::now();
        let v = event_select(
            g,
            &EventSelectArgs {
                publishers: &self.publishers,
                universe_key: &key,
                test_app_id: &self.universe.test_app_id,
                production_app_id: &self.universe.production_app_id,
                production_stamp: self.stamp.clone(),
                declared: &self.declared,
                echo: &self.echo,
                state_budget: DEFAULT_STATE_BUDGET,
            },
        );
        // §9.2: the event-select phase alone (the walks, not the universe build).
        if std::env::var_os("ALSEM_SELECT_TIMING").is_some() {
            eprintln!(
                "tests-event-select: {} roots, {} states, peak {} bytes, phase {} ms",
                v["walk"]["roots"],
                v["walk"]["states"],
                v["walk"]["peakBytes"],
                started.elapsed().as_millis()
            );
        }
        Ok(SideDoc::new(Ok::<Value, String>(v)))
    }

    fn serialize(&self, doc: Doc) -> JobOutput {
        part_output(doc)
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
