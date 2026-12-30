//! ENG-1056: effects that run only if a RecordRef's lost table is the one a check asks for.
//!
//! The guarded search keeps a branch it cannot rule out. Where the table a RecordRef holds is
//! lost (code that may rebind it, a call that is not followed), it is "anything", so it passes
//! every check of `R.Number`, and what runs behind the check read as a firm `yes`. The search over
//! known tables only ([`LiteralReach::known_tables`]) passes a check on a table something names, or
//! one the root's caller chooses. A row the first search runs and the second does not
//! rests on the lost table alone: it is no `yes`, and it rules out `no`.
//!
//! The first search says, for every root, whether it passed a check on a table it did not know
//! ([`LostMark`]). The second one costs much more, and only an answer of prove's can be wrong for
//! want of it: it runs for a root so marked, once a question asks of a row it has
//! ([`LostMark::judge`]), and its judgment stays with the root's entry.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};

use super::counts::{AskedRow, CountingWalk, CountsBy};
use super::temp::Raise;
use super::{ALL, Bindings, EdgeSite, LiteralReach, Reached, TSet, violates};
use crate::engine::l5::digest::{DigestEffectResult, DigestEntryResult};
use crate::engine::l5::digest_cli::is_error_row_type;
use crate::engine::l5::prove::{LOST_TABLE, RECORD_LOST, TEMP_BY_CALLER};
use crate::engine::l5::recref_flow::{Atom, eval};
use crate::engine::l5::snapshot::{CapabilitySnapshot, SnapTempState};
use crate::program::model::workspace::Model;

#[cfg(test)]
#[path = "literal_lost_tests.rs"]
mod tests;

#[cfg(test)]
thread_local! {
    /// Tests: this thread's builds of the search over known tables.
    pub(crate) static KNOWN_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What an entry knows of its rows that may rest on a lost table. Its clones share the judgment.
#[derive(Debug, Clone, Default)]
pub(crate) struct LostMark {
    /// A completed search passed no check on a table it did not know: no row rests on one. False,
    /// the default, says nothing: a search that stopped at its limit, or an entry no pass marked.
    clear: bool,
    judged: Arc<OnceLock<LostRows>>,
    /// This copy's rows carry the judgment ([`Self::note`]).
    noted: bool,
}

impl LostMark {
    /// `root`'s, off its search.
    pub(crate) fn of(reach: &LiteralReach<'_>, root: &str) -> Self {
        LostMark {
            clear: !reach.may_rest_on_lost(root),
            ..Default::default()
        }
    }

    /// Whether a row of this copy may rest on a lost table without saying so.
    pub(crate) fn unsaid(&self) -> bool {
        !self.clear && !self.noted
    }

    /// Whether a row may rest on a lost table and nothing has judged which do.
    pub(crate) fn open(&self) -> bool {
        !self.clear && self.judged.get().is_none()
    }

    /// Judges `entry`'s rows, once; `known` gives [`LiteralReach::known_tables`] of `reach`.
    pub(crate) fn judge<'k, 'a: 'k>(
        entry: &DigestEntryResult,
        reach: &LiteralReach<'a>,
        known: impl FnOnce() -> &'k LiteralReach<'a>,
    ) {
        if entry.lost.open() {
            entry
                .lost
                .judged
                .get_or_init(|| reach.lost_rows(known, entry));
        }
    }

    /// Notes the judgment on `entry`'s rows ([`super::FlowNotes::lost`]): a reader's own copy.
    pub(crate) fn note(entry: &mut DigestEntryResult) {
        let judged = Arc::clone(&entry.lost.judged);
        let Some(lost) = judged.get() else {
            return;
        };
        for (i, why) in &lost.rows {
            let e = &mut entry.effects[*i as usize];
            e.flow_notes.get_or_insert_with(Default::default).lost = Some(Arc::clone(why));
        }
        for (i, r, why) in &lost.resources {
            let e = &mut entry.effects[*i as usize];
            let id = e.group_resources[*r as usize].0.clone();
            e.flow_notes
                .get_or_insert_with(Default::default)
                .lost_resources
                .push((id, Arc::clone(why)));
        }
        entry.lost.noted = true;
    }
}

/// Why a row's `yes` is not firm: the check only a lost table passes, and where it was lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LostTable {
    /// The blocker kind it is told as: [`LOST_TABLE`], or [`TEMP_BY_CALLER`] (ENG-1026) where a
    /// subscriber leaves at once for a temporary record and nothing says whether this one is, or
    /// [`RECORD_LOST`] (ENG-1026) where nothing says which record is written.
    pub kind: &'static str,
    /// In words, naming the table checked for and the routines.
    pub detail: String,
    /// The statement that loses the table (the check's routine's own place when it is not known):
    /// file, 1-based line, column.
    pub at: Option<(String, u32, u32)>,
}

/// ENG-1026: marks the write row `e` whose table `undecided` holds (`DbTempStates::undecided_tables`),
/// or the tables a group row writes on no record known to be stored: the record may be temporary, so
/// the row is no `yes`, and it rules out `no`. `by_keyword`: the root's parameter of that index is
/// declared `temporary`; the callers of any other hand over a stored record, as everywhere.
pub(crate) fn note_unknown_records(
    e: &mut crate::engine::l5::digest::DigestEffectResult,
    undecided: &HashSet<&str>,
    by_keyword: &dyn Fn(u32) -> bool,
) {
    let at = &e.evidence;
    let place = at.file.clone().zip(at.line);
    let place = place.map(|(f, l)| (f, l, at.column.unwrap_or(0)));
    let why = |lost: bool| {
        let (kind, record) = if lost {
            (
                RECORD_LOST,
                "a record the engine does not follow to its declaration",
            )
        } else {
            (TEMP_BY_CALLER, "a record the caller hands over")
        };
        Arc::new(LostTable {
            kind,
            detail: format!("{} on {record}, so it may be temporary", e.effect_type),
            at: place.clone(),
        })
    };
    if e.boundary_group {
        let mut marks = Vec::new();
        for (table, states) in &e.group_open_states {
            let by_caller = |s: &Option<SnapTempState>| match s {
                Some(SnapTempState::ParameterDependent { parameter_index }) => {
                    Some(by_keyword(*parameter_index))
                }
                _ => None,
            };
            if states.iter().all(|s| by_caller(s) != Some(false)) {
                let lost = states.iter().any(|s| by_caller(s).is_none());
                marks.push((table.clone(), why(lost)));
            }
        }
        if !marks.is_empty() {
            let notes = e.flow_notes.get_or_insert_with(Default::default);
            notes.lost_resources.extend(marks);
        }
        return;
    }
    let mut of_row = e.detail.iter().filter(|(k, _)| k == "resourceId");
    if of_row.any(|(_, t)| undecided.contains(t.as_str())) {
        let why = why(true);
        let notes = e.flow_notes.get_or_insert_with(Default::default);
        notes.lost.get_or_insert(why);
    }
}

/// The rows of one root that rest on a lost table. A root may have thousands, with few reasons.
#[derive(Debug, Default)]
struct LostRows {
    /// Row index, and why. A group row here cannot be entered at all.
    rows: Vec<(u32, Arc<LostTable>)>,
    /// Group row index, the index of a resource of it that rests on a lost table, and why.
    resources: Vec<(u32, u32, Arc<LostTable>)>,
}

/// A root whose answers may rest on a lost table, with its search ([`LiteralReach::search`]).
struct Doubt<'a> {
    root: &'a str,
    /// `None`: the search hit its cap.
    reached: Option<Reached<'a>>,
}

impl<'a> LiteralReach<'a> {
    /// Whether the root's search met a check whose table it did not know, past the root itself
    /// (the root's own parameters and globals are its caller's to choose). A check that only
    /// some of the known tables pass counts too where a routine binds behind a check: the
    /// first search takes such a bind as made, so the check may rest on itself.
    fn passes_unknown(&self, root: &str, reached: &Reached<'a>) -> bool {
        let binds_behind_a_check = reached.1.keys().any(|f| {
            let i = self.flow.index_of(f);
            i.is_some_and(|i| self.flow.binds_behind_a_check(i))
        });
        let numbers = self.flow.numbers();
        let mixed = |held: &TSet, set: &[String]| {
            binds_behind_a_check
                && !violates(held, true, set, numbers)
                && !violates(held, false, set, numbers)
        };
        reached.1.iter().any(|(&f, states)| {
            let params = self.tables.get(f).map(|t| &t.by_site);
            let atoms = self.guards.get(f);
            (params.is_some() || atoms.is_some())
                && states.iter().any(|b| {
                    if f == root && *b == Bindings::default() {
                        return false;
                    }
                    let given = |j: u32| b.tables.iter().find(|(k, _)| *k == j);
                    atoms
                        .into_iter()
                        .flat_map(HashMap::values)
                        .flatten()
                        .any(|(a, set)| {
                            eval(a, &b.tables, &b.globals).is_none_or(|held| mixed(&held, set))
                        })
                        || params
                            .into_iter()
                            .flat_map(HashMap::values)
                            .flatten()
                            .any(|(j, _, set)| given(*j).is_none_or(|(_, held)| mixed(held, set)))
                })
        })
    }

    /// ENG-1026: whether the search raised a table event for a subscriber that leaves at once for a
    /// temporary record, not knowing whether this one is. The root's own records count: it is
    /// asked for by itself, so nothing says what its caller hands it.
    /// ENG-1227: or it entered a routine past `root` that leaves for a temporary record, not knowing.
    fn raises_undecided(&self, root: &str, reached: &Reached<'a>) -> bool {
        let states = |f: &str| reached.1.get(f).into_iter().flatten();
        let mut raises = self.temps.raises.keys();
        let mut guarded = self.temps.past_guard.keys();
        raises.any(|&f| {
            states(f)
                .into_iter()
                .any(|b| self.undecided_raises(f, b).next().is_some())
        }) || guarded.any(|&f| {
            states(f).into_iter().any(|b| {
                !(f == root && *b == Bindings::default())
                    && self.temps.undecided(f, &b.temps).is_some()
            })
        })
    }

    /// The edges `f`, entered with `b`, takes into a routine that leaves for a temporary record where
    /// nothing says whether the one it hands over is: the site (`""` for an event) and the routine.
    fn undecided_guards<'s>(
        &'s self,
        f: &'a str,
        b: &'s Bindings,
    ) -> impl Iterator<Item = (&'a str, &'a str)> + 's {
        let edges = self.out.get(f).into_iter().flatten();
        edges.filter_map(move |edge| {
            let &(to, site, _, kind) = edge;
            let site = site.and_then(EdgeSite::guarded).unwrap_or_default();
            let known = self.temps.bound(&*self.base, f, edge, &b.temps);
            (self.temps.undecided(to, &known).is_some()
                && (site.is_empty() || !self.edge_dead(f, site, to, kind, b, ALL)))
            .then_some((site, to))
        })
    }

    /// The (operation, subscriber) pairs of such events that `f`, entered with `b`, raises.
    fn undecided_raises<'s>(
        &'s self,
        f: &'a str,
        b: &'s Bindings,
    ) -> impl Iterator<Item = (&'a str, &'a str)> + 's {
        let edges = self.temps.raises.get(f).into_iter().flatten();
        edges.filter_map(move |&j| {
            let (to, site, _, kind) = self.out[f][j as usize];
            let site = site.and_then(EdgeSite::guarded)?;
            (self.raise(f, site, to, kind, b) == Raise::Undecided && !self.dead_at(f, site, b))
                .then_some((site, to))
        })
    }

    /// `root`'s search, unless no answer of `root` can rest on a lost table, nor on whether a
    /// record is temporary: a completed search passed no check on a table it did not know, and
    /// raised no event whose subscriber's running it could not decide.
    fn doubtful(&self, root: &str) -> Option<Doubt<'a>> {
        if self.flow.usable()
            && self.tables.is_empty()
            && self.guards.is_empty()
            && self.temps.raises.is_empty()
            && self.temps.past_guard.is_empty()
        {
            return None;
        }
        // An entry's root is a model routine; no search starts from anything else.
        let (&root, _) = self.by_stable.get_key_value(root)?;
        let reached = self.search(root, ALL);
        let clear = self.flow.usable()
            && reached
                .as_ref()
                .is_some_and(|r| !self.passes_unknown(root, r) && !self.raises_undecided(root, r));
        (!clear).then_some(Doubt { root, reached })
    }

    /// Whether a row of `root` may rest on a lost table.
    fn may_rest_on_lost(&self, root: &str) -> bool {
        self.doubtful(root).is_some()
    }

    /// Which of `rows`, an operation and the effect type it is asked for, count from `root` only
    /// on a lost table, each with its reason's [`LostTable::kind`]; all of them when the walk over
    /// known tables hits its cap.
    pub(crate) fn lost_ops(
        &self,
        known: impl FnOnce() -> LiteralReach<'a>,
        root: &str,
        rows: &[(&str, &str)],
    ) -> HashMap<(String, String), &'static str> {
        if rows.is_empty() {
            return HashMap::new();
        }
        let Some(doubt) = self.doubtful(root) else {
            return HashMap::new();
        };
        let known = known();
        let errors = rows.iter().any(|(_, t)| is_error_row_type(t));
        let mut why = Reasons::new(self, &known, doubt.root);
        let judge = Judge::new(self, &known, doubt, errors);
        rows.iter()
            .filter(|(op, effect)| judge.op_lost(op, effect))
            .map(|(op, effect)| {
                let kind = why.of(&Goal::Site(op)).kind;
                (((*op).to_string(), (*effect).to_string()), kind)
            })
            .collect()
    }

    /// The search over known tables, when an answer of `root` may rest on a lost one.
    pub(crate) fn known_if_doubtful(
        &self,
        tree: &'a CapabilitySnapshot,
        model: &'a Model,
        root: &str,
    ) -> Option<LiteralReach<'a>> {
        self.doubtful(root).map(|_| self.known_tables(tree, model))
    }

    /// Why a commit runs between A and B only on what `known`, this search over known tables, does
    /// not vouch for: the check before the commit itself, else before one of `ends`, the routines
    /// that hold A and B.
    pub(crate) fn why_between<'r>(
        &'r self,
        known: &'r LiteralReach<'a>,
        root: &'a str,
        ends: Vec<String>,
    ) -> impl FnMut(&str) -> Arc<LostTable> + 'r {
        let mut why = Reasons::new(self, known, root);
        move |commit| {
            let mut found = why.of(&Goal::Site(commit));
            for end in &ends {
                if !Arc::ptr_eq(&found, &why.other) {
                    break;
                }
                found = why.of(&Goal::Routine(end));
            }
            found
        }
    }

    /// The rows of `entry` that run, but only on a lost table. `known`: the search over known
    /// tables, built on first need. When it hits its cap every row that runs is given, with the
    /// limit as the reason: nothing says it rests on more.
    fn lost_rows<'k>(
        &self,
        known: impl FnOnce() -> &'k LiteralReach<'a>,
        entry: &DigestEntryResult,
    ) -> LostRows
    where
        'a: 'k,
    {
        let mut out = LostRows::default();
        let Some(doubt) = self.doubtful(&entry.routine_id) else {
            return out;
        };
        let known = known();
        let live = |(_, e): &(usize, &DigestEffectResult)| !e.literal_unreachable;
        let rows = || entry.effects.iter().enumerate().filter(live);
        let errors = rows().any(|(_, e)| is_error_row_type(&e.effect_type));
        let mut why = Reasons::new(self, known, doubt.root);
        let judge = Judge::new(self, known, doubt, errors);
        let per_site = entry.per_site_types();
        for (n, e) in rows() {
            let i = u32::try_from(n).expect("a row index fits u32");
            let effect = e.effect_type.as_str();
            let held = |key: &str| {
                let d = e.detail.iter().find(|(k, _)| k == key);
                d.map(|(_, v)| v.as_str())
            };
            // A commit turned into an error is an error row; its facts are commits.
            let kind = match held("commitBehavior") {
                Some(_) => "COMMIT",
                None => effect,
            };
            let op_lost = |op: &str| judge.op_lost(op, effect);
            let kind_lost = |resource: Option<&str>| judge.kind_lost((kind, resource), effect);
            if e.boundary_group {
                let site = match &e.crossing {
                    Some(c) => c.site.guarded_id(),
                    None => e
                        .evidence_callsite_id
                        .as_deref()
                        .or(e.evidence_operation_id.as_deref()),
                };
                if let Some(site) = site.filter(|s| op_lost(s)) {
                    out.rows.push((i, why.of(&Goal::Site(site))));
                    continue;
                }
                for (j, (r, _)) in (0u32..).zip(&e.group_resources) {
                    if kind_lost(Some(r)) {
                        out.resources
                            .push((i, j, why.of(&Goal::Kind(kind, Some(r)))));
                    }
                }
                // A group of no resource (a commit, a dialog) is its kind; one of a checked
                // run's commits or a `Truncate`'s errors names that marker.
                if e.group_resources.is_empty() {
                    let marker = held("resourceId");
                    if kind_lost(marker) {
                        out.rows.push((i, why.of(&Goal::Kind(kind, marker))));
                    }
                }
                continue;
            }
            // An implicit error of a call (`Evaluate`) names its call site only.
            let site = e.evidence_operation_id.as_deref();
            if per_site.contains(&effect)
                && let Some(op) = site.or(e.evidence_callsite_id.as_deref())
            {
                if op_lost(op) {
                    out.rows.push((i, why.of(&Goal::Site(op))));
                }
                continue;
            }
            let resource = held("resourceId");
            if kind_lost(resource) {
                out.rows.push((i, why.of(&Goal::Kind(kind, resource))));
            }
        }
        out
    }
}

/// Which rows of one root are lost: the first way they count ([`CountsBy`]) in the first search
/// holds in no state of the one over known tables. A walk that hit its cap says nothing: the
/// first then rules no row out, and the second vouches for none.
struct Judge<'r, 'a> {
    all: &'r LiteralReach<'a>,
    known: &'r LiteralReach<'a>,
    root: &'a str,
    errors: bool,
    /// The first search's states ([`Doubt`]).
    reached: Option<Reached<'a>>,
    /// Walked only for a row that counts in a weaker way over known tables: one that counts by
    /// itself there is not lost, and one that does not run there is.
    on_all: std::cell::OnceCell<Option<CountingWalk<'a>>>,
    on_known: Option<CountingWalk<'a>>,
}

impl<'r, 'a> Judge<'r, 'a> {
    /// `errors`: some row to judge is an error.
    fn new(
        all: &'r LiteralReach<'a>,
        known: &'r LiteralReach<'a>,
        doubt: Doubt<'a>,
        errors: bool,
    ) -> Self {
        Judge {
            all,
            known,
            root: doubt.root,
            errors,
            reached: doubt.reached,
            on_all: std::cell::OnceCell::new(),
            on_known: known.counting_walk(doubt.root, errors),
        }
    }

    /// `runs`: whether the row runs in some of the first search's states.
    fn lost(
        &self,
        effect: &str,
        counts: impl Fn(&LiteralReach<'a>, &CountingWalk<'a>, AskedRow<'_>) -> bool,
        runs: impl Fn(&Reached<'a>) -> bool,
    ) -> bool {
        let ways = [CountsBy::Itself, CountsBy::CallersRecord, CountsBy::Running]
            .map(|by| AskedRow { effect, by });
        let known = self.on_known.as_ref();
        match known.and_then(|w| ways.iter().position(|&row| counts(self.known, w, row))) {
            Some(0) => false,
            Some(n) => self
                .on_all
                .get_or_init(|| self.all.counting_walk(self.root, self.errors))
                .as_ref()
                .is_none_or(|w| ways[..n].iter().any(|&row| counts(self.all, w, row))),
            None => self.reached.as_ref().is_none_or(runs),
        }
    }

    fn op_lost(&self, op: &str, effect: &str) -> bool {
        // An operation nothing places is no row the search rules on.
        self.lost(
            effect,
            |reach, w, row| reach.site_counts(w, op, row).unwrap_or(false),
            |reached| self.all.site_runs(reached, op, effect),
        )
    }

    fn kind_lost(&self, kind: (&str, Option<&str>), effect: &str) -> bool {
        self.lost(
            effect,
            |reach, w, row| {
                let mut facts = reach.terminals.of_kind(kind);
                facts.any(|r| reach.counts(w, r, row))
            },
            |reached| {
                let mut facts = self.all.terminals.of_kind(kind);
                facts.any(|r| self.all.runs(reached, r.owner, r.terminal.id()))
            },
        )
    }
}

/// The reason that names no check.
pub(crate) fn unexplained() -> Arc<LostTable> {
    Arc::new(LostTable {
        kind: LOST_TABLE,
        detail: "it runs only behind a check of a record's table, and which table the record \
                 holds there is not known"
            .to_string(),
        at: None,
    })
}

/// What a row ends at.
enum Goal<'g> {
    Site(&'g str),
    Kind(&'g str, Option<&'g str>),
    Routine(&'g str),
}

/// A check only a lost table passes: the site it guards, where, and in words.
struct Blocked<'a> {
    routine: &'a str,
    site: &'a str,
    why: Arc<LostTable>,
    /// The routines reached past the site.
    beyond: HashSet<&'a str>,
}

/// The checks of one root that only a lost table passes, found once for all its rows.
struct Reasons<'r, 'a> {
    all: &'r LiteralReach<'a>,
    known: &'r LiteralReach<'a>,
    root: &'a str,
    /// `None`: not searched yet; an empty inner `None`: the search hit its cap.
    blocked: Option<Option<Vec<Blocked<'a>>>>,
    /// The reason of a row no such check accounts for, or of every row past the cap.
    other: Arc<LostTable>,
}

impl<'r, 'a> Reasons<'r, 'a> {
    fn new(all: &'r LiteralReach<'a>, known: &'r LiteralReach<'a>, root: &'a str) -> Self {
        Reasons {
            all,
            known,
            root,
            blocked: None,
            other: unexplained(),
        }
    }

    fn of(&mut self, goal: &Goal<'_>) -> Arc<LostTable> {
        if self.blocked.is_none() {
            let found = self.find();
            if found.is_none() {
                self.other = Arc::new(LostTable {
                    kind: LOST_TABLE,
                    detail: "the search for a route on which every checked record's table is \
                             known stopped at its limit"
                        .to_string(),
                    at: None,
                });
            }
            self.blocked = Some(found);
        }
        let Some(blocked) = self.blocked.as_ref().and_then(Option::as_ref) else {
            return Arc::clone(&self.other);
        };
        let ends_at = |b: &&Blocked<'a>| match goal {
            Goal::Site(s) => {
                b.site == *s
                    || self
                        .all
                        .op_owner
                        .get(*s)
                        .is_some_and(|o| b.beyond.contains(o))
            }
            Goal::Kind(k, r) => self.all.terminals.of_kind((*k, *r)).any(|t| {
                b.beyond.contains(t.owner)
                    || (t.owner == b.routine && [b.site, ""].contains(&t.terminal.id()))
            }),
            Goal::Routine(r) => b.beyond.contains(r),
        };
        let found = blocked.iter().find(ends_at).map(|b| &b.why);
        Arc::clone(found.unwrap_or(&self.other))
    }

    /// Every such check, in visit order, then by site.
    fn find(&self) -> Option<Vec<Blocked<'a>>> {
        if !self.known.flow.usable() {
            return None;
        }
        let tree = self.known.live_tree(self.root)?;
        let mut out = Vec::new();
        let mut done: HashSet<(&str, &str)> = HashSet::new();
        let mut raised: HashSet<(&str, &str)> = HashSet::new();
        for state in &tree.order {
            let (f, b) = (state.0, &state.1);
            for (site, to) in self.known.undecided_raises(f, b) {
                if raised.insert((site, to)) {
                    out.push(self.undecided_raise(f, site, to));
                }
            }
            for (site, to) in self.known.undecided_guards(f, b) {
                if raised.insert((site, to)) {
                    out.push(self.undecided_guard(f, site, to));
                }
            }
            let mut sites: Vec<(&'a str, String, Option<u32>)> = Vec::new();
            // The checks of `f` that no known table passes.
            if let Some((f_key, _)) = self.known.by_stable.get_key_value(f) {
                let r = self.known.by_stable[f_key];
                let ids = r
                    .call_sites
                    .iter()
                    .flat_map(|c| [c.id.as_str(), c.operation_id.as_str()])
                    .chain(r.record_operations.iter().map(|o| o.id.as_str()))
                    .chain(r.operation_sites.iter().map(|o| o.id.as_str()));
                let numbers = self.known.flow.numbers();
                for id in ids {
                    let by_param = self
                        .known
                        .table_reqs_at(f, id)
                        .iter()
                        .find_map(|(j, m, s)| {
                            let held = b.tables.iter().find(|(k, _)| k == j).map(|(_, t)| t)?;
                            violates(held, *m, s, numbers).then(|| (self.words(*m, s), Some(*j)))
                        });
                    let hit = by_param.or_else(|| {
                        let reqs = self.known.guards.get(f)?.get(id)?;
                        reqs.iter().find_map(|(atoms, s)| {
                            let held = eval(atoms, &b.tables, &b.globals)?;
                            let param = atoms.iter().find_map(|a| match a {
                                Atom::Param(j) => Some(*j),
                                _ => None,
                            });
                            violates(&held, true, s, numbers).then(|| (self.words(true, s), param))
                        })
                    });
                    if let Some((words, param)) = hit {
                        sites.push((id, words, param));
                    }
                }
            }
            if sites.is_empty() {
                continue;
            }
            let steps = tree.steps_to(state);
            // The same route in the first search: what it knew on each hop.
            let mut held = vec![Bindings::default()];
            for s in &steps {
                let b = held.last().expect("the root's own");
                let site = s.site.and_then(EdgeSite::guarded);
                held.push(self.all.entered(s.from, s.to, site, s.kind, b, ALL));
            }
            for (site, words, param) in sites {
                let now = held.last().expect("the root's own");
                if !done.insert((f, site)) || self.all.dead_at(f, site, now) {
                    continue;
                }
                let lost = param.and_then(|j| self.lost_on(&steps, &held, j));
                let checker = self.name(f);
                let (detail, at) = match lost {
                    Some((g, at)) => (
                        format!(
                            "it runs only if the record {checker} checks is {words}, and which \
                             table it holds is not known after this statement of {}",
                            self.name(g)
                        ),
                        at,
                    ),
                    None => (
                        format!(
                            "it runs only if the record {checker} checks is {words}, and which \
                             table it holds there is not known"
                        ),
                        self.place(f, None),
                    ),
                };
                out.push(Blocked {
                    routine: f,
                    site,
                    why: Arc::new(LostTable {
                        kind: LOST_TABLE,
                        detail,
                        at,
                    }),
                    beyond: self.beyond(f, site),
                });
            }
        }
        Some(out)
    }

    /// Where on the route the table that parameter `j` of its last routine holds was lost: the
    /// routine, and the statement.
    #[allow(clippy::type_complexity)]
    fn lost_on(
        &self,
        steps: &[super::Step<'a>],
        held: &[Bindings],
        mut j: u32,
    ) -> Option<(&'a str, Option<(String, u32, u32)>)> {
        for (s, b) in steps.iter().zip(held).rev() {
            let site = s.site.and_then(EdgeSite::guarded)?;
            let r = self.all.row_at(s.from, site)?;
            let cs = r.call_sites.iter().find(|c| c.id == site)?;
            let i = self.all.flow.index_of_row(r)?;
            if let Some(at) = self.all.flow.first_lost(i, cs, j, &b.tables, &b.globals) {
                return Some((s.from, self.place(s.from, Some(at))));
            }
            // Not lost here: handed on from the caller's own parameter, or lost at this call.
            match self
                .all
                .flow
                .arg_atoms(i, cs, j)
                .iter()
                .find_map(|a| match a {
                    Atom::Param(p) if b.tables.iter().all(|(k, _)| k != p) => Some(*p),
                    _ => None,
                }) {
                Some(p) => j = p,
                None => {
                    let a = &cs.source_anchor;
                    let at = (a.start_line, a.start_column);
                    return Some((s.from, self.place(s.from, Some(at))));
                }
            }
        }
        None
    }

    /// ENG-1247: the reason when `f` has asked that record itself before `site`: then the doubt is what
    /// `f` is given, and who calls `f` is not looked up.
    fn own_check(&self, f: &str, site: &str, to: &str) -> Option<String> {
        let mut edges = self.all.out.get(f).into_iter().flatten();
        let checked = edges.any(|e| {
            e.0 == to
                && e.1.and_then(EdgeSite::guarded) == Some(site)
                && super::temp::is_checked_before(&*self.all.base, f, e)
        });
        let (name, to) = (self.name(f), self.name(to));
        checked.then(|| {
            format!(
                "it runs through {to} only if {name} is given a record that is not temporary, and al-sem \
                 does not work out here whether it is: {name} leaves first for a temporary record"
            )
        })
    }

    /// The table event `f` raises at `site`, whose subscriber `to` leaves at once for a temporary
    /// record, where nothing says whether this one is (ENG-1026).
    fn undecided_raise(&self, f: &'a str, site: &'a str, to: &'a str) -> Blocked<'a> {
        let row = self.all.row_at(f, site);
        let op = row.and_then(|r| r.record_operations.iter().find(|o| o.id == site));
        let record = op.map_or("the record", |o| o.record_variable_name.as_str());
        let to_name = self.name(to);
        let detail = self.own_check(f, site, to).unwrap_or_else(|| {
            let temporary = crate::program::table_event_guard::EntryExits::TEMPORARY_REC;
            if super::temp::may_leave(&*self.all.base, to, temporary) {
                format!(
                    "it runs only if {to_name} does not leave at once, and al-sem cannot tell whether \
                     it does"
                )
            } else {
                format!(
                    "it runs only if {record} in {} is not temporary, and al-sem cannot tell whether \
                     it is: {to_name} leaves at once for a temporary record",
                    self.name(f),
                )
            }
        });
        let at = op.map(|o| (o.source_anchor.start_line, o.source_anchor.start_column));
        Blocked {
            routine: f,
            site,
            why: Arc::new(LostTable {
                kind: TEMP_BY_CALLER,
                detail,
                at: self.place(f, at),
            }),
            beyond: self.reached_from(vec![to]),
        }
    }

    /// The call or event at `site` of `f` into `to`, which leaves for a temporary record, where
    /// nothing says whether the one it is given is (ENG-1227).
    fn undecided_guard(&self, f: &'a str, site: &'a str, to: &'a str) -> Blocked<'a> {
        let row = self.all.row_at(f, site);
        let at = row.and_then(|r| {
            let calls = r.call_sites.iter().map(|c| (&c.id, &c.source_anchor));
            let ops = r.record_operations.iter();
            let mut sites = calls.chain(ops.map(|o| (&o.id, &o.source_anchor)));
            let (_, a) = sites.find(|(id, _)| *id == site)?;
            Some((a.start_line, a.start_column))
        });
        let to_name = self.name(to);
        let detail = self.own_check(f, site, to).unwrap_or_else(|| {
            format!(
                "it runs only if the record that {} hands to {to_name} is not temporary, and al-sem \
                 cannot tell whether it is: {to_name} leaves first for a temporary record",
                self.name(f),
            )
        });
        Blocked {
            routine: f,
            site,
            why: Arc::new(LostTable {
                kind: TEMP_BY_CALLER,
                detail,
                at: self.place(f, at),
            }),
            beyond: self.reached_from(vec![to]),
        }
    }

    /// The routines reached past `site` of `f`, guards ignored.
    fn beyond(&self, f: &str, site: &str) -> HashSet<&'a str> {
        let edges = self.all.out.get(f).into_iter().flatten();
        let past = edges.filter(|(_, s, _, _)| s.and_then(EdgeSite::guarded) == Some(site));
        self.reached_from(past.map(|e| e.0).collect())
    }

    /// `starts` and every routine they reach, guards ignored.
    fn reached_from(&self, starts: Vec<&'a str>) -> HashSet<&'a str> {
        let mut seen: HashSet<&'a str> = starts.iter().copied().collect();
        let mut q = VecDeque::from(starts);
        while let Some(g) = q.pop_front() {
            for &(to, _, _, _) in self.all.out.get(g).into_iter().flatten() {
                if seen.insert(to) {
                    q.push_back(to);
                }
            }
        }
        seen
    }

    /// The table names of a check, as declared.
    fn words(&self, must_be_in: bool, set: &[String]) -> String {
        let names: Vec<String> = set
            .iter()
            .map(|t| {
                use al_syntax::IdentifierFoldExt as _;
                let end = crate::program::body::features::NAMESPACE_END;
                let t = t.split_once(end).map_or(t.as_str(), |(_, name)| name);
                let mut declared: Vec<&str> = self
                    .all
                    .tables_by_id
                    .values()
                    .map(|x| x.name.as_str())
                    .filter(|n| n.fold_identifier() == t)
                    .collect();
                declared.sort_unstable();
                format!("\"{}\"", declared.first().copied().unwrap_or(t))
            })
            .collect();
        let names = names.join(" or ");
        if must_be_in {
            names
        } else {
            format!("not {names}")
        }
    }

    fn name(&self, stable: &str) -> String {
        self.all
            .by_stable
            .get(stable)
            .map_or_else(|| stable.to_string(), |r| r.name.clone())
    }

    /// A 0-based position in `stable`'s file (its own start when none is given), as printed.
    fn place(&self, stable: &str, at: Option<(u32, u32)>) -> Option<(String, u32, u32)> {
        let a = &self.all.by_stable.get(stable)?.source_anchor;
        let (l, c) = at.unwrap_or((a.start_line, a.start_column));
        Some((a.source_unit_id.to_string(), l + 1, c + 1))
    }
}
