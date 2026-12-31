//! Effects a root cannot reach once literal Boolean arguments are followed
//! (G23), and once the table a record argument holds is followed (G33).
//!
//! The capability cone already drops a fact behind `if P then` when every call
//! path binds `P` to the opposite literal ([`crate::engine::l4::param_guard`]),
//! but only through non-recursive singleton SCCs: a recursive SCC shares one
//! cone across its members, so a requirement on one member's parameter has
//! nowhere to live. A literal passed through such an SCC would leave the effect
//! in the caller's cone, and `prove` would answer `yes` for a path that cannot
//! run.
//!
//! G33: a routine that takes a record as a `Variant`, reads its table with
//! `RecRef.GetTable(Variant)` and branches on `case RecRef.Number of
//! Database::"T": …` runs a branch only for the table its caller passes. Base
//! Application's `ApprovalsMgmt.PreventDeletingRecordWithOpenApprovalEntry` is
//! called from a Requisition Line's `OnDelete` with its own `Rec`, so its `Gen.
//! Journal Batch` branch (into the workflow engine) cannot run from there
//! ([`TableFrame`]).
//!
//! This is a per-root reachability over the snapshot's own edges (the graph the
//! cone was built over), whose state is a routine plus the known values of its
//! usable guard parameters (the cone's own [`param_guard`] frames) and the known
//! tables of its usable table parameters:
//! - an edge from a site whose requirements contradict the known values is not
//!   followed;
//! - a direct, variable-typed or interface call (G34: an implementer takes the
//!   arguments by position) binds the callee's usable parameters from a
//!   `true`/`false` argument, a record variable of known table, or the
//!   caller's own known parameter it forwards; every other edge kind (events,
//!   triggers, object runs) binds nothing.
//!
//! G34 adds the RecordRef/Variant value flow ([`RecRefFlow`]): a callee's
//! parameter (or its instance's global) that a guard reads, directly or
//! through what it is passed on to, is bound to the tables the argument's
//! atoms evaluate to in the caller's state, and an exit guard `if R.Number <>
//! Database::"T" then exit;` makes every later site of its routine require
//! `R` to have held `T`.
//!
//! r3 E1 adds Integer, Option and Enum values ([`values`]): a usable value
//! parameter is bound from an integer literal, an option or enum label, or
//! the caller's own bound parameter, and prunes the `case` arms (and `else`)
//! and `if =` / `<>` / `in` branches it cannot take.
//!
//! An operation is UNREACHABLE when its routine is reached with guards ignored
//! but no reached state of that routine satisfies the operation's own
//! requirements. An effect is unreachable only when every one of its origin
//! operations is: a graph or id mismatch (a routine not reached even without
//! guards) never drops an effect, and a search over [`STATE_CAP`] states gives
//! up and drops nothing.
//!
//! [`param_guard`]: crate::engine::l4::param_guard

use crate::engine::l4::param_guard::{
    FrameGuards, PlatformSites, Req, SiteCallees, frame_guards_over,
};
use crate::engine::l5::commit_scope::CbGraph;
use crate::engine::l5::digest::{Crossing, CrossingSite, DigestEffectResult};
pub(crate) use crate::engine::l5::recref_flow::KeptElsewhere;
use crate::engine::l5::recref_flow::{
    Atom, Atoms, RecRefFlow, RelevantGlobals, RelevantParams, TSet, TableNumbers, eval, may_pass,
};
use crate::engine::l5::snapshot::{CapabilitySnapshot, SnapshotGraphEdge};
use crate::engine::l5::terminal_facts::TerminalFacts;
use crate::engine::l5::traps::{TrapCallee, TrapKind, call_trap, is_try_function};
use crate::fxhash::{FxHashMap, FxHashSet};
use crate::program::body::features::{PCFNNode, TableCase};
use crate::program::model::calls::CallTarget;
use crate::program::model::events::PageRunStep;
use crate::program::model::workspace::{Model, ModelRoutine};
use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

#[path = "literal_routes.rs"]
pub mod routes;

#[path = "literal_lost.rs"]
pub(crate) mod lost;

#[path = "literal_counts.rs"]
mod counts;

#[path = "literal_values.rs"]
pub(crate) mod values;

#[path = "method_choice.rs"]
pub(crate) mod method_choice;

#[path = "literal_flow.rs"]
mod lflow;

/// `aldump --literal-pruning-stats` (the pruning's whole-workspace counts).
#[path = "literal_stats.rs"]
pub mod stats;

#[path = "literal_temp.rs"]
mod temp;

#[cfg(test)]
#[path = "literal_flow_tests.rs"]
mod lflow_tests;

pub(crate) use lflow::{GuardKind, LoopKind, RouteGuard, guards_of};
use values::{VSet, ValueFrame, ValueReq};

/// r3 E2: the most cached flow evaluations kept at once; past it the cache
/// starts over (an evaluation depends only on its key, so a rebuilt one is
/// the same).
const FLOW_CACHE_MAX: usize = 200_000;

/// r3 E2: a publisher parameter whose loaded subscribers are proven unable to
/// change it ([`lflow`]'s keep verdict): what an answer that relies on it
/// states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeepInfo {
    /// The publisher, `Codeunit "X"::OnSomething`.
    pub publisher: String,
    /// The parameter's name as declared.
    pub parameter: String,
    /// The loaded subscribers considered (`Codeunit "Y"::Handler`), sorted;
    /// empty when none is loaded.
    pub subscribers: Vec<String>,
    /// r3 §7 R1: the universe whose subscribers were considered, in words
    /// ([`universe_words`]).
    pub universe: String,
}

/// r3 §7 R1: the universe a model's subscriber inventory covers, in words:
/// the primary app, with its loaded dependencies when the model holds
/// dependency code (a test universe's primary app is the test app).
pub(crate) fn universe_words(model: &Model) -> String {
    let app = model
        .primary_app
        .as_ref()
        .map_or("the workspace app", |a| a.name.as_str());
    let deps = model
        .workspace
        .routines
        .iter()
        .any(|r| r.source_anchor.source_unit_id.starts_with("dep:"));
    if deps {
        format!("{app} with its loaded dependencies")
    } else {
        format!("{app} alone")
    }
}

/// r3 §7 R1: one publisher assumption with the sites it rules out, the one
/// template prove, explain and digest print and the `assumptionRecords`
/// entry they carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssumptionRecord {
    pub keep: KeepInfo,
    /// The sites (`file:line`, 1-based) the assumption rules out, in file
    /// then line order, each once.
    pub rules_out: Vec<String>,
}

impl AssumptionRecord {
    /// The records of `(assumption, site)` pairs: one per assumption, in
    /// first-seen order, its sites sorted by file then line and distinct.
    pub(crate) fn collect<'k>(
        pairs: impl IntoIterator<Item = (&'k KeepInfo, Option<String>)>,
    ) -> Vec<AssumptionRecord> {
        let mut out: Vec<AssumptionRecord> = Vec::new();
        for (k, site) in pairs {
            let at = match out.iter().position(|r| &r.keep == k) {
                Some(at) => at,
                None => {
                    out.push(AssumptionRecord {
                        keep: k.clone(),
                        rules_out: Vec::new(),
                    });
                    out.len() - 1
                }
            };
            if let Some(s) = site
                && !out[at].rules_out.contains(&s)
            {
                out[at].rules_out.push(s);
            }
        }
        let key = |s: &String| -> (String, u32) {
            match s.rsplit_once(':') {
                Some((f, l)) if l.parse::<u32>().is_ok() => (f.to_string(), l.parse().unwrap_or(0)),
                _ => (s.clone(), 0),
            }
        };
        for r in &mut out {
            r.rules_out.sort_by_key(key);
        }
        out
    }

    /// The sentence (r3 §7 R1): the closure assumption, then what it rules
    /// out. A site in other records too needs their assumptions as well:
    /// [`Self::sentences`] states such sites with all of them.
    #[cfg(test)]
    pub(crate) fn sentence(&self) -> String {
        Self::joint_sentence(&[&self.keep], &self.rules_out)
    }

    /// The sentences of `records` (r3 §7 R1): its sites grouped by the
    /// records that list them, one sentence per group naming every
    /// assumption the group's sites need together (a site ruled out only by
    /// two publishers' keeps is stated with both, never as if either alone
    /// ruled it out). Groups in the order their first site is met (records
    /// in order, then their sites); a record with no site stands alone.
    pub(crate) fn sentences(records: &[AssumptionRecord]) -> Vec<String> {
        let mut groups: Vec<(Vec<usize>, Vec<String>)> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for (ri, r) in records.iter().enumerate() {
            if r.rules_out.is_empty() {
                groups.push((vec![ri], Vec::new()));
            }
            for site in &r.rules_out {
                if !seen.insert(site.as_str()) {
                    continue;
                }
                let with: Vec<usize> = records
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| x.rules_out.contains(site))
                    .map(|(j, _)| j)
                    .collect();
                match groups.iter_mut().find(|(w, s)| *w == with && !s.is_empty()) {
                    Some((_, sites)) => sites.push(site.clone()),
                    None => groups.push((with, vec![site.clone()])),
                }
            }
        }
        groups
            .iter()
            .map(|(with, sites)| {
                let keeps: Vec<&KeepInfo> = with.iter().map(|&j| &records[j].keep).collect();
                Self::joint_sentence(&keeps, sites)
            })
            .collect()
    }

    /// One sentence: the assumptions `keeps` (all needed together), then the
    /// sites they rule out.
    fn joint_sentence(keeps: &[&KeepInfo], sites: &[String]) -> String {
        let clause = |k: &KeepInfo| -> String {
            if k.subscribers.is_empty() {
                format!(
                    "assumes {} has no loaded subscriber, so {} keeps its value ({}; no \
                     additional subscribers assumed)",
                    k.publisher, k.parameter, k.universe
                )
            } else {
                format!(
                    "assumes no subscribers beyond those considered in {} ({}), none of which \
                     changes {}",
                    k.universe,
                    k.subscribers.join(", "),
                    k.parameter
                )
            }
        };
        let mut s = match keeps {
            [] => String::new(),
            [one] => clause(one),
            [first, rest @ ..]
                if first.subscribers.is_empty()
                    && rest.iter().all(|k| {
                        k.subscribers.is_empty()
                            && k.parameter == first.parameter
                            && k.universe == first.universe
                    }) =>
            {
                let names: Vec<&str> = keeps.iter().map(|k| k.publisher.as_str()).collect();
                let (last, head) = names.split_last().unwrap_or((&"", &[]));
                format!(
                    "assumes {} and {last} have no loaded subscriber, so {} keeps its value ({}; \
                     no additional subscribers assumed)",
                    head.join(", "),
                    first.parameter,
                    first.universe
                )
            }
            _ => keeps
                .iter()
                .map(|k| clause(k))
                .collect::<Vec<_>>()
                .join(", and "),
        };
        match sites {
            [] => {}
            [one] => s.push_str(&format!("; rules out {one}")),
            [first, ..] => s.push_str(&format!(
                "; rules out {} sites (first: {first})",
                sites.len()
            )),
        }
        s
    }

    /// The `assumptionRecords` entry (additive).
    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "publisher": self.keep.publisher,
            "parameter": self.keep.parameter,
            "universe": self.keep.universe,
            "subscribersConsidered": self.keep.subscribers,
            "rulesOut": self.rules_out,
        })
    }
}

impl KeepInfo {
    /// The compact form a digest row carries: `<publisher> keeps <param>
    /// (no loaded subscriber)` or `(subscribers: …)`.
    pub(crate) fn short(&self) -> String {
        if self.subscribers.is_empty() {
            format!(
                "{} keeps {} (no loaded subscriber)",
                self.publisher, self.parameter
            )
        } else {
            format!(
                "{} keeps {} (subscribers: {})",
                self.publisher,
                self.parameter,
                self.subscribers.join(", ")
            )
        }
    }

    /// The plain-English statement of the assumption.
    pub(crate) fn statement(&self) -> String {
        if self.subscribers.is_empty() {
            format!(
                "{} has no loaded subscriber, so {} keeps its value",
                self.publisher, self.parameter
            )
        } else {
            format!(
                "the loaded subscribers of {} ({}) do not change {}",
                self.publisher,
                self.subscribers.join(", "),
                self.parameter
            )
        }
    }
}

/// r3 §7 R5: the guards of a route that crosses into dependency code, and
/// how many routines on it had no statement tree (their guards not
/// analyzed).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RouteGuardSet {
    pub guards: Vec<RouteGuard>,
    pub unanalyzed: usize,
}

/// r3 E2: what the literal reach adds to one effect row for a reader: the
/// loaded-subscriber assumptions its removal rests on, and its witness
/// route's guards.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FlowNotes {
    /// The row is unreachable only because these publishers' loaded
    /// subscribers keep a value, all of them needed together (empty: not by
    /// an assumption).
    pub assumed: Vec<KeepInfo>,
    /// The guards on the row's listed witness route, outermost first
    /// (`None`: no route was replayed).
    pub guards: Option<Vec<RouteGuard>>,
    /// r3 §7 R5: a boundary group's route was replayed only up to the
    /// dependency entry (the routines beyond it, or one of them, had no
    /// statement tree, or no witness through the entry was kept): its
    /// guards beyond the entry were not analyzed, and `guards` counts the
    /// analyzed part only.
    pub beyond_unanalyzed: bool,
    /// B7/L23: an error row's traps ([`TrapVerdict`]); `None` off error
    /// rows, and when no trap is on its routes or no search decided it.
    pub trap: Option<TrapVerdict>,
    /// B7 review: the row is [`TrapVerdict::Caught`] and a checked run with
    /// no write pending within the root is in the root's reach, so the
    /// ruling may rest on it: it holds only if the root's own callers have
    /// no write pending when they call the root ([`TrapScope::clean_checked`]).
    pub trap_assumes_clean_entry: bool,
    /// B7 review round 2: as `trap_assumes_clean_entry`, and the clean run
    /// is clean only because a `Commit()` before it ends the write: the
    /// ruling also assumes the root's callers do not call it under
    /// `[CommitBehavior(Ignore)]` or `(Error)` ([`TrapScope::clean_by_commit`]).
    pub trap_assumes_normal_commit: bool,
    /// ENG-1134: the row is [`TrapVerdict::Caught`] and may be a collectible error.
    pub collected_above: Option<crate::engine::l5::traps::CollectedAbove>,
    /// ENG-762: the row is [`TrapVerdict::Caught`] on every CODE route, but not on the walk over
    /// every edge: the error may leave the root through a configured dispatch (its own route, or
    /// a write the dispatch leaves pending at a checked run).
    pub escapes_by_arm: bool,
    /// L30: the routines with `[ErrorBehavior(ErrorBehavior::Collect)]` on
    /// the row's listed route (the root first): a collectible error raised
    /// under one is collected and raised when it ends, unless the code
    /// clears it ([`crate::engine::l5::traps`]). Empty off error rows.
    pub collected_by: Vec<String>,
    /// ENG-1056: the row runs only if a RecordRef's lost table is the one a check asks for
    /// ([`lost`]): no `yes`, and it rules out `no`.
    /// Noted only for a reader whose question may read the row ([`lost::LostMark`]).
    pub lost: Option<Arc<lost::LostTable>>,
    /// ENG-1056: a group row's resources of which the same holds.
    pub lost_resources: Vec<(String, Arc<lost::LostTable>)>,
}

/// r4 final (c05): a route's guards counted by population: (enclosing
/// conditions, how many of them evaluated, earlier exits, how many of them
/// evaluated). The enclosing count is the route's full count, the
/// population `prove --site`'s "of M enclosing conditions" counts; every
/// reader of a route's guards counts through this one function.
pub(crate) fn route_guard_counts(g: &[RouteGuard]) -> (usize, usize, usize, usize) {
    g.iter().fold((0, 0, 0, 0), |(n, k, e, j), x| {
        let ev = usize::from(x.evaluated);
        if x.kind.encloses() {
            (n + 1, k + ev, e, j)
        } else {
            (n, k, e + 1, j + ev)
        }
    })
}

/// r3 §7 R5: the condition words of a row whose route was replayed
/// (`N guards on the route, k evaluated`, or `on the analyzed route` with
/// the boundary when the guards beyond the dependency entry were not
/// analyzed); `None` when no route was replayed, or a fully analyzed route
/// has no guard (the row's class label then says it). prove, explain and
/// digest print this form alike.
///
/// r4 final (c05): `N` counts every enclosing condition of the route's
/// sites (the population of `prove --site`'s "of M enclosing conditions",
/// loops included), never a displayed subset, and `k` counts over the same
/// guards; the earlier `if … then exit` checks the route passes are counted
/// apart, as prove's listing does not count them among its enclosing
/// conditions: `N guards, E earlier exits on the route; none evaluated`
/// (or `k guards and j exits evaluated`).
pub(crate) fn route_condition_words(notes: Option<&FlowNotes>) -> Option<String> {
    let n = notes?;
    let g = n.guards.as_ref()?;
    if g.is_empty() && !n.beyond_unanalyzed {
        return None;
    }
    let (enclosing, evaluated, exits, exits_evaluated) = route_guard_counts(g);
    let count = if enclosing == 1 {
        "1 guard".to_string()
    } else {
        format!("{enclosing} guards")
    };
    let route = if n.beyond_unanalyzed {
        "the analyzed route"
    } else {
        "the route"
    };
    // Engine limits wave 2 (compact card): with earlier exits, both counts
    // first and the evaluated ones after (`9 guards, 3 earlier exits on the
    // route; none evaluated`), so the common all-zero case is short.
    let words = if exits == 0 {
        format!("{count} on {route}, {evaluated} evaluated")
    } else {
        let exits_word = if exits == 1 {
            "1 earlier exit".to_string()
        } else {
            format!("{exits} earlier exits")
        };
        let guards_ev = |k: usize| {
            if k == 1 {
                "1 guard".to_string()
            } else {
                format!("{k} guards")
            }
        };
        let exits_ev = |k: usize| {
            if k == 1 {
                "1 exit".to_string()
            } else {
                format!("{k} exits")
            }
        };
        let ev = match (evaluated, exits_evaluated) {
            (0, 0) => "none evaluated".to_string(),
            (k, 0) => format!("{} evaluated", guards_ev(k)),
            (0, j) => format!("{} evaluated", exits_ev(j)),
            (k, j) => format!("{} and {} evaluated", guards_ev(k), exits_ev(j)),
        };
        format!("{count}, {exits_word} on {route}; {ev}")
    };
    Some(if n.beyond_unanalyzed {
        format!("{words}; guards beyond the dependency entry: not analyzed")
    } else {
        words
    })
}

/// The most (routine, bindings) states one root's search visits.
pub(crate) const STATE_CAP: usize = 400_000;

/// A search checks its cancellation closure once per this many states.
const CANCEL_EVERY: usize = 4096;

/// W2-0b: the most states all cached suffix trees of one read hold together
/// (design §3.4.3 item 3); one tree holds at most [`STATE_CAP`].
const SUFFIX_CACHE_STATES: usize = 4 * STATE_CAP;

/// The routines a path of `steps` from `start` visits, `start` first.
fn routines_of<'a>(start: &'a str, steps: &[Step<'a>]) -> Vec<&'a str> {
    match steps.first() {
        None => vec![start],
        Some(first) => std::iter::once(first.from)
            .chain(steps.iter().map(|s| s.to))
            .collect(),
    }
}

/// One crossing's entries into dependency code from one root
/// ([`LiteralReach::crossing_entries`]): (caller state, the crossing edge,
/// the callee's bindings).
pub(crate) struct CrossingEntries<'a>(Vec<(State<'a>, Step<'a>, Bindings)>);

impl CrossingEntries<'_> {
    /// No entry (a crossing the root's search never takes). Tests only.
    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        CrossingEntries(Vec::new())
    }

    /// How many distinct entry states the crossing has. Tests only.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// What [`LiteralReach::group_witness`] found (design §3.4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupWitness<'a> {
    /// A path that traverses the crossing: `steps[entry]` is the crossing's
    /// edge; `terminal` is the live operation the last step's routine owns.
    Through {
        steps: Vec<Step<'a>>,
        entry: usize,
        terminal: String,
    },
    /// A suffix search stopped early and the root tree's own path does not
    /// traverse the crossing: real, but never evidence of "beyond X".
    Outside {
        steps: Vec<Step<'a>>,
        terminal: String,
        reason: Stop,
    },
    /// No witness: the searches completed and found none (`None`), or one
    /// stopped early and the root tree has no path either.
    Unavailable(Option<Stop>),
}

impl<'a> GroupWitness<'a> {
    /// The routines the witness visits, root first; empty when unavailable.
    pub(crate) fn routines(&self) -> Vec<&'a str> {
        match self {
            GroupWitness::Through { steps, .. } | GroupWitness::Outside { steps, .. } => steps
                .first()
                .map_or(Vec::new(), |s| routines_of(s.from, steps)),
            GroupWitness::Unavailable(_) => Vec::new(),
        }
    }
}

/// W2-0b: the suffix trees of one read, by entry state `(target,
/// bindings)` (design §3.4.3 item 2). A suffix depends on nothing but its
/// entry state, so one tree serves every root, crossing and resource that
/// enters there. Bounded twice: [`STATE_CAP`] per tree (a larger search is
/// `Stop::Capped`, and that outcome is cached too), and an aggregate state
/// budget over all trees held, kept by evicting the OLDEST insertion first,
/// so what is evicted depends only on the order of requests, never on
/// timing. An evicted tree is rebuilt on its next request, with the same
/// result.
///
/// TLS-22: one cache serves every worker of the literal pass. A tree is a
/// pure function of its entry state and `per_tree` (the search is first in,
/// first out over snapshot-ordered edges), so which worker builds it, and
/// whether it was evicted and rebuilt, cannot change an answer; only the
/// counters vary with timing. Searches run outside the lock.
pub(crate) struct SuffixCache<'a> {
    inner: std::sync::Mutex<SuffixInner<'a>>,
    per_tree: usize,
    budget: usize,
    /// Tests: runs after a tree lookup misses, the lock released, before the
    /// search (TLS-22 forces two workers to miss one entry state).
    #[cfg(test)]
    miss_hook: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

struct SuffixInner<'a> {
    trees: HashMap<State<'a>, Result<Arc<LiveTree<'a>>, Stop>>,
    order: VecDeque<State<'a>>,
    held: usize,
    /// W2-0c: per entry target, the routines reached with guards ignored (a
    /// set per distinct target routine, so few and small next to the trees).
    plain: HashMap<&'a str, Arc<HashSet<&'a str>>>,
    stats: SuffixStats,
}

/// A [`SuffixCache`]'s counters (diagnostics: no output reads them).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SuffixStats {
    /// Searches run (a duplicate counts; a cancelled one too).
    pub(crate) built: usize,
    pub(crate) evicted: usize,
    pub(crate) peak_held: usize,
    /// The states the held trees hold together.
    pub(crate) held: usize,
    /// Trees a worker built while another worker's equal tree was inserted
    /// first (dropped; TLS-22).
    pub(crate) duplicate: usize,
    /// Requests a held tree answered (no search).
    pub(crate) hits: usize,
}

impl Default for SuffixCache<'_> {
    fn default() -> Self {
        SuffixCache::with_limits(STATE_CAP, SUFFIX_CACHE_STATES)
    }
}

/// A lock that a panicked holder does not poison: what it guards is whole
/// after each insert.
fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl<'a> SuffixCache<'a> {
    /// A cache whose trees hold at most `per_tree` states each and
    /// `budget` together.
    pub(crate) fn with_limits(per_tree: usize, budget: usize) -> Self {
        SuffixCache {
            inner: std::sync::Mutex::new(SuffixInner {
                trees: HashMap::new(),
                order: VecDeque::new(),
                held: 0,
                plain: HashMap::new(),
                stats: SuffixStats::default(),
            }),
            per_tree,
            budget: budget.max(per_tree),
            #[cfg(test)]
            miss_hook: std::sync::Mutex::new(None),
        }
    }

    /// The counters now (tests; the literal pass's trace counters).
    pub(crate) fn stats(&self) -> SuffixStats {
        let c = lock(&self.inner);
        SuffixStats {
            held: c.held,
            ..c.stats
        }
    }

    /// Tests: set the hook [`Self::get`] runs after a miss.
    #[cfg(test)]
    pub(crate) fn set_miss_hook(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.miss_hook) = Some(f);
    }

    /// The suffix tree from `start`, built on first use.
    fn get(
        &self,
        reach: &LiteralReach<'a>,
        start: State<'a>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Arc<LiveTree<'a>>, Stop> {
        {
            let mut c = lock(&self.inner);
            if let Some(t) = c.trees.get(&start) {
                let t = t.clone();
                c.stats.hits += 1;
                return t;
            }
        }
        #[cfg(test)]
        {
            // Cloned out first: the hook may block, and must not hold the lock.
            let hook = lock(&self.miss_hook).clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        let built = reach.tree_from(start.clone(), self.per_tree, cancel);
        let mut c = lock(&self.inner);
        c.stats.built += 1;
        // A cancelled search is no property of the entry: not cached.
        if matches!(built, Err(Stop::Cancelled)) {
            return Err(Stop::Cancelled);
        }
        // Another worker inserted it meanwhile: the same tree; keep theirs.
        if let Some(t) = c.trees.get(&start) {
            let t = t.clone();
            c.stats.duplicate += 1;
            return t;
        }
        let n = built.as_ref().map_or(0, |t| t.len());
        // Evicted trees are freed after the lock is released: a large tree's
        // free would block every worker's lookup.
        let mut evicted = Vec::new();
        while c.held + n > self.budget {
            let Some(old) = c.order.pop_front() else {
                break;
            };
            if let Some(Ok(t)) = c.trees.remove(&old) {
                c.held -= t.len();
                evicted.push(t);
            }
            c.stats.evicted += 1;
        }
        let built = built.map(Arc::new);
        c.trees.insert(start.clone(), built.clone());
        c.order.push_back(start);
        c.held += n;
        c.stats.peak_held = c.stats.peak_held.max(c.held);
        drop(c);
        drop(evicted);
        built
    }

    /// The routines `from` reaches with guards ignored, built on first use
    /// (outside the lock: a whole-graph search).
    fn plain(&self, reach: &LiteralReach<'a>, from: &'a str) -> Arc<HashSet<&'a str>> {
        if let Some(p) = lock(&self.inner).plain.get(from) {
            return Arc::clone(p);
        }
        let p = Arc::new(reach.plain_reach(from));
        Arc::clone(lock(&self.inner).plain.entry(from).or_insert(p))
    }
}

/// W2-0c (design §3.3.1): whether a crossing reaches one of its group's
/// resources, judged from the crossing's own entry states, not the root's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceStatus {
    /// A live state of a candidate operation's owner is reached beyond the
    /// crossing.
    Reachable,
    /// Every suffix search completed, a candidate's owner is reached with
    /// guards ignored, and no state of it lets the operation run: the
    /// resource is not written beyond this crossing.
    Disproved,
    /// Nothing concluded, for the reason given. Never deletes the resource.
    NotEstablished(Undecided),
}

/// Why a [`ResourceStatus`] is not established.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Undecided {
    /// The root's search never takes the crossing's edges.
    NoEntry,
    /// No candidate operation, or one that names none.
    NoOperation,
    /// A suffix search stopped early (cap or cancellation).
    SearchStopped,
    /// No candidate's owner is reached even with guards ignored: the cone
    /// followed a graph this search does not, so nothing is concluded.
    OwnerNotReached,
    /// Not a table write: W2-0c judges table writes only (an event's or a
    /// read's resources are never dropped).
    KindNotJudged,
}

/// A table requirement in one routine's frame: (parameter index, whether its
/// table must be IN the set (else NOT in it), the folded table names).
type TableReq = (u32, bool, Arc<[String]>);

/// G34: a requirement that what `atoms` stand for (in the routine's terms)
/// holds one of the tables.
type AtomReq = (Atoms, Arc<[String]>);

/// Known parameter values, each list sorted by parameter index: Booleans, and
/// the folded names of the tables a record argument may hold (`""`: none).
/// G34: and the tables the routine's own instance's globals may hold.
/// r3 E1: and the Integer, Option and Enum values a parameter may hold
/// ([`values`]); a parameter absent here holds an unknown value.
/// r3 E2: and the entry values of the parameters the routine's flow program
/// reads that neither list above binds ([`lflow`]).
/// ENG-1026: and whether a record argument is temporary ([`temp`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Bindings {
    bools: Vec<(u32, bool)>,
    tables: Vec<(u32, TSet)>,
    globals: Vec<(Arc<str>, TSet)>,
    values: Vec<(u32, VSet)>,
    flow: Vec<(u32, VSet)>,
    temps: temp::Temps,
}

impl Bindings {
    /// r3 E2: parameter `i`'s known entry value, from whichever list binds it.
    fn entry_value(&self, i: u32) -> Option<VSet> {
        if let Some((_, v)) = self.flow.iter().find(|(k, _)| *k == i) {
            return Some(Arc::clone(v));
        }
        if let Some(&(_, b)) = self.bools.iter().find(|(k, _)| *k == i) {
            return Some(Arc::from([values::Val::Bool(b)]));
        }
        self.values
            .iter()
            .find(|(k, _)| *k == i)
            .map(|(_, v)| Arc::clone(v))
    }
}

/// r3 E2: which publisher keep verdicts ([`lflow`]) a search follows: all of
/// them (the loaded-subscribers world), none (the strict world), or (r3 §7
/// R1) only the listed ones, sorted, every other publisher pass writing its
/// `var` arguments. The last one finds which keeps a ruling depends on
/// ([`LiteralReach::relied_keeps`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Keeps {
    All,
    None,
    Only(Arc<[u32]>),
}

impl Keeps {
    /// Whether keep verdict `k` is followed.
    fn follows(&self, k: u32) -> bool {
        match self {
            Keeps::All => true,
            Keeps::None => false,
            Keeps::Only(ks) => ks.binary_search(&k).is_ok(),
        }
    }
}

/// r3 §7 R1: a root's guarded search with every keep verdict followed, as a
/// graph ([`LiteralReach::keep_graph`]): its states in visit order (the
/// root's first), each one's index, each one's successors, and the keep
/// verdicts each one's flow evaluation asked about. [`LiteralReach::dead_under`]
/// replays it under fewer keeps.
struct KeepGraph<'a> {
    states: Vec<State<'a>>,
    index: HashMap<State<'a>, usize>,
    succ: Vec<Vec<usize>>,
    asked: Vec<Vec<u32>>,
}

/// [`Keeps::All`], to pass by reference.
const ALL: &Keeps = &Keeps::All;
/// [`Keeps::None`], to pass by reference.
const NONE: &Keeps = &Keeps::None;

/// r3 E2: the flow evaluation cache key: (the program, by address: the
/// programs never move once built; entry values; which publisher keeps are
/// followed). No borrowed id, so the reach stays covariant in its lifetime.
type FlowKey = (usize, Vec<(u32, VSet)>, Keeps);

/// [`LiteralReach::unreachable_effects_noted`]'s result: the dead effects,
/// per group its dead resources, and per effect dead only by an assumption
/// the keep verdicts it rests on.
/// Round-4 literal routes: and of the call sites asked about, those that
/// cannot run from the root (without relying on a publisher keep), and
/// (r4 final) the interface call sites among them whose implementation the
/// literal arguments fix on every route ([`LiteralReach::narrowed_sites`]).
pub(crate) type NotedUnreachable = (
    HashSet<usize>,
    HashMap<usize, Vec<String>>,
    HashMap<usize, Vec<KeepInfo>>,
    Vec<String>,
    Vec<String>,
);

fn contradicts(reqs: &[Req], b: &Bindings) -> bool {
    reqs.iter()
        .any(|&(i, v)| b.bools.iter().any(|&(j, w)| j == i && w != v))
}

/// Whether no table of `held` meets a requirement that it be (or not be) in `set`. A table that
/// may be one of `set` meets both (ENG-1302).
fn violates(held: &TSet, must_be_in: bool, set: &[String], numbers: &TableNumbers) -> bool {
    !(held.iter()).any(|t| may_pass(t, must_be_in, set, numbers))
}

fn contradicts_tables(reqs: &[TableReq], b: &Bindings, numbers: &TableNumbers) -> bool {
    reqs.iter().any(|(i, must_be_in, set)| {
        b.tables
            .iter()
            .any(|(j, t)| j == i && violates(t, *must_be_in, set, numbers))
    })
}

fn contradicts_atoms(reqs: &[AtomReq], b: &Bindings, numbers: &TableNumbers) -> bool {
    reqs.iter().any(|(atoms, set)| {
        eval(atoms, &b.tables, &b.globals).is_some_and(|held| violates(&held, true, set, numbers))
    })
}

/// G34: one routine's exit guards: past a top-level `if R.Number <>
/// Database::"T" then exit;`, every site requires `R` to have held `T` there.
/// `R` is a parameter or local bound by nothing before the guard (so it holds
/// its entry value, or no table), or an object global (its instance's value
/// at any time). A rebinding after it does not matter: the guard already ran.
fn exit_guards(flow: &RecRefFlow, i: usize) -> HashMap<String, Vec<AtomReq>> {
    let mut out: HashMap<String, Vec<AtomReq>> = HashMap::new();
    let anytime = |n: &str| matches!(flow.initial_atom(i, n), Some(Atom::Global(_)));
    for (rec, tables, ids) in crate::engine::l5::recref_flow::exit_guards(
        flow.routine(i),
        anytime,
        flow.kept(),
        flow.shadowed(),
    ) {
        let Some(init) = flow.initial_atom(i, &rec) else {
            continue;
        };
        let req: AtomReq = (Atoms::from([init]), tables.into());
        for id in ids {
            out.entry(id).or_default().push(req.clone());
        }
    }
    crate::engine::l4::param_guard::alias_error_ops(flow.routine(i), &mut out);
    out
}

/// G33: one routine's table frame. A parameter is USABLE when it is a
/// by-value `Variant` that is never assigned, read by `R.GetTable(P)` for a
/// LOCAL RecordRef `R` that nothing else binds (no other `GetTable`, no `Open`
/// or `Get`, no assignment to it, and no alias: `A := R` shares it, so a bind
/// through `A` binds `R`; an assignment into an array of RecordRefs or Variants,
/// whose right side the IR does not keep, may be one). Then `R.Number` is `P`'s table wherever `R` is bound
/// (before that a branch on it takes none of the `Database::"T"` patterns, so
/// requiring the table can only keep a branch that cannot run, never drop one
/// that can). A call that passes `R` or `P` on may change them, but only for
/// what runs after it: a `case R.Number` guards its branches only when every
/// such call sits inside that `case` and the `case` is in no loop (Base
/// Application's approval code raises an `ElseCase` event with both from its
/// `else` branch).
#[derive(Debug, Default)]
struct TableFrame {
    usable: Vec<u32>,
    /// Operation id / call-site id -> the table requirements for it to run.
    by_site: HashMap<String, Vec<TableReq>>,
}

fn table_frame(r: &ModelRoutine) -> Option<TableFrame> {
    use crate::program::body::features::PCallee;
    let tree = r.statement_tree.as_ref()?;
    // A routine with a `with` is opaque to name resolution (sol on ENG-30): a receiver or
    // argument named in it may be the `with` receiver's field.
    if crate::program::body::features::names_opaque(Some(tree), r.body_available) {
        return None;
    }
    let lc = |s: &str| s.trim().trim_matches('"').fold_identifier();
    // R (folded) -> the parameter index its one GetTable reads.
    let mut bound: HashMap<String, u32> = HashMap::new();
    // R (folded) -> the call sites that pass R or its P on.
    let mut escapes: HashMap<String, HashSet<String>> = HashMap::new();
    // ENG-160: the binds (call sites and `Get` record operations), once per routine.
    let sites = crate::program::model::recref_alias::bind_sites(r);
    let into_holder_array = r
        .var_assignments
        .iter()
        .any(|a| crate::program::model::recref_alias::into_holder_array(r, a));
    // ENG-176: every text that names a variable is resolved by the routine's scope (`this.X` is
    // the global, a quoted `"this.X"` the local of that name), never compared by its text.
    let scope = crate::program::model::recref_alias::HolderScope::of(r);
    let names = |text: &str, k: crate::program::model::recref_alias::HolderKey| {
        scope.text(text).is_some_and(|h| h.key == k)
    };
    for (i, v) in r.variables.own().iter().enumerate().filter(|(_, v)| {
        !v.is_parameter
            && v.scope.as_deref() == Some("local")
            && v.declared_type.trim().eq_fold_identifier("recordref")
    }) {
        let k = crate::program::model::recref_alias::HolderKey::Own(i as u32);
        let r_lc = lc(&v.name);
        if into_holder_array
            || r.var_assignments.iter().any(|a| {
                names(&a.lhs_text, k) || a.rhs_text.as_deref().is_some_and(|w| names(w, k))
            })
            // ENG-175: a ternary receiver or argument may be R (BC 28.4: the chosen branch).
            || r.call_sites
                .iter()
                .any(|cs| cs.ternary_holders().iter().any(|a| names(a, k)))
        {
            continue;
        }
        let mut source: Option<u32> = None;
        let mut ok = true;
        let mut passed: HashSet<String> = HashSet::new();
        for cs in &r.call_sites {
            if cs.argument_texts.iter().any(|a| names(a, k)) {
                passed.insert(cs.id.clone());
            }
            let PCallee::Member { receiver, method } = &cs.callee else {
                continue;
            };
            if !names(receiver, k) {
                continue;
            }
            match method.fold_identifier().as_str() {
                "gettable" => {
                    // The parameter the argument names (a parameter is the routine's own).
                    let p = cs
                        .argument_texts
                        .first()
                        .and_then(|a| scope.text(a))
                        .map(|h| scope.variable(h.key))
                        .filter(|v| v.is_parameter)
                        .and_then(|v| v.parameter_index);
                    match (source, p) {
                        (None, Some(p)) => source = Some(p),
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                "open" => {
                    ok = false;
                    break;
                }
                _ => {}
            }
        }
        // ENG-160: `R.Get(Id)` binds it too (a record operation, not a call site).
        let got = sites.iter().any(|s| {
            s.how == crate::program::model::recref_alias::RecRefBind::Get && names(s.receiver, k)
        });
        if let (true, false, Some(p)) = (ok, got, source) {
            bound.insert(r_lc.clone(), p);
            escapes.insert(r_lc, passed);
        }
    }
    // A usable parameter: a by-value Variant, never assigned. A call passing it
    // on (but its GetTable) is an escape of its RecordRef.
    bound.retain(|r_lc, p| {
        let Some(param) = r.parameters.iter().find(|x| x.index == *p) else {
            return false;
        };
        let Some(pk) = scope.logical(&param.name) else {
            return false;
        };
        if param.is_var
            || !param.type_text.trim().eq_fold_identifier("variant")
            || r.var_assignments.iter().any(|a| names(&a.lhs_text, pk))
        {
            return false;
        }
        let e = escapes.entry(r_lc.clone()).or_default();
        for cs in &r.call_sites {
            // ENG-175 (sol): a ternary leaf may be the value passed.
            let passes = cs
                .argument_texts
                .iter()
                .chain(cs.ternary_holders())
                .any(|a| names(a, pk));
            let is_gettable = matches!(&cs.callee, PCallee::Member { method, .. }
                if method.eq_fold_identifier("gettable"));
            if passes && !is_gettable {
                e.insert(cs.id.clone());
            }
        }
        true
    });
    if bound.is_empty() {
        return None;
    }
    let mut by_site: HashMap<String, Vec<TableReq>> = HashMap::new();
    let cx = TableWalk {
        bound: &bound,
        escapes: &escapes,
    };
    walk_tables(tree, &[], false, &cx, &mut by_site);
    crate::engine::l4::param_guard::alias_error_ops(r, &mut by_site);
    let mut usable: Vec<u32> = bound.values().copied().collect();
    usable.sort_unstable();
    usable.dedup();
    Some(TableFrame { usable, by_site })
}

/// What [`walk_tables`] reads: the bound RecordRefs and their escapes.
struct TableWalk<'a> {
    bound: &'a HashMap<String, u32>,
    escapes: &'a HashMap<String, HashSet<String>>,
}

/// The call-site ids in `node`'s subtree.
fn subtree_sites<'n>(node: &'n PCFNNode, out: &mut HashSet<&'n str>) {
    if let Some(cs) = &node.callsite_id {
        out.insert(cs);
    }
    for c in node
        .condition_leaves
        .iter()
        .chain(&node.children)
        .chain(&node.else_children)
        .flatten()
    {
        subtree_sites(c, out);
    }
}

fn walk_tables(
    node: &PCFNNode,
    reqs: &[TableReq],
    in_loop: bool,
    cx: &TableWalk,
    by_site: &mut HashMap<String, Vec<TableReq>>,
) {
    if !reqs.is_empty() {
        for id in [&node.operation_id, &node.callsite_id]
            .into_iter()
            .flatten()
        {
            by_site.insert(id.clone(), reqs.to_vec());
        }
    }
    let in_loop = in_loop || matches!(node.kind.as_str(), "while" | "repeat" | "for" | "foreach");
    for l in node.condition_leaves.iter().flatten() {
        walk_tables(l, reqs, in_loop, cx, by_site);
    }
    let on = match node.table_case() {
        Some(TableCase::On(r)) if !in_loop && node.kind == "case" => {
            cx.bound.get(r).copied().filter(|_| {
                // Every call passing R or P on sits inside this case.
                let mut inside = HashSet::new();
                subtree_sites(node, &mut inside);
                cx.escapes
                    .get(r)
                    .is_none_or(|e| e.iter().all(|s| inside.contains(s.as_str())))
            })
        }
        _ => None,
    };
    let branches = node.children.iter().flatten();
    match on {
        Some(p) => {
            // The tables every recognised branch names: an `else` runs only
            // for a table none of them is.
            let listed: Arc<[String]> = branches
                .clone()
                .filter_map(|b| match b.table_case() {
                    Some(TableCase::Tables(t)) => Some(t.clone()),
                    _ => None,
                })
                .flatten()
                .collect();
            for b in branches {
                let extra: Option<TableReq> = match b.table_case() {
                    Some(TableCase::Tables(t)) => Some((p, true, t.clone().into())),
                    _ if b.is_case_else() => Some((p, false, Arc::clone(&listed))),
                    _ => None,
                };
                let mut r = reqs.to_vec();
                r.extend(extra);
                walk_tables(b, &r, in_loop, cx, by_site);
            }
        }
        None => {
            for c in branches {
                walk_tables(c, reqs, in_loop, cx, by_site);
            }
        }
    }
    for c in node.else_children.iter().flatten() {
        walk_tables(c, reqs, in_loop, cx, by_site);
    }
}

/// A model row's key in maps kept per row (two `#if` arms of one routine share its ids, so the
/// row's own address names it).
fn row_key(r: &ModelRoutine) -> usize {
    r as *const ModelRoutine as usize
}

/// Whether the platform method called at `cs_id` in `r` may write its argument `arg`, by the
/// argument's kind (ENG-139, sol and Fable r1): the value view ([`may_write_arg`]) only when the
/// argument names a variable of a value kind (a Boolean, Integer, BigInteger, Option, Enum, Text
/// or Code: copied into any non-`var` parameter); the reference view ([`may_write_ref_arg`]) for
/// anything else (a `Variant`, an Interface, a record, a RecordRef, a name not found: BC 28.4
/// fills a Variant handed to `RecordRef.SetTable`). `kept_params` asks for parameters of any
/// type, the flow for its Variant and Interface slots too.
///
/// [`may_write_ref_arg`]: crate::program::resolve::platform_writes::may_write_ref_arg
/// [`may_write_arg`]: crate::program::resolve::platform_writes::may_write_arg
fn platform_may_write(r: &ModelRoutine, cs_id: &str, arg: u32) -> bool {
    use crate::program::body::features::PCallee;
    use crate::program::resolve::platform_writes::{may_write_arg, may_write_ref_arg};
    let Some(cs) = r.call_sites.iter().find(|c| c.id == cs_id) else {
        return true;
    };
    let name = match &cs.callee {
        PCallee::Bare { name } => name.as_str(),
        PCallee::Member { method, .. } => method.as_str(),
        _ => "",
    };
    // The argument's whole text as one name, as the frames fold it (not `receiver_key_text`,
    // which strips `this.`: `this.X` is the global, never a local `X`; Fable r2).
    let value_kind = cs.argument_texts.get(arg as usize).is_some_and(|t| {
        let n = values::fold(t);
        r.variables.own().iter().any(|v| {
            v.name.fold_identifier() == n
                && (matches!(
                    lflow::flow_domain(&v.declared_type),
                    Some(lflow::FDom::Bool | lflow::FDom::Val(_))
                ) || values::domain_of(&v.declared_type).is_some())
        })
    });
    if value_kind {
        may_write_arg(name, arg)
    } else {
        may_write_ref_arg(name, arg)
    }
}

/// r3 E1: whether call site `cs_id` of `r` passes argument `arg` by value: every
/// routine it reaches takes that parameter by value, or, reaching none, the
/// resolver classified it as a platform method that the compiler's table says
/// takes that argument by value for its kind ([`platform_may_write`]; ENG-135 replaced
/// ENG-30's Text/Code read-only list and the `Evaluate`/`Clear` pair). A call the resolver did
/// not resolve may write it. ENG-137: a platform method is a site of `platform_sites`, the set
/// the guard frames read (a site with a `Builtin` edge and a targeted one is not).
fn value_passes_by_value(
    r: &ModelRoutine,
    cs_id: &str,
    arg: u32,
    callees: &HashMap<&str, Vec<&str>>,
    platform_sites: &PlatformSites,
    by_id: &HashMap<&str, &ModelRoutine>,
) -> bool {
    match callees.get(cs_id) {
        Some(targets) if !targets.is_empty() => targets.iter().all(|to| {
            by_id
                .get(to)
                .and_then(|callee| callee.parameters.iter().find(|p| p.index == arg))
                .is_some_and(|p| !p.is_var)
        }),
        _ => {
            if !platform_sites.contains(cs_id) {
                return false;
            }
            !platform_may_write(r, cs_id, arg)
        }
    }
}

/// r3 E2: the flow programs ([`lflow`]) of the model's routines, the
/// parameters each binds through [`Bindings::flow`] (with their domains), and
/// the publisher keep verdicts the programs use.
#[allow(clippy::type_complexity)]
fn build_flow<'a>(
    model: &'a Model,
    by_id: &HashMap<&str, &'a ModelRoutine>,
    by_stable: &HashMap<&'a str, &'a ModelRoutine>,
    callees: &HashMap<&str, Vec<&str>>,
    platform_sites: &PlatformSites,
    frames: &FxHashMap<&'a str, FrameGuards>,
    value_frames: &FxHashMap<&'a str, ValueFrame>,
) -> (
    FxHashMap<&'a str, lflow::FlowProgram>,
    FxHashMap<&'a str, Vec<(u32, lflow::FDom)>>,
    Vec<KeepInfo>,
) {
    use lflow::ArgWrite;
    let objects: HashMap<&str, &crate::program::model::workspace::ModelObject> = model
        .workspace
        .objects
        .iter()
        .map(|o| (o.id.as_str(), o))
        .collect();
    let display = |r: &ModelRoutine| -> String {
        match objects.get(r.object_id.as_str()) {
            Some(o) if o.name.chars().all(|c| c.is_alphanumeric() || c == '_') => {
                format!("{} {}::{}", o.object_type, o.name, r.name)
            }
            Some(o) => format!("{} \"{}\"::{}", o.object_type, o.name, r.name),
            None => r.name.clone(),
        }
    };
    // The universe's subscriptions, by event id; the names of events some
    // subscription could not bind to a publisher object; and whether any model
    // subscriber's subscriptions are missing from the graph.
    let census = &model.events.census;
    let census_uncertain =
        census.unmapped_subscribers > 0 || census.subscribers_without_subscription > 0;
    let mut subs: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut unbound: HashSet<String> = HashSet::new();
    for e in &model.events.graph.edges {
        if e.event_id.starts_with("unknown/")
            && let Some((_, n)) = e.event_id.rsplit_once("/event/")
        {
            unbound.insert(n.to_string());
        }
        subs.entry(e.event_id.as_str())
            .or_default()
            .push(e.subscriber_routine_id.as_str());
    }
    let mut keep_info: Vec<KeepInfo> = Vec::new();
    // Every model row of an id (two `#if` arms of one routine share it), for the subscribers.
    let mut rows_by_id: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
    for r in &model.workspace.routines {
        rows_by_id.entry(r.id.as_str()).or_default().push(r);
    }
    let universe = universe_words(model);
    let mut verdicts: HashMap<(&str, u32), Option<u32>> = HashMap::new();
    // ENG-117: iterated only by an OR fixpoint (order-free) and per entry.
    let mut progs: FxHashMap<&'a str, lflow::FlowProgram> = FxHashMap::default();
    for r in &model.workspace.routines {
        let stable = r.stable_routine_id.as_str();
        if !by_stable.get(stable).is_some_and(|x| std::ptr::eq(*x, r)) {
            continue;
        }
        let mut writes_of = |cs: &str, j: u32| -> Option<ArgWrite> {
            let targets = callees.get(cs).map_or(&[][..], Vec::as_slice);
            if targets.is_empty() {
                if !platform_sites.contains(cs) {
                    return Some(ArgWrite::Havoc);
                }
                // ENG-135: the compiler's var-ness of this argument, in place of a hand
                // list of writing methods (which also havocked every argument of one);
                // ENG-139: by the argument's kind.
                return platform_may_write(r, cs, j).then_some(ArgWrite::Havoc);
            }
            let mut keep: Option<u32> = None;
            let mut all_keep = true;
            let mut any_var = false;
            for to in targets {
                let Some(c) = by_id.get(to).copied() else {
                    return Some(ArgWrite::Havoc);
                };
                let Some(p) = c.parameters.iter().find(|p| p.index == j) else {
                    return Some(ArgWrite::Havoc);
                };
                if !p.is_var {
                    all_keep = false;
                    continue;
                }
                any_var = true;
                let v = *verdicts.entry((c.id.as_str(), j)).or_insert_with(|| {
                    keep_verdict(
                        c,
                        j,
                        census_uncertain,
                        &subs,
                        &unbound,
                        by_id,
                        &rows_by_id,
                        callees,
                        platform_sites,
                    )
                    .map(|mut k| {
                        k.publisher = display(c);
                        k.universe = universe.clone();
                        k.subscribers = subs
                            .get(
                                crate::program::model::events::encode_event_id(
                                    &c.object_id,
                                    &c.name,
                                )
                                .as_str(),
                            )
                            .into_iter()
                            .flatten()
                            .filter_map(|s| by_id.get(s).map(|s| display(s)))
                            .collect();
                        k.subscribers.sort();
                        k.subscribers.dedup();
                        keep_info.push(k);
                        (keep_info.len() - 1) as u32
                    })
                });
                match (v, keep) {
                    (Some(k), None) => keep = Some(k),
                    (Some(k), Some(was)) if k == was => {}
                    _ => all_keep = false,
                }
            }
            if !any_var {
                return None;
            }
            match (all_keep, keep) {
                (true, Some(k)) => Some(ArgWrite::Keep(k)),
                _ => Some(ArgWrite::Havoc),
            }
        };
        if let Some(p) = lflow::FlowProgram::build(r, &mut writes_of) {
            progs.insert(stable, p);
        }
    }
    // Relevance: the parameters whose entry value can decide a condition of
    // the routine, or is passed to a parameter a callee needs.
    let mask_of = |usable: &mut dyn Iterator<Item = u32>| {
        usable.filter(|&i| i < 64).fold(0u64, |m, i| m | (1 << i))
    };
    let fixed = |c: &str| -> u64 {
        mask_of(
            &mut frames
                .get(c)
                .into_iter()
                .flat_map(|f| f.usable.iter().copied()),
        ) | mask_of(
            &mut value_frames
                .get(c)
                .into_iter()
                .flat_map(|f| f.usable.iter().map(|(i, _)| *i)),
        )
    };
    let stable_of = |to: &str| by_id.get(to).map(|c| c.stable_routine_id.as_str());
    let mut key: HashMap<&str, u64> = progs.iter().map(|(k, p)| (*k, p.guard_mask)).collect();
    loop {
        let mut changed = false;
        for (k, p) in &progs {
            let mut m = key[k];
            for (cs, j, am) in &p.arg_masks {
                if *j >= 64 || m & am == *am {
                    continue;
                }
                let needed = callees
                    .get(cs.as_str())
                    .into_iter()
                    .flatten()
                    .filter_map(|to| stable_of(to))
                    .any(|c| (key.get(c).copied().unwrap_or(0) | fixed(c)) & (1 << j) != 0);
                if needed {
                    m |= am;
                }
            }
            if m != key[k] {
                key.insert(k, m);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let needs = |c: &str| key.get(c).copied().unwrap_or(0) | fixed(c);
    // A program is kept when a condition reads a tracked variable, or a call
    // passes a value the flow may know to a parameter its callee needs.
    let useful: HashSet<&str> = progs
        .iter()
        .filter(|(_, p)| {
            p.has_guard
                || p.known_args.iter().any(|(cs, j)| {
                    *j < 64
                        && callees
                            .get(cs.as_str())
                            .into_iter()
                            .flatten()
                            .filter_map(|to| stable_of(to))
                            .any(|c| needs(c) & (1 << j) != 0)
                })
        })
        .map(|(k, _)| *k)
        .collect();
    progs.retain(|k, _| useful.contains(k));
    let mut bind = FxHashMap::default();
    for (k, p) in progs.iter_mut() {
        let m = key.get(k).copied().unwrap_or(0);
        p.key_params = (0..64u32)
            .filter(|&i| m & (1 << i) != 0 && p.tracks_param(i))
            .collect();
        let f = fixed(k);
        let list: Vec<(u32, lflow::FDom)> = p
            .key_params
            .iter()
            .filter(|&&i| f & (1 << i) == 0)
            .filter_map(|&i| p.param_dom(i).map(|d| (i, d)))
            .collect();
        if !list.is_empty() {
            bind.insert(*k, list);
        }
    }
    (progs, bind, keep_info)
}

/// r3 E2: whether every loaded subscriber of publisher `c` is proven unable to
/// change its parameter `j` ([`lflow`] module doc); the verdict's statement
/// (publisher and subscribers are filled in by the caller).
#[allow(clippy::too_many_arguments)]
fn keep_verdict(
    c: &ModelRoutine,
    j: u32,
    census_uncertain: bool,
    subs: &HashMap<&str, Vec<&str>>,
    unbound: &HashSet<String>,
    by_id: &HashMap<&str, &ModelRoutine>,
    rows_by_id: &HashMap<&str, Vec<&ModelRoutine>>,
    callees: &HashMap<&str, Vec<&str>>,
    platform_sites: &PlatformSites,
) -> Option<KeepInfo> {
    if c.kind != "event-publisher" || census_uncertain {
        return None;
    }
    let p = c.parameters.iter().find(|p| p.index == j)?;
    // A subscriber binds the publisher's parameters by NAME, and a publisher declared in two
    // `#if` arms may name parameter `j` differently in each: check every arm's name, each a
    // `var` (sol round 6, ENG-135).
    let mut names: Vec<String> = Vec::new();
    for row in rows_by_id.get(c.id.as_str()).map_or(&[][..], Vec::as_slice) {
        let q = row.parameters.iter().find(|q| q.index == j)?;
        if !q.is_var {
            return None;
        }
        names.push(values::fold(&q.name));
    }
    if names.is_empty() {
        names.push(values::fold(&p.name));
    }
    names.sort();
    names.dedup();
    if unbound.contains(&al_syntax::fold_identifier(&c.name)) {
        return None;
    }
    let id = crate::program::model::events::encode_event_id(&c.object_id, &c.name);
    // Every row of every subscriber (a subscriber declared in two `#if` arms is two rows with
    // one id; any arm's build may run): each must keep the parameter (sol round 5, ENG-135).
    for sid in subs.get(id.as_str()).into_iter().flatten() {
        let rows = rows_by_id.get(sid)?;
        for &s in rows {
            if !s.body_available || s.statement_tree.is_none() {
                return None;
            }
            let passes =
                |cs: &str, a: u32| value_passes_by_value(s, cs, a, callees, platform_sites, by_id);
            if names
                .iter()
                .any(|name| lflow::subscriber_changes(s, name, &passes))
            {
                return None;
            }
        }
    }
    Some(KeepInfo {
        publisher: String::new(),
        parameter: p.name.trim().trim_matches('"').to_string(),
        subscribers: Vec::new(),
        universe: String::new(),
    })
}

/// B7/L23: the trap edge `e` is, by the one rule
/// ([`crate::engine::l5::traps`]): a synchronous call or object run whose
/// call site traps ([`call_trap`]: under asserterror, a checked run, a used
/// TryFunction), a record operation under asserterror (its triggers and
/// table events), or the dispatch of an isolated event. An interface
/// dispatch is never one (its target is not known to be a TryFunction for
/// every implementer). A call site the caller's row does not hold is no
/// trap: a trap is claimed only from facts.
fn edge_trap(
    e: &SnapshotGraphEdge,
    by_stable: &HashMap<&str, &ModelRoutine>,
    site_rows: &FxHashMap<&str, &ModelRoutine>,
    under_asserterror: &HashSet<&str>,
    isolated_events: &HashSet<&str>,
) -> Option<TrapKind> {
    match e {
        SnapshotGraphEdge::DirectCall {
            from,
            to,
            callsite_id,
            ..
        }
        | SnapshotGraphEdge::VariableTypedCall {
            from,
            to,
            callsite_id,
            ..
        }
        | SnapshotGraphEdge::ObjectRunResolved {
            from,
            to,
            callsite_id,
            ..
        } => {
            let callee = by_stable.get(to.as_str()).copied();
            // Only an edge that can trap is looked up (the call site scan
            // is per edge).
            let may = under_asserterror.contains(callsite_id.as_str())
                || matches!(e, SnapshotGraphEdge::ObjectRunResolved { .. })
                || callee.is_some_and(|c| {
                    is_try_function(c)
                        || (c.kind == "trigger" && c.name.eq_fold_identifier("OnRun"))
                });
            if !may {
                return None;
            }
            // Engine limits B2: in the caller row (`#if` arm) that holds it.
            let cs = site_rows
                .get(callsite_id.as_str())
                .or_else(|| by_stable.get(from.as_str()))?
                .call_sites
                .iter()
                .find(|c| c.id == *callsite_id)?;
            call_trap(cs, TrapCallee::Routine(callee))
        }
        SnapshotGraphEdge::ImplicitTrigger { operation_id, .. }
        | SnapshotGraphEdge::TableEvent { operation_id, .. } => under_asserterror
            .contains(operation_id.as_str())
            .then_some(TrapKind::Asserterror),
        // ENG-691: a builtin's platform event is raised inside its call: the call's site.
        SnapshotGraphEdge::PlatformEvent { callsite_id, .. } => under_asserterror
            .contains(callsite_id.as_str())
            .then_some(TrapKind::Asserterror),
        // ENG-691 (review r2): a test's handler runs at whichever UI call reaches it, anywhere
        // under the test (a callee's `asserterror Message('x')` included), and the
        // routine-level edge cannot say which. So EVERY handler edge is read as an `asserterror`
        // crossing: its writes may be rolled back, and nothing past it claims to persist (or to
        // escape). That gives up persistence claims for handler writes in test code only, and
        // never claims more than master (no handler edge) did.
        SnapshotGraphEdge::TestHandler { .. } => Some(TrapKind::Asserterror),
        SnapshotGraphEdge::EventDispatch { event_id, .. } => isolated_events
            .contains(event_id.as_str())
            .then_some(TrapKind::IsolatedEvent),
        _ => None,
    }
}

/// The edge's (from, to, site, binds-arguments) view.
fn edge_parts(e: &SnapshotGraphEdge) -> Option<(&str, &str, Option<EdgeSite<'_>>, bool)> {
    fn cs(s: &str) -> Option<EdgeSite<'_>> {
        Some(EdgeSite::Guarded(s))
    }
    Some(match e {
        SnapshotGraphEdge::DirectCall {
            from,
            to,
            callsite_id,
            ..
        } => (from, to, cs(callsite_id), true),
        SnapshotGraphEdge::VariableTypedCall {
            from,
            to,
            callsite_id,
            ..
        } => (from, to, cs(callsite_id), true),
        // G34: an implementer takes the call's arguments by position, as a
        // direct callee does.
        SnapshotGraphEdge::InterfaceDispatch {
            from,
            to,
            callsite_id,
            ..
        } => (from, to, cs(callsite_id), true),
        SnapshotGraphEdge::ObjectRunResolved {
            from,
            to,
            callsite_id,
            ..
        } => (from, to, cs(callsite_id), false),
        // MCP output wave 2 (W2-0a, design §3.4.3 item 1): an event edge
        // carries its event id, so a crossing's event edge can be matched by
        // identity. It is never a guarded site (an event edge has no guard).
        SnapshotGraphEdge::EventDispatch {
            from, to, event_id, ..
        } => (from, to, Some(EdgeSite::Event(event_id.as_str())), false),
        // F1: a table event leaves from its raising operation, whose guards
        // apply as an implicit trigger's do.
        SnapshotGraphEdge::ImplicitTrigger {
            from,
            to,
            operation_id,
            ..
        }
        | SnapshotGraphEdge::TableEvent {
            from,
            to,
            operation_id,
            ..
        }
        // ENG-691: a test's handler leaves from its synthetic site, which no guard names. It
        // binds none of the test's arguments.
        | SnapshotGraphEdge::TestHandler {
            from,
            to,
            operation_id,
            ..
        } => (
            from,
            to,
            Some(EdgeSite::Guarded(operation_id.as_str())),
            false,
        ),
        // ENG-691: a platform event leaves from its raising call, guarded by the call's site
        // (where the call's guards are recorded); it binds none of the call's arguments.
        SnapshotGraphEdge::PlatformEvent {
            from,
            to,
            callsite_id,
            ..
        } => (from, to, cs(callsite_id), false),
        SnapshotGraphEdge::ObjectRunUnresolved { .. } => return None,
    })
    .map(|(f, t, s, b)| (f.as_str(), t.as_str(), s, b))
}

/// The identity an out-edge leaves from: a call site or firing operation (a
/// site whose guards the search applies), or an event (no guard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EdgeSite<'a> {
    Guarded(&'a str),
    Event(&'a str),
}

impl<'a> EdgeSite<'a> {
    /// The site whose guards apply; `None` for an event edge.
    fn guarded(self) -> Option<&'a str> {
        match self {
            EdgeSite::Guarded(s) => Some(s),
            EdgeSite::Event(_) => None,
        }
    }
}

/// An out-edge: (callee, the site it leaves from, whether it binds arguments,
/// the snapshot edge kind).
type OutEdge<'a> = (&'a str, Option<EdgeSite<'a>>, bool, &'a str);

/// [`LiteralReach::page_events`].
type PageEvents<'a> = FxHashMap<(&'a str, &'a str, &'a str), Vec<&'a str>>;

/// A search state: a routine and the known values of its parameters.
type State<'a> = (&'a str, Bindings);

/// The edge a tree state was first reached by: its site and edge kind.
type Via<'a> = (Option<EdgeSite<'a>>, &'a str);

/// One edge of a witness: from, to, the site it leaves from, its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Step<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub site: Option<EdgeSite<'a>>,
    pub kind: &'a str,
}

/// Why a guarded search stopped before it was complete (MCP output wave 2
/// design §3.4.3 item 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// It visited more than its state cap.
    Capped,
    /// The caller's cancellation check said stop.
    Cancelled,
}

/// ENG-762: whether the code walk runs a fact the uncut walk runs
/// ([`LiteralReach::places_beyond`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeReach {
    /// A live code route runs it.
    Live,
    /// None does.
    No,
    /// None does only because the loaded subscribers are assumed to be all (r3 E2).
    Assumed,
}

/// ENG-1026: which record operations no route from a root runs under the root's literal arguments
/// and the records it hands over, for `query effects`, whose reads no effect row judges. Of any
/// class, so that no row depends on how its operation is classed. A route the search does not know
/// (a call with an unknown target, an app that is not loaded) is not covered.
#[derive(Debug, Clone, Default)]
pub struct OpsRun {
    /// `None`: the search stopped at its limit, or no pass ran one.
    run: Option<Arc<RoutinesRun>>,
    /// The same if a subscriber that is not loaded changes a value: over every edge, and over
    /// code's alone. `None`: no answer rests on that, or no configured dispatch is reached.
    open: Option<Arc<[RoutinesRun; 2]>>,
    /// ENG-1104: [`LiteralReach::writes_run`], where a question asks what a table's writes are.
    pub(crate) writes: Option<WritesRun>,
}

/// ENG-1104: by table id, the effect type and the record of each write code may run, one write at a
/// time: `Some(i)`, the root's parameter `i`; `None`, a stored one or one nothing is known of. A
/// write on a temporary record alone is not listed.
pub(crate) type WritesRun =
    std::collections::BTreeMap<String, BTreeSet<(&'static str, Option<u32>)>>;

/// Routines by a hash of their stable id. Ordered sets: equal entries have the same debug text.
#[derive(Debug, Default)]
struct RoutinesRun {
    /// Every routine the search knows.
    known: Arc<BTreeSet<u64>>,
    /// Those it reached.
    reached: BTreeSet<u64>,
    /// The operations in them that it saw and that no route runs.
    dead: BTreeSet<String>,
}

impl RoutinesRun {
    fn key(routine: &str) -> u64 {
        use std::hash::BuildHasher;
        crate::fxhash::FxBuildHasher::default().hash_one(routine)
    }

    fn rules_out(&self, owner: &str, operation_id: &str) -> bool {
        let owner = Self::key(owner);
        if self.reached.contains(&owner) {
            self.dead.contains(operation_id)
        } else {
            self.known.contains(&owner)
        }
    }
}

impl OpsRun {
    /// Whether no known route runs `operation_id`, in the routine `owner` (its stable id). Not said
    /// of one the search does not know, nor (as for a write, `ArmPlaces::run_by_arm`) of one that
    /// only a configured dispatch may run through a subscriber that is not loaded.
    pub(crate) fn rules_out(&self, owner: &str, operation_id: &str) -> bool {
        let out = |run: &RoutinesRun| run.rules_out(owner, operation_id);
        self.run.as_deref().is_some_and(out)
            && (self.open.as_deref()).is_none_or(|[every, code]| out(every) || !out(code))
    }
}

/// A search's result: the routines reached with guards ignored, and the
/// binding states reached per routine with them.
type Reached<'a> = (HashSet<&'a str>, HashMap<&'a str, Vec<Bindings>>);

/// The search from one root over one walk's edges that does not assume the loaded subscribers are
/// all (r3 E2): run when first read, and kept for its other readers without its parents, which none
/// of them asks for.
pub(crate) struct OpenTree<'p, 'a> {
    reach: &'p LiteralReach<'a>,
    root: String,
    tree: std::cell::OnceCell<Option<Visited<'a>>>,
}

impl<'p, 'a> OpenTree<'p, 'a> {
    pub(crate) fn new(reach: &'p LiteralReach<'a>, root: &str) -> Self {
        let (root, tree) = (root.to_string(), std::cell::OnceCell::new());
        OpenTree { reach, root, tree }
    }

    /// `None`: the search hit the cap.
    fn get(&self) -> Option<&Visited<'a>> {
        let search = || self.reach.open_world_tree(&self.root);
        self.tree.get_or_init(search).as_ref()
    }

    /// [`LiteralReach::open_world_sites`]; `known`: the root's search on this walk that does
    /// assume it, to leave out the sites it runs.
    pub(crate) fn sites(
        &self,
        known: Option<&LiveTree<'a>>,
    ) -> Option<HashSet<(&'a str, &'a str)>> {
        debug_assert!(
            known.is_none_or(|k| {
                let fresh = self.reach.live_tree_of(&self.root);
                fresh.is_some_and(|fresh| fresh.order == k.order)
            }),
            "`known` is not the search of {} on this walk",
            self.root
        );
        Some(self.reach.sites_open(self.get()?, known))
    }
}

/// G35: a guarded search's states with their parents, in visit order
/// ([`LiteralReach::live_tree`]).
pub(crate) struct LiveTree<'a> {
    /// Each state's parent and the edge from it (`None` at the start).
    parent: HashMap<State<'a>, Option<(State<'a>, Via<'a>)>>,
    visited: Visited<'a>,
}

impl<'a> std::ops::Deref for LiveTree<'a> {
    type Target = Visited<'a>;
    fn deref(&self) -> &Visited<'a> {
        &self.visited
    }
}

/// The states of a [`LiveTree`], in visit order.
pub(crate) struct Visited<'a> {
    order: Vec<State<'a>>,
    /// W2-0b: routine → its states' positions in `order`, ascending; built
    /// on first use, so a witness for one resource is a lookup, not a scan
    /// of the whole tree.
    /// ENG-117: only looked up ([`Self::states_of`]), so FxHash.
    by_routine: std::sync::OnceLock<FxHashMap<&'a str, Vec<u32>>>,
}

impl<'a> Visited<'a> {
    /// The positions in visit order of `routine`'s states.
    fn states_of(&self, routine: &str) -> &[u32] {
        self.by_routine
            .get_or_init(|| {
                let mut m: FxHashMap<&'a str, Vec<u32>> = FxHashMap::default();
                for (i, (f, _)) in self.order.iter().enumerate() {
                    m.entry(*f)
                        .or_default()
                        .push(u32::try_from(i).expect("a tree position fits u32"));
                }
                m
            })
            .get(routine)
            .map_or(&[], Vec::as_slice)
    }

    /// Every routine with a state, once, in no order.
    fn routines(&self) -> impl Iterator<Item = &'a str> {
        self.states_of("");
        let by_routine = self.by_routine.get().expect("built just now");
        by_routine.keys().copied()
    }

    /// The states visited, in visit order.
    pub(crate) fn len(&self) -> usize {
        self.order.len()
    }
}

impl<'a> LiveTree<'a> {
    /// The edges from the tree's start to `state`, in order.
    fn steps_to(&self, state: &State<'a>) -> Vec<Step<'a>> {
        let mut steps = Vec::new();
        let mut cur = state.clone();
        while let Some(Some((p, (site, kind)))) = self.parent.get(&cur) {
            steps.push(Step {
                from: p.0,
                to: cur.0,
                site: *site,
                kind,
            });
            cur = p.clone();
        }
        steps.reverse();
        steps
    }
}

/// TLS-22: the literal pass shares these between its workers, so they must
/// stay `Sync` (a `Cell`, `RefCell` or `Rc` added to them fails to compile here).
#[allow(dead_code)]
fn shared_by_the_pass_workers(r: &LiteralReach<'_>, c: &SuffixCache<'_>, t: &LiveTree<'_>) {
    fn sync<T: Sync + Send>(_: &T) {}
    sync(r);
    sync(c);
    sync(t);
}

/// The search context over one snapshot and model, shared by every root.
#[derive(Clone)]
pub(crate) struct LiteralReach<'a> {
    walk: Arc<ReachWalk<'a>>,
    /// G34: the RecordRef/Variant value flow, and per routine (stable id) the
    /// exit-guard requirements by site. With what follows, all that differs between a search and
    /// the one over known tables only ([`Self::known_tables`], ENG-1056).
    flow: Arc<RecRefFlow<'a>>,
    guards: Arc<ExitGuards<'a>>,
    /// G34: per routine (flow index) the parameters, and per object the
    /// globals, whose tables a search state carries.
    rel_params: Arc<RelevantParams>,
    rel_globals: Arc<RelevantGlobals<'a>>,
    /// ENG-1056: whether `flow` keeps known tables only ([`RecRefFlow::known_only`]).
    known_only: bool,
}

/// Per routine (stable id) its exit-guard requirements by site ([`exit_guards`]).
type ExitGuards<'a> = FxHashMap<&'a str, HashMap<String, Vec<AtomReq>>>;

impl<'a> std::ops::Deref for LiteralReach<'a> {
    type Target = ReachWalk<'a>;

    fn deref(&self) -> &ReachWalk<'a> {
        &self.walk
    }
}

/// [`LiteralReach`]'s edges, and what is read off them.
pub(crate) struct ReachWalk<'a> {
    /// What does not depend on the edges the walk crosses, shared by the walk over every edge
    /// and the walk over code (ENG-762: it is most of a build's cost).
    base: Arc<ReachBase<'a>>,
    out: HashMap<&'a str, Vec<OutEdge<'a>>>,
    /// ENG-1026: the record parameters whose temporary state the search carries, and the
    /// table-event edges it decides.
    temps: temp::Followed<'a>,
    /// ENG-837: (caller, subscriber, call site) -> the ids of the page events a page run there
    /// raises that the subscriber takes.
    page_events: PageEvents<'a>,
    /// The cone's DIRECT facts, one lossless record each (MCP output wave 2,
    /// W2-0a: [`TerminalFacts`]); [`Self::kind_dead`] reads them by kind,
    /// (effect type, resource id).
    terminals: TerminalFacts<'a>,
    /// B7/L23: per routine (stable id), its out-edges that are traps (the
    /// edge's position in `out`, and the trap's kind), by the one rule
    /// [`crate::engine::l5::traps`] states. An error search
    /// ([`Self::untrapped_tree`]) does not cross them.
    traps: HashMap<&'a str, Vec<(u32, TrapKind)>>,
    /// ENG-1134: per routine below a collecting procedure, that procedure, `Name (file:line)`
    /// ([`Self::collected_above`]). Owned, so that the cell leaves `'a` as it is.
    below_collectors: std::sync::OnceLock<HashMap<Box<str>, Arc<str>>>,
    /// B7 review: the write facts a checked run's "is a write pending"
    /// question reads ([`PendingWrites`]); `None` when the snapshot has no
    /// checked run. (Built with the reach, not on first need: a cell would
    /// make `LiteralReach` invariant in `'a`.)
    pending: Option<PendingWrites<'a>>,
    /// B7 review round 2 (B4 x B7): the tree's `[CommitBehavior]` graph,
    /// which says whether a `Commit()` before a checked run surely ends the
    /// write ([`CbGraph::commit_surely_runs`]). `None` when no routine
    /// declares a behavior (every commit runs normally).
    commit_graph: Option<CbGraph<'a>>,
    /// ENG-10: what a try call may run that the server refuses
    /// ([`TryRefusal`]); `None` when no call site is a try call.
    refusal: Option<TryRefusal<'a>>,
}

impl<'a> std::ops::Deref for ReachWalk<'a> {
    type Target = ReachBase<'a>;

    fn deref(&self) -> &ReachBase<'a> {
        &self.base
    }
}

/// [`ReachWalk::base`]: a function of the model and of the tree's whole edge list.
pub(crate) struct ReachBase<'a> {
    /// B7/L23: the sites under `asserterror`, and the isolated events.
    under_asserterror: HashSet<&'a str>,
    isolated_events: HashSet<&'a str>,
    /// [`crate::program::model::events::extended_pages`].
    extended_pages: HashMap<&'a str, &'a str>,
    by_stable: HashMap<&'a str, &'a ModelRoutine>,
    /// ENG-464 (ENG-466): the rows nobody read ([`crate::engine::l5::pending_writes::unread_row`],
    /// d50's own test): unknown code, as a callee with no row is.
    unread: HashSet<&'a str>,
    /// ENG-464: the tree's unknown-code call sites
    /// ([`CapabilitySnapshot::unknown_code`]: the one classification d50 reads too). Read as a
    /// UNION with this search's own typed-edge test ([`LiteralReach::unknown_site`]).
    unknown_sites: HashSet<&'a str>,
    /// ENG-464: the call sites the tree marks as open-world interface dispatch
    /// (`callsite_resolutions`' `open_world`, the flag prove's `open-world-dispatch` blocker
    /// reads): an implementation outside the model may run there.
    open_world_sites: HashSet<&'a str>,
    /// Engine limits B2 (per-arm ids): for a routine with several rows (two
    /// `#if` arms of one routine), each of its sites (call site, its
    /// operation id, operation, record operation) -> the row that holds it
    /// (the LAST holding row, class P). `by_stable` keeps the FIRST row for
    /// row-level reads; a site-level read goes through [`LiteralReach::row_at`].
    // ENG-117: the FxHash maps of this struct are only looked up, or iterated
    // order-free (`collectors` in an `any`); an order audit per map. The
    // maps iterated whole stay std.
    site_rows: FxHashMap<&'a str, &'a ModelRoutine>,
    /// Every row of a routine with several rows (stable id), in row order.
    arm_rows: HashMap<&'a str, Vec<&'a ModelRoutine>>,
    /// Per model row ([`row_key`]): the parameters it provably never changes
    /// ([`values::kept_params`]), the only ones whose entry value a call forwards.
    kept: FxHashMap<usize, Vec<u32>>,
    frames: FxHashMap<&'a str, FrameGuards>,
    tables: HashMap<&'a str, TableFrame>,
    /// r3 E1: per routine (stable id) its value frame ([`values`]).
    value_frames: FxHashMap<&'a str, ValueFrame>,
    /// r3 E2: per routine (stable id) its flow program ([`lflow`]), the
    /// parameters a call binds through [`Bindings::flow`], the keep verdicts
    /// the programs name, and the evaluations made so far.
    flow_progs: FxHashMap<&'a str, lflow::FlowProgram>,
    flow_bind: FxHashMap<&'a str, Vec<(u32, lflow::FDom)>>,
    keep_info: Vec<KeepInfo>,
    flow_cache: std::sync::Mutex<HashMap<FlowKey, Arc<lflow::FlowEval>>>,
    /// Model table id -> the table (a real one over an extension stub), for
    /// the labels of a record field ([`values::resolve_label`]).
    tables_by_id: HashMap<&'a str, &'a crate::program::model::workspace::ModelTable>,
    /// ENG-345: what `Database::T` is ([`values::table_numbers`]).
    table_numbers: values::TableNumbers,
    /// Model table id -> its logical name, folded.
    table_names: FxHashMap<&'a str, Arc<str>>,
    /// Operation id → the stable id of the routine it sits in.
    op_owner: FxHashMap<&'a str, &'a str>,
    /// Round-4 literal routes: the implementations interface calls on a
    /// known enum value may reach ([`EnumImpls`]).
    enum_impls: EnumImpls<'a>,
    /// L30: the routines (stable ids) that collect errors
    /// ([`crate::engine::l5::traps::collects_errors`]).
    collectors: FxHashSet<&'a str>,
    /// B7 review: the call sites the resolver classified as platform methods
    /// (no AL code runs behind them, so they leave no write pending).
    builtin_sites: HashSet<&'a str>,
    /// ENG-1026: per routine, the callees that `query effects`' rows follow and no walk does: the
    /// calls the tree holds no edge for
    /// ([`typed_cone_carries`](crate::engine::l4::combined_graph::typed_cone_carries)).
    rows_only: FxHashMap<&'a str, Vec<&'a str>>,
    /// [`RoutinesRun::known`], when first asked for.
    known: std::sync::OnceLock<Arc<BTreeSet<u64>>>,
}

/// B7 review (a checked run inside an open write transaction): the write
/// facts of the whole snapshot, for "may a write be pending here".
struct PendingWrites<'a> {
    /// The operation ids of writes that are not known temporary (a
    /// parameter-dependent or unknown temp state counts as a write).
    write_sites: HashSet<&'a str>,
    /// The routines with such a write that has no site (it counts at entry).
    siteless_writers: HashSet<&'a str>,
    /// The routines that may leave a write pending when they return: a
    /// write of their own, a call no edge resolves (unknown code), a callee
    /// with no row, or a callee that may, except through a checked run (its
    /// writes are committed or rolled back by the run).
    may_write: HashSet<&'a str>,
    /// ENG-480: the routines that may return with a table marked inconsistent
    /// ([`crate::engine::l5::pending_writes::mark_open_at`]): one that leaves a mark open, or
    /// calls one, except through a checked run. A checked run of one raises (probe row I).
    may_mark: HashSet<&'a str>,
    /// ENG-480: whether any row of the program has a `Consistent` mark; without one the
    /// mark pass ([`RunPoints::marked_at`]) is skipped.
    has_marks: bool,
    /// Per routine, its in-edges as (caller, position in the caller's `out`).
    rev: HashMap<&'a str, Vec<(&'a str, u32)>>,
}

/// ENG-10 (measured on BC 28 on premises, Windows and the Linux sidecar):
/// with `DisableWriteInsideTryFunctions` on, a database write (`Insert`,
/// `Modify`, `ModifyAll`, `Delete`), a `LockTable` or a `Commit()` that runs
/// inside a try call raises an error no try call catches; a checked
/// `Codeunit.Run` or `asserterror` between them catches it, and a temporary
/// record's write is allowed. Kept apart from [`PendingWrites`], whose
/// meaning (a write left pending) ENG-22 settled.
struct TryRefusal<'a> {
    /// The operation ids the server refuses inside a try call: non-temporary
    /// writes, `LockTable`s and `Commit()`s.
    ops: HashSet<&'a str>,
    /// The routines from which such an operation, or code that is not known
    /// (a callee with no row, a call no edge resolves), may run without
    /// crossing a checked run or an `asserterror` call.
    closure: HashSet<&'a str>,
    /// The routines from which a try call that may be refused runs, with
    /// no checked run or `asserterror` between: its refusal error, raised
    /// there, is caught by no try call around them.
    nested: HashSet<&'a str>,
    /// The call sites that start code inside a try call: each try call, and
    /// each call in a try call's argument list (Learn: arguments are
    /// evaluated inside the try function), each with its try call's site.
    try_sites: HashMap<&'a str, &'a str>,
    /// The refused operations in a try call's argument list
    /// (`TryTakes(R.Insert())`), inside it though their owner is not, each
    /// with its try call's site.
    arg_ops: HashMap<&'a str, &'a str>,
}

/// ENG-10: one root's routines reached without crossing a checked run or an
/// `asserterror` call ([`LiteralReach::in_try_reach`]): `open` all of them,
/// `inside` those reached through a try call (code that runs inside one),
/// each with the first try call (owner, site) found on its route.
#[derive(Debug, Default)]
pub(crate) struct InTry<'a> {
    open: HashSet<&'a str>,
    inside: HashMap<&'a str, (&'a str, &'a str)>,
}

/// Whether anchor `b` lies within anchor `a` (same unit).
fn anchor_within(
    b: &crate::program::body::features::PAnchor,
    a: &crate::program::body::features::PAnchor,
) -> bool {
    b.source_unit_id == a.source_unit_id
        && (b.start_line, b.start_column) >= (a.start_line, a.start_column)
        && (b.end_line, b.end_column) <= (a.end_line, a.end_column)
}

/// [`LiteralReach::soft_checked_runs`]: the soft runs (caller, out-edge
/// position), whether a clean run is in reach, and whether one is clean only
/// because a `Commit()` ends the write.
type SoftRuns<'a> = (HashSet<(&'a str, u32)>, bool, bool);

/// ENG-22: one root's checked runs ([`LiteralReach::run_points`]), each a
/// (caller stable id, call site) point; `None` site: a trap edge with no
/// guarded site.
#[derive(Debug, Default)]
pub(crate) struct RunPoints<'a> {
    /// Every checked run in the root's reach.
    all: HashSet<(&'a str, Option<&'a str>)>,
    /// Those at which a write may be pending on some route from the root.
    soft: HashSet<(&'a str, Option<&'a str>)>,
    /// Those clean only because a `Commit()` before them ends the write.
    by_commit: HashSet<(&'a str, Option<&'a str>)>,
    /// ENG-480 (sol r2): those at which a table may be marked inconsistent on some route from
    /// the root. BC refuses the run before its target starts: the run's own error escapes, and
    /// the target's errors never run, so they are not `soft` (which stays master's, writes only).
    marked_at: HashSet<(&'a str, Option<&'a str>)>,
}

/// ENG-22: whether a write may be pending at a checked run, from one root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunPending {
    /// On some route from the root (or the run is not in the root's plain
    /// reach as a point): BC raises the run's error then.
    MayBePending,
    /// Not on any route from the root, assuming the root's callers have no
    /// write pending (and, `by_commit`, call it under no
    /// `[CommitBehavior]` that stops the `Commit()` ending the write).
    Clean { by_commit: bool },
    /// The run is not one of the root's points: not ruled.
    Unknown,
}

/// B7 review round 2: how the "is a write pending at this checked run"
/// search reads a `Commit()` ([`LiteralReach::local_pending`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Commits {
    /// A commit ends the write before it when it runs normally on every
    /// route from the root (the B4 rule).
    End,
    /// No commit ends anything: the reading when the root's own callers
    /// may call it under `[CommitBehavior(Ignore)]` or `(Error)`.
    Never,
}

/// B7/L23: which traps an error search does not cross.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Untrap {
    /// Do not cross a definite trap: a used TryFunction, asserterror, and a
    /// checked run no write may be pending at ([`TrapScope::soft`]).
    Definite,
    /// Do not cross any trap: isolated events and checked runs a write may
    /// be pending at included.
    All,
}

/// B7/L23: the traps one root's error rulings read, built once per root
/// ([`LiteralReach::trap_scope`]).
pub(crate) struct TrapScope<'a> {
    /// The checked runs (caller, out-edge position) in the root's reach at
    /// which a write may be pending on some route from the root (B7
    /// review): such a run is itself a run-time error when the write is
    /// pending (Microsoft Learn, "Codeunit.Run(Integer [, var Record])
    /// Method", Transaction semantics), so it is no definite trap.
    soft: HashSet<(&'a str, u32)>,
    /// A checked run no write may be pending at (within the root) is in
    /// reach: a ruling "caught" may rest on it, which holds only if the
    /// root's own callers have no write pending when they call it.
    pub clean_checked: bool,
    /// B7 review round 2: some checked run counts as clean only because a
    /// `Commit()` before it ends the write. That commit runs normally on
    /// every route from the root as the root is entered normally
    /// ([`CbGraph::commit_surely_runs`]); a caller that calls the root under
    /// `[CommitBehavior(Ignore)]` or `(Error)` would make it commit nothing,
    /// so the ruling also assumes the callers set no such behavior.
    pub clean_by_commit: bool,
    /// The root's reach that crosses no definite trap.
    definite: OpenReach<'a>,
    /// The root's reach that crosses no trap; `None` when every trap in
    /// reach is definite.
    all: Option<OpenReach<'a>>,
    /// ENG-1134: what the collecting procedures in `definite` reach, traps crossed; `None` when
    /// there is none. A collectible error raised there is in their list although a trap lies between.
    collected: Option<OpenReach<'a>>,
}

impl TrapScope<'_> {
    /// Whether the search `untrap` does not cross the trap edge `(f, j)` of
    /// kind `k`.
    fn stops(&self, untrap: Untrap, f: &str, j: u32, k: TrapKind) -> bool {
        match untrap {
            Untrap::Definite => k.definite() && !self.soft.contains(&(f, j)),
            Untrap::All => true,
        }
    }
}

/// B7/L23: a root's routines reached with guards ignored and some traps not
/// crossed ([`LiteralReach::open_reach`]): each with the edge (caller, its
/// position among the caller's out-edges) it was first reached by.
pub(crate) struct OpenReach<'a> {
    parent: HashMap<&'a str, Option<(&'a str, u32)>>,
}

/// B7/L23: where a route is trapped: the trap's kind, the routine whose
/// edge it is (stable id), and the place of its call site (or, for an
/// isolated event, of the publisher), 0-based line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrapAt {
    pub kind: TrapKind,
    pub routine: String,
    pub file: Option<String>,
    pub line: Option<u32>,
}

impl TrapAt {
    /// `checked Codeunit.Run at file:line` (1-based).
    pub(crate) fn words(&self) -> String {
        match (&self.file, self.line) {
            (Some(f), Some(l)) => format!(
                "{} at {f}:{}",
                self.kind.words(),
                crate::engine::line_base::shown(l)
            ),
            (Some(f), None) => format!("{} in {f}", self.kind.words()),
            _ => self.kind.words().to_string(),
        }
    }

    /// [`Self::words`] printed next to a place in file `here`: a trap in
    /// that same file is named by its line (`… at line 234`).
    pub(crate) fn words_from(&self, here: Option<&str>) -> String {
        match (&self.file, self.line) {
            (Some(f), Some(l)) if here == Some(f.as_str()) => format!(
                "{} at line {}",
                self.kind.words(),
                crate::engine::line_base::shown(l)
            ),
            _ => self.words(),
        }
    }

    /// ENG-1134: a [`TrapVerdict::Collected`] ruling at this trap, in words.
    pub(crate) fn collected_words(&self, by: &str) -> String {
        format!(
            "if it is raised as a collectible ErrorInfo, {by} collects it although the {} catches it: \
             it is raised again when that procedure ends, unless the code clears it",
            self.words()
        )
    }

    /// The condition of a [`TrapVerdict::UnlessWritePending`] ruling at this
    /// trap, in words.
    pub(crate) fn unless_pending_words(&self) -> String {
        match self.kind {
            TrapKind::CheckedRun => format!(
                "a write may be pending at the {}: a checked Codeunit.Run inside a write \
                 transaction is itself a run-time error, raised there; with no write pending it \
                 catches the error",
                self.words()
            ),
            // ENG-22: the run's own error.
            TrapKind::RunCheck => format!(
                "raised by the checked Codeunit.Run itself{} if a write is pending there: a \
                 checked run needs a clean transaction (measured on BC 28)",
                match (&self.file, self.line) {
                    (Some(f), Some(l)) => format!(" at {f}:{}", crate::engine::line_base::shown(l)),
                    _ => String::new(),
                }
            ),
            // ENG-10: the try call's own error.
            TrapKind::TryRefusal => format!(
                "raised by the try call{} if a database write runs inside it on a server that \
                 refuses one there (on premises with DisableWriteInsideTryFunctions on, measured \
                 on BC 28; Learn: on by default on premises, no such restriction online); no \
                 try call catches it",
                match (&self.file, self.line) {
                    (Some(f), Some(l)) => format!(" at {f}:{}", crate::engine::line_base::shown(l)),
                    _ => String::new(),
                }
            ),
            _ => format!(
                "escapes only if a write is pending when the event is raised, or during an \
                 install or upgrade; otherwise caught by the {}",
                self.words()
            ),
        }
    }
}

/// B7/L23: how the traps on the routes from a root to an error site decide
/// it (only a completed search decides; anything else leaves the row as
/// it was).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TrapVerdict {
    /// Every route crosses a definite trap: the error does not escape the
    /// root. `at` is the trap on the root's first witness route.
    Caught(TrapAt),
    /// Every route crosses a trap, and some cross only traps that fail with
    /// a write pending: an isolated event's (the error then escapes, and
    /// during an install or upgrade too; Microsoft Learn, "Isolated events
    /// in AL"), or a checked run a write may be pending at (the run is then
    /// itself a run-time error; "Codeunit.Run(Integer [, var Record])
    /// Method"). `at` is that trap on a route that crosses no definite trap.
    UnlessWritePending(TrapAt),
    /// Some route crosses no trap (the error escapes), and the root's first
    /// witness route crosses one: the listed route is not the escaping one.
    SomeRoutes(TrapAt),
    /// ENG-1134: every route crosses a definite trap, but the error may be collectible, and `by`
    /// (`Name (file:line)`) above the trap collects errors: the error is then in its list, trap or
    /// not, and raised when it ends unless the code clears it (measured on BC 28). Neither caught
    /// nor known to escape.
    Collected { at: TrapAt, by: String },
}

/// Round-4 literal routes: which codeunit an enum value's implementation of
/// an interface is, read from the model's enums ([`ModelObject::enum_impls`]),
/// and the model's codeunits to match it against an interface call's target.
///
/// [`ModelObject::enum_impls`]: crate::program::model::workspace::ModelObject::enum_impls
#[derive(Default)]
struct EnumImpls<'a> {
    /// Enum name (folded) → the objects declaring its values: the enum and
    /// its extensions.
    declaring: HashMap<String, Vec<&'a crate::program::model::workspace::ModelObject>>,
    /// Codeunit object id → (number, name folded).
    codeunits: HashMap<&'a str, (i64, String)>,
    /// Model routine stable id → its object id.
    owner: HashMap<&'a str, &'a str>,
}

impl<'a> EnumImpls<'a> {
    fn new(model: &'a Model) -> Self {
        use crate::program::model::workspace::ModelObject;
        let mut declaring: HashMap<String, Vec<&'a ModelObject>> = HashMap::new();
        let mut codeunits = HashMap::new();
        for o in &model.workspace.objects {
            match o.object_type.as_str() {
                "Enum" => declaring.entry(values::fold(&o.name)).or_default().push(o),
                "EnumExtension" => {
                    if let Some(t) = &o.extends_target_name {
                        declaring.entry(values::fold(t)).or_default().push(o);
                    }
                }
                "Codeunit" => {
                    codeunits.insert(o.id.as_str(), (o.object_number, values::fold(&o.name)));
                }
                _ => {}
            }
        }
        let owner = model
            .workspace
            .routines
            .iter()
            .map(|r| (r.stable_routine_id.as_str(), r.object_id.as_str()))
            .collect();
        EnumImpls {
            declaring,
            codeunits,
            owner,
        }
    }

    /// The codeunit references implementing interface `iface` for the enum
    /// values `vals`, each resolved to at least one loaded codeunit; `None`
    /// when one value is not an enum value, is not found, or its
    /// implementation cannot be read or resolved (then every implementation
    /// stays possible).
    fn implementers(
        &self,
        iface: &str,
        vals: &[values::Val],
    ) -> Option<Vec<&'a crate::program::node_extract::ObjectRef>> {
        use crate::program::node_extract::ObjectRef;
        let mut out: Vec<&'a ObjectRef> = Vec::new();
        for v in vals {
            let values::Val::Enum(e, m) = v else {
                return None;
            };
            let objs = self.declaring.get(&**e)?;
            // ENG-1201: two enums of the name: which one has the value is not known. The `#if` copies
            // of one enum have one id.
            let mut enums = objs.iter().filter(|o| o.object_type == "Enum");
            if let Some(first) = enums.next()
                && enums.any(|o| o.id != first.id)
            {
                return None;
            }
            // The base enum's default covers an extension value that names
            // none of its own.
            let base_default = objs
                .iter()
                .find(|o| o.object_type == "Enum")
                .and_then(|o| o.enum_impls.as_ref())
                .map(|x| x.default.as_ref());
            let mut found = false;
            for o in objs {
                let Some(ei) = &o.enum_impls else {
                    // A declaring object whose values were not read (a
                    // symbol-only enum or extension) may hold the value.
                    return None;
                };
                let Some((_, pairs)) = ei.values.iter().find(|(n, _)| n.as_str() == &**m) else {
                    continue;
                };
                found = true;
                let pick = |ps: &'a Option<Vec<crate::program::model::workspace::EnumImplPair>>| {
                    ps.as_ref()
                        .map(|ps| ps.iter().find(|(i, _)| i.as_str() == iface).map(|(_, c)| c))
                };
                let c = match pick(pairs)? {
                    Some(c) => c,
                    None => match pick(&ei.default)? {
                        Some(c) => c,
                        None => match base_default {
                            Some(Some(d)) => d
                                .iter()
                                .find(|(i, _)| i.as_str() == iface)
                                .map(|(_, c)| c)?,
                            _ => return None,
                        },
                    },
                };
                let resolves = self.codeunits.values().any(|(n, name)| match c {
                    ObjectRef::Id(id) => id == n,
                    ObjectRef::Name { normalized_lc, .. } => normalized_lc == name,
                });
                if !resolves {
                    return None;
                }
                if !out.contains(&c) {
                    out.push(c);
                }
            }
            if !found {
                return None;
            }
        }
        Some(out)
    }

    /// Whether routine `to` (stable id) belongs to one of the codeunits
    /// `refs` names.
    fn is_one_of(&self, to: &str, refs: &[&crate::program::node_extract::ObjectRef]) -> bool {
        use crate::program::node_extract::ObjectRef;
        let Some((n, name)) = self.owner.get(to).and_then(|o| self.codeunits.get(o)) else {
            // A target that is no loaded codeunit routine: not ruled out.
            return true;
        };
        refs.iter().any(|c| match c {
            ObjectRef::Id(id) => id == n,
            ObjectRef::Name { normalized_lc, .. } => normalized_lc == name,
        })
    }
}

impl<'a> LiteralReach<'a> {
    pub(crate) fn new(tree: &'a CapabilitySnapshot, model: &'a Model) -> Self {
        Self::with_kept(tree, model, KeptElsewhere::AnyExternal)
    }

    /// [`Self::new`] with the RecordRef flow's "may be kept elsewhere" input stated
    /// ([`KeptElsewhere`], ENG-159): production's is [`KeptElsewhere::AnyExternal`].
    pub(crate) fn with_kept(
        tree: &'a CapabilitySnapshot,
        model: &'a Model,
        kept_elsewhere: KeptElsewhere,
    ) -> Self {
        Self::build(tree, model, kept_elsewhere, false)
    }

    /// ENG-1056: `self`'s search over known tables only: a check of a RecordRef's table passes on
    /// a table something names, or on one the root's caller chooses, never because the table was
    /// lost on the way. So a place `self` reaches and this does not runs only if a table nobody
    /// knows is the one checked for.
    ///
    /// Everything but the value flow is `self`'s own. That includes the exit guards of every
    /// routine, also of one only this search walks into: a guard is what the code declares
    /// ([`exit_guards`]), never what a flow found.
    pub(crate) fn known_tables(&self, tree: &'a CapabilitySnapshot, model: &'a Model) -> Self {
        let _s = crate::engine::perf_trace::span("literal", "literal.known_tables");
        #[cfg(test)]
        lost::KNOWN_BUILDS.with(|n| n.set(n.get() + 1));
        let flow = self.flow.known_only(tree);
        // `self` holds none where its own flow did not settle.
        let guards = if self.flow.usable() {
            Arc::clone(&self.guards)
        } else {
            Arc::new(guards_of_routines(&flow, model))
        };
        let (rel_params, rel_globals) = relevant(&flow, &guards, &self.tables);
        LiteralReach {
            walk: Arc::clone(&self.walk),
            flow: Arc::new(flow),
            guards,
            rel_params: Arc::new(rel_params),
            rel_globals: Arc::new(rel_globals),
            known_only: true,
        }
    }

    fn build(
        tree: &'a CapabilitySnapshot,
        model: &'a Model,
        kept_elsewhere: KeptElsewhere,
        code_only: bool,
    ) -> Self {
        let base = Arc::new(ReachBase::build(tree, model));
        // G34: the exit guards, and what a search must carry to read them
        // (and G33's table parameters).
        let flow = {
            let _f = crate::engine::perf_trace::span("literal", "literal.recref_flow");
            RecRefFlow::of_tree(tree, model, kept_elsewhere)
        };
        let _g = crate::engine::perf_trace::span("literal", "literal.exit_guards");
        let guards = if flow.usable() {
            guards_of_routines(&flow, model)
        } else {
            Default::default()
        };
        let (rel_params, rel_globals) = relevant(&flow, &guards, &base.tables);
        drop(_g);
        LiteralReach {
            walk: Arc::new(ReachWalk::over(base, tree, code_only)),
            flow: Arc::new(flow),
            guards: Arc::new(guards),
            rel_params: Arc::new(rel_params),
            rel_globals: Arc::new(rel_globals),
            known_only: false,
        }
        .finished()
    }

    /// ENG-762 stage (e): [`Self::new`] over CODE only: its walks never cross a configured
    /// edge (`TreeConfigured::edges`), and a dispatcher's fact in an arm body
    /// (`TreeConfigured::facts`) is no terminal. A filtered prove's slice and commit-between
    /// read it, so a site they find is a code site; what runs only through a configured
    /// dispatch weakens their answer instead (prove's conditional blockers, plan F3).
    pub(crate) fn code_only(tree: &'a CapabilitySnapshot, model: &'a Model) -> Self {
        Self::build(tree, model, KeptElsewhere::AnyExternal, true)
    }

    /// The other walk over the same `tree` ([`Self::code_only`], or every edge), sharing
    /// `self`'s edge-independent part.
    pub(crate) fn beside(&self, tree: &'a CapabilitySnapshot, code_only: bool) -> Self {
        LiteralReach {
            walk: Arc::new(ReachWalk::over(Arc::clone(&self.base), tree, code_only)),
            ..self.clone()
        }
        .finished()
    }

    /// The commit scopes over this walk's edges; `None` when no routine declares a behavior.
    pub(crate) fn commit_graph(&self) -> Option<&CbGraph<'a>> {
        self.commit_graph.as_ref()
    }

    /// `self`, whose walk is new, with what the walk's own rules read off it.
    fn finished(mut self) -> Self {
        let refusal = self
            .by_stable
            .values()
            .chain(self.arm_rows.values().flatten())
            // Also with no try call: a try function root states its callers'
            // assumption (`try_root_may_refuse`), its callers in other apps.
            .any(|r| {
                r.call_sites.iter().any(|c| c.try_call)
                    || crate::program::attributes::has_attribute(
                        &r.attributes_parsed,
                        "TryFunction",
                    )
            })
            .then(|| self.build_try_refusal());
        self.new_walk().refusal = refusal;
        // B7 review: the write facts, only when some checked run needs them.
        // ENG-22: also for a checked run with no edge (its own error).
        let pending = (self
            .traps
            .values()
            .flatten()
            .any(|&(_, k)| k == TrapKind::CheckedRun)
            || self
                .by_stable
                .values()
                .chain(self.arm_rows.values().flatten())
                .any(|r| r.call_sites.iter().any(|c| c.checked_run)))
        .then(|| self.build_pending_writes());
        self.new_walk().pending = pending;
        self
    }

    fn new_walk(&mut self) -> &mut ReachWalk<'a> {
        Arc::get_mut(&mut self.walk).expect("a walk is shared only once it is finished")
    }
}

impl<'a> ReachWalk<'a> {
    /// The walk over `tree`'s edges, or over its code edges only, on `base` (built from `tree`).
    fn over(base: Arc<ReachBase<'a>>, tree: &'a CapabilitySnapshot, code_only: bool) -> Self {
        let _s = crate::engine::perf_trace::span("literal", "literal.walk");
        let facts: &'a [crate::engine::l5::snapshot::SnapshotCapabilityFact] =
            &tree.capability_facts;
        // The strings are borrowed from the rows' tables, which the rows of
        // `facts` keep alive for `'a`.
        let terminals =
            TerminalFacts::new_except(facts, |f| code_only && tree.configured.holds_fact(f));
        let mut out: HashMap<&str, Vec<OutEdge>> = HashMap::new();
        let mut traps: HashMap<&str, Vec<(u32, TrapKind)>> = HashMap::new();
        let mut page_events: PageEvents<'_> = FxHashMap::default();
        for (i, e) in tree.typed_edges.iter().enumerate() {
            if code_only && tree.configured.edges.contains(&i) {
                continue;
            }
            if let SnapshotGraphEdge::PlatformEvent {
                from,
                to,
                callsite_id,
                event_id,
                ..
            } = e
                && crate::program::model::events::page_event_name(event_id).is_some()
            {
                page_events
                    .entry((from, to, callsite_id))
                    .or_default()
                    .push(event_id);
            }
            if let Some((from, to, site, binds)) = edge_parts(e) {
                let list = out.entry(from).or_default();
                if let Some(k) = edge_trap(
                    e,
                    &base.by_stable,
                    &base.site_rows,
                    &base.under_asserterror,
                    &base.isolated_events,
                ) {
                    let j = u32::try_from(list.len()).expect("an edge position fits u32");
                    traps.entry(from).or_default().push((j, k));
                }
                list.push((to, site, binds, e.edge_kind()));
            }
        }
        ReachWalk {
            temps: temp::Followed::over(&out, &*base),
            base,
            out,
            page_events,
            terminals,
            traps,
            below_collectors: std::sync::OnceLock::new(),
            pending: None,
            commit_graph: CbGraph::of_walk(tree, code_only),
            refusal: None,
        }
    }
}

/// Every routine's [`exit_guards`].
fn guards_of_routines<'a>(flow: &RecRefFlow<'a>, model: &'a Model) -> ExitGuards<'a> {
    let mut guards = ExitGuards::default();
    for (i, r) in model.workspace.routines.iter().enumerate() {
        if flow.index_of(&r.stable_routine_id) != Some(i) {
            continue;
        }
        let g = exit_guards(flow, i);
        if !g.is_empty() {
            guards.insert(r.stable_routine_id.as_str(), g);
        }
    }
    guards
}

/// What a search must carry to read `guards` and `tables` ([`RecRefFlow::relevance`]); nothing
/// where `flow` did not settle.
fn relevant<'a>(
    flow: &RecRefFlow<'a>,
    guards: &ExitGuards<'a>,
    tables: &HashMap<&'a str, TableFrame>,
) -> (RelevantParams, RelevantGlobals<'a>) {
    let mut seeds: Vec<(usize, Atom)> = Vec::new();
    if flow.usable() {
        for (stable, g) in guards {
            if let Some(i) = flow.index_of(stable) {
                let atoms = g.values().flatten().flat_map(|(atoms, _)| atoms);
                seeds.extend(atoms.map(|a| (i, a.clone())));
            }
        }
        for (stable, t) in tables {
            if let Some(i) = flow.index_of(stable) {
                seeds.extend(t.usable.iter().map(|&p| (i, Atom::Param(p))));
            }
        }
        if flow.is_known_only() {
            seeds.extend(flow.condition_atoms());
        }
    }
    if seeds.is_empty() {
        Default::default()
    } else {
        flow.relevance(seeds)
    }
}

impl<'a> ReachBase<'a> {
    fn build(tree: &'a CapabilitySnapshot, model: &'a Model) -> Self {
        let _s = crate::engine::perf_trace::span("literal", "literal.build");
        let routines = &model.workspace.routines;
        let by_id: HashMap<&str, &ModelRoutine> =
            routines.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut callees: HashMap<&str, Vec<&str>> = HashMap::new();
        // B7: the call sites with a builtin edge (no AL code runs there). Whether such a call
        // may change an argument (the guard frames, E1, E2) reads `model.calls.platform_sites`
        // instead (ENG-137): that set drops a site that also has a targeted edge.
        let mut builtin_sites: HashSet<&str> = HashSet::new();
        let mut rows_only: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
        for e in model.calls.kept_edges() {
            let one = match &e.target {
                CallTarget::One(to) => Some(to.as_str()),
                // Such a site runs unknown code (`pending_writes::unknown_code_sites`). Beside a
                // certain `One` it is an interface call: it cannot run a procedure without the
                // interface's parameters, so each argument goes by value or by `var` as in `One`.
                CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
            };
            if let Some(to) = one
                && !crate::engine::l4::combined_graph::typed_cone_carries(e)
                && let (Some(from), Some(to)) = (by_id.get(e.from.as_str()), by_id.get(to))
            {
                let callees = rows_only.entry(&from.stable_routine_id).or_default();
                callees.push(&to.stable_routine_id);
            }
            // ENG-691: a builtin's platform-event subscriber is no callee of its call site (it
            // takes none of the call's arguments); the snapshot edge carries its reach.
            if let Some(to) = one
                && e.dispatch_kind != crate::program::model::taxonomy::DispatchKind::PlatformEvent
            {
                callees.entry(e.callsite_id.as_str()).or_default().push(to);
            }
            if e.resolution == crate::program::model::taxonomy::Resolution::Builtin {
                builtin_sites.insert(e.callsite_id.as_str());
            }
        }
        // ENG-464: cross-app, `model.calls` holds the workspace callers' calls only; the
        // tree holds every caller's builtin sites. Without these, a platform call in dependency
        // code (`Dictionary.Add`) read as unknown code (a write may be pending behind it).
        builtin_sites.extend(tree.builtin_callsites());
        let tables_by_id =
            crate::program::model::workspace::table_by_id_preferring_real(&model.workspace.tables);
        // ENG-1315: while an app is missing, `Database::Crate` may be its table (a `using`): any value.
        let table_numbers = if model.has_every_app() {
            values::table_numbers(&model.workspace.tables)
        } else {
            values::TableNumbers::default()
        };
        let mut frames = FxHashMap::default();
        let mut tables = HashMap::new();
        let mut value_frames = FxHashMap::default();
        // Per model row (by address): the parameters it provably never changes.
        let mut kept: FxHashMap<usize, Vec<u32>> = FxHashMap::default();
        let mut by_stable = HashMap::new();
        let mut op_owner = FxHashMap::default();
        let mut rows_per_stable: HashMap<&str, usize> = HashMap::new();
        for r in routines {
            *rows_per_stable
                .entry(r.stable_routine_id.as_str())
                .or_default() += 1;
        }
        let mut site_rows: FxHashMap<&str, &ModelRoutine> = FxHashMap::default();
        let mut arm_rows: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
        for r in routines {
            by_stable.entry(r.stable_routine_id.as_str()).or_insert(r);
            if rows_per_stable[r.stable_routine_id.as_str()] > 1 {
                arm_rows
                    .entry(r.stable_routine_id.as_str())
                    .or_default()
                    .push(r);
                // Engine limits B2: each row (`#if` arm) owns its sites.
                for cs in &r.call_sites {
                    site_rows.insert(cs.id.as_str(), r);
                    site_rows.insert(cs.operation_id.as_str(), r);
                }
                for o in &r.operation_sites {
                    site_rows.insert(o.id.as_str(), r);
                }
                for o in &r.record_operations {
                    site_rows.insert(o.id.as_str(), r);
                }
            }
            // ENG-137: the platform class from the one set every frame reader shares (E1/E2
            // read it too): `builtin_sites` would keep a site that also has a targeted edge.
            let callees_at = |cs: &str| {
                SiteCallees::of(
                    callees.get(cs).cloned().unwrap_or_default(),
                    model.calls.platform_sites.contains(cs),
                )
            };
            // A routine's frames take the parameters usable in EVERY row: a row with none
            // usable (no frame) merges as an empty frame, not as no row at all, or a
            // parameter another row writes would stay bound (sol, ENG-135). Frames left with
            // nothing usable are dropped after the loop.
            let multi = rows_per_stable[r.stable_routine_id.as_str()] > 1;
            if let Some(f) = frame_guards_over(r, callees_at, &by_id)
                .or_else(|| multi.then(FrameGuards::default))
            {
                // Engine limits B2: a routine's rows (its `#if` arms) each have
                // their own sites; its frame holds every row's sites (a shared
                // site: the LAST row's requirements) and the guard parameters
                // usable in every row.
                match frames.entry(r.stable_routine_id.as_str()) {
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(f);
                    }
                    std::collections::hash_map::Entry::Occupied(mut o) => {
                        let prev: &mut FrameGuards = o.get_mut();
                        prev.usable.retain(|i| f.usable.contains(i));
                        prev.by_site.extend(f.by_site);
                    }
                }
            }
            if let Some(t) = table_frame(r).or_else(|| multi.then(TableFrame::default)) {
                // As the frame: every row's sites, the parameters usable in
                // every row.
                match tables.entry(r.stable_routine_id.as_str()) {
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert(t);
                    }
                    std::collections::hash_map::Entry::Occupied(mut o) => {
                        let prev: &mut TableFrame = o.get_mut();
                        prev.usable.retain(|i| t.usable.contains(i));
                        prev.by_site.extend(t.by_site);
                    }
                }
            }
            let passes_by_value = |cs_id: &str, arg: u32| {
                value_passes_by_value(r, cs_id, arg, &callees, &model.calls.platform_sites, &by_id)
            };
            let resolve = |l: &crate::program::body::features::ValueLabel| {
                values::resolve_label(r, &tables_by_id, &table_numbers, l)
            };
            kept.insert(row_key(r), values::kept_params(r, passes_by_value));
            if let Some(v) = values::value_frame(r, passes_by_value, &resolve)
                .or_else(|| multi.then(values::ValueFrame::default))
            {
                match value_frames.entry(r.stable_routine_id.as_str()) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(v);
                    }
                    std::collections::hash_map::Entry::Occupied(mut o) => {
                        let prev: &mut values::ValueFrame = o.get_mut();
                        prev.usable.retain(|u| v.usable.contains(u));
                        prev.by_site.extend(v.by_site);
                    }
                }
            }
            for op in &r.record_operations {
                op_owner.insert(op.id.as_str(), r.stable_routine_id.as_str());
            }
            for op in &r.operation_sites {
                op_owner.insert(op.id.as_str(), r.stable_routine_id.as_str());
            }
            for cs in &r.call_sites {
                op_owner.insert(cs.operation_id.as_str(), r.stable_routine_id.as_str());
                // G46: a boundary group's crossing is named by call site id.
                op_owner.insert(cs.id.as_str(), r.stable_routine_id.as_str());
            }
        }
        // A merged frame with nothing usable binds nothing: drop it (as a single row with no
        // usable parameter has none).
        frames.retain(|_, f: &mut FrameGuards| !f.usable.is_empty());
        tables.retain(|_, t: &mut TableFrame| !t.usable.is_empty());
        value_frames.retain(|_, v: &mut values::ValueFrame| !v.usable.is_empty());
        let (flow_progs, flow_bind, keep_info) = build_flow(
            model,
            &by_id,
            &by_stable,
            &callees,
            &model.calls.platform_sites,
            &frames,
            &value_frames,
        );
        // ENG-1318: an extension's row may have the number, so the id, of a table. No test shows it here:
        // these names decide only where `RecRefFlow` did not settle.
        let table_names = (tables_by_id.iter())
            .map(|(id, t)| (*id, Arc::from(t.name.fold_identifier())))
            .collect();
        // B7/L23: the sites under asserterror, and the isolated events.
        let mut under_asserterror: HashSet<&str> = HashSet::new();
        for r in routines {
            for cs in &r.call_sites {
                if cs.under_asserterror == Some(true) {
                    under_asserterror.insert(cs.id.as_str());
                }
            }
            for o in &r.operation_sites {
                if o.under_asserterror == Some(true) {
                    under_asserterror.insert(o.id.as_str());
                }
            }
        }
        // Engine limits B2: an event isolated in some builds only is no trap: a
        // build that does not isolate it lets the error escape with no
        // condition, and the trap's words would say otherwise.
        let some_builds =
            crate::program::model::events::isolated_in_some_builds_only(&model.workspace.routines);
        let isolated_events: HashSet<&str> = model
            .events
            .graph
            .events
            .iter()
            .filter(|s| s.isolated == Some(true) && !some_builds.contains(&s.id))
            .map(|s| s.id.as_str())
            .collect();
        let unread = routines
            .iter()
            .filter(|r| crate::engine::l5::pending_writes::unread_row(r, model.routine_role(r)))
            .map(|r| r.stable_routine_id.as_str())
            .collect();
        let unknown_sites = tree.unknown_code.sites.iter().map(String::as_str).collect();
        let open_world_sites = tree
            .callsite_resolutions
            .iter()
            .filter(|c| c.open_world == Some(true))
            .map(|c| c.callsite_id.as_str())
            .collect();
        ReachBase {
            under_asserterror,
            isolated_events,
            extended_pages: crate::program::model::events::extended_pages(&model.workspace.objects),
            by_stable,
            unread,
            unknown_sites,
            open_world_sites,
            site_rows,
            arm_rows,
            kept,
            frames,
            tables,
            value_frames,
            flow_progs,
            flow_bind,
            keep_info,
            flow_cache: std::sync::Mutex::new(HashMap::new()),
            tables_by_id,
            table_numbers,
            table_names,
            op_owner,
            enum_impls: EnumImpls::new(model),
            collectors: routines
                .iter()
                .filter(|r| crate::engine::l5::traps::collects_errors(r))
                .map(|r| r.stable_routine_id.as_str())
                .collect(),
            builtin_sites,
            rows_only,
            known: std::sync::OnceLock::new(),
        }
    }
}

impl<'a> temp::Rows<'a> for ReachBase<'a> {
    fn rows(&self, stable: &str) -> &[&'a ModelRoutine] {
        match self.arm_rows.get(stable) {
            Some(arms) => arms,
            None => self.by_stable.get(stable).map_or(&[], std::slice::from_ref),
        }
    }

    fn row_at(&self, stable: &str, site: &str) -> Option<&'a ModelRoutine> {
        self.site_rows
            .get(site)
            .filter(|r| r.stable_routine_id == stable)
            .or_else(|| self.by_stable.get(stable))
            .copied()
    }
}

impl<'a> LiteralReach<'a> {
    /// Whether the out-edge of `f` to `to` (of edge kind `kind`) leaving at
    /// guarded site `site` cannot be taken under `b`: the site cannot run
    /// ([`Self::dead_at_m`]), or (round-4 literal routes) it is an interface
    /// dispatch whose receiver holds known enum values none of which selects
    /// `to`'s codeunit, or (ENG-1026) a table event whose subscriber leaves at
    /// once for a temporary record, as this one is. Where nobody knows whether it is,
    /// [`Self::known_tables`]' search does not take the edge.
    fn edge_dead(
        &self,
        f: &str,
        site: &str,
        to: &str,
        kind: &str,
        b: &Bindings,
        keep: &Keeps,
    ) -> bool {
        self.dead_at_m(f, site, b, keep)
            || (kind == "interface-dispatch" && self.dispatch_excluded(f, site, to, b, keep))
            || match self.raise(f, site, to, kind, b) {
                temp::Raise::Runs => false,
                temp::Raise::Exits => true,
                temp::Raise::Undecided => self.known_only,
            }
    }

    /// ENG-1026: what the temporary state of the record at `site` does to `f`'s edge to `to`.
    fn raise(&self, f: &str, site: &str, to: &str, kind: &str, b: &Bindings) -> temp::Raise {
        let edge: OutEdge<'_> = (to, Some(EdgeSite::Guarded(site)), false, kind);
        temp::raise(&*self.base, f, &edge, &b.temps)
    }

    /// `to`'s bindings across an edge of `kind` that `from`, entered with `b`, leaves at `site`:
    /// the one place that says what a search carries over an edge.
    fn entered(
        &self,
        from: &str,
        to: &str,
        site: Option<&str>,
        kind: &str,
        b: &Bindings,
        keep: &Keeps,
    ) -> Bindings {
        let mut out = match (kind, site) {
            ("direct-call" | "variable-typed-call" | "interface-dispatch", Some(cs)) => {
                self.bind_m(from, cs, to, b, keep)
            }
            _ => self.unbound_by(from, b, to, kind),
        };
        let edge: OutEdge<'_> = (to, site.map(EdgeSite::Guarded), false, kind);
        out.temps = self.temps.bound(&*self.base, from, &edge, &b.temps);
        // ENG-1227: a record nobody knows of may be temporary, so what follows `to`'s guard is not sure.
        if self.known_only
            && let Some(i) = self.temps.undecided(to, &out.temps)
        {
            out.temps.push((i, true));
            out.temps.sort_unstable();
        }
        out
    }

    /// Round-4 literal routes: whether interface call `site` of `f` cannot
    /// reach implementer routine `to` under `b`: the receiver is a local
    /// assigned from enum values the flow knows ([`lflow`]), each value's
    /// implementation of the interface resolves to a loaded codeunit, and
    /// `to` is in none of them. Anything unknown keeps the edge.
    fn dispatch_excluded(&self, f: &str, site: &str, to: &str, b: &Bindings, keep: &Keeps) -> bool {
        let Some(p) = self.flow_progs.get(f) else {
            return false;
        };
        let Some(ev) = self.flow_eval(f, b, keep) else {
            return false;
        };
        let Some((iface, vals)) = p.receiver_at(&ev, site) else {
            return false;
        };
        match self.enum_impls.implementers(iface, vals) {
            Some(refs) => !self.enum_impls.is_one_of(to, &refs),
            None => false,
        }
    }

    /// The tree's terminal records (design §3.4.1). Read by W2-0b's
    /// crossing-constrained witnesses; until then by the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn terminals(&self) -> &TerminalFacts<'a> {
        &self.terminals
    }

    /// The out-edges of `from` that are event dispatches, as (subscriber,
    /// event id): an event edge's identity on the search's own adjacency.
    /// Read by W2-0b's prefix phase; until then by the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn event_edges_from(&self, from: &str) -> Vec<(&'a str, &'a str)> {
        self.out
            .get(from)
            .into_iter()
            .flatten()
            .filter_map(|&(to, site, _, _)| match site {
                Some(EdgeSite::Event(ev)) => Some((to, ev)),
                _ => None,
            })
            .collect()
    }

    fn reqs_at(&self, routine: &str, site: &str) -> &[Req] {
        self.frames
            .get(routine)
            .and_then(|f| f.by_site.get(site))
            .map_or(&[], Vec::as_slice)
    }

    fn table_reqs_at(&self, routine: &str, site: &str) -> &[TableReq] {
        self.tables
            .get(routine)
            .and_then(|f| f.by_site.get(site))
            .map_or(&[], Vec::as_slice)
    }

    fn value_reqs_at(&self, routine: &str, site: &str) -> &[ValueReq] {
        self.value_frames
            .get(routine)
            .and_then(|f| f.by_site.get(site))
            .map_or(&[], Vec::as_slice)
    }

    /// Whether `site` of `routine` cannot run under `b`.
    fn dead_at(&self, routine: &str, site: &str, b: &Bindings) -> bool {
        self.dead_at_m(routine, site, b, ALL)
    }

    /// [`Self::dead_at`]; `keep` says which publisher keeps the flow follows
    /// (r3 E2, [`lflow`]).
    fn dead_at_m(&self, routine: &str, site: &str, b: &Bindings, keep: &Keeps) -> bool {
        contradicts(self.reqs_at(routine, site), b)
            || contradicts_tables(self.table_reqs_at(routine, site), b, self.flow.numbers())
            || values::contradicts(self.value_reqs_at(routine, site), b)
            || self
                .guards
                .get(routine)
                .and_then(|g| g.get(site))
                .is_some_and(|reqs| contradicts_atoms(reqs, b, self.flow.numbers()))
            || self.flow_progs.get(routine).is_some_and(|p| {
                self.flow_eval(routine, b, keep)
                    .is_some_and(|ev| p.dead(&ev, site))
            })
            || self.temps.stopped(routine, site, &b.temps)
    }

    /// r3 E2: the evaluation of `routine`'s flow program under `b`'s entry
    /// values, cached by its key. `None` when the routine has no program.
    fn flow_eval(&self, routine: &str, b: &Bindings, keep: &Keeps) -> Option<Arc<lflow::FlowEval>> {
        let p = self.flow_progs.get(routine)?;
        let entry: Vec<(u32, VSet)> = p
            .key_params
            .iter()
            .filter_map(|&i| b.entry_value(i).map(|v| (i, v)))
            .collect();
        let key: FlowKey = (p as *const lflow::FlowProgram as usize, entry, keep.clone());
        if let Some(ev) = self
            .flow_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
        {
            return Some(Arc::clone(ev));
        }
        let r = self.by_stable.get(routine)?;
        let resolve = |l: &crate::program::body::features::ValueLabel| {
            values::resolve_label(r, &self.tables_by_id, &self.table_numbers, l)
        };
        // The verdicts the evaluation asks about: an evaluation answers the
        // same under any keep choice that answers these the same way
        // ([`Self::dead_under`] reuses the full search on that).
        let asked = std::cell::RefCell::new(Vec::new());
        let mut ev = p.eval(
            &key.1,
            &resolve,
            &|k| {
                asked.borrow_mut().push(k);
                keep.follows(k)
            },
            None,
        );
        let mut asked = asked.into_inner();
        asked.sort_unstable();
        asked.dedup();
        ev.consulted = asked;
        let ev = Arc::new(ev);
        let mut cache = self.flow_cache.lock().unwrap_or_else(|p| p.into_inner());
        if cache.len() >= FLOW_CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, Arc::clone(&ev));
        Some(ev)
    }

    /// r3 E2: the keep verdicts the flow used at `routine` under `b`.
    fn keeps_at(&self, routine: &str, b: &Bindings) -> Vec<u32> {
        self.flow_eval(routine, b, ALL)
            .map_or_else(Vec::new, |ev| ev.keeps.clone())
    }

    /// `callee`'s bindings where nothing says what it is given: none. Over known tables only
    /// ([`RecRefFlow::known_only`], ENG-1056) each table it checks is then one nobody knows, not
    /// one the root's caller chooses: bound to no table, so no check passes on it.
    pub(crate) fn unbound(&self, callee: &str) -> Bindings {
        let mut out = Bindings::default();
        if !self.known_only {
            return out;
        }
        if let Some(c) = self.flow.index_of(callee) {
            let none = || TSet::from([]);
            let params = self.rel_params.get(&c).into_iter().flatten();
            out.tables = params.map(|&j| (j, none())).collect();
            let object = self.flow.routine(c).object_id.as_str();
            let globals = self.rel_globals.get(object).into_iter().flatten();
            out.globals = globals.map(|g| (Arc::clone(g), none())).collect();
            out.tables.sort();
            out.globals.sort();
        }
        out
    }

    /// `to`'s bindings across an edge of `kind` that takes no arguments by position, from `from`
    /// entered with `b`. Over known tables only (ENG-1056), an event's subscriber checks the
    /// tables its publisher was given: none known is no reason to call them lost.
    fn unbound_by(&self, from: &str, b: &Bindings, to: &str, kind: &str) -> Bindings {
        let mut out = self.unbound(to);
        if out.tables.is_empty() || kind != "event-dispatch" {
            return out;
        }
        let (Some(p), Some(s)) = (self.by_stable.get(from), self.by_stable.get(to)) else {
            return out;
        };
        out.tables.retain_mut(|(j, held)| {
            let Some(pp) = crate::engine::l4::summary_runner::event_publisher_param(p, s, *j)
            else {
                return true;
            };
            match b.tables.iter().find(|(k, _)| *k == pp.index) {
                Some((_, given)) => {
                    *held = given.clone();
                    true
                }
                // The search carries it, and nothing is said of it: the root caller's choice.
                None => {
                    let carried = self
                        .flow
                        .index_of(from)
                        .and_then(|i| self.rel_params.get(&i));
                    !carried.is_some_and(|c| c.contains(&pp.index))
                }
            }
        });
        out
    }

    /// ENG-1056: whether this is [`Self::known_tables`]' search.
    pub(crate) fn is_known_only(&self) -> bool {
        self.known_only
    }

    /// Whether the tables this search follows settled; if not, no check was decided.
    pub(crate) fn settled(&self) -> bool {
        self.flow.usable()
    }

    /// Whether operation or call `site` of `routine`, entered with `b`, can run.
    pub(crate) fn runs_at(&self, routine: &str, site: &str, b: &Bindings) -> bool {
        !self.dead_at(routine, site, b)
    }

    /// `step`'s callee's bindings, its caller entered with `b`; `None` when the step cannot run.
    pub(crate) fn follow(&self, step: &Step<'_>, b: &Bindings) -> Option<Bindings> {
        let site = step.site.and_then(EdgeSite::guarded);
        if site.is_some_and(|s| self.edge_dead(step.from, s, step.to, step.kind, b, ALL)) {
            return None;
        }
        Some(self.entered(step.from, step.to, site, step.kind, b, ALL))
    }

    /// The callee's bindings across a call at `site` of `caller` with `b`, but for its records'
    /// temporary states ([`Self::entered`]); `keep` as in [`Self::dead_at_m`].
    fn bind_m(
        &self,
        caller: &str,
        site: &str,
        callee: &str,
        b: &Bindings,
        keep: &Keeps,
    ) -> Bindings {
        let (f, t) = (self.frames.get(callee), self.tables.get(callee));
        let vf = self.value_frames.get(callee);
        let fb = self.flow_bind.get(callee);
        let ci = self.flow.index_of(callee);
        let rel_params = ci.and_then(|c| self.rel_params.get(&c));
        let rel_globals = ci.and_then(|c| {
            self.rel_globals
                .get(self.flow.routine(c).object_id.as_str())
        });
        if f.is_none()
            && t.is_none()
            && vf.is_none()
            && fb.is_none()
            && rel_params.is_none()
            && rel_globals.is_none()
        {
            return Bindings::default();
        }
        let Some((r, cs)) = self
            .row_at(caller, site)
            .and_then(|r| r.call_sites.iter().find(|c| c.id == site).map(|cs| (r, cs)))
        else {
            return self.unbound(callee);
        };
        // A caller opaque to names (a `with`, or a body with no tree) binds nothing: an
        // argument named there may be a field of a `with` receiver (sol on ENG-30).
        if crate::program::body::features::names_opaque(
            r.statement_tree.as_deref(),
            r.body_available,
        ) {
            return self.unbound(callee);
        }
        let forwarded = |j: u32| {
            cs.argument_bindings
                .iter()
                .find(|x| x.parameter_index == j && x.source_kind == "parameter")
                .and_then(|x| x.source_parameter_index)
        };
        // Whether the row holding the call never changes its parameter `i`: only then is the
        // entry value it was bound to still the value it forwards (sol, ENG-135).
        let caller_keeps = |i: u32| self.kept.get(&row_key(r)).is_some_and(|k| k.contains(&i));
        // r3 E2: what the caller's flow knows of each argument at this call
        // (its locals, a parameter it changed, a derived value).
        let caller_flow = self
            .flow_progs
            .get(caller)
            .zip(self.flow_eval(caller, b, keep));
        let flow_arg = |j: u32| -> Option<VSet> {
            let (p, ev) = caller_flow.as_ref()?;
            p.args_at(ev, site)
                .iter()
                .find(|(k, _)| *k == j)
                .map(|(_, v)| Arc::clone(v))
        };
        let mut out = Bindings::default();
        for &j in f.map_or(&[][..], |f| f.usable.as_slice()) {
            let text = cs
                .argument_texts
                .get(j as usize)
                .map(|t| t.trim().fold_identifier());
            let v = match text.as_deref() {
                Some("true") => Some(true),
                Some("false") => Some(false),
                _ => forwarded(j)
                    .and_then(|i| b.bools.iter().find(|&&(k, _)| k == i).map(|&(_, w)| w))
                    .or_else(|| match flow_arg(j).as_deref() {
                        Some([values::Val::Bool(v)]) => Some(*v),
                        _ => None,
                    }),
            };
            if let Some(v) = v {
                out.bools.push((j, v));
            }
        }
        for &j in t.map_or(&[][..], |t| t.usable.as_slice()) {
            let arg = cs
                .argument_texts
                .get(j as usize)
                .map(|a| a.trim().trim_matches('"').fold_identifier());
            // A record variable of the caller with a known table (the implicit
            // `Rec` included), else the caller's own known table parameter.
            let own = arg.as_deref().and_then(|a| {
                r.record_variables
                    .iter()
                    .find(|v| v.name.fold_identifier() == a)
                    .and_then(|v| v.table_id.as_deref())
                    .and_then(|id| self.table_names.get(id))
                    .map(|t| TSet::from([Arc::clone(t)]))
            });
            // A forwarded parameter holds its entry table only if the caller never changes it.
            // `b.tables` may also carry one the value flow (G34) bound on entry and the caller
            // then reassigns or passes to a `var` (ENG-135).
            let table = own.or_else(|| {
                forwarded(j).filter(|&i| caller_keeps(i)).and_then(|i| {
                    b.tables
                        .iter()
                        .find(|(k, _)| *k == i)
                        .map(|(_, t)| Arc::clone(t))
                })
            });
            if let Some(table) = table {
                out.tables.push((j, table));
            }
        }
        // r3 E1: an integer literal or a label (read in the CALLER's scope),
        // else the caller's own known value parameter it forwards; each in
        // the callee parameter's domain, else unknown.
        for (j, d) in vf.map_or(&[][..], |v| v.usable.as_slice()) {
            let literal = cs
                .argument_infos
                .get(*j as usize)
                .and_then(crate::program::body::features::ValueLabel::of_info)
                .and_then(|l| values::resolve_label(r, &self.tables_by_id, &self.table_numbers, &l))
                .and_then(|v| values::in_domain(&v, d))
                .map(|v| VSet::from([v]));
            let in_d = |held: &[values::Val]| -> Option<VSet> {
                let mut vs = held
                    .iter()
                    .map(|v| values::in_domain(v, d))
                    .collect::<Option<Vec<_>>>()?;
                vs.sort();
                vs.dedup();
                Some(VSet::from(vs))
            };
            let set = literal
                .or_else(|| {
                    let i = forwarded(*j)?;
                    let (_, held) = b.values.iter().find(|(k, _)| *k == i)?;
                    in_d(held)
                })
                // r3 E1's last rule, wired by E2: a caller's tracked local.
                .or_else(|| flow_arg(*j).and_then(|v| in_d(&v)));
            if let Some(set) = set {
                out.values.push((*j, set));
            }
        }
        // r3 E2: the parameters the callee's flow reads that the lists above
        // do not bind: what the caller's flow knows of the argument, else a
        // literal, else the caller's own known parameter it forwards.
        for (j, d) in fb.map_or(&[][..], Vec::as_slice) {
            let raw = flow_arg(*j)
                .or_else(|| {
                    let text = cs.argument_texts.get(*j as usize)?.trim().fold_identifier();
                    match text.as_str() {
                        "true" => Some(Arc::from([values::Val::Bool(true)])),
                        "false" => Some(Arc::from([values::Val::Bool(false)])),
                        _ => cs
                            .argument_infos
                            .get(*j as usize)
                            .and_then(crate::program::body::features::ValueLabel::of_info)
                            .and_then(|l| {
                                values::resolve_label(
                                    r,
                                    &self.tables_by_id,
                                    &self.table_numbers,
                                    &l,
                                )
                            })
                            .map(|v| Arc::from([v])),
                    }
                })
                .or_else(|| {
                    forwarded(*j)
                        .filter(|&i| caller_keeps(i))
                        .and_then(|i| b.entry_value(i))
                })
                // Round-4 literal routes: a Variant parameter holds the
                // static type of the caller's variable passed to it (the
                // implicit `Rec` included).
                .or_else(|| {
                    if *d != lflow::FDom::Variant {
                        return None;
                    }
                    let info = cs.argument_infos.get(*j as usize)?;
                    if !matches!(info.kind.as_str(), "identifier" | "quoted_identifier") {
                        return None;
                    }
                    let name = values::fold(&info.text);
                    let ty = match r.variables.iter().find(|v| values::fold(&v.name) == name) {
                        Some(v) => values::variant_type_of(&v.declared_type)?,
                        None => r
                            .record_variables
                            .iter()
                            .any(|v| v.is_implicit_rec && values::fold(&v.name) == name)
                            .then(|| values::Val::Type(Arc::from("record")))?,
                    };
                    Some(VSet::from([ty]))
                });
            if let Some(set) = raw.and_then(|v| lflow::conv_set(&v, d)) {
                out.flow.push((*j, set));
            }
        }
        // G34: what the value flow knows of the callee's relevant parameters
        // (G33's included, where it knows more), and of its instance's globals.
        // The row that holds the call site (an `#if` arm), not the caller's first row: the
        // argument's tables are what THAT arm leaves in it (sol, ENG-135).
        if let (Some(c), Some(fi)) = (ci, self.flow.index_of_row(r)) {
            // G34 decides every relevant parameter: its tables replace the frame's, and when it
            // cannot establish them (an alias rebound in place, `R := V; R.GetTable(X)`, or any
            // value it cannot follow) the parameter is unbound, not left at a stale entry table
            // (sol round 7, ENG-135).
            for &j in rel_params.into_iter().flatten() {
                out.tables.retain(|(k, _)| *k != j);
                if let Some(set) = self.flow.arg_tables(fi, cs, j, &b.tables, &b.globals) {
                    out.tables.push((j, set));
                }
            }
            if let Some(wanted) = rel_globals.filter(|g| !g.is_empty()) {
                if self.flow.is_self_call(fi, cs, c) {
                    out.globals = b
                        .globals
                        .iter()
                        .filter(|(g, _)| wanted.contains(g))
                        .cloned()
                        .collect();
                } else {
                    let wanted: Vec<Arc<str>> = wanted.iter().cloned().collect();
                    let held = self
                        .flow
                        .instance_globals(fi, cs, c, &wanted, &b.tables, &b.globals);
                    if held.is_none() {
                        out.globals = self.unbound(callee).globals;
                    }
                    for (g, atoms) in held.into_iter().flatten() {
                        if let Some(set) = eval(&atoms, &b.tables, &b.globals) {
                            out.globals.push((g, set));
                        }
                    }
                }
            }
        }
        out.bools.sort_unstable();
        out.tables.sort();
        out.globals.sort();
        out.values.sort();
        out.flow.sort();
        out
    }

    /// Every routine reached from `root` with guards ignored, and the binding
    /// states reached with them; `None` when the guarded search hit the cap.
    fn search(&self, root: &'a str, keep: &Keeps) -> Option<Reached<'a>> {
        let mut plain: HashSet<&str> = HashSet::from([root]);
        let mut q = VecDeque::from([root]);
        while let Some(f) = q.pop_front() {
            for &(to, _, _, _) in self.out.get(f).into_iter().flatten() {
                if plain.insert(to) {
                    q.push_back(to);
                }
            }
        }
        let mut seen: HashSet<(&str, Bindings)> = HashSet::from([(root, Bindings::default())]);
        let mut states: HashMap<&str, Vec<Bindings>> =
            HashMap::from([(root, vec![Bindings::default()])]);
        let mut q = VecDeque::from([(root, Bindings::default())]);
        while let Some((f, b)) = q.pop_front() {
            for (to, nb) in self.successors(f, &b, keep) {
                if seen.insert((to, nb.clone())) {
                    if seen.len() > STATE_CAP {
                        return None;
                    }
                    states.entry(to).or_default().push(nb.clone());
                    q.push_back((to, nb));
                }
            }
        }
        Some((plain, states))
    }

    /// The states the guarded search ([`Self::search`]) steps to from `f`
    /// entered with `b`, following the keep verdicts `keep` follows: one per
    /// out-edge that can run, in edge order.
    fn successors(&self, f: &'a str, b: &Bindings, keep: &Keeps) -> Vec<State<'a>> {
        self.live_out(f, b, keep).map(|(_, s)| s).collect()
    }

    /// [`Self::successors`], each with the out-edge it takes.
    fn live_out<'s>(
        &'s self,
        f: &'a str,
        b: &'s Bindings,
        keep: &'s Keeps,
    ) -> impl Iterator<Item = (&'s OutEdge<'a>, State<'a>)> + 's {
        let edges = self.out.get(f).into_iter().flatten();
        edges.filter_map(move |edge| {
            let &(to, site, _, kind) = edge;
            let site = site.and_then(EdgeSite::guarded);
            if let Some(s) = site
                && self.edge_dead(f, s, to, kind, b, keep)
            {
                return None;
            }
            Some((edge, (to, self.entered(f, to, site, kind, b, keep))))
        })
    }

    /// r3 §7 R1: the guarded search from `root` with every keep verdict
    /// followed ([`Self::search`]), kept as a graph for
    /// [`Self::dead_under`]. `None` when it hits the cap.
    fn keep_graph(&self, root: &'a str) -> Option<KeepGraph<'a>> {
        let start: State<'a> = (root, Bindings::default());
        let mut g = KeepGraph {
            states: vec![start.clone()],
            index: HashMap::from([(start, 0)]),
            succ: Vec::new(),
            asked: Vec::new(),
        };
        let mut i = 0;
        while i < g.states.len() {
            let (f, b) = g.states[i].clone();
            g.asked.push(
                self.flow_eval(f, &b, ALL)
                    .map_or_else(Vec::new, |ev| ev.consulted.clone()),
            );
            let mut next = Vec::new();
            for s in self.successors(f, &b, ALL) {
                let j = match g.index.get(&s) {
                    Some(&j) => j,
                    None => {
                        let j = g.states.len();
                        g.index.insert(s.clone(), j);
                        g.states.push(s);
                        if g.states.len() > STATE_CAP {
                            return None;
                        }
                        j
                    }
                };
                next.push(j);
            }
            g.succ.push(next);
            i += 1;
        }
        Some(g)
    }

    /// r3 §7 R1: of `rows` (rows the search with every keep followed rules
    /// out), those the search following only `keep`'s verdicts rules out
    /// too, exactly as [`Self::search`] and [`Self::judge`] under `keep`
    /// would say (`None`: that search hits the cap), without running it.
    /// `shell` holds the search's routines reached with guards ignored
    /// (they do not depend on the keeps); its states are filled for the
    /// judging and left empty.
    ///
    /// A state's flow evaluation depends on the keep choice only through
    /// the verdicts it asks about ([`lflow::FlowEval::consulted`]), and
    /// everything the search and the judge read of a state under a keep
    /// choice comes from that one evaluation ([`Self::flow_eval`]). So a
    /// state of `g` whose evaluation `keep` answers the same way as under
    /// every keep (every verdict it asked about followed) has the same
    /// successors and the same rulings: its successors are read from `g`.
    /// Only the other states, and the states not in `g` they lead to, are
    /// stepped again. Which states are reached does not depend on the order
    /// they are met, so the cap is hit exactly when the search hits it.
    /// A row of `rows` stays dead unless a reached state that is stepped
    /// again lets it run (every other reached state rules it out as in
    /// `g`), so only those states, and only `rows`, are judged
    /// ([`Self::judge_row`], the judge's own ruling of one row).
    fn dead_under(
        &self,
        g: &KeepGraph<'a>,
        shell: &mut Reached<'a>,
        rows: &[usize],
        keep: &Keeps,
        effects: &[DigestEffectResult],
        per_site: &[&str],
    ) -> Option<HashSet<usize>> {
        let same = |i: usize| g.asked[i].iter().all(|&k| keep.follows(k));
        let mut seen = vec![false; g.states.len()];
        seen[0] = true;
        let mut count = 1usize;
        let mut fresh: HashSet<State<'a>> = HashSet::new();
        let mut q_old: VecDeque<usize> = VecDeque::from([0]);
        let mut q_new: VecDeque<State<'a>> = VecDeque::new();
        let mut stepped: HashMap<&'a str, Vec<Bindings>> = HashMap::new();
        loop {
            let (f, b) = if let Some(i) = q_old.pop_front() {
                if same(i) {
                    for &j in &g.succ[i] {
                        if !seen[j] {
                            seen[j] = true;
                            count += 1;
                            if count > STATE_CAP {
                                return None;
                            }
                            q_old.push_back(j);
                        }
                    }
                    continue;
                }
                g.states[i].clone()
            } else if let Some(s) = q_new.pop_front() {
                s
            } else {
                break;
            };
            for s in self.successors(f, &b, keep) {
                match g.index.get(&s) {
                    Some(&j) => {
                        if !seen[j] {
                            seen[j] = true;
                            count += 1;
                            if count > STATE_CAP {
                                return None;
                            }
                            q_old.push_back(j);
                        }
                    }
                    None => {
                        if fresh.insert(s.clone()) {
                            count += 1;
                            if count > STATE_CAP {
                                return None;
                            }
                            q_new.push_back(s);
                        }
                    }
                }
            }
            stepped.entry(f).or_default().push(b);
        }
        shell.1 = stepped;
        let out = rows
            .iter()
            .copied()
            .filter(|&i| self.judge_row(shell, &effects[i], per_site, keep, None))
            .collect();
        shell.1.clear();
        Some(out)
    }

    /// G35: the guarded search from `root`, keeping each state's parent and
    /// its order of visit, so [`Self::group_witness`] can read a path that can
    /// run off it. `None` when the search hit the cap. (A read names its
    /// roots by [`Self::live_tree_of`].)
    pub(crate) fn live_tree(&self, root: &'a str) -> Option<LiveTree<'a>> {
        self.tree_from((root, Bindings::default()), STATE_CAP, &|| false)
            .ok()
    }

    /// [`Self::live_tree`] of a root named by a string of any lifetime (a
    /// read's own entry): the search runs from the model's own copy of the
    /// id, so its states may outlive the entry (a streamed read's suffix
    /// trees serve every batch). `None` too for an id the model has no row
    /// for (every entry's root is a model routine), as for a capped search:
    /// nothing is pruned on it.
    pub(crate) fn live_tree_of(&self, root: &str) -> Option<LiveTree<'a>> {
        let (&root, _) = self.by_stable.get_key_value(root)?;
        self.tree_from((root, Bindings::default()), STATE_CAP, &|| false)
            .ok()
    }

    /// ENG-345: the routines `tree` runs, each once, with every `#if` arm's row.
    pub(crate) fn live_routines(&self, tree: &LiveTree<'a>) -> Vec<&'a ModelRoutine> {
        let ids: std::collections::BTreeSet<&'a str> = tree.order.iter().map(|(r, _)| *r).collect();
        ids.into_iter()
            .flat_map(|id| match self.arm_rows.get(id) {
                Some(rows) => rows.clone(),
                None => self.by_stable.get(id).copied().into_iter().collect(),
            })
            .collect()
    }

    /// ENG-345: whether `tree` runs `site` of `routine` in one of its states.
    pub(crate) fn tree_runs(&self, tree: &LiveTree<'a>, routine: &str, site: &str) -> bool {
        tree.states_of(routine)
            .iter()
            .any(|&i| !self.dead_at(routine, site, &tree.order[i as usize].1))
    }

    /// The guarded search from `start` (a routine entered with known
    /// bindings), keeping each state's parent and the edge from it, in visit
    /// order. Stops at `cap` states, or when `cancel` says so (checked every
    /// [`CANCEL_EVERY`] states).
    fn tree_from(
        &self,
        start: State<'a>,
        cap: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<LiveTree<'a>, Stop> {
        self.tree_recording(start, cap, cancel, None)
    }

    /// [`Self::tree_from`], and when `rec` is given every transition the
    /// search examines, live or not (agent-tasks E2: the state-transition
    /// graph [`routes::StateGraph`] is built from them). The search itself
    /// is the same with or without `rec`: the same states, in the same
    /// order, with the same first parents.
    fn tree_recording(
        &self,
        start: State<'a>,
        cap: usize,
        cancel: &dyn Fn() -> bool,
        rec: Option<&mut routes::Recorder<'a>>,
    ) -> Result<LiveTree<'a>, Stop> {
        self.tree_recording_m(start, cap, cancel, rec, ALL, None)
    }

    /// [`Self::tree_recording`]; `keep` as in [`Self::dead_at_m`]; `untrap`:
    /// the trap edges it does not cross (B7/L23).
    fn tree_recording_m(
        &self,
        start: State<'a>,
        cap: usize,
        cancel: &dyn Fn() -> bool,
        mut rec: Option<&mut routes::Recorder<'a>>,
        keep: &Keeps,
        untrap: Option<&TrapScope<'a>>,
    ) -> Result<LiveTree<'a>, Stop> {
        let mut parent: HashMap<State<'a>, Option<(State<'a>, Via<'a>)>> =
            HashMap::from([(start.clone(), None)]);
        let mut order: Vec<State<'a>> = Vec::new();
        if let Some(r) = rec.as_deref_mut() {
            r.start(start.clone());
        }
        let mut q = VecDeque::from([start]);
        while let Some((f, b)) = q.pop_front() {
            if order.len().is_multiple_of(CANCEL_EVERY) && cancel() {
                return Err(Stop::Cancelled);
            }
            order.push((f, b.clone()));
            if let Some(r) = rec.as_deref_mut() {
                r.open_state();
            }
            let traps = match untrap {
                None => &[][..],
                Some(_) => self.traps.get(f).map_or(&[][..], Vec::as_slice),
            };
            for (j, &(to, edge_site, _, kind)) in self.out.get(f).into_iter().flatten().enumerate()
            {
                if let Some(scope) = untrap
                    && traps
                        .iter()
                        .any(|&(t, k)| t as usize == j && scope.stops(Untrap::Definite, f, t, k))
                {
                    continue;
                }
                let site = edge_site.and_then(EdgeSite::guarded);
                if let Some(s) = site
                    && self.edge_dead(f, s, to, kind, &b, keep)
                {
                    if let Some(r) = rec.as_deref_mut() {
                        r.dead(j);
                    }
                    continue;
                }
                let key = (to, self.entered(f, to, site, kind, &b, keep));
                if !parent.contains_key(&key) {
                    if parent.len() > cap {
                        return Err(Stop::Capped);
                    }
                    if let Some(r) = rec.as_deref_mut() {
                        // A new state's index is its discovery position,
                        // which is its position in `order` (the queue is
                        // first in, first out).
                        r.live_new(j, key.clone(), parent.len());
                    }
                    parent.insert(key.clone(), Some(((f, b.clone()), (edge_site, kind))));
                    q.push_back(key);
                } else if let Some(r) = rec.as_deref_mut() {
                    r.live_seen(j, &key);
                }
            }
        }
        Ok(LiveTree {
            parent,
            visited: Visited {
                order,
                by_routine: std::sync::OnceLock::new(),
            },
        })
    }

    /// Over `tree`, the first state (in visit order) of a routine owning one
    /// of `ops` where that operation can run, with that operation.
    fn first_live_owner<'t>(
        &self,
        tree: &'t LiveTree<'a>,
        ops: &'t [String],
    ) -> Option<(&'t State<'a>, &'t str)> {
        self.first_live_owner_m(tree, ops, ALL)
    }

    /// [`Self::first_live_owner`]; `keep` as in [`Self::dead_at_m`].
    fn first_live_owner_m<'t>(
        &self,
        tree: &'t LiveTree<'a>,
        ops: &'t [String],
        keep: &Keeps,
    ) -> Option<(&'t State<'a>, &'t str)> {
        // The earliest position over every op's owner states where the op can
        // run; at one position the first op in `ops` order (as a scan of the
        // tree in visit order would find).
        let mut best: Option<(u32, &'t str)> = None;
        for o in ops {
            let Some(owner) = self.op_owner.get(o.as_str()) else {
                continue;
            };
            for &i in tree.states_of(owner) {
                if best.is_some_and(|(b, _)| b <= i) {
                    break;
                }
                let (f, b) = &tree.order[i as usize];
                if !self.dead_at_m(f, o, b, keep) {
                    best = Some((i, o.as_str()));
                    break;
                }
            }
        }
        best.map(|(i, o)| (&tree.order[i as usize], o))
    }

    /// A witness over `tree` to the first state (in visit order) of a
    /// routine owning one of `ops` where that operation can run: the edges
    /// from the tree's start and the operation (final CDO output review,
    /// item 2: an own row whose listed paths all cannot run).
    pub(crate) fn tree_witness<'t>(
        &self,
        tree: &'t LiveTree<'a>,
        ops: &'t [String],
    ) -> Option<(Vec<Step<'a>>, &'t str)> {
        let (state, op) = self.first_live_owner(tree, ops)?;
        Some((tree.steps_to(state), op))
    }

    /// B7/L23: the guarded search from `root` that crosses no definite trap
    /// of `scope`, following no publisher keep verdict: it finds a route
    /// that escapes every definite trap, for printing. `None` when it hits
    /// the cap, or for a root the model has no row for.
    pub(crate) fn untrapped_tree(&self, root: &str, scope: &TrapScope<'a>) -> Option<LiveTree<'a>> {
        let (&root, _) = self.by_stable.get_key_value(root)?;
        self.tree_recording_m(
            (root, Bindings::default()),
            STATE_CAP,
            &|| false,
            None,
            NONE,
            Some(scope),
        )
        .ok()
    }

    /// B7/L23: whether a trap of a definite kind, an isolated event's, and
    /// a checked run leave a routine `tree` reaches.
    fn traps_reached(&self, tree: &LiveTree<'a>) -> (bool, bool, bool) {
        let (mut definite, mut isolated, mut checked) = (false, false, false);
        for (f, list) in &self.traps {
            if tree.states_of(f).is_empty() {
                continue;
            }
            for &(_, k) in list {
                if k.definite() {
                    definite = true;
                } else {
                    isolated = true;
                }
                checked |= k == TrapKind::CheckedRun;
            }
        }
        (definite, isolated, checked)
    }

    /// B7/L23: the traps root's error rulings read ([`TrapScope`]), from its
    /// ordinary search `tree`. `None` when no trap is in its reach (no
    /// ruling to make), or for a root the model has no row for.
    ///
    /// ENG-22: `runs` is the root's [`Self::run_points`] when the caller has
    /// them already (computed here otherwise, when a checked run is reached).
    pub(crate) fn trap_scope(
        &self,
        root: &str,
        tree: &LiveTree<'a>,
        runs: Option<&RunPoints<'a>>,
    ) -> Option<TrapScope<'a>> {
        let (definite, isolated, checked) = self.traps_reached(tree);
        if !definite && !isolated {
            return None;
        }
        let (soft, clean_checked, clean_by_commit) = if checked {
            match runs {
                Some(p) => self.soft_checked_runs(p),
                None => self.soft_checked_runs(&self.run_points(root)?),
            }
        } else {
            (HashSet::new(), false, false)
        };
        let mut scope = TrapScope {
            soft,
            clean_checked,
            clean_by_commit,
            definite: OpenReach {
                parent: HashMap::new(),
            },
            all: None,
            collected: None,
        };
        let definite = self.open_reach(root, &|f, j, k| scope.stops(Untrap::Definite, f, j, k))?;
        let mut collectors: Vec<&'a str> = (self.collectors.iter().copied())
            .filter(|c| definite.parent.contains_key(c))
            .collect();
        collectors.sort_unstable();
        scope.collected = (!collectors.is_empty()).then(|| self.collected_reach(collectors));
        scope.definite = definite;
        if isolated || !scope.soft.is_empty() {
            scope.all = Some(self.open_reach(root, &|_, _, _| true)?);
        }
        Some(scope)
    }

    /// Whether out-edge `j` of `f` is a checked run.
    fn is_checked_run_edge(&self, f: &str, j: u32) -> bool {
        self.traps
            .get(f)
            .is_some_and(|l| l.iter().any(|&(t, k)| t == j && k == TrapKind::CheckedRun))
    }

    /// ENG-480: whether out-edge `j` of `f` is a checked run whatever trap it reports (an
    /// `asserterror` around it reports that trap first): the run's transaction ends with it.
    fn is_run_edge(&self, f: &str, j: u32) -> bool {
        self.is_checked_run_edge(f, j)
            || self.edge_site(f, j).is_some_and(|s| {
                let to = self.out[f][j as usize].0;
                self.row_at(f, s)
                    .and_then(|r| r.call_sites.iter().find(|c| c.id == s))
                    .is_some_and(|cs| {
                        crate::engine::l5::pending_writes::is_checked_run(
                            cs,
                            self.by_stable.get(to).copied(),
                        )
                    })
            })
    }

    /// ENG-480 (sol r1 P1-1): whether site `s` of `f` calls a routine that may return with a
    /// table marked inconsistent ([`PendingWrites::may_mark`]), not through a checked run.
    fn site_may_mark(&self, f: &'a str, s: &str, w: &PendingWrites<'a>) -> bool {
        self.out
            .get(f)
            .into_iter()
            .flatten()
            .enumerate()
            .any(|(j, &(to, site, _, _))| {
                site.and_then(EdgeSite::guarded) == Some(s)
                    && w.may_mark.contains(to)
                    && !self.is_run_edge(f, u32::try_from(j).expect("an edge position fits u32"))
            })
    }

    /// B7 review: the snapshot's write facts ([`PendingWrites`]).
    /// ENG-10: [`TryRefusal`] over the whole snapshot.
    fn build_try_refusal(&self) -> TryRefusal<'a> {
        use crate::engine::l5::terminal_facts::{TerminalSite, TerminalTemp};
        let mut ops: HashSet<&'a str> = HashSet::new();
        let mut seeds: HashSet<&'a str> = HashSet::new();
        // shortcut: `asserterror R.Insert()` (no call between) still counts as
        // refused: the body walk marks `under_asserterror` on `Error()` sites
        // only (an over-report; engine limits L23 item 6).
        for rec in self.terminals.records() {
            if !matches!(rec.effect_type, "DB_INSERT" | "DB_MODIFY" | "DB_DELETE")
                || matches!(rec.temp, TerminalTemp::Known(true))
                || rec.is_data_transfer_copy()
            {
                continue;
            }
            seeds.insert(rec.owner);
            if !matches!(rec.terminal, TerminalSite::None) {
                ops.insert(rec.terminal.id());
            }
        }
        for (&id, &r) in &self.by_stable {
            let one = [r];
            let rows = self.arm_rows.get(id).map_or(&one[..], Vec::as_slice);
            for row in rows {
                // No body (a symbol-only dependency routine, a `[TryFunction]`
                // among them): unknown code. Interface methods dispatch to
                // their implementations, which carry their own facts.
                if !row.body_available && !row.object_type.eq_fold_identifier("Interface") {
                    seeds.insert(id);
                }
                // ENG-464 (sol review8): a body nobody read whole (the shared `unread_row`,
                // d50's: an incomplete parse drops the routine's own facts) may write too.
                if self.unread.contains(id) {
                    seeds.insert(id);
                }
                for op in row
                    .operation_sites
                    .iter()
                    .filter(|o| o.kind == "lock" || o.kind == "commit")
                {
                    ops.insert(op.id.as_str());
                    seeds.insert(id);
                }
                // A call no edge resolves (not a platform method): unknown code.
                let sited: HashSet<&str> = self
                    .out
                    .get(id)
                    .into_iter()
                    .flatten()
                    .filter_map(|&(_, s, _, _)| s.and_then(EdgeSite::guarded))
                    .collect();
                // ENG-464: and a site the shared classification calls unknown code, or an
                // open-world interface call ([`Self::refusal_unknown_site`]).
                if row.call_sites.iter().any(|c| {
                    ((!sited.contains(c.id.as_str())
                        && !self.builtin_sites.contains(c.id.as_str()))
                        || self.refusal_unknown_site(c.id.as_str()))
                        && c.under_asserterror != Some(true)
                }) {
                    seeds.insert(id);
                }
            }
        }
        let mut rev: HashMap<&'a str, Vec<&'a str>> = HashMap::new();
        for (&f, list) in &self.out {
            let traps = self.traps.get(f).map_or(&[][..], Vec::as_slice);
            for (j, &(to, _, _, _)) in list.iter().enumerate() {
                // A checked run or asserterror catches the refusal.
                if traps.iter().any(|&(t, k)| {
                    t as usize == j && matches!(k, TrapKind::CheckedRun | TrapKind::Asserterror)
                }) {
                    continue;
                }
                rev.entry(to).or_default().push(f);
                if !self.by_stable.contains_key(to) {
                    seeds.insert(to);
                }
            }
        }
        let mut closure = seeds.clone();
        let mut q: VecDeque<&'a str> = seeds.into_iter().collect();
        while let Some(x) = q.pop_front() {
            for &p in rev.get(x).map_or(&[][..], Vec::as_slice) {
                if closure.insert(p) {
                    q.push_back(p);
                }
            }
        }
        let mut try_sites: HashMap<&'a str, &'a str> = HashMap::new();
        let mut arg_ops: HashMap<&'a str, &'a str> = HashMap::new();
        for row in self
            .by_stable
            .values()
            .copied()
            .chain(self.arm_rows.values().flatten().copied())
        {
            for t in row.call_sites.iter().filter(|c| c.try_call) {
                let (a, tid) = (&t.source_anchor, t.id.as_str());
                for c in &row.call_sites {
                    if anchor_within(&c.source_anchor, a) {
                        try_sites.entry(c.id.as_str()).or_insert(tid);
                    }
                }
                try_sites.insert(tid, tid);
                for o in &row.operation_sites {
                    if anchor_within(&o.source_anchor, a) {
                        // `TryNoop(T.Insert(true))`: the operation's trigger
                        // and event edges run inside the try call too.
                        try_sites.entry(o.id.as_str()).or_insert(tid);
                        if ops.contains(o.id.as_str()) {
                            arg_ops.entry(o.id.as_str()).or_insert(tid);
                        }
                    }
                }
            }
        }
        // The routines that make a try call which may be refused (what it
        // or its arguments run is in `closure`, has no row, or is no edge),
        // then every routine that reaches one with no checked run or
        // asserterror: a refusal raised in there leaves any try call around.
        let mut nested: HashSet<&'a str> = HashSet::new();
        for (&f, list) in &self.out {
            if list.iter().any(|&(to, es, _, _)| {
                es.and_then(EdgeSite::guarded)
                    .is_some_and(|s| try_sites.contains_key(s))
                    && (closure.contains(to) || !self.by_stable.contains_key(to))
            }) {
                nested.insert(f);
            }
        }
        for (&id, &r) in &self.by_stable {
            let one = [r];
            let rows = self.arm_rows.get(id).map_or(&one[..], Vec::as_slice);
            if rows.iter().any(|row| {
                row.operation_sites
                    .iter()
                    .any(|o| arg_ops.contains_key(o.id.as_str()))
            }) {
                nested.insert(id);
            }
            // ENG-464: a site the reader counts as may-write (unknown code, or an open-world
            // interface call) may run a try call of its own that writes (T14): its refusal
            // leaves any try call around. Not under `asserterror`, which catches it (as the
            // seeds skip such a site; sol review8).
            if rows.iter().any(|row| {
                row.call_sites.iter().any(|c| {
                    self.refusal_unknown_site(c.id.as_str()) && c.under_asserterror != Some(true)
                })
            }) {
                nested.insert(id);
            }
        }
        let mut q: VecDeque<&'a str> = nested.iter().copied().collect();
        while let Some(x) = q.pop_front() {
            for &p in rev.get(x).map_or(&[][..], Vec::as_slice) {
                if nested.insert(p) {
                    q.push_back(p);
                }
            }
        }
        TryRefusal {
            ops,
            closure,
            nested,
            try_sites,
            arg_ops,
        }
    }

    /// ENG-10: the routines `root` reaches without crossing a checked run or
    /// an `asserterror` call, and those among them reached through a try call
    /// ([`InTry`]). A checked run or `asserterror` above the try call catches
    /// its refusal (T16, T15); one below it runs the code outside it (T10).
    /// `None` without refusal facts or for an unknown root.
    pub(crate) fn in_try_reach(&self, root: &str) -> Option<InTry<'a>> {
        let w = self.refusal.as_ref()?;
        let (&root, _) = self.by_stable.get_key_value(root)?;
        let mut it = InTry::default();
        it.open.insert(root);
        let mut q: VecDeque<(&'a str, Option<(&'a str, &'a str)>)> = VecDeque::from([(root, None)]);
        while let Some((f, via)) = q.pop_front() {
            let traps = self.traps.get(f).map_or(&[][..], Vec::as_slice);
            for (j, &(to, site, _, _)) in self.out.get(f).into_iter().flatten().enumerate() {
                if traps.iter().any(|&(t, k)| {
                    t as usize == j && matches!(k, TrapKind::CheckedRun | TrapKind::Asserterror)
                }) {
                    continue;
                }
                let next = via.or_else(|| {
                    site.and_then(EdgeSite::guarded)
                        .and_then(|s| w.try_sites.get(s))
                        .map(|&t| (f, t))
                });
                let fresh = match next {
                    Some(v) => match it.inside.entry(to) {
                        std::collections::hash_map::Entry::Vacant(e) => {
                            e.insert(v);
                            true
                        }
                        std::collections::hash_map::Entry::Occupied(_) => false,
                    },
                    None => it.open.insert(to),
                };
                if fresh {
                    q.push_back((to, next));
                }
            }
        }
        it.open.extend(it.inside.keys().copied());
        Some(it)
    }

    /// ENG-10: the try call (owner, call site) inside which the refused
    /// operation `op` runs on some route [`Self::in_try_reach`] holds: the
    /// first one on its owner's route, or the try call whose argument list
    /// holds `op`. `None`: `op` is no refused operation run inside one.
    pub(crate) fn refused_in_try(&self, it: &InTry<'a>, op: &str) -> Option<(&'a str, &'a str)> {
        let w = self.refusal.as_ref()?;
        if !w.ops.contains(op) {
            return None;
        }
        let owner = self.op_owner(op)?;
        if let Some(&v) = it.inside.get(owner) {
            return Some(v);
        }
        w.arg_ops
            .get(op)
            .filter(|_| it.open.contains(owner))
            .map(|&t| (owner, t))
    }

    /// ENG-10: whether code beyond the crossing edge `from → to` at `site`
    /// may be refused inside a try call on a route [`Self::in_try_reach`]
    /// holds: the edge runs inside one, and `to` may run a try call of its own
    /// that may be refused (`nested`). A write `to` runs directly needs no
    /// group: the outer try call's own row carries its refusal, and the
    /// group's own errors stay caught by that try call.
    /// The try call (owner, site) it runs inside, or `None`.
    pub(crate) fn crossing_in_try(
        &self,
        it: &InTry<'a>,
        from: &str,
        site: Option<&str>,
        to: &str,
    ) -> Option<(&'a str, &'a str)> {
        let w = self.refusal.as_ref()?;
        // The crossing edge itself must not be a checked run or asserterror.
        let traps = self.traps.get(from).map_or(&[][..], Vec::as_slice);
        let open_edge =
            self.out
                .get(from)
                .into_iter()
                .flatten()
                .enumerate()
                .any(|(j, &(t, es, _, _))| {
                    t == to
                        && es.and_then(EdgeSite::guarded) == site
                        && !traps.iter().any(|&(i, k)| {
                            i as usize == j
                                && matches!(k, TrapKind::CheckedRun | TrapKind::Asserterror)
                        })
                });
        if !open_edge || !it.open.contains(from) || !w.nested.contains(to) {
            return None;
        }
        if let Some(&v) = it.inside.get(from) {
            return Some(v);
        }
        let (&from, _) = self.by_stable.get_key_value(from)?;
        site.and_then(|s| w.try_sites.get(s)).map(|&t| (from, t))
    }

    /// ENG-10: the trap the try call `(owner, site)` raises a refusal at (the
    /// trap words name the try call).
    pub(crate) fn try_call_at(&self, owner: &str, site: &str) -> TrapAt {
        let a = self
            .row_at(owner, site)
            .and_then(|r| r.call_sites.iter().find(|c| c.id == site))
            .map(|c| &c.source_anchor);
        TrapAt {
            kind: TrapKind::TryRefusal,
            routine: owner.to_string(),
            file: a.map(|a| a.source_unit_id.to_string()),
            line: a.map(|a| a.start_line),
        }
    }

    /// ENG-10: the routines `root` reaches without crossing a checked run or
    /// an `asserterror` call: a try call's refusal error raised in one of them
    /// leaves the root (no try call catches it, the probe's T14).
    pub(crate) fn refusal_reach(&self, root: &str) -> Option<OpenReach<'a>> {
        self.open_reach(root, &|_, _, k| {
            matches!(k, TrapKind::CheckedRun | TrapKind::Asserterror)
        })
    }

    /// ENG-10: the error the try call at `site` raises when the server
    /// refuses a write inside it, from the root `open` was built for
    /// ([`Self::refusal_reach`]). `Caught` by [`TrapKind::TryRefusal`] when
    /// nothing inside the call may be refused ("not raised"); `Caught` by the
    /// trap that stops it when every route from the root crosses a checked
    /// run or an `asserterror` call; otherwise `UnlessWritePending` with
    /// [`TrapKind::TryRefusal`] (raised on such a server, never
    /// unconditional). `None` when the site has no known owner.
    pub(crate) fn try_refusal_verdict(
        &self,
        root: &str,
        open: Option<&OpenReach<'a>>,
        site: &str,
    ) -> Option<TrapVerdict> {
        let w = self.refusal.as_ref()?;
        let owner = self.op_owner(site)?;
        let row = self.row_at(owner, site)?;
        let cs = row.call_sites.iter().find(|c| c.id == site)?;
        let a = &cs.source_anchor;
        let at = TrapAt {
            kind: TrapKind::TryRefusal,
            routine: owner.to_string(),
            file: Some(a.source_unit_id.to_string()),
            line: Some(a.start_line),
        };
        let outs = self.out.get(owner).map_or(&[][..], Vec::as_slice);
        // What a call site of `owner` runs may be refused: a target in the
        // closure, a target with no row, or no edge at all (not a platform
        // method): unknown code.
        let runs_refused = |s: &str| {
            // ENG-464: unknown code by the shared classification, or an open-world interface
            // call ([`Self::refusal_unknown_site`]).
            if self.refusal_unknown_site(s) {
                return true;
            }
            let mut edge = false;
            for &(to, es, _, _) in outs {
                if es.and_then(EdgeSite::guarded) == Some(s) {
                    edge = true;
                    if w.closure.contains(to) || !self.by_stable.contains_key(to) {
                        return true;
                    }
                }
            }
            !edge && !self.builtin_sites.contains(s)
        };
        // Learn: "Arguments for a try function are evaluated inside the try
        // function" (the probe's T13): what the argument list runs counts.
        let within = |b: &crate::program::body::features::PAnchor| {
            b.source_unit_id == a.source_unit_id
                && (b.start_line, b.start_column) >= (a.start_line, a.start_column)
                && (b.end_line, b.end_column) <= (a.end_line, a.end_column)
        };
        let inside = runs_refused(site)
            || row
                .call_sites
                .iter()
                .filter(|c| c.id != site && within(&c.source_anchor))
                .any(|c| runs_refused(&c.id))
            || row
                .operation_sites
                .iter()
                .filter(|o| within(&o.source_anchor))
                // Record operations are operation sites too (`record-op`):
                // `TryTakes(R.Insert())` is found here, and an argument
                // operation's trigger or event that may be refused
                // (`TryNoop(T.Insert(true))`, `OnInsert` commits).
                .any(|o| {
                    w.ops.contains(o.id.as_str())
                        || outs.iter().any(|&(to, es, _, _)| {
                            es.and_then(EdgeSite::guarded) == Some(o.id.as_str())
                                && (w.closure.contains(to) || !self.by_stable.contains_key(to))
                        })
                });
        if !inside {
            return Some(TrapVerdict::Caught(at));
        }
        match open {
            Some(o) if !o.parent.contains_key(owner) => {
                // Every route crosses a checked run or `asserterror`: name the
                // first on one route (a route that crosses none would have put
                // `owner` in `o`).
                let all = self.open_reach(root, &|_, _, _| false)?;
                let caught_by = self
                    .open_steps(&all, owner)
                    .into_iter()
                    .find_map(|s| self.catching_trap(&s));
                Some(match caught_by {
                    Some(t) => TrapVerdict::Caught(t),
                    None => TrapVerdict::UnlessWritePending(at),
                })
            }
            _ => Some(TrapVerdict::UnlessWritePending(at)),
        }
    }

    /// ENG-10: whether a refused operation (or unknown code) may run from
    /// `routine` (stable id) without crossing a checked run or `asserterror`.
    pub(crate) fn may_refuse(&self, routine: &str) -> bool {
        self.refusal
            .as_ref()
            .is_some_and(|w| w.closure.contains(routine))
    }

    /// ENG-10: whether `root` is a `[TryFunction]` (on some `#if` arm) that
    /// may run a refused operation: a caller that uses its value gets the
    /// refusal error, which the root's own answer cannot see.
    pub(crate) fn try_root_may_refuse(&self, root: &str) -> bool {
        let Some(&r) = self.by_stable.get(root) else {
            return false;
        };
        let one = [r];
        let rows = self.arm_rows.get(root).map_or(&one[..], Vec::as_slice);
        rows.iter().any(|row| {
            crate::program::attributes::has_attribute(&row.attributes_parsed, "TryFunction")
        }) && self.may_refuse(root)
    }

    /// ENG-10: the operations the server refuses inside a try call (a
    /// non-temporary write, a `LockTable`, a `Commit()`).
    pub(crate) fn refused_ops(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.refusal.iter().flat_map(|w| w.ops.iter().copied())
    }

    /// ENG-10: whether any call site is a try call (the refusal facts exist).
    pub(crate) fn has_try_calls(&self) -> bool {
        self.refusal.is_some()
    }

    /// ENG-10: the checked run or `asserterror` trap step `s` crosses, as a
    /// [`TrapAt`] at the step's call site.
    fn catching_trap(&self, s: &Step<'a>) -> Option<TrapAt> {
        let traps = self.traps.get(s.from)?;
        let outs = self.out.get(s.from)?;
        let kind = traps.iter().find_map(|&(j, k)| {
            let (to, site, _, _) = outs[j as usize];
            (to == s.to
                && site == s.site
                && matches!(k, TrapKind::CheckedRun | TrapKind::Asserterror))
            .then_some(k)
        })?;
        let anchor = s
            .site
            .and_then(EdgeSite::guarded)
            .and_then(|id| {
                self.row_at(s.from, id)
                    .and_then(|r| r.call_sites.iter().find(|c| c.id == id))
            })
            .map(|c| &c.source_anchor);
        Some(TrapAt {
            kind,
            routine: s.from.to_string(),
            file: anchor.map(|a| a.source_unit_id.to_string()),
            line: anchor.map(|a| a.start_line),
        })
    }

    fn build_pending_writes(&self) -> PendingWrites<'a> {
        use crate::engine::l5::terminal_facts::{TerminalSite, TerminalTemp};
        {
            let mut write_sites = HashSet::new();
            let mut siteless_writers = HashSet::new();
            let mut seeds: HashSet<&'a str> = HashSet::new();
            // ENG-24: the one pending-write rule this search shares with d50's
            // transaction spans (`pending_writes::op_may_leave_write_pending`).
            use crate::engine::l5::pending_writes::op_may_leave_write_pending;
            for rec in self.terminals.records() {
                let op = match rec.effect_type {
                    "DB_INSERT" => "insert",
                    "DB_MODIFY" => "modify",
                    "DB_DELETE" => "delete",
                    _ => continue,
                };
                if !op_may_leave_write_pending(op, matches!(rec.temp, TerminalTemp::Known(true)))
                    || rec.is_data_transfer_copy()
                {
                    continue;
                }
                seeds.insert(rec.owner);
                match rec.terminal {
                    TerminalSite::None => {
                        siteless_writers.insert(rec.owner);
                    }
                    // An operation minted on a call site (a call's result, a
                    // Media import) has no site of its own: its call site's.
                    t => {
                        write_sites
                            .insert(crate::engine::l5::pending_writes::statement_site(t.id()));
                    }
                }
            }
            // ENG-22 (measured on the BC 28.4 sidecar): `LockTable` then a
            // read opens a write transaction (`IsInWriteTransaction()` is
            // true) and a checked run after it fails, as after a write. A
            // `LockTable` call counts as a write here.
            for (&id, &r) in &self.by_stable {
                let one = [r];
                let rows = self.arm_rows.get(id).map_or(&one[..], Vec::as_slice);
                for row in rows {
                    for op in row
                        .operation_sites
                        .iter()
                        .filter(|o| o.kind == "lock" && op_may_leave_write_pending("lock", false))
                    {
                        write_sites.insert(op.id.as_str());
                        seeds.insert(id);
                    }
                    // ENG-464 (sol review15): a `LockTable` minted on a call's result
                    // (`GetRow().LockTable()`) has no operation site; its call site's.
                    for op in row.record_operations.iter().filter(|o| o.op == "LockTable") {
                        if let Some(site) =
                            crate::program::model::workspace::field_ref_op_call_site(&op.id)
                        {
                            write_sites.insert(site);
                            seeds.insert(id);
                        }
                    }
                    // ENG-464 (sol review10): an IsolatedStorage write too
                    // (`cone_derived::store_op_may_leave_write_pending`, measured).
                    for c in row.call_sites.iter().filter(|c| {
                        crate::engine::l4::capability_cone::isolated_storage_site_op(c).is_some_and(
                            crate::engine::l4::cone_derived::store_op_may_leave_write_pending,
                        )
                    }) {
                        write_sites.insert(c.id.as_str());
                        seeds.insert(id);
                    }
                }
            }
            let mut rev: HashMap<&'a str, Vec<(&'a str, u32)>> = HashMap::new();
            for (&f, list) in &self.out {
                for (j, &(to, _, _, _)) in list.iter().enumerate() {
                    let j = u32::try_from(j).expect("an edge position fits u32");
                    rev.entry(to).or_default().push((f, j));
                    // A callee with no row, or a row nobody read: unknown code.
                    if !self.by_stable.contains_key(to) || self.unread.contains(to) {
                        seeds.insert(to);
                    }
                }
            }
            // An unknown-code call site ([`Self::unknown_site`]), in any `#if` alternative.
            for (&id, &r) in &self.by_stable {
                let sited: HashSet<&str> = self
                    .out
                    .get(id)
                    .into_iter()
                    .flatten()
                    .filter_map(|&(_, s, _, _)| s.and_then(EdgeSite::guarded))
                    .collect();
                let one = [r];
                let rows = self.arm_rows.get(id).map_or(&one[..], Vec::as_slice);
                if rows.iter().any(|row| {
                    row.call_sites
                        .iter()
                        .any(|c| self.unknown_site(c, sited.contains(c.id.as_str())))
                }) {
                    seeds.insert(id);
                }
            }
            // A checked run's writes end with it (committed, or rolled back on
            // an error). ENG-24: the closure d50's walk uses too.
            let callers = |x: &'a str| {
                rev.get(x)
                    .into_iter()
                    .flatten()
                    .filter(|&&(p, j)| !self.is_checked_run_edge(p, j))
                    .map(|&(p, _)| p)
            };
            // ENG-480: a routine that may return with a table marked inconsistent leaves a
            // checked run's error pending as a write does (measured, probe rows A and H).
            let mark_seeds: HashSet<&'a str> = self
                .by_stable
                .iter()
                .filter(|&(&id, &r)| {
                    let one = [r];
                    let rows = self.arm_rows.get(id).map_or(&one[..], Vec::as_slice);
                    rows.iter()
                        .any(|row| crate::engine::l5::pending_writes::mark_open_at(row, None, true))
                })
                .map(|(&id, _)| id)
                .collect();
            // Marks stay out of `may_write` (sol r2): a mark refuses the run before its target
            // starts, so it must not make the target's own errors escape ([`RunPoints::soft`]).
            let may_write = crate::engine::l5::pending_writes::reach_back(seeds, callers);
            let has_marks = self.by_stable.iter().any(|(&id, &r)| {
                let one = [r];
                let rows = self.arm_rows.get(id).map_or(&one[..], Vec::as_slice);
                rows.iter()
                    .any(|row| crate::engine::l5::pending_writes::has_mark_site(row))
            });
            // A mark ends with a checked run's transaction whatever trap the edge reports (sol r1
            // P2: `asserterror` takes the trap kind first), as the cone's reach pass cuts it.
            let mark_callers = |x: &'a str| {
                rev.get(x)
                    .into_iter()
                    .flatten()
                    .filter(|&&(p, j)| !self.is_run_edge(p, j))
                    .map(|&(p, _)| p)
            };
            let may_mark = crate::engine::l5::pending_writes::reach_back(mark_seeds, mark_callers);
            PendingWrites {
                write_sites,
                siteless_writers,
                may_write,
                may_mark,
                has_marks,
                rev,
            }
        }
    }

    /// B7 review: whether site `s` of `f` may leave a write pending when it
    /// has run: a write that is not known temporary, a call into code that
    /// may ([`PendingWrites::may_write`]), or a call no edge resolves.
    fn site_may_write(&self, f: &'a str, s: &str, w: &PendingWrites<'a>) -> bool {
        if w.write_sites.contains(s) {
            return true;
        }
        let mut has_edge = false;
        for (j, &(to, site, _, _)) in self.out.get(f).into_iter().flatten().enumerate() {
            if site.and_then(EdgeSite::guarded) != Some(s) {
                continue;
            }
            has_edge = true;
            let j = u32::try_from(j).expect("an edge position fits u32");
            if !self.is_checked_run_edge(f, j) && w.may_write.contains(to) {
                return true;
            }
        }
        self.row_at(f, s)
            .and_then(|r| r.call_sites.iter().find(|c| c.id == s))
            .is_some_and(|c| self.unknown_site(c, has_edge))
    }

    /// ENG-464 (the orchestrator's option 1): whether the try-refusal reader must read call
    /// site `s` as code that may write: a site the shared classification calls unknown code
    /// (the tree's `unknown_code.sites`), or an open-world interface call (an implementation
    /// outside the model may run, as behind System Application's `Rest Client`, whose
    /// `Http Client Handler` and `Http Authentication` a caller can set). Read on top of the
    /// reader's own typed-edge test, which stays as it was (ENG-471).
    fn refusal_unknown_site(&self, s: &str) -> bool {
        self.unknown_sites.contains(s) || self.open_world_sites.contains(s)
    }

    /// ENG-464: whether call site `c` is unknown code for the trap search: the UNION of the
    /// shared classification (the tree's `unknown_code.sites`, d50's) and this search's own
    /// test, a site with no typed edge (`has_typed_edge`) that is neither a platform method
    /// nor a checked run. The union never calls a site known that master called unknown (a
    /// `Maybe` method edge has no typed edge: unknown here, as on master; ENG-468).
    fn unknown_site(
        &self,
        c: &crate::program::body::features::PCallSite,
        has_typed_edge: bool,
    ) -> bool {
        self.unknown_sites.contains(c.id.as_str())
            || (!has_typed_edge
                && !self.builtin_sites.contains(c.id.as_str())
                && !crate::engine::l5::traps::is_checked_run(c, None))
    }

    /// B7 review: for out-edge `j` of `f`, whether a write `f` itself makes
    /// (or a callee of its earlier sites leaves) may be pending when the
    /// edge's site runs, and whether a `Commit()` on the way to the site
    /// ended the transaction `f` was entered in. The order is read off `f`'s
    /// control-flow tree by the pending-writes walk
    /// ([`crate::engine::l5::pending_writes::sites_before`]); an edge with no
    /// site (an event dispatch) counts every site of `f`.
    ///
    /// B7 review round 2 (B4 x B7): a `Commit()` of `f` ends the write only
    /// when `commits` is [`Commits::End`] and it runs normally on every
    /// route from `root` ([`CbGraph::commit_surely_runs`], the B4 rule).
    /// Microsoft Learn, "CommitBehavior attribute": under `Ignore` "this
    /// commit is ignored" (the write stays pending), under `Error` "this
    /// commit causes an error" (it commits nothing).
    ///
    /// ENG-22: keyed by the site (`None`: an edge with no site), so a
    /// checked run with no edge (a dynamic `Codeunit.Run(Id)`) is read too.
    #[allow(clippy::too_many_arguments)]
    fn local_pending(
        &self,
        root: &str,
        f: &'a str,
        site: Option<&'a str>,
        w: &PendingWrites<'a>,
        commits: Commits,
        marks: bool,
        memo: &mut HashMap<(&'a str, Option<&'a str>), (bool, bool)>,
    ) -> (bool, bool) {
        if let Some(&v) = memo.get(&(f, site)) {
            return v;
        }
        // Engine limits B2: a site is read in the row (`#if` arm) that holds
        // it; an edge with no site reads every row's whole body.
        let rows: Vec<&ModelRoutine> = match site {
            Some(s) => self.row_at(f, s).into_iter().collect(),
            None => self
                .arm_rows
                .get(f)
                .cloned()
                .unwrap_or_else(|| self.by_stable.get(f).copied().into_iter().collect()),
        };
        let v = if rows.is_empty() {
            (true, false)
        } else {
            let mut dirty = !marks && w.siteless_writers.contains(f);
            let mut committed = true;
            for row in rows {
                // B7 round 2: a `Commit()` of this row ends the write only
                // when it runs normally on every route from `root`.
                let commits_end = commits == Commits::End
                    && (!row.operation_sites.iter().any(|o| o.kind == "commit")
                        || self
                            .commit_graph
                            .as_ref()
                            .is_none_or(|g| g.commit_surely_runs(root, f)));
                let before = match site {
                    Some(s) => crate::engine::l5::pending_writes::sites_before_where(
                        row,
                        &[s],
                        false,
                        commits_end,
                    ),
                    None => crate::engine::l5::pending_writes::sites_before(row, &[], true),
                };
                // ENG-480 (sol r2): the mark pass reads marks only, the write pass writes only.
                let may = |x: &str| {
                    if marks {
                        self.site_may_mark(f, x, w)
                    } else {
                        self.site_may_write(f, x, w)
                    }
                };
                if marks {
                    // A mark of this row still open at the site (a clear of the same variable on
                    // the way ends it; a guarded commit does not, probe N), or a callee's mark
                    // that only a `Commit()` statement ends (sol r1 P1-1, rows H and N).
                    dirty |= match site {
                        Some(s) => {
                            crate::engine::l5::pending_writes::mark_open_at(
                                row,
                                Some(s),
                                commits_end,
                            ) || crate::engine::l5::pending_writes::mark_sites_before(
                                row,
                                &[s],
                                commits_end,
                            )
                            .iter()
                            .any(|x| may(x))
                        }
                        None => {
                            crate::engine::l5::pending_writes::has_mark_site(row)
                                || before.sites.iter().any(|x| may(x))
                        }
                    };
                } else {
                    dirty |= before.sites.iter().any(|x| may(x));
                }
                // ENG-22 review: the site itself ran in an earlier pass of a
                // loop that holds it, and what it left is pending now.
                dirty |= before.repeats
                    && site.is_some_and(|s| {
                        // A checked run's own writes end with it (review round
                        // 2: a dynamic run has no edge to say so).
                        !row.call_sites.iter().any(|c| c.id == s && c.checked_run) && may(s)
                    });
                committed &= before.committed;
            }
            (dirty, committed)
        };
        memo.insert((f, site), v);
        v
    }

    /// The guarded site of out-edge `j` of `f` (`None` for an event edge).
    fn edge_site(&self, f: &str, j: u32) -> Option<&'a str> {
        self.out[f][j as usize].1.and_then(EdgeSite::guarded)
    }

    /// ENG-22 review: whether out-edge `j` of `p`, an event-like edge (an
    /// event dispatch, a table event or an implicit trigger), is entered with
    /// a write pending that its own site leaves: another subscriber or
    /// trigger of the same site may write first (their order is not known to
    /// the engine), or (a table event or trigger) the record operation that
    /// fires it is itself a write. The second is conservative for `OnBefore…`
    /// events and `OnInsert`-style triggers, which run before the write.
    /// ENG-480: with `marks`, a sibling that may return with a table marked inconsistent.
    /// ENG-837: a page run's triggers are siblings of the page events raised at its site, both
    /// ways, in the page's own order ([`PageRunStep`]; two triggers of one run are not siblings
    /// yet: ENG-867). A codeunit's or a report's run shares its site with no event-like edge.
    fn event_entry_may_be_dirty(
        &self,
        p: &'a str,
        j: u32,
        w: &PendingWrites<'a>,
        marks: bool,
    ) -> bool {
        // ENG-691: a builtin's platform-event subscribers are siblings of one site too.
        let is_event = |kind: &str| {
            matches!(
                kind,
                "event-dispatch" | "table-event" | "implicit-trigger" | "platform-event"
            )
        };
        let run_trigger = |to: &str, kind: &str| {
            matches!(kind, "object-run-resolved" | "variable-typed-call")
                && self.by_stable.get(to).is_some_and(|r| r.kind == "trigger")
        };
        let out = &self.out[p];
        let (target, site, _, kind) = out[j as usize];
        let event = is_event(kind);
        if !(event || run_trigger(target, kind)) || site.is_none() {
            return false;
        }
        if event
            && !marks
            && let Some(EdgeSite::Guarded(op)) = site
            && w.write_sites.contains(op)
        {
            return true;
        }
        // What of the page run an edge is; empty for every other edge.
        let steps = |to: &'a str, kind: &str| -> Vec<PageRunStep<'a>> {
            if run_trigger(to, kind) {
                return self
                    .by_stable
                    .get(to)
                    .map(|r| PageRunStep::of_trigger(&r.object_id, &r.name, &self.extended_pages))
                    .into_iter()
                    .collect();
            }
            self.page_events(p, to, site)
                .iter()
                .filter_map(|id| PageRunStep::of_event(id))
                .collect()
        };
        let entered = steps(target, kind);
        let may = if marks { &w.may_mark } else { &w.may_write };
        // An event raised again enters its subscriber with what the last raise left (a page's own
        // repeated trigger: ENG-867).
        if may.contains(target) && entered.iter().any(PageRunStep::is_repeated_event) {
            return true;
        }
        out.iter().enumerate().any(|(k, &(to, s, _, kd))| {
            k != j as usize
                && s == site
                && (is_event(kd) || (event && run_trigger(to, kd)))
                && may.contains(to)
                && (entered.is_empty() || {
                    let first = steps(to, kd);
                    first.is_empty()
                        || first.iter().any(|a| {
                            // One subscriber of one event, raised once, does not precede itself.
                            entered
                                .iter()
                                .any(|b| (to != target || a != b) && a.may_precede(b))
                        })
                })
        })
    }

    /// ENG-837: the ids of the page events the page run at `site` of `from` raises and `to`
    /// takes; empty for any other edge.
    pub(crate) fn page_events(
        &self,
        from: &'a str,
        to: &'a str,
        site: Option<EdgeSite<'a>>,
    ) -> &[&'a str] {
        let Some(EdgeSite::Guarded(cs)) = site else {
            return &[];
        };
        self.page_events
            .get(&(from, to, cs))
            .map_or(&[], Vec::as_slice)
    }

    /// ENG-22: the checked runs in `f`'s rows as sites: every call site the
    /// resolver marked `checked_run` (with or without an edge), and the
    /// guarded site of every checked-run trap edge of `f`.
    fn checked_run_sites(&self, f: &'a str) -> Vec<Option<&'a str>> {
        let rows: Vec<&'a ModelRoutine> = self
            .arm_rows
            .get(f)
            .cloned()
            .unwrap_or_else(|| self.by_stable.get(f).copied().into_iter().collect());
        let mut sites: Vec<Option<&'a str>> = rows
            .iter()
            .flat_map(|r| r.call_sites.iter())
            .filter(|c| c.checked_run)
            .map(|c| Some(c.id.as_str()))
            .collect();
        for &(j, k) in self.traps.get(f).map_or(&[][..], Vec::as_slice) {
            if k == TrapKind::CheckedRun {
                let s = self.edge_site(f, j);
                if !sites.contains(&s) {
                    sites.push(s);
                }
            }
        }
        sites
    }

    /// B7 review (Microsoft Learn, "Codeunit.Run(Integer [, var Record])
    /// Method", Transaction semantics: "If you're already in a transaction
    /// you must commit first before calling Codeunit.Run"): the checked runs
    /// in `root`'s reach at which a write may be pending on some route from
    /// `root`, and whether a checked run at which none may is in reach.
    /// The root's own entry is taken as clean (the answer states that as an
    /// assumption). A routine is entered with a write pending when some
    /// caller in reach calls it, not through a checked run, with a write
    /// pending at that call: a write of its own before the call (or a callee
    /// of an earlier site that may leave one), or one it was entered with
    /// and no `Commit()` on the way ended (a least fixpoint over the reach,
    /// so recursion is followed). `None` for a root the model has no row
    /// for.
    ///
    /// Also returns whether some checked run counts as clean only because a
    /// `Commit()` before it ends the write ([`TrapScope::clean_by_commit`]):
    /// the search is run a second time with no commit ending anything.
    fn soft_checked_runs(&self, p: &RunPoints<'a>) -> SoftRuns<'a> {
        let edges: Vec<(&'a str, u32)> = p
            .all
            .iter()
            .flat_map(|&(f, _)| {
                self.traps
                    .get(f)
                    .into_iter()
                    .flatten()
                    .filter(|&&(_, k)| k == TrapKind::CheckedRun)
                    .map(move |&(j, _)| (f, j))
            })
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let point = |&(f, j): &(&'a str, u32)| (f, self.edge_site(f, j));
        let soft: HashSet<(&'a str, u32)> = edges
            .iter()
            .filter(|e| p.soft.contains(&point(e)))
            .copied()
            .collect();
        let clean = soft.len() < edges.len();
        let by_commit = edges.iter().any(|e| p.by_commit.contains(&point(e)));
        (soft, clean, by_commit)
    }

    /// ENG-22: the error a checked run raises itself at site `site` (a call
    /// site of `owner`, stable id), from `root`: whether a write may be
    /// pending there ([`RunPending`]). `points` is [`Self::run_points`] of
    /// `root`.
    pub(crate) fn run_pending(points: &RunPoints<'a>, owner: &'a str, site: &str) -> RunPending {
        let Some(&(f, s)) = points
            .all
            .iter()
            .find(|&&(f, s)| f == owner && s == Some(site))
        else {
            return RunPending::Unknown;
        };
        if points.soft.contains(&(f, s)) || points.marked_at.contains(&(f, s)) {
            RunPending::MayBePending
        } else {
            RunPending::Clean {
                by_commit: points.by_commit.contains(&(f, s)),
            }
        }
    }

    /// ENG-22: the run's own error, ruled from `root` (`points`: its
    /// [`Self::run_points`]): `site` is the run's call site. `None` when the
    /// site has no known owner (not ruled). A run no write may be pending at
    /// does not raise it: [`TrapVerdict::Caught`] by its
    /// [`TrapKind::RunCheck`], with `Some(by_commit)` for the assumptions the
    /// ruling rests on; otherwise [`TrapVerdict::UnlessWritePending`].
    pub(crate) fn run_error_verdict(
        &self,
        points: Option<&RunPoints<'a>>,
        site: &str,
    ) -> Option<(TrapVerdict, Option<bool>)> {
        let owner = self.op_owner(site)?;
        let anchor = self
            .row_at(owner, site)
            .and_then(|r| r.call_sites.iter().find(|c| c.id == site))
            .map(|c| &c.source_anchor);
        let at = TrapAt {
            kind: TrapKind::RunCheck,
            routine: owner.to_string(),
            file: anchor.map(|a| a.source_unit_id.to_string()),
            line: anchor.map(|a| a.start_line),
        };
        let pending = points.map_or(RunPending::Unknown, |p| Self::run_pending(p, owner, site));
        Some(match pending {
            RunPending::Clean { by_commit } => (TrapVerdict::Caught(at), Some(by_commit)),
            RunPending::MayBePending | RunPending::Unknown => {
                (TrapVerdict::UnlessWritePending(at), None)
            }
        })
    }

    /// B7 review + ENG-22: the checked runs in `root`'s reach as (caller,
    /// site) points, those at which a write may be pending on some route
    /// from `root` ([`Self::soft_checked_runs`]'s rule), and those clean
    /// only because a `Commit()` before them ends the write. `None` for a
    /// root the model has no row for.
    pub(crate) fn run_points(&self, root: &str) -> Option<RunPoints<'a>> {
        let plain = self.open_reach(root, &|_, _, _| false)?;
        let checked: Vec<(&'a str, Option<&'a str>)> = plain
            .parent
            .keys()
            .flat_map(|&f| self.checked_run_sites(f).into_iter().map(move |s| (f, s)))
            .collect();
        let mut points = RunPoints {
            all: checked.iter().copied().collect(),
            soft: HashSet::new(),
            by_commit: HashSet::new(),
            marked_at: HashSet::new(),
        };
        if checked.is_empty() {
            return Some(points);
        }
        let w = self
            .pending
            .as_ref()
            .expect("the write facts are built whenever a checked run exists");
        let none: &[(&'a str, u32)] = &[];
        // The routines in reach that reach a checked run's caller.
        let mut anc: HashSet<&'a str> = checked.iter().map(|&(f, _)| f).collect();
        let mut q: VecDeque<&'a str> = anc.iter().copied().collect();
        while let Some(x) = q.pop_front() {
            for &(p, _) in w.rev.get(x).map_or(none, Vec::as_slice) {
                if plain.parent.contains_key(p) && anc.insert(p) {
                    q.push_back(p);
                }
            }
        }
        // The soft runs under one reading of `Commit()`, and whether some
        // commit ended a write on the way to a site.
        // ENG-480 (sol r2): with `marks`, a table marked inconsistent instead of a write.
        let soft_under = |commits: Commits, marks: bool| {
            let mut memo: HashMap<(&'a str, Option<&'a str>), (bool, bool)> = HashMap::new();
            let mut pending_at = |p: &'a str, s: Option<&'a str>, dirty: &HashSet<&'a str>| {
                let (local, committed) =
                    self.local_pending(root, p, s, w, commits, marks, &mut memo);
                local || (dirty.contains(p) && !committed)
            };
            // Entered with a write pending (least fixpoint).
            let mut dirty: HashSet<&'a str> = HashSet::new();
            loop {
                let mut changed = false;
                for &x in &anc {
                    if dirty.contains(x) {
                        continue;
                    }
                    let entered_dirty =
                        w.rev
                            .get(x)
                            .map_or(none, Vec::as_slice)
                            .iter()
                            .any(|&(p, j)| {
                                // A mark ends with a checked run under `asserterror` too.
                                let run = if marks {
                                    self.is_run_edge(p, j)
                                } else {
                                    self.is_checked_run_edge(p, j)
                                };
                                anc.contains(p)
                                    && !run
                                    && (pending_at(p, self.edge_site(p, j), &dirty)
                                        || self.event_entry_may_be_dirty(p, j, w, marks))
                            });
                    if entered_dirty {
                        dirty.insert(x);
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            let soft: HashSet<(&'a str, Option<&'a str>)> = checked
                .iter()
                .copied()
                .filter(|&(f, s)| pending_at(f, s, &dirty))
                .collect();
            let cleared = memo.values().any(|&(_, committed)| committed);
            (soft, cleared)
        };
        let (soft, cleared) = soft_under(Commits::End, false);
        // A run clean only because a commit ended the write: with no
        // commit ending anything, it is soft.
        if soft.len() < checked.len() && cleared {
            let never = soft_under(Commits::Never, false).0;
            points.by_commit = never.difference(&soft).copied().collect();
        }
        if w.has_marks {
            points.marked_at = soft_under(Commits::End, true).0;
        }
        points.soft = soft;
        Some(points)
    }

    /// L30: whether a routine that collects errors is in `tree`'s reach.
    pub(crate) fn collectors_reached(&self, tree: &LiveTree<'a>) -> bool {
        self.collectors
            .iter()
            .any(|c| !tree.states_of(c).is_empty())
    }

    /// L30: the routines that collect errors on the route from `root`
    /// through `steps` (the root first), each once, in route order, as
    /// `Name (file:line)` (1-based).
    pub(crate) fn collectors_on(&self, root: &str, steps: &[Step<'a>]) -> Vec<String> {
        let mut seen: Vec<&str> = Vec::new();
        let on = std::iter::once(root).chain(steps.iter().map(|s| s.to));
        for r in on {
            if self.collectors.contains(r) && !seen.contains(&r) {
                seen.push(r);
            }
        }
        seen.into_iter()
            .map(|r| match self.by_stable.get(r) {
                Some(m) => format!(
                    "{} ({}:{})",
                    m.name,
                    m.source_anchor.source_unit_id,
                    crate::engine::line_base::shown(m.source_anchor.start_line)
                ),
                None => r.to_string(),
            })
            .collect()
    }

    /// B7/L23: the first edge of `steps` that is a trap `untrap` stops
    /// under `scope`.
    fn first_trap(
        &self,
        steps: &[Step<'a>],
        untrap: Untrap,
        scope: &TrapScope<'a>,
    ) -> Option<TrapAt> {
        for s in steps {
            let (Some(list), Some(out)) = (self.traps.get(s.from), self.out.get(s.from)) else {
                continue;
            };
            for &(j, k) in list {
                let (to, site, _, kind) = out[j as usize];
                if scope.stops(untrap, s.from, j, k)
                    && to == s.to
                    && site == s.site
                    && kind == s.kind
                {
                    return Some(self.trap_at(s, k));
                }
            }
        }
        None
    }

    /// The place of trap `k` on step `s`: its call site or operation in the
    /// caller, or (an event) the publisher.
    fn trap_at(&self, s: &Step<'a>, k: TrapKind) -> TrapAt {
        // Engine limits B2: the caller row (`#if` arm) that holds the site.
        let r = match s.site {
            Some(EdgeSite::Guarded(id)) => self.row_at(s.from, id),
            _ => self.by_stable.get(s.from).copied(),
        };
        let anchor = match s.site {
            Some(EdgeSite::Guarded(id)) => r.and_then(|r| {
                r.call_sites
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| &c.source_anchor)
                    .or_else(|| {
                        r.operation_sites
                            .iter()
                            .find(|o| o.id == id)
                            .map(|o| &o.source_anchor)
                    })
            }),
            _ => r.map(|r| &r.source_anchor),
        };
        TrapAt {
            kind: k,
            routine: s.from.to_string(),
            file: anchor.map(|a| a.source_unit_id.to_string()),
            line: anchor.map(|a| a.start_line),
        }
    }

    /// B7/L23: the routines `root` reaches over the snapshot's edges with
    /// guards IGNORED and without crossing a trap edge `stop` names (caller,
    /// position, kind), each with the edge it was first reached by. Guards
    /// ignored, it reaches at least every routine any guarded search that
    /// crosses no such trap reaches, so a routine it does not reach is
    /// reached only through a trap: the ruling "caught" is sound under any
    /// literal arguments and any keep verdict. (A guarded search here cost
    /// prove about x1.25 CPU on CDO; this one is a plain walk over the
    /// edges.) `None` for a root the model has no row for.
    fn open_reach(
        &self,
        root: &str,
        stop: &dyn Fn(&str, u32, TrapKind) -> bool,
    ) -> Option<OpenReach<'a>> {
        let (&root, _) = self.by_stable.get_key_value(root)?;
        Some(self.open_reach_from(vec![root], stop))
    }

    /// [`Self::open_reach`] from several roots at once.
    fn open_reach_from(
        &self,
        roots: Vec<&'a str>,
        stop: &dyn Fn(&str, u32, TrapKind) -> bool,
    ) -> OpenReach<'a> {
        let mut parent: HashMap<&'a str, Option<(&'a str, u32)>> =
            roots.iter().map(|&r| (r, None)).collect();
        let mut q = VecDeque::from(roots);
        while let Some(f) = q.pop_front() {
            let traps = self.traps.get(f).map_or(&[][..], Vec::as_slice);
            for (j, &(to, _, _, _)) in self.out.get(f).into_iter().flatten().enumerate() {
                if traps.iter().any(|&(t, k)| t as usize == j && stop(f, t, k)) {
                    continue;
                }
                if let std::collections::hash_map::Entry::Vacant(v) = parent.entry(to) {
                    v.insert(Some((
                        f,
                        u32::try_from(j).expect("an edge position fits u32"),
                    )));
                    q.push_back(to);
                }
            }
        }
        OpenReach { parent }
    }

    /// The edges [`Self::open_reach`] first reached `to` by, from its root.
    fn open_steps(&self, r: &OpenReach<'a>, to: &'a str) -> Vec<Step<'a>> {
        let mut steps = Vec::new();
        let mut cur = to;
        while let Some(Some((from, j))) = r.parent.get(cur) {
            let (t, site, _, kind) = self.out[from][*j as usize];
            steps.push(Step {
                from,
                to: t,
                site,
                kind,
            });
            cur = from;
        }
        steps.reverse();
        steps
    }

    /// B7/L23: how the traps decide an error site `ops` (its operation and
    /// call-site ids) from the root of `full` (the ordinary search), under
    /// the root's `scope` ([`Self::trap_scope`]). The site is caught when no
    /// routine owning one of `ops` is in the walk that crosses no definite
    /// trap. Every op must have a known owner, or nothing is ruled (a row
    /// may sit where the walks cannot see). `None`: the site has no live
    /// route in `full` (nothing to rule), an owner is unknown, or no route
    /// crosses a trap the ruling can name. A site whose only trap-free route
    /// the literal arguments rule out stays escaping (the walks ignore
    /// guards). `group`: the site stands for every error beyond it.
    pub(crate) fn trap_verdict(
        &self,
        full: &LiveTree<'a>,
        scope: &TrapScope<'a>,
        ops: &[String],
        group: bool,
    ) -> Option<TrapVerdict> {
        let (steps, _) = self.tree_witness(full, ops)?;
        let owners: Vec<&'a str> = ops
            .iter()
            .map(|o| self.op_owner.get(o.as_str()).copied())
            .collect::<Option<_>>()?;
        if owners.is_empty() {
            return None;
        }
        let definite = &scope.definite;
        let Some(&open) = owners.iter().find(|o| definite.parent.contains_key(*o)) else {
            let at = self.first_trap(&steps, Untrap::Definite, scope)?;
            return Some(match self.collector_of(scope, ops, &owners, group) {
                Some(by) => TrapVerdict::Collected { at, by },
                None => TrapVerdict::Caught(at),
            });
        };
        if let Some(all) = &scope.all
            && owners.iter().all(|o| !all.parent.contains_key(o))
        {
            return self
                .first_trap(&self.open_steps(definite, open), Untrap::All, scope)
                .map(TrapVerdict::UnlessWritePending);
        }
        self.first_trap(&steps, Untrap::Definite, scope)
            .map(TrapVerdict::SomeRoutes)
    }

    /// ENG-1134: who may collect the error of `ops` above `root`, whose trap `at` catches it on every
    /// route. `None` where the error is surely plain.
    pub(crate) fn collected_above(
        &self,
        root: &str,
        at: &TrapAt,
        ops: &[String],
        group: bool,
    ) -> Option<crate::engine::l5::traps::CollectedAbove> {
        use crate::engine::l5::traps::CollectedAbove;
        // The platform's own errors: not raised.
        if matches!(at.kind, TrapKind::RunCheck | TrapKind::TryRefusal) {
            return None;
        }
        let may = group
            || ops.iter().any(|op| {
                (self.op_owner(op).and_then(|o| self.row_at(o, op)))
                    .is_none_or(|r| crate::engine::l5::callers_context::site_may_collect(r, op))
            });
        may.then(|| match self.below_collectors().get(root) {
            Some(by) => CollectedAbove::Loaded(by.to_string()),
            None => CollectedAbove::NotFound,
        })
    }

    fn below_collectors(&self) -> &HashMap<Box<str>, Arc<str>> {
        self.below_collectors.get_or_init(|| {
            let mut collectors: Vec<&'a str> = self.collectors.iter().copied().collect();
            collectors.sort_unstable();
            let names: HashMap<&str, Arc<str>> = (collectors.iter())
                .map(|&c| (c, self.collectors_on(c, &[]).concat().into()))
                .collect();
            let below = self.collected_reach(collectors);
            (below.parent.keys())
                .filter_map(|&to| {
                    let steps = self.open_steps(&below, to);
                    let by = &names[steps.first()?.from];
                    let by = match self.page_run_on(&steps) {
                        Some(run) => format!("{by}{run}").into(),
                        None => by.clone(),
                    };
                    Some((to.into(), by))
                })
                .collect()
        })
    }

    /// The routines whose collectible errors `collectors` may get. A page opened with `Page.Run` counts
    /// too: whether it opens while the procedure still runs, behind a dialog say, was not measured.
    fn collected_reach(&self, collectors: Vec<&'a str>) -> OpenReach<'a> {
        self.open_reach_from(collectors, &|_, _, _| false)
    }

    /// What a collector's name needs beside it where `steps`, from it, pass a `Page.Run`.
    fn page_run_on(&self, steps: &[Step<'a>]) -> Option<String> {
        use crate::engine::l5::ui_call::{WindowCall, window_call};
        steps.iter().rev().find_map(|s| {
            if !matches!(
                s.kind,
                "object-run-resolved" | "variable-typed-call" | "platform-event"
            ) {
                return None;
            }
            let site = s.site.and_then(EdgeSite::guarded)?;
            let r = self.row_at(s.from, site)?;
            let c = r.call_sites.iter().find(|c| c.id == site)?;
            (window_call(c, r)? == WindowCall::PageRun).then(|| {
                format!(
                    " (if the page that {}({}) at {}:{} opens runs before it ends, which was not measured)",
                    c.callee_text,
                    c.argument_texts.join(", "),
                    r.source_anchor.source_unit_id,
                    crate::engine::line_base::shown(c.source_anchor.start_line)
                )
            })
        })
    }

    /// ENG-1134: the collecting procedure that may have the error of `ops` in its list although a
    /// trap catches it ([`TrapVerdict::Collected`]), as [`Self::collectors_on`] names it.
    fn collector_of(
        &self,
        scope: &TrapScope<'a>,
        ops: &[String],
        owners: &[&'a str],
        group: bool,
    ) -> Option<String> {
        let below = scope.collected.as_ref()?;
        let (_, &owner) = ops.iter().zip(owners).find(|(op, owner)| {
            below.parent.contains_key(*owner)
                && (group
                    || (self.row_at(owner, op)).is_none_or(|r| {
                        crate::engine::l5::callers_context::site_may_collect(r, op)
                    }))
        })?;
        let steps = self.open_steps(below, owner);
        let by = self
            .collectors_on(steps.first().map_or(owner, |s| s.from), &[])
            .pop()?;
        Some(by + &self.page_run_on(&steps).unwrap_or_default())
    }

    /// Whether the fact `r` can run in a state of `tree` (one with no site: whether its routine
    /// has a state), under the publisher keeps `keep`.
    fn record_live(
        &self,
        tree: &Visited<'a>,
        r: &crate::engine::l5::terminal_facts::TerminalRecord<'a>,
        keep: &Keeps,
    ) -> bool {
        let site = r.terminal.id();
        tree.states_of(r.owner).iter().any(|&i| {
            site.is_empty() || !self.dead_at_m(r.owner, site, &tree.order[i as usize].1, keep)
        })
    }

    /// [`OpsRun`] of the root whose search is `tree`. `open`, where a configured dispatch is
    /// reached: its searches over every edge (this walk) and over code's alone.
    pub(crate) fn ops_run(
        &self,
        tree: &LiveTree<'a>,
        open: Option<&[OpenTree<'_, 'a>; 2]>,
    ) -> OpsRun {
        let assumed = || {
            let kept = |(r, b): &State<'a>| !self.keeps_at(r, b).is_empty();
            tree.order.iter().any(kept)
        };
        let open = match open.filter(|_| assumed()) {
            None => None,
            Some([every, code]) => {
                let (Some(all), Some(alone)) = (every.get(), code.get()) else {
                    return OpsRun::default();
                };
                let all = every.reach.routines_run(all, NONE);
                Some(Arc::new([all, code.reach.routines_run(alone, NONE)]))
            }
        };
        OpsRun {
            run: Some(Arc::new(self.routines_run(tree, ALL))),
            open,
            writes: None,
        }
    }

    /// ENG-1104: [`WritesRun`] of `root` on this walk, from the lossless records: an effect row joins
    /// several writes and keeps one's state. Assumes nothing of subscribers that are not loaded. A
    /// write `pd` gives no state at `root` lost its record on the way. `None`: the search hit the cap.
    pub(crate) fn writes_run(
        &self,
        root: &str,
        pd: &crate::engine::l5::snapshot::PdArena,
    ) -> Option<WritesRun> {
        use crate::engine::l4::effect_lattice::TempStateKind;
        use crate::engine::l5::terminal_facts::TerminalTemp;
        let run = self.routines_run(&self.open_world_tree(root)?, NONE);
        let mut at_root: HashMap<usize, Vec<&TempStateKind>> = HashMap::new();
        for &i in pd.by_routine.get(root).into_iter().flatten() {
            let s = &pd.states[i];
            at_root
                .entry(s.producer_fact)
                .or_default()
                .push(&s.temp_state);
        }
        let mut out = WritesRun::new();
        for r in self.terminals.records() {
            let write = matches!(r.effect_type, "DB_INSERT" | "DB_MODIFY" | "DB_DELETE");
            let Some(table) = r.resource.filter(|_| write) else {
                continue;
            };
            if r.temp == TerminalTemp::Known(true) || run.rules_out(r.owner, r.terminal.id()) {
                continue;
            }
            let states = match r.temp {
                TerminalTemp::ParameterDependent(_) => at_root.get(&r.fact),
                _ => None,
            };
            let records = out.entry(table.to_string()).or_default();
            match states {
                None => {
                    records.insert((r.effect_type, None));
                }
                Some(states) => records.extend(states.iter().filter_map(|s| match s {
                    TempStateKind::Known(true) => None,
                    TempStateKind::ParameterDependent(i) => Some((r.effect_type, Some(*i))),
                    _ => Some((r.effect_type, None)),
                })),
            }
        }
        Some(out)
    }

    /// The operations that no state of `tree` runs, under the publisher keeps `keep`. All run
    /// behind a call this walk does not follow and the rows do.
    fn routines_run(&self, tree: &Visited<'a>, keep: &Keeps) -> RoutinesRun {
        use crate::program::model::workspace::field_ref_op_call_site;
        use temp::Rows;
        let mut todo: Vec<&str> = Vec::new();
        for routine in tree.routines() {
            todo.extend(self.rows_only.get(routine).into_iter().flatten());
        }
        let mut open: FxHashSet<&str> = FxHashSet::default();
        while let Some(routine) = todo.pop() {
            if open.insert(routine) {
                todo.extend(self.rows_only.get(routine).into_iter().flatten());
                todo.extend(self.out.get(routine).into_iter().flatten().map(|e| e.0));
            }
        }
        let mut run = RoutinesRun {
            known: Arc::clone(self.base.known.get_or_init(|| {
                let routines = self.base.by_stable.keys();
                Arc::new(routines.map(|r| RoutinesRun::key(r)).collect())
            })),
            reached: open.iter().map(|r| RoutinesRun::key(r)).collect(),
            dead: BTreeSet::new(),
        };
        for routine in tree.routines().filter(|r| !open.contains(r)) {
            run.reached.insert(RoutinesRun::key(routine));
            let states = tree.states_of(routine);
            let rows = self.base.rows(routine).iter();
            for op in rows.flat_map(|r| r.effect_operations()) {
                let site = field_ref_op_call_site(&op.id).unwrap_or(&op.id);
                let state = |i: u32| &tree.order[i as usize].1;
                let live = |&i: &u32| !self.dead_at_m(routine, site, state(i), keep);
                if !states.iter().any(live) {
                    run.dead.insert(op.id.clone());
                }
            }
        }
        run
    }

    /// The guarded search from `root` that does not assume the loaded subscribers are all (r3
    /// E2). `None`: it hit the cap.
    fn open_world_tree(&self, root: &str) -> Option<Visited<'a>> {
        let (&root, _) = self.by_stable.get_key_value(root)?;
        let start = (root, Bindings::default());
        let tree = self.tree_recording_m(start, STATE_CAP, &|| false, None, NONE, None);
        tree.ok().map(|t| t.visited)
    }

    /// ENG-762: the sites, each `(owner, site)` (`""` when the fact has none), whose fact this
    /// walk from `root` may run if a subscriber that is not loaded changes a value;
    /// `only_assumed`: less those it runs anyway. `None`: a search hit the cap.
    pub(crate) fn open_world_sites(
        &self,
        root: &str,
        only_assumed: bool,
    ) -> Option<HashSet<(&'a str, &'a str)>> {
        let open = self.open_world_tree(root)?;
        let known = match only_assumed {
            true => Some(self.live_tree_of(root)?),
            false => None,
        };
        Some(self.sites_open(&open, known.as_ref()))
    }

    /// [`Self::open_world_sites`] of the root whose search without the assumption is `open`, less
    /// those that its search with it, `known`, runs.
    fn sites_open(
        &self,
        open: &Visited<'a>,
        known: Option<&LiveTree<'a>>,
    ) -> HashSet<(&'a str, &'a str)> {
        let sites = |tree: &Visited<'a>, keep: &Keeps| -> HashSet<(&'a str, &'a str)> {
            let records = self.terminals.records().iter();
            records
                .filter(|r| self.record_live(tree, r, keep))
                .map(|r| (r.owner, r.terminal.id()))
                .collect()
        };
        let mut out = sites(open, NONE);
        if let Some(known) = known {
            let known = sites(known, ALL);
            out.retain(|s| !known.contains(s));
        }
        out
    }

    /// The tables read on a live state of `tree` (`""`: one not resolved), but on records known
    /// to be temporary, for `arm_places::unlisted`.
    #[cfg(test)]
    pub(crate) fn reads_run(
        &self,
        tree: &LiveTree<'a>,
        facts: &'a [crate::engine::l5::snapshot::SnapshotCapabilityFact],
    ) -> Vec<(&'static str, String)> {
        use crate::engine::l5::terminal_facts::{TerminalFacts, TerminalTemp};
        TerminalFacts::reads(facts)
            .iter()
            .filter(|r| r.temp != TerminalTemp::Known(true) && self.record_live(tree, r, ALL))
            .map(|r| (r.effect_type, r.resource.unwrap_or("").to_string()))
            .collect()
    }

    /// ENG-762: every direct fact live from `root` on this walk (over every edge, with its
    /// search `tree`), in fact order, with whether the walk `code` (code edges only, its search
    /// `code_tree`) runs it too. A fact `code` rules out only under the loaded-subscribers
    /// assumption (its search without it: `code_open`) is [`CodeReach::Assumed`]. `None` when a
    /// search hit the cap.
    pub(crate) fn places_beyond(
        &self,
        tree: &LiveTree<'a>,
        code: &Self,
        code_tree: &LiveTree<'a>,
        code_open: &OpenTree<'_, 'a>,
    ) -> Option<
        Vec<(
            crate::engine::l5::terminal_facts::TerminalRecord<'a>,
            CodeReach,
        )>,
    > {
        // The arm bodies' own facts are no record of the code walk; both lists are in fact order.
        let in_code = |fact: usize| {
            code.terminals
                .records()
                .binary_search_by_key(&fact, |r| r.fact)
                .is_ok()
        };
        let mut out: Vec<_> = self
            .terminals
            .records()
            .iter()
            .filter(|r| self.record_live(tree, r, ALL))
            .map(|r| {
                let live = in_code(r.fact) && code.record_live(code_tree, r, ALL);
                let reach = if live { CodeReach::Live } else { CodeReach::No };
                (r.clone(), reach)
            })
            .collect();
        if out.iter().any(|(_, c)| *c == CodeReach::No) {
            let strict = code_open.get()?;
            for (r, c) in &mut out {
                if *c == CodeReach::No && in_code(r.fact) && code.record_live(strict, r, NONE) {
                    *c = CodeReach::Assumed;
                }
            }
        }
        Some(out)
    }

    /// ENG-1026: the edges between the routines `tree` reaches, guards ignored, by their target; with
    /// the calls only the rows follow, which hand over nothing known.
    pub(crate) fn entering(&self, tree: &LiveTree<'a>) -> temp::Entering<'a> {
        let mut entering = temp::Entering::default();
        for from in tree.routines() {
            let unfollowed = self.rows_only.get(from).into_iter().flatten();
            let edges = self.out.get(from).into_iter().flatten().copied();
            for e in edges.chain(unfollowed.map(|&to| (to, None, false, ""))) {
                entering.entry(e.0).or_default().push((from, e));
            }
        }
        entering
    }

    /// [`temp::only_temporary`].
    pub(crate) fn only_temporary(
        &self,
        entering: &temp::Entering<'a>,
        root: &str,
        owner: &'a str,
        parameter: u32,
    ) -> bool {
        temp::only_temporary(&*self.base, entering, root, owner, parameter)
    }

    /// Whether `tree` has a state of `routine` (stable id): the guarded
    /// search reaches it under some bindings (agent-tasks E1: a fact with no
    /// site of its own is in the root's reach exactly then).
    pub(crate) fn reaches(&self, tree: &LiveTree<'a>, routine: &str) -> bool {
        !tree.states_of(routine).is_empty()
    }

    /// Whether `root` itself owns operation `op` and it can run at the
    /// root's start state (no known values): a zero-hop witness.
    pub(crate) fn live_in_root(&self, root: &str, op: &str) -> bool {
        self.op_owner.get(op).is_some_and(|o| *o == root)
            && !self.dead_at(root, op, &Bindings::default())
    }

    /// The ids of the routine owning operation `op` (stable id), if known.
    pub(crate) fn op_owner(&self, op: &str) -> Option<&'a str> {
        self.op_owner.get(op).copied()
    }

    /// ENG-165: routine `from`'s out-edges over the snapshot's own graph, each
    /// as (callee, the site it leaves from, the edge kind, the trap it is by
    /// [`crate::engine::l5::traps`]'s one rule, if any).
    pub(crate) fn out_edges(
        &self,
        from: &str,
    ) -> Vec<(&'a str, Option<EdgeSite<'a>>, &'a str, Option<TrapKind>)> {
        let traps = self.traps.get(from);
        self.out.get(from).map_or_else(Vec::new, |outs| {
            outs.iter()
                .enumerate()
                .map(|(j, &(to, site, _, kind))| {
                    let trap = traps
                        .and_then(|t| t.iter().find(|(p, _)| *p as usize == j).map(|(_, k)| *k));
                    (to, site, kind, trap)
                })
                .collect()
        })
    }

    /// The model routine of stable id `stable`.
    pub(crate) fn routine(&self, stable: &str) -> Option<&'a ModelRoutine> {
        self.by_stable.get(stable).copied()
    }

    /// The row of routine `stable` that holds the site `site` (a call site,
    /// its operation id, an operation or a record operation): for a routine
    /// declared in two `#if` arms, the arm whose site it is (engine limits B2,
    /// per-arm ids); otherwise [`Self::routine`].
    pub(crate) fn row_at(&self, stable: &str, site: &str) -> Option<&'a ModelRoutine> {
        self.site_rows
            .get(site)
            .filter(|r| r.stable_routine_id == stable)
            .copied()
            .or_else(|| self.routine(stable))
    }

    /// Whether the edge `from → to` leaving at `site` is one of `crossing`'s
    /// typed edges (design §3.3): matched by source, target AND site
    /// identity, never by the site id alone; an event edge by its event id.
    fn on_crossing(c: &Crossing, from: &str, to: &str, site: Option<EdgeSite<'_>>) -> bool {
        c.edges.iter().any(|e| {
            e.from == from
                && e.to == to
                && match (site, &e.site) {
                    (
                        Some(EdgeSite::Guarded(s)),
                        CrossingSite::Callsite(x) | CrossingSite::Operation(x),
                    ) => s == x,
                    (Some(EdgeSite::Event(s)), CrossingSite::Event(x)) => s == x,
                    _ => false,
                }
        })
    }

    /// MCP output wave 2, W2-0b (design §3.4.3; G1): one witness from the
    /// root to a live operation of `ops` that TRAVERSES `crossing`.
    ///
    /// Two phases. The prefix is `root_tree` (the root's guarded search):
    /// every `(caller state, callee bindings)` at which one of the crossing's
    /// typed edges is taken is an entry, so the bindings the prefix
    /// established survive. The suffix is one guarded search per distinct
    /// entry `(target, bindings)`, from [`SuffixCache`]: it depends on
    /// nothing else, so prefix + suffix is a witness, and the shortest total
    /// wins (ties: the first entry in the root tree's visit order). When no
    /// entry reaches an operation and some suffix search stopped early, the
    /// root tree's own path is the fallback, CHECKED for crossing membership
    /// (an ordinary witness when it does traverse the crossing).
    pub(crate) fn group_witness(
        &self,
        root_tree: &LiveTree<'a>,
        crossing: &Crossing,
        entries: &CrossingEntries<'a>,
        ops: &[String],
        cache: &SuffixCache<'a>,
        cancel: &dyn Fn() -> bool,
    ) -> GroupWitness<'a> {
        // Suffix phase.
        let mut best: Option<(usize, Vec<Step<'a>>, usize, String)> = None;
        let mut stopped: Option<Stop> = None;
        for (caller, step, nb) in &entries.0 {
            let prefix = root_tree.steps_to(caller);
            if best.as_ref().is_some_and(|b| prefix.len() + 1 >= b.0) {
                continue;
            }
            let tree = match cache.get(self, (step.to, nb.clone()), cancel) {
                Ok(t) => t,
                Err(s) => {
                    stopped = stopped.or(Some(s));
                    continue;
                }
            };
            if let Some((state, op)) = self.first_live_owner(&tree, ops) {
                let suffix = tree.steps_to(state);
                let total = prefix.len() + 1 + suffix.len();
                if best.as_ref().is_none_or(|b| total < b.0) {
                    let entry = prefix.len();
                    let mut steps = prefix;
                    steps.push(*step);
                    steps.extend(suffix);
                    best = Some((total, steps, entry, op.to_string()));
                }
            }
        }
        if let Some((_, steps, entry, terminal)) = best {
            return GroupWitness::Through {
                steps,
                entry,
                terminal,
            };
        }
        let Some(stop) = stopped else {
            return GroupWitness::Unavailable(None);
        };
        // A suffix stopped early: the root tree's own path, checked.
        let Some((state, op)) = self.first_live_owner(root_tree, ops) else {
            return GroupWitness::Unavailable(Some(stop));
        };
        let steps = root_tree.steps_to(state);
        let terminal = op.to_string();
        match steps
            .iter()
            .position(|s| Self::on_crossing(crossing, s.from, s.to, s.site))
        {
            Some(entry) => GroupWitness::Through {
                steps,
                entry,
                terminal,
            },
            None => GroupWitness::Outside {
                steps,
                terminal,
                reason: stop,
            },
        }
    }

    /// The prefix phase (design §3.4.3 item 1): every `(caller state, edge,
    /// callee bindings)` at which one of `crossing`'s typed edges is taken in
    /// `root_tree`, distinct by callee state, in root-tree visit order (so
    /// the first entry of a callee state has its shortest prefix). ALL
    /// entries are kept: the shortest prefix need not witness every resource.
    pub(crate) fn crossing_entries(
        &self,
        root_tree: &LiveTree<'a>,
        crossing: &Crossing,
    ) -> CrossingEntries<'a> {
        let mut entries: Vec<(State<'a>, Step<'a>, Bindings)> = Vec::new();
        let mut seen: HashSet<State<'a>> = HashSet::new();
        // Only the states of the crossing edges' source routines, in visit
        // order.
        let mut at: Vec<u32> = crossing
            .edges
            .iter()
            .map(|e| e.from.as_str())
            .collect::<HashSet<&str>>()
            .into_iter()
            .flat_map(|f| root_tree.states_of(f).iter().copied())
            .collect();
        at.sort_unstable();
        for (f, b) in at.iter().map(|&i| &root_tree.order[i as usize]) {
            for &(to, edge_site, _, kind) in self.out.get(f).into_iter().flatten() {
                if !Self::on_crossing(crossing, f, to, edge_site) {
                    continue;
                }
                let site = edge_site.and_then(EdgeSite::guarded);
                if let Some(s) = site
                    && self.edge_dead(f, s, to, kind, b, ALL)
                {
                    continue;
                }
                let nb = self.entered(f, to, site, kind, b, ALL);
                if seen.insert((to, nb.clone())) {
                    let step = Step {
                        from: f,
                        to,
                        site: edge_site,
                        kind,
                    };
                    entries.push(((f, b.clone()), step, nb));
                }
            }
        }
        CrossingEntries(entries)
    }

    /// The routines `from` reaches over this search's edges with guards
    /// ignored.
    fn plain_reach(&self, from: &'a str) -> HashSet<&'a str> {
        let mut seen: HashSet<&'a str> = HashSet::from([from]);
        let mut q = VecDeque::from([from]);
        while let Some(f) = q.pop_front() {
            for &(to, _, _, _) in self.out.get(f).into_iter().flatten() {
                if seen.insert(to) {
                    q.push_back(to);
                }
            }
        }
        seen
    }

    /// W2-0c: the operations that could write `resource` as an effect of
    /// type `effect_type` in a group of class `kt` (known temporary or not):
    /// EVERY direct fact of that kind (the terminal records), not only the
    /// group's representatives, whose class can be the group's — a producer
    /// (parameter-dependent) record could be either at a caller, so it is
    /// always a candidate. `None` when a candidate names no operation (it
    /// cannot be judged).
    pub(crate) fn candidate_ops(
        &self,
        effect_type: &str,
        resource: &str,
        kt: bool,
        representatives: &[String],
    ) -> Option<Vec<String>> {
        use crate::engine::l5::terminal_facts::{TerminalSite, TerminalTemp};
        let mut out: Vec<String> = representatives.to_vec();
        for r in self.terminals.of_kind((effect_type, Some(resource))) {
            let class_fits = match r.temp {
                TerminalTemp::ParameterDependent(_) => true,
                TerminalTemp::Known(true) => kt,
                _ => !kt,
            };
            if !class_fits {
                continue;
            }
            match r.terminal {
                TerminalSite::None => return None,
                t => out.push(t.id().to_string()),
            }
        }
        out.sort();
        out.dedup();
        Some(out)
    }

    /// W2-6 (2f, design §3.4.2): the operations a resource-less group of
    /// `effect_type` (COMMIT, HTTP, UI, …) could end at: every direct fact of
    /// that type with no resource (or, ENG-09, a checked run's commit: its
    /// `RUN_COMMIT` marker), sorted. `None` when one names no
    /// operation (it cannot be witnessed).
    pub(crate) fn terminal_ops(&self, kind: (&str, Option<&str>)) -> Option<Vec<String>> {
        use crate::engine::l5::terminal_facts::TerminalSite;
        let mut out = Vec::new();
        for r in self.terminals.of_kind(kind) {
            match r.terminal {
                TerminalSite::None => return None,
                t => out.push(t.id().to_string()),
            }
        }
        out.sort();
        out.dedup();
        Some(out)
    }

    /// W2-0c (design §3.3.1): `ops`' status beyond a crossing, from its
    /// entry states (`entries`, the incoming binding states).
    pub(crate) fn resource_status(
        &self,
        entries: &CrossingEntries<'a>,
        ops: &[String],
        cache: &SuffixCache<'a>,
        cancel: &dyn Fn() -> bool,
    ) -> ResourceStatus {
        if entries.0.is_empty() {
            return ResourceStatus::NotEstablished(Undecided::NoEntry);
        }
        if ops.is_empty() {
            return ResourceStatus::NotEstablished(Undecided::NoOperation);
        }
        let mut stopped = false;
        let mut owner_reached = false;
        for (_, step, nb) in &entries.0 {
            match cache.get(self, (step.to, nb.clone()), cancel) {
                Ok(tree) => {
                    if self.first_live_owner(&tree, ops).is_some() {
                        return ResourceStatus::Reachable;
                    }
                }
                Err(_) => stopped = true,
            }
            if !owner_reached {
                let plain = cache.plain(self, step.to);
                owner_reached = ops.iter().any(|o| {
                    self.op_owner
                        .get(o.as_str())
                        .is_some_and(|w| plain.contains(w))
                });
            }
        }
        if stopped {
            ResourceStatus::NotEstablished(Undecided::SearchStopped)
        } else if !owner_reached {
            ResourceStatus::NotEstablished(Undecided::OwnerNotReached)
        } else {
            ResourceStatus::Disproved
        }
    }

    /// Whether a listed witness path can run: replayed from the root with no
    /// known values, each hop's call site must not contradict what is known,
    /// and a direct, variable-typed or interface call binds the callee as in
    /// the search.
    pub(crate) fn path_live(&self, path: &[crate::engine::l5::digest::ProjectedHop]) -> bool {
        let mut b = Bindings::default();
        for hop in path {
            let h = &hop.inner;
            let from = h.from_routine_id.as_str();
            let site = h.callsite_id.as_deref().or(h.operation_id.as_deref());
            let Some(to) = h.to_routine_id.as_deref() else {
                return !site.is_some_and(|s| self.dead_at(from, s, &b));
            };
            let kind = h.edge_kind.as_deref().unwrap_or("");
            if site.is_some_and(|s| self.edge_dead(from, s, to, kind, &b, ALL)) {
                return false;
            }
            b = self.entered(from, to, site, kind, &b, ALL);
        }
        true
    }

    /// r3 E2: the guards on a listed witness route, outermost first: per hop
    /// those its call site sits under in its routine, then those of the
    /// first of `terminal_ops` the last routine owns. Each is `evaluated`
    /// when the routine's flow, under the route's bindings (replayed as
    /// [`Self::path_live`] does), decides it in the route's favour.
    pub(crate) fn route_guards(
        &self,
        root: &str,
        path: &[crate::engine::l5::digest::ProjectedHop],
        terminal_ops: &[String],
    ) -> Vec<RouteGuard> {
        let mut out = Vec::new();
        let mut b = Bindings::default();
        let mut cur: String = root.to_string();
        for hop in path {
            let h = &hop.inner;
            let from = h.from_routine_id.as_str();
            let site = h.callsite_id.as_deref().or(h.operation_id.as_deref());
            if let Some(s) = site {
                out.extend(self.guards_at(from, s, &b));
            }
            let Some(to) = h.to_routine_id.as_deref() else {
                return out;
            };
            b = self.entered(
                from,
                to,
                site,
                h.edge_kind.as_deref().unwrap_or(""),
                &b,
                ALL,
            );
            cur = to.to_string();
        }
        if let Some(op) = terminal_ops
            .iter()
            .find(|o| self.op_owner.get(o.as_str()).is_some_and(|w| *w == cur))
        {
            out.extend(self.guards_at(&cur, op, &b));
        }
        out
    }

    /// r3 E2: [`Self::route_guards`] of a searched witness (`steps` from the
    /// root, ending at operation `op`; no step: `op` is the root's own).
    pub(crate) fn route_guards_steps(
        &self,
        root: &str,
        steps: &[Step<'_>],
        op: &str,
    ) -> Vec<RouteGuard> {
        let mut out = Vec::new();
        let mut b = Bindings::default();
        let mut cur: &str = root;
        for s in steps {
            let site = s.site.and_then(EdgeSite::guarded);
            if let Some(site) = site {
                out.extend(self.guards_at(s.from, site, &b));
            }
            b = self.entered(s.from, s.to, site, s.kind, &b, ALL);
            cur = s.to;
        }
        out.extend(self.guards_at(cur, op, &b));
        out
    }

    /// r3 §7 R5: [`Self::route_guards_steps`] of a group witness (its route
    /// through the dependency entry to its terminal operation `op`), with
    /// how many routines on the route had no statement tree to read guards
    /// from (their guards were not analyzed).
    pub(crate) fn route_guards_checked(
        &self,
        root: &str,
        steps: &[Step<'_>],
        op: &str,
    ) -> RouteGuardSet {
        let unread = |r: &str| {
            self.by_stable
                .get(r)
                .is_none_or(|m| m.statement_tree.is_none() && !self.flow_progs.contains_key(r))
        };
        let mut unanalyzed = 0usize;
        let mut cur = root;
        for s in steps {
            if unread(s.from) {
                unanalyzed += 1;
            }
            cur = s.to;
        }
        if unread(cur) {
            unanalyzed += 1;
        }
        RouteGuardSet {
            guards: self.route_guards_steps(root, steps, op),
            unanalyzed,
        }
    }

    /// The guards `site` sits under in `routine` (r3 E2), evaluated under `b`.
    fn guards_at(&self, routine: &str, site: &str, b: &Bindings) -> Vec<RouteGuard> {
        // Engine limits B2: the row (`#if` arm) that holds the site. The flow
        // program is built for the routine's first row only, so another arm's
        // site reads its own row's tree.
        let Some(r) = self.row_at(routine, site) else {
            return Vec::new();
        };
        let prog = self.flow_progs.get(routine).filter(|_| {
            self.by_stable
                .get(routine)
                .is_some_and(|f| std::ptr::eq(*f, r))
        });
        let tree: &PCFNNode = match (prog, &r.statement_tree) {
            (Some(p), _) => p.tree(),
            (None, Some(t)) => t,
            (None, None) => return Vec::new(),
        };
        // An operation the tree holds as its call (an `Error(…)` statement's
        // operation site, whose tree node carries the call site instead):
        // found by the call site at the same source position (r4 final, c05:
        // the `case` around `CDOXmlNode`'s `Error` at :18 was lost).
        let Some(guards) = lflow::guards_of(tree, site).or_else(|| {
            let op = r.operation_sites.iter().find(|o| o.id == site)?;
            let a = &op.source_anchor;
            let cs = r.call_sites.iter().find(|c| {
                let s = &c.source_anchor;
                (s.start_line, s.start_column) == (a.start_line, a.start_column)
            })?;
            lflow::guards_of(tree, &cs.id)
        }) else {
            return Vec::new();
        };
        let resolve = |l: &crate::program::body::features::ValueLabel| {
            values::resolve_label(r, &self.tables_by_id, &self.table_numbers, l)
        };
        let mut conds = HashMap::new();
        if let Some(p) = prog {
            let entry: Vec<(u32, VSet)> = p
                .key_params
                .iter()
                .filter_map(|&i| b.entry_value(i).map(|v| (i, v)))
                .collect();
            p.eval(&entry, &resolve, &|_| true, Some(&mut conds));
        }
        guards
            .into_iter()
            .map(|(node, kind)| RouteGuard {
                routine: r.name.clone(),
                line: node.source_range.map(|s| s.0 + 1),
                text: match node.flow.as_deref() {
                    Some(
                        crate::program::body::features::FlowFact::Cond { text, .. }
                        | crate::program::body::features::FlowFact::Loop { text, .. },
                    ) => text.to_string(),
                    _ => String::new(),
                },
                evaluated: prog.is_some_and(|p| p.guard_evaluated(node, &kind, &conds, &resolve)),
                kind,
            })
            .collect()
    }

    /// Under the root's search: whether operation `op` cannot run (module doc).
    fn op_dead(&self, reached: &Reached<'a>, op: &str, keep: &Keeps) -> bool {
        let (plain, states) = reached;
        let Some(&owner) = self.op_owner.get(op) else {
            return false;
        };
        if !plain.contains(owner) {
            return false;
        }
        !states
            .get(owner)
            .is_some_and(|bs| bs.iter().any(|b| !self.dead_at_m(owner, op, b, keep)))
    }

    /// The indices of `effects` (one root's) unreachable from `root` under
    /// literal arguments (module doc), and per boundary group (G33) the
    /// resources whose every originating operation is: `prove` matches none of
    /// them. A resource with an operation not known is never dropped.
    ///
    /// `per_site`: the effect types whose rows are each ONE site and are all
    /// of the root's sites (`digest::SITE_ENUMERATED`, unless the site search
    /// stopped at its depth bound): such a row is judged by its own operation
    /// ([`Self::op_dead`]), not by its kind, because no other site hides
    /// behind it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn unreachable_effects(
        &self,
        root: &'a str,
        effects: &[DigestEffectResult],
        per_site: &[&str],
    ) -> (HashSet<usize>, HashMap<usize, Vec<String>>) {
        let (dead, resources, _, _, _) =
            self.unreachable_effects_noted(root, effects, per_site, &[]);
        (dead, resources)
    }

    /// Round-4 literal routes: the call sites of `sites` the search
    /// `reached` (made with `keep`) rules out: each one's routine is reached
    /// with guards ignored, and no reached state of it lets the site run.
    fn dead_sites(&self, reached: &Reached<'a>, sites: &[&str], keep: &Keeps) -> Vec<String> {
        sites
            .iter()
            .filter(|s| {
                self.op_owner
                    .get(**s)
                    .is_some_and(|o| reached.0.contains(o))
                    && self.op_dead(reached, s, keep)
            })
            .map(|s| s.to_string())
            .collect()
    }

    /// r4 final (m02, c15): the interface call sites of `sites` that run from
    /// the root, but only with a receiver whose implementation the literal
    /// arguments fix: in every reached state of the site's routine where the
    /// site can run, the receiver holds known enum values, and each value's
    /// implementation of the interface is a loaded codeunit
    /// ([`EnumImpls::implementers`]). An enum extension cannot change an
    /// existing value's implementation, so such a site is not open world:
    /// the search already follows its dispatch only to those codeunits
    /// ([`Self::dispatch_excluded`]). One state with the receiver not known
    /// (a route that passes a variable enum, a value read from a table, a
    /// `foreach` over the ordinals) keeps the site open world. A site no
    /// state can run is not here: [`Self::dead_sites`] has it.
    fn narrowed_sites(&self, reached: &Reached<'a>, sites: &[&str], keep: &Keeps) -> Vec<String> {
        let (plain, states) = reached;
        sites
            .iter()
            .filter(|s| {
                let Some(&owner) = self.op_owner.get(**s) else {
                    return false;
                };
                let Some(p) = self.flow_progs.get(owner) else {
                    return false;
                };
                if !plain.contains(owner) {
                    return false;
                }
                let Some(bs) = states.get(owner) else {
                    return false;
                };
                let mut live = false;
                for b in bs {
                    if self.dead_at_m(owner, s, b, keep) {
                        continue;
                    }
                    live = true;
                    let fixed = self.flow_eval(owner, b, keep).is_some_and(|ev| {
                        p.receiver_at(&ev, s).is_some_and(|(iface, vals)| {
                            !vals.is_empty()
                                && self
                                    .enum_impls
                                    .implementers(iface, vals)
                                    .is_some_and(|refs| !refs.is_empty())
                        })
                    });
                    if !fixed {
                        return false;
                    }
                }
                live
            })
            .map(|s| s.to_string())
            .collect()
    }

    /// [`Self::unreachable_effects`], and (r3 E2) per effect it drops ONLY
    /// because a publisher's loaded subscribers keep a value ([`lflow`]), the
    /// keep verdicts its ruling depends on ([`Self::relied_keeps`]: every
    /// route to it, not one): a reader states that assumption,
    /// and a world that does not make it counts the effect. A group resource
    /// is dropped only when it is dead without the assumption too.
    ///
    /// Round-4 literal routes: and the call sites of `sites` (a cone's
    /// unresolved sites) that cannot run from the root, without the
    /// assumption too: an unresolved site no route can reach blocks nothing.
    pub(crate) fn unreachable_effects_noted(
        &self,
        root: &'a str,
        effects: &[DigestEffectResult],
        per_site: &[&str],
        sites: &[&str],
    ) -> NotedUnreachable {
        // A root with no usable guard anywhere has nothing to prune.
        if self.frames.is_empty()
            && self.tables.is_empty()
            && self.value_frames.is_empty()
            && self.guards.is_empty()
            && self.flow_progs.is_empty()
            && self.temps.raises.is_empty()
            && self.temps.past_guard.is_empty()
        {
            return Default::default();
        }
        let Some(reached) = self.search(root, ALL) else {
            return Default::default();
        };
        let (dead, mut resources) = self.judge(&reached, effects, per_site, ALL);
        let mut keeps: Vec<u32> = reached
            .1
            .iter()
            .filter(|(r, _)| self.flow_progs.contains_key(*r))
            .flat_map(|(r, bs)| bs.iter().flat_map(|b| self.keeps_at(r, b)))
            .collect();
        keeps.sort_unstable();
        keeps.dedup();
        if keeps.is_empty() {
            let dead_sites = self.dead_sites(&reached, sites, ALL);
            let narrowed = self.narrowed_sites(&reached, sites, ALL);
            return (dead, resources, HashMap::new(), dead_sites, narrowed);
        }
        // Without the publisher keeps: what is dead only through them.
        let strict_reached = self.search(root, NONE);
        let dead_sites = strict_reached
            .as_ref()
            .map_or_else(Vec::new, |r| self.dead_sites(r, sites, NONE));
        let narrowed = strict_reached
            .as_ref()
            .map_or_else(Vec::new, |r| self.narrowed_sites(r, sites, NONE));
        let strict = strict_reached.map(|r| self.judge(&r, effects, per_site, NONE));
        let infos_of = |ks: &[u32]| -> Vec<KeepInfo> {
            ks.iter()
                .filter_map(|&k| self.keep_info.get(k as usize).cloned())
                .collect()
        };
        let infos = infos_of(&keeps);
        let mut assumed = HashMap::new();
        match &strict {
            Some((d2, r2)) => {
                // Per effect, the verdicts its ruling depends on.
                let mut only: Vec<usize> = dead.difference(d2).copied().collect();
                only.sort_unstable();
                for (i, ks) in self.relied_keeps(root, &reached, effects, per_site, &keeps, &only) {
                    assumed.insert(i, infos_of(&ks));
                }
                for (i, list) in resources.iter_mut() {
                    list.retain(|res| r2.get(i).is_some_and(|l| l.contains(res)));
                }
            }
            None => {
                for &i in &dead {
                    assumed.insert(i, infos.clone());
                }
                resources.clear();
            }
        }
        resources.retain(|_, l| !l.is_empty());
        (dead, resources, assumed, dead_sites, narrowed)
    }

    /// r3 §7 R1: per effect of `only` (each dead from `root` when every keep
    /// verdict of `keeps` is followed, live when none is), the verdicts its
    /// ruling depends on, judged over the WHOLE search, not one route: an
    /// effect reached by two routes, each cut by its own publisher, needs
    /// both publishers' keeps, and a subscriber to either one makes it live.
    ///
    /// The set is a smallest one that still rules the effect out when only
    /// it is followed, every member needed (dropping any one makes the
    /// effect live): first the verdicts that are needed alone (dropping one
    /// with all the others followed makes it live); when they do not rule it
    /// out together, the rest of `keeps` minus each one that is not needed,
    /// in order. Fewer followed keeps never make more dead, so a verdict
    /// needed alone stays needed in every smaller set. All of `keeps` when a
    /// search is capped or following exactly `keeps` does not rule it out.
    /// The searches are shared by every effect, and each one is the search
    /// with every keep followed (`reached`) replayed where the dropped
    /// verdicts change it, judging `only` ([`Self::dead_under`]).
    fn relied_keeps(
        &self,
        root: &'a str,
        reached: &Reached<'a>,
        effects: &[DigestEffectResult],
        per_site: &[&str],
        keeps: &[u32],
        only: &[usize],
    ) -> Vec<(usize, Vec<u32>)> {
        if only.is_empty() {
            return Vec::new();
        }
        let Some(g) = self.keep_graph(root) else {
            return only.iter().map(|&i| (i, keeps.to_vec())).collect();
        };
        let mut shell: Reached<'a> = (reached.0.clone(), HashMap::new());
        let mut memo: HashMap<Vec<u32>, Option<HashSet<usize>>> = HashMap::new();
        let mut dead_with = |set: &[u32], i: usize| -> bool {
            memo.entry(set.to_vec())
                .or_insert_with(|| {
                    let ks = Keeps::Only(set.into());
                    self.dead_under(&g, &mut shell, only, &ks, effects, per_site)
                })
                .as_ref()
                .is_some_and(|d| d.contains(&i))
        };
        let without =
            |set: &[u32], k: u32| -> Vec<u32> { set.iter().copied().filter(|&x| x != k).collect() };
        only.iter()
            .map(|&i| {
                if !dead_with(keeps, i) {
                    return (i, keeps.to_vec());
                }
                let needed: Vec<u32> = keeps
                    .iter()
                    .copied()
                    .filter(|&k| !dead_with(&without(keeps, k), i))
                    .collect();
                if !needed.is_empty() && dead_with(&needed, i) {
                    return (i, needed);
                }
                let mut set = keeps.to_vec();
                for &k in keeps {
                    if needed.contains(&k) {
                        continue;
                    }
                    let fewer = without(&set, k);
                    if dead_with(&fewer, i) {
                        set = fewer;
                    }
                }
                (i, set)
            })
            .collect()
    }

    /// The effects the search `reached` (made with `keep`) rules out, and per
    /// group its dead resources ([`Self::unreachable_effects`]).
    fn judge(
        &self,
        reached: &Reached<'a>,
        effects: &[DigestEffectResult],
        per_site: &[&str],
        keep: &Keeps,
    ) -> (HashSet<usize>, HashMap<usize, Vec<String>>) {
        let mut out = HashSet::new();
        let mut dead_resources: HashMap<usize, Vec<String>> = HashMap::new();
        for (i, e) in effects.iter().enumerate() {
            let mut dead = Vec::new();
            if self.judge_row(reached, e, per_site, keep, Some(&mut dead)) {
                out.insert(i);
            }
            if !dead.is_empty() {
                dead_resources.insert(i, dead);
            }
        }
        (out, dead_resources)
    }

    /// [`Self::judge`]'s ruling of one row `e`: whether the search
    /// `reached` (made with `keep`) rules it out. A group whose crossing can
    /// run is not ruled out; its dead resources go to `resources` when
    /// given (left alone when not: they never decide the row).
    fn judge_row(
        &self,
        reached: &Reached<'a>,
        e: &DigestEffectResult,
        per_site: &[&str],
        keep: &Keeps,
        resources: Option<&mut Vec<String>>,
    ) -> bool {
        // G48: a group is one crossing into a dependency (its boundary
        // identity is that call site or operation). It cannot run when the
        // crossing itself cannot, whatever its facts are: UI, events,
        // commits as well as table writes. Its merged facts do NOT decide
        // it: the cone keeps one representative fact per kind per root, so
        // a dead representative says nothing of the kind's other origins.
        if e.boundary_group {
            // W2-0a: the crossing's own typed site (an event crossing has
            // no guard, so it is never dead here); a hand-built group with
            // no record falls back to its evidence ids.
            let site = match &e.crossing {
                Some(c) => c.site.guarded_id(),
                None => e
                    .evidence_callsite_id
                    .as_deref()
                    .or(e.evidence_operation_id.as_deref()),
            };
            let crossing_dead = site.is_some_and(|site| self.op_dead(reached, site, keep));
            if crossing_dead {
                return true;
            }
        }
        // An effect's (or a group resource's) merged facts are the cone's
        // representatives, one per kind per root: a dead representative
        // says nothing of the kind's other origins. So a kind is judged by
        // EVERY direct fact of it in the root's reach ([`Self::kind_dead`]).
        let kind = e.effect_type.as_str();
        if e.boundary_group {
            if let Some(out) = resources {
                out.extend(
                    e.group_resources
                        .iter()
                        .filter(|(r, _)| self.kind_dead(reached, (kind, Some(r.as_str())), keep))
                        .map(|(r, _)| r.clone()),
                );
            }
            return false;
        }
        // An HTTP call names its call site only (ENG-1331: by its kind, one call that runs kept
        // every other in the list). The other kinds with no operation: ENG-1332.
        let site = (e.evidence_operation_id.as_deref())
            .or_else(|| e.evidence_callsite_id.as_deref().filter(|_| kind == "HTTP"));
        if per_site.contains(&kind)
            && let Some(site) = site
        {
            return self.op_dead(reached, site, keep);
        }
        let resource = e
            .detail
            .iter()
            .find(|(k, _)| k == "resourceId")
            .map(|(_, v)| v.as_str());
        self.kind_dead(reached, (kind, resource), keep)
    }

    /// Whether no direct fact of `kind` (effect type, resource id) can run
    /// from the root: at least one sits in a routine the root reaches with
    /// guards ignored (else the graph does not explain the effect, and nothing
    /// is concluded), and none sits in a reached state of its routine where its
    /// site can run. A routine reached only through code that cannot run has
    /// no state, so its facts count as dead.
    fn kind_dead(&self, reached: &Reached<'a>, kind: (&str, Option<&str>), keep: &Keeps) -> bool {
        let mut any_reached = false;
        for r in self.terminals.of_kind(kind) {
            let (subject, site) = (r.owner, r.terminal.id());
            if !reached.0.contains(subject) {
                continue;
            }
            any_reached = true;
            // A fact with no site cannot be shown dead.
            if site.is_empty() {
                return false;
            }
            let live = reached
                .1
                .get(subject)
                .is_some_and(|bs| bs.iter().any(|b| !self.dead_at_m(subject, site, b, keep)));
            if live {
                return false;
            }
        }
        any_reached
    }
}

#[cfg(test)]
mod r7_tests {
    use super::*;

    fn guard(evaluated: bool) -> RouteGuard {
        RouteGuard {
            routine: "R".into(),
            line: Some(1),
            text: "X".into(),
            kind: GuardKind::Must(true),
            evaluated,
        }
    }

    /// r3 §7 R5: a route whose guards beyond the dependency entry were not
    /// analyzed counts the analyzed part only and says so; a fully analyzed
    /// one counts the route; no replayed route (or a fully analyzed route
    /// without a guard) leaves the class label.
    ///
    /// DISCRIMINATION (2026-11-08): `route_condition_words` ignoring
    /// `beyond_unanalyzed` (always the `on the route` form) fails the first
    /// assert; restored, passes.
    #[test]
    fn the_condition_words_state_the_analyzed_boundary() {
        let notes = |guards: Option<Vec<RouteGuard>>, beyond: bool| FlowNotes {
            assumed: Vec::new(),
            guards,
            beyond_unanalyzed: beyond,
            ..FlowNotes::default()
        };
        assert_eq!(
            route_condition_words(Some(&notes(Some(vec![guard(true), guard(false)]), true)))
                .as_deref(),
            Some(
                "2 guards on the analyzed route, 1 evaluated; guards beyond the dependency \
                 entry: not analyzed"
            )
        );
        assert_eq!(
            route_condition_words(Some(&notes(Some(vec![guard(false)]), false))).as_deref(),
            Some("1 guard on the route, 0 evaluated")
        );
        assert_eq!(
            route_condition_words(Some(&notes(Some(Vec::new()), true))).as_deref(),
            Some(
                "0 guards on the analyzed route, 0 evaluated; guards beyond the dependency \
                 entry: not analyzed"
            )
        );
        assert_eq!(
            route_condition_words(Some(&notes(Some(Vec::new()), false))),
            None
        );
        assert_eq!(route_condition_words(Some(&notes(None, false))), None);
        assert_eq!(route_condition_words(None), None);
    }

    /// r3 §7 R1: the two forms of the sentence and the two `rules out`
    /// forms; the records group by assumption with their sites in file then
    /// line order (`:9` before `:10`).
    #[test]
    fn an_assumption_record_reads_as_one_sentence() {
        let keep = |subs: &[&str]| KeepInfo {
            publisher: "Codeunit \"E\"::OnX".into(),
            parameter: "P".into(),
            subscribers: subs.iter().map(|s| s.to_string()).collect(),
            universe: "App alone".into(),
        };
        let none = keep(&[]);
        let recs = AssumptionRecord::collect([
            (&none, Some("ws:a.al:10".to_string())),
            (&none, Some("ws:a.al:9".to_string())),
            (&none, Some("ws:a.al:10".to_string())),
        ]);
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].rules_out, vec!["ws:a.al:9", "ws:a.al:10"]);
        assert_eq!(
            recs[0].sentence(),
            "assumes Codeunit \"E\"::OnX has no loaded subscriber, so P keeps its value (App \
             alone; no additional subscribers assumed); rules out 2 sites (first: ws:a.al:9)"
        );
        let two = keep(&["Codeunit \"S\"::A", "Codeunit \"S\"::B"]);
        let recs = AssumptionRecord::collect([(&two, Some("ws:a.al:3".to_string()))]);
        assert_eq!(
            recs[0].sentence(),
            "assumes no subscribers beyond those considered in App alone (Codeunit \"S\"::A, \
             Codeunit \"S\"::B), none of which changes P; rules out ws:a.al:3"
        );
        assert!(!recs[0].sentence().contains("loaded-subscribers"));
    }

    /// r3 §7 R1, round-4 c25: a site two records list needs both
    /// assumptions, and its sentence names both; a site one record lists
    /// alone keeps that record's own sentence. Hand-stated records: `OnX`
    /// rules out `:5` and `:7`, `OnY` rules out `:5`; a third, `OnZ` with a
    /// subscriber, also rules out `:9` with `OnX` (the mixed form).
    ///
    /// DISCRIMINATION (2026-11-09): grouping each site by its first record
    /// only (`with = vec![ri]`) prints `OnX` alone for `:5` and fails the
    /// first assert; restored, passes.
    #[test]
    fn a_site_two_assumptions_rule_out_names_both() {
        let keep = |p: &str, subs: &[&str]| KeepInfo {
            publisher: format!("Codeunit \"E\"::{p}"),
            parameter: "P".into(),
            subscribers: subs.iter().map(|s| s.to_string()).collect(),
            universe: "App alone".into(),
        };
        let (x, y, z) = (keep("OnX", &[]), keep("OnY", &[]), keep("OnZ", &["S::A"]));
        let recs = AssumptionRecord::collect([
            (&x, Some("ws:a.al:5".to_string())),
            (&x, Some("ws:a.al:7".to_string())),
            (&y, Some("ws:a.al:5".to_string())),
            (&x, Some("ws:a.al:9".to_string())),
            (&z, Some("ws:a.al:9".to_string())),
        ]);
        assert_eq!(
            AssumptionRecord::sentences(&recs),
            vec![
                "assumes Codeunit \"E\"::OnX and Codeunit \"E\"::OnY have no loaded subscriber, \
                 so P keeps its value (App alone; no additional subscribers assumed); rules out \
                 ws:a.al:5"
                    .to_string(),
                "assumes Codeunit \"E\"::OnX has no loaded subscriber, so P keeps its value (App \
                 alone; no additional subscribers assumed); rules out ws:a.al:7"
                    .to_string(),
                "assumes Codeunit \"E\"::OnX has no loaded subscriber, so P keeps its value (App \
                 alone; no additional subscribers assumed), and assumes no subscribers beyond \
                 those considered in App alone (S::A), none of which changes P; rules out \
                 ws:a.al:9"
                    .to_string(),
            ]
        );
    }
}

/// ENG-691 (review r2): EVERY test-handler edge is an `asserterror` crossing (the handler may run
/// at a UI call under `asserterror`, in the test's own body or in any callee, and the
/// routine-level edge cannot say which): a handler's write claims no persistence (master had no
/// handler edge, so made no claim).
#[cfg(test)]
mod eng1026_ops_run_tests {
    use super::*;

    /// What the search does not know, it does not rule out: an operation of a routine it reached,
    /// and a routine.
    #[test]
    fn only_what_the_search_knows_is_ruled_out() {
        let keys = |names: &[&str]| names.iter().map(|n| RoutinesRun::key(n)).collect();
        let run = OpsRun {
            run: Some(Arc::new(RoutinesRun {
                known: Arc::new(keys(&["Reached", "NotReached"])),
                reached: keys(&["Reached"]),
                dead: ["Reached/op1".to_string()].into_iter().collect(),
            })),
            open: None,
            writes: None,
        };
        for (owner, operation, ruled_out) in [
            ("Reached", "Reached/op1", true),
            ("NotReached", "NotReached/op0", true),
            ("Reached", "Reached/a new kind of operation", false),
            ("NotKnown", "NotKnown/op0", false),
        ] {
            assert_eq!(run.rules_out(owner, operation), ruled_out, "{operation}");
        }
        assert!(!OpsRun::default().rules_out("NotReached", "NotReached/op0"));
    }
}

#[cfg(test)]
mod eng691_handler_trap_tests {
    use super::*;
    use crate::engine::l5::test_support::{call_site, routine};

    /// The test's own `asserterror Message('x')`, and a test whose own body holds no
    /// `asserterror` but calls a helper that runs `asserterror Message('x')` (the callee case):
    /// both handler edges are trapped.
    ///
    /// Discrimination (2026-12-19): mapping `SnapshotGraphEdge::TestHandler` to `None` in
    /// `edge_trap` (the `_` arm) fails it (the first row: `left: None, right:
    /// Some(Asserterror)`); trapping it only when the test's own body has an `asserterror` site
    /// fails it (`the asserterror sits in a callee of the test`: `left: None`); restored, it
    /// passes.
    #[test]
    fn a_handler_edge_is_always_an_asserterror_crossing() {
        let mut asserting = routine("t", "procedure");
        let mut msg = call_site("t/cs0", "Message", Vec::new());
        msg.under_asserterror = Some(true);
        asserting.call_sites.push(msg);
        // `u` calls the helper `Helper`, whose own body runs `asserterror Message('x')`.
        let plain = {
            let mut r = routine("u", "procedure");
            r.call_sites.push(call_site("u/cs0", "Helper", Vec::new()));
            r
        };
        let by_stable: HashMap<&str, &ModelRoutine> = [
            (asserting.stable_routine_id.as_str(), &asserting),
            (plain.stable_routine_id.as_str(), &plain),
        ]
        .into_iter()
        .collect();
        let edge = |from: &str| SnapshotGraphEdge::TestHandler {
            kind: "test-handler",
            from: from.to_string(),
            to: "stable::h".to_string(),
            operation_id: format!("{from}#handler#h@0"),
            edge_id: "e".to_string(),
        };
        let none: HashSet<&str> = HashSet::new();
        let trap =
            |from: &str| edge_trap(&edge(from), &by_stable, &FxHashMap::default(), &none, &none);
        assert_eq!(
            trap(&asserting.stable_routine_id),
            Some(TrapKind::Asserterror)
        );
        assert_eq!(
            trap(&plain.stable_routine_id),
            Some(TrapKind::Asserterror),
            "the asserterror sits in a callee of the test"
        );
    }
}
