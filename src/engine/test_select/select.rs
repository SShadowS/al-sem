//! **Selection over one test universe** (agent-tasks design §4.4-4.5): the
//! changed roots (StableRoutineIds, resolved in the production universe) are
//! looked up in the test universe's sited graph and walked backwards; the
//! tests the walk reaches are ranked, each root gets its status, and every
//! reason the ranked subset may miss a test is stated.
//!
//! The walk is R0's ([`walk_multi`] once over every mapped root, then
//! [`walk_one`] for a root no test was labelled with, since the multi-source
//! walk labels a state with its NEAREST root only). Nothing per root outlives
//! its walk but the summary this module prints.
//!
//! # Root status (§4.4)
//!
//! - `reached`: at least one test reaches the root.
//! - `no-known-path`: the root is in the graph, no test reaches it, and its
//!   cone is complete: no cap fired and no selection-relevant hidden channel
//!   is in it.
//! - `analysis-incomplete`: no test reaches it and a cap fired or a
//!   selection-relevant hidden channel is in its cone.
//! - `not-in-projection`: no node of the test universe has the stable id.
//! - `not-loaded`: the nodes with the id have no body in the test universe
//!   (symbol-only: the production app was not loaded from source).
//!
//! # Hidden channels (§4.5)
//!
//! A node of a cone with a way to run that no site shows. Every one is
//! **selection-relevant** (it can add test callers no edge shows), with one
//! class the design allows to be covered: a platform-raised table event
//! (`OnAfterModifyEvent` …), covered when every write of that table in the
//! program is an edge into the event. Since F1 (spec
//! `2026-11-06-db-event-subscribers.md`) every record operation on the table
//! raises it through a `tableEvent` edge, so the publisher is flagged only when
//! no such site raises it (a dynamic record op, `RecordRef`, reaches it through
//! the record hub only, which does not clear the flag); then the owner's rule
//! applies: one that cannot be shown covered counts as relevant. The class is printed, with that reason, so the
//! gap is visible rather than folded away.
//!
//! # Dependency-tier sameness (§4.5, Fable f6)
//!
//! A root's through-dependency tests each reach it via a first dependency
//! node on the path (from the root's side: the dependency code that calls
//! back into local code, e.g. a Base Application page). When every such
//! node's own cone, what it may execute (forward, resolved sites only),
//! covers more than half of the graph's nodes, those tests reach nearly
//! everything: `sameness` is set and the answer calls the set broad, saying
//! why (round-3 c07: the rule measures cones, not what the tests are, so it
//! never calls them "not specific to this change"). With more than
//! [`SAMENESS_ENTRIES`] such nodes the check is not made (`viaMeasured:
//! false`).
//!
//! # Every changed routine a test reaches (round-3 c21)
//!
//! A test's `reaches` (the multi-source walk's label) is the root of its
//! shortest path only. Every root has a walk of its own (TLS-53; the r3 L4
//! limit of 128 is gone, see [`select_mapped`]), so `reachesAll` lists every
//! root a test reaches, each with its tier, hops and relation; the released
//! `notExpanded` (always empty) and `reachLimit` (the number of roots) stay,
//! and `reachesComplete` is `false` only when a root's own walk stopped at
//! its state budget (named in `reachCut`). A root's `nearest` test is relation-aware: the
//! first code test in (tier, hops) order, else the first UI-navigation one
//! (`nearestRelation`).
//!
//! Output validation r3 T1, L3: a per-root walk carries the path's relation
//! class in its states, so a test reaches a root by `code` when ANY path is
//! code (with that path's tier and hops), by `UI navigation` only when every
//! path opens a page, and as a candidate (`candidate: "runtime-editable"`)
//! only when every UI path takes a page lifecycle into a record trigger the
//! page may block at runtime ([`SitedGraph::is_ui_candidate`]).
//!
//! Round-4 c28: a test's printed `path` is its shortest, which can open a
//! page while another path reaches a changed routine by code calls (the
//! test then counts as code, by its `reachesAll`). For such a test the
//! per-root walks keep their code path, and the row carries the best one
//! (`codePath`, `codePathTier`, `codePathHops`), so the answer shows a code
//! path under a code test.
//!
//! ENG-1222: which way a test is shown and counted by depends on the answer's
//! tiers ([`Way`]), so a row carries the best of each kind: `otherWay` and
//! `otherCodePath` (known beside possible), and `ways` in a `reachesAll`
//! entry with more than one (a code path through a hub does not make a test a
//! code test on a local path).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use super::render::TierPick;
use super::way::{CODE_PATH, NEAREST, REACH, Way};
use crate::program::impact_graph::reverse::{
    ConeVisitor, HiddenChannel, NodeIx, SiteIx, Tier, Via, WalkOptions, WalkScratch, WalkState,
    walk_multi,
};
use crate::program::impact_graph::sited::{SitedGraph, flag};
use crate::program::node::ObjKey;

/// The select part's schema name and version.
pub const SCHEMA: &str = "al-sem.tests-select";
pub const VERSION: u32 = 1;

/// The most dependency entry nodes whose cones the sameness check measures
/// per root; with more, the check is not made (and says so).
const SAMENESS_ENTRIES: usize = 16;

/// The per-root walk's consumer bits ([`WalkState::ext`]): the path took a
/// UI-navigation step (a page the path opens), and a candidate one (a page
/// lifecycle into a record trigger the page may block, [`SitedGraph::is_ui_candidate`]).
pub(crate) mod ext {
    pub const NAV: u8 = 1;
    pub const CANDIDATE: u8 = 2;
    /// ENG-255 (`tests --events`): the path stepped out of the universal hub
    /// `h:any`, so a path below it and a path over a named hub are two states.
    pub const ANY: u8 = 4;
    /// ENG-1222: the path took a call that isn't decided, into an own procedure it may run
    /// ([`super::SitedGraph::is_possible_call`]).
    pub const POSSIBLE: u8 = 8;
}

/// Whether a state's path is only possible: it took a possible call ([`ext::POSSIBLE`]) and no hub.
fn is_possible(s: &WalkState) -> bool {
    s.ext & ext::POSSIBLE != 0 && s.tier != Tier::OnlyOpen
}

/// The best way of a test in its best tier, of its best that isn't possible and its best that is: the
/// test counts in that tier, and the way is possible only where no known one has the tier.
fn in_best_tier<T: Copy>(ways: ByCertainty<(WalkState, u32, T)>) -> (WalkState, u32, T) {
    (ways.into_iter().flatten())
        .min_by_key(|(s, hops, _)| (s.tier, is_possible(s), *hops))
        .expect("a reached test has a way")
}

/// A reach's relation class, best first: a code path, an established
/// UI-navigation path, a path whose only UI step is a candidate (output
/// validation r3 L3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Class {
    Code,
    Navigation,
    Candidate,
}

impl Class {
    pub(crate) fn of(ext: u8) -> Class {
        if ext & ext::CANDIDATE != 0 {
            Class::Candidate
        } else if ext & ext::NAV != 0 {
            Class::Navigation
        } else {
            Class::Code
        }
    }

    pub(crate) fn relation(self) -> &'static str {
        match self {
            Class::Code => crate::engine::vocab::RELATION_CODE,
            _ => crate::engine::vocab::RELATION_NAVIGATION,
        }
    }

    /// The `candidate` value of a reach in this class.
    pub(super) fn candidate(self) -> Option<&'static str> {
        (self == Class::Candidate).then_some(RUNTIME_EDITABLE)
    }
}

/// The `candidate` value of a reach whose only UI step is a page a runtime
/// `Editable(…)` setter may make editable (output validation r3 L3).
pub const RUNTIME_EDITABLE: &str = "runtime-editable";

/// The best way that isn't only possible (known, else over a hub), and the best that is.
type ByCertainty<T> = [Option<T>; 2];

/// The walk's visitor: per state its parent and root label, every hidden
/// node, every test's best state.
#[derive(Default)]
struct Sel {
    parent: HashMap<WalkState, WalkState>,
    hidden: BTreeMap<NodeIx, BTreeSet<&'static str>>,
    universal: bool,
    /// Per test node its best ways, as (state, hops, root label): which of them an answer takes depends
    /// on its tiers ([`Way::shown`]).
    tests: HashMap<NodeIx, ByCertainty<(WalkState, u32, u32)>>,
    /// With [`Sel::classes`]: the same per (test node, relation class), as (state, hops).
    by_class: HashMap<(NodeIx, Class), ByCertainty<(WalkState, u32)>>,
    /// Whether the walk tracks the relation class in its states (the
    /// per-root walks: a test reaches a root by code when ANY path is code,
    /// output validation r3 T1).
    classes: bool,
    /// The nodes that are a page the path opens ([`super::render::is_navigation_hop`]).
    nav_nodes: std::sync::Arc<Vec<bool>>,
    limited: bool,
    /// A per-root status walk: it stops (through the walk's cancellation)
    /// once a test is reached, and a cap is then not a limit.
    stop_at_test: bool,
    found_test: std::rc::Rc<std::cell::Cell<bool>>,
    test_flagged: Vec<bool>,
}

impl ConeVisitor for Sel {
    fn reach(&mut self, root: u32, s: WalkState, hops: u32, _: Via, from: Option<WalkState>) {
        if let Some(f) = from {
            self.parent.insert(s, f);
        }
        if self.test_flagged[s.node as usize] {
            // After a possible way, or one over the hub beside it, the walk goes on: a known one may
            // follow.
            self.found_test
                .set(self.found_test.get() || !(is_possible(&s) || s.tier == Tier::OnlyOpen));
            let certainty = usize::from(is_possible(&s));
            let best = &mut self.tests.entry(s.node).or_default()[certainty];
            if best.is_none_or(|b| (s.tier, hops) < (b.0.tier, b.1)) {
                *best = Some((s, hops, root));
            }
            if self.classes {
                let k = (s.node, Class::of(s.ext));
                let best = &mut self.by_class.entry(k).or_default()[certainty];
                if best.is_none_or(|b| (s.tier, hops) < (b.0.tier, b.1)) {
                    *best = Some((s, hops));
                }
            }
        }
    }
    fn hidden(&mut self, _: u32, n: NodeIx, ch: HiddenChannel) {
        match ch {
            HiddenChannel::Universal => self.universal = true,
            HiddenChannel::Flag(f) => {
                self.hidden.entry(n).or_default().insert(f);
            }
        }
    }
    /// A test cannot raise a control add-in's event: a `TestPage` hosts no
    /// add-in, and no AL statement raises one (round-1 c21). The page-run
    /// path into such a trigger (`via: clientEvent`) is a user's client's,
    /// so a test walk does not follow it; impact's walk does.
    ///
    /// With [`Sel::classes`], a step onto a page the path opens sets
    /// [`ext::NAV`], and a candidate page-lifecycle site sets
    /// [`ext::CANDIDATE`] too, so a test reached by a code path and by a
    /// UI-navigation path is two states (output validation r3 T1, L3).
    fn step(&mut self, g: &SitedGraph, from: WalkState, site: SiteIx) -> Option<u8> {
        if !self.classes {
            return (g.sites()[site as usize].via() != "clientEvent")
                .then(|| from.ext | possible_bit(g, site));
        }
        class_step(g, &self.nav_nodes, from, site)
    }
    fn limit(&mut self, l: crate::program::impact_graph::reverse::Limit) {
        let ours = self.stop_at_test
            && self.found_test.get()
            && l == crate::program::impact_graph::reverse::Limit::Cancelled;
        if !ours {
            self.limited = true;
        }
    }
}

impl Sel {
    fn new(g: &SitedGraph, stop_at_test: bool) -> Sel {
        Sel {
            stop_at_test,
            test_flagged: (0..g.node_count() as u32)
                .map(|n| g.flags(n) & flag::TEST != 0)
                .collect(),
            ..Sel::default()
        }
    }

    /// A per-root walk that tracks each test's relation class
    /// ([`Sel::classes`]).
    fn with_classes(g: &SitedGraph, nav_nodes: &std::sync::Arc<Vec<bool>>) -> Sel {
        Sel {
            classes: true,
            nav_nodes: std::sync::Arc::clone(nav_nodes),
            ..Sel::new(g, false)
        }
    }

    /// Whether the cone holds a selection-relevant hidden channel, also behind an undecided call
    /// (ENG-1205), or the universal hub.
    fn relevant_hidden(&self, g: &SitedGraph) -> bool {
        self.universal
            || (self.hidden.iter()).any(|(&n, chs)| chs.iter().any(|c| hidden_class(g, n, c).1))
    }

    /// The path of `s` back to its root: `s`'s node first.
    fn path(&self, s: WalkState) -> Vec<NodeIx> {
        let mut out = vec![s.node];
        let mut at = s;
        while let Some(p) = self.parent.get(&at) {
            out.push(p.node);
            at = *p;
            if out.len() > 256 {
                break;
            }
        }
        out
    }
}

/// The per-root walk's step (one rule for [`Sel`] and ENG-255's event walk,
/// which needs it to depend on `(from, site)` alone): a control add-in's
/// event trigger is not followed (`clientEvent`, [`Sel::step`]); a step onto
/// a page the path opens sets [`ext::NAV`], a candidate page-lifecycle site
/// [`ext::CANDIDATE`] too, a possible call [`ext::POSSIBLE`]; every bit of `from` is kept.
pub(crate) fn class_step(
    g: &SitedGraph,
    nav_nodes: &[bool],
    from: WalkState,
    site: SiteIx,
) -> Option<u8> {
    let st = &g.sites()[site as usize];
    if st.via() == "clientEvent" {
        return None;
    }
    let mut bits = from.ext | possible_bit(g, site);
    if nav_nodes.get(st.from as usize).copied().unwrap_or(false) {
        bits |= ext::NAV;
    }
    if g.is_ui_candidate(site) {
        bits |= ext::NAV | ext::CANDIDATE;
    }
    Some(bits)
}

fn possible_bit(g: &SitedGraph, site: SiteIx) -> u8 {
    if g.is_possible_call(site) {
        ext::POSSIBLE
    } else {
        0
    }
}

/// A node's printed name: the one routine display (output validation V3,
/// §2.1, §2.2: `Codeunit "CDO Telemetry"::UpdateLastUpload`, a field
/// trigger with its field, an overloaded name with its parameter types, a
/// dependency object by name with its number), from the graph node's
/// declared names; the graph's key otherwise.
#[must_use]
pub fn display(g: &SitedGraph, n: NodeIx) -> String {
    if let Some(d) = crate::engine::l5::routine_rollup::graph_display_local(g, n) {
        return d;
    }
    match (g.local_name(n), g.routine_object(n)) {
        (Some(l), Some(o)) => format!(
            "{} {}::{}",
            crate::program::graphify_export::object_kind_str(o.kind),
            l.object,
            l.routine
        ),
        // An object node (its run or lifecycle): `Codeunit Name`.
        (Some(l), None) if l.routine.is_empty() => {
            let d = g.display(n);
            let kind = d.split(' ').next().unwrap_or("");
            format!("{kind} {}", l.object)
        }
        _ => g.display(n),
    }
}

/// A path hop's name (agent-tasks §12.1, output validation F9, V3 §2.1):
/// [`display`], which prints an overloaded name's parameter types, so two
/// overloads on one path never print alike.
fn path_name(g: &SitedGraph, n: NodeIx) -> String {
    display(g, n)
}

pub(crate) fn object_number(g: &SitedGraph, n: NodeIx) -> Option<i64> {
    match g.routine_object(n)?.key {
        ObjKey::Id(i) => Some(i),
        ObjKey::Name(_) => None,
    }
}

/// A hidden channel's class and whether it is selection-relevant (see the
/// module doc).
pub(crate) fn hidden_class(
    g: &SitedGraph,
    n: NodeIx,
    ch: &str,
) -> (&'static str, bool, &'static str) {
    match ch {
        "unraisedPublisher" if g.is_platform_publisher(n) => (
            "platform-table-event",
            true,
            "a platform-raised table event no record operation in the graph raises: its \
             table's writes are outside the loaded code, so it is not shown covered",
        ),
        "unraisedPublisher" => (
            "unraised-publisher",
            true,
            "a publisher no site raises: its raiser may be a test no edge shows",
        ),
        "unboundSubscriber" => (
            "unbound-subscriber",
            true,
            "a subscriber no event edge reaches: its publisher may be raised by a test",
        ),
        "expressionCaller" => (
            "expression-caller",
            true,
            "an expression al-sem does not follow (a page field's source, a property value, an \
             `#if` arm or an array index it does not read) may call it, and no call site shows that",
        ),
        // `unmodeledRecordTrigger` is no longer emitted (ENG-15 closed F5).
        _ => ("other", true, "a way to run no site shows"),
    }
}

pub(crate) fn tier_name(t: Tier) -> &'static str {
    match t {
        Tier::Local => "local",
        Tier::ThroughDependency => "throughDependency",
        Tier::OnlyOpen => "onlyOpen",
    }
}

/// The tier of a [`tier_name`]. An answer without one (a hand-built part) means a local way.
pub(crate) fn tier_of(name: &str) -> Tier {
    match name {
        "local" | "" => Tier::Local,
        // Schema 3 and the summary say it in their own word.
        "throughDependency" | "via-dependency" => Tier::ThroughDependency,
        _ => Tier::OnlyOpen,
    }
}

/// The relation of a path (test first, then toward the root), by the
/// renderer's own rule ([`super::render::is_navigation_hop`]); a node's
/// answer is cached in `nav`.
fn path_relation(g: &SitedGraph, path: &[NodeIx], nav: &mut HashMap<NodeIx, bool>) -> &'static str {
    let opens = path.iter().skip(1).any(|&n| {
        *nav.entry(n)
            .or_insert_with(|| super::render::is_navigation_hop(&path_name(g, n)))
    });
    if opens {
        crate::engine::vocab::RELATION_NAVIGATION
    } else {
        crate::engine::vocab::RELATION_CODE
    }
}

/// The class of a path (test first, then toward the root).
fn path_class(g: &SitedGraph, path: &[NodeIx], nav: &mut HashMap<NodeIx, bool>) -> Class {
    if path_relation(g, path, nav) == crate::engine::vocab::RELATION_CODE {
        Class::Code
    } else if path_candidate(g, path) {
        Class::Candidate
    } else {
        Class::Navigation
    }
}

/// The nodes that are a page a path opens, by [`path_relation`]'s rule: an
/// object node (a routine's display always names its routine) whose display
/// is a bare page.
pub(crate) fn nav_mask(g: &SitedGraph) -> Vec<bool> {
    (0..g.node_count() as u32)
        .map(|n| {
            g.routine_object(n).is_none() && super::render::is_navigation_hop(&path_name(g, n))
        })
        .collect()
}

/// Whether a path (test first, then toward the root) takes a candidate UI
/// step: two consecutive nodes joined only by candidate page-lifecycle sites
/// ([`SitedGraph::is_ui_candidate`], output validation r3 L3).
fn path_candidate(g: &SitedGraph, path: &[NodeIx]) -> bool {
    path.windows(2).any(|w| {
        let mut joining = g
            .sites_into(w[1])
            .iter()
            .filter(|&&s| g.sites()[s as usize].from == w[0])
            .peekable();
        joining.peek().is_some() && joining.all(|&s| g.is_ui_candidate(s))
    })
}

/// ENG-1222: the entries of a path that only a possible call leads to. `took`: whether the walk took such
/// a call on it. If not there is none, and ENG-1258: no look at every caller of each step for that.
fn possible_entries(g: &SitedGraph, path: &[NodeIx], took: bool) -> Vec<usize> {
    let entries = || (1..path.len()).filter(|&i| g.only_possible_calls(path[i - 1], path[i]));
    debug_assert!(took || entries().next().is_none(), "a possible step unseen");
    if took {
        entries().collect()
    } else {
        Vec::new()
    }
}

fn class_of(s: &WalkState) -> &'static str {
    if s.tier == Tier::OnlyOpen {
        "dynamic"
    } else if is_possible(s) {
        "possible"
    } else if s.crossed_event {
        "event"
    } else {
        "direct"
    }
}

/// The most threads the per-root walks run on at once: each walk keeps its
/// states until its summary is taken, so this bounds the select part's
/// transient memory.
const WALK_THREADS: usize = 8;

/// The first dependency node of a path from the root's side (the
/// dependency code that calls back into local code, §4.5).
fn first_dependency_node(g: &SitedGraph, path: &[NodeIx]) -> Option<NodeIx> {
    path.iter()
        .rev()
        .find(|&&n| g.flags(n) & flag::LOCAL == 0)
        .copied()
}

/// A test's best ways to one root: not possible (known, else over a hub) and possible, each as
/// one per [`Class`], in its order.
pub(crate) type RootWays = [[Option<Way>; 3]; 2];

/// A test's path that calls only, with the way it is.
type CodePath = (Way, Vec<NodeIx>);

/// What a root's own walk leaves once its states are dropped (output
/// validation r3 L4: the walks run in parallel, then the roots are
/// summarized in order).
pub(crate) struct RootWalk {
    /// The root's tests, (node, tier, hops, state), in (tier, hops, codeunit,
    /// name) order.
    pub(crate) mine: Vec<(NodeIx, Tier, u32, WalkState)>,
    /// Per test of `mine`: its best ways to this root, by calls, over an
    /// established page and over a candidate one (L3). The one it counts by
    /// depends on the answer's tiers ([`Way::counted`]; round-4 c28).
    pub(crate) ways: Vec<RootWays>,
    /// A cap fired, or a selection-relevant hidden channel is in the cone.
    pub(crate) incomplete: bool,
    /// TLS-53: the walk stopped at its state budget, so `mine` may miss tests
    /// (and code paths) of this root: its reach inventory is incomplete.
    pub(crate) limited: bool,
    /// Per through-dependency test of `mine`, in order: the first dependency
    /// node of its path.
    via: Vec<Option<NodeIx>>,
    /// Round-4 c28: per test of `wanted` (a test that an answer may show by a
    /// path that opens a page) its best code path to this root, so a test
    /// counted as code shows a code path, not only its UI one.
    code_paths: Vec<(NodeIx, CodePath)>,
}

impl RootWalk {
    pub(crate) fn of(
        g: &SitedGraph,
        nodes: &[NodeIx],
        nav_nodes: &std::sync::Arc<Vec<bool>>,
        wanted: &HashSet<NodeIx>,
        state_budget: usize,
    ) -> RootWalk {
        let opts = WalkOptions {
            assume_no_dependents: true,
            state_budget,
            ..WalkOptions::with_possible_calls()
        };
        let mut own = Sel::with_classes(g, nav_nodes);
        let mut scratch = WalkScratch::default();
        walk_multi(g, nodes, &opts, &mut scratch, &mut own);
        let key = |n: NodeIx| (object_number(g, n).unwrap_or(i64::MAX), display(g, n));
        let mut mine: Vec<(NodeIx, Tier, u32, WalkState)> = own
            .tests
            .iter()
            .map(|(&n, &ways)| {
                let (s, h, _) = in_best_tier(ways);
                (n, s.tier, h, s)
            })
            .collect();
        mine.sort_by_cached_key(|a| (a.1, a.2, key(a.0)));
        let in_class = |n: NodeIx, c: Class, certainty: usize| -> Option<(Way, WalkState)> {
            let (s, h) = own.by_class.get(&(n, c))?[certainty]?;
            Some((Way::new(is_possible(&s), s.tier, c, h), s))
        };
        let ways = mine
            .iter()
            .map(|x| {
                [0, 1].map(|certainty| {
                    [Class::Code, Class::Navigation, Class::Candidate]
                        .map(|c| in_class(x.0, c, certainty).map(|(w, _)| w))
                })
            })
            .collect();
        let via = mine
            .iter()
            .filter(|x| x.1 == Tier::ThroughDependency)
            .map(|x| first_dependency_node(g, &own.path(x.3)))
            .collect();
        let code_paths = mine
            .iter()
            .filter(|x| wanted.contains(&x.0))
            .flat_map(|x| [0, 1].map(|certainty| (x.0, in_class(x.0, Class::Code, certainty))))
            .filter_map(|(n, best)| best.map(|(way, s)| (n, (way, own.path(s)))))
            .collect();
        RootWalk {
            incomplete: own.limited || own.relevant_hidden(g),
            limited: own.limited,
            mine,
            ways,
            via,
            code_paths,
        }
    }
}

/// What the select part is asked.
pub struct SelectArgs<'a> {
    /// The changed roots, StableRoutineIds, in the production part's order.
    pub roots: &'a [String],
    pub universe_key: &'a str,
    pub test_app_id: &'a str,
    pub production_app_id: &'a str,
    /// The production stamp of the bytes this universe consumed.
    pub production_stamp: Option<String>,
    /// The test app's declared dependencies `(id, name, publisher)`.
    pub declared: &'a [(String, String, String)],
    /// Production routines to probe apart (impact's nearest tested caller):
    /// whether this universe has each and whether a test reaches it. They
    /// never join the selection.
    pub probes: &'a [String],
}

/// One probe's answer: `not-in-projection`, `not-loaded`, `reached` (with
/// its nearest test) or `not-reached`.
fn probe(g: &SitedGraph, id: &str, opts: &WalkOptions<'_>) -> Value {
    let all = g.nodes_with_stable_id(id);
    let nodes: Vec<NodeIx> = all
        .iter()
        .copied()
        .filter(|&n| g.flags(n) & flag::SYMBOL_ONLY == 0)
        .collect();
    if nodes.is_empty() {
        let st = if all.is_empty() {
            "not-in-projection"
        } else {
            "not-loaded"
        };
        return json!({"stableId": id, "status": st});
    }
    probe_nodes(g, id, &nodes, opts)
}

fn probe_nodes(g: &SitedGraph, id: &str, nodes: &[NodeIx], opts: &WalkOptions<'_>) -> Value {
    let mut own = Sel::new(g, true);
    let found = std::rc::Rc::clone(&own.found_test);
    let stop = move || found.get();
    let o = WalkOptions {
        cancel: Some(&stop),
        ..*opts
    };
    let mut s2 = WalkScratch::default();
    walk_multi(g, nodes, &o, &mut s2, &mut own);
    let mut nav = HashMap::new();
    let best = own
        .tests
        .iter()
        .filter_map(|(&n, ways)| {
            let mut of = |b: (WalkState, u32, u32)| {
                let class = path_class(g, &own.path(b.0), &mut nav);
                Way::new(is_possible(&b.0), b.0.tier, class, b.1)
            };
            let ways = ways.map(|b| b.map(&mut of));
            Some((Way::shown(ways.into_iter().flatten(), TierPick::All)?, n))
        })
        .min_by_key(|&(way, n)| (way.order_probe(), display(g, n)));
    match best {
        Some((way, n)) => {
            let mut v = json!({"stableId": id, "status": "reached", "nearest": display(g, n)});
            way.put(&mut v, &NEAREST);
            v
        }
        None => json!({"stableId": id, "status": "not-reached"}),
    }
}

/// The **direct callers** of routine node `r` in the sited graph, as
/// explain's `callers:` line counts them (agent-tasks R0-3): every routine
/// with a direct or interface call (`Sync`), an object run (`Run`) or a
/// record operation firing the trigger (`TriggerOf`) into `r`; and, when
/// `r` is a trigger a run of its object runs (`Lifecycle`: a codeunit's
/// `OnRun`, a page's or report's lifecycle triggers and the same triggers of
/// its extensions, [`crate::program::impact_graph::reverse::object_run_reaches`]),
/// every routine that runs that object (the model's calls
/// map `Codeunit.Run` straight to `OnRun`; the sited graph goes through the
/// object node). Only call sites the model has count (`via` call,
/// interface, run, implicitTrigger): a rule's edge (`declaredRunnable`, a
/// test's TestPage variable) is no call. Not callers: an event's publisher (a subscriber is
/// dispatched, not called), a background start (a `Background` site, F3: the
/// target runs in its own session, and the model's calls do not carry it;
/// the walks over the graph still reach the starter), a test's handler list, open sites, `r` itself,
/// hubs, and a page action's `OnAction` trigger (page actions are counted
/// apart, explain's F16j; a page's other triggers are callers). One more than explain's: a possible
/// caller ([`SitedGraph::is_possible_call`]), which the reader marks (ENG-1222).
#[must_use]
pub fn direct_callers(g: &SitedGraph, r: NodeIx) -> BTreeSet<NodeIx> {
    use crate::program::impact_graph::sited::Boundary;
    // A page action's `OnAction` trigger on a page or page extension
    // (explain's F16j: counted under page actions). A page's other triggers
    // (`OnOpenPage`, a field's `OnValidate`, …) are callers.
    let is_page_trigger = |n: NodeIx| {
        matches!(
            g.nodes.get(n as usize),
            Some(crate::program::impact_graph::project::Key::Routine(id))
                if matches!(
                    id.object.kind,
                    al_syntax::ir::ObjectKind::Page | al_syntax::ir::ObjectKind::PageExtension
                ) && id.enclosing_member_lc.is_some()
                    && id.name_lc.as_str() == "onaction"
        ) && g.local_name(n).is_some_and(|l| l.trigger)
    };
    let mut out = BTreeSet::new();
    let add = |n: NodeIx, out: &mut BTreeSet<NodeIx>| {
        if n != r
            && g.flags(n) & flag::HUB == 0
            && g.routine_object(n).is_some()
            && !is_page_trigger(n)
        {
            out.insert(n);
        }
    };
    // Whether a run of `r`'s object runs `r` (the resolver's own rule: a
    // codeunit's `OnRun`, a page's or report's lifecycle triggers, and those
    // of a page or report extension).
    let run_reaches = crate::program::impact_graph::reverse::object_run_reaches(g, r);
    for &s in g.sites_into(r) {
        let site = &g.sites()[s as usize];
        let from_routine = g.routine_object(site.from).is_some();
        // A call site the model has: not a rule's edge (`declaredRunnable`,
        // a TestPage variable; `hubExpansion`, `coverageMiss`, …).
        let called = |s: &crate::program::impact_graph::sited::Site| {
            matches!(s.via(), "call" | "interface" | "run" | "implicitTrigger")
        };
        match site.boundary {
            Boundary::Sync | Boundary::Run | Boundary::TriggerOf { .. }
                if from_routine && called(site) =>
            {
                add(site.from, &mut out);
            }
            // An object running its trigger: whoever runs the object, or
            // (ENG-828) a page showing it as a part, transitively.
            Boundary::Lifecycle if !from_routine && run_reaches => {
                let mut pages = vec![site.from];
                let mut seen = BTreeSet::from([site.from]);
                while let Some(p) = pages.pop() {
                    for &t in g.sites_into(p) {
                        let into = &g.sites()[t as usize];
                        if into.boundary == Boundary::Run && called(into) {
                            add(into.from, &mut out);
                        } else if into.via() == "part" && seen.insert(into.from) {
                            pages.push(into.from);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The graph's forward adjacency over resolved sites (no open site), built
/// once per select call that needs it: `to[off[n]..off[n + 1]]`.
struct Forward {
    off: Vec<u32>,
    to: Vec<u32>,
}

impl Forward {
    fn of(g: &SitedGraph) -> Forward {
        let n = g.node_count();
        let mut off = vec![0u32; n + 1];
        // Nor a possible call (ENG-1222): what it runs isn't known.
        let kept = || {
            (g.sites().iter().zip(0u32..))
                .filter(|&(s, i)| {
                    s.boundary != crate::program::impact_graph::sited::Boundary::Open
                        && !g.is_possible_call(i)
                })
                .map(|(s, _)| s)
        };
        for s in kept() {
            off[s.from as usize + 1] += 1;
        }
        for i in 0..n {
            off[i + 1] += off[i];
        }
        let mut fill = off.clone();
        let mut to = vec![0u32; off[n] as usize];
        for s in kept() {
            let slot = &mut fill[s.from as usize];
            to[*slot as usize] = s.to;
            *slot += 1;
        }
        Forward { off, to }
    }

    /// The distinct nodes `n` may execute (its forward cone, `n` included).
    fn cone(&self, n: NodeIx) -> usize {
        let mut seen: HashSet<NodeIx> = HashSet::from([n]);
        let mut queue = vec![n];
        while let Some(x) = queue.pop() {
            let (a, b) = (
                self.off[x as usize] as usize,
                self.off[x as usize + 1] as usize,
            );
            for &y in &self.to[a..b] {
                if seen.insert(y) {
                    queue.push(y);
                }
            }
        }
        seen.len()
    }
}

/// The unresolved calls the universe's test code makes, one per call site
/// (caller node, the site's unit, line and column).
pub(crate) fn unresolved_test_calls(g: &SitedGraph) -> usize {
    // (caller node, its site's (unit, line, column)): one per call site.
    type SiteKey = (NodeIx, Option<(u32, u32, u32)>);
    let primary = g.primary_app();
    let mut unresolved: BTreeSet<SiteKey> = BTreeSet::new();
    for s in g.sites() {
        if s.via() == "unresolved"
            && g.node_app(s.from) == Some(primary)
            && g.flags(s.from) & flag::HUB == 0
        {
            unresolved.insert((
                s.from,
                s.anchor.map(|a| (a.unit, a.start_line, a.start_col)),
            ));
        }
    }
    unresolved.len()
}

/// The test app's declared dependencies `(id, name, publisher)` the
/// universe did not load.
pub(crate) fn missing_dependencies(
    g: &SitedGraph,
    declared: &[(String, String, String)],
) -> Vec<Value> {
    let missing = |id: &str| {
        (g.apps_not_loaded.iter()).any(|a| {
            a["appId"]
                .as_str()
                .is_some_and(|x| x.eq_ignore_ascii_case(id))
        })
    };
    declared
        .iter()
        .filter(|(id, _, _)| missing(id))
        .map(|(id, name, publisher)| json!({"id": id, "name": name, "publisher": publisher}))
        .collect()
}

/// Select over `g` (see the module doc): the select part's JSON.
#[must_use]
pub fn select(g: &SitedGraph, args: &SelectArgs<'_>) -> Value {
    // Each root's nodes.
    let mapped: Vec<Vec<NodeIx>> = args
        .roots
        .iter()
        .map(|id| {
            g.nodes_with_stable_id(id)
                .into_iter()
                .filter(|&n| g.flags(n) & flag::SYMBOL_ONLY == 0)
                .collect()
        })
        .collect();
    select_mapped(g, args, &mapped)
}

/// [`select`] once each root's nodes are known (`mapped[i]` for
/// `args.roots[i]`; a hand-built graph's tests state them directly).
///
/// Every root's tests come from a walk of its own, run in parallel
/// ([`WALK_THREADS`]): exact per root, where the multi-source walk's labels
/// name only each test's nearest root. Output validation r3 L4 capped these
/// walks at 128 roots and filled the rest from the labels; TLS-53 removed the
/// cap. Measured on CDO (2026-11-14, `release-fast`, `alsem tests --file …`,
/// the select phase via `ALSEM_SELECT_TIMING`, median of 3 after one warm-up,
/// load average 13-20 from other work, so indicative): 156 roots 1,031 ms
/// with the cap and 1,078 ms without, 363 roots 1,251 and 1,904 ms, 690
/// roots 1,944 and 3,659 ms; peak RSS 3.30-3.37 GB on both sides at every
/// size; the whole command 33.6 s and 35.6 s at 690 roots. The selected tests
/// were the same; past the 128th root the capped answer had no per-root
/// nearest test (562 of 690 at 690 roots).
pub(super) fn select_mapped(
    g: &SitedGraph,
    args: &SelectArgs<'_>,
    mapped: &[Vec<NodeIx>],
) -> Value {
    select_mapped_with(
        g,
        args,
        mapped,
        crate::program::impact_graph::reverse::DEFAULT_STATE_BUDGET,
    )
}

/// [`select_mapped`] with each per-root walk's state budget (a test sets a
/// small one to reach the budget stop).
fn select_mapped_with(
    g: &SitedGraph,
    args: &SelectArgs<'_>,
    mapped: &[Vec<NodeIx>],
    root_budget: usize,
) -> Value {
    let primary = g.primary_app();
    let tests_loaded = (0..g.node_count() as u32)
        .filter(|&n| g.flags(n) & flag::TEST != 0 && g.node_app(n) == Some(primary))
        .count();
    // The walk's roots (node -> root index).
    let mut walk_roots: Vec<NodeIx> = Vec::new();
    let mut label_root: Vec<usize> = Vec::new();
    for (i, nodes) in mapped.iter().enumerate() {
        for &n in nodes {
            walk_roots.push(n);
            label_root.push(i);
        }
    }
    let opts = WalkOptions {
        assume_no_dependents: true,
        ..WalkOptions::with_possible_calls()
    };
    let mut scratch = WalkScratch::default();
    let mut sel = Sel::new(g, false);
    let stats = walk_multi(g, &walk_roots, &opts, &mut scratch, &mut sel);
    // Ranked tests (tier, hops, codeunit number, name, and the node: two apps can each have a test
    // of the same number and name, ENG-1271).
    let mut tests: Vec<(NodeIx, Tier, u32, WalkState, usize)> = sel
        .tests
        .iter()
        .map(|(&n, &ways)| {
            let (s, h, l) = in_best_tier(ways);
            (n, s.tier, h, s, label_root[l as usize])
        })
        .collect();
    let key = |n: NodeIx| (object_number(g, n).unwrap_or(i64::MAX), display(g, n), n);
    tests.sort_by_cached_key(|a| (a.1, a.2, key(a.0)));
    // The cone's hidden nodes, also those behind an undecided call: no tier lists what runs them
    // (ENG-1205).
    let hidden: Vec<Value> = (sel.hidden.iter())
        .flat_map(|(&n, chs)| chs.iter().map(move |&c| (n, c)))
        .map(|(n, ch)| {
            let (class, relevant, reason) = hidden_class(g, n, ch);
            json!({"node": display(g, n), "nodeId": g.node_id(n), "channel": ch,
                   "class": class, "selectionRelevant": relevant, "reason": reason})
        })
        .collect();
    // Roots.
    let mut roots_out = Vec::with_capacity(args.roots.len());
    let mut forward: Option<Forward> = None;
    let mut cone_size: HashMap<NodeIx, usize> = HashMap::new();
    let mut nav: HashMap<NodeIx, bool> = HashMap::new();
    let nav_nodes = std::sync::Arc::new(nav_mask(g));
    // Round-4 c28: the tests that an answer may show by a path that opens a
    // page; the per-root walks keep their code paths.
    let nav_printed: HashSet<NodeIx> = (sel.tests.iter())
        .filter(|(_, ways)| {
            (ways.iter().flatten()).any(|b| path_class(g, &sel.path(b.0), &mut nav) != Class::Code)
        })
        .map(|(&n, _)| n)
        .collect();
    // Every root gets a walk of its own, run in parallel (each walk is
    // independent and only its summary outlives it). TLS-53 removed the
    // r3 L4 limit of 128 such walks ([`select_mapped`]'s doc has the cost).
    let mut walks: Vec<Option<RootWalk>> = {
        use rayon::prelude::*;
        let expanded = args.roots.len();
        let one = |i: usize| {
            (!mapped[i].is_empty())
                .then(|| RootWalk::of(g, &mapped[i], &nav_nodes, &nav_printed, root_budget))
        };
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(WALK_THREADS);
        match rayon::ThreadPoolBuilder::new().num_threads(threads).build() {
            Ok(pool) if expanded > 1 && threads > 1 => {
                pool.install(|| (0..expanded).into_par_iter().map(one).collect())
            }
            _ => (0..expanded).map(one).collect(),
        }
    };
    // Per test: every root it reaches, with its best ways to it, from the
    // per-root walks.
    let mut reach_all: HashMap<NodeIx, Vec<(usize, RootWays)>> = HashMap::new();
    // Round-4 c28: per test an answer may show by a path that opens a page,
    // its best code path to any changed routine without a possible step and
    // its best with one (the first root wins a tie).
    let mut code_path: HashMap<NodeIx, [Option<CodePath>; 2]> = HashMap::new();
    // TLS-53: the roots whose own walk stopped at its state budget (their
    // reach inventory, and so `reachesComplete`, is incomplete).
    let mut reach_cut: Vec<&String> = Vec::new();
    for (i, id) in args.roots.iter().enumerate() {
        let any_node = !g.nodes_with_stable_id(id).is_empty();
        let mut r = json!({"stableId": id});
        if mapped[i].is_empty() {
            r["status"] = json!(if any_node {
                "not-loaded"
            } else {
                "not-in-projection"
            });
            roots_out.push(r);
            continue;
        }
        r["display"] = json!(display(g, mapped[i][0]));
        r["nodes"] = json!(mapped[i].len());
        // The root's own tests, from its own walk (the multi-source walk
        // labels a state with its NEAREST root only, so a root's tests nearer
        // another root would be counted there).
        let mut own = walks[i].take().expect("a mapped root has a walk");
        for (n, (way, p)) in std::mem::take(&mut own.code_paths) {
            let best = &mut code_path.entry(n).or_default()[usize::from(way.is_possible())];
            if (best.as_ref()).is_none_or(|b| way.order() < b.0.order()) {
                *best = Some((way, p));
            }
        }
        let RootWalk {
            mine,
            ways,
            incomplete,
            limited,
            via: firsts,
            ..
        } = own;
        if limited {
            reach_cut.push(id);
        }
        for (x, w) in mine.iter().zip(&ways) {
            reach_all.entry(x.0).or_default().push((i, *w));
        }
        let count = |t: Tier| mine.iter().filter(|x| x.1 == t).count();
        let status = if !mine.is_empty() {
            "reached"
        } else if incomplete {
            "analysis-incomplete"
        } else {
            "no-known-path"
        };
        r["status"] = json!(status);
        r["tests"] = json!({"local": count(Tier::Local),
                            "throughDependency": count(Tier::ThroughDependency),
                            "onlyOpen": count(Tier::OnlyOpen)});
        let possible = mine.iter().filter(|x| is_possible(&x.3)).count();
        if possible > 0 {
            r["tests"]["possible"] = json!(possible);
        }
        // Round-3 c21: the nearest test is the first code test (tier, hops,
        // codeunit, name), else the first UI-navigation one.
        // A candidate (L3) after an established UI-navigation test. Over all
        // tiers, whatever the answer asks for.
        if let Some((way, n)) = (mine.iter().zip(&ways))
            .filter_map(|(x, w)| {
                let every: Vec<Way> = w.iter().flatten().flatten().copied().collect();
                Some((Way::told(&every, TierPick::All)?, x.0))
            })
            .min_by_key(|&(way, n)| (way.order_nearest(), key(n)))
        {
            r["nearest"] = json!(display(g, n));
            way.put(&mut r, &NEAREST);
        }
        // Dependency-tier sameness (§4.5).
        let thr: Vec<&(NodeIx, Tier, u32, WalkState)> = mine
            .iter()
            .filter(|x| x.1 == Tier::ThroughDependency)
            .collect();
        if !thr.is_empty() {
            let mut via: BTreeMap<NodeIx, usize> = BTreeMap::new();
            for d in firsts.into_iter().flatten() {
                *via.entry(d).or_default() += 1;
            }
            let mut by: Vec<(NodeIx, usize)> = via.into_iter().collect();
            by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let total = g.node_count();
            let measured = by.len() <= SAMENESS_ENTRIES;
            let mut entries = Vec::new();
            let mut all_big = measured && !by.is_empty();
            if measured {
                let fwd = forward.get_or_insert_with(|| Forward::of(g));
                for &(d, n) in &by {
                    // A dependency entry's cone is the same for every root
                    // (r3 L4: measured once per select call).
                    let c = *cone_size.entry(d).or_insert_with(|| fwd.cone(d));
                    let big = c * 2 > total;
                    all_big &= big;
                    entries.push(json!({"node": display(g, d), "tests": n, "coneNodes": c,
                                        "overHalfOfGraph": big}));
                }
            }
            r["throughDependency"] = json!({
                "tests": thr.len(),
                "via": entries,
                "viaMeasured": measured,
                "graphNodes": total,
                "sameness": all_big,
            });
        }
        roots_out.push(r);
    }
    let unresolved = unresolved_test_calls(g);
    let missing = missing_dependencies(g, args.declared);
    let production_local = (0..g.node_count() as u32).any(|n| {
        g.node_app(n)
            .map(|a| {
                g.app_identity(a)
                    .0
                    .eq_ignore_ascii_case(args.production_app_id)
            })
            .unwrap_or(false)
            && g.flags(n) & flag::LOCAL != 0
    });
    let by_tier = |t: Tier| tests.iter().filter(|x| x.1 == t).count();
    let tests_out: Vec<Value> = tests
        .iter()
        .map(|&(n, t, h, s, root)| {
            let path = sel.path(s);
            let l = g.local_name(n);
            // Every root the test reaches, in the roots' order; the label
            // root is always one of them (a capped per-root walk may miss it).
            let mut all = reach_all.get(&n).cloned().unwrap_or_default();
            if !all.iter().any(|x| x.0 == root) {
                let class = path_class(g, &path, &mut nav);
                let mut ways = RootWays::default();
                ways[usize::from(is_possible(&s))][class as usize] =
                    Some(Way::new(is_possible(&s), t, class, h));
                all.push((root, ways));
            }
            all.sort_by_key(|x| x.0);
            let reaches_all: Vec<Value> = all
                .iter()
                .filter_map(|&(r, ways)| {
                    let mut v = json!({"stableId": args.roots[r]});
                    let ways: Vec<Way> = ways.into_iter().flatten().flatten().collect();
                    Way::told(&ways, TierPick::All)?.put(&mut v, &REACH);
                    // The one it counts by depends on the answer's tiers (round-4 c28).
                    let every: Vec<Value> = (ways.iter())
                        .map(|w| {
                            let mut v = json!({});
                            w.put(&mut v, &REACH);
                            v
                        })
                        .collect();
                    if every.len() > 1 {
                        v["ways"] = json!(every);
                    }
                    Some(v)
                })
                .collect();
            // A path as a row holds it, with its own candidate step (L3) and
            // the entries that only a possible call leads to (ENG-1222).
            let mut path_json = |s: WalkState, hops: u32, path: &[NodeIx]| {
                let mut v = json!({"tier": tier_name(s.tier), "class": class_of(&s), "hops": hops,
                                   "path": path.iter().map(|&p| path_name(g, p)).collect::<Vec<_>>()});
                if path_class(g, path, &mut nav) == Class::Candidate {
                    v["pathCandidate"] = json!(RUNTIME_EDITABLE);
                }
                let possible = possible_entries(g, path, s.ext & ext::POSSIBLE != 0);
                if !possible.is_empty() {
                    v["pathPossible"] = json!(possible);
                } else if is_possible(&s) {
                    // A long path is cut, here before its possible step.
                    v["pathPossible"] = json!(true);
                }
                v
            };
            let mut row = json!({
                "stableId": g.stable_id(n),
                "display": display(g, n),
                "codeunitId": object_number(g, n),
                "codeunit": l.map(|l| l.object.to_string()),
                "procedure": l.map(|l| l.routine.to_string()),
                "file": l.map(|l| l.file.to_string()),
                "reaches": args.roots[root],
                "reachesAll": reaches_all,
            });
            if let (Value::Object(m), Value::Object(p)) = (&mut row, path_json(s, h, &path)) {
                m.extend(p);
            }
            // The best way of the other certainty: some tiers show that one.
            let other = sel.tests[&n][usize::from(!is_possible(&s))];
            if let Some((s, h, _)) = other {
                row["otherWay"] = path_json(s, h, &sel.path(s));
            }
            // Round-4 c28: a path that opens a page may be shown while a code
            // path reaches a changed routine too (the test counts as code):
            // its code paths, so the answer can show one.
            let mut code = (code_path.get(&n).into_iter().flatten().flatten()).map(|(way, cp)| {
                let mut v = json!({
                    "codePath": cp.iter().map(|&p| path_name(g, p)).collect::<Vec<_>>()});
                way.put(&mut v, &CODE_PATH);
                // A way over a hub doesn't say whether it took one.
                let took = way.is_possible() || way.tier() == Tier::OnlyOpen;
                let possible = possible_entries(g, cp, took);
                if !possible.is_empty() {
                    v["codePathPossible"] = json!(possible);
                }
                v
            });
            if let (Value::Object(m), Some(Value::Object(p))) = (&mut row, code.next()) {
                m.extend(p);
            }
            if let Some(p) = code.next() {
                row["otherCodePath"] = p;
            }
            row
        })
        .collect();
    let mut limits: Vec<&str> = Vec::new();
    if stats.limited {
        limits.push("the walk's state budget or cancellation stopped it");
    }
    if !reach_cut.is_empty() {
        limits.push("a changed routine's own walk stopped at its state budget (reachCut)");
    }
    let mut part = json!({
        "schema": SCHEMA,
        "version": VERSION,
        "universe": args.universe_key,
        "testAppId": args.test_app_id,
        "productionSourceStamp": args.production_stamp,
        "productionTier": if production_local { "localApproximate" } else { "notLocalSource" },
        "testsLoaded": tests_loaded,
        "roots": roots_out,
        "tests": tests_out,
        // Output validation r3 L4's per-root walk limit is gone (TLS-53):
        // every changed routine is expanded, so `notExpanded` is empty and
        // `reachLimit` is how many were asked about (each one that maps to
        // the graph gets a walk). A reach inventory is
        // still incomplete where a routine's own walk stopped at its state
        // budget: `reachesComplete` says so, and `reachCut` names them.
        "reachesComplete": reach_cut.is_empty(),
        "reachLimit": args.roots.len(),
        "notExpanded": [],
        "reachCut": &reach_cut,
        "byTier": {"local": by_tier(Tier::Local), "throughDependency": by_tier(Tier::ThroughDependency),
                   "onlyOpen": by_tier(Tier::OnlyOpen)},
        "universalHub": sel.universal,
        "hidden": hidden,
        "unresolvedTestCalls": unresolved,
        "missingDependencies": missing,
        "appsNotLoaded": g.apps_not_loaded,
        "limits": limits,
        "probes": args.probes.iter().map(|p| probe(g, p, &opts)).collect::<Vec<_>>(),
    });
    if let Some(files) = &g.parse_errors {
        part["parseErrors"] = json!(files);
    }
    part
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::impact_graph::project::tests::{World, sited_of};
    use crate::program::impact_graph::{RoutineFacts, RunTarget};
    use crate::program::node_extract::{ObjectRef, PageControlKind, PageControlNode};
    use crate::snapshot::TrustTier;
    use al_syntax::ir::ObjectKind;

    /// A control add-in's event trigger is not reachable from a test (round-1
    /// c21): a test drives page `Ed` (a `TestPage` variable), whose `Body`
    /// add-in raises `EditorInitialized`, which calls `GetBody`; a `TestPage`
    /// hosts no add-in, so the selection walk from `GetBody` reaches no test.
    /// The page's action trigger, reached over the same page run, still is.
    /// Every fact is stated by hand.
    ///
    /// DISCRIMINATION (2026-11-06): removing `Sel::step` (the default follows
    /// every site) fails "no test reaches GetBody"; projecting the add-in
    /// trigger with `via: "lifecycle"` (the `usercontrol_names` check made
    /// false) fails the precondition.
    #[test]
    fn a_test_does_not_reach_a_control_add_in_event() {
        let mut w = World::default();
        let a = w.app("A");
        let mgt = w.obj(a, ObjectKind::Codeunit, 1, "Mgt", TrustTier::Workspace);
        let page = w.obj(a, ObjectKind::Page, 2, "Ed", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 3, "Tests", TrustTier::Workspace);
        w.object_mut(&page).page_controls = vec![PageControlNode {
            hidden: false,
            name_lc: "body".into(),
            kind: PageControlKind::UserControl,
            target: ObjectRef::Name {
                raw: "CDO.Editor".into(),
                normalized_lc: "cdo.editor".into(),
                namespace: None,
            },
        }];
        let get_body = w.rtn(&mgt, "GetBody");
        let send = w.rtn(&mgt, "Send");
        let init = w.rtn_with(&page, "EditorInitialized", |r| {
            r.is_trigger = true;
            r.id.enclosing_member_lc = Some("body".into());
        });
        let action = w.rtn_with(&page, "OnAction", |r| {
            r.is_trigger = true;
            r.id.enclosing_member_lc = Some("send".into());
        });
        w.call(&init, &get_body, 1);
        w.call(&action, &send, 2);
        let t = w.rtn(&tests, "TestIt");
        w.facts.routines.insert(
            t.clone(),
            RoutineFacts {
                test: true,
                test_pages: vec![RunTarget::Object(page.clone())],
                ..Default::default()
            },
        );
        let g = sited_of(&w, a, &[]);
        let ix = |r| g.routine_node(r).expect("a node");
        let into_init: Vec<&str> = g
            .sites_into(ix(&init))
            .iter()
            .map(|&s| g.sites()[s as usize].via())
            .collect();
        assert_eq!(
            into_init,
            vec!["clientEvent"],
            "precondition: the page run's site"
        );
        let tests_from = |root| {
            let mut sel = Sel::new(&g, false);
            walk_multi(
                &g,
                &[root],
                &WalkOptions::with_possible_calls(),
                &mut WalkScratch::default(),
                &mut sel,
            );
            sel.tests.keys().copied().collect::<Vec<_>>()
        };
        assert_eq!(tests_from(ix(&send)), vec![ix(&t)], "the action is reached");
        assert!(
            tests_from(ix(&get_body)).is_empty(),
            "no test reaches GetBody"
        );
    }

    /// ENG-20 (Fable): a request page's own trigger is never an add-in's event, even when
    /// a `usercontrol` of its request page is NAMED `RequestPage` (its member text). Hand-
    /// stated: report `Rep` with that control, and its request page's `OnOpenPage`; the run
    /// lifecycle's site into it stays `lifecycle`, so a test walk follows it.
    #[test]
    fn a_request_pages_trigger_is_not_an_add_in_event_whatever_a_control_is_named() {
        let mut w = World::default();
        let a = w.app("A");
        let rep = w.obj(a, ObjectKind::Report, 4, "Rep", TrustTier::Workspace);
        w.object_mut(&rep).page_controls = vec![PageControlNode {
            hidden: false,
            name_lc: "requestpage".into(),
            kind: PageControlKind::UserControl,
            target: ObjectRef::Name {
                raw: "CDO.Editor".into(),
                normalized_lc: "cdo.editor".into(),
                namespace: None,
            },
        }];
        let open = w.rtn_with(&rep, "OnOpenPage", |r| {
            r.is_trigger = true;
            r.id.enclosing_member_lc = Some("requestpage".into());
            r.id.request_page = true;
        });
        let g = sited_of(&w, a, &[]);
        let into: Vec<&str> = g
            .sites_into(g.routine_node(&open).expect("a node"))
            .iter()
            .map(|&s| g.sites()[s as usize].via())
            .collect();
        assert!(
            !into.is_empty() && into.iter().all(|v| *v == "lifecycle"),
            "the run lifecycle reaches it: {into:?}"
        );
    }

    /// Round-3 c21: a test lists EVERY changed routine it reaches, not only
    /// the root of its shortest path; and a changed routine's nearest test
    /// is a code test when one reaches it, even when a UI-navigation test is
    /// fewer hops away. Hand-stated program: `Both` calls `R1`, which calls
    /// `R2` (so `Both`'s shortest path ends at R1, and it reaches R2 too);
    /// `Nav` opens page `Ed` (a `TestPage`), whose action calls `Send`
    /// (3 hops, UI navigation); `Code` calls `H1 → H2 → H3 → Send` (4 hops,
    /// code).
    ///
    /// DISCRIMINATION (2026-11-07): (1) `reachesAll` built from the label
    /// only (the per-root `reach_all.entry(..).push(..)` loop removed) fails
    /// "Both reaches R2"; (2) the nearest taken as the first in (tier, hops)
    /// order, the relation class dropped from its key, fails "Send's nearest is
    /// the code test" (it names `Nav`). Each restored, the test passes.
    #[test]
    fn a_test_lists_every_changed_routine_and_nearest_prefers_code() {
        let mut w = World::default();
        let a = w.app("A");
        let mgt = w.obj(a, ObjectKind::Codeunit, 1, "Mgt", TrustTier::Workspace);
        let page = w.obj(a, ObjectKind::Page, 2, "Ed", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 3, "Tests", TrustTier::Workspace);
        let r1 = w.rtn(&mgt, "R1");
        let r2 = w.rtn(&mgt, "R2");
        let send = w.rtn(&mgt, "Send");
        let h1 = w.rtn(&mgt, "H1");
        let h2 = w.rtn(&mgt, "H2");
        let h3 = w.rtn(&mgt, "H3");
        let action = w.rtn_with(&page, "OnAction", |r| {
            r.is_trigger = true;
            r.id.enclosing_member_lc = Some("go".into());
        });
        w.call(&r1, &r2, 1);
        w.call(&action, &send, 2);
        w.call(&h1, &h2, 3);
        w.call(&h2, &h3, 4);
        w.call(&h3, &send, 5);
        let both = w.rtn(&tests, "Both");
        let nav = w.rtn(&tests, "Nav");
        let code = w.rtn(&tests, "Code");
        w.call(&both, &r1, 6);
        w.call(&code, &h1, 7);
        for (t, pages) in [
            (&both, vec![]),
            (&nav, vec![RunTarget::Object(page.clone())]),
            (&code, vec![]),
        ] {
            w.facts.routines.insert(
                t.clone(),
                RoutineFacts {
                    test: true,
                    test_pages: pages,
                    ..Default::default()
                },
            );
        }
        let g = sited_of(&w, a, &[]);
        let ix = |r: &crate::program::node::RoutineNodeId| g.routine_node(r).expect("a node");
        // The roots' nodes, stated by hand (a hand-built graph has no
        // stable ids); their ids are labels only.
        let roots: Vec<String> = ["r1", "r2", "send"].map(String::from).to_vec();
        let mapped = vec![vec![ix(&r1)], vec![ix(&r2)], vec![ix(&send)]];
        let v = select_mapped(
            &g,
            &SelectArgs {
                roots: &roots,
                universe_key: "u",
                test_app_id: "t",
                production_app_id: "A-guid",
                production_stamp: None,
                declared: &[],
                probes: &[],
            },
            &mapped,
        );
        assert_eq!(v["reachesComplete"], true, "{v:#}");
        let row = |r: &crate::program::node::RoutineNodeId| {
            v["tests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["display"] == display(&g, ix(r)))
                .cloned()
                .unwrap_or_else(|| panic!("a row: {v:#}"))
        };
        // Precondition: the walk's label is R1 only (its shortest path).
        let b = row(&both);
        assert_eq!(b["reaches"], json!(roots[0]), "{b:#}");
        let reached: Vec<&str> = b["reachesAll"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["stableId"].as_str().unwrap())
            .collect();
        assert_eq!(reached, [&roots[0], &roots[1]], "Both reaches R2: {b:#}");
        assert_eq!(b["reachesAll"][1]["hops"], 2, "{b:#}");
        // Precondition: the navigation test is nearer Send than the code one.
        let hops_to_send = |t: &Value| t["reachesAll"][0]["hops"].as_u64().unwrap();
        let (n, c) = (row(&nav), row(&code));
        assert!(hops_to_send(&n) < hops_to_send(&c), "{n:#} {c:#}");
        assert_eq!(n["reachesAll"][0]["relation"], "UI navigation", "{n:#}");
        assert_eq!(c["reachesAll"][0]["relation"], "code", "{c:#}");
        let send_root = &v["roots"][2];
        assert_eq!(
            send_root["nearest"],
            json!(display(&g, ix(&code))),
            "Send's nearest is the code test: {send_root:#}"
        );
        assert_eq!(send_root["nearestRelation"], "code", "{send_root:#}");
    }

    /// ENG-1222: a probe doesn't stop at a test that only a possible call leads to: `Maybe` may call
    /// `P` itself, `Sure` calls it over two known steps.
    #[test]
    fn a_probe_prefers_a_longer_known_way() {
        use crate::program::resolve::edge::{DispatchShape, EdgeKind, OpenBound};
        use crate::program::resolve::full::{RareSiteFacts, SiteFacts};
        let mut w = World::default();
        let a = w.app("A");
        let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 2, "Tests", TrustTier::Workspace);
        // After `Tests` in the walk's order.
        let many = w.obj(a, ObjectKind::Codeunit, 3, "Many", TrustTier::Workspace);
        let [p, h1, h2] = ["P", "H1", "H2"].map(|n| w.rtn(&cu, n));
        let [maybe, sure] = ["Maybe", "Sure"].map(|n| w.rtn(&tests, n));
        for t in [&maybe, &sure] {
            w.facts.routines.insert(
                t.clone(),
                RoutineFacts {
                    test: true,
                    ..Default::default()
                },
            );
        }
        let site = w.edge(&maybe, EdgeKind::Call, DispatchShape::Exact, vec![], 1);
        w.site_facts.insert(
            site,
            SiteFacts::from(RareSiteFacts {
                // As production makes them: the hub leads from `P` to `Maybe` too, one step later.
                open: vec![
                    OpenBound::Name {
                        name_lc: "p".into(),
                        arity: 0,
                    },
                    OpenBound::Own(p.clone()),
                ],
                ..Default::default()
            }),
        );
        let nearest = |w: &World| {
            let g = sited_of(w, a, &[]);
            let root = g.routine_node(&p).expect("a node");
            probe_nodes(&g, "p", &[root], &WalkOptions::with_possible_calls())
        };
        // The walk asks whether to stop every 4,096 states only: it does so once among the direct
        // callers, after `Maybe`, and once among theirs, after `Maybe` over the hub and before `Sure`.
        for i in 0..4200 {
            let [c, d] = ["C", "D"].map(|n| w.rtn(&many, &format!("{n}{i}")));
            w.call(&c, &p, 10 + i);
            w.call(&d, &c, 5000 + i);
        }
        // Precondition: alone, the possible way is found, and marked.
        let v = nearest(&w);
        assert_eq!(v["nearest"], "Codeunit Tests::Maybe", "{v:#}");
        assert_eq!(v["nearestPossible"], true, "{v:#}");
        w.call(&sure, &h1, 2);
        w.call(&h1, &h2, 3);
        w.call(&h2, &p, 4);
        let v = nearest(&w);
        assert_eq!(v["nearest"], "Codeunit Tests::Sure", "{v:#}");
        assert_eq!(v["nearestPossible"], Value::Null, "{v:#}");
        // Nor does `P` count as something that `Maybe` runs: `Sure` runs `H1`, `H2` and `P` more.
        let g = sited_of(&w, a, &[]);
        let ix = |r| g.routine_node(r).expect("a node");
        let [of_maybe, of_sure] = [&maybe, &sure].map(|t| Forward::of(&g).cone(ix(t)));
        assert_eq!(of_sure, of_maybe + 3);
    }

    /// ENG-1222: a changed routine's `possible` counts a test only when no known way in its tier leads
    /// there: `Maybe` and `Both` may call `P` itself, and `Both` calls it over `H` too.
    #[test]
    fn a_test_with_a_longer_known_way_is_not_only_possible() {
        use crate::program::resolve::edge::{DispatchShape, EdgeKind, OpenBound};
        use crate::program::resolve::full::{RareSiteFacts, SiteFacts};
        let mut w = World::default();
        let a = w.app("A");
        let cu = w.obj(a, ObjectKind::Codeunit, 1, "Cu", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 2, "Tests", TrustTier::Workspace);
        let [p, h] = ["P", "H"].map(|n| w.rtn(&cu, n));
        let [maybe, both] = ["Maybe", "Both"].map(|n| w.rtn(&tests, n));
        for (line, t) in [(1, &maybe), (2, &both)] {
            let facts = RoutineFacts {
                test: true,
                ..Default::default()
            };
            w.facts.routines.insert(t.clone(), facts);
            let site = w.edge(t, EdgeKind::Call, DispatchShape::Exact, vec![], line);
            let hub = OpenBound::Name {
                name_lc: "p".into(),
                arity: 0,
            };
            let rare = RareSiteFacts {
                open: vec![hub, OpenBound::Own(p.clone())],
                ..Default::default()
            };
            w.site_facts.insert(site, SiteFacts::from(rare));
        }
        w.call(&both, &h, 3);
        w.call(&h, &p, 4);
        let g = sited_of(&w, a, &[]);
        let v = select_mapped(
            &g,
            &SelectArgs {
                roots: &["p".to_string()],
                universe_key: "u",
                test_app_id: "t",
                production_app_id: "A-guid",
                production_stamp: None,
                declared: &[],
                probes: &[],
            },
            &[vec![g.routine_node(&p).expect("a node")]],
        );
        let count = &v["roots"][0]["tests"];
        assert_eq!(count["local"], 2, "{v:#}");
        assert_eq!(count["possible"], 1, "{v:#}");
    }

    /// Output validation r3 T1: a test reaches a changed routine by `code`
    /// when ANY of its paths is code, with that path's hops; `UI navigation`
    /// only when every path opens a page. Hand-stated program: `Both` opens
    /// page `Ed` (a `TestPage`), whose action calls `Send` (the shorter path,
    /// UI navigation), and calls `H1 → H2 → H3 → Send` (4 hops, code); `Nav`
    /// only opens the page.
    ///
    /// DISCRIMINATION (2026-11-08): the per-root walk made without classes
    /// (`Sel::with_classes` replaced by `Sel::new(g, false)`, so a test keeps
    /// its shortest path's relation) fails "Both reaches Send by code".
    #[test]
    fn a_test_reaches_by_code_when_any_path_is_code() {
        let mut w = World::default();
        let a = w.app("A");
        let mgt = w.obj(a, ObjectKind::Codeunit, 1, "Mgt", TrustTier::Workspace);
        let page = w.obj(a, ObjectKind::Page, 2, "Ed", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 3, "Tests", TrustTier::Workspace);
        let send = w.rtn(&mgt, "Send");
        let h1 = w.rtn(&mgt, "H1");
        let h2 = w.rtn(&mgt, "H2");
        let h3 = w.rtn(&mgt, "H3");
        let action = w.rtn_with(&page, "OnAction", |r| {
            r.is_trigger = true;
            r.id.enclosing_member_lc = Some("go".into());
        });
        w.call(&action, &send, 1);
        w.call(&h1, &h2, 2);
        w.call(&h2, &h3, 3);
        w.call(&h3, &send, 4);
        let both = w.rtn(&tests, "Both");
        let nav = w.rtn(&tests, "Nav");
        w.call(&both, &h1, 5);
        for t in [&both, &nav] {
            w.facts.routines.insert(
                t.clone(),
                RoutineFacts {
                    test: true,
                    test_pages: vec![RunTarget::Object(page.clone())],
                    ..Default::default()
                },
            );
        }
        let g = sited_of(&w, a, &[]);
        let ix = |r: &crate::program::node::RoutineNodeId| g.routine_node(r).expect("a node");
        let roots = vec!["send".to_string()];
        let v = select_mapped(
            &g,
            &SelectArgs {
                roots: &roots,
                universe_key: "u",
                test_app_id: "t",
                production_app_id: "A-guid",
                production_stamp: None,
                declared: &[],
                probes: &[],
            },
            &[vec![ix(&send)]],
        );
        let row = |r: &crate::program::node::RoutineNodeId| {
            v["tests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["display"] == display(&g, ix(r)))
                .cloned()
                .unwrap_or_else(|| panic!("a row: {v:#}"))
        };
        let b = row(&both);
        // Precondition: the shortest path (the printed one) opens the page.
        assert!(
            b["path"].as_array().unwrap().iter().any(|h| h
                .as_str()
                .is_some_and(super::super::render::is_navigation_hop)),
            "{b:#}"
        );
        assert_eq!(
            b["reachesAll"][0]["relation"], "code",
            "Both reaches Send by code: {b:#}"
        );
        assert_eq!(b["reachesAll"][0]["hops"], 4, "the code path's hops: {b:#}");
        let n = row(&nav);
        assert_eq!(n["reachesAll"][0]["relation"], "UI navigation", "{n:#}");
        assert!(n["reachesAll"][0].get("candidate").is_none(), "{n:#}");
        assert_eq!(
            v["roots"][0]["nearest"],
            json!(display(&g, ix(&both))),
            "{v:#}"
        );
        assert_eq!(v["roots"][0]["nearestRelation"], "code", "{v:#}");
    }

    /// Round-4 c28/c21: a test whose SHORTEST path opens a page but which
    /// also reaches the changed routine by code calls is a code test in
    /// every place that classifies a test: the row's `relation`, the
    /// ranking, `byRelation` and the headline (schemas 1-3 and the human
    /// text); its row shows a code path. Hand-stated program: `Both` opens
    /// page `Ed` (a `TestPage`), whose action calls `Send` (3 hops, the
    /// printed path), and calls `H1 → H2 → H3 → H4 → Send` (5 hops, code);
    /// `Code` calls `G1 → G2 → G3 → Send` (4 hops, code only); `Nav` only
    /// opens the page.
    ///
    /// DISCRIMINATION (2026-11-08): (1) the render's `relation` made the
    /// printed path's relation again (`path_relation(t)` returned) fails
    /// "Both is a code test" (byRelation code 1, UI navigation 2); (2) the
    /// row's `codePath` not written (the `code_path.get(&n)` block removed)
    /// fails "Both carries its code path"; (3) the ranking by the row's own
    /// tier and hops (not the shown path's) fails "Code ranks before Both"
    /// (Both's printed path has 3 hops, Code's 4). Each restored, it passes.
    #[test]
    fn a_test_with_any_code_path_is_a_code_test_everywhere() {
        use super::super::render::{Part, RenderOpts, TierPick, render};
        let mut w = World::default();
        let a = w.app("A");
        let mgt = w.obj(a, ObjectKind::Codeunit, 1, "Mgt", TrustTier::Workspace);
        let page = w.obj(a, ObjectKind::Page, 2, "Ed", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 3, "Tests", TrustTier::Workspace);
        let nav_tests = w.obj(
            a,
            ObjectKind::Codeunit,
            4,
            "Nav Tests",
            TrustTier::Workspace,
        );
        let code_tests = w.obj(
            a,
            ObjectKind::Codeunit,
            5,
            "Code Tests",
            TrustTier::Workspace,
        );
        let send = w.rtn(&mgt, "Send");
        let hs: Vec<_> = (1..=4).map(|i| w.rtn(&mgt, &format!("H{i}"))).collect();
        let gs: Vec<_> = (1..=3).map(|i| w.rtn(&mgt, &format!("G{i}"))).collect();
        let action = w.rtn_with(&page, "OnAction", |r| {
            r.is_trigger = true;
            r.id.enclosing_member_lc = Some("go".into());
        });
        let mut line = 0;
        let mut call = |w: &mut World, f, t| {
            line += 1;
            w.call(f, t, line);
        };
        call(&mut w, &action, &send);
        for p in hs.windows(2) {
            call(&mut w, &p[0], &p[1]);
        }
        call(&mut w, &hs[3], &send);
        for p in gs.windows(2) {
            call(&mut w, &p[0], &p[1]);
        }
        call(&mut w, &gs[2], &send);
        let both = w.rtn(&tests, "Both");
        let nav = w.rtn(&nav_tests, "Nav");
        let code = w.rtn(&code_tests, "Code");
        call(&mut w, &both, &hs[0]);
        call(&mut w, &code, &gs[0]);
        for (t, pages) in [
            (&both, vec![RunTarget::Object(page.clone())]),
            (&nav, vec![RunTarget::Object(page.clone())]),
            (&code, vec![]),
        ] {
            w.facts.routines.insert(
                t.clone(),
                RoutineFacts {
                    test: true,
                    test_pages: pages,
                    ..Default::default()
                },
            );
        }
        let g = sited_of(&w, a, &[]);
        let ix = |r: &crate::program::node::RoutineNodeId| g.routine_node(r).expect("a node");
        let roots = vec!["send".to_string()];
        let v = select_mapped(
            &g,
            &SelectArgs {
                roots: &roots,
                universe_key: "u",
                test_app_id: "t",
                production_app_id: "A-guid",
                production_stamp: None,
                declared: &[],
                probes: &[],
            },
            &[vec![ix(&send)]],
        );
        let row = |r: &crate::program::node::RoutineNodeId| {
            v["tests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["display"] == display(&g, ix(r)))
                .cloned()
                .unwrap_or_else(|| panic!("a row: {v:#}"))
        };
        let b = row(&both);
        // Preconditions: Both's printed path opens the page and is shorter
        // than Code's; its reach of Send is code, 5 hops.
        assert!(
            b["path"].as_array().unwrap().iter().any(|h| h
                .as_str()
                .is_some_and(super::super::render::is_navigation_hop)),
            "{b:#}"
        );
        assert!(b["hops"].as_u64() < row(&code)["hops"].as_u64(), "{b:#}");
        assert_eq!(b["reachesAll"][0]["relation"], "code", "{b:#}");
        assert_eq!(b["reachesAll"][0]["hops"], 5, "{b:#}");
        let code_path: Vec<String> = [&both, &hs[0], &hs[1], &hs[2], &hs[3], &send]
            .iter()
            .map(|r| display(&g, ix(r)))
            .collect();
        assert_eq!(
            b["codePath"],
            json!(code_path),
            "Both carries its code path: {b:#}"
        );
        assert_eq!(b["codePathHops"], 5, "{b:#}");
        assert!(row(&nav).get("codePath").is_none(), "Nav has none");
        assert!(row(&code).get("codePath").is_none(), "Code's path is code");

        let main = json!({
            "roots": [{"stableId": "send", "display": "Codeunit Mgt::Send"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 0,
        });
        let part = || Part {
            app: json!({"name": "T", "root": "t"}),
            result: Ok(v.clone()),
        };
        let opts = |json: bool, schema: u32| RenderOpts {
            tier: TierPick::All,
            max_tests: None,
            json,
            surface: Default::default(),
            single_app: false,
            schema,
        };
        let names = |d: &Value| -> Vec<String> {
            d["runFirst"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["procedure"].as_str().unwrap().to_string())
                .collect()
        };
        for schema in [1, 2, 3] {
            let d: Value =
                serde_json::from_str(&render(&main, &[part()], opts(true, schema)).text).unwrap();
            assert_eq!(
                d["result"]["selection"]["byRelation"],
                json!({"code": 2, "UI navigation": 1}),
                "Both is a code test (schema {schema}): {d:#}"
            );
            assert_eq!(
                names(&d),
                ["Code", "Both", "Nav"],
                "Code ranks before Both (schema {schema}): {d:#}"
            );
            let rb = &d["runFirst"][1];
            assert_eq!(rb["relation"], "code", "{d:#}");
            assert_eq!(rb["pathRelation"], "UI navigation", "{d:#}");
            assert_eq!(rb["codePath"], json!(code_path), "{d:#}");
            assert!(rb.get("reachesByNavigationOnly").is_none(), "{d:#}");
            assert_eq!(d["runFirst"][2]["relation"], "UI navigation", "{d:#}");
            assert!(d["runFirst"][0].get("pathRelation").is_none(), "{d:#}");
        }
        let human = render(&main, &[part()], opts(false, 3)).text;
        assert!(
            human.contains("2 tests by code calls (codeunits 5|3;")
                && human.contains("1 more by UI navigation only in 1 codeunit"),
            "{human}"
        );
        assert!(
            human.contains("by relation: code 2, UI navigation 1"),
            "{human}"
        );
        assert!(
            human.contains("first [local, code] 5 hops (first: Both)"),
            "{human}"
        );
        assert!(
            human.contains(&format!("path: {}", code_path[1..].join(" → "))),
            "the code path is printed: {human}"
        );
    }

    /// Round-4 n02: a test whose only code path lies outside the answer's
    /// tier pick is not counted as reached "by code calls" there. Hand-stated
    /// program: `Both` opens page `Ed` (a `TestPage`), whose action calls
    /// `Send` (a local UI-navigation path), and calls `Dep::Run` in
    /// dependency app `D`, which calls `Send` (a via-dependency code path).
    /// Under `--tier local` it is a UI-navigation test with no code path
    /// shown; under `--tier dependency` a code test with that code path.
    ///
    /// DISCRIMINATION (2026-11-08): `on_tier` made a no-op (its body
    /// removed) fails "a via-dependency code path does not make a local code
    /// test" (byRelation code 1 under the local pick); the select part's
    /// `navigation` alternative not written (the `if let Some((ac, at, ah))
    /// = alt` block removed) fails the same assert. Each restored, it passes.
    #[test]
    fn a_code_path_outside_the_tier_pick_does_not_make_a_code_test() {
        use super::super::render::{Part, RenderOpts, TierPick, render};
        let mut w = World::default();
        let a = w.app("A");
        let d = w.app("D");
        let mgt = w.obj(a, ObjectKind::Codeunit, 1, "Mgt", TrustTier::Workspace);
        let page = w.obj(a, ObjectKind::Page, 2, "Ed", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 3, "Tests", TrustTier::Workspace);
        let dep = w.obj(d, ObjectKind::Codeunit, 9, "Dep", TrustTier::EmbeddedSource);
        let send = w.rtn(&mgt, "Send");
        let run = w.rtn(&dep, "Run");
        let action = w.rtn_with(&page, "OnAction", |r| {
            r.is_trigger = true;
            r.id.enclosing_member_lc = Some("go".into());
        });
        w.call(&action, &send, 1);
        w.call(&run, &send, 2);
        let both = w.rtn(&tests, "Both");
        w.call(&both, &run, 3);
        w.facts.routines.insert(
            both.clone(),
            RoutineFacts {
                test: true,
                test_pages: vec![RunTarget::Object(page.clone())],
                ..Default::default()
            },
        );
        let g = sited_of(&w, a, &[]);
        let ix = |r: &crate::program::node::RoutineNodeId| g.routine_node(r).expect("a node");
        let roots = vec!["send".to_string()];
        let v = select_mapped(
            &g,
            &SelectArgs {
                roots: &roots,
                universe_key: "u",
                test_app_id: "t",
                production_app_id: "A-guid",
                production_stamp: None,
                declared: &[],
                probes: &[],
            },
            &[vec![ix(&send)]],
        );
        let b = &v["tests"][0];
        // Preconditions: the printed path is local and opens the page; the
        // reach is code through the dependency, a local UI one beside it.
        assert_eq!(b["tier"], "local", "{v:#}");
        assert!(
            b["path"].as_array().unwrap().iter().any(|h| h
                .as_str()
                .is_some_and(super::super::render::is_navigation_hop)),
            "{b:#}"
        );
        assert_eq!(b["reachesAll"][0]["relation"], "code", "{b:#}");
        assert_eq!(b["reachesAll"][0]["tier"], "throughDependency", "{b:#}");
        assert_eq!(b["codePathTier"], "throughDependency", "{b:#}");
        let main = json!({
            "roots": [{"stableId": "send", "display": "Codeunit Mgt::Send"}],
            "scope": {"apps": [], "summary": "none", "complete": true},
            "workspaceTests": 0,
        });
        let answer = |tier: TierPick| -> Value {
            let part = Part {
                app: json!({"name": "T", "root": "t"}),
                result: Ok(v.clone()),
            };
            let opts = RenderOpts {
                tier,
                max_tests: None,
                json: true,
                surface: Default::default(),
                single_app: false,
                schema: 3,
            };
            serde_json::from_str(&render(&main, &[part], opts).text).unwrap()
        };
        let local = answer(TierPick::Local);
        assert_eq!(
            local["result"]["selection"]["byRelation"],
            json!({"code": 0, "UI navigation": 1}),
            "a via-dependency code path does not make a local code test: {local:#}"
        );
        let row = &local["runFirst"][0];
        assert_eq!(row["relation"], "UI navigation", "{local:#}");
        assert_eq!(row["reaches"][0]["relation"], "UI navigation", "{local:#}");
        assert!(row.get("codePath").is_none(), "{local:#}");
        let dep_pick = answer(TierPick::Dependency);
        assert_eq!(
            dep_pick["result"]["selection"]["byRelation"],
            json!({"code": 1, "UI navigation": 0}),
            "{dep_pick:#}"
        );
        let row = &dep_pick["runFirst"][0];
        assert_eq!(row["reaches"][0]["relation"], "code", "{dep_pick:#}");
        assert_eq!(row["codePathTier"], "via-dependency", "{dep_pick:#}");
    }

    /// The program of the reach-limit tests: `n` routines `R0..`, each
    /// called by one test `T` (so every root is one hop from it), and the
    /// roots' ids and nodes.
    fn many_roots(n: usize) -> (SitedGraph, Vec<String>, Vec<Vec<NodeIx>>) {
        let mut w = World::default();
        let a = w.app("A");
        let mgt = w.obj(a, ObjectKind::Codeunit, 1, "Mgt", TrustTier::Workspace);
        let tests = w.obj(a, ObjectKind::Codeunit, 3, "Tests", TrustTier::Workspace);
        let t = w.rtn(&tests, "T");
        let rs: Vec<_> = (0..n).map(|i| w.rtn(&mgt, &format!("R{i}"))).collect();
        for (i, r) in rs.iter().enumerate() {
            w.call(&t, r, i as u32 + 1);
        }
        w.facts.routines.insert(
            t.clone(),
            RoutineFacts {
                test: true,
                ..Default::default()
            },
        );
        let g = sited_of(&w, a, &[]);
        let mapped = rs
            .iter()
            .map(|r| vec![g.routine_node(r).expect("a node")])
            .collect();
        let ids = (0..n).map(|i| format!("r{i}")).collect();
        (g, ids, mapped)
    }

    fn select_many(n: usize) -> Value {
        let (g, roots, mapped) = many_roots(n);
        select_mapped(
            &g,
            &SelectArgs {
                roots: &roots,
                universe_key: "u",
                test_app_id: "t",
                production_app_id: "A-guid",
                production_stamp: None,
                declared: &[],
                probes: &[],
            },
            &mapped,
        )
    }

    /// TLS-53: past r3 L4's old limit of 128, every changed routine still has
    /// a walk of its own: the one test's reach set lists all of them, the
    /// last routine (whose label is another root) has its own nearest test,
    /// and the released fields say the reach is complete (`reachLimit` is
    /// the number of routines, `notExpanded` empty).
    ///
    /// DISCRIMINATION (2026-11-14): capping the per-root walks at 128 again
    /// (`expanded = args.roots.len().min(128)`) fails: the 129th root has no
    /// walk (an out-of-bounds panic at `walks[i]`).
    #[test]
    fn every_changed_routine_is_expanded_past_the_old_limit() {
        let n = 129;
        let v = select_many(n);
        assert_eq!(v["reachesComplete"], true, "{}", v["notExpanded"]);
        assert_eq!(v["notExpanded"], json!([]));
        assert_eq!(v["reachLimit"], n);
        assert_eq!(v["tests"][0]["reachesAll"].as_array().unwrap().len(), n);
        let last = format!("r{}", n - 1);
        let root = &v["roots"][n - 1];
        assert_eq!(root["stableId"], json!(last));
        // Precondition: the test's label is another root, so the last one has
        // no label test of its own.
        assert_ne!(v["tests"][0]["reaches"], json!(last), "{:#}", v["tests"][0]);
        assert_eq!(root["status"], "reached", "{root:#}");
        assert!(
            root["nearest"].is_string(),
            "its own nearest test: {root:#}"
        );
    }

    /// TLS-53 (sol round 1): with no routine left unexpanded, a reach
    /// inventory is still incomplete where a routine's own walk stops at its
    /// state budget. `reachesComplete` says so, `reachCut` names the routines,
    /// and `limits` carries the stop (so the render calls the part
    /// walk-limited and never says "navigation only" for its tests).
    ///
    /// DISCRIMINATION (2026-11-14): `reachesComplete` back to a constant
    /// `true` fails "a budget-cut walk makes the reach incomplete".
    #[test]
    fn a_budget_cut_root_walk_makes_the_reach_incomplete() {
        let (g, roots, mapped) = many_roots(3);
        let args = SelectArgs {
            roots: &roots,
            universe_key: "u",
            test_app_id: "t",
            production_app_id: "A-guid",
            production_stamp: None,
            declared: &[],
            probes: &[],
        };
        let full = select_mapped(&g, &args, &mapped);
        assert_eq!(full["reachesComplete"], true, "precondition: {full:#}");
        assert_eq!(full["reachCut"], json!([]));
        let v = select_mapped_with(&g, &args, &mapped, 1);
        assert_eq!(
            v["reachesComplete"], false,
            "a budget-cut walk makes the reach incomplete: {v:#}"
        );
        assert_eq!(v["reachCut"], json!(roots), "{v:#}");
        assert_eq!(v["notExpanded"], json!([]));
        assert!(
            v["limits"]
                .as_array()
                .unwrap()
                .iter()
                .any(|l| l.as_str().unwrap().contains("reachCut")),
            "{v:#}"
        );
    }
}
