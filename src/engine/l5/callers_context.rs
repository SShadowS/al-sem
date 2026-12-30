//! **Callers' context** (agent-tasks design §6, milestone A): the three prove
//! questions that look UP at a routine's callers, for an agent about to ADD a
//! `Commit()`, an `Error(...)` or UI to routine R. The six older prove
//! questions ask about R's **existing effects** (what R and its callees
//! already do); these ask about the context R runs in.
//!
//! - [`CallersQuestion::PendingWrites`] (`callers-have-pending-writes`): may
//!   some caller have a database write pending (written, not yet committed,
//!   in the same transaction) when R runs?
//! - [`CallersQuestion::InterceptErrors`] (`callers-intercept-errors`): may an
//!   error raised in R be intercepted by a caller before it ends the run?
//! - [`CallersQuestion::NonInteractive`] (`callers-may-run-noninteractive`):
//!   may R run in a session where no user can answer UI?
//!
//! Each walks R's reverse cone over the sited graph ([`reverse::walk_multi`],
//! R0) with its own [`ConeVisitor`]: the visitor's `step` evaluates every
//! reverse edge `caller C --site s--> R'` against C's body facts in the model
//! (the site found by its anchor), and decides whether the walk goes on above
//! C. Answers are `yes` (a path exists in the static graph: a may-answer),
//! `no` (the whole cone was seen and nothing blocks it), or `unknown` with the
//! blocking reasons. There is no "safe" verdict.
//!
//! # Pending writes (§6.3)
//!
//! At each edge the caller's [`sites_before_may`] (the same tree walk
//! the transaction spans use) gives the sites of C that may run before s:
//! earlier statements, the conditions on the way down, only the branch that
//! holds s, a loop's whole body (an earlier iteration). A physical write
//! among them (its own, or a callee's cone write) is a `pending-write`
//! witness. A `Commit()` statement before s ends the walk above C on that path
//! (what ran before it is committed), unless a `CommitBehavior::Ignore` may
//! reach C: then what lies above is a candidate only (ENG-1095). A checked
//! `Codeunit.Run` (its own transaction) and a background start (a new session)
//! end it too. A trigger of a report or XMLport runs beside the object's other
//! triggers and column expressions, once per row: when one of them may write,
//! there is no `no` (ENG-1095). A trigger
//! edge from a write on a physical record is an `inside-write` witness; on a
//! temporary record it proves nothing. Above a publisher, the other
//! subscribers of the same event run in an unknown order: their cone writes
//! count (an over-approximation), but for an isolated event they only block a
//! `no` ([`isolated_event`], ENG-452). A commit inside a callee before s does not
//! clear (keeps `no` sound). A TryFunction caller is not modelled (writes in
//! a try function follow a server setting): it blocks `no`, on its own row.
//! A caller the tree walk cannot place s in (no tree, s not found, no body
//! facts) blocks `no` (`order-unknown`).
//!
//! # Intercepted errors (§6.4)
//!
//! An error crosses an edge `C --s--> R'` as: `catch-and-return-false` when
//! R' is a TryFunction and s's result is consumed (a TryFunction called as a
//! statement is an ordinary call; an error while evaluating the call's
//! arguments happens in the caller, a different edge), or when s is a checked
//! `Codeunit.Run` (its own transaction is rolled back); `asserterror` when s
//! is under `asserterror`; `collectible` when C carries
//! `[ErrorBehavior(ErrorBehavior::Collect)]` (only errors raised as
//! collectible are collected; the walk goes on, since an ordinary error is
//! not); `isolated-event` when the edge is an event dispatch from the
//! publisher of an isolated event (`[IntegrationEvent(_, _, true)]`,
//! `[BusinessEvent(_, true)]`, `[InternalEvent(_, true)]`, source or symbols):
//! the platform runs each subscriber in its own transaction and rolls it back
//! on an error, and the publisher goes on (Microsoft Learn, "Isolated events
//! in AL"). That trap does not hold when the raising transaction has a write
//! pending or during an install or upgrade, so the walk goes on above the
//! publisher; otherwise it propagates. **A TryFunction does not roll back the
//! database changes made before the error** (Microsoft, "Handling errors
//! using Try methods"); nothing here says it does. A trap does not cross a
//! session or task boundary: a background start ends the path.
//!
//! Pages (ENG-322): who catches an error raised in a page's code was measured in the web client
//! (BC 28.4), and [`Visitor::past_page_code`] is that table. An error of `OnInit` reaches the code that
//! called `RunModal` or `Page.Run`, one of `OnOpenPage` only the code that called `RunModal` (and, in a
//! test, an `asserterror` on `Page.Run`); one of
//! an action, `OnQueryClosePage`, `OnClosePage` or a step of the user ([`user_step`]) reaches the user
//! and no code (measured under a TryFunction, and those three and `OnAfterGetRecord` also under a checked
//! `Codeunit.Run`). That holds also where the page's own code calls `Update` or `Close` in a trap: the
//! client runs these triggers only after the calling code has ended (ENG-1097). A test session runs the
//! closing ones inside `Close`, so it can catch more. All that is a plain error; one raised as a
//! collectible `ErrorInfo` may reach a collecting procedure that opened the page: undecided where one opens
//! it itself, named as the condition of a `no` where the user went on from a page in between
//! ([`Visitor::collecting_openers`], ENG-1122). Other page code blocks a `no`, and so does a loaded
//! test that may take the page. A `no` says that it is about the client.
//!
//! An app that is loaded without source may open a page in a trap by its number, which no symbol shows
//! (ENG-1099). Where our code hands the number on (`Mgt.TryOpen(Page::X)`), that blocks a `no`;
//! elsewhere the `no` names the app as an assumption ([`UNREAD_APP_OPENS_PAGE`]). Known limit: a
//! codeunit or report number handed to such an app isn't followed (ENG-1131).
//!
//! # Non-interactive (§6.5)
//!
//! Independent of a UI kind. A path is a witness when it reaches an entry no
//! user answers: an API page or API query, a web-service or job-queue root (from
//! `roots.config.json`), an install or upgrade codeunit, or a codeunit a
//! static `StartSession`/`TaskScheduler.CreateTask`/`EnqueueBackgroundTask`
//! starts (the target of a [`Boundary::Background`] site, F3: R0 reports it
//! as a `background-start` entry, placed at its first start site). A start
//! whose codeunit is not a literal has no such site; it blocks `no`
//! (`unresolved-background-target`). A background start resets the session
//! context: the run below it is non-interactive whatever started it, and the
//! walk does not go above the starter (no question here does: the starter's
//! pending writes, traps and UI are another session's). A call inside the
//! then-branch of `if GuiAllowed then` is not followed (no witness through
//! it); a condition that mentions `GuiAllowed` in another shape keeps the
//! witness and is listed. An entry above a check that ends a run without a
//! user (`if not GuiAllowed() then exit;`) blocks `no` and is no witness
//! ([`gui_checks`]). Guards are read from the revision's pinned bytes
//! ([`crate::engine::resident::guards::site_guards`], M0-3), only for callers
//! that mention `GuiAllowed`, so no per-site fact is added to the model.
//! Tests are not witnesses (a test session handles UI with handlers); they
//! are counted apart.
//!
//! # Common blockers of `no`
//!
//! Hidden callers in the cone, `OnlyOpen` ancestors (a hub), external
//! ancestors (apps that depend on the workspace may call them; off with
//! `assumeNoDependents`, which is its own flag, not `closedWorld`), a walk
//! limit, and a caller whose body facts are not in the model.

use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::engine::l4::cone_derived::ConeDerivedStore;
use crate::engine::l5::full_summary::FullRoutineSummary;
use crate::engine::l5::pending_writes::{
    Before, ForwardSites, Handed, PendingCtx, UnknownCode, commit_sites, pending_of, sites_before,
    sites_before_may, statement_site, unknown_at, written_through_arguments,
};
use crate::engine::l5::prove::{BlockerAnchor, ProveAnswer, ProveBlocker};
use crate::engine::l5::traps::{
    TrapCallee, TrapKind, call_trap, checked_run, is_checked_run, is_try_function,
};
use crate::engine::l5::ui_call::{WindowCall, window_call};
use crate::engine::root_classification::{RootClassification, root_kind_bit};
use crate::program::body::features::{PCallSite, PCallee};
use crate::program::impact_graph::SitedGraph;
use crate::program::impact_graph::project::{Conf, Hub, Key};
use crate::program::impact_graph::reverse::{
    ConeVisitor, EntryKind, ExternalWhy, HiddenChannel, Limit, NodeIx, SiteIx, Tier, Via,
    WalkOptions, WalkScratch, WalkState, config_entries, published_kinds, runs_with, walk_multi,
};
use crate::program::impact_graph::sited::{Anchor, Boundary, RECORD_OPS, flag};
use crate::program::model::calls::CallTarget;
use crate::program::model::event_param_temp::event_param_names_match;
use crate::program::model::workspace::{Model, ModelObject, ModelRoutine};
use crate::program::resolve::background::{Starter, starter_of_site};

/// The three questions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallersQuestion {
    PendingWrites,
    InterceptErrors,
    NonInteractive,
}

impl CallersQuestion {
    /// The question's id, as `alsem prove` takes it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            CallersQuestion::PendingWrites => "callers-have-pending-writes",
            CallersQuestion::InterceptErrors => "callers-intercept-errors",
            CallersQuestion::NonInteractive => "callers-may-run-noninteractive",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<CallersQuestion> {
        [
            CallersQuestion::PendingWrites,
            CallersQuestion::InterceptErrors,
            CallersQuestion::NonInteractive,
        ]
        .into_iter()
        .find(|q| q.id() == text)
    }

    /// The `yes` headline's tail.
    fn yes_text(self) -> &'static str {
        match self {
            CallersQuestion::PendingWrites => {
                "a caller may have a database write pending when it runs"
            }
            CallersQuestion::InterceptErrors => "a caller may intercept an error raised in it",
            CallersQuestion::NonInteractive => "it may run where no user can answer UI",
        }
    }

    fn no_text(self) -> &'static str {
        match self {
            CallersQuestion::PendingWrites => "no caller has a database write pending when it runs",
            CallersQuestion::InterceptErrors => "every path propagates an error to its entry",
            CallersQuestion::NonInteractive => "every entry that reaches it is interactive",
        }
    }
}

/// One witness: the decisive site and how it reaches R.
#[derive(Clone, Debug)]
pub struct Witness {
    /// `pending-write`, `inside-write`, `catch-and-return-false`,
    /// `asserterror`, `collectible`, `isolated-event`,
    /// `non-interactive-entry`.
    pub kind: &'static str,
    /// What it is, in words (`Modify on "Customer"`, `checked Codeunit.Run`).
    pub detail: String,
    /// The human line's text when it differs from `detail` (a
    /// non-interactive entry: the entry and where it is started, without
    /// the legacy kind words `detail` keeps for JSON).
    pub words: Option<String>,
    /// The decisive site (the pending write, the trap, the entry), 1-based.
    pub file: Option<String>,
    pub line: Option<u32>,
    /// The entry kind, for a non-interactive entry.
    pub entry: Option<&'static str>,
    /// TLS-55: that entry's own kind word (`vocab::entry_word`), which the
    /// human line prints (`entry` is the context's legacy key).
    pub entry_word: Option<&'static str>,
    pub hops: u32,
    pub tier: Tier,
    /// From the witness's caller down to R: each routine with the site it
    /// leaves at.
    pub path: Vec<PathHop>,
    /// The witness holds only when a caller passes a physical record.
    pub caller_dependent: bool,
    /// ENG-382: unknown code may have ended the transaction the write is in (the
    /// [`UNCERTAIN`] path bit, or unknown code in the frame after it): a candidate.
    pub after_unknown_code: bool,
    /// ENG-382 (design §6): the conditions around the witness: its decisive write, its site
    /// and each site of its path down to R, as `(file, guard)`. Not evaluated.
    pub guards: Vec<(String, crate::engine::resident::guards::Guard)>,
}

/// One hop of a witness path.
#[derive(Clone, Debug)]
pub struct PathHop {
    pub display: String,
    pub stable_id: Option<String>,
    /// Where it leaves toward the next hop (1-based); `None` for R itself
    /// and for an edge no call site makes.
    pub file: Option<String>,
    pub line: Option<u32>,
    /// The edge's boundary into the next hop (`sync`, `run`, `event`,
    /// `trigger`, `lifecycle`, `test`, `open`, `by-build`); `None` for R.
    pub boundary: Option<&'static str>,
    /// The hub kind (§8.1 words) when this hop is a hub: an unresolved
    /// dispatch the graph stands for with one node.
    pub hub: Option<String>,
}

/// One question's answer.
#[derive(Clone, Debug)]
pub struct CallersAnswer {
    pub question: CallersQuestion,
    pub answer: ProveAnswer,
    /// The first [`MAX_WITNESSES`] witnesses, nearest first.
    pub witnesses: Vec<Witness>,
    pub witness_count: usize,
    /// Of [`Self::witness_count`], those whose path uses an open site (a
    /// hub): listed after the others, never a `yes` alone.
    pub open_witness_count: usize,
    /// ENG-382: of [`Self::open_witness_count`], those after unknown code (it may have ended
    /// the transaction).
    pub uncertain_witness_count: usize,
    /// At most [`BLOCKER_SAMPLES`] per kind; [`Self::blocked_counts`] has
    /// every kind's full count.
    pub blocked_by: Vec<ProveBlocker>,
    pub blocked_counts: BTreeMap<&'static str, usize>,
    /// Entries by kind: those reached with a write pending (pending writes),
    /// reached with no trap (intercepted errors), or non-interactive ones
    /// (non-interactive). Distinct entry nodes per kind.
    pub entries: BTreeMap<&'static str, usize>,
    /// The same entries in the §8.1 words (output validation V2): by entry
    /// kind for pending writes and intercepted errors, by execution context
    /// for non-interactive; split by whether the entry was reached only over
    /// a hub (`true`: a candidate) or not (`false`). Distinct entry nodes per
    /// word, so two legacy kinds that name one word count a node once.
    pub entry_words: BTreeMap<(bool, &'static str), usize>,
    /// Intercepted errors: the nearest route from an entry down to R with no
    /// trap on it (printed with `detail`, F79): its tier and hops.
    pub uncaught_route: Option<(Tier, u32, Vec<PathHop>)>,
    /// Paths the walk stopped on, by reason (`commit`, `checked-run`,
    /// `background-start`, `try-function`, `checked-run-trap`, `asserterror`,
    /// `gui-allowed`).
    pub stopped: BTreeMap<&'static str, usize>,
    /// `CommitBehavior`/`InherentCommitBehavior` rows on the paths.
    pub commit_behavior: Vec<String>,
    /// TryFunction callers met (pending writes).
    pub try_function_callers: Vec<String>,
    /// TryFunction calls whose result is discarded: ordinary calls.
    pub not_intercepted: Vec<String>,
    /// Test entries reached (non-interactive: UI needs a handler in each).
    pub test_entries: usize,
    /// Guards that mention GuiAllowed in a shape not recognized.
    pub unrecognized_guards: Vec<String>,
    /// `assumeNoDependents` was given.
    pub assume_no_dependents: bool,
    /// ENG-322: a `no` assumes that this code, which the analysis cannot see, does not catch the
    /// error; empty when it assumes nothing of the kind. [`COLLECTS_ABOVE`] is code that it does see:
    /// only the user's way to the page is not known.
    pub unseen_code: Vec<UnseenCode>,
    /// ENG-322: a `no` that rests on what a page's code does in the client ([`CLIENT_USER_ONLY`]).
    pub client_user_only: bool,
    /// Of the `external-callers`, how many are a page another app may open (ENG-322).
    pub external_pages: usize,
    pub states: usize,
    pub nodes: usize,
    /// Round-2 G24: the distinct direct callers the walk analyzed (the
    /// nodes it reached one hop up from the roots).
    pub direct_callers: usize,
    /// ENG-1095: what a `no` assumes about `CommitBehavior::Ignore`; empty when it is firm.
    pub commit_assumptions: Vec<CommitAssumption>,
}

/// The fold note of a witness list (round-3 c02): `detail` (in `detail`'s
/// words) lists the `kept_hidden` kept ones with their paths; the
/// `counted` others are counted, not kept, so nothing lists them
/// (`--detail lists 2 more; 12 only counted`).
fn more_words(kept_hidden: usize, counted: usize, detail: &str) -> String {
    // Short: c02's answer has a size ratchet.
    match (kept_hidden, counted) {
        (0, c) => format!("{c} only counted"),
        (k, 0) => format!("{detail} lists {k} more"),
        (k, c) => format!("{detail} lists {k} more; {c} only counted"),
    }
}

/// Witnesses kept per answer.
pub const MAX_WITNESSES: usize = 20;
/// Blockers kept per kind.
pub const BLOCKER_SAMPLES: usize = 5;
/// Witnesses through an open site kept per answer.
pub const OPEN_WITNESSES: usize = 3;

/// ENG-1026, ENG-78: what a write that a summary leaves out is on (`pending_writes::hides_a_write`).
const HIDDEN_WRITE: &str = "a record that may be temporary or in another build only (handed to an \
                            interface, in a body that `#if` splits, or with an `#if` inside a statement)";

/// What a walk reads.
pub struct CallersCx<'a> {
    /// ENG-1026: the record that a routine's callers hand its parameter. A caller outside the
    /// program is the walk's own blocker.
    pub(crate) handed: crate::engine::l5::pending_writes::PassedTo<'a>,
    /// ENG-1281: whether each caller seen hands that parameter a stored record.
    pub(crate) only_physical: &'a dyn Fn(&str, u32) -> bool,
    pub model: &'a Model,
    pub g: &'a SitedGraph,
    pub summaries: &'a HashMap<String, FullRoutineSummary>,
    pub cone_derived: &'a ConeDerivedStore,
    /// The pinned read: guard texts and the roots.config presence. `None`
    /// reads no guard (every GuiAllowed shape counts as unrecognized).
    pub inputs: Option<&'a crate::program::inputs::WorkspaceInputs>,
    pub assume_no_dependents: bool,
    pub cancel: Option<&'a dyn Fn() -> bool>,
    /// ENG-382: the model's unknown code ([`UnknownCode::kept`]), read by the pending
    /// writes question (unknown code may commit); `None` reads none.
    pub(crate) unknown: Option<&'a UnknownCode<'a>>,
    /// The model's routine names with no app label (`RoutineNames::new(model, &[])`), built
    /// once by the caller and shared by every answer it asks.
    pub names: &'a crate::engine::l5::routine_rollup::RoutineNames<'a>,
    /// ENG-322: kept with the model's detector run ([`PageOpeners`]).
    pub(crate) page_openers: &'a [std::sync::OnceLock<PageOpeners>; 2],
    pub(crate) sure_writes: &'a SureWrites,
}

/// ENG-1235: [`Visitor::surely_writes`], by routine id and table. It hangs on the model,
/// its graph and the detector run, never on the question or a caller, so it is kept with that run.
#[derive(Default)]
pub(crate) struct SureWrites(std::sync::Mutex<HashMap<(String, String), bool>>);

impl SureWrites {
    /// A server that nobody edits on keeps one model for days, and each new question can add entries. The limit
    /// is there so that the store can't grow without end; what it held is only worked out again.
    const MOST: usize = 30_000;

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), bool>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, key: &(String, String)) -> Option<bool> {
        self.map().get(key).copied()
    }

    /// A full store starts anew: what it held is only worked out again.
    fn keep(&self, key: (String, String), sure: bool) {
        let mut map = self.map();
        if map.len() >= Self::MOST {
            map.clear();
        }
        map.insert(key, sure);
    }
}

/// The ext bit: a write is pending on this path (pending writes).
const PENDING: u8 = 1;
/// The ext bit (pending writes, ENG-382 design §4.1): unknown code ran on this path after
/// its caller frames, so it may have ended the transaction they opened: a write found above
/// is a candidate, never a firm witness.
///
/// For intercepted errors (ENG-322): the path passed a page opened in a way the walk cannot read,
/// so a trap found above blocks a `no` and is no witness.
const UNCERTAIN: u8 = 2;
/// The ext bit (intercepted errors, ENG-322; [`PENDING`]'s bit, which that question lacks): the
/// path passed from a page's code to whoever opens the page. A way over a hub past it says
/// nothing by itself: only a trap on it does.
const PAGE: u8 = 1;
/// The ext bit (intercepted errors, ENG-322; [`CANDIDATE`]'s bit): on the page itself, the error
/// is one that only `RunModal` hands to its caller, not `Page.Run` (but to an `asserterror` there).
const MODAL_ONLY: u8 = 4;
/// The ext bit (intercepted errors, ENG-322): every page on the path was passed from its
/// `OnOpenPageEvent`, none from a trigger of its own.
const PAGE_EVENT: u8 = 8;
/// The ext bit (intercepted errors, ENG-322; [`LATER`]'s bit): the last page was passed so.
const LAST_BY_EVENT: u8 = 16;
/// The ext bit (pending writes, sol rebase review P2): a write found on this path is only a
/// candidate (unknown code after it may have ended it), while the frames above are still firm
/// on some path (no may-clear on every path, no Commit): the walk keeps looking above for a
/// firm write. Its entries count as candidates ([`pending_any`]).
const CANDIDATE: u8 = 4;
/// The ext bit (pending writes, ENG-953): a routine below may leave with a write open that ran
/// after the call toward R, or in another branch. Nothing for the first run; where a loop above
/// runs the call again, that write may still be open.
const LATER: u8 = 16;
/// In [`SiteEval::bits`] only: the frame answered for [`LATER`] itself, so the walk drops
/// what it carried. A site with no body to read (a hub, an object, an event's dispatch) lets it through.
const LATER_READ: u8 = 32;
/// Whether a write, firm or candidate, is pending on a path with `ext`.
fn pending_any(ext: u8) -> bool {
    ext & (PENDING | CANDIDATE) != 0
}
/// The blocker of [`Visitor::stopped_commits`].
const STOPPED_COMMIT: &str = "its Commit before the call may do nothing";
/// The blocker of [`Visitor::called_commits`].
const CALLED_COMMIT: &str = "a procedure it calls before the site commits";
/// The ext bit: the path passed an unrecognized GuiAllowed guard.
const UNRECOGNIZED: u8 = 1;
/// The ext bit (without a user, ENG-432): the path passed a check that such a run does not get past.
const PAST_GUI_CHECK: u8 = 4;

/// The model's lookups, built once per answer.
struct Index<'a> {
    by_stable: HashMap<&'a str, Vec<&'a ModelRoutine>>,
    by_id: HashMap<&'a str, &'a ModelRoutine>,
    objects: HashMap<&'a str, &'a ModelObject>,
    collided: HashSet<&'a str>,
    /// Per node, its model rows (cached).
    rows: std::cell::RefCell<HashMap<NodeIx, Vec<&'a ModelRoutine>>>,
    /// Per node, its name ([`Self::display`], cached).
    displays: std::cell::RefCell<HashMap<NodeIx, String>>,
    /// Forward sites per node: `fwd_sites[fwd_off[n]..fwd_off[n + 1]]`.
    fwd_off: Vec<u32>,
    fwd_sites: Vec<u32>,
    /// The one routine display (output validation V3, §2.1, §2.2).
    names: &'a crate::engine::l5::routine_rollup::RoutineNames<'a>,
    model: &'a Model,
    /// [`Self::calls_of`] by caller row id, built on first use.
    calls_from: std::cell::OnceCell<HashMap<&'a str, Vec<(&'a str, &'a str)>>>,
    /// ENG-873: the subscribers a caller row's record operations run, by caller row id, built on
    /// first use.
    table_events_from: std::cell::OnceCell<HashMap<&'a str, Vec<RaisedEvent<'a>>>>,
    /// Per routine id, its cone's physical write ops by table
    /// (`CodeCone::physical_table_write_ops_of`), built on first read for this
    /// answer: every witness asks it again for the same callees.
    write_ops: std::cell::RefCell<HashMap<String, std::rc::Rc<WriteOps>>>,
    /// ENG-452: the events [`Self::isolated_in_every_build`] holds, built on first use.
    isolated_events: std::cell::OnceCell<HashSet<String>>,
}

/// One subscriber of a table event that a record operation raises.
struct RaisedEvent<'a> {
    /// The operation's id, or the call-site id of the import that holds it.
    site: &'a str,
    to: &'a str,
    event: Option<&'a crate::program::model::calls::TableEventMeta>,
    /// ENG-1227: some build hands it a copy of the record, so what it does there is not certain.
    open: bool,
}

type WriteOps = std::collections::BTreeMap<String, Vec<&'static str>>;

/// How many routines [`Index::deep_write_site`] visits at most.
const DEEP_SITE_VISITS: usize = 20_000;

/// `r`'s own first physical `op` on `table` (not known temporary): its file
/// and 1-based line.
fn own_write_site(r: &ModelRoutine, table: &str, op: &str) -> Option<(String, u32)> {
    r.record_operations
        .iter()
        .filter(|o| o.table_id.as_deref() == Some(table))
        .filter(|o| o.op.eq_fold_identifier(op))
        .filter(|o| !crate::program::body::features::temp_state_suppresses(o.temp_state.get(r)))
        .min_by_key(|o| (o.source_anchor.start_line, o.source_anchor.start_column))
        .map(|o| {
            (
                o.source_anchor.source_unit_id.to_string(),
                o.source_anchor.start_line + 1,
            )
        })
}

/// ENG-949: `c` writes IsolatedStorage, by the shared rule.
fn store_write_site(c: &PCallSite) -> bool {
    crate::engine::l4::capability_cone::isolated_storage_site_op(c)
        .is_some_and(crate::engine::l4::cone_derived::store_op_may_leave_write_pending)
}

impl<'a> Index<'a> {
    /// `id`'s cone's physical write ops by table, from this answer's memo.
    fn write_ops(&self, cone_derived: &ConeDerivedStore, id: &str) -> std::rc::Rc<WriteOps> {
        if let Some(m) = self.write_ops.borrow().get(id) {
            return m.clone();
        }
        let m = std::rc::Rc::new(cone_derived.code_only().physical_table_write_ops_of(id));
        self.write_ops
            .borrow_mut()
            .insert(id.to_string(), m.clone());
        m
    }

    /// The model's calls with one known target from the rows whose id is `from` (`#if` copies can
    /// share one): each call's site or operation id and its target's id, in the model's order.
    fn calls_of(&self, from: &str) -> &[(&'a str, &'a str)] {
        let calls = self.calls_from.get_or_init(|| {
            let mut m: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
            for e in self.model.calls.kept_edges() {
                match &e.target {
                    CallTarget::One(to) => m
                        .entry(e.from.as_str())
                        .or_default()
                        .push((e.callsite_id.as_str(), to)),
                    CallTarget::OneOf { .. } | CallTarget::NotKnown => {}
                }
            }
            m
        });
        calls.get(from).map_or(&[], Vec::as_slice)
    }

    /// r3 H4 (c06): where a callee's cone performs `op` on `table`: the
    /// nearest routine (breadth first over the resolved calls, `callee`
    /// itself first) whose own physical record operation it is, and that
    /// operation's first site (`file`, 1-based line). r3 §7 R3 (p09): when
    /// the resolved calls reach none (the write sits behind an event, a
    /// trigger or an object run, as the cone follows them), the same search
    /// over the sited graph's may-execute edges from the callee's nodes,
    /// into routines whose cone performs the write only (an unguided search
    /// on CDO passed 20,000 nodes before reaching p09's write).
    /// `None` when neither finds one within [`DEEP_SITE_VISITS`] routines.
    fn deep_write_site(
        &self,
        cx: &CallersCx<'_>,
        callee: &str,
        table: &str,
        op: &str,
    ) -> Option<(String, u32)> {
        let start = self.by_id.get(callee)?;
        let mut seen: HashSet<&str> = HashSet::new();
        let mut queue: std::collections::VecDeque<&str> = std::collections::VecDeque::new();
        seen.insert(start.id.as_str());
        queue.push_back(start.id.as_str());
        while let Some(id) = queue.pop_front() {
            if let Some(site) = self
                .by_id
                .get(id)
                .and_then(|r| own_write_site(r, table, op))
            {
                return Some(site);
            }
            // ENG-835: a routine whose calls the model does not keep (dependency code) has none
            // here, so this search stops there; the sited-graph search below covers it. It only
            // finds a place to show: none found leaves the answer as it is.
            for &(_, to) in self.calls_of(id) {
                if seen.len() >= DEEP_SITE_VISITS {
                    queue.clear();
                    break;
                }
                if seen.insert(to) {
                    queue.push_back(to);
                }
            }
        }
        // The sited graph: every edge kind the cone follows, entering only
        // a routine whose own cone still performs the write (a node with no
        // model row, an object or a hub, is passed through).
        let g = cx.g;
        let cone_writes = |r: &ModelRoutine| {
            self.write_ops(cx.cone_derived, &r.id)
                .get(table)
                .is_some_and(|ops| ops.iter().any(|o| o.eq_fold_identifier(op)))
        };
        let mut seen: HashSet<NodeIx> = HashSet::new();
        let mut queue: std::collections::VecDeque<NodeIx> = std::collections::VecDeque::new();
        for n in g.nodes_with_stable_id(&start.stable_routine_id) {
            if seen.insert(n) {
                queue.push_back(n);
            }
        }
        while let Some(n) = queue.pop_front() {
            if let Some(site) = self
                .rows_of(g, n)
                .into_iter()
                .find_map(|r| own_write_site(r, table, op))
            {
                return Some(site);
            }
            for &s in self.sites_from(n) {
                let to = g.sites()[s as usize].to;
                if seen.contains(&to) {
                    continue;
                }
                let rows = self.rows_of(g, to);
                if !rows.is_empty() && !rows.iter().any(|r| cone_writes(r)) {
                    continue;
                }
                if seen.len() >= DEEP_SITE_VISITS {
                    return None;
                }
                seen.insert(to);
                queue.push_back(to);
            }
        }
        None
    }
    fn new(
        model: &'a Model,
        g: &SitedGraph,
        names: &'a crate::engine::l5::routine_rollup::RoutineNames<'a>,
    ) -> Index<'a> {
        let mut by_stable: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
        let mut by_id: HashMap<&str, &ModelRoutine> = HashMap::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut collided: HashSet<&str> = HashSet::new();
        for r in &model.workspace.routines {
            if !r.stable_routine_id.is_empty() {
                by_stable.entry(&r.stable_routine_id).or_default().push(r);
            }
            if !seen.insert(&r.id) {
                collided.insert(&r.id);
            }
            // Class P: the LAST row of an id.
            by_id.insert(&r.id, r);
        }
        let objects = model
            .workspace
            .objects
            .iter()
            .map(|o| (o.id.as_str(), o))
            .collect();
        let n = g.node_count();
        let mut count = vec![0u32; n + 1];
        // ENG-1222: a possible call is no known one; the walk leaves it out too.
        let known = |i: usize| !g.has_hub_beside(i as u32);
        for (_, s) in g.sites().iter().enumerate().filter(|&(i, _)| known(i)) {
            count[s.from as usize + 1] += 1;
        }
        for i in 0..n {
            count[i + 1] += count[i];
        }
        let mut fill = count.clone();
        let mut fwd_sites = vec![0u32; g.site_count()];
        for (i, s) in g.sites().iter().enumerate().filter(|&(i, _)| known(i)) {
            let at = &mut fill[s.from as usize];
            fwd_sites[*at as usize] = i as u32;
            *at += 1;
        }
        Index {
            by_stable,
            by_id,
            objects,
            collided,
            rows: Default::default(),
            displays: Default::default(),
            fwd_off: count,
            fwd_sites,
            names,
            model,
            calls_from: std::cell::OnceCell::new(),
            table_events_from: std::cell::OnceCell::new(),
            write_ops: Default::default(),
            isolated_events: Default::default(),
        }
    }

    /// ENG-873: from the model's edges, not the graph's: they are narrowed already to the
    /// validated field, and leave out a subscriber that exits on a temporary record or on
    /// `RunTrigger` false where the operation proves it. Kept callers only (a cut store).
    fn table_events_of(&self, row: &str) -> &[RaisedEvent<'a>] {
        self.table_events_from
            .get_or_init(|| {
                let mut out: HashMap<&str, Vec<RaisedEvent<'_>>> = HashMap::new();
                for e in self.model.calls.kept_edges() {
                    if e.dispatch_kind != crate::program::model::taxonomy::DispatchKind::TableEvent
                    {
                        continue;
                    }
                    let (to, open) = match &e.target {
                        CallTarget::One(to) => (std::slice::from_ref(to), false),
                        CallTarget::OneOf { ids, .. } => (ids.as_slice(), true),
                        CallTarget::NotKnown => continue,
                    };
                    // An XmlPort import's own insert or modify runs at the import.
                    let site =
                        crate::program::model::program_calls::dataset_op_callsite(&e.callsite_id)
                            .unwrap_or(&e.callsite_id);
                    let event = e.table_event.as_ref();
                    out.entry(&e.from)
                        .or_default()
                        .extend(to.iter().map(|to| RaisedEvent {
                            site,
                            to,
                            event,
                            open,
                        }));
                }
                out
            })
            .get(row)
            .map_or(&[], Vec::as_slice)
    }

    fn sites_from(&self, n: NodeIx) -> &[u32] {
        let (a, b) = (
            self.fwd_off[n as usize] as usize,
            self.fwd_off[n as usize + 1] as usize,
        );
        &self.fwd_sites[a..b]
    }

    /// The model rows of node `n` (several for a collided or `#if` id).
    fn rows_of(&self, g: &SitedGraph, n: NodeIx) -> Vec<&'a ModelRoutine> {
        if let Some(r) = self.rows.borrow().get(&n) {
            return r.clone();
        }
        let rows = g
            .stable_id(n)
            .and_then(|id| self.by_stable.get(id.as_str()).cloned())
            .unwrap_or_default();
        self.rows.borrow_mut().insert(n, rows.clone());
        rows
    }

    /// The row of `n` that holds `unit` (the site's file), else its first.
    fn row_for(&self, g: &SitedGraph, n: NodeIx, unit: Option<&str>) -> Option<&'a ModelRoutine> {
        let rows = self.rows_of(g, n);
        unit.and_then(|u| {
            rows.iter()
                .copied()
                .find(|r| same_unit(&r.source_anchor.source_unit_id, u))
        })
        .or_else(|| rows.first().copied())
    }

    /// A table's name for the text (`Table "Sales Header"`), from its model
    /// object id; the id itself when the model has no such object.
    fn table(&self, id: &str) -> String {
        use crate::engine::l5::routine_rollup::format_object;
        // Round-2 G41: a table the model holds by its table id
        // (`<app>/table/<number>`, the write's own key) is named, never
        // printed by number and app guid.
        // A dependency table prints its number (§2.2).
        if !self.objects.contains_key(id)
            && let Some(t) = self
                .model
                .workspace
                .tables
                .iter()
                .find(|t| t.id == id && !t.is_extension_stub)
        {
            let own = self
                .model
                .primary_app
                .as_ref()
                .is_some_and(|p| p.app_guid.eq_ignore_ascii_case(&t.app_guid));
            return format_object("Table", &t.name, (!own).then_some(t.table_number));
        }
        match self.objects.get(id) {
            Some(o) => format_object(&o.object_type, &o.name, None),
            // `<app guid>/<kind>/<number>`: a dependency object the model
            // holds no row for.
            None => match id.split('/').collect::<Vec<_>>()[..] {
                [app, kind, number] => {
                    let mut k = kind.to_string();
                    if let Some(c) = k.get_mut(0..1) {
                        c.make_ascii_uppercase();
                    }
                    format!("{k} {number} (app {app})")
                }
                _ => id.to_string(),
            },
        }
    }

    /// A node as every line names it: the one routine display (V3 §2.1,
    /// no caption) from its model row, else the graph node's declared names
    /// (§2.2), else its key.
    fn display(&self, g: &SitedGraph, n: NodeIx) -> String {
        use crate::engine::l5::routine_rollup::{format_routine, graph_display};
        if let Some(d) = self.displays.borrow().get(&n) {
            return d.clone();
        }
        let d = match self.rows_of(g, n).first() {
            Some(r) => format_routine(&self.names.parts_of(r), false),
            None => graph_display(g, n, Some(self.model)).unwrap_or_else(|| g.display(n)),
        };
        self.displays.borrow_mut().insert(n, d.clone());
        d
    }
}

/// Round-2 G24: a pending write behind a call, by its operation and table:
/// `Modify on "T" at <file:line> in <callee>, before the call` (the JSON
/// detail) — the operation from the callee's cone (its physical write ops on
/// the table), and its site, in the callee or deeper (r3 H4). The second
/// string is the human words: the write and its site, the call it is inside
/// and that call's location, then the call to the routine (`root_call`).
fn pending_call_words(
    ix: &Index<'_>,
    cx: &CallersCx<'_>,
    cs: &PCallSite,
    callee: &str,
    table: &str,
    root_call: Option<&(String, u32)>,
) -> (String, String) {
    let display = ix.table(table);
    let name = display.strip_prefix("Table ").unwrap_or(&display);
    let ops = ix.write_ops(cx.cone_derived, callee);
    let op = ops
        .get(table)
        .and_then(|v| v.first())
        .map(|o| {
            let mut s = o.to_string();
            if let Some(c) = s.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            s
        })
        .unwrap_or_else(|| "a write".to_string());
    // r3 H4 (c06): the write's own site, in the callee or deeper in its cone.
    let site = ix.deep_write_site(cx, callee, table, &op);
    let at = site
        .as_ref()
        .map(|(f, l)| format!(" at {f}:{l}"))
        .unwrap_or_default();
    let detail = format!("{op} on {name}{at} in {}, before the call", cs.callee_text);
    // The human words: the write and its site, the call it is inside with
    // that call's location, and the call this answer is about with its own.
    let inner = format!(
        "{}:{}",
        cs.source_anchor.source_unit_id,
        cs.source_anchor.start_line + 1
    );
    let words = format!(
        "{op} on {name}{at}, inside the call {} at {inner}{}",
        cs.callee_text,
        root_call
            .map(|(f, l)| format!(", before the call at {f}:{l}"))
            .unwrap_or_else(|| ", before the call".to_string())
    );
    (detail, words)
}

/// A site of a caller's body, found by its anchor.
#[derive(Clone, Copy)]
enum BodySite<'r> {
    Call(&'r PCallSite),
    Record(&'r crate::program::model::workspace::ModelRecordOperation),
}

impl BodySite<'_> {
    fn id(&self) -> &str {
        match self {
            BodySite::Call(c) => &c.id,
            BodySite::Record(o) => &o.id,
        }
    }
}

/// The site of `r` at anchor `a` in `unit`: the one starting there, else the
/// smallest that holds its start. Calls first, then record operations.
fn body_site<'r>(r: &'r ModelRoutine, unit: &str, a: &Anchor) -> Option<BodySite<'r>> {
    let at = |p: &crate::program::body::features::PAnchor| {
        same_unit(&p.source_unit_id, unit)
            && p.start_line == a.start_line
            && p.start_column == a.start_col
    };
    let holds = |p: &crate::program::body::features::PAnchor| {
        same_unit(&p.source_unit_id, unit) && p.contains(a.start_line, a.start_col)
    };
    let size = |p: &crate::program::body::features::PAnchor| {
        (
            p.end_line.saturating_sub(p.start_line),
            p.end_column.saturating_sub(p.start_column),
        )
    };
    if let Some(c) = r.call_sites.iter().find(|c| at(&c.source_anchor)) {
        return Some(BodySite::Call(c));
    }
    if let Some(o) = r.record_operations.iter().find(|o| at(&o.source_anchor)) {
        return Some(BodySite::Record(o));
    }
    let call = r
        .call_sites
        .iter()
        .filter(|c| holds(&c.source_anchor))
        .min_by_key(|c| size(&c.source_anchor));
    let op = r
        .record_operations
        .iter()
        .filter(|o| holds(&o.source_anchor))
        .min_by_key(|o| size(&o.source_anchor));
    match (call, op) {
        (Some(c), Some(o)) if size(&o.source_anchor) < size(&c.source_anchor) => {
            Some(BodySite::Record(o))
        }
        (Some(c), _) => Some(BodySite::Call(c)),
        (None, Some(o)) => Some(BodySite::Record(o)),
        (None, None) => None,
    }
}

fn has_attr(r: &ModelRoutine, name: &str) -> bool {
    crate::program::attributes::has_attribute(&r.attributes_parsed, name)
}

/// The member of an attribute's first argument (`CommitBehavior::Ignore` →
/// `Ignore`).
fn attr_member(r: &ModelRoutine, name: &str) -> Option<String> {
    let a = crate::program::attributes::find_attribute(&r.attributes_parsed, name)?;
    let arg = a.args.first()?;
    arg.member
        .clone()
        .or_else(|| arg.value.clone())
        .or_else(|| Some(arg.text.clone()))
}

/// A call that starts a new session or task
/// ([`crate::program::resolve::background::STARTERS`]): `StartSession`,
/// `Session.StartSession`, `TaskScheduler.CreateTask`,
/// `CurrPage.EnqueueBackgroundTask`. ENG-266: never one a declaration takes
/// ([`starter_of_site`]).
fn background_start(cs: &PCallSite) -> Option<&'static Starter> {
    starter_of_site(cs)
}

fn is_page_kind(kind: al_syntax::ir::ObjectKind) -> bool {
    use al_syntax::ir::ObjectKind;
    matches!(kind, ObjectKind::Page | ObjectKind::PageExtension)
}

/// Whether node `n` is a page or page extension object.
fn is_page(g: &SitedGraph, n: NodeIx) -> bool {
    g.object_node(n).is_some_and(|o| is_page_kind(o.kind))
}

/// Whether `id`, run by a page, was judged before ENG-1097. A newer one gets no `no` for an error that
/// may be collectible: [`Visitor::collecting_openers`] does not see every way a page is opened.
fn judged_before(id: &crate::program::node::RoutineNodeId) -> bool {
    id.object.kind == al_syntax::ir::ObjectKind::Page
        && match id.name_lc.as_str() {
            "onaction" => true,
            "onaftergetrecord" | "onqueryclosepage" | "onclosepage" => {
                id.enclosing_member_lc.is_none() && !id.request_page
            }
            _ => false,
        }
}

/// How a way down to a page starts from an opener of it ([`Visitor::collecting_openers`]): bits.
/// `STEP`: past a step of the user in a page in between. `UNKNOWN`: over a page number or a call that
/// is not known.
const STEP: u8 = 1;
const UNKNOWN: u8 = 2;

/// Whether `st` is run by a page, or a request page, only when the user does something there. Its parts
/// and the triggers in this list run without that, and so may an add-in's event.
fn needs_the_user(g: &SitedGraph, st: &crate::program::impact_graph::sited::Site) -> bool {
    use crate::program::impact_graph::project::Key;
    use al_syntax::ir::ObjectKind::{Report, Table, TableExtension, XmlPort};
    let asks = (g.object_node(st.from)).is_some_and(|o| matches!(o.kind, Report | XmlPort));
    if !asks && !is_page(g, st.from) || matches!(st.via(), "part" | "clientEvent") {
        return false;
    }
    // `RunObject`, a card or a lookup page.
    let Key::Routine(id) = &g.nodes[st.to as usize] else {
        return true;
    };
    let name = id.name_lc.as_str();
    // A report's own triggers and its data items' run by themselves, and so does what an import sets off in a
    // table; what stands in the request page not.
    if asks && !id.request_page {
        return !matches!(id.object.kind, Table | TableExtension)
            && matches!(
                name,
                "onaction"
                    | "onbeforeaction"
                    | "onafteraction"
                    | "onbeforevalidate"
                    | "onaftervalidate"
                    | "onvalidate"
                    | "onlookup"
                    | "onafterlookup"
                    | "ondrilldown"
                    | "onassistedit"
            );
    }
    // A page's event counts like its trigger. Whoever opens the page in code has an edge of its own to the
    // event in each of the five ways looked at, so no test can make this fail: it is for a way not seen yet.
    !matches!(
        name.strip_suffix("event").unwrap_or(name),
        "oninit"
            | "onopenpage"
            | "onfindrecord"
            | "onnextrecord"
            | "onaftergetrecord"
            | "onaftergetcurrrecord"
            | "onnewrecord"
            | "onqueryclosepage"
            | "onclosepage"
            | "onpagebackgroundtaskcompleted"
            | "onpagebackgroundtaskerror"
    )
}

/// The folded name of node `n`, a routine of a page or page extension.
fn page_routine_name(g: &SitedGraph, n: NodeIx) -> Option<&str> {
    use crate::program::impact_graph::project::Key;
    match &g.nodes[n as usize] {
        Key::Routine(id) if is_page_kind(id.object.kind) => Some(id.name_lc.as_str()),
        _ => None,
    }
}

/// Whether `id`, run by a page (`via`), was measured in the real client as code whose error reaches
/// the user and no code: the button of the client run of 2026-12-24 is named at each (ENG-1097).
/// What a page's save runs is not here: `CurrPage.SaveRecord` in a trap catches it (button S1).
/// Measured in the BC 28.0 web client, 2026-12-25: `Update` and `Close` run the triggers that read a
/// row and those that close only after the calling code has ended, so a trap around the call gets no
/// error of them; `SaveRecord` and `Update(true)` run no field's `OnValidate`.
/// In a page that some page shows as a part (`in_part`) only P1 to P5 and ENG-322's
/// `OnAfterGetRecord` were measured.
fn user_step(id: &crate::program::node::RoutineNodeId, via: &str, in_part: bool) -> bool {
    use al_syntax::ir::ObjectKind::{Page, PageExtension, Table};
    let member = id.enclosing_member_lc.is_some();
    if id.request_page {
        return false;
    }
    if in_part {
        return id.object.kind == Page
            && via != "clientEvent"
            && match id.name_lc.as_str() {
                "onaftergetrecord" | "onaftergetcurrrecord" | "onnewrecord" => !member,
                "onvalidate" | "ondrilldown" | "onlookup" => member,
                _ => false,
            };
    }
    match (id.object.kind, id.name_lc.as_str()) {
        // C1, C2: a control add-in's event.
        (kind, _) if via == "clientEvent" => kind == Page,
        // ENG-322's first run; R1, R2, N1, N2.
        (
            Page,
            "onaftergetrecord"
            | "onaftergetcurrrecord"
            | "onnewrecord"
            | "onfindrecord"
            | "onnextrecord",
        ) => !member,
        // V5, V4.
        (Page, "onaftergetcurrrecordevent" | "onaftervalidateevent") => true,
        // F2, F3, F4, F5, N3.
        (Page, "onvalidate" | "onlookup" | "ondrilldown" | "onassistedit" | "onafterlookup") => {
            member
        }
        // E2, E6.
        (PageExtension, "onaftergetrecord" | "onaftergetcurrrecord") => !member,
        // E7, E8.
        (PageExtension, "ondrilldown" | "onassistedit") => member,
        // D3 and D7, D1 and D5. Code that calls `Validate` comes by its own call, not by the page.
        (Table, "onvalidate" | "onlookup") => member,
        _ => false,
    }
}

/// The 0-based line of an `Error` in `n` whose argument is not proven Text, so it may be an
/// `ErrorInfo` that is collectible (the bare `error` leaf the body walk puts after such a call).
/// `last`: the line of the statement before it.
fn may_collect_line(n: &crate::program::body::features::PCFNNode, last: u32) -> Option<u32> {
    if n.kind == "error" && n.callsite_id.is_none() {
        return Some(last);
    }
    let mut last = n.source_range.map_or(last, |r| r.0);
    let lists = [&n.condition_leaves, &n.children, &n.else_children];
    for c in lists.into_iter().flatten().flatten() {
        if let Some(line) = may_collect_line(c, last) {
            return Some(line);
        }
        last = c.source_range.map_or(last, |r| r.0);
    }
    None
}

/// Whether the argument `a` of a check is proven to be no `ErrorInfo`. A variable is not: its type may
/// differ between the arms of an `#if`.
fn is_plain(a: &crate::program::body::features::PExpressionInfo) -> bool {
    matches!(
        a.kind.as_str(),
        "string_literal"
            | "integer"
            | "decimal"
            | "boolean"
            | "qualified_enum_value"
            | "database_reference"
            | "unary_expression"
    )
}

/// The method that `c` calls, folded, and its receiver: none for a bare name, empty when not known.
fn called(c: &PCallSite) -> Option<(Option<&str>, String)> {
    let last = |t: &str| {
        let t = t.rsplit('.').next().unwrap_or(t);
        t.trim_matches('"').fold_identifier()
    };
    match &c.callee {
        PCallee::Bare { name } => Some((None, last(name))),
        PCallee::Member { receiver, method } => Some((Some(receiver.as_str()), last(method))),
        PCallee::Unknown => Some((Some(""), last(&c.callee_text))),
        PCallee::ObjectRun { .. } => None,
    }
}

/// The 0-based line of a check in `r` that may be given an `ErrorInfo`: a `TestField`,
/// `FieldError` or `Dialog.Error` with an argument that is not proven plain.
fn check_may_collect(r: &ModelRoutine) -> Option<u32> {
    (r.record_operations
        .iter()
        .find(|o| record_check_may_collect(o)))
    .map(|o| o.source_anchor.start_line)
    .or_else(|| {
        (r.call_sites.iter().find(|c| call_may_collect(r, c))).map(|c| c.source_anchor.start_line)
    })
}

/// [`check_may_collect`] for a record operation.
fn record_check_may_collect(o: &crate::program::model::workspace::ModelRecordOperation) -> bool {
    // The first argument of a record's check is the field.
    o.op.eq_fold_identifier("testfield")
        && o.field_arguments.as_ref().is_none_or(|texts| {
            let infos = o.field_argument_infos.as_deref().unwrap_or_default();
            texts.len() > 1 && (infos.len() != texts.len() || !infos[1..].iter().all(is_plain))
        })
}

/// [`check_may_collect`] for the call `c` in `r`.
fn call_may_collect(r: &ModelRoutine, c: &PCallSite) -> bool {
    let Some((receiver, method)) = called(c) else {
        return false;
    };
    // In a `with` the receiver may be a FieldRef.
    let on_record = !r.names_opaque
        && receiver.is_none_or(|name| {
            let name = name.trim_matches('"').fold_identifier();
            match (r.variables).find(|v| v.name.eq_fold_identifier(&name)) {
                Some(v) => v.declared_type.fold_identifier().starts_with("record "),
                // `variables` holds no named return value.
                None => {
                    (name == "rec" || name == "xrec")
                        && !(r.return_type.as_deref())
                            .is_some_and(|t| t.fold_identifier().contains("fieldref"))
                }
            }
        });
    let args = c.argument_infos.as_slice();
    let checked = match method.as_str() {
        "testfield" | "fielderror" => args.get(usize::from(on_record)..).unwrap_or_default(),
        // The other arguments fill in the text of the first.
        "error" if receiver.is_some() => args.get(..1).unwrap_or_default(),
        _ => return false,
    };
    args.len() != c.argument_texts.len() || !checked.iter().all(is_plain)
}

/// ENG-1134: whether the error raised at `site` (an operation or call site) of `r` may be collectible.
/// The platform's own errors are plain.
pub(crate) fn site_may_collect(r: &ModelRoutine, site: &str) -> bool {
    if let Some(o) = r.record_operations.iter().find(|o| o.id == site) {
        return record_check_may_collect(o);
    }
    // An `Error` is an operation too, with an id of its own at the call's place.
    let error = (r.operation_sites.iter()).find(|o| o.id == site && o.kind == "error-call");
    let place = |p: &crate::program::body::features::PAnchor| {
        (p.start_line, p.start_column, p.end_line, p.end_column)
    };
    (r.call_sites.iter())
        .find(|c| {
            c.id == site
                || c.operation_id == site
                || error.is_some_and(|o| place(&o.source_anchor) == place(&c.source_anchor))
        })
        .is_some_and(|c| {
            matches!(called(c), Some((None, m)) if m == "error")
                && !(r.statement_tree.as_deref()).is_some_and(|t| raises_at(t, &c.id))
                || call_may_collect(r, c)
        })
}

/// Whether the call site `id` is an `Error` with a proven Text: only such a one is an `error` leaf
/// of its own.
fn raises_at(n: &crate::program::body::features::PCFNNode, id: &str) -> bool {
    n.kind == "error" && n.callsite_id.as_deref() == Some(id)
        || [&n.condition_leaves, &n.children, &n.else_children]
            .into_iter()
            .flatten()
            .flatten()
            .any(|c| raises_at(c, id))
}

/// Where `r` runs code that no site of the graph shows: a write to the database (the platform's
/// global triggers), or a page's saving triggers. Or code of an app loaded without source
/// (`unread_app`: whether one may use what the app of this id declares): a subscriber to an event
/// or to a table's.
fn unseen_code(
    r: &ModelRoutine,
    app: &str,
    unread_app: &dyn Fn(Option<&str>) -> bool,
) -> Option<(String, u32)> {
    if r.declares_event() && unread_app(Some(app)) {
        return Some((
            format!("a subscriber in an app without source to {}", r.name),
            r.declaration_start_line,
        ));
    }
    let writes = |op: &str| {
        matches!(
            op.fold_identifier().as_str(),
            "insert" | "modify" | "modifyall" | "delete" | "deleteall" | "rename"
        )
    };
    let surely_temporary = |o: &crate::program::model::workspace::ModelRecordOperation| {
        crate::program::body::features::temp_state_suppresses(o.temp_state.get(r))
    };
    let of_record = r.record_operations.iter().find(|o| {
        let table = (o.table_id.as_deref()).and_then(crate::engine::ids::object_id_app_guid);
        writes(&o.op) && (!surely_temporary(o) || unread_app(table))
            || o.op.eq_fold_identifier("validate") && unread_app(table)
    });
    // Whatever the receiver: a page may be an array's element or what a call returns.
    let of_call = r.call_sites.iter().find(|c| {
        called(c).is_some_and(|(receiver, method)| {
            let saves = match method.as_str() {
                "saverecord" => true,
                // `Update()` saves; the reading triggers run after the calling code has ended.
                // A dialog's takes two arguments.
                "update" => {
                    c.argument_texts.len() < 2
                        && (c.argument_texts.first()).is_none_or(|a| !a.eq_fold_identifier("false"))
                }
                m => writes(m),
            };
            // A bare name is a procedure's, but in a `with`.
            saves && (receiver.is_some() || r.names_opaque)
        })
    });
    let record = of_record.map(|o| {
        let what = if writes(&o.op) && !surely_temporary(o) {
            format!(
                "a possible subscriber to the global database triggers, run by {}",
                o.op
            )
        } else {
            format!(
                "a subscriber or a table extension in an app without source, run by {}",
                o.op
            )
        };
        (what, o.source_anchor.start_line)
    });
    record.or(of_call.map(|c| (c.callee_text.clone(), c.source_anchor.start_line)))
}

/// `page`, every page that shows it as a part, at any depth, and every page that one of these shows:
/// they close together.
fn pages_shown_together(g: &SitedGraph, ix: &Index<'_>, page: NodeIx) -> Vec<NodeIx> {
    let mut pages = vec![page];
    let part = |s: &u32| Some(&g.sites()[*s as usize]).filter(|st| st.via() == "part");
    let grow = |pages: &mut Vec<NodeIx>, next: &dyn Fn(NodeIx) -> Vec<NodeIx>| {
        let mut i = 0;
        while let Some(&p) = pages.get(i) {
            i += 1;
            for q in next(p) {
                if !pages.contains(&q) {
                    pages.push(q);
                }
            }
        }
    };
    grow(&mut pages, &|p| {
        (g.sites_into(p).iter().filter_map(part).map(|st| st.from)).collect()
    });
    grow(&mut pages, &|p| {
        (ix.sites_from(p).iter().filter_map(part).map(|st| st.to)).collect()
    });
    pages
}

/// Whether `name` runs as a page closes: the triggers and their events.
fn closing_trigger(name: &str) -> bool {
    closes_first(name) || matches!(name, "onclosepage" | "onclosepageevent")
}

/// Whether the closing trigger `name` runs before every `OnClosePage` of the same close.
fn closes_first(name: &str) -> bool {
    matches!(name, "onqueryclosepage" | "onqueryclosepageevent")
}

/// Whether `n` is the platform's event of a closing trigger: only its subscribers run code.
fn closing_event(g: &SitedGraph, n: NodeIx) -> bool {
    closing_routine(g, n).is_some_and(|name| name.ends_with("event"))
}

/// The name of `n`, a routine that runs as a page closes (ENG-1125).
fn closing_routine(g: &SitedGraph, n: NodeIx) -> Option<&str> {
    match &g.nodes[n as usize] {
        Key::Routine(id) if id.enclosing_member_lc.is_none() => {
            Some(&*id.name_lc).filter(|name| closing_trigger(name))
        }
        _ => None,
    }
}

/// Whether some page shows `page` as a part.
fn shown_as_part(g: &SitedGraph, page: NodeIx) -> bool {
    g.sites_into(page)
        .iter()
        .any(|&s| g.sites()[s as usize].via() == "part")
}

/// The bits past a page whose `OnOpenPageEvent` a path with bits `ext` came from (ENG-322).
fn past_open_event(ext: u8) -> u8 {
    let only_events = ext & PAGE == 0 || ext & PAGE_EVENT != 0;
    ext & UNCERTAIN | PAGE | MODAL_ONLY | LAST_BY_EVENT | if only_events { PAGE_EVENT } else { 0 }
}

/// Whether the path passed a page from a trigger of its own. Only a TryFunction was measured around
/// that in the client. A subscriber's error had its `yes` before pages were followed, and keeps it.
fn past_a_page_trigger(s: WalkState) -> bool {
    s.ext & (PAGE | PAGE_EVENT) == PAGE
}

/// [`PathHop::boundary`] of a call of which the build chooses the target (ENG-1243).
const BY_BUILD: &str = "by-build";

fn boundary_str(g: &SitedGraph, site: SiteIx) -> &'static str {
    match g.sites()[site as usize].boundary {
        Boundary::Sync if g.is_by_build_call(site) => BY_BUILD,
        Boundary::Sync => "sync",
        Boundary::Run => "run",
        Boundary::Background => "background",
        Boundary::EventDispatch => "event",
        Boundary::TriggerOf { .. } => "trigger",
        Boundary::Lifecycle => "lifecycle",
        Boundary::TestHandler | Boundary::TestRunner => "test",
        Boundary::Open => "open",
    }
}

/// A site's place: its unit as the model spells it and its 1-based line. The
/// sited graph names a unit by its path alone; the caller `node`'s app says
/// which: `ws:<path>` in the workspace app, `dep:<app guid>:<path>` in a
/// dependency.
fn anchor_place(g: &SitedGraph, node: NodeIx, a: &Anchor) -> (String, u32) {
    let unit = g.unit(a.unit);
    let file = match g.node_app(node) {
        _ if unit.starts_with("ws:") || unit.starts_with("dep:") => unit.to_string(),
        Some(app) if app == g.primary_app() => format!("ws:{unit}"),
        Some(app) => format!("dep:{}:{unit}", g.app_identity(app).0),
        None => unit.to_string(),
    };
    (file, a.start_line + 1)
}

/// The model's unit id (`ws:<path>`, `dep:<guid>:<path>`) names the sited
/// graph's unit (the program's: the path alone).
fn same_unit(model: &str, sited: &str) -> bool {
    model == sited
        || model.strip_prefix("ws:") == Some(sited)
        || model
            .strip_suffix(sited)
            .is_some_and(|head| head.ends_with(':'))
}

/// What one reverse edge does to a walk (cached per site: it depends on the
/// caller's facts, never on the state).
#[derive(Clone, Default)]
struct SiteEval {
    /// Not followed above the caller.
    stop: Option<&'static str>,
    /// Bits the state above gets.
    bits: u8,
}

/// Whether a codeunit argument's text is a literal: `Codeunit::"X"`,
/// `Codeunit::X` or a number (as `background::start_target` reads the IR).
/// `failure`: `TaskScheduler.CreateTask`'s failure codeunit, where `0`
/// names none (and so is no dynamic target either).
fn literal_or_none(text: Option<&String>, failure: bool) -> bool {
    let Some(t) = text.map(|t| t.trim()) else {
        return failure;
    };
    if let Ok(n) = t.parse::<i64>() {
        return n > 0 || (failure && n == 0);
    }
    t.fold_identifier().starts_with("codeunit::")
}

/// The background starts whose codeunit is not a literal (`<callee> at
/// <file>:<line>`, sorted): the graph has no edge to their target (they reach
/// the open `run:codeunit` hub). A literal start's target is a
/// [`Boundary::Background`] site's (F3), so R0 reports it as a
/// `background-start` entry itself.
fn unresolved_background_starts(model: &Model) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashSet<(&str, &str)> = HashSet::new();
    for r in &model.workspace.routines {
        for cs in &r.call_sites {
            let Some(s) = background_start(cs) else {
                continue;
            };
            if !seen.insert((r.id.as_str(), cs.id.as_str())) {
                continue;
            }
            let literal = literal_or_none(cs.argument_texts.get(s.codeunit_arg), false)
                && s.failure_arg
                    .is_none_or(|f| literal_or_none(cs.argument_texts.get(f), true));
            if !literal {
                out.push(format!(
                    "{} at {}:{}",
                    cs.callee_text,
                    cs.source_anchor.source_unit_id,
                    cs.source_anchor.start_line + 1
                ));
            }
        }
    }
    out.sort();
    out
}

/// How a GuiAllowed guard places a site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GuiGuard {
    /// Only where a user is present (`if GuiAllowed then …`).
    Inside,
    /// Only where no user is present (the else branch, `if not GuiAllowed`).
    Outside,
    /// A condition that mentions GuiAllowed in another shape.
    Unrecognized,
    None,
}

/// The GuiAllowed guard of a site from its enclosing conditions, outermost
/// first.
pub(crate) fn classify_gui(guards: &[crate::engine::resident::guards::Guard]) -> GuiGuard {
    let mut out = GuiGuard::None;
    for gd in guards {
        if !gd.text.fold_identifier().contains("guiallowed") {
            continue;
        }
        let here = match (gd.kind, gd.gui) {
            ("if", Some(true)) | ("else", Some(false)) => GuiGuard::Inside,
            ("if", Some(false)) | ("else", Some(true)) => GuiGuard::Outside,
            _ => GuiGuard::Unrecognized,
        };
        match here {
            GuiGuard::Inside => return GuiGuard::Inside,
            GuiGuard::Unrecognized => out = GuiGuard::Unrecognized,
            GuiGuard::Outside if out == GuiGuard::None => out = GuiGuard::Outside,
            _ => {}
        }
    }
    out
}

/// ENG-266: `guards` without the GuiAllowed conditions whose `GuiAllowed` a
/// declaration takes (an own `GuiAllowed(): Integer`, a base table's, a local
/// variable or a source-table field read as `if GuiAllowed then`): the guard
/// reads the resolver's verdict, not the condition text. The readings are the
/// `GuiAllowed` call sites (at their line) and the parens-less reads in
/// conditions (at their statement's line, `PConditionReference::platform`). A
/// guard is dropped when a Declared reading sits on the lines of its condition and no other
/// does; when every reading of the routine is Declared, every GuiAllowed guard
/// is. For parens-less reads the per-line
/// rule is likely unreachable: a variable or a source-table field takes the name
/// for the whole routine, so its reads are all Declared or none is, and the
/// all-Declared rule decides (r2 P3-6). The per-line rule is for call sites.
/// ENG-382 (design §3.2): an Undecided reading is dropped as a Declared one is (it may be a
/// user procedure's): no guard, no cut. Review F: but a dropped guard with an Undecided
/// reading may be the platform's (`GuiAllowed` false where no user is present), so its line
/// is returned: the caller reads it as an unrecognized guard (a blocker), not as no guard.
fn platform_gui_guards(
    r: &ModelRoutine,
    guards: Vec<crate::engine::resident::guards::Guard>,
) -> (Vec<crate::engine::resident::guards::Guard>, Option<u32>) {
    use crate::program::body::features::PlatformBinding;
    let readings: Vec<(u32, PlatformBinding)> = r
        .call_sites
        .iter()
        .filter(|cs| matches!(&cs.callee, PCallee::Bare { name } if name.eq_fold_identifier("guiallowed")))
        .map(|cs| (cs.source_anchor.start_line, cs.platform))
        .chain(
            r.condition_references
                .iter()
                .filter(|c| c.identifier == "guiallowed" && c.platform != PlatformBinding::NotAsked)
                .map(|c| (c.statement_anchor.start_line, c.platform)),
        )
        .collect();
    if readings.iter().all(|(_, p)| p.firm()) {
        return (guards, None);
    }
    let all_declared = readings.iter().all(|(_, p)| !p.firm());
    let mut undecided = None;
    let kept = guards
        .into_iter()
        .filter(|gd| {
            if !gd.text.fold_identifier().contains("guiallowed") {
                return true;
            }
            let on_line: Vec<PlatformBinding> = readings
                .iter()
                .filter(|(l, _)| (gd.line..=gd.end_line).contains(l))
                .map(|(_, p)| *p)
                .collect();
            let dropped =
                all_declared || (!on_line.is_empty() && on_line.iter().all(|p| !p.firm()));
            let read = if on_line.is_empty() {
                readings.iter().map(|(_, p)| *p).collect()
            } else {
                on_line
            };
            if dropped && read.contains(&PlatformBinding::Undecided) {
                undecided.get_or_insert(gd.line);
            }
            !dropped
        })
        .collect();
    (kept, undecided)
}

/// The 0-based line of the first guard [`classify_gui`] finds unrecognized:
/// the controlling statement of a condition that mentions GuiAllowed in a
/// shape it does not read.
fn unrecognized_gui_line(guards: &[crate::engine::resident::guards::Guard]) -> Option<u32> {
    guards
        .iter()
        .find(|gd| classify_gui(std::slice::from_ref(gd)) == GuiGuard::Unrecognized)
        .map(|gd| gd.line)
}

/// One caller row's forward facts ([`Visitor::caller_facts`]).
#[derive(Default)]
struct CallerFacts {
    fwd: Vec<(Option<String>, String)>,
    /// Those of `fwd` over an edge that only may run ([`may_edges`]).
    may: BTreeSet<(Option<String>, String)>,
    /// `(site, body site id, place)` of each unresolved site.
    open: Vec<(SiteIx, String, (String, u32))>,
    /// ENG-953: the statement sites that may write and leave it open, by code.
    writes: BTreeSet<String>,
    /// The statement sites that may run unknown code ([`unknown_at`], `open`): the same for every
    /// call of the caller that the walk judges.
    unknown: std::cell::OnceCell<BTreeSet<String>>,
}

/// When a page's save runs a routine; the write comes just before [`Self::After`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PageSavePhase {
    Page,
    Before,
    Table,
    ExtensionAfter,
    After,
}

impl PageSavePhase {
    /// Of a trigger of the table or an extension of it, by its folded name.
    fn of_table_trigger(name: &str) -> Self {
        match name {
            "onafterinsert" | "onaftermodify" | "onafterdelete" | "onafterrename" => {
                Self::ExtensionAfter
            }
            _ => Self::Table,
        }
    }

    /// Of a platform event by its folded name; one of the page's own runs with its trigger.
    fn of_event(name: &str) -> Self {
        match name {
            "onbeforeinsertevent"
            | "onbeforemodifyevent"
            | "onbeforedeleteevent"
            | "onbeforerenameevent" => Self::Before,
            "onafterinsertevent" | "onaftermodifyevent" | "onafterdeleteevent"
            | "onafterrenameevent" => Self::After,
            _ => Self::Page,
        }
    }
}

/// Whether an extension of `target` may extend object `name` with `number`. The model keeps the name or
/// number it writes; without one it may be any. By name alone: objects of one name in two namespaces
/// extend different objects. `#<guid>#<name>`: how symbols may write it.
fn may_extend(target: Option<&str>, name: &str, number: i64) -> bool {
    target
        .is_none_or(|t| t.eq_fold_identifier(name) || t.starts_with('#') || t.parse() == Ok(number))
}

/// Which of a user's saves on a page (insert, modify, delete) runs `id`, and whether the row is written
/// before it. `None`: no save runs it.
fn user_save_step(id: &crate::program::node::RoutineNodeId) -> Option<(&'static str, bool)> {
    use al_syntax::ir::ObjectKind;
    if id.enclosing_member_lc.is_some() || id.request_page {
        return None;
    }
    let name = id.name_lc.as_str();
    match id.object.kind {
        ObjectKind::Page | ObjectKind::PageExtension => {
            let op = match name.strip_suffix("event").unwrap_or(name) {
                "oninsertrecord" => "insert",
                "onmodifyrecord" => "modify",
                "ondeleterecord" => "delete",
                _ => return None,
            };
            Some((op, false))
        }
        ObjectKind::Table | ObjectKind::TableExtension => {
            let op = crate::program::impact_graph::project::trigger_op(name)?;
            match RECORD_OPS[op as usize] {
                "validate" => None,
                op => Some((op, name.starts_with("onafter"))),
            }
        }
        _ => None,
    }
}

/// A source unit and a 1-based line.
type Place = Option<(String, u32)>;

/// A blocker's kind, key, detail and place.
type PageBlock = (&'static str, String, String, Place);

/// What is above the code that opens a page chosen at run time (ENG-322): it can open every page,
/// so the walk above it is the same for all of them, and is kept with the detector run
/// (`det.page_openers`, by whether only `RunModal` counts). Only a `no` reads it, and past a page
/// there is one only with `assume_no_dependents`, so the walk assumes that too.
#[derive(Clone, Debug, Default)]
pub(crate) struct PageOpeners {
    blocks: Vec<PageBlock>,
    /// The routines there whose code or callers nobody sees, those that open the page themselves
    /// first: the first [`OPENERS_NAMED`], and how many there are.
    unseen: Vec<String>,
    unseen_count: usize,
    /// Whether an error of an `OnInit` reaches such code again above ([`Visitor::any_page_open`]).
    any_run: bool,
    /// [`Visitor::user_pages`] of that walk.
    user_pages: BTreeSet<(NodeIx, u8)>,
    /// [`Visitor::newly_judged`] of that walk.
    newly_judged: bool,
}

/// How many openers an answer names.
const OPENERS_NAMED: usize = 5;

/// Code the analysis cannot see, of one kind, that a `no` assumes does not catch the error.
#[derive(Clone, Debug)]
pub struct UnseenCode {
    /// The word in the JSON, and the words in the answer line.
    pub kind: (&'static str, &'static str),
    pub count: usize,
    /// At most [`OPENERS_NAMED`].
    pub examples: Vec<String>,
}

/// ENG-322: code that opens a page chosen at run time, and what calls it.
const OPENS_ANY_PAGE: (&str, &str) = ("opens-any-page", "code that may open any page");

/// ENG-1099: a loaded app without source: it may open a page by a number the source does not show,
/// such as one a user typed into setup data.
const UNREAD_APP_OPENS_PAGE: (&str, &str) = (
    "unread-app-opens-page",
    "an app without source that may open the page",
);

/// ENG-1122: an app that is not loaded may open the page from code that collects errors.
const UNLOADED_APP_OPENS_PAGE: (&str, &str) = (
    "unloaded-app-opens-page",
    "a page that an app that is not loaded may open while it collects errors",
);

/// ENG-1122: a loaded procedure that collects errors and leads to the page only past a step of the user in
/// a page in between. The code is seen; which way the user came is not known.
const COLLECTS_ABOVE: (&str, &str) = (
    "collects-errors-further-up",
    "if the user came here from a page it opens",
);

/// [`COLLECTS_ABOVE`] where every way to it is over a page number or a call that is not known.
const COLLECTS_OVER_UNKNOWN: (&str, &str) = (
    COLLECTS_ABOVE.0,
    "if a page number or a call that is not known leads here",
);

/// What [`Visitor::collecting_openers`] finds.
enum Collectors {
    /// A procedure opens the page itself: every step is known, and none is the user's in another page.
    Itself(String),
    /// Only such ones, if any: the condition of a `no`.
    Further(Option<UnseenCode>),
}

impl PageOpeners {
    fn get<'k>(cx: &CallersCx<'k>, ix: &Index<'k>, modal_only: bool) -> std::borrow::Cow<'k, Self> {
        use std::borrow::Cow;
        let slot = &cx.page_openers[usize::from(modal_only)];
        if let Some(kept) = slot.get() {
            return Cow::Borrowed(kept);
        }
        // Read by the pending writes question only.
        let under_ignore = std::cell::OnceCell::new();
        let q = CallersQuestion::InterceptErrors;
        let mut v = Visitor::new(q, cx, ix, Some(modal_only), &under_ignore, Vec::new());
        let opts = WalkOptions {
            assume_no_dependents: true,
            cancel: cx.cancel,
            ..WalkOptions::known_calls()
        };
        let stats = walk_multi(
            cx.g,
            &cx.g.page_run_hubs(),
            &opts,
            &mut WalkScratch::default(),
            &mut v,
        );
        let got = PageOpeners {
            unseen: v
                .unseen
                .intersection(&v.openers)
                .chain(v.unseen.difference(&v.openers))
                .take(OPENERS_NAMED)
                .cloned()
                .collect(),
            unseen_count: v.unseen.len(),
            any_run: v.any_page_open[0],
            user_pages: v.user_pages,
            newly_judged: v.newly_judged,
            blocks: v.blocks,
        };
        // A walk that stopped early (cancelled, or at its limit) answers this question only.
        if stats.limited {
            return Cow::Owned(got);
        }
        Cow::Borrowed(slot.get_or_init(|| got))
    }
}

/// The walk's visitor: one per question.
struct Visitor<'a, 'c> {
    q: CallersQuestion,
    /// ENG-1116: what runs, and what may run, beside a trigger that roots.config.json names, and
    /// the words for that entry.
    config_runs: HashMap<NodeIx, String>,
    config_may_run: HashMap<NodeIx, String>,
    cx: &'c CallersCx<'a>,
    ix: &'c Index<'a>,
    /// Each reached state's hops and parent.
    hops: HashMap<WalkState, u32>,
    parent: HashMap<WalkState, (WalkState, SiteIx)>,
    /// Per site and whether the path to it carries [`UNCERTAIN`] (ENG-382: one site met on a
    /// firm and on an uncertain path is two evaluations). Past a page (ENG-322) also per its
    /// other bits, and whether it passed a hub.
    evals: HashMap<(SiteIx, u8, bool), SiteEval>,
    /// Per site, the caller's row and the call in it ([`Self::eval_at`]).
    bodies: HashMap<SiteIx, (&'a ModelRoutine, Option<BodySite<'a>>)>,
    witnesses: Vec<Witness>,
    /// Witnesses whose path uses an open site (a hub), or after unknown code: listed, but
    /// they make no `yes` alone.
    open_witnesses: Vec<Witness>,
    /// Keyed by whether the witness is after unknown code too (ENG-382).
    witness_keys: HashSet<(NodeIx, SiteIx, &'static str, bool)>,
    /// Of [`Self::open_witness_count`], those after unknown code (ENG-382).
    uncertain_witness_count: usize,
    /// The human words of the next witness (r3 H4), taken by `witness`.
    next_words: Option<String>,
    /// The decisive write of the next witness when it is not the witness's site (an own
    /// write or a call before it), for its guards (ENG-382), taken by `witness`.
    next_write: Option<crate::program::body::features::PAnchor>,
    witness_count: usize,
    open_witness_count: usize,
    blockers: BTreeMap<&'static str, Vec<ProveBlocker>>,
    blocker_keys: HashSet<(&'static str, String)>,
    blocked_counts: BTreeMap<&'static str, usize>,
    /// ENG-1243: the states reached over a call of which the build chooses the target.
    by_build: HashSet<WalkState>,
    entries: BTreeMap<&'static str, BTreeSet<NodeIx>>,
    entry_words: BTreeMap<(bool, &'static str), BTreeSet<NodeIx>>,
    uncaught: Option<(Tier, u32, Vec<PathHop>)>,
    stopped: BTreeMap<&'static str, usize>,
    commit_behavior: BTreeSet<String>,
    try_function_callers: BTreeSet<String>,
    not_intercepted: BTreeSet<String>,
    tests: BTreeSet<NodeIx>,
    unrecognized: BTreeSet<String>,
    nodes: HashSet<NodeIx>,
    /// ENG-322: this is the walk above the code that opens a page chosen at run time
    /// ([`PageOpeners`]), not a question's own; and whether only a `RunModal` there counts.
    any_page: Option<bool>,
    /// Whether the walk came to such code from a page ([`PageOpeners`] answers for what is above):
    /// with an error any run hands on, and with one only `RunModal` does.
    any_page_open: [bool; 2],
    /// The walk came to a page's code: a `no` is about a user in the client.
    met_page: bool,
    /// ENG-1122: the pages where a `no` rests on what the client does with an error: it takes a plain
    /// one, and code that opened the page and collects errors gets a collectible one.
    user_pages: BTreeSet<(NodeIx, u8)>,
    /// One of them for a trigger that was not [`judged_before`].
    newly_judged: bool,
    /// The pages an app that is not loaded may open ([`Self::past_page_code`]).
    open_pages: BTreeSet<String>,
    /// ENG-1099: the walk went past a page that a loaded app without source could open, though the
    /// source hands its number to no one.
    unread_opener: bool,
    /// The state [`Self::eval`] is asked for, as the walk reached it: a witness's path starts there
    /// (an edge of a page changes the bits it is judged by).
    walked: Option<WalkState>,
    /// [`Self::test_of_page`]: a test of a page whose name fits several, once looked for.
    unsure_test: Option<Option<NodeIx>>,
    /// [`Self::any_page`]: every blocker, and the routines there that code nobody sees may call.
    blocks: Vec<PageBlock>,
    unseen: BTreeSet<String>,
    /// [`Self::any_page`]: the routines that open a page chosen at run time.
    openers: BTreeSet<String>,
    behavior_done: HashSet<NodeIx>,
    facts: HashMap<(NodeIx, usize), std::rc::Rc<CallerFacts>>,
    /// Whether the step at hand is on a path over an edge that only may run ([`may_edges`]).
    may_run: bool,
    guards: crate::engine::resident::guards::GuardCache,
    page_stops: HashSet<SiteIx>,
    /// ENG-344: the page sites [`Self::saved_by_user`] has judged; its answer hangs on the site alone.
    user_saves: HashSet<SiteIx>,
    /// The nodes [`Visitor::other_rows`] has judged.
    rows_done: HashSet<NodeIx>,
    /// [`Visitor::row_code_may_write`], per routine.
    row_writes: HashMap<NodeIx, bool>,
    /// Shared by an answer's walks ([`Visitor::commits_may_be_ignored`]).
    under_ignore: &'c std::cell::OnceCell<IgnoreReaches>,
    /// The kinds of [`AssumedLink`] that count as links that run ([`answer`]).
    runs: Vec<AssumedLink>,
    /// The routines whose `Commit` was trusted though an [`AssumedLink`] may switch it off.
    relied: std::cell::RefCell<BTreeSet<NodeIx>>,
    /// The routines whose `Commit` before the call was read as one that may do nothing (shown),
    /// and what may switch it off.
    stopped_commits: BTreeMap<String, String>,
    /// ENG-427: [`Visitor::committed_by`], per procedure.
    committed: HashMap<NodeIx, committing_calls::Committed>,
    /// ENG-427: per caller (shown), a procedure it calls before the site that commits.
    called_commits: BTreeMap<String, String>,
}

/// ENG-1095: a link on the way down from a `CommitBehavior::Ignore` that may never run, or that
/// may not carry the behavior along. An answer that rests on it says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssumedLink {
    /// ENG-1243: a call of which the build chooses the overload. It runs in some build, so it always
    /// counts ([`Visitor::commits_may_be_ignored`]) and is never an assumption.
    OverloadByBuild,
    /// A page opened without `RunModal`: nobody measured whether the behavior holds in it. One
    /// opened with `RunModal` is a known link: it holds for what runs as the page opens and for
    /// what a user clicks (measured on BC 28, 2026-12-25).
    OpenedPage,
    /// A report, codeunit or other object an action's `RunObject` starts: nobody measured that
    /// either. A page it opens is an [`Self::OpenedPage`].
    ActionRun,
    /// A call whose target is not known.
    UnknownTarget,
    /// A step a configured workflow runs ([`crate::program::impact_graph::configured_dispatch`]).
    ConfiguredDispatch,
    /// Code of an app that is not loaded calls in.
    UnseenApp,
}

impl AssumedLink {
    const ALL: [Self; 6] = [
        Self::OverloadByBuild,
        Self::OpenedPage,
        Self::ActionRun,
        Self::UnknownTarget,
        Self::ConfiguredDispatch,
        Self::UnseenApp,
    ];

    /// The JSON `kind` and its words.
    #[must_use]
    pub fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::OverloadByBuild => (
                "overload-by-build",
                "a call whose overload depends on the build",
            ),
            Self::OpenedPage => ("opened-page", "an opened page"),
            Self::ActionRun => ("action-run", "an action's RunObject"),
            Self::UnknownTarget => ("unknown-target", "a call whose target is not known"),
            Self::ConfiguredDispatch => ("configured-dispatch", "a configured workflow step"),
            Self::UnseenApp => ("unseen-app", "an app that is not loaded"),
        }
    }

    fn of(g: &SitedGraph, s: SiteIx) -> Option<Self> {
        let site = g.sites()[s as usize];
        // The page, or (ENG-837) the event the call that opens it raises. A part is shown with
        // its page, nobody opens it.
        let opened = match site.via() {
            "part" => None,
            "platformEvent" => g.routine_object(site.to),
            _ => g.object_node(site.to),
        };
        if g.is_configured_dispatch(s) {
            Some(Self::ConfiguredDispatch)
        } else if g.is_by_build_call(s) {
            Some(Self::OverloadByBuild)
        } else if site.conf == Conf::Open {
            Some(Self::UnknownTarget)
        } else if opened.is_some_and(|o| o.kind == al_syntax::ir::ObjectKind::Page)
            && !g.opens_page_modally(s)
        {
            Some(Self::OpenedPage)
        } else if g.is_action_run(s) {
            Some(Self::ActionRun)
        } else {
            None
        }
    }
}

/// One way a `CommitBehavior::Ignore` reaches a routine.
#[derive(Clone, Copy)]
struct IgnoreReach {
    /// The routine that declares it, the hub of an app without source that may declare one, or
    /// what an app that is not loaded calls.
    from: NodeIx,
    /// The app without source that may declare one above `from`.
    unread: Option<crate::program::node::AppRef>,
    /// The first [`AssumedLink`] on the way and its site; `None` when known calls alone get there.
    link: Option<(AssumedLink, Option<SiteIx>)>,
    /// The first `RunModal` of a page on the way.
    modal: Option<SiteIx>,
}

/// Per node: one known way, or else one per kind of first uncertain link.
type IgnoreReaches = HashMap<NodeIx, Vec<IgnoreReach>>;

/// Every node a declared `CommitBehavior::Ignore` may reach. A link the declaring procedure makes
/// itself is what its attribute is there for, so it counts as known, a call to an unknown target
/// included. An app without source may declare one nobody can see, so it counts as known too.
/// A background start opens a session of its own.
fn ignore_reaches(g: &SitedGraph, ix: &Index<'_>, no_dependents: bool) -> IgnoreReaches {
    // From the graph: the model leaves out dependency code the workspace does not call.
    let mut seeds = g.ignores_commits().to_vec();
    let mut out: IgnoreReaches = HashMap::new();
    let mut later: BTreeMap<AssumedLink, Vec<(NodeIx, IgnoreReach)>> = BTreeMap::new();
    // What code outside the program may enter by itself, but for the `EXT_*` procedures.
    let mut entries = g.outside_entries().to_vec();
    // What an app without source may enter in the apps it depends on, or is itself.
    let mut callable: Vec<NodeIx> = Vec::new();
    for (n, key) in g.nodes.iter().enumerate() {
        let n = n as NodeIx;
        let outside = flag::EXT_PUBLIC | flag::EXT_PROTECTED | flag::EXT_FRIEND;
        let mut assume = |kind: AssumedLink| {
            let link = Some((kind, None));
            later.entry(kind).or_default().push((
                n,
                IgnoreReach {
                    from: n,
                    unread: None,
                    link,
                    modal: None,
                },
            ));
        };
        if let Key::Hub(Hub::Callbacks(_)) = key {
            seeds.push(n);
        } else if key.object().is_some() {
            entries.push(n);
        } else if g.flags(n) & outside != 0 {
            callable.push(n);
            if !no_dependents {
                assume(AssumedLink::UnseenApp);
            }
        }
        // The callers the walk itself cannot see, whoever depends on the app: they keep a `no`
        // out where the walk gets there, and a `Commit` stops it before.
        for hidden in g.hidden_callers(n) {
            assume(match *hidden {
                "expressionCaller" => AssumedLink::UnknownTarget,
                _ => AssumedLink::UnseenApp,
            });
        }
    }
    if !no_dependents {
        let link = Some((AssumedLink::UnseenApp, None));
        (later.entry(AssumedLink::UnseenApp).or_default()).extend(entries.iter().map(|&from| {
            let (unread, modal) = (None, None);
            let reach = IgnoreReach {
                from,
                unread,
                link,
                modal,
            };
            (from, reach)
        }));
    }
    callable.extend(entries);
    // The declaring procedures, and the hubs that stand for their own unknown targets.
    let mut own: HashSet<NodeIx> = seeds.iter().copied().collect();
    let mut todo: std::collections::VecDeque<NodeIx> = seeds.iter().copied().collect();
    let start = |from: NodeIx, unread: Option<crate::program::node::AppRef>| {
        let (link, modal) = (None, None);
        let reach = IgnoreReach {
            from,
            unread,
            link,
            modal,
        };
        (from, vec![reach])
    };
    out.extend(seeds.into_iter().map(|n| match g.nodes.get(n as usize) {
        Some(Key::Hub(Hub::Callbacks(app))) => start(n, Some(*app)),
        _ => start(n, None),
    }));
    // The graph's callbacks are what an app without source calls back; it also calls what the
    // apps it depends on declare.
    let calls = g.unread_apps().flat_map(|app| {
        let of = move |n: &NodeIx| g.node_app(*n).is_some_and(|of| g.callable_from(app, of));
        callable.iter().copied().filter(of).map(move |n| (app, n))
    });
    for (app, n) in g.calls_back().iter().copied().chain(calls) {
        if !out.contains_key(&n) {
            out.extend([start(n, Some(app))]);
            todo.push_back(n);
        }
    }
    let onward = |n: NodeIx| {
        (ix.sites_from(n).iter().copied())
            .filter(|&s| g.sites()[s as usize].boundary != Boundary::Background)
    };
    while let Some(n) = todo.pop_front() {
        let reach = out[&n][0];
        for s in onward(n) {
            let to = g.sites()[s as usize].to;
            let link = AssumedLink::of(g, s);
            if let Some(kind) = link.filter(|_| !own.contains(&n)) {
                let link = Some((kind, Some(s)));
                later
                    .entry(kind)
                    .or_default()
                    .push((to, IgnoreReach { link, ..reach }));
            } else if let std::collections::hash_map::Entry::Vacant(e) = out.entry(to) {
                let modal = reach.modal.or(g.opens_page_modally(s).then_some(s));
                e.insert(vec![IgnoreReach { modal, ..reach }]);
                todo.push_back(to);
                if link == Some(AssumedLink::UnknownTarget)
                    && matches!(g.nodes.get(to as usize), Some(Key::Hub(_)))
                {
                    own.insert(to);
                }
            }
        }
    }
    let known: HashSet<NodeIx> = out.keys().copied().collect();
    for kind in AssumedLink::ALL {
        let mut seen: HashSet<NodeIx> = HashSet::new();
        let mut todo = std::collections::VecDeque::from(later.remove(&kind).unwrap_or_default());
        while let Some((n, reach)) = todo.pop_front() {
            if known.contains(&n) || !seen.insert(n) {
                continue;
            }
            out.entry(n).or_default().push(reach);
            todo.extend(onward(n).map(|s| (g.sites()[s as usize].to, reach)));
        }
    }
    out
}

/// `under the CommitBehavior::Ignore of X`, or who may call in under one; after it
/// `, in a page opened with RunModal (a.al:5)` and `, through an opened page (a.al:7)`.
fn reach_words(g: &SitedGraph, ix: &Index<'_>, r: &IgnoreReach) -> String {
    let at = |s: SiteIx| {
        let site = g.sites()[s as usize];
        match site.anchor.map(|a| anchor_place(g, site.from, &a)) {
            Some((file, line)) => format!("{file}:{line}"),
            None => format!("in {}", ix.display(g, site.from)),
        }
    };
    let mut words = match (r.unread, r.link) {
        (Some(app), _) => format!(
            "if code of {}, loaded without source, starts the path there under \
             CommitBehavior::Ignore",
            g.app_identity(app).1
        ),
        (_, Some((AssumedLink::UnseenApp, None)))
            if g.hidden_callers(r.from).contains(&"unboundSubscriber") =>
        {
            let events: BTreeSet<String> = (ix.rows_of(g, r.from).iter())
                .flat_map(|row| &row.attributes_parsed)
                .filter(|a| a.name.eq_fold_identifier("eventsubscriber"))
                .filter_map(|a| Some(format!("{} {}", a.args.get(1)?.text, a.args.get(2)?.text)))
                .collect();
            let event = if events.is_empty() {
                "an event".to_string()
            } else {
                Vec::from_iter(events).join(" or ")
            };
            format!(
                "if {event}, which {} subscribes to, is raised by an app that is not loaded, \
                 under CommitBehavior::Ignore",
                ix.display(g, r.from)
            )
        }
        (_, Some((kind, None))) => format!(
            "if {} calls {} under CommitBehavior::Ignore",
            match kind {
                AssumedLink::UnseenApp => "an app that is not loaded",
                _ => "an expression outside a routine",
            },
            ix.display(g, r.from)
        ),
        _ => format!(
            "under the CommitBehavior::Ignore of {}",
            ix.display(g, r.from)
        ),
    };
    if let Some(s) = r.modal {
        words += &format!(", in a page opened with RunModal ({})", at(s));
    }
    if let Some((kind, Some(s))) = r.link {
        words += &format!(", through {} ({})", kind.names().1, at(s));
    }
    words
}

/// ENG-1095: the `Commit`s a `no` trusts though a `CommitBehavior::Ignore` may switch them off
/// over one kind of [`AssumedLink`].
#[derive(Clone, Debug)]
pub struct CommitAssumption {
    pub kind: AssumedLink,
    /// The routines whose `Commit` is trusted.
    pub count: usize,
    /// At most [`BLOCKER_SAMPLES`].
    pub examples: Vec<String>,
}

/// The assumptions of the routines a walk [`Visitor::relied`] on, by kind.
fn commit_assumptions(v: &Visitor<'_, '_>) -> Vec<CommitAssumption> {
    let Some(under) = v.under_ignore.get() else {
        return Vec::new();
    };
    let g = v.cx.g;
    let relied = v.relied.borrow();
    (AssumedLink::ALL.into_iter())
        .filter(|kind| !v.runs.contains(kind))
        .filter_map(|kind| {
            let of_kind: Vec<String> = (relied.iter())
                .flat_map(|n| under[n].iter().map(move |r| (*n, r)))
                .filter(|(_, r)| r.link.is_some_and(|(k, _)| k == kind))
                .map(|(n, r)| {
                    let who = v.ix.display(g, n);
                    format!("the Commit in {who}, {}", reach_words(g, v.ix, r))
                })
                .collect();
            (!of_kind.is_empty()).then(|| CommitAssumption {
                kind,
                count: of_kind.len(),
                examples: of_kind.into_iter().take(BLOCKER_SAMPLES).collect(),
            })
        })
        .collect()
}

impl<'a, 'c> Visitor<'a, 'c> {
    fn new(
        q: CallersQuestion,
        cx: &'c CallersCx<'a>,
        ix: &'c Index<'a>,
        any_page: Option<bool>,
        under_ignore: &'c std::cell::OnceCell<IgnoreReaches>,
        runs: Vec<AssumedLink>,
    ) -> Self {
        Visitor {
            q,
            config_runs: HashMap::new(),
            config_may_run: HashMap::new(),
            cx,
            ix,
            hops: HashMap::new(),
            parent: HashMap::new(),
            evals: HashMap::new(),
            bodies: HashMap::new(),
            witnesses: Vec::new(),
            open_witnesses: Vec::new(),
            witness_keys: HashSet::new(),
            uncertain_witness_count: 0,
            next_words: None,
            next_write: None,
            witness_count: 0,
            open_witness_count: 0,
            blockers: BTreeMap::new(),
            blocker_keys: HashSet::new(),
            blocked_counts: BTreeMap::new(),
            by_build: HashSet::new(),
            entries: BTreeMap::new(),
            entry_words: BTreeMap::new(),
            uncaught: None,
            stopped: BTreeMap::new(),
            commit_behavior: BTreeSet::new(),
            try_function_callers: BTreeSet::new(),
            not_intercepted: BTreeSet::new(),
            tests: BTreeSet::new(),
            unrecognized: BTreeSet::new(),
            nodes: HashSet::new(),
            behavior_done: HashSet::new(),
            facts: HashMap::new(),
            may_run: false,
            guards: Default::default(),
            page_stops: HashSet::new(),
            user_saves: HashSet::new(),
            rows_done: HashSet::new(),
            row_writes: HashMap::new(),
            under_ignore,
            runs,
            relied: Default::default(),
            stopped_commits: BTreeMap::new(),
            committed: HashMap::new(),
            called_commits: BTreeMap::new(),
            any_page,
            any_page_open: [false; 2],
            met_page: false,
            user_pages: BTreeSet::new(),
            newly_judged: false,
            open_pages: BTreeSet::new(),
            unread_opener: false,
            walked: None,
            unsure_test: None,
            blocks: Vec::new(),
            unseen: BTreeSet::new(),
            openers: BTreeSet::new(),
        }
    }

    /// What an edge into node `to` enters, for the trap rule: an object node
    /// (an object run's target), else the node's routine row.
    fn trap_callee(&self, to: NodeIx) -> TrapCallee<'a> {
        let g = self.cx.g;
        match g.object_node(to) {
            Some(o) => TrapCallee::Object {
                codeunit: o.kind == al_syntax::ir::ObjectKind::Codeunit,
            },
            None => TrapCallee::Routine(self.ix.row_for(g, to, None)),
        }
    }

    fn block(
        &mut self,
        kind: &'static str,
        key: String,
        detail: String,
        at: Option<(String, u32)>,
    ) {
        if !self.blocker_keys.insert((kind, key.clone())) {
            return;
        }
        if self.any_page.is_some() {
            self.blocks.push((kind, key, detail, at));
            return;
        }
        *self.blocked_counts.entry(kind).or_default() += 1;
        let rows = self.blockers.entry(kind).or_default();
        if rows.len() < BLOCKER_SAMPLES {
            rows.push(ProveBlocker {
                kind,
                detail,
                // A blocker anchor's line is the model's 0-based row (prove
                // writes it 1-based); `at` is already 1-based.
                anchor: at.map(|(file, line)| BlockerAnchor {
                    source_kind: "source".into(),
                    file: Some(file),
                    line: Some(line.saturating_sub(1)),
                    column: None,
                    excerpt: None,
                }),
            });
        }
    }

    /// The path from state `s` down to its root, starting with `s`'s node.
    fn path_of(&self, s: WalkState) -> Vec<PathHop> {
        let g = self.cx.g;
        let mut out = Vec::new();
        let mut cur = s;
        loop {
            let (file, line, boundary, next) = match self.parent.get(&cur) {
                Some((child, site)) => {
                    let st = &g.sites()[*site as usize];
                    let (file, line) = st
                        .anchor
                        .map(|a| anchor_place(g, st.from, &a))
                        .map_or((None, None), |(f, l)| (Some(f), Some(l)));
                    (file, line, Some(boundary_str(g, *site)), Some(*child))
                }
                None => (None, None, None, None),
            };
            out.push(PathHop {
                display: self.ix.display(g, cur.node),
                stable_id: g.stable_id(cur.node),
                file,
                line,
                boundary,
                hub: crate::engine::l5::routine_rollup::hub_kind_of(g, cur.node),
            });
            match next {
                Some(n) if out.len() < 64 => cur = n,
                _ => break,
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn witness(
        &mut self,
        kind: &'static str,
        caller: NodeIx,
        site: SiteIx,
        from: WalkState,
        detail: String,
        at: Option<(String, u32)>,
        caller_dependent: bool,
        uncertain: bool,
    ) {
        // The human words set for this witness (r3 H4), if any.
        let words = self.next_words.take();
        let write = self.next_write.take();
        let walked = self.walked.unwrap_or(from);
        if self.past_a_page(from) && (from.ext & UNCERTAIN != 0 || from.tier == Tier::OnlyOpen) {
            let why = if from.ext & UNCERTAIN != 0 {
                "whether this call opens the page with RunModal is not known".to_string()
            } else {
                // The path of the walk above any page starts at the hub that opens one.
                match self.path_of(walked).as_slice() {
                    [.., opener, hub] if self.any_page.is_some() && hub.hub.is_some() => format!(
                        "whether the page that {} opens is this one is not known",
                        opener.display
                    ),
                    _ => "whether the call opens this page is not known".to_string(),
                }
            };
            self.block(
                "order-unknown",
                format!("{caller}|{site}|{kind}|page"),
                format!("{}: {detail}; {why}", self.ix.display(self.cx.g, caller)),
                at,
            );
            return;
        }
        if self.may_run {
            let what = format!("{}: {detail}", self.ix.display(self.cx.g, caller));
            return self.block_may_run(format!("{caller}|{site}|{kind}"), what, at);
        }
        if !self.witness_keys.insert((caller, site, kind, uncertain)) {
            return;
        }
        let g = self.cx.g;
        let st = &g.sites()[site as usize];
        // The witness's path is open when the state it came from was, or the
        // site itself is (a hub's stand-in edge).
        let tier = if st.boundary == Boundary::Open || g.is_by_build_call(site) {
            Tier::OnlyOpen
        } else if g.flags(caller) & flag::LOCAL == 0 {
            from.tier.max(Tier::ThroughDependency)
        } else {
            from.tier
        };
        // ENG-382: a write unknown code may have ended is a candidate, at its own tier.
        let open = tier == Tier::OnlyOpen || uncertain;
        self.witness_count += 1;
        if open {
            self.open_witness_count += 1;
            self.uncertain_witness_count += usize::from(uncertain);
            if self.open_witnesses.len() >= OPEN_WITNESSES {
                return;
            }
        } else if self.witnesses.len() >= MAX_WITNESSES {
            return;
        }
        let guards = self.witness_guards(site, walked, write.as_ref());
        let hops = self.hops.get(&walked).copied().unwrap_or(0) + 1;
        let mut path = vec![PathHop {
            display: self.ix.display(g, caller),
            stable_id: g.stable_id(caller),
            file: st.anchor.map(|a| anchor_place(g, st.from, &a).0),
            line: st.anchor.map(|a| a.start_line + 1),
            boundary: Some(boundary_str(g, site)),
            hub: crate::engine::l5::routine_rollup::hub_kind_of(g, caller),
        }];
        path.extend(self.path_of(walked));
        let w = Witness {
            kind,
            words,
            detail,
            file: at.as_ref().map(|a| a.0.clone()),
            line: at.map(|a| a.1),
            entry: None,
            entry_word: None,
            hops,
            tier,
            path,
            caller_dependent,
            after_unknown_code: uncertain,
            guards,
        };
        if open {
            self.open_witnesses.push(w);
        } else {
            self.witnesses.push(w);
        }
    }

    /// ENG-382 (design §6): the guards of a witness at `site` reached from `from`: around its
    /// decisive `write` (a site of the same routine, read from its own anchor), around
    /// `site`, and around each site of the path down to R. None without the pinned read; a
    /// site whose text cannot be read adds none (display only).
    fn witness_guards(
        &mut self,
        site: SiteIx,
        from: WalkState,
        write: Option<&crate::program::body::features::PAnchor>,
    ) -> Vec<(String, crate::engine::resident::guards::Guard)> {
        use crate::engine::resident::guards::{anchor_guards_cached, site_guards_cached};
        let Some(inputs) = self.cx.inputs else {
            return Vec::new();
        };
        let g = self.cx.g;
        let mut out = Vec::new();
        let st = g.sites()[site as usize];
        if let (Some(w), Some(a)) = (write, st.anchor) {
            let at = crate::program::impact_graph::sited::Anchor {
                unit: a.unit,
                start_line: w.start_line,
                start_col: w.start_column,
                end_line: w.end_line,
                end_col: w.end_column,
            };
            let file = anchor_place(g, st.from, &at).0;
            for gd in
                anchor_guards_cached(inputs, g, st.from, &at, &mut self.guards).unwrap_or_default()
            {
                out.push((file.clone(), gd));
            }
        }
        let mut sites = vec![site];
        let mut cur = from;
        while let Some((child, s)) = self.parent.get(&cur) {
            sites.push(*s);
            cur = *child;
            if sites.len() >= 64 {
                break;
            }
        }
        for s in sites {
            let Some(a) = g.sites()[s as usize].anchor else {
                continue;
            };
            let file = anchor_place(g, g.sites()[s as usize].from, &a).0;
            for gd in site_guards_cached(inputs, g, s, &mut self.guards).unwrap_or_default() {
                out.push((file.clone(), gd));
            }
        }
        out
    }

    /// Evaluate edge `site` (caller `C` = its `from`) for the question.
    fn eval(&mut self, from: WalkState, site: SiteIx) -> SiteEval {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        let c = st.from;
        let cf = g.flags(c);
        // A hub or an object node has no body: nothing to evaluate (a hub
        // makes the path `OnlyOpen`, a blocker of its own).
        if cf & flag::HUB != 0 || g.object_node(c).is_some() {
            return SiteEval::default();
        }
        if self.any_page.is_some() && g.is_page_run_hub(from.node) {
            self.openers.insert(self.ix.display(g, c));
        }
        // An error crossing an event dispatch is decided by the publisher's
        // declaration alone, so its body facts are not needed (a symbol-only
        // publisher, such as System's `OnCompanyOpenCompleted`, has none).
        if self.q == CallersQuestion::InterceptErrors && st.boundary == Boundary::EventDispatch {
            return self.eval_intercept_dispatch(from, site, c);
        }
        if let Some(&(r, body)) = self.bodies.get(&site) {
            return self.eval_at(from, site, r, body);
        }
        let unit = st.anchor.map(|a| g.unit(a.unit).to_string());
        // Engine limits B2: of the routine's rows in the site's file (two
        // `#if` arms of one routine are two rows of one file), the one whose
        // body holds the site.
        let holding = match (&st.anchor, &unit) {
            (Some(a), Some(u)) => self
                .ix
                .rows_of(g, c)
                .into_iter()
                .find(|r| body_site(r, u, a).is_some()),
            _ => None,
        };
        let Some(r) = holding.or_else(|| self.ix.row_for(g, c, unit.as_deref())) else {
            let d = self.ix.display(g, c);
            // Code that may open any page, and what calls it: the `no` names that assumption.
            if self.any_page.is_some() {
                self.unseen.insert(d);
                return SiteEval::default();
            }
            self.block(
                "order-unknown",
                d.clone(),
                format!("{d}: no body facts in the model (code the analysis did not load)"),
                None,
            );
            return SiteEval::default();
        };
        let body = match (&st.anchor, &unit) {
            (Some(a), Some(u)) => body_site(r, u, a),
            _ => None,
        };
        self.bodies.insert(site, (r, body));
        self.eval_at(from, site, r, body)
    }

    /// [`Self::eval`] once the caller's row and the call in it are found: they are the same however
    /// the walk came here.
    fn eval_at(
        &mut self,
        from: WalkState,
        site: SiteIx,
        r: &'a ModelRoutine,
        body: Option<BodySite<'a>>,
    ) -> SiteEval {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        let c = st.from;
        let at = st.anchor.map(|a| anchor_place(g, c, &a));
        // Async: a background start begins a new session (and transaction).
        if let Some(BodySite::Call(cs)) = &body
            && background_start(cs).is_some()
        {
            return SiteEval {
                stop: Some("background-start"),
                bits: 0,
            };
        }
        match self.q {
            CallersQuestion::PendingWrites => self.eval_pending(from, site, c, r, body, at),
            CallersQuestion::InterceptErrors => {
                // ENG-322: whether the call that opens the page gets this error ([`Self::past_page_code`]).
                let mut from = from;
                if is_page(g, st.to)
                    || st.via() == "platformEvent" && page_routine_name(g, st.to).is_some()
                    || self.any_page.is_some() && g.is_page_run_hub(st.to)
                {
                    let modal_only = from.ext & MODAL_ONLY != 0
                        || self.any_page == Some(true) && g.is_page_run_hub(st.to);
                    let window = match &body {
                        Some(BodySite::Call(cs)) => window_call(cs, r),
                        _ => None,
                    };
                    match window {
                        Some(WindowCall::PageRunModal) => {}
                        Some(WindowCall::PageRun) if !modal_only => {}
                        // A test's: measured in a test session, where it gets the error too.
                        Some(WindowCall::PageRun)
                            if matches!(&body, Some(BodySite::Call(cs))
                                if cs.under_asserterror == Some(true)) => {}
                        Some(WindowCall::PageRun) => {
                            // What opened the page that this code runs in may still collect.
                            self.user_pages.insert((st.to, 0));
                            return SiteEval {
                                stop: Some("page-event"),
                                bits: 0,
                            };
                        }
                        _ => from.ext |= UNCERTAIN,
                    }
                }
                let mut e = self.eval_intercept(from, site, c, r, body, at);
                e.bits |= from.ext & UNCERTAIN;
                e
            }
            CallersQuestion::NonInteractive => self.eval_gui(site, c, r, at),
        }
    }

    /// ENG-762: `id` writes nothing by code ([`Self::cone_write`]), and something through a
    /// configured dispatch.
    fn writes_only_through_arms(&self, id: &str) -> bool {
        self.cx.cone_derived.code_and_arms().arms.may_write(id) && self.cone_write(id).is_none()
    }

    /// Whether `id`'s cone may write at all, by code or through a configured dispatch (ENG-762).
    fn may_write(&self, id: &str) -> bool {
        self.cone_write(id).is_some() || self.cx.cone_derived.code_and_arms().arms.may_write(id)
    }

    /// What `id`'s cone may write by code, as shown, and whether it surely is a write
    /// (`CodeCone::unnamed_write_of`): its first physical table, else one with no name.
    fn cone_write(&self, id: &str) -> Option<(String, bool)> {
        let cd = self.cx.cone_derived;
        let table = cd
            .code_only()
            .physical_write_ids_of(id)
            .map(|i| cd.resolve_res(i))
            .min();
        table
            .map(|t| (self.ix.table(t).to_string(), true))
            .or_else(|| {
                let (what, sure) = self.unnamed_write_of(id)?;
                Some((what.to_string(), sure))
            })
    }

    /// ENG-1026: [`Self::cone_write`] of `sub`, an event's subscriber. A write only on a record the
    /// event hands it is sure only when that is a stored one: `raised_stored`, by the parameter's name.
    fn subscriber_write(
        &self,
        sub: &ModelRoutine,
        raised_stored: impl Fn(&str) -> bool,
    ) -> Option<(String, bool)> {
        let cd = self.cx.cone_derived;
        let code = cd.code_only();
        let written = code.written_parameters(&sub.id);
        let stored = |t: &str| {
            sub.record_variables.iter().any(|v| {
                v.table_id.as_deref() == Some(t)
                    && v.parameter_index.is_some_and(|i| written.contains(&i))
                    && raised_stored(&v.name)
            })
        };
        let only_handed: Vec<_> = code.written_only_through_parameters(&sub.id).collect();
        let (doubted, sure): (Vec<_>, Vec<_>) = code
            .physical_write_ids_of(&sub.id)
            .partition(|id| only_handed.contains(id) && !stored(cd.resolve_res(*id)));
        let first = |ids: Vec<_>| ids.into_iter().map(|id| cd.resolve_res(id)).min();
        let named = |t: &str| self.ix.table(t).to_string();
        let unnamed = self.unnamed_write_of(&sub.id);
        let mut sure: Vec<&str> = sure.into_iter().map(|id| cd.resolve_res(id)).collect();
        sure.sort_unstable();
        let runs = |t: &&str| self.surely_writes(&sub.id, t);
        let doubted = first(doubted).or(sure.first().copied());
        match (sure.iter().copied().find(runs), unnamed, doubted) {
            (Some(t), ..) => Some((named(t), true)),
            (_, Some((what, true)), _) => Some((what.to_string(), true)),
            (.., Some(t)) => Some((named(t), false)),
            (_, unsure, _) => unsure.map(|_| ("a table that is not known".to_string(), false)),
        }
    }

    /// `CodeCone::unnamed_write_of`, and (ENG-1026) a write the summary leaves out
    /// ([`UnknownCode::hidden`]), never a sure one. Nor is one only behind an edge that may not run.
    fn unnamed_write_of(&self, id: &str) -> Option<(&'static str, bool)> {
        let hidden = || {
            let hidden = self.cx.unknown?.hidden?;
            hidden.contains(id).then_some((HIDDEN_WRITE, false))
        };
        let code = self.cx.cone_derived.code_only();
        let written = code.unnamed_write_of(id);
        let written = written.map(|(w, sure)| (w, sure && self.surely_writes(id, UNNAMED)));
        written.or_else(hidden)
    }

    /// ENG-949: a write of `r` at a site `at` takes that has no table to name (IsolatedStorage, a
    /// RecordRef on a table not known): what it is, where, and whether it surely is a write. A
    /// sure one first.
    fn unnamed_write(
        &self,
        r: &'a ModelRoutine,
        at: impl Fn(&str) -> bool,
        facts: &CallerFacts,
    ) -> Option<(String, &'a crate::program::body::features::PAnchor, bool)> {
        let mut found = Vec::new();
        for o in &r.record_operations {
            let temp = o.temp_state.get(r);
            if o.table_id.is_none()
                && crate::engine::l5::op_classification::is_db_write(&o.op)
                && !crate::program::body::features::temp_state_suppresses(temp)
                && (at(&o.id) || at(statement_site(&o.id)))
            {
                let what = format!(
                    "{} on {}, on a table that is not known, before the call",
                    o.op, o.record_variable_name
                );
                found.push((
                    what,
                    &o.source_anchor,
                    temp.is_some_and(|t| t.known_value() == Some(false)),
                ));
            }
        }
        for c in r.call_sites.iter().filter(|c| at(&c.id)) {
            if store_write_site(c) {
                found.push((
                    format!("{} before the call", c.callee_text),
                    &c.source_anchor,
                    true,
                ));
            }
        }
        for w in &facts.fwd {
            let (site, to) = w;
            let Some(site) = site.as_deref().map(statement_site) else {
                continue;
            };
            if !at(site) {
                continue;
            }
            let code = self.cx.cone_derived.code_only();
            let Some((what, sure)) = self.unnamed_write_of(to) else {
                continue;
            };
            let row = self.ix.by_id.get(to.as_str()).copied();
            let call = r.call_sites.iter().find(|c| c.id == site);
            if call.is_some_and(|c| is_checked_run(c, row)) {
                continue;
            }
            let anchor = call.map(|c| &c.source_anchor).or_else(|| {
                r.record_operations
                    .iter()
                    .find(|o| statement_site(&o.id) == site)
                    .map(|o| &o.source_anchor)
            });
            if let Some(anchor) = anchor {
                let name = row.map_or("a call", |x| x.name.as_str());
                found.push((
                    format!("a write on {what} in {name}, which runs before the call"),
                    anchor,
                    // One that may commit may have ended its own write.
                    sure && !code.may_commit_any(to) && !facts.may.contains(w),
                ));
            }
        }
        found.sort_by_key(|(_, a, sure)| (!sure, a.start_line, a.start_column));
        found.into_iter().next()
    }

    /// ENG-942: R runs in the trigger of `r`'s operation at `body`. What a subscriber of the same
    /// operation's "before" event wrote is pending there: BC runs the event first, then the
    /// trigger. `DeleteAll` and `ModifyAll` run both once per record, so there the "after"
    /// event's subscribers have run for the record before; so have they in a loop (`repeats`).
    /// Returns the path bits: [`PENDING`], or [`UNCERTAIN`] when only unknown code ran first.
    #[allow(clippy::too_many_arguments)]
    fn earlier_subscribers(
        &mut self,
        from: WalkState,
        site: SiteIx,
        c: NodeIx,
        r: &'a ModelRoutine,
        body: &BodySite<'a>,
        repeats: bool,
        at: Option<(String, u32)>,
    ) -> u8 {
        let ix = self.ix;
        let call = statement_site(body.id());
        let ro = r
            .record_operations
            .iter()
            .find(|o| statement_site(&o.id) == call);
        let name = ro.map_or("the operation", |o| o.op.as_str());
        let bulk = ["deleteall", "modifyall"].contains(&name.fold_identifier().as_str());
        // An import inserts record by record too, in an order nobody measured.
        let import = ro.is_some_and(|o| {
            crate::program::model::program_calls::dataset_op_callsite(&o.id).is_some()
        });
        let pass_commits =
            repeats && crate::engine::l5::pending_writes::commits_later_in_pass(r, call);
        let u_in = from.ext & UNCERTAIN != 0;
        let cone = self.cx.cone_derived.code_and_arms();
        let mut bits = 0;
        for e in ix.table_events_of(&r.id) {
            if statement_site(e.site) != call {
                continue;
            }
            let before = e.event.is_some_and(|m| {
                crate::engine::l5::transaction_spans::is_before_event(&m.event_id)
            });
            if !(before || bulk || repeats || import) {
                continue;
            }
            let when = if before {
                "before the trigger"
            } else {
                "for the record before"
            };
            let sub = ix
                .by_id
                .get(e.to)
                .map_or("a subscriber", |s| s.name.as_str());
            let who = format!("{sub}, a subscriber of the table event that {name} raises {when}");
            let key = format!("{call}~{}", e.to);
            // The event's record is the operation's.
            let table = match ix.by_id.get(e.to) {
                Some(sub) => self.subscriber_write(sub, |_| {
                    ro.is_some_and(|o| {
                        Handed::of(o.temp_state.get(r), &r.id, Some(self.cx.handed))
                            == Handed::Physical
                    })
                }),
                None => self.cone_write(e.to),
            };
            let unknown = self.cx.unknown.is_some_and(|u| u.reach.contains(e.to));
            if e.open {
                let may_commit = unknown || cone.code.may_commit_any(e.to);
                if before && may_commit {
                    bits |= UNCERTAIN;
                }
                if table.is_some() || may_commit || cone.arms.may_write(e.to) {
                    let doubt =
                        "gets a copy of the record in some build, so what it writes is not certain";
                    self.block(
                        "effects-incomplete",
                        key,
                        format!("{who}, {doubt}"),
                        at.clone(),
                    );
                }
                continue;
            }
            if before && unknown {
                // It may commit what ran before the operation.
                bits |= UNCERTAIN;
            }
            if !before && !bulk && pass_commits {
                // What it wrote for the record before is committed. Where a CommitBehavior may stop
                // that Commit, the loop rule of `eval_pending` says so: it reads subscribers too.
                continue;
            }
            let doubt = match table {
                Some(_) if e.event.is_some_and(|m| m.may_not_run()) => "may not run",
                Some(_) if unknown => "writes and may run unknown code, which may commit",
                Some(_) if !(before || bulk || repeats) => "writes and may have run already",
                Some((_, false)) => {
                    "may write, unless its record is temporary or that code does not run"
                }
                Some((t, _)) if !cone.code.may_commit_any(e.to) => {
                    let detail = format!("a write on {t} by {who}");
                    self.witness(
                        "pending-write",
                        c,
                        site,
                        from,
                        detail,
                        at.clone(),
                        false,
                        u_in,
                    );
                    bits |= PENDING;
                    continue;
                }
                Some(_) if self.commits_its_writes(e.to) => {
                    let nodes = (ix.by_id.get(e.to))
                        .map(|s| self.cx.g.nodes_with_stable_id(&s.stable_routine_id))
                        .unwrap_or_default();
                    if let Some(n) = nodes.into_iter().find(|n| self.commits_may_be_ignored(*n)) {
                        let why = self.ignore_words(n);
                        self.block(
                            "effects-incomplete",
                            key,
                            format!("{who}, writes and commits: {STOPPED_COMMIT}, {why}"),
                            at.clone(),
                        );
                    }
                    continue;
                }
                Some(_) => "writes and may commit",
                None if unknown => "may run unknown code",
                None if cone.arms.may_write(e.to) => {
                    self.block(
                        crate::engine::l5::prove::CONFIGURED_DISPATCH,
                        key,
                        format!("{who}, writes only through a configured dispatch"),
                        at.clone(),
                    );
                    continue;
                }
                None => continue,
            };
            self.block(
                "effects-incomplete",
                key,
                format!("{who}, {doubt}"),
                at.clone(),
            );
        }
        // A firm write may be the last to run, after the unknown code.
        if bits & PENDING != 0 { PENDING } else { bits }
    }

    /// ENG-942: whether subscriber `id`, which writes and may commit, surely commits after its
    /// last write, unless a caller's `[CommitBehavior]` stops it ([`Self::commits_may_be_ignored`]).
    /// Asked for few routines, so it reads the model's edges once each.
    fn commits_its_writes(&self, id: &str) -> bool {
        let Some(sub) = self.ix.by_id.get(id).copied() else {
            return false;
        };
        let calls = &self.ix.model.calls;
        let object = self.ix.objects.get(sub.object_id.as_str()).copied();
        let held = crate::engine::l5::commit_scope::declared(sub, object).is_some();
        if self.ix.collided.contains(id) || !calls.keeps(sub) || held {
            return false;
        }
        crate::engine::l5::pending_writes::commits_last(sub, &self.write_sites(sub))
    }

    /// The sites of `sub` that may write a record that is not surely temporary, or call what does.
    fn write_sites(&self, sub: &'a ModelRoutine) -> BTreeSet<&'a str> {
        let id = sub.id.as_str();
        let calls = &self.ix.model.calls;
        let own = sub
            .record_operations
            .iter()
            .filter(|o| {
                crate::engine::l5::op_classification::is_db_write(&o.op)
                    && !crate::program::body::features::temp_state_suppresses(o.temp_state.get(sub))
            })
            .map(|o| o.id.as_str());
        let stored = sub.call_sites.iter().filter(|c| store_write_site(c));
        let called = calls
            .kept_edges()
            .iter()
            .filter(|e| e.from == id)
            .filter(|e| {
                let to = match &e.target {
                    CallTarget::One(to) => to.as_str(),
                    // No write is known at an open call: what `id` reaches is then unknown too, and both
                    // users of this list ask that first.
                    CallTarget::OneOf { .. } | CallTarget::NotKnown => return false,
                };
                if self.cone_write(to).is_none() && !self.writes_only_through_arms(to) {
                    return false;
                }
                // A checked run commits what it wrote, or rolls it back (measured, ENG-949).
                let row = self.ix.by_id.get(to).copied();
                let call = sub.call_sites.iter().find(|c| c.id == e.callsite_id);
                !call.is_some_and(|c| is_checked_run(c, row))
            })
            .map(|e| e.callsite_id.as_str());
        own.chain(stored.map(|c| c.id.as_str()))
            .chain(called)
            .map(statement_site)
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_pending(
        &mut self,
        from: WalkState,
        site: SiteIx,
        c: NodeIx,
        r: &'a ModelRoutine,
        body: Option<BodySite<'a>>,
        at: Option<(String, u32)>,
    ) -> SiteEval {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        let display = self.ix.display(g, c);
        // ENG-382: unknown code below this frame may have ended its transaction.
        let u_in = from.ext & UNCERTAIN != 0;
        // Above a publisher: the other subscribers of the event.
        if st.boundary == Boundary::EventDispatch {
            let mut bits = 0;
            let mut firm = false;
            for &s2 in self.ix.sites_from(c) {
                let o = g.sites()[s2 as usize];
                if o.boundary != Boundary::EventDispatch || o.to == st.to {
                    continue;
                }
                let Some(sub) = self.ix.row_for(g, o.to, None) else {
                    continue;
                };
                // An event binds its parameters by name.
                let wrote = self.subscriber_write(sub, |name| {
                    r.parameters.iter().any(|p| {
                        event_param_names_match(&p.name, name)
                            && (self.cx.handed)(&r.id, p.index) == Handed::Physical
                    })
                });
                // ENG-382 (design §4.1 (c)): a sibling whose cone may reach unknown code has
                // every write open (it may commit them), and may end what is pending above.
                let unknown = self
                    .cx
                    .unknown
                    .is_some_and(|u| u.reach.contains(sub.id.as_str()));
                let sd = self.ix.display(g, o.to);
                let place = Some((
                    sub.source_anchor.source_unit_id.to_string(),
                    sub.source_anchor.start_line + 1,
                ));
                // ENG-1281: one raise with a stored record is a way on which it writes.
                let may_leave = self.leaves_for_handed(r, sub, &|id, i| {
                    (self.cx.handed)(id, i) == Handed::Physical
                });
                // ENG-452: what a sibling of an isolated event wrote ended with its own transaction.
                if let Some((t, true)) = &wrote
                    && !may_edges::bound_by_hand(&o)
                    && !may_leave
                    && !self.ix.isolated_in_every_build(r)
                {
                    let uncertain = u_in || unknown;
                    self.witness(
                        "pending-write",
                        o.to,
                        site,
                        from,
                        format!(
                            "sibling subscriber {sd} of the same event may write {t} \
                             (subscribers run in an unknown order)"
                        ),
                        place,
                        false,
                        uncertain,
                    );
                    bits |= PENDING;
                    firm |= !uncertain;
                } else if unknown {
                    self.block(
                        "effects-incomplete",
                        format!("{display}~{sd}"),
                        format!(
                            "sibling subscriber {sd} of the same event may run unknown code \
                             (subscribers run in an unknown order)"
                        ),
                        place,
                    );
                    // The target may run first, so the publisher's frames stay firm on some
                    // path unless unknown code is below (sol r2 P2, Fable r2fix).
                    bits |= if u_in { UNCERTAIN } else { CANDIDATE };
                } else {
                    if self.cx.cone_derived.code_and_arms().arms.may_write(&sub.id) {
                        let only = if wrote.is_none() {
                            "writes only"
                        } else {
                            "may write"
                        };
                        self.block(
                            crate::engine::l5::prove::CONFIGURED_DISPATCH,
                            format!("{display}~{sd}"),
                            format!(
                                "sibling subscriber {sd} of the same event {only} through a \
                                 configured dispatch (subscribers run in an unknown order)"
                            ),
                            place.clone(),
                        );
                    }
                    if let Some((t, sure)) = wrote {
                        let unless = if !sure {
                            "its record is temporary or that code does not run"
                        } else if self.ix.isolated_in_every_build(r) {
                            "it runs in a transaction of its own (the event is isolated)"
                        } else if may_leave && may_edges::bound_by_hand(&o) {
                            "it leaves at its start or nothing binds its codeunit \
                             (`EventSubscriberInstance = Manual`)"
                        } else if may_leave {
                            "it leaves at its start, as it does for a temporary record or without \
                             `RunTrigger`"
                        } else {
                            "nothing binds its codeunit (`EventSubscriberInstance = Manual`)"
                        };
                        self.block(
                            "effects-incomplete",
                            format!("{display}~{sd}"),
                            format!(
                                "sibling subscriber {sd} of the same event may write {t}, unless \
                                 {unless}"
                            ),
                            place,
                        );
                    }
                }
            }
            // A firm write is pending whatever else: the path counts its entries as firm.
            // Only candidates, none uncertain for unknown code below or beside: the target may
            // run first with the publisher's frames' writes pending, so keep looking above for
            // a firm one, as master did (sol r2 P2).
            if firm {
                bits &= !UNCERTAIN;
            } else if bits & PENDING != 0 && !u_in && bits & UNCERTAIN == 0 {
                bits = CANDIDATE;
            } else if bits & PENDING != 0 {
                bits |= UNCERTAIN;
            }
            return SiteEval { stop: None, bits };
        }
        if has_attr(r, "TryFunction") {
            self.try_function_callers.insert(display.clone());
            self.block(
                "tryfunction-caller",
                display.clone(),
                format!(
                    "{display} is a TryFunction: writes inside a try function follow a server \
                     setting the analysis does not model"
                ),
                at,
            );
            return SiteEval::default();
        }
        let Some(body) = body else {
            self.block(
                "order-unknown",
                format!("{display}#{site}"),
                format!("{display}: the call site is not in its body facts"),
                at,
            );
            return SiteEval::default();
        };
        if let BodySite::Call(cs) = &body
            && checked_run(cs, self.trap_callee(st.to))
        {
            return SiteEval {
                stop: Some("checked-run"),
                bits: 0,
            };
        }
        let mut bits = 0;
        let target_site = statement_site(body.id());
        // R runs inside a write's trigger.
        // ENG-949: an operation of an XmlPort import, or on a call's result, sits at its call.
        let ops: Vec<_> = match &body {
            BodySite::Record(ro) => vec![*ro],
            BodySite::Call(cs) => r
                .record_operations
                .iter()
                .filter(|o| statement_site(&o.id) == cs.id)
                .collect(),
        };
        // An import has several operations: the ones the model's own edges into this trigger start
        // from, else (a table event) every one of the boundary's kind.
        let triggers = self.ix.rows_of(g, st.to);
        let several = ops.len() > 1;
        let own: HashSet<&str> = if several {
            // A trigger's edge names the one trigger, so `calls_of` has it.
            let calls = self.ix.calls_of(&r.id).iter();
            calls
                .filter(|(at, _)| statement_site(at) == target_site)
                .filter(|(_, to)| triggers.iter().any(|t| *to == t.id))
                .map(|&(at, _)| at)
                .collect()
        } else {
            HashSet::new()
        };
        let mut inside = Vec::new();
        let ix = self.ix;
        // ENG-1126: a page's save runs, in this order, the page's own code, the table's "before"
        // event, the table's trigger, the write, and the "after" event, as measured in a web
        // client: only the last has the save's own write open. A table extension's `OnAfterModify`
        // was measured under code's own `Modify` alone, where the row is written before it.
        let page_save = (ops.iter().copied()).find(|o| {
            o.id.ends_with(crate::program::model::workspace::PAGE_SAVE_OP_SUFFIX)
        });
        let phase = |to: &str| {
            let event = ix
                .table_events_of(&r.id)
                .iter()
                .find(|e| e.to == to && statement_site(e.site) == target_site)
                .and_then(|e| e.event?.event_id.split_once("/event/"));
            if let Some((_, name)) = event {
                return PageSavePhase::of_event(name);
            }
            let Some(t) = ix.by_id.get(to) else {
                return PageSavePhase::Page;
            };
            let of_table = (ix.objects.get(t.object_id.as_str()))
                .is_some_and(|o| o.object_type.fold_identifier().starts_with("table"));
            // Else the page's own trigger, or a subscriber to the page's own event.
            if of_table && !has_attr(t, "EventSubscriber") {
                PageSavePhase::of_table_trigger(&t.name.fold_identifier())
            } else {
                PageSavePhase::Page
            }
        };
        // The site runs a trigger, or an event's publisher, whose subscriber is below it.
        let own_phase = match &g.nodes[st.to as usize] {
            crate::program::impact_graph::project::Key::Routine(id) => {
                if is_page_kind(id.object.kind) {
                    PageSavePhase::Page
                } else if st.via() == "tableEvent" {
                    PageSavePhase::of_event(id.name_lc.as_str())
                } else {
                    PageSavePhase::of_table_trigger(id.name_lc.as_str())
                }
            }
            _ => PageSavePhase::Table,
        };
        let before_the_write = page_save.is_some() && own_phase != PageSavePhase::After;
        let handed = self.cx.handed;
        let save_writes = page_save.is_some_and(|o| {
            Handed::of(o.temp_state.get(r), &r.id, Some(&handed)) != Handed::Temporary
        });
        // The caller's forward sites and its unresolved sites, once per caller row.
        let facts = self.caller_facts(c, r);
        let cx = self.cx;
        let may_commit = |to: &str| {
            use crate::engine::l4::cone_derived::{MAY_COMMIT, RUN_COMMITS, XPart};
            let cone = cx.cone_derived.code_and_arms();
            cx.unknown.is_some_and(|u| u.reach.contains(to))
                || cone.code.may_commit_any(to)
                || cone.arms.conditional_flags_of(to) & MAY_COMMIT != 0
                || cone.arms.x_kinds(to, XPart::OnlyX) & RUN_COMMITS != 0
        };
        let unseen = page_save.is_some_and(|o| {
            let open = cx.unknown.and_then(|u| u.open_ops);
            open.is_some_and(|ops| ops.contains(o.id.as_str()))
        });
        // An extension's `OnAfterModify` may have committed the write before the "after" event, one
        // that isn't loaded too.
        let committed = page_save.is_some()
            && own_phase == PageSavePhase::After
            && (unseen
                || facts.fwd.iter().any(|(s, to)| {
                    s.as_deref().map(statement_site) == Some(target_site)
                        && phase(to) == PageSavePhase::ExtensionAfter
                        && may_commit(to)
                }));
        for &ro in &ops {
            let Boundary::TriggerOf { op } = st.boundary else {
                break;
            };
            let op_name = op
                .map(|i| RECORD_OPS[i as usize])
                .unwrap_or(ro.op.as_str())
                .fold_identifier();
            let raises = if own.is_empty() {
                !several || op_name.eq_fold_identifier(&ro.op)
            } else {
                own.contains(ro.id.as_str())
            };
            if !raises || before_the_write || committed {
                continue;
            }
            if ["insert", "modify", "delete", "rename"].contains(&op_name.as_str()) {
                let ts = ro.temp_state.get(r);
                let temp = Handed::of(ts, &r.id, Some(&handed)) == Handed::Temporary;
                inside.push((
                    ro,
                    temp,
                    ts.is_some_and(|t| t.kind == "parameter-dependent"),
                ));
            }
        }
        let named = |ro: &crate::program::model::workspace::ModelRecordOperation| {
            let table = ro.table_id.as_deref();
            let table = table.map_or_else(|| ro.record_variable_name.clone(), |t| ix.table(t));
            format!("{} on {table}", ro.op)
        };
        // Which of an import's tables raised the event is not known without an edge.
        let mixed = own.is_empty() && inside.iter().any(|x| x.1);
        // A call's result does not say whether its record is temporary (ENG-26).
        let doubtful = |ro: &crate::program::model::workspace::ModelRecordOperation| {
            let state = ro.temp_state.get(r);
            state.is_some_and(|t| t.kind == "unknown")
                || Handed::of(state, &r.id, Some(&handed)) == Handed::Undecided
        };
        let sure = inside.iter().find(|x| !x.1 && !mixed && !doubtful(x.0));
        if let Some((ro, _, caller_dep)) = sure.copied() {
            let detail = format!("runs inside {}", named(ro));
            self.witness(
                "inside-write",
                c,
                site,
                from,
                detail,
                at.clone(),
                caller_dep,
                u_in,
            );
            bits = PENDING;
        } else if let Some((ro, ..)) = inside.iter().find(|x| !x.1 && !mixed) {
            self.block(
                "effects-incomplete",
                format!("{display}#{target_site}~inside"),
                format!(
                    "{display}: runs inside {}, unless its record is temporary",
                    named(ro)
                ),
                at.clone(),
            );
        } else if let Some(ro) = ops.iter().find(|o| {
            several
                && matches!(st.boundary, Boundary::TriggerOf { .. })
                && crate::engine::l5::op_classification::is_db_write(&o.op)
                && !crate::program::body::features::temp_state_suppresses(o.temp_state.get(r))
        }) {
            self.block(
                "effects-incomplete",
                format!("{display}#{target_site}~import"),
                format!(
                    "{display}: {} may run before it in the same import",
                    named(ro)
                ),
                at.clone(),
            );
        }
        // For its callees' cone writes too.
        let fwd_own = &facts.fwd;
        let mut fwd: ForwardSites<'_> = HashMap::new();
        fwd.insert(
            r.id.as_str(),
            fwd_own
                .iter()
                .map(|(s, t)| (s.as_deref(), t.as_str()))
                .collect(),
        );
        let pcx = PendingCtx {
            fwd: &fwd,
            routines: &self.ix.by_id,
            summaries: self.cx.summaries,
            cone_derived: self.cx.cone_derived,
            collided: &self.ix.collided,
            clean: None,
            unknown: self.cx.unknown,
            passed: Some(&handed),
            buffers: None,
            wants_keyword: true,
        };
        let target = body.id().to_string();
        // ENG-382 (design §4.1): the sites that may run unknown code (it may commit) are
        // may-clears: what ran before one is open, a candidate only.
        // ENG-479: an operation on a call's result or a FieldRef runs at its call site, the
        // statement site the walk meets (as `unknown_at` maps its own).
        let may = facts.unknown.get_or_init(|| {
            let open = facts.open.iter();
            let open = open.map(|(_, id, _)| statement_site(id).to_string());
            unknown_at(r, &pcx).into_iter().chain(open).collect()
        });
        let may_ids: BTreeSet<&str> = may.iter().map(String::as_str).collect();
        let mut rep: Before = sites_before_may(r, &[target.as_str()], false, true, &may_ids);
        // ENG-1095: a Commit before the site is only a may-clear where a CommitBehavior may stop it.
        let stopped = rep.committed && self.commits_may_be_ignored(c);
        if stopped {
            let commits = commit_sites(r);
            let with: BTreeSet<&str> = may_ids.union(&commits).copied().collect();
            rep = sites_before_may(r, &[target.as_str()], false, false, &with);
            let why = self.ignore_words(c);
            self.stopped_commits.insert(display.clone(), why);
        }
        // ENG-427: so is a call of a procedure that commits.
        self.open_at_calls(c, r, &target, &may_ids, stopped, &mut rep);
        if rep.all {
            self.block(
                "order-unknown",
                format!("{display}#{site}"),
                format!(
                    "{display}: the statement order before the call is not known (no statement \
                     tree, or the call is not in it)"
                ),
                at.clone(),
            );
            // ENG-382 review: with no order read, unknown code in this frame may have ended
            // what the frames above opened.
            if !may_ids.is_empty() || page_save.is_some() {
                bits |= UNCERTAIN;
            }
            return SiteEval { stop: None, bits };
        }
        if page_save.is_some() && bits & PENDING == 0 {
            // What else the save runs may have run first, and written or committed.
            let on_path = match self.parent.get(&from) {
                Some((child, _)) if triggers.is_empty() => self.ix.rows_of(g, child.node),
                _ => triggers.clone(),
            };
            let earlier: BTreeSet<&str> = fwd_own
                .iter()
                .filter(|(s, to)| {
                    s.as_deref().map(statement_site) == Some(target_site)
                        && !on_path.iter().any(|t| t.id == *to)
                        && phase(to) <= own_phase
                })
                .map(|(_, to)| to.as_str())
                .collect();
            for to in earlier {
                let unknown = self.cx.unknown.is_some_and(|u| u.reach.contains(to));
                if may_commit(to) {
                    bits |= UNCERTAIN;
                }
                if unknown || self.may_write(to) {
                    let who = ix.by_id.get(to).map_or("a trigger", |t| t.name.as_str());
                    self.block(
                        "effects-incomplete",
                        format!("{display}#{target_site}~{to}"),
                        format!(
                            "{display}: {who}, which the same page save runs, may write before it"
                        ),
                        at.clone(),
                    );
                }
            }
            if unseen {
                bits |= UNCERTAIN;
                self.block(
                    "effects-incomplete",
                    format!("{display}#{target_site}~unseen"),
                    format!("{display}: its page save may run code that is not loaded first"),
                    at.clone(),
                );
            }
            if own_phase >= PageSavePhase::ExtensionAfter && save_writes {
                self.block(
                    "effects-incomplete",
                    format!("{display}#{target_site}~written"),
                    format!("{display}: its page save may have written the row already"),
                    at.clone(),
                );
            }
        } else if bits & PENDING == 0
            && matches!(st.boundary, Boundary::TriggerOf { .. })
            && st.via() != "tableEvent"
        {
            bits |= self.earlier_subscribers(from, site, c, r, &body, rep.repeats, at.clone());
        }
        // Unknown code in such a subscriber runs after everything this frame wrote.
        let u_in = u_in || bits & UNCERTAIN != 0;
        // An unresolved call before the site: its writes are not known.
        for (s2, id, place) in &facts.open {
            if rep.sites.contains(id) {
                self.block(
                    "effects-incomplete",
                    format!("{display}#{s2}"),
                    format!("{display}: a call before the site is not resolved"),
                    Some(place.clone()),
                );
            }
        }
        // ENG-78: nor are those of an arm that is not read. `varying_line` is the first such statement.
        let site_line = at.as_ref().map(|(_, line)| *line);
        if let Some(line) = (r.varying_line)
            .filter(|line| rep.repeats || site_line.is_none_or(|site| *line <= site))
        {
            self.block(
                "effects-incomplete",
                format!("{display}#varies"),
                format!(
                    "{display}: an #if stands inside a statement before the site, so another build \
                     may run other code there"
                ),
                Some((r.source_anchor.source_unit_id.to_string(), line)),
            );
        }
        // ENG-1186, ENG-1201: nor what its names mean.
        if let Some(why) = r.names_vary {
            self.block(
                "effects-incomplete",
                format!("{display}#{}", why.kind()),
                format!(
                    "{display}: {}, so {} before the site",
                    why.text_in(&self.cx.model.calls, Some(&r.object_id)),
                    why.so()
                ),
                at.clone(),
            );
        }
        // ENG-382: a call before the site that may reach unknown code: it may write (no
        // `no`), with no witness of its own.
        for id in may.intersection(&rep.sites) {
            if facts.open.iter().any(|(_, o, _)| o == id) {
                continue;
            }
            let anchor = r
                .call_sites
                .iter()
                .find(|c| c.id == *id)
                .map(|c| &c.source_anchor)
                .or_else(|| {
                    r.record_operations
                        .iter()
                        .find(|o| o.id == *id)
                        .map(|o| &o.source_anchor)
                });
            self.block(
                "effects-incomplete",
                format!("{display}#{id}"),
                format!("{display}: a call before the site may run unknown code"),
                anchor
                    .map(|a| (a.source_unit_id.to_string(), a.start_line + 1))
                    .or_else(|| at.clone()),
            );
        }
        // ENG-382: the writes before the last may-clear are open; with unknown code below
        // this frame (`u_in`) every write is.
        let firm_rep;
        let firm_part = if u_in {
            None
        } else if rep.open.is_empty() {
            Some(&rep)
        } else {
            firm_rep = Before {
                sites: rep.sites.difference(&rep.open).cloned().collect(),
                ..rep.clone()
            };
            Some(&firm_rep)
        };
        let target_ref = [target.as_str()];
        let site_arm = pcx.arm(&r.id, &target);
        let certain = |id: &str| pcx.arm(&r.id, id).is_none_or(|a| Some(a) == site_arm);
        let unsure = std::cell::Cell::new(None);
        let pending_at = |b: &Before| {
            let mut p = pending_of(r, b, &target_ref, &pcx);
            unsure.set(self.drop_unsure(r, b, &facts, &pcx, &mut p));
            p
        };
        let unnamed_at =
            |b: &Before| self.unnamed_write(r, |s| b.sites.contains(s) && certain(s), &facts);
        let sure = |w: &Option<(String, _, bool)>| w.as_ref().is_some_and(|w| w.2);
        let firm_pending = firm_part.map(pending_at);
        let (wrep, pending, uncertain) = match firm_pending {
            Some(p) if !p.tables.is_empty() || sure(&unnamed_at(firm_part.unwrap())) => {
                (firm_part.unwrap(), p, false)
            }
            // Nothing is open: the firm part is all of it.
            Some(p) if rep.open.is_empty() => (&rep, p, false),
            _ => (&rep, pending_at(&rep), true),
        };
        let unnamed = unnamed_at(wrep);
        let wrote = !pending.tables.is_empty() || sure(&unnamed);
        // ENG-762: a write in a configured arm of this routine, other than the site's own arm,
        // is no witness (`arm_tables`, not `tables`; `certain` for one with no table to name).
        let arm_writes = !wrote
            && (!pending.arm_tables.is_empty()
                || self
                    .unnamed_write(r, |s| wrep.sites.contains(s) && !certain(s), &facts)
                    .is_some());
        let undecided = pending.undecided.first().filter(|_| !wrote).cloned();
        let src = wrote.then_some((wrep, pending));
        if let Some((wrep, pending)) = &src {
            let t = pending.tables.iter().next().map_or("", String::as_str);
            // The decisive write: the caller's own first write there, else
            // the first call whose cone writes.
            let own = r
                .record_operations
                .iter()
                // ENG-479: an operation on a call's result sits at its call
                // site; a write is the one class table's.
                .filter(|o| {
                    wrep.sites.contains(&o.id) || wrep.sites.contains(statement_site(&o.id))
                })
                .filter(|o| certain(&o.id))
                .filter(|o| {
                    crate::engine::l5::op_classification::is_db_write(&o.op)
                        && Handed::of(o.temp_state.get(r), &r.id, Some(&handed)) == Handed::Physical
                })
                .min_by_key(|o| (o.source_anchor.start_line, o.source_anchor.start_column));
            self.next_write = own.map(|o| o.source_anchor.clone());
            // Another call or operation there may write another table only.
            let writes_t = |site: &str, id: &str| self.sure_write(&facts, site, id, t);
            let (detail, place) = match own {
                _ if t.is_empty() => {
                    let (what, a, _) = unnamed.clone().expect("a sure write");
                    self.next_write = Some(a.clone());
                    let place = (a.source_unit_id.to_string(), a.start_line + 1);
                    (what, Some(place))
                }
                Some(o) => (
                    format!(
                        "{} on {} before the call",
                        o.op,
                        o.table_id
                            .as_deref()
                            .map_or_else(|| o.record_variable_name.clone(), |t| self.ix.table(t))
                    ),
                    Some((
                        o.source_anchor.source_unit_id.to_string(),
                        o.source_anchor.start_line + 1,
                    )),
                ),
                None => {
                    let via = r
                        .call_sites
                        .iter()
                        .filter(|cs| wrep.sites.contains(&cs.id) && certain(&cs.id))
                        .find_map(|cs| {
                            fwd_own.iter().find_map(|(s, callee)| {
                                let stored = |to: &ModelRoutine| {
                                    written_through_arguments(r, cs, to, &pcx)
                                        .get(t)
                                        .is_none_or(|h| *h == Handed::Physical)
                                };
                                (s.as_deref() == Some(cs.id.as_str())
                                    && writes_t(&cs.id, callee)
                                    && ix.by_id.get(callee.as_str()).is_none_or(|to| stored(to)))
                                .then_some((cs, callee))
                            })
                        });
                    match via {
                        Some((cs, callee)) => {
                            let (detail, words) =
                                pending_call_words(self.ix, self.cx, cs, callee, t, at.as_ref());
                            self.next_words = Some(words);
                            self.next_write = Some(cs.source_anchor.clone());
                            (
                                detail,
                                Some((
                                    cs.source_anchor.source_unit_id.to_string(),
                                    cs.source_anchor.start_line + 1,
                                )),
                            )
                        }
                        // ENG-873: a table event's subscriber writes, at the record operation.
                        None => {
                            match r.record_operations.iter().find(|o| {
                                wrep.sites.contains(&o.id)
                                    && certain(&o.id)
                                    && self.ix.table_events_of(&r.id).iter().any(|e| {
                                        !e.open && e.site == o.id && writes_t(e.site, e.to)
                                    })
                            }) {
                                Some(o) => {
                                    self.next_write = Some(o.source_anchor.clone());
                                    (
                                        format!(
                                            "a write on {} by a subscriber of the table event that {} \
                                         raises before the call",
                                            self.ix.table(t),
                                            o.op
                                        ),
                                        Some((
                                            o.source_anchor.source_unit_id.to_string(),
                                            o.source_anchor.start_line + 1,
                                        )),
                                    )
                                }
                                None => (
                                    format!("a write on {} before the call", self.ix.table(t)),
                                    at.clone(),
                                ),
                            }
                        }
                    }
                }
            };
            self.witness(
                "pending-write",
                c,
                site,
                from,
                detail,
                place,
                false,
                uncertain,
            );
            // An inside-write witness above is firm unless unknown code is below. A candidate
            // write leaves the frames above firm on some path when no unknown code is below,
            // no may-clear runs on every path and no Commit: keep looking above for a firm
            // write (sol rebase review P2), else every write above is a candidate too.
            bits = if !uncertain || (bits != 0 && !u_in) {
                PENDING
            } else if u_in || rep.committed || rep.may_cleared {
                PENDING | UNCERTAIN
            } else {
                CANDIDATE
            };
        } else if bits & PENDING != 0 && u_in {
            bits |= UNCERTAIN;
        }
        // ENG-762 (rule A): a write before the site only through a configured dispatch, in an arm
        // of this routine or behind a call, is no witness, but it rules out `no`.
        if arm_writes {
            self.block(
                crate::engine::l5::prove::CONFIGURED_DISPATCH,
                format!("{display}#{target}"),
                format!(
                    "{display}: a write before the site runs only through a configured dispatch"
                ),
                at.clone(),
            );
        } else if src.is_none()
            && let Some((id, to)) = fwd_own.iter().find_map(|(s, to)| {
                let id = rep.sites.get(statement_site(s.as_deref()?))?.as_str();
                // ENG-1026: whatever its code writes, which was a temporary record here.
                if !self.cx.cone_derived.code_and_arms().arms.may_write(to) {
                    return None;
                }
                let row = self.ix.by_id.get(to.as_str()).copied();
                let run = r
                    .call_sites
                    .iter()
                    .any(|cs| cs.id == id && is_checked_run(cs, row));
                (!run).then_some((id, row))
            })
        {
            self.block(
                crate::engine::l5::prove::CONFIGURED_DISPATCH,
                format!("{display}#{id}"),
                format!(
                    "{display}: {} runs before the site and {}",
                    to.map_or("a call", |t| t.name.as_str()),
                    if to.is_some_and(|t| self.cone_write(&t.id).is_some()) {
                        "may write: through a configured dispatch, to a record that may be \
                         temporary, or in code that may not run, such as a subscriber that is not \
                         known to be switched on (`BindSubscription`)"
                    } else {
                        "writes only through a configured dispatch"
                    }
                ),
                at.clone(),
            );
        }
        if src.is_none()
            && let Some((what, a, _)) = &unnamed
        {
            self.block(
                "effects-incomplete",
                format!("{display}#{target}~unnamed"),
                format!(
                    "{display}: {what}, unless it commits, its record is temporary or that code \
                     does not run"
                ),
                Some((a.source_unit_id.to_string(), a.start_line + 1)),
            );
        }
        if src.is_none()
            && let Some(t) = unsure.take()
        {
            let what = format!(
                "{display}: a write on {} before the call",
                self.ix.table(&t)
            );
            self.block_may_run(format!("{display}#{target}"), what, at.clone());
        }
        if let Some(t) = undecided {
            self.block(
                "effects-incomplete",
                format!("{display}#{target}~handed"),
                format!(
                    "{display}: a write on {} before the call, unless the record its callers hand \
                     over is temporary",
                    self.ix.table(&t)
                ),
                at.clone(),
            );
        }
        // ENG-382: unknown code on the way to the site may have ended what the frames above
        // opened.
        if bits & PENDING == 0 && rep.may_cleared {
            bits |= UNCERTAIN;
        }
        // ENG-953: what an earlier pass of a loop left open. Only ever `unknown`: whether that
        // write surely ran, was not rolled back and was not committed is not read.
        bits |= LATER_READ;
        if !pending_any(bits) {
            use crate::engine::l5::pending_writes::{commits_last, commits_later_in_pass};
            // The routine on the path is no other one. `Codeunit.Run(Codeunit::X)` runs X's
            // OnRun, one step below the site's target.
            let run = g
                .object_node(st.to)
                .is_some_and(|o| o.kind == al_syntax::ir::ObjectKind::Codeunit);
            let on_path = match self.parent.get(&from) {
                Some((child, _)) if run => self.ix.rows_of(g, child.node),
                _ => triggers.clone(),
            };
            // ENG-958: another routine that the same statement runs.
            let beside = facts
                .open
                .iter()
                .any(|(_, id, _)| statement_site(id) == target_site)
                || fwd_own.iter().any(|(s, to)| {
                    s.as_deref().map(statement_site) == Some(target_site)
                        && !on_path.iter().any(|t| t.id == *to)
                        && (self.may_write(to)
                            || self
                                .cx
                                .unknown
                                .is_some_and(|u| u.reach.contains(to.as_str())))
                });
            // The page's save writes after what it runs first: open in the next pass.
            let left = from.ext & LATER != 0 || beside || before_the_write && save_writes;
            // `DeleteAll`, `ModifyAll` and an import run the trigger once per record.
            let per_record = matches!(st.boundary, Boundary::TriggerOf { .. })
                && ops.iter().any(|o| {
                    ["deleteall", "modifyall"].contains(&o.op.fold_identifier().as_str())
                        || crate::program::model::program_calls::dataset_op_callsite(&o.id)
                            .is_some()
                });
            if left
                && (rep.repeats || per_record)
                && (per_record
                    || !commits_later_in_pass(r, target_site)
                    || self.commits_may_be_ignored(c))
            {
                self.block(
                    "effects-incomplete",
                    format!("{display}#{target}~again"),
                    format!(
                        "{display}: a write from an earlier pass may still be open when this \
                         call runs again"
                    ),
                    at.clone(),
                );
            }
            let mut writes: BTreeSet<&str> = facts.writes.iter().map(String::as_str).collect();
            // An unknown codeunit's checked run ends its own transaction too.
            writes.extend(may.iter().map(String::as_str).filter(|id| {
                !r.call_sites
                    .iter()
                    .any(|c| c.id == *id && is_checked_run(c, None))
            }));
            if left {
                writes.insert(target_site);
            } else {
                writes.remove(target_site);
            }
            // A Commit on the way to the site ends the walk below, whatever is left here; one
            // before the loop ends nothing for its next pass (above).
            // ENG-78: an arm that is not read may write here too.
            if r.varying_line.is_some()
                || !writes.is_empty()
                    && (!commits_last(r, &writes) || self.commits_may_be_ignored(c))
            {
                bits |= LATER;
            }
        }
        // A Commit before the site: callers above have nothing pending at R
        // through this path (a write after the Commit, before the site, is
        // the witness above and keeps the path).
        let stop = (rep.committed && bits & PENDING == 0).then_some("commit");
        SiteEval { stop, bits }
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_intercept(
        &mut self,
        from: WalkState,
        site: SiteIx,
        c: NodeIx,
        r: &'a ModelRoutine,
        body: Option<BodySite<'a>>,
        at: Option<(String, u32)>,
    ) -> SiteEval {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        let display = self.ix.display(g, c);
        let collect =
            attr_member(r, "ErrorBehavior").is_some_and(|m| m.eq_fold_identifier("collect"));
        if collect && past_a_page_trigger(from) {
            self.not_judged(
                &display,
                site,
                &format!("{display} (ErrorBehavior::Collect)"),
                &at,
            );
        } else if collect {
            self.witness(
                "collectible",
                c,
                site,
                from,
                format!(
                    "{display} has [ErrorBehavior(ErrorBehavior::Collect)]: collectible errors \
                     only (an ordinary Error is not collected)"
                ),
                at.clone(),
                false,
                false,
            );
        }
        let Some(body) = body else {
            self.block(
                "order-unknown",
                format!("{display}#{site}"),
                format!("{display}: the call site is not in its body facts"),
                at,
            );
            return SiteEval::default();
        };
        let under_asserterror = match &body {
            BodySite::Call(cs) => cs.under_asserterror == Some(true),
            BodySite::Record(_) => r
                .operation_sites
                .iter()
                .any(|o| o.id == body.id() && o.under_asserterror == Some(true)),
        };
        if under_asserterror {
            self.witness(
                "asserterror",
                c,
                site,
                from,
                "the call is under asserterror (a test expects the error)".into(),
                at,
                false,
                false,
            );
            return SiteEval {
                stop: Some("asserterror"),
                bits: 0,
            };
        }
        let BodySite::Call(cs) = body else {
            return SiteEval::default();
        };
        // The one trap rule ([`crate::engine::l5::traps`]), shared with the
        // forward error answers. A TryFunction trap holds on a synchronous
        // edge only.
        let callee = self.trap_callee(st.to);
        let trap = match call_trap(cs, callee) {
            Some(TrapKind::TryFunction) if st.boundary != Boundary::Sync => None,
            t => t,
        };
        if trap == Some(TrapKind::CheckedRun) && past_a_page_trigger(from) {
            self.not_judged(&display, site, &cs.callee_text, &at);
            return SiteEval {
                stop: Some("checked-run-trap"),
                bits: 0,
            };
        }
        if trap == Some(TrapKind::CheckedRun) {
            self.witness(
                "catch-and-return-false",
                c,
                site,
                from,
                format!(
                    "checked {}: the error becomes false; the run's own transaction is rolled \
                     back",
                    cs.callee_text
                ),
                at,
                false,
                false,
            );
            return SiteEval {
                stop: Some("checked-run-trap"),
                bits: 0,
            };
        }
        // The edge enters a TryFunction.
        let into_try = matches!(callee, TrapCallee::Routine(Some(t)) if is_try_function(t));
        if into_try && st.boundary == Boundary::Sync {
            if trap != Some(TrapKind::TryFunction) {
                let place = at
                    .as_ref()
                    .map_or(String::new(), |(f, l)| format!("{f}:{l}"));
                self.not_intercepted.insert(if cs.in_statement_position {
                    format!(
                        "{} called as a statement at {place}: its result is discarded, so it is \
                         an ordinary call",
                        cs.callee_text
                    )
                } else {
                    // B7: Learn names only `Ok := …` and a condition as a try
                    // call ([`crate::engine::l5::traps`]).
                    format!(
                        "{} at {place}: its result is used, but not as `Ok := …` or a whole \
                         condition, the shapes Microsoft Learn names for a try call; counted as \
                         an ordinary call",
                        cs.callee_text
                    )
                });
                return SiteEval::default();
            }
            self.witness(
                "catch-and-return-false",
                c,
                site,
                from,
                format!(
                    "TryFunction {} with its result used: the error becomes false; a \
                     TryFunction does not roll back database changes",
                    cs.callee_text
                ),
                at,
                false,
                false,
            );
            return SiteEval {
                stop: Some("try-function"),
                bits: 0,
            };
        }
        // Past a page a hub blocks nothing by itself, so a trap this call may set must (ENG-322).
        if self.past_a_page(from)
            && cs.result_tested
            && g.flags(st.to) & flag::HUB != 0
            && window_call(cs, r).is_none()
            // It returns the parameters as text, and catches nothing.
            && !matches!(&cs.callee, PCallee::Member { method, .. }
                if !cs.runs_own_procedure && method.fold_identifier() == "runrequestpage")
        {
            self.block(
                "order-unknown",
                format!("{display}#{site}"),
                format!(
                    "{display}: the result of {} is tested, and its target is not known: it may \
                     catch the error",
                    cs.callee_text
                ),
                at,
            );
        }
        SiteEval::default()
    }

    /// Intercepted errors at an event dispatch `publisher --event-->
    /// subscriber`. A subscriber's error reaches the publisher's caller,
    /// except on an isolated event: the platform runs each subscriber in a
    /// transaction of its own, rolls that transaction back on an error, and
    /// goes on with the next subscriber and then the publisher (Microsoft
    /// Learn, "Isolated events in AL"). That is a trap, and a witness. It
    /// holds only when the raising transaction has no write pending (with
    /// one, the event runs as a normal event) and not during an extension's
    /// install, uninstall or upgrade, so the walk goes on above the publisher:
    /// a path above may still let the error through.
    fn eval_intercept_dispatch(&mut self, from: WalkState, site: SiteIx, c: NodeIx) -> SiteEval {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        if st.via() == "eventFlow" && g.is_isolated_publisher(c) {
            let display = self.ix.display(g, c);
            if past_a_page_trigger(from) {
                let trap = format!("the isolated event {display}");
                self.not_judged(&display, site, &trap, &None);
                return SiteEval::default();
            }
            self.witness(
                "isolated-event",
                c,
                site,
                from,
                format!(
                    "isolated event {display}: the subscriber runs in a transaction of its own; \
                     an error rolls back its database changes and the publisher goes on (unless \
                     the raising transaction has a write pending, or an extension is being \
                     installed or upgraded: then it runs as a normal event and the error \
                     propagates)"
                ),
                None,
                false,
                false,
            );
        }
        SiteEval::default()
    }

    fn eval_gui(
        &mut self,
        site: SiteIx,
        c: NodeIx,
        r: &'a ModelRoutine,
        at: Option<(String, u32)>,
    ) -> SiteEval {
        let mentions = r
            .identifier_references
            .iter()
            .any(|i| i.eq_fold_identifier("guiallowed"))
            || r.call_sites.iter().any(
                |cs| matches!(&cs.callee, PCallee::Bare { name } if name.eq_fold_identifier("guiallowed")),
            );
        if !mentions {
            return SiteEval::default();
        }
        let (guard, condition_line) = match self.cx.inputs {
            Some(inputs) => {
                match crate::engine::resident::guards::site_guards_cached(
                    inputs,
                    self.cx.g,
                    site,
                    &mut self.guards,
                ) {
                    Ok(gs) => {
                        let (gs, undecided) = platform_gui_guards(r, gs);
                        match (classify_gui(&gs), undecided) {
                            // ENG-78: without a tree an `#if` may split the guard from its branch.
                            (GuiGuard::Inside, _) if r.statement_tree.is_none() => {
                                (GuiGuard::Unrecognized, None)
                            }
                            (GuiGuard::Inside, _) => (GuiGuard::Inside, None),
                            (_, Some(l)) => (GuiGuard::Unrecognized, Some(l)),
                            (g, None) => (g, unrecognized_gui_line(&gs)),
                        }
                    }
                    Err(_) => (GuiGuard::None, None),
                }
            }
            None => (GuiGuard::None, None),
        };
        let past = match self.gui_check_before(site, r) {
            Some(_) => PAST_GUI_CHECK,
            None => 0,
        };
        match guard {
            GuiGuard::Inside => SiteEval {
                stop: Some("gui-allowed"),
                bits: 0,
            },
            GuiGuard::Unrecognized => {
                // The place is the condition's own line (the controlling
                // statement's), not the guarded call's: the line names
                // where the condition is.
                let at = match (at, condition_line) {
                    (Some((f, _)), Some(l)) => Some((f, l + 1)),
                    (at, _) => at,
                };
                let d = self.ix.display(self.cx.g, c);
                let place = at
                    .as_ref()
                    .map_or(String::new(), |(f, l)| format!(" at {f}:{l}"));
                self.unrecognized.insert(format!("{d}{place}"));
                self.block(
                    "unrecognized-guard",
                    format!("{d}#{site}"),
                    format!("{d}: a condition mentions GuiAllowed in a shape not recognized"),
                    at,
                );
                SiteEval {
                    stop: None,
                    bits: UNRECOGNIZED | past,
                }
            }
            _ => SiteEval {
                stop: None,
                bits: past,
            },
        }
    }

    /// The caller's forward sites as [`ForwardSites`] wants them (its body
    /// site id, the callee row's id; a run of an object stands for its
    /// lifecycle routines; a publisher's event dispatch has no site) and its
    /// unresolved (`Open`) sites, computed once per caller row.
    fn caller_facts(&mut self, c: NodeIx, r: &'a ModelRoutine) -> std::rc::Rc<CallerFacts> {
        let key = (c, r as *const ModelRoutine as usize);
        if let Some(f) = self.facts.get(&key) {
            return f.clone();
        }
        let g = self.cx.g;
        let mut out = CallerFacts::default();
        for &s2 in self.ix.sites_from(c) {
            let o = g.sites()[s2 as usize];
            let (Some(a), Some(u)) = (o.anchor, o.anchor.map(|a| g.unit(a.unit))) else {
                if o.boundary == Boundary::EventDispatch
                    && let Some(sub) = self.ix.row_for(g, o.to, None)
                {
                    out.fwd.push((None, sub.id.clone()));
                }
                continue;
            };
            let Some(bs) = body_site(r, u, &a) else {
                continue;
            };
            if o.boundary == Boundary::Open || g.is_by_build_call(s2) {
                out.open
                    .push((s2, bs.id().to_string(), anchor_place(g, c, &a)));
            }
            // A run of an object: its lifecycle targets (OnRun, triggers), and
            // (ENG-828) those of the pages it shows as parts, transitively.
            let targets: Vec<NodeIx> = if g.object_node(o.to).is_some() {
                let mut out = Vec::new();
                let mut objects = vec![o.to];
                let mut seen = HashSet::from([o.to]);
                while let Some(ob) = objects.pop() {
                    for &x in self.ix.sites_from(ob) {
                        let x = g.sites()[x as usize];
                        if x.boundary != Boundary::Lifecycle {
                            continue;
                        }
                        if x.via() == "part" {
                            if seen.insert(x.to) {
                                objects.push(x.to);
                            }
                        } else {
                            out.push(x.to);
                        }
                    }
                }
                out
            } else {
                vec![o.to]
            };
            let before = out.fwd.len();
            for t in targets {
                if let Some(callee) = self.ix.row_for(g, t, None) {
                    out.fwd.push((Some(bs.id().to_string()), callee.id.clone()));
                    continue;
                }
                // ENG-837: a page event's publisher has no row; its subscribers run at this site.
                // Only the run's own `platformEvent` sites: an object's links name every
                // publisher it has, a user's events too. (A record operation's table events: below.)
                if o.via() != "platformEvent" {
                    continue;
                }
                for &x in self.ix.sites_from(t) {
                    let x = g.sites()[x as usize];
                    if x.boundary == Boundary::EventDispatch
                        && let Some(sub) = self.ix.row_for(g, x.to, None)
                    {
                        out.fwd.push((Some(bs.id().to_string()), sub.id.clone()));
                        if may_edges::bound_by_hand(&x) || self.may_leave_first(&x) {
                            out.may.extend(out.fwd.last().cloned());
                        }
                    }
                }
            }
            if may_edges::may_raise(g, &o) {
                out.may.extend(out.fwd[before..].iter().cloned());
            }
        }
        for e in self.ix.table_events_of(&r.id) {
            out.fwd.push((Some(e.site.to_string()), e.to.to_string()));
            let may = |m: &crate::program::model::calls::TableEventMeta| {
                m.by_hand || self.may_exit(r, e.site, m.may_exit)
            };
            if e.open || e.event.is_some_and(may) {
                out.may.extend(out.fwd.last().cloned());
            }
        }
        let calls: HashMap<&str, &PCallSite> =
            r.call_sites.iter().map(|c| (c.id.as_str(), c)).collect();
        let handed = self.cx.handed;
        let own = r.record_operations.iter().filter(|o| {
            crate::engine::l5::op_classification::is_db_write(&o.op)
                && Handed::of(o.temp_state.get(r), &r.id, Some(&handed)) != Handed::Temporary
        });
        let stored = r.call_sites.iter().filter(|c| store_write_site(c));
        let called = out.fwd.iter().filter_map(|(site, to)| {
            let site = statement_site(site.as_deref()?);
            let row = self.ix.by_id.get(to.as_str()).copied();
            // A checked run commits what it wrote, or rolls it back (measured, ENG-949).
            let checked = calls.get(site).is_some_and(|c| is_checked_run(c, row));
            (!checked && self.may_write(to)).then_some(site)
        });
        out.writes = own
            .map(|o| statement_site(&o.id))
            .chain(stored.map(|c| c.id.as_str()))
            .chain(called)
            .map(str::to_string)
            .collect();
        let f = std::rc::Rc::new(out);
        self.facts.insert(key, f.clone());
        f
    }

    /// ENG-1095: the walk takes each trigger to run once, and alone. Where it reaches one of a
    /// report or XMLport with nothing pending, an earlier row or another trigger of the object may
    /// still have written. Only ever `unknown`: the order of the triggers is not read. A `Commit`
    /// that surely runs before the call stops the walk below the trigger. Whether a page's rows
    /// share a transaction is not measured (ENG-1111).
    fn other_rows(&mut self, n: NodeIx) {
        if self.q != CallersQuestion::PendingWrites
            || !self.rows_done.insert(n)
            || !self.is_row_trigger(n)
            || !self.object_may_write(n)
        {
            return;
        }
        let d = self.ix.display(self.cx.g, n);
        self.block(
            "effects-incomplete",
            format!("{d}~row"),
            format!(
                "{d}: an earlier row, or another trigger of the same object, may have written \
                 before this call"
            ),
            None,
        );
    }

    /// Any trigger of a report or XMLport: its rows run beside the ones that run once.
    fn is_row_trigger(&self, n: NodeIx) -> bool {
        use al_syntax::ir::ObjectKind::{Report, ReportExtension, XmlPort};
        let g = self.cx.g;
        matches!(g.nodes.get(n as usize), Some(Key::Routine(id))
            if matches!(id.object.kind, Report | ReportExtension | XmlPort))
            && (self.ix.rows_of(g, n).iter().any(|r| r.kind == "trigger")
                || (g.sites_into(n).iter())
                    .any(|&s| g.sites()[s as usize].boundary == Boundary::Lifecycle))
    }

    /// Whether the rows of the object of `n` ([`Self::is_row_trigger`]) may write to a record that
    /// is not surely temporary. What the graph does not list may write.
    fn object_may_write(&mut self, n: NodeIx) -> bool {
        use al_syntax::ir::ObjectKind::{Report, XmlPort};
        let g = self.cx.g;
        let ix = self.ix;
        // The report or XMLport itself: an extension's trigger hangs on its base.
        let objects: BTreeSet<NodeIx> = g
            .sites_into(n)
            .iter()
            .map(|&s| g.sites()[s as usize])
            .filter(|s| s.boundary == Boundary::Lifecycle)
            .map(|s| s.from)
            .filter(|&o| {
                matches!(&g.nodes[o as usize], Key::Object(id)
                    if matches!(id.kind, Report | XmlPort))
            })
            .collect();
        if objects.is_empty() || objects.iter().any(|&o| g.rows_may_write_unseen(o)) {
            return true;
        }
        let mut members: BTreeSet<NodeIx> = objects
            .iter()
            .flat_map(|&o| ix.sites_from(o))
            .map(|&s| g.sites()[s as usize])
            .filter(|s| s.boundary == Boundary::Lifecycle)
            .map(|s| s.to)
            .filter(|&t| self.is_row_trigger(t))
            .collect();
        for (t, event) in objects.iter().flat_map(|&o| g.row_code(o)) {
            if event {
                // The publisher runs nothing itself, its subscribers do.
                members.extend((ix.sites_from(t).iter()).map(|&s| g.sites()[s as usize].to));
            } else {
                members.insert(t);
            }
        }
        members.into_iter().any(|t| self.row_code_may_write(t))
    }

    fn row_code_may_write(&mut self, t: NodeIx) -> bool {
        if let Some(&known) = self.row_writes.get(&t) {
            return known;
        }
        let handed = self.cx.handed;
        let rows = self.ix.rows_of(self.cx.g, t);
        // No row: the model left its body out.
        let mut may = rows.is_empty();
        for r in rows {
            let facts = self.caller_facts(t, r);
            let own = facts.fwd.iter();
            let fwd: ForwardSites<'_> = HashMap::from([(
                r.id.as_str(),
                own.map(|(s, t)| (s.as_deref(), t.as_str())).collect(),
            )]);
            let pcx = PendingCtx {
                fwd: &fwd,
                routines: &self.ix.by_id,
                summaries: self.cx.summaries,
                cone_derived: self.cx.cone_derived,
                collided: &self.ix.collided,
                clean: None,
                unknown: self.cx.unknown,
                passed: Some(&handed),
                buffers: None,
                // The keyword is asked for only because of the rows judged here.
                wants_keyword: false,
            };
            let whole = sites_before(r, &[], true);
            // The search names the unknown calls it meets, but no operation of `r` whose trigger
            // nobody read.
            may |= (self.cx.unknown).is_some_and(|u| {
                u.reach.contains(r.id.as_str()) || u.hidden.is_some_and(|h| h.contains(&r.id))
            }) || pending_of(r, &whole, &[], &pcx).may_write();
        }
        self.row_writes.insert(t, may);
        may
    }

    /// ENG-1095: whether routine `n` may run under a `CommitBehavior::Ignore`, its own or one of a
    /// routine above it: its `Commit` then ends nothing. The search stops at a `Commit`, so it
    /// never meets such a caller by itself. One that gets there only over a link nobody can say
    /// runs ([`AssumedLink`]) counts when it is in [`Self::runs`]; else `n` is noted as relied on.
    fn commits_may_be_ignored(&self, n: NodeIx) -> bool {
        let under = self
            .under_ignore
            .get_or_init(|| ignore_reaches(self.cx.g, self.ix, self.cx.assume_no_dependents));
        let Some(reaches) = under.get(&n) else {
            return false;
        };
        let ignored = (reaches.iter()).any(|r| {
            r.link.is_none_or(|(kind, _)| {
                kind == AssumedLink::OverloadByBuild || self.runs.contains(&kind)
            })
        });
        if !ignored {
            self.relied.borrow_mut().insert(n);
        }
        ignored
    }

    /// How a `CommitBehavior::Ignore` reaches `n`, in words: the procedure, and the uncertain
    /// link on the way.
    fn ignore_words(&self, n: NodeIx) -> String {
        let reach = self.under_ignore.get().and_then(|u| u.get(&n)?.first());
        reach.map_or_else(String::new, |r| reach_words(self.cx.g, self.ix, r))
    }

    fn commit_rows(&mut self, n: NodeIx) {
        if self.q != CallersQuestion::PendingWrites || !self.behavior_done.insert(n) {
            return;
        }
        let g = self.cx.g;
        // B4/L16: the one rule the forward answers apply too
        // ([`crate::engine::l5::commit_scope::declared`]).
        use crate::engine::l5::commit_scope::{DeclSource, declared};
        for r in self.ix.rows_of(g, n) {
            let object = self.ix.objects.get(r.object_id.as_str()).copied();
            let Some(d) = declared(r, object) else {
                continue;
            };
            match (d.source, object) {
                (DeclSource::Attribute, _) => {
                    self.commit_behavior.insert(format!(
                        "{} on {} (an added COMMIT below it is {})",
                        d.word(),
                        self.ix.display(g, n),
                        if d.word() == "Ignore" {
                            "ignored"
                        } else {
                            "an error"
                        }
                    ));
                }
                (DeclSource::ObjectProperty, Some(o)) => {
                    self.commit_behavior.insert(format!(
                        "InherentCommitBehavior {} on {} {}",
                        o.inherent_commit_behavior.as_deref().unwrap_or_default(),
                        o.object_type,
                        o.name
                    ));
                }
                (DeclSource::ObjectProperty, None) => {}
                // Engine limits B2: an attribute only some builds have.
                (DeclSource::ConditionalAttribute, _) => {
                    // Both words when two builds declare one each (sol round 1).
                    let (word, becomes) = d.words();
                    self.commit_behavior.insert(format!(
                        "{word} on {} in some builds only (an added COMMIT below it may be \
                         {becomes})",
                        self.ix.display(g, n),
                    ));
                }
            }
        }
    }
}

impl ConeVisitor for Visitor<'_, '_> {
    fn reach(&mut self, _root: u32, s: WalkState, hops: u32, via: Via, from: Option<WalkState>) {
        self.hops.insert(s, hops);
        self.nodes.insert(s.node);
        if let (Via::Site(site), Some(f)) = (via, from) {
            self.parent.insert(s, (f, site));
            if self.by_build.contains(&f) || self.cx.g.is_by_build_call(site) {
                self.by_build.insert(s);
            }
        }
        let pending = self.q == CallersQuestion::PendingWrites && s.ext & PENDING != 0;
        if s.tier == Tier::OnlyOpen && !pending && !self.past_a_page(s) {
            let d = self.ix.display(self.cx.g, s.node);
            let over = if self.by_build.contains(&s) {
                "over a call of which the build decides what it runs"
            } else {
                "over a hub"
            };
            self.block(
                "only-open",
                d.clone(),
                format!("{d} reaches it only {over}"),
                None,
            );
        }
        if !pending {
            self.commit_rows(s.node);
            self.other_rows(s.node);
        }
        if self.q == CallersQuestion::NonInteractive
            && let Some(by) = self.config_may_run.get(&s.node)
        {
            let d = self.ix.display(self.cx.g, s.node);
            use crate::program::impact_graph::project::Key;
            let why = match &self.cx.g.nodes[s.node as usize] {
                Key::Routine(r) if r.request_page => {
                    "whether a request page's trigger runs depends on how the object is started"
                }
                _ => "it was not measured whether this trigger runs then",
            };
            let detail = format!("{d} may run without a user too: {by}, and {why}");
            self.block("publication-unknown", d, detail, None);
        }
    }

    fn hidden(&mut self, _root: u32, n: NodeIx, ch: HiddenChannel) {
        if self.any_page.is_some() {
            self.unseen.insert(self.ix.display(self.cx.g, n));
            return;
        }
        let d = self.ix.display(self.cx.g, n);
        let what = match ch {
            HiddenChannel::Universal => "the universal hub (a caller of every node)".to_string(),
            HiddenChannel::Flag("expressionCaller") => {
                "an expression al-sem does not follow may call it".to_string()
            }
            HiddenChannel::Flag(f) => f.to_string(),
        };
        // ENG-593: the hub has a caller in lost code; name the file.
        let lost = (ch == HiddenChannel::Universal)
            .then(|| self.cx.model.events.graph.lost_code.named())
            .flatten()
            .map(|f| format!("; {}", crate::snapshot::parse::lost_code_reason(&f)))
            .unwrap_or_default();
        self.block(
            "hidden-callers",
            format!("{d}|{what}"),
            format!("{d}: {what}{lost}"),
            None,
        );
    }

    fn entry(&mut self, _root: u32, n: NodeIx, kinds: &[EntryKind], s: WalkState, hops: u32) {
        use crate::engine::vocab;
        if self.past_a_page(s) && (s.ext & UNCERTAIN != 0 || s.tier == Tier::OnlyOpen) {
            // The page's own trigger is the entry the error surely reaches (ENG-322).
            return;
        }
        let pending = pending_any(s.ext);
        // ENG-382: reached with a write unknown code may have ended: a candidate entry (also
        // one reached with a candidate write only, sol rebase review P2).
        let open = s.tier == Tier::OnlyOpen
            || s.ext & MAY_RUN != 0
            || (self.q == CallersQuestion::PendingWrites
                && (s.ext & UNCERTAIN != 0 || s.ext & PENDING == 0));
        // TLS-55: the entry's own kind word (`vocab::entry_word`), for a
        // witness line that names the entry by its context key.
        let word = vocab::entry_word(kinds.iter().copied());
        for k in kinds {
            match self.q {
                CallersQuestion::PendingWrites => {
                    if pending {
                        self.entries.entry(k.as_str()).or_default().insert(n);
                        self.entry_words
                            .entry((open, vocab::entry_kind(*k)))
                            .or_default()
                            .insert(n);
                    }
                }
                CallersQuestion::InterceptErrors => {
                    self.entries.entry(k.as_str()).or_default().insert(n);
                    self.entry_words
                        .entry((open, vocab::entry_kind(*k)))
                        .or_default()
                        .insert(n);
                    // F79: the nearest route an error takes to an entry
                    // with no trap, established ones before candidates.
                    if self
                        .uncaught
                        .as_ref()
                        .is_none_or(|(t, h, _)| (s.tier, hops) < (*t, *h))
                    {
                        self.uncaught = Some((s.tier, hops, self.path_of(s)));
                    }
                }
                CallersQuestion::NonInteractive => match k {
                    EntryKind::TestProcedure => {
                        self.tests.insert(n);
                    }
                    EntryKind::ApiPage
                    | EntryKind::ApiQuery
                    | EntryKind::WebServiceExposed
                    | EntryKind::JobQueueEntrypoint
                    | EntryKind::InstallCodeunit
                    | EntryKind::UpgradeCodeunit
                    | EntryKind::BackgroundStart => {
                        if s.ext & PAST_GUI_CHECK != 0 {
                            self.block_past_gui_check(s);
                            continue;
                        }
                        self.entries.entry(k.as_str()).or_default().insert(n);
                        if let Some(c) = vocab::entry_context(*k) {
                            self.entry_words.entry((open, c)).or_default().insert(n);
                        }
                        let d = self.ix.display(self.cx.g, n);
                        self.entry_witness(s, k.as_str(), word, d);
                    }
                    _ => {}
                },
            }
        }
    }

    fn external(&mut self, _root: u32, n: NodeIx, why: ExternalWhy, s: WalkState, _hops: u32) {
        if self.q == CallersQuestion::PendingWrites && s.ext & PENDING != 0 {
            return;
        }
        let d = self.ix.display(self.cx.g, n);
        let reason = match why {
            ExternalWhy::Public => "public: apps that depend on this app may call it",
            ExternalWhy::Protected => "protected: an extension in another app may call it",
            ExternalWhy::Friend => "internal, and the app names internalsVisibleTo friends",
        };
        // Past a page a hub is no reason of its own, so this one names it.
        let hub = (self.past_a_page(s) && s.tier == Tier::OnlyOpen)
            .then(|| self.path_of(s).into_iter().rev().find_map(|h| h.hub))
            .flatten()
            .map(|h| format!("; it reaches the page only over a hub ({h})"))
            .unwrap_or_default();
        self.block(
            "external-callers",
            d.clone(),
            format!("{d} is {reason}{hub}"),
            None,
        );
    }

    fn limit(&mut self, l: Limit) {
        let what = match l {
            Limit::StateBudget(n) => format!("the walk reached its state budget ({n})"),
            Limit::Cancelled => "the walk was cancelled".to_string(),
        };
        self.block("limit", what.clone(), what, None);
    }

    fn step(&mut self, g: &SitedGraph, from: WalkState, site: SiteIx) -> Option<u8> {
        self.may_run = from.ext & MAY_RUN != 0 || self.only_may_run(from, site);
        let may = if self.may_run { MAY_RUN } else { 0 };
        self.step_over(g, from, site).map(|ext| ext | may)
    }
}

impl Visitor<'_, '_> {
    /// [`ConeVisitor::step`], once it is known whether the path only may run ([`Self::may_run`]).
    fn step_over(&mut self, g: &SitedGraph, from: WalkState, site: SiteIx) -> Option<u8> {
        let st = g.sites()[site as usize];
        let intercept = self.q == CallersQuestion::InterceptErrors;
        let walked = from;
        if self.page_event(from, site) {
            return if intercept {
                self.past_page_code(from, site)
            } else {
                None
            };
        }
        if self.exits_for_its_record(from, site) {
            return None;
        }
        if intercept && (is_page(g, st.to) || page_routine_name(g, st.to).is_some()) {
            if g.is_page_run_hub(st.from) {
                self.any_page_open[usize::from(from.ext & MODAL_ONLY != 0)] = true;
                return None;
            }
            // The page's own edge to its event leads to the same calls that open it; the platform
            // opens a lookup page of a request page; a test blocked in [`Self::past_page_code`].
            if st.boundary == Boundary::Lifecycle
                || matches!(st.via(), "platformEvent" | "declaredRunnable")
            {
                return None;
            }
        }
        if self.q == CallersQuestion::PendingWrites && from.ext & PENDING != 0 {
            // A write is pending on this path already: follow it only to
            // count the entries it reaches.
            return Some(from.ext & !LATER);
        }
        // sol rebase review P2: with only a candidate pending ([`CANDIDATE`]) the sites above
        // are evaluated for a firm write; past a stop none can be, and the candidate stays
        // pending there, so the path goes on as a settled candidate (its entries only).
        let candidate = self.q == CallersQuestion::PendingWrites && from.ext & CANDIDATE != 0;
        let may = if self.may_run { MAY_RUN } else { 0 };
        let key = if self.past_a_page(from) {
            (site, from.ext | may, from.tier == Tier::OnlyOpen)
        } else {
            (site, from.ext & (UNCERTAIN | LATER) | may, false)
        };
        let e = match self.evals.get(&key) {
            Some(e) => e.clone(),
            None => {
                self.walked = Some(walked);
                let e = self.eval(from, site);
                self.walked = None;
                self.evals.insert(key, e.clone());
                if let Some(why) = e.stop {
                    *self.stopped.entry(why).or_default() += 1;
                }
                e
            }
        };
        if e.stop.is_some() {
            return candidate.then_some(from.ext & !LATER | PENDING | UNCERTAIN);
        }
        let read = e.bits & LATER_READ != 0;
        let ext = if read { from.ext & !LATER } else { from.ext };
        Some(ext | e.bits & !LATER_READ)
    }

    /// ENG-1092: whether `site` raises a table event for a record that every caller hands over as a
    /// temporary one, and the subscriber `from` came from exits for that. The walk itself stops only where
    /// the operation's own record is temporary (`reverse::site_guard`).
    fn exits_for_its_record(&self, from: WalkState, site: SiteIx) -> bool {
        use crate::program::table_event_guard::{EntryExits, Leaves};
        let temporary = &self.ix.model.calls.temporary_operations;
        let exits = EntryExits::from_bits(from.guard).leaves_for(EntryExits::TEMPORARY_REC);
        match exits {
            Leaves::Surely => {}
            // One that only may leave is followed, and `only_may_run` marks the step.
            Leaves::Maybe | Leaves::No => return false,
        }
        if temporary.is_empty() {
            return false;
        }
        let g = self.cx.g;
        let st = &g.sites()[site as usize];
        let Some(a) = st.anchor.filter(|_| st.boundary != Boundary::EventDispatch) else {
            return false;
        };
        let unit = g.unit(a.unit);
        let rows = self.ix.rows_of(g, st.from).into_iter();
        let mut bodies = rows.filter_map(|r| body_site(r, unit, &a));
        bodies.any(|b| matches!(b, BodySite::Record(o) if temporary.contains(&o.id)))
    }

    /// Whether the path to `s` passed from a page's code to whoever opens the page (ENG-322).
    fn past_a_page(&self, s: WalkState) -> bool {
        self.any_page.is_some() || self.q == CallersQuestion::InterceptErrors && s.ext & PAGE != 0
    }

    /// Where an error of page code goes (ENG-322): `site` is a page's lifecycle edge, and the walk
    /// goes on above the page only where the code that opened it gets the error. The table was
    /// measured on BC 28.4 in the web client, each time with a TryFunction around the call.
    fn past_page_code(&mut self, from: WalkState, site: SiteIx) -> Option<u8> {
        use crate::program::impact_graph::project::Key;
        use al_syntax::ir::ObjectKind;
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        self.met_page = true;
        let on = from.ext & UNCERTAIN | PAGE;
        let next = match &g.nodes[st.to as usize] {
            Key::Routine(id) => {
                let of_page = id.enclosing_member_lc.is_none() && !id.request_page;
                let own = id.object.kind == ObjectKind::Page;
                match id.name_lc.as_str() {
                    "oninit" if of_page && own => Some(Some(on)),
                    // Also a page extension's, and a subscriber to the event.
                    "onopenpage" if of_page && is_page_kind(id.object.kind) => {
                        Some(Some(on | MODAL_ONLY))
                    }
                    "onopenpageevent" if of_page => Some(Some(past_open_event(from.ext))),
                    // Not measured in a part. A page's own `OnAction` there stays as it was.
                    "onqueryclosepage" | "onclosepage" | "onaction"
                        if (id.object.kind == ObjectKind::PageExtension
                            || own && id.name_lc != "onaction")
                            && shown_as_part(g, st.from) =>
                    {
                        None
                    }
                    // Buttons E4 and E5 for an extension's, E3 for its action's.
                    "onqueryclosepage" | "onclosepage"
                        if of_page && is_page_kind(id.object.kind) =>
                    {
                        Some(None)
                    }
                    "onaction" if is_page_kind(id.object.kind) => Some(None),
                    _ if user_step(id, st.via(), shown_as_part(g, st.from)) => Some(None),
                    _ => None,
                }
            }
            // A part: its `OnOpenPage` was measured, its `OnInit` and its event were not.
            _ if st.via() == "part" => {
                (from.ext & (MODAL_ONLY | LAST_BY_EVENT) == MODAL_ONLY).then_some(None)
            }
            // What an action or a lookup runs: the platform runs it, with no code around it.
            _ => Some(None),
        };
        if next == Some(None) {
            // The error came up through a page opened from here, so this one lies in between. Else it is the page
            // the code runs in, and a step of the user in it is none in between.
            let between = (is_page(g, st.to) || from.ext & PAGE != 0) && needs_the_user(g, &st);
            self.user_pages
                .insert((st.from, if between { STEP } else { 0 }));
            self.newly_judged |=
                matches!(&g.nodes[st.to as usize], Key::Routine(id) if !judged_before(id));
        }
        let d = self.ix.display(g, st.to);
        // A page the action opens has a check of its own, at its trigger.
        if !is_page(g, st.to)
            && let Some(test) = self.test_of_page(st.from)
        {
            self.block(
                "order-unknown",
                format!("{}|test", st.from),
                format!(
                    "{} may take the page that runs {d}: a test can catch errors there that the \
                     client does not hand on",
                    self.ix.display(g, test)
                ),
                None,
            );
        }
        let Some(next) = next else {
            let (kind, why) = if st.via() == "part" && from.ext & LAST_BY_EVENT != 0 {
                let why = format!(
                    "{d} is shown as a part: al-sem can't tell which page opened it here, and who \
                     gets an error of a part's event is open"
                );
                ("order-unknown", why)
            } else {
                let why = format!(
                    "{d}: who gets an error raised here is open: alsem does not judge this trigger yet"
                );
                ("client-not-judged", why)
            };
            self.block(kind, format!("{}|page", st.to), why, None);
            return None;
        };
        if next.is_none() && self.page_stops.insert(site) {
            *self.stopped.entry("page-event").or_default() += 1;
        }
        // Any page can be opened from another app (AL has no `Access` property on one), as a
        // public procedure can be called (agent-tasks A-11).
        if next.is_some() && !self.cx.assume_no_dependents && self.any_page.is_none() {
            let page = self.ix.display(g, st.from);
            self.open_pages.insert(page.clone());
            self.block(
                "external-callers",
                page.clone(),
                format!("{page}: an app that is not loaded may open this page and catch the error"),
                None,
            );
        }
        // ENG-1099: an app that is loaded, but whose code nobody can read, may do the same with the
        // page's number.
        let apps = g.unread_page_openers();
        if next.is_some() && !apps.is_empty() {
            let page = self.ix.display(g, st.from);
            let owner = apps.iter().find(|(a, _)| g.node_app(st.from) == Some(*a));
            let (why, at) = if let Some((_, app)) = owner {
                let why = format!("it belongs to {app}, an app without source, which may open it");
                (Some(why), None)
            } else if let Some(((path, line), named)) = g.page_number_out(st.from) {
                let names: Vec<String> = apps.iter().map(|(_, name)| name.clone()).collect();
                let app = assumed_kind("an app without source", names.len(), &names);
                let what = if named { "its" } else { "any page's" };
                let why = format!("{path}:{line} may hand on {what} number, and {app} may open it");
                (Some(why), Some((path.clone(), *line)))
            } else {
                (None, None)
            };
            if let Some(why) = why {
                let detail = format!("{page}: {why} inside a trap");
                self.block("order-unknown", format!("{page}|number"), detail, at);
            } else {
                self.unread_opener = true;
            }
        }
        next
    }

    /// Why `roots`, or code below, may raise an error that can be collected (ENG-1097), and where: such
    /// a raise, or the first code that was not read. `None`: every error below is a plain one.
    fn collectible_below(&self, roots: &[NodeIx]) -> Option<(String, Place)> {
        use crate::program::impact_graph::project::Key;
        use al_syntax::ir::ObjectKind::{Page, Report, XmlPort};
        let g = self.cx.g;
        let mut seen: HashSet<NodeIx> = roots.iter().copied().collect();
        let mut todo: std::collections::VecDeque<NodeIx> = roots.iter().copied().collect();
        // Not whole in the model. A page's, a report's and an XMLport's own expressions run code too.
        let not_whole = |n: NodeIx| {
            let rows = self.ix.rows_of(g, n);
            match &g.nodes[n as usize] {
                Key::Hub(_) => true,
                Key::Object(id) | Key::Start(id, _)
                    if matches!(id.kind, Page | Report | XmlPort) =>
                {
                    true
                }
                _ if g.flags(n) & flag::SYMBOL_ONLY != 0 => true,
                Key::Routine(_) if rows.is_empty() => !g.is_platform_publisher(n),
                _ => (rows.iter()).any(|r| {
                    (r.parse_incomplete || !r.body_available || r.statement_tree.is_none())
                        && !r.object_type.eq_fold_identifier("interface")
                }),
            }
        };
        let row_place = |r: &ModelRoutine, line: u32| -> Place {
            Some((r.source_anchor.source_unit_id.to_string(), line + 1))
        };
        // What was not read first, and where.
        let mut unread: Option<(String, Place)> =
            (roots.iter().find(|&&n| not_whole(n))).map(|&n| {
                let row = self.ix.rows_of(g, n).first().copied();
                let place = row.and_then(|r| row_place(r, r.declaration_start_line));
                (self.ix.display(g, n), place)
            });
        while let Some(n) = todo.pop_front() {
            let rows = self.ix.rows_of(g, n);
            for &s in self.ix.sites_from(n) {
                let st = &g.sites()[s as usize];
                if st.boundary == Boundary::Background {
                    continue;
                }
                // An app without source may implement the interface too.
                let open = st.via() == "interface" && g.unread_apps().next().is_some();
                let target = not_whole(st.to);
                if unread.is_none() && (open || target) {
                    let file = rows
                        .first()
                        .map(|r| r.source_anchor.source_unit_id.to_string());
                    let d = self.ix.display(g, st.to);
                    let what = if target {
                        d
                    } else {
                        format!("another implementer of the interface, called as {d}")
                    };
                    unread = Some((what, file.zip(st.line())));
                }
                if !matches!(g.nodes[st.to as usize], Key::Hub(_)) && seen.insert(st.to) {
                    todo.push_back(st.to);
                }
            }
            let app = g.node_app(n).map(|a| g.app_identity(a).0);
            for r in rows {
                let found = (r.statement_tree.as_deref())
                    .and_then(|t| may_collect_line(t, r.declaration_start_line))
                    .or_else(|| check_may_collect(r));
                if let Some(line) = found {
                    let d = self.ix.display(g, n);
                    return Some((format!("{d} may raise one"), row_place(r, line)));
                }
                if unread.is_none() {
                    let app = app.as_deref().unwrap_or("");
                    let unknown = (r.call_sites.iter())
                        .find(|c| {
                            (self.cx.unknown).is_some_and(|u| u.sites.contains(c.id.as_str()))
                        })
                        .map(|c| (c.callee_text.clone(), c.source_anchor.start_line));
                    unread = unknown
                        .or_else(|| unseen_code(r, app, &|of| g.unread_app_may_use(of)))
                        .map(|(what, line)| (what, row_place(r, line)));
                }
            }
        }
        unread.map(|(what, at)| {
            let why = format!("not all code below was read (first: {what}), so it may raise one");
            (why, at)
        })
    }

    /// ENG-1122: the loaded procedures that collect errors and may have opened one of [`Self::user_pages`].
    /// One gets a collectible error of any trigger of the page, also past a trap in between (web client and
    /// test runner, 2026-12-25). `Page.Run` counts too: whether the page opens while the procedure still
    /// runs, behind a dialog say, was not measured.
    fn collecting_openers(&mut self) -> Collectors {
        use crate::program::impact_graph::project::Key;
        let g = self.cx.g;
        // The node, and the way there: [`STEP`], [`UNKNOWN`].
        type At = (NodeIx, u8);
        let mut todo: std::collections::VecDeque<At> = self.user_pages.iter().copied().collect();
        let mut seen: HashSet<At> = todo.iter().copied().collect();
        // In the order found; `true`: a way without anything unknown.
        let mut further: Vec<(NodeIx, bool)> = Vec::new();
        while let Some((n, way)) = todo.pop_front() {
            if self.cx.cancel.is_some_and(|c| c()) {
                self.limit(Limit::Cancelled);
                return Collectors::Further(None);
            }
            let hub = matches!(&g.nodes[n as usize], Key::Hub(_));
            let way = if hub { way | UNKNOWN } else { way };
            for &s in g.sites_into(n) {
                let st = &g.sites()[s as usize];
                // A `TestPage` that is only declared opens nothing.
                if st.boundary == Boundary::Background
                    || st.via() == "declaredRunnable"
                    || g.has_hub_beside(s)
                {
                    continue;
                }
                let call = self.ix.rows_of(g, st.from).into_iter().find_map(|r| {
                    let a = st.anchor?;
                    match body_site(r, g.unit(a.unit), &a)? {
                        BodySite::Call(c) => Some(c),
                        BodySite::Record(_) => None,
                    }
                });
                if call.is_some_and(|c| background_start(c).is_some()) {
                    continue;
                }
                let way = if needs_the_user(g, st) {
                    way | STEP
                } else {
                    way
                };
                let collects = (self.ix.rows_of(g, st.from).into_iter())
                    .any(crate::engine::l5::traps::collects_errors);
                if collects {
                    if way == 0 {
                        return Collectors::Itself(self.ix.display(g, st.from));
                    }
                    let known = way & UNKNOWN == 0;
                    match further.iter_mut().find(|f| f.0 == st.from) {
                        Some(f) => f.1 |= known,
                        None => further.push((st.from, known)),
                    }
                }
                if seen.insert((st.from, way)) {
                    todo.push_back((st.from, way));
                }
            }
        }
        let known = further.iter().find(|f| f.1);
        Collectors::Further(known.or(further.first()).map(|&(n, known)| UnseenCode {
            kind: if known {
                COLLECTS_ABOVE
            } else {
                COLLECTS_OVER_UNKNOWN
            },
            count: further.len(),
            examples: vec![self.ix.display(g, n)],
        }))
    }

    /// A trap past a page's own trigger ([`past_a_page_trigger`]): neither a witness nor a `no`.
    fn not_judged(&mut self, display: &str, site: SiteIx, trap: &str, at: &Place) {
        self.block(
            "client-not-judged",
            format!("{display}#{site}|page"),
            format!(
                "{display}: whether {trap} gets an error of a page opened in it is open: alsem does \
                 not judge this trap yet"
            ),
            at.clone(),
        );
    }

    /// A loaded test routine that names `page`, or a page that shows it as a part, as a `TestPage`.
    /// A name that fits several pages may be this one.
    fn test_of_page(&mut self, page: NodeIx) -> Option<NodeIx> {
        let g = self.cx.g;
        let unsure = *self.unsure_test.get_or_insert_with(|| {
            g.page_run_hubs().into_iter().find_map(|h| {
                let sites = g.sites_into(h).iter().map(|&s| &g.sites()[s as usize]);
                sites
                    .clone()
                    .find(|st| st.via() == "declaredRunnable")
                    .map(|st| st.from)
            })
        });
        let mut pages = vec![page];
        let mut i = 0;
        while let Some(&p) = pages.get(i) {
            i += 1;
            for &s in g.sites_into(p) {
                let st = &g.sites()[s as usize];
                match st.via() {
                    "declaredRunnable" => return Some(st.from),
                    "part" if !pages.contains(&st.from) => pages.push(st.from),
                    _ => {}
                }
            }
        }
        unsure
    }

    /// Whether `site` is a page's lifecycle edge, where the walk stops (for
    /// intercepted errors [`Self::past_page_code`] decides). An
    /// open page runs its triggers and actions on user events, after the code
    /// that opened it has finished: the opener's transaction and its error
    /// handling are not around them, and a page needs a user. The page's
    /// triggers are entries of their own (`page-action`, `trigger-page`); a
    /// page action's `RunObject` is counted here, since the walker reports it
    /// only over a followed site.
    fn page_event(&mut self, from: WalkState, site: SiteIx) -> bool {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        if st.boundary != Boundary::Lifecycle || !is_page(g, st.from) {
            return false;
        }
        if g.is_action_run(site) {
            let counts = match self.q {
                CallersQuestion::PendingWrites => pending_any(from.ext),
                // Past a page, that page's own trigger is the entry (ENG-322).
                CallersQuestion::InterceptErrors => from.ext & PAGE == 0,
                CallersQuestion::NonInteractive => false,
            };
            if counts {
                self.entries
                    .entry("page-action")
                    .or_default()
                    .insert(st.from);
                self.entry_words
                    .entry((
                        from.tier == Tier::OnlyOpen
                            || (self.q == CallersQuestion::PendingWrites
                                && (from.ext & UNCERTAIN != 0 || from.ext & PENDING == 0)),
                        "page action",
                    ))
                    .or_default()
                    .insert(st.from);
            }
        }
        if self.q != CallersQuestion::InterceptErrors && self.page_stops.insert(site) {
            *self.stopped.entry("page-event").or_default() += 1;
        }
        if self.q == CallersQuestion::PendingWrites && from.ext & PENDING == 0 {
            self.closed_before(from, site);
            if self.user_saves.insert(site) {
                self.saved_by_user(site);
            }
        }
        true
    }

    /// ENG-344: what a user's insert, modify or delete on the page may have left open for the trigger or
    /// event that `site` runs: a write by anything the same save runs, and after the row is written the row
    /// itself. The order inside one save isn't used, and an insert, a modify and a rename count together: a
    /// typed or pasted key ran the rename alone, but a key that code changed was not measured.
    /// Several rows, measured on a list page in the web client (BC 28.4): deleted at once, the delete of
    /// one is open from the page's delete trigger of the next on. Pasted, new, over others or over their
    /// keys, each row closes before the next. No page type rules several rows out: a card may have a
    /// repeater.
    /// What the page's `OnAfterGetRecord` wrote counts too: it was open in a delete, which reads the row
    /// again first. It was closed when a user typed a value; a page that reads the row again before the
    /// save was not measured. `OnFindRecord` and `OnNextRecord` run in the same reading; neither was
    /// measured. What `OnAfterGetCurrRecord` wrote was closed when the next trigger or action ran, so it
    /// counts for a delete only: whether the reading before that runs it was not measured. What an
    /// `OnValidate` wrote, a control's, a field's or in a validate event, was closed before an insert or a
    /// modify, typed and pasted. A rename follows the key field's at once, with its write open. Code of
    /// another field may set the key too, which was not measured, so for a rename the code of every field
    /// and control counts.
    /// A page that keeps the user from the save ([`Self::user_cannot`]) is saved by code alone.
    /// Only ever `unknown`. That a write is open in the save was measured too: in the table's trigger, and
    /// from an extension's `OnAfter...` on.
    fn saved_by_user(&mut self, site: SiteIx) {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        let step = |n: NodeIx| match &g.nodes[n as usize] {
            Key::Routine(id) => user_save_step(id),
            _ => None,
        };
        let Some((op, saved)) = step(st.to) else {
            return;
        };
        let to = self.ix.display(g, st.to);
        let reads = |n: NodeIx| {
            matches!(&g.nodes[n as usize], Key::Routine(id) if id.enclosing_member_lc.is_none()
            && !id.request_page
            && match id.name_lc.as_str() {
                "onaftergetrecord" | "onaftergetrecordevent" | "onfindrecord" | "onnextrecord" => true,
                "onaftergetcurrrecord" | "onaftergetcurrrecordevent" => op == "delete",
                _ => false,
            })
        };
        // Code of a field or a control, or an event of one, but not of an action.
        let actions = [
            "onaction",
            "onbeforeaction",
            "onafteraction",
            "onbeforeactionevent",
            "onafteractionevent",
        ];
        let enters = |n: NodeIx| {
            matches!(&g.nodes[n as usize], Key::Routine(id) if !id.request_page
                && !actions.contains(&id.name_lc.as_str())
                && (id.enclosing_member_lc.is_some() || id.name_lc.contains("validate")))
        };
        // What else runs may belong to the insert as well as to the modify.
        let deed = if op == "delete" { op } else { "save" };
        // An insert or a modify runs each trigger once and starts closed, also when the one before it wrote:
        // measured in the BC 28.4 web client, 2026-12-26. An event may have several subscribers. One request to
        // an API page may save several rows, and the second starts open: measured on BC 28.4, 2026-12-26.
        let api = |c: &&ModelObject| {
            (c.page_type.as_deref()).is_some_and(|t| t.eq_fold_identifier("api"))
        };
        let once = matches!(op, "insert" | "modify")
            && !self.page_copies(st.from).iter().any(api)
            && matches!(&g.nodes[st.to as usize], Key::Routine(id) if !id.name_lc.as_str().ends_with("event"));
        let steps: Vec<NodeIx> = (self.ix.sites_from(st.from).iter())
            .map(|&s| g.sites()[s as usize].to)
            .filter(|&n| !(once && n == st.to))
            .filter(|&n| {
                reads(n)
                    || step(n).is_some_and(|(o, _)| (o == "delete") == (op == "delete"))
                    || op == "rename" && enters(n)
            })
            .collect();
        let blocked = self.user_cannot(op, st.from);
        // The save of a temporary row writes nothing itself.
        if !blocked && !self.temporary_page(st.from) {
            let page = self.ix.display(g, st.from);
            if saved {
                self.block(
                    "effects-incomplete",
                    format!("{}~{}~saved", st.to, st.from),
                    format!(
                        "{page}: a user's {op} writes the row before {to} runs, and leaves it open"
                    ),
                    None,
                );
            }
            if op == "delete" {
                self.block(
                    "effects-incomplete",
                    format!("{}~{}~rows", st.to, st.from),
                    format!(
                        "{page}: a user may delete several rows at once, and the delete of one may still be \
                         open when {to} runs for the next"
                    ),
                    None,
                );
            }
        }
        // Another app may subscribe to the page's own save event, also when the page is not extensible
        // and its table is internal: the AL compiler accepts that.
        if !self.cx.assume_no_dependents {
            let page = self.ix.display(g, st.from);
            self.block(
                "external-callers",
                format!("{}~{}~save", st.to, st.from),
                format!(
                    "an app that is not loaded may subscribe to the {deed} events of {page}, and leave a \
                     write open for {to} (`--no-dependents` says there is no such app)"
                ),
                None,
            );
        }
        if blocked {
            return;
        }
        // An app without source may extend the page or its table, or subscribe to them.
        let unread = |app: &str| self.unread_app_may_use(app);
        let mut apps: BTreeSet<String> = (steps.iter().chain([&st.from, &st.to]))
            .filter_map(|&n| g.node_app(n))
            .map(|a| g.app_identity(a).0)
            .collect();
        let tables = self.source_table_apps(st.from);
        // A table the model doesn't hold may be any app's.
        let of_unknown = tables.is_empty() && g.unread_apps().next().is_some();
        apps.extend(tables);
        if of_unknown || apps.iter().any(|app| unread(app)) {
            let page = self.ix.display(g, st.from);
            self.block(
                "effects-incomplete",
                format!("{}~{}~unread", st.to, st.from),
                format!(
                    "an app loaded without source may run code in a user's {deed} on {page}, and leave a \
                     write open for {to}"
                ),
                None,
            );
        }
        // An event's subscribers run in its place.
        let mut rows: Vec<(NodeIx, bool)> = steps.iter().map(|&n| (n, reads(n))).collect();
        for &n in &steps {
            let subs = (self.ix.sites_from(n).iter()).map(|&s| &g.sites()[s as usize]);
            rows.extend(
                subs.filter(|o| o.boundary == Boundary::EventDispatch)
                    .map(|o| (o.to, reads(n))),
            );
        }
        rows.sort_unstable();
        rows.dedup();
        let page = self.ix.display(g, st.from);
        let (same, read) = (
            format!("runs in the same {deed} by a user as {to}"),
            format!("runs when {page} reads a row, before a user's {deed} runs {to}"),
        );
        let when = |reads: bool| {
            if reads {
                (&read, "read")
            } else {
                (&same, "save")
            }
        };
        // A routine the model holds no body of; a platform event never has one.
        for &(n, reads) in (rows.iter()).filter(|&&(n, _)| self.ix.rows_of(g, n).is_empty()) {
            if steps.contains(&n)
                && matches!(&g.nodes[n as usize], Key::Routine(id) if id.name_lc.as_str().ends_with("event"))
            {
                continue;
            }
            let d = self.ix.display(g, n);
            let app = (g.node_app(n)).map_or_else(String::new, |a| g.app_identity(a).1);
            let (runs, key) = when(reads);
            self.block(
                "effects-incomplete",
                format!("{}~{n}~{key}", st.to),
                format!(
                    "{d} (app {app:?}) {runs}, and may leave a write open there: its code was not read"
                ),
                None,
            );
        }
        for (n, reads) in rows {
            let (runs, key) = when(reads);
            for r in self.ix.rows_of(g, n) {
                let Some((kind, what, _)) = self.may_leave_open(n, r) else {
                    continue;
                };
                let d = self.ix.display(g, n);
                self.block(
                    kind,
                    format!("{}~{n}~{key}", st.to),
                    format!("{d} {what} and {runs}: whether that write is open there is not known"),
                    Some((
                        r.source_anchor.source_unit_id.to_string(),
                        r.source_anchor.start_line + 1,
                    )),
                );
            }
        }
    }

    /// Whether page `p` surely keeps a user from the save `op`: `InsertAllowed = false` and its kin, with
    /// no page extension that may be its own. An extension may set them again (alc 18 takes that).
    fn user_cannot(&self, op: &str, p: NodeIx) -> bool {
        use crate::program::page_ui::op as bit;
        // A new row is inserted when its key is left; what the user then types is a modify. Whether a page
        // that forbids only the modify lets them was not measured.
        let bits: &[u8] = match op {
            "insert" => &[bit::INSERT],
            "delete" => &[bit::DELETE],
            _ => &[bit::MODIFY, bit::INSERT],
        };
        let model = self.ix.model;
        let copies = self.page_copies(p);
        !copies.is_empty()
            && copies.iter().all(|c| {
                bits.iter().all(|&b| model.page_blocks(&c.id, b))
                    && !self.unread_app_may_use(&c.app_guid)
                    && !(model.workspace.objects.iter()).any(|x| {
                        x.object_type == "PageExtension"
                            && may_extend(
                                x.extends_target_name.as_deref(),
                                &c.name,
                                c.object_number,
                            )
                    })
            })
    }

    /// Whether `app` is loaded without source, or an app that is may use it.
    fn unread_app_may_use(&self, app: &str) -> bool {
        let g = self.cx.g;
        (g.unread_apps().map(|a| g.app_identity(a))).any(|(id, _)| id.eq_fold_identifier(app))
            || g.unread_app_may_use(Some(app))
    }

    /// The model's copies of page `p`. App ids compare without case: the model keeps `app.json`'s.
    fn page_copies(&self, p: NodeIx) -> Vec<&ModelObject> {
        let g = self.cx.g;
        let Some(o) = g.object_node(p) else {
            return Vec::new();
        };
        let (guid, key) = (g.app_identity(o.app).0, o.key.model_key());
        (self.ix.model.workspace.objects.iter())
            .filter(|c| {
                c.object_type == "Page"
                    && c.object_key == key
                    && c.app_guid.eq_fold_identifier(&guid)
            })
            .collect()
    }

    /// The apps of every table that may be page `p`'s: each of its name or number, since the model keeps
    /// no namespace of a `SourceTable`.
    fn source_table_apps(&self, p: NodeIx) -> Vec<String> {
        let names: Vec<&str> = (self.page_copies(p).iter())
            .filter_map(|c| c.source_table_name.as_deref())
            .collect();
        (self.ix.model.workspace.objects.iter())
            .filter(|o| {
                o.object_type == "Table"
                    && names
                        .iter()
                        .any(|n| o.name.eq_fold_identifier(n) || n.parse() == Ok(o.object_number))
            })
            .map(|o| o.app_guid.clone())
            .collect()
    }

    /// Whether page `p` works on temporary records (`SourceTableTemporary`), in every copy of it.
    fn temporary_page(&self, p: NodeIx) -> bool {
        let copies = self.page_copies(p);
        !copies.is_empty() && (copies.iter()).all(|o| o.source_table_temporary == Some(true))
    }

    /// The blocker for a write that row `r` of node `n` may make and leave open, and the table it
    /// surely writes; `None` when it writes nothing, or surely commits what it writes.
    fn may_leave_open(
        &self,
        n: NodeIx,
        r: &ModelRoutine,
    ) -> Option<(&'static str, String, Option<String>)> {
        let unknown = (self.cx.unknown).is_some_and(|u| u.reach.contains(r.id.as_str()));
        let wrote = self.cone_write(&r.id);
        let arms = wrote.is_none() && (self.cx.cone_derived.code_and_arms().arms).may_write(&r.id);
        if wrote.is_none() && !unknown && !arms
            || !unknown && self.commits_its_writes(&r.id) && !self.commits_may_be_ignored(n)
        {
            return None;
        }
        let sure = (!unknown)
            .then(|| self.surely_written(&r.id, |_| true))
            .flatten();
        let (kind, what) = match &wrote {
            _ if arms => (
                crate::engine::l5::prove::CONFIGURED_DISPATCH,
                "may write through a configured dispatch".to_string(),
            ),
            Some((t, _)) => ("effects-incomplete", format!("may write {t}")),
            None => ("effects-incomplete", "may run unknown code".to_string()),
        };
        Some((kind, what, sure))
    }

    /// ENG-1125: what the page's other closing triggers, and those of the pages shown with it, may leave
    /// open in the closing trigger that `site` runs. Every `OnQueryClosePage` runs before every
    /// `OnClosePage`; the order among those of one name was not measured. Proven only for a page's own
    /// `OnQueryClosePage`, with a write that reaches an `exit(true)`.
    ///
    /// Measured in the BC 28.0 web client, 2026-12-25: that write is open in `OnClosePage` of the page and
    /// of its part, also when the user closes the page. A write before `CurrPage.Close` is not open in
    /// either trigger, the page opened with `Page.Run` or `RunModal`: the client ends the calling code
    /// and its transaction first. A test page runs the closing triggers inside `Close`: `alsem` answers
    /// for the client.
    fn closed_before(&mut self, from: WalkState, site: SiteIx) {
        let g = self.cx.g;
        let st = g.sites()[site as usize];
        let first = |n: NodeIx| closing_routine(g, n).is_some_and(closes_first);
        if closing_routine(g, st.to).is_none() {
            return;
        }
        let last = !first(st.to);
        let cone = self.cx.cone_derived.code_and_arms();
        // Runs before the target or may: all but an `OnClosePage` for an `OnQueryClosePage`.
        let pages = pages_shown_together(g, self.ix, st.from);
        let others: Vec<_> = (pages.iter())
            .flat_map(|&page| self.ix.sites_from(page))
            .map(|&s| g.sites()[s as usize].to)
            .filter(|&n| n != st.to && closing_routine(g, n).is_some() && (last || first(n)))
            .collect();
        // An event's subscribers run in its place.
        let mut rows: Vec<(NodeIx, bool)> = Vec::new();
        for n in others {
            let subs = self.ix.sites_from(n).iter().map(|&s| g.sites()[s as usize]);
            let subs: Vec<_> = (subs.filter(|o| o.boundary == Boundary::EventDispatch))
                .map(|o| (o.to, false))
                .collect();
            // Only a page is a node, never an extension of it; only the query trigger has an `exit(true)`.
            let own = matches!(&g.nodes[n as usize], Key::Routine(id)
                if g.node_of(&Key::Object(id.object.clone()))
                        .is_some_and(|p| !shown_as_part(g, p)));
            rows.push((n, own));
            rows.extend(subs);
        }
        rows.sort_unstable();
        rows.dedup();
        let commits = rows.iter().any(|&(n, ..)| {
            (self.ix.rows_of(g, n).iter()).any(|r| cone.code.may_commit_any(&r.id))
        });
        // Closing code nobody can see: a page of an app without source or one that such an app may
        // extend or subscribe to, or a trigger that the model holds no body of. A platform event's
        // publisher has none.
        let open_page = |p: NodeIx| {
            let app = g.node_app(p).map(|a| g.app_identity(a).0);
            g.flags(p) & flag::SYMBOL_ONLY != 0 || g.unread_app_may_use(app.as_deref())
        };
        let unseen: BTreeSet<NodeIx> = (rows.iter().map(|&(n, _)| n))
            .filter(|&n| self.ix.rows_of(g, n).is_empty() && !closing_event(g, n))
            .chain(pages.into_iter().filter(|&p| open_page(p)))
            .collect();
        // Such code may commit too, as may code that is not known: then no write is surely open.
        let commits = commits
            || !unseen.is_empty()
            || rows.iter().any(|&(n, ..)| {
                (self.ix.rows_of(g, n).iter()).any(|r| {
                    (self.cx.unknown).is_some_and(|u| u.reach.contains(r.id.as_str()))
                        || cone.arms.reaches_configured_dispatch(&r.id)
                })
            });
        for n in unseen {
            let (d, to) = (self.ix.display(g, n), self.ix.display(g, st.to));
            self.block(
                "effects-incomplete",
                format!("{}~{n}~close", st.to),
                format!(
                    "{d}: not all code that runs as it closes is loaded, and that code may leave a \
                     write open for {to}"
                ),
                None,
            );
        }
        for (n, own) in rows {
            let d = self.ix.display(g, n);
            for r in self.ix.rows_of(g, n) {
                let Some((kind, what, sure)) = self.may_leave_open(n, r) else {
                    continue;
                };
                let place = Some((
                    r.source_anchor.source_unit_id.to_string(),
                    r.source_anchor.start_line + 1,
                ));
                if let Some(t) = &sure
                    && last
                    && own
                    && !commits
                    && !self.ix.collided.contains(r.id.as_str())
                    && crate::engine::l5::pending_writes::open_at_exit_true(
                        r,
                        &self.sure_write_sites(n, r),
                    )
                {
                    let detail = format!("a write on {t} in {d}, which the same close runs first");
                    let uncertain = from.ext & UNCERTAIN != 0;
                    self.witness(
                        "pending-write",
                        st.from,
                        site,
                        from,
                        detail,
                        place,
                        false,
                        uncertain,
                    );
                    continue;
                }
                self.block(
                    kind,
                    format!("{}~{n}~close", st.to),
                    format!(
                        "{d} {what} and runs in the same close as {}: whether that write is open \
                         there is not known",
                        self.ix.display(g, st.to)
                    ),
                    place,
                );
            }
        }
    }

    fn entry_witness(
        &mut self,
        s: WalkState,
        kind: &'static str,
        word: &'static str,
        display: String,
    ) {
        if s.ext & MAY_RUN != 0 {
            let what = format!("{display} is a {kind} entry");
            return self.block_may_run(format!("{}|{kind}", s.node), what, None);
        }
        let key = (s.node, u32::MAX, kind, false);
        if !self.witness_keys.insert(key) {
            return;
        }
        self.witness_count += 1;
        if s.tier == Tier::OnlyOpen {
            self.open_witness_count += 1;
            if self.open_witnesses.len() >= OPEN_WITNESSES {
                return;
            }
        } else if self.witnesses.len() >= MAX_WITNESSES {
            return;
        }
        let g = self.cx.g;
        // A background-start entry is the started codeunit's object node: its
        // place is the first start site into it (the call, in the starter).
        let start = (kind == "background-start")
            .then(|| {
                g.sites_into(s.node).iter().find_map(|&x| {
                    let st = g.sites()[x as usize];
                    (st.boundary == Boundary::Background)
                        .then(|| st.anchor.map(|a| anchor_place(g, st.from, &a)))
                        .flatten()
                })
            })
            .flatten();
        let place = start.clone().or_else(|| {
            self.ix.row_for(g, s.node, None).map(|r| {
                (
                    r.source_anchor.source_unit_id.to_string(),
                    r.source_anchor.start_line + 1,
                )
            })
        });
        let extra = if s.ext & UNRECOGNIZED != 0 {
            " (past a GuiAllowed condition not recognized)"
        } else {
            ""
        };
        let detail = match (&start, kind) {
            (Some((file, line)), _) => format!(
                "{display} is started in a background session or task (at {file}:{line}){extra}"
            ),
            (None, "background-start") => {
                format!("{display} is started in a background session or task{extra}")
            }
            _ => match self.config_runs.get(&s.node) {
                Some(by) => format!("{display} is a {kind} entry: {by}{extra}"),
                None => format!("{display} is a {kind} entry{extra}"),
            },
        };
        // The human line's own words (output validation V2): the entry,
        // where it is started, the guard note; `detail` keeps its JSON text.
        let words = format!(
            "{display}{}{extra}",
            start
                .as_ref()
                .map(|(f, l)| format!(", started at {f}:{l}"))
                .unwrap_or_default()
        );
        let w = Witness {
            kind: "non-interactive-entry",
            words: Some(words),
            detail,
            file: place.as_ref().map(|p| p.0.clone()),
            line: place.map(|p| p.1),
            entry: Some(kind),
            entry_word: Some(word),
            hops: self.hops.get(&s).copied().unwrap_or(0),
            tier: s.tier,
            path: self.path_of(s),
            caller_dependent: false,
            after_unknown_code: false,
            guards: Vec::new(),
        };
        if s.tier == Tier::OnlyOpen {
            self.open_witnesses.push(w);
        } else {
            self.witnesses.push(w);
        }
    }
}

const NO_ROOTS_CONFIG: &str = "no roots.config.json in the workspace: job-queue entries and \
    published web services live in data, not in source";

/// ENG-1116: what [`runs_with`] says for each trigger that roots.config.json names, with the entry
/// and that trigger in words. A node that counts because the file names it is in neither map. Last: the entries of
/// which nothing beside the named trigger is known.
fn beside_named_triggers(
    cx: &CallersCx<'_>,
    ix: &Index<'_>,
) -> (
    HashMap<NodeIx, String>,
    HashMap<NodeIx, String>,
    Vec<String>,
) {
    let (mut runs, mut may_run, mut unknown) = (HashMap::new(), HashMap::new(), Vec::new());
    let mut counted = Vec::new();
    let published = published_kinds();
    let named: Vec<_> = (cx.model.root_classifications.iter())
        .filter(|rc| rc.source != "ast")
        .filter(|rc| {
            rc.kinds
                .iter()
                .filter_map(|k| root_kind_bit(k))
                .any(|b| b & published != 0)
        })
        .collect();
    if named.is_empty() {
        return (runs, may_run, unknown);
    }
    let stable = crate::engine::l4::summary::build_routine_stable_map(&cx.model.workspace.routines);
    let nodes = |rc: &RootClassification| {
        stable
            .get(&rc.routine_id)
            .map_or(Vec::new(), |id| cx.g.nodes_with_stable_id(id))
    };
    for rc in &named {
        for n in nodes(rc) {
            let by = format!(
                "entry \"{}\" of roots.config.json names {}",
                rc.config_entry_id.as_deref().unwrap_or("?"),
                ix.display(cx.g, n)
            );
            let mut beside = runs_with(cx.g, n);
            if beside.named_may_run {
                beside.may_run.push(n);
            } else {
                counted.push(n);
            }
            let trigger = |r: &&ModelRoutine| r.id == rc.routine_id && r.kind == "trigger";
            if beside.no_object && cx.model.workspace.routines.iter().any(|r| trigger(&r)) {
                unknown.push(format!(
                    "{by}, and the object it extends is not loaded, so what else runs with it is not known"
                ));
            }
            for (list, map) in [(beside.runs, &mut runs), (beside.may_run, &mut may_run)] {
                for other in list {
                    map.entry(other).or_insert_with(|| by.clone());
                }
            }
        }
    }
    for n in counted {
        runs.remove(&n);
        may_run.remove(&n);
    }
    (runs, may_run, unknown)
}

/// Answer `q` for the routine nodes `roots` (one routine; several nodes for
/// `#if` arms).
pub fn answer(q: CallersQuestion, roots: &[NodeIx], cx: &CallersCx<'_>) -> CallersAnswer {
    let ix = Index::new(cx.model, cx.g, cx.names);
    let under_ignore = std::cell::OnceCell::new();
    let entries = (
        unresolved_background_starts(cx.model),
        config_entries(cx.g, cx.model),
    );
    let walk = |runs: &[AssumedLink]| {
        let runs = runs.to_vec();
        answer_once(q, roots, cx, &ix, &under_ignore, &entries, runs)
    };
    let mut runs = Vec::new();
    let mut a = walk(&runs);
    if a.answer != ProveAnswer::No {
        a.commit_assumptions.clear();
        return a;
    }
    // ENG-1095: an assumption is stated only where a `no` rests on it (kraken, 2026-12-25: a `no`
    // with the assumption, not an `unknown`): a kind is dropped when the answer stays `no` with
    // its links taken as links that run. That walk looks past more `Commit`s, so what it relies
    // on in turn is judged too.
    let mut kept = Vec::new();
    while let Some(kind) = (a.commit_assumptions.iter())
        .map(|c| c.kind)
        .find(|k| !kept.contains(k))
    {
        runs.push(kind);
        let next = walk(&runs);
        if next.answer == ProveAnswer::No {
            a = next;
        } else {
            runs.pop();
            kept.push(kind);
        }
    }
    a
}

/// One walk of [`answer`]; `runs`: [`Visitor::runs`].
fn answer_once<'a>(
    q: CallersQuestion,
    roots: &[NodeIx],
    cx: &CallersCx<'a>,
    ix: &Index<'a>,
    under_ignore: &std::cell::OnceCell<IgnoreReaches>,
    (unresolved_bg, config): &(Vec<String>, HashMap<NodeIx, u16>),
    runs: Vec<AssumedLink>,
) -> CallersAnswer {
    let g = cx.g;
    let opts = WalkOptions {
        assume_no_dependents: cx.assume_no_dependents,
        cancel: cx.cancel,
        extra_entries: Some(config),
        ..WalkOptions::known_calls()
    };
    let mut v = Visitor::new(q, cx, ix, None, under_ignore, runs);
    let mut config_unknown = Vec::new();
    if q == CallersQuestion::NonInteractive {
        (v.config_runs, v.config_may_run, config_unknown) = beside_named_triggers(cx, ix);
    }
    // The question's own blockers, before the walk.
    for detail in config_unknown {
        v.block("publication-unknown", detail.clone(), detail, None);
    }
    if q == CallersQuestion::NonInteractive {
        match cx.inputs.map(|i| i.roots_config.as_ref()) {
            Some(None) => v.block(
                "publication-unknown",
                "roots.config.json".into(),
                NO_ROOTS_CONFIG.into(),
                None,
            ),
            // ENG-1107: what the file names and the overlay leaves out may be the way in.
            Some(Some(_)) => {
                for gap in (cx.model.roots_config_gaps.iter()).filter(|g| !g.whole_object) {
                    let why = gap.text.clone();
                    let detail =
                        format!("roots.config.json: {why}; so not every entry point is known");
                    v.block("publication-unknown", why, detail, None);
                }
            }
            None => {}
        }
        if let Some(i) = cx.inputs {
            let wsp = i.workspace.join("WebServicePublish.xml");
            if wsp.is_file() {
                v.block(
                    "unread-publication-file",
                    "WebServicePublish.xml".into(),
                    "WebServicePublish.xml is in the workspace and is not read: the web services \
                     it publishes are not entries here"
                        .into(),
                    None,
                );
            }
        }
        for u in unresolved_bg {
            v.block(
                "unresolved-background-target",
                u.clone(),
                format!("{u}: a background start whose codeunit is not a literal"),
                None,
            );
        }
    }
    let mut scratch = WalkScratch::default();
    let stats = walk_multi(g, roots, &opts, &mut scratch, &mut v);
    let mut unseen_code = Vec::new();
    if v.any_page_open != [false; 2] {
        // What any run hands on is the wider walk of the two.
        let mut above = PageOpeners::get(cx, ix, !v.any_page_open[0]);
        if above.any_run && !v.any_page_open[0] {
            above = PageOpeners::get(cx, ix, false);
        }
        if above.unseen_count > 0 {
            unseen_code.push(UnseenCode {
                kind: OPENS_ANY_PAGE,
                count: above.unseen_count,
                examples: above.unseen.clone(),
            });
        }
        for (kind, key, detail, at) in &above.blocks {
            v.block(kind, key.clone(), detail.clone(), at.clone());
        }
        v.user_pages
            .extend(above.user_pages.iter().map(|&(n, way)| (n, way | UNKNOWN)));
        v.newly_judged |= above.newly_judged;
        v.user_pages
            .extend(g.page_run_hubs().into_iter().map(|n| (n, UNKNOWN)));
    }
    // Only a `no` needs it.
    if !v.user_pages.is_empty()
        && v.witness_count == 0
        && v.blocked_counts.is_empty()
        && let Some((why, at)) = v.collectible_below(roots)
    {
        let pages: BTreeSet<NodeIx> = (v.user_pages.iter())
            .map(|&(n, _)| n)
            .filter(|&n| is_page(g, n))
            .collect();
        let openers = v.collecting_openers();
        if let Collectors::Itself(opener) = &openers {
            let mut one = pages.iter();
            let page = match (one.next(), one.next()) {
                (Some(&p), None) => ix.display(g, p),
                _ => "the page this runs in".to_string(),
            };
            let detail = format!(
                "{opener} has [ErrorBehavior(ErrorBehavior::Collect)] and may open {page}: it may then get an error that can be collected, and {why}"
            );
            v.block(
                crate::engine::l5::prove::COLLECTED_ERROR,
                opener.clone(),
                detail,
                at,
            );
        } else if v.newly_judged {
            let detail = format!(
                "an error raised here may be one that can be collected, and alsem does not judge yet who \
                 collects it: {why}"
            );
            v.block("client-not-judged", why, detail, at);
        } else {
            v.unread_opener |= !g.unread_page_openers().is_empty();
            // Without dependents nothing that is not loaded can open our own pages (AL has no
            // `Access` on a page).
            let others =
                |n: &&NodeIx| !cx.assume_no_dependents || g.node_app(**n) != Some(g.primary_app());
            let pages: Vec<String> = (pages.iter())
                .filter(others)
                .map(|&n| ix.display(g, n))
                .collect();
            if !pages.is_empty() {
                unseen_code.push(UnseenCode {
                    kind: UNLOADED_APP_OPENS_PAGE,
                    count: pages.len(),
                    examples: pages.into_iter().take(OPENERS_NAMED).collect(),
                });
            }
            if let Collectors::Further(Some(above)) = openers {
                unseen_code.push(above);
            }
        }
    }
    if v.unread_opener {
        let apps = g.unread_page_openers();
        let app = UnseenCode {
            kind: UNREAD_APP_OPENS_PAGE,
            count: apps.len(),
            examples: (apps.iter().take(OPENERS_NAMED))
                .map(|(_, name)| name.clone())
                .collect(),
        };
        unseen_code.insert(0, app);
    }
    // With nothing found above it, whether the Commit runs decides nothing.
    if v.uncertain_witness_count > 0 || !v.blocked_counts.is_empty() {
        for (r, why) in std::mem::take(&mut v.stopped_commits) {
            v.block(
                "effects-incomplete",
                format!("{r}~commit"),
                format!("{r}: {STOPPED_COMMIT}, {why}"),
                None,
            );
        }
        for (r, callee) in std::mem::take(&mut v.called_commits) {
            v.block(
                "effects-incomplete",
                format!("{r}~called-commit"),
                format!("{r}: {CALLED_COMMIT}, {callee}"),
                None,
            );
        }
    }
    if v.witness_count == v.open_witness_count {
        let calls: Vec<(String, Option<(String, u32)>)> = (v.open_witnesses.iter())
            .flat_map(|w| by_build_hops(&w.path))
            .map(|h| (h.display.clone(), h.file.clone().zip(h.line)))
            .collect();
        for (d, at) in calls {
            v.block(
                "unresolved-callsite",
                format!("{d}~{at:?}"),
                format!("{d}: which procedure this call runs depends on the build"),
                at,
            );
        }
    }
    let commit_assumptions = commit_assumptions(&v);
    let witness_count = v.witness_count;
    let mut blocked_by: Vec<ProveBlocker> = v.blockers.into_values().flatten().collect();
    if witness_count == v.open_witness_count
        && !(v.blocked_counts.is_empty() && witness_count == 0)
        && let Some(b) = super::prove::shared_bases_blocker(&cx.model.calls, &blocked_by)
    {
        *v.blocked_counts.entry(b.kind).or_default() += 1;
        blocked_by.push(b);
    }
    blocked_by.sort_by(|a, b| a.kind.cmp(b.kind).then(a.detail.cmp(&b.detail)));
    // A witness only through an open site (a hub's stand-in for "any page
    // run", "any call of this name") makes no `yes`: the hub over-approximates.
    // It is listed, and the `only-open` blocker it came with keeps a `no` out (past a page the trap
    // itself is that blocker, and no witness).
    let firm = witness_count - v.open_witness_count;
    let answer = if firm > 0 {
        ProveAnswer::Yes
    } else if v.blocked_counts.is_empty() && witness_count == 0 {
        ProveAnswer::No
    } else {
        ProveAnswer::Unknown
    };
    if answer != ProveAnswer::No {
        unseen_code.clear();
    }
    let mut witnesses = v.witnesses;
    // A collectible-only trap, and an isolated event's (it holds only with no
    // write pending), after the ones that catch every error.
    witnesses.sort_by_key(|w| {
        (
            w.tier,
            w.hops,
            matches!(w.kind, "collectible" | "isolated-event"),
        )
    });
    let mut open = v.open_witnesses;
    open.sort_by_key(|w| w.hops);
    witnesses.extend(open);
    let direct_callers = v
        .hops
        .iter()
        .filter(|(_, h)| **h == 1)
        .map(|(s, _)| s.node)
        .collect::<HashSet<_>>()
        .len();
    CallersAnswer {
        commit_assumptions,
        direct_callers,
        question: q,
        unseen_code,
        client_user_only: answer == ProveAnswer::No && v.met_page,
        external_pages: v.open_pages.len(),
        answer,
        witnesses,
        witness_count,
        open_witness_count: v.open_witness_count,
        uncertain_witness_count: v.uncertain_witness_count,
        blocked_by,
        blocked_counts: v.blocked_counts,
        entries: v.entries.into_iter().map(|(k, s)| (k, s.len())).collect(),
        entry_words: entry_word_counts(q, v.entry_words),
        uncaught_route: v.uncaught,
        stopped: v.stopped,
        commit_behavior: v.commit_behavior.into_iter().collect(),
        try_function_callers: v.try_function_callers.into_iter().collect(),
        not_intercepted: v.not_intercepted.into_iter().collect(),
        test_entries: v.tests.len(),
        unrecognized_guards: v.unrecognized.into_iter().collect(),
        assume_no_dependents: cx.assume_no_dependents,
        states: stats.states,
        nodes: v.nodes.len(),
    }
}

/// The answer as prove's `result` object (prove 2.4.0): `answer`,
/// `evidence[]`, `blockedBy[]`, `assumptions[]`, and the callers' context
/// fields beside them.
#[must_use]
pub fn result_value(a: &CallersAnswer) -> serde_json::Value {
    use serde_json::json;
    let evidence: Vec<serde_json::Value> = a
        .witnesses
        .iter()
        .map(|w| {
            let path: Vec<serde_json::Value> = w
                .path
                .iter()
                .map(|h| {
                    json!({
                        "routine": h.stable_id,
                        "display": h.display,
                        "site": h.file.as_ref().map(|f| json!({"file": f, "line": h.line})),
                        "boundary": h.boundary,
                    })
                })
                .collect();
            json!({
                "kind": w.kind,
                "detail": w.detail,
                "evidence": {"file": w.file, "line": w.line, "sourceKind": "source"},
                "entry": w.entry.map(|k| json!({"kind": k})),
                "hops": w.hops,
                "tier": w.tier.as_str(),
                // §8.3: the §8.1 word in a new field beside the legacy one.
                "pathTier": crate::engine::vocab::tier(w.tier),
                "callerDependent": w.caller_dependent.then_some(true),
                // ENG-382: unknown code may have ended the write's transaction.
                "afterUnknownCode": w.after_unknown_code.then_some(true),
                // ENG-382 (design §6): the conditions around the witness, not evaluated.
                "guards": (!w.guards.is_empty()).then(|| {
                    w.guards
                        .iter()
                        .map(|(file, g)| {
                            json!({
                                "kind": g.kind,
                                "condition": g.text,
                                "file": file,
                                "line": g.line + 1,
                                "evaluated": false,
                            })
                        })
                        .collect::<Vec<_>>()
                }),
                "path": path,
            })
        })
        .collect();
    let blocked: Vec<serde_json::Value> = a
        .blocked_by
        .iter()
        .map(crate::engine::l5::prove::blocker_to_value)
        .collect();
    let mut assumptions = Vec::new();
    if a.assume_no_dependents {
        assumptions.push("assume-no-dependents");
    }
    if !a.commit_assumptions.is_empty() {
        assumptions.push("commits-not-ignored");
    }
    let candidates = a.open_witness_count;
    let mut by_tier = serde_json::Map::new();
    let hub = candidates - a.uncertain_witness_count;
    if hub > 0 {
        by_tier.insert("via-hub".into(), hub.into());
    }
    if a.uncertain_witness_count > 0 {
        by_tier.insert(
            "after-unknown-code".into(),
            a.uncertain_witness_count.into(),
        );
    }
    let mut v = json!({
        "answer": a.answer.as_str(),
        "evidence": evidence,
        "evidenceCount": a.witness_count,
        "evidenceThroughOpenSites": a.open_witness_count,
        // Output validation V2 (§3.1, §8.1 result tier): established by the
        // static model vs candidates over a hub, counted apart.
        "establishedWitnesses": a.witness_count - candidates,
        "candidateWitnesses": {
            "count": candidates,
            "byTier": by_tier,
        },
        "blockedBy": blocked,
        "blockedByCounts": a.blocked_counts,
        "assumptions": assumptions,
        "entries": a.entries,
        "stopped": a.stopped,
        "commitBehavior": a.commit_behavior,
        "tryFunctionCallers": a.try_function_callers,
        "notIntercepted": a.not_intercepted,
        "testEntries": a.test_entries,
        "unrecognizedGuards": a.unrecognized_guards,
        "cone": {"states": a.states, "nodes": a.nodes},
        // Round-2 G24 (additive): the population explain's answers name.
        "directCallersAnalyzed": a.direct_callers,
    });
    if a.client_user_only {
        v["clientUserOnly"] = true.into();
    }
    if !a.unseen_code.is_empty() {
        let rows = a.unseen_code.iter();
        v["assumedUnseenCode"] = assumed_json(rows.map(|c| (c.kind.0, c.count, &c.examples)));
    }
    add_commit_assumptions(&mut v, a);
    v
}

/// ENG-1095: `assumedCommitsNotIgnored` on `v`, only where a `no` rests on it.
pub(crate) fn add_commit_assumptions(v: &mut serde_json::Value, a: &CallersAnswer) {
    if a.commit_assumptions.is_empty() {
        return;
    }
    let rows = a.commit_assumptions.iter();
    v["assumedCommitsNotIgnored"] =
        assumed_json(rows.map(|c| (c.kind.names().0, c.count, &c.examples)));
}

/// What a `no` assumes, from each kind's name, count and examples: `count`, at most
/// [`BLOCKER_SAMPLES`] `examples` (one of each kind first), and `kinds`, the count per kind.
fn assumed_json<'a>(
    rows: impl Iterator<Item = (&'a str, usize, &'a Vec<String>)> + Clone,
) -> serde_json::Value {
    let first = rows.clone().flat_map(|(_, _, e)| e.iter().take(1));
    let rest = rows.clone().flat_map(|(_, _, e)| e.iter().skip(1));
    let kinds: BTreeMap<&str, usize> = rows.clone().map(|(kind, n, _)| (kind, n)).collect();
    serde_json::json!({
        "count": kinds.values().sum::<usize>(),
        "examples": first.chain(rest).take(BLOCKER_SAMPLES).collect::<Vec<_>>(),
        "kinds": kinds,
    })
}

/// One kind of what a `no` assumes, with an example.
fn assumed_kind(words: &str, count: usize, examples: &[String]) -> String {
    let more = match count {
        0 | 1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    let example = examples.first().map_or("", String::as_str);
    format!("{words} ({example}{more})")
}

/// What a `no` assumes, after its answer line: each kind with an example, nothing for a firm one.
fn assumed_words(a: &CallersAnswer) -> String {
    let kinds: Vec<String> = (a.commit_assumptions.iter())
        .map(|c| assumed_kind(c.kind.names().1, c.count, &c.examples))
        .collect();
    if kinds.is_empty() {
        return String::new();
    }
    format!(
        ", assuming that no CommitBehavior::Ignore comes through {}",
        kinds.join(", or ")
    )
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The entry words of one class (`false`: established, `true`: over a hub),
/// largest first: `page actions 3, page triggers 2`.
/// The precedence of an entry kind word when one entry has several (output
/// validation §8.2, F53): the most specific kind is its own (a page
/// action's `OnAction` is a page action, not also a page trigger).
fn entry_kind_rank(word: &str) -> usize {
    [
        "test procedure",
        "install trigger",
        "upgrade trigger",
        "page action",
        "page trigger",
        "report trigger",
        "query trigger",
        "XMLport trigger",
        "table trigger",
        "event subscriber",
        "codeunit OnRun",
        // TLS-55: a routine only roots.config names as a job-queue or
        // web-service entry (`vocab::entry_word`); any source kind wins.
        "procedure",
        "public procedure",
    ]
    .iter()
    .position(|w| *w == word)
    .unwrap_or(usize::MAX)
}

/// Distinct entries counted per word (output validation §8.2, F53). By
/// entry KIND (pending writes, intercepted errors) the kinds are disjoint:
/// each entry counts once, in its own kind ([`entry_kind_rank`]), and under
/// "established" when any of its occurrences is (a candidate over a hub
/// only otherwise), so the counts add up to the distinct entries. By
/// execution CONTEXT (non-interactive) contexts may overlap and each word
/// counts its own entries (the line says so).
fn entry_word_counts<N: Ord + Copy>(
    q: CallersQuestion,
    words: BTreeMap<(bool, &'static str), BTreeSet<N>>,
) -> BTreeMap<(bool, &'static str), usize> {
    if q == CallersQuestion::NonInteractive {
        return words.into_iter().map(|(k, s)| (k, s.len())).collect();
    }
    let mut own: BTreeMap<N, (bool, &'static str)> = BTreeMap::new();
    for ((open, w), nodes) in &words {
        for n in nodes {
            let e = own.entry(*n).or_insert((*open, *w));
            if (*open, entry_kind_rank(w)) < (e.0, entry_kind_rank(e.1)) {
                *e = (*open, *w);
            }
        }
    }
    let mut out: BTreeMap<(bool, &'static str), usize> = BTreeMap::new();
    for k in own.into_values() {
        *out.entry(k).or_default() += 1;
    }
    out
}

fn entry_words_line(a: &CallersAnswer, over_hub: bool) -> String {
    let mut v: Vec<(&str, usize)> = a
        .entry_words
        .iter()
        .filter(|((h, _), _)| *h == over_hub)
        .map(|((_, w), n)| (*w, *n))
        .collect();
    v.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(y.0)));
    let by_context = a.question == CallersQuestion::NonInteractive;
    v.iter()
        .map(|(w, n)| {
            if by_context {
                format!("{w} {n}")
            } else {
                format!("{} {n}", crate::engine::vocab::entry_kind_plural(w))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every blocker kind with its count in the §8.1 words, largest first.
fn blocker_counts(a: &CallersAnswer) -> Vec<(String, usize)> {
    let mut v: Vec<(String, usize)> = a
        .blocked_counts
        .iter()
        .map(|(k, n)| (crate::engine::vocab::blocker(k), *n))
        .collect();
    v.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
    v
}

/// What the human text needs to name follow-ups (output validation §6.1):
/// the surface's words, the call's scope inputs, and the routine's selector.
#[derive(Clone, Copy, Debug)]
pub struct HumanCx<'s> {
    pub fcx: crate::engine::follow_up::Cx,
    pub selector: &'s str,
}

impl HumanCx<'_> {
    /// `detail` in the surface's words.
    fn detail(&self) -> &'static str {
        self.fcx.input(crate::engine::follow_up::Input::Detail)
    }
}

/// The blocker kinds of an `unknown`, at most `cap` named (largest first),
/// the rest counted: `external callers 2, over a hub 9`.
fn blockers_named(
    kinds: &[(String, usize)],
    cap: usize,
    detail: bool,
    hcx: &HumanCx<'_>,
) -> String {
    let shown = if detail {
        kinds.len()
    } else {
        cap.min(kinds.len())
    };
    let mut s = kinds[..shown]
        .iter()
        .map(|(k, n)| format!("{k} {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    if kinds.len() > shown {
        let more = kinds.len() - shown;
        s.push_str(&format!(
            ", and {more} more {} ({} lists them)",
            if more == 1 { "kind" } else { "kinds" },
            hcx.detail()
        ));
    }
    s
}

/// The one-line form explain's "callers' context" section prints.
#[must_use]
pub fn summary_line(a: &CallersAnswer) -> String {
    let label = match a.question {
        CallersQuestion::PendingWrites => "pending writes",
        CallersQuestion::InterceptErrors => "intercepted errors",
        CallersQuestion::NonInteractive => "non-interactive",
    };
    let mut s = format!("{label}: {}", a.answer.as_str());
    match a.answer {
        ProveAnswer::Yes => {
            let of = match a.question {
                CallersQuestion::PendingWrites => "of an uncommitted write when this runs",
                CallersQuestion::InterceptErrors => "of a caller that may intercept its error",
                CallersQuestion::NonInteractive => "of an entry no user answers",
            };
            s.push_str(&format!(
                " — {} {of}",
                plural(a.witness_count, "witness", "witnesses")
            ));
            let established = entry_words_line(a, false);
            if !established.is_empty() {
                s.push_str(&format!(" ({established})"));
            }
        }
        ProveAnswer::Unknown => {
            let kinds: Vec<String> = blocker_counts(a)
                .iter()
                .map(|(k, n)| format!("{k} {n}"))
                .collect();
            s.push_str(&format!(" (blockers: {})", kinds.join(", ")));
        }
        ProveAnswer::No => s = format!("{label}: {}{}", no_words(a), no_limits(a)),
    }
    s
}

/// The words of a callers' context `no`: the whole cone was seen and nothing blocks it (§8.1), or,
/// with an assumption, never called decided. `--no-dependents` is one too.
fn no_words(a: &CallersAnswer) -> &'static str {
    if a.assume_no_dependents || !a.unseen_code.is_empty() || !a.commit_assumptions.is_empty() {
        "no, under an assumption"
    } else {
        crate::engine::vocab::NO_EVERY_CANDIDATE_DECIDED
    }
}

/// The population a question's answer is about, for an `unknown`'s answer
/// line (§3.1: the question's own population, not all callers).
fn population(q: CallersQuestion) -> &'static str {
    match q {
        CallersQuestion::PendingWrites => "pending write",
        CallersQuestion::InterceptErrors => "intercepting caller",
        CallersQuestion::NonInteractive => "non-interactive route",
    }
}

/// [`population`] with its article ("an intercepting caller"), for ENG-251's "could hide …".
fn a_population(q: CallersQuestion) -> &'static str {
    match q {
        CallersQuestion::PendingWrites => "a pending write",
        CallersQuestion::InterceptErrors => "an intercepting caller",
        CallersQuestion::NonInteractive => "a non-interactive route",
    }
}

/// What an `unknown` does not establish (§4.4, F20, F21, F79), in the
/// question's terms.
fn not_established(q: CallersQuestion) -> &'static str {
    match q {
        CallersQuestion::PendingWrites => {
            "that no caller has a write pending when it runs; do not assume a COMMIT added here \
             commits only this routine's work"
        }
        CallersQuestion::InterceptErrors => {
            "that no caller turns this error into false; and nothing here says which writes roll \
             back"
        }
        CallersQuestion::NonInteractive => {
            "that a user is present; do not assume an interactive session in code added here"
        }
    }
}

/// The hubs on the candidate paths, in the §8.1 form with the site that
/// enters each (the hop before it leaves there), distinct, at most `cap`.
fn candidate_hubs(a: &CallersAnswer, cap: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in a.witnesses.iter().filter(|w| w.tier == Tier::OnlyOpen) {
        for (i, h) in w.path.iter().enumerate() {
            let Some(kind) = &h.hub else { continue };
            let at = i
                .checked_sub(1)
                .and_then(|j| w.path.get(j))
                .and_then(|p| Some(format!("{}:{}", p.file.as_ref()?, p.line?)));
            let s = crate::engine::vocab::hub(kind, None, at.as_deref());
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out.truncate(cap);
    out
}

/// ENG-1243: the hops of `path` that leave by a call of which the build chooses the target.
fn by_build_hops(path: &[PathHop]) -> impl Iterator<Item = &PathHop> {
    path.iter().filter(|h| h.boundary == Some(BY_BUILD))
}

/// What the candidates of an answer pass, and what that means: a hub, or (ENG-1243) only calls of
/// which the build chooses the target.
fn passed(a: &CallersAnswer) -> (&'static str, &'static str) {
    let paths = || (a.witnesses.iter()).filter(|w| w.tier == Tier::OnlyOpen);
    if paths().any(|w| by_build_hops(&w.path).next().is_some()) && candidate_hubs(a, 1).is_empty() {
        ("an undecided call", "which may run another procedure")
    } else {
        ("a hub", "which may lead anywhere")
    }
}

/// A witness path's hops, a hub in the §8.1 form with its entering site. A
/// location prints once (§7.5, F45): the hop that enters a hub does not
/// print the site the hub's `at` names.
pub(crate) fn path_text(path: &[PathHop]) -> String {
    let mut hops: Vec<String> = Vec::new();
    for (i, h) in path.iter().enumerate() {
        if let Some(kind) = &h.hub {
            let at = i
                .checked_sub(1)
                .and_then(|j| path.get(j))
                .and_then(|p| Some(format!("{}:{}", p.file.as_ref()?, p.line?)));
            hops.push(crate::engine::vocab::hub(kind, None, at.as_deref()));
            continue;
        }
        let enters_hub = path.get(i + 1).is_some_and(|n| n.hub.is_some());
        // Round-2 G45: a hop's location is where it leaves toward the next
        // hop, never its definition, and says so.
        let role = match h.boundary {
            Some("event") => "raised at",
            Some("trigger") => "operation at",
            _ => "called at",
        };
        hops.push(match (&h.file, h.line) {
            (Some(f), Some(l)) if !enters_hub => format!("{} ({role} {f}:{l})", h.display),
            _ => h.display.clone(),
        });
    }
    hops.join(" → ")
}

/// The blocker kinds that carry an action (§7.5, F45): a guard to rewrite
/// in a shape the analysis recognizes, a `roots.config.json` to add, a
/// publication file the analysis does not read.
const ACTION_KINDS: &[&str] = &[
    "unrecognized-guard",
    "publication-unknown",
    "unread-publication-file",
];

/// ` at <file>:<line>` of a blocker's anchor (1-based), or nothing.
fn blocker_place(b: &ProveBlocker) -> String {
    b.anchor
        .as_ref()
        .and_then(|x| Some(format!(" at {}:{}", x.file.as_ref()?, x.line? + 1)))
        .unwrap_or_default()
}

/// `to narrow it:` (round 2 G20, r1 §7.5): what the user can change for
/// each blocker kind that carries an action, before the other blockers — a
/// guard the analysis does not recognize (where), a `roots.config.json` to
/// add, a publication file it does not read. `None` with no such blocker.
fn narrow_line(a: &CallersAnswer) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for key in ACTION_KINDS {
        let Some(&n) = a.blocked_counts.get(key) else {
            continue;
        };
        let first = a.blocked_by.iter().find(|b| b.kind == *key);
        let place = first.map(blocker_place).unwrap_or_default();
        parts.push(match *key {
            "unrecognized-guard" if n == 1 => format!("the guard{place} is not recognized"),
            "unrecognized-guard" => {
                format!("{n} guards are not recognized (the first{place})")
            }
            "publication-unknown" if first.is_none_or(|b| b.detail == NO_ROOTS_CONFIG) => {
                "a roots.config.json would name the background targets (job-queue entries and \
                 published web services live in data, not in source)"
                    .to_string()
            }
            _ => first.map_or_else(
                || crate::engine::vocab::blocker(key).to_string(),
                |b| b.detail.clone(),
            ),
        });
    }
    (!parts.is_empty()).then(|| format!("  to narrow it: {}", parts.join("; ")))
}

/// `blocked by:` on one line (§7.5, F45): the kinds that carry an action
/// first, each with its first example (what to change and where), then
/// every other kind's count, largest first. `detail` lists examples of each
/// kind on the lines below.
fn blocked_by_line(
    a: &CallersAnswer,
    kinds: &[(String, usize)],
    detail: bool,
    hcx: &HumanCx<'_>,
) -> String {
    let action_words: Vec<String> = ACTION_KINDS
        .iter()
        .map(|k| crate::engine::vocab::blocker(k))
        .collect();
    let mut parts: Vec<String> = Vec::new();
    for key in ACTION_KINDS {
        let Some(n) = a.blocked_counts.get(key) else {
            continue;
        };
        // Round-2 G25: an `unknown`'s `to narrow it:` line already names
        // each action kind's example; it is not printed twice.
        let narrowed = a.answer == ProveAnswer::Unknown;
        let example = a
            .blocked_by
            .iter()
            .find(|b| b.kind == *key)
            .filter(|_| !narrowed)
            .map(|b| format!(" ({}{})", b.detail, blocker_place(b)))
            .unwrap_or_default();
        parts.push(format!(
            "{} {n}{example}",
            crate::engine::vocab::blocker(key)
        ));
    }
    parts.extend(
        kinds
            .iter()
            .filter(|(k, _)| !action_words.contains(k))
            .map(|(k, n)| format!("{k} {n}")),
    );
    let more = if detail {
        String::new()
    } else {
        format!("; {} lists examples of each kind", hcx.detail())
    };
    format!("  blocked by: {}{more}", parts.join(", "))
}

/// A stop reason in words (the JSON keeps its key).
fn stop_words(key: &str) -> &str {
    match key {
        "commit" => "a COMMIT",
        "checked-run" => "a checked Codeunit.Run",
        "checked-run-trap" => "a checked Codeunit.Run (its own transaction)",
        "background-start" => "a background start (a new session)",
        "try-function" => "a TryFunction",
        "asserterror" => "asserterror",
        "gui-allowed" => "if GuiAllowed",
        "page-event" => "a page's own trigger or action (a later user event)",
        k => k,
    }
}

/// The `re-analysis under an assumption:` line of an `unknown` (§4.4): every
/// input that removes a blocker kind, with what it removes and what stays.
/// For the callers' context questions the one input is
/// `assumeNoDependents` (it removes `external callers`). `None` when no
/// input removes a kind of this answer.
fn reanalysis_line(a: &CallersAnswer, detail: bool, hcx: &HumanCx<'_>) -> Option<String> {
    let call = reanalysis_follow_up(a, hcx)?;
    let external = a.blocked_counts.get("external-callers").copied()?;
    let calls = if a.external_pages == 0 {
        "calls"
    } else {
        "calls or opens"
    };
    let who = match external {
        1 if a.external_pages == 1 => "this page".to_string(),
        _ if a.external_pages == external => format!("these {external} pages"),
        _ if a.external_pages > 0 => format!("these {external} routines and pages"),
        1 => "this routine".to_string(),
        2..=5 => format!("these {external} routines"),
        _ => format!("the {external} routines other apps may call"),
    };
    let stay: Vec<(String, usize)> = blocker_counts(a)
        .into_iter()
        .filter(|(k, _)| k != "external callers")
        .collect();
    let removes = if stay.is_empty() {
        format!("removes every blocker of this answer (external callers {external})")
    } else {
        format!(
            "removes external callers {external}; stay: {}",
            blockers_named(&stay, 3, detail, hcx)
        )
    };
    // §6.1: at `--surface=mcp` the complete call; on the CLI the flag.
    let how = match hcx.fcx.surface {
        crate::engine::follow_up::Surface::Mcp => call.text(hcx.fcx.surface),
        crate::engine::follow_up::Surface::Cli => {
            crate::engine::follow_up::Input::AssumeNoDependents
                .cli()
                .to_string()
        }
    };
    Some(format!(
        "  re-analysis under an assumption: {how} — only if no other app {calls} {who}; {removes}"
    ))
}

/// The `re-analysis under an assumption:` call of an `unknown` (§6.1): the
/// same question with `assumeNoDependents: true`, a conditional follow-up.
/// `None` when no input removes a kind of this answer.
#[must_use]
pub fn reanalysis_follow_up(
    a: &CallersAnswer,
    hcx: &HumanCx<'_>,
) -> Option<crate::engine::follow_up::FollowUp> {
    let external = a.blocked_counts.get("external-callers").copied()?;
    if a.assume_no_dependents || a.answer != ProveAnswer::Unknown {
        return None;
    }
    Some(
        crate::engine::follow_up::FollowUp::prove(
            hcx.fcx,
            hcx.selector,
            a.question.id(),
            &format!(
                "removes the external callers blockers ({external}), only if no other app calls {}\
                 them",
                if a.external_pages > 0 {
                    "or opens "
                } else {
                    ""
                }
            ),
        )
        .arg("assumeNoDependents", true)
        .conditional(),
    )
}

/// The `n` external callers of `a` in words.
fn external_words(a: &CallersAnswer, n: usize) -> String {
    let routines = n.saturating_sub(a.external_pages);
    let mut out = Vec::new();
    if routines > 0 {
        out.push(format!(
            "{} other apps may call",
            plural(routines, "routine", "routines")
        ));
    }
    if a.external_pages > 0 {
        out.push(format!(
            "{} other apps may open",
            plural(a.external_pages, "page", "pages")
        ));
    }
    out.join(" and ")
}

/// What a candidate write comes before, in words: it may have ended the transaction.
fn may_end(a: &CallersAnswer) -> &'static str {
    let says = |words: &str| a.blocked_by.iter().any(|b| b.detail.contains(words));
    // ENG-1095, ENG-427
    match (says(STOPPED_COMMIT), says(CALLED_COMMIT)) {
        (true, true) => "unknown code, a Commit that may do nothing or a call that commits",
        (true, false) => "unknown code or a Commit that may do nothing",
        (false, true) => "unknown code or a call that commits",
        (false, false) => "unknown code",
    }
}

/// The `plain reading:` line of an `unknown` (§4.4): what the analyzed
/// callers show, and why the answer is still unknown.
fn plain_reading(a: &CallersAnswer) -> String {
    // What the analyzed callers show when they found witnesses (each only over a hub).
    let (over, may) = passed(a);
    let found: String = match a.question {
        CallersQuestion::NonInteractive => {
            format!("every non-interactive route found passes {over}, {may}")
        }
        // ENG-382: or after unknown code, which may have ended the transaction.
        CallersQuestion::PendingWrites if a.uncertain_witness_count > 0 => format!(
            "every pending write found reaches it over {over} or after {}, which may \
             have ended the transaction",
            may_end(a)
        ),
        CallersQuestion::PendingWrites => {
            format!("every pending write found reaches it over {over}, {may}")
        }
        CallersQuestion::InterceptErrors => {
            format!("every interception found reaches it over {over}, {may}")
        }
    };
    let why: Vec<String> = blocker_counts(a)
        .into_iter()
        .take(3)
        .map(|(k, n)| match k.as_str() {
            "external callers" => external_words(a, n),
            // Round-3 c02: a noun phrase after "because of".
            "over a hub" => format!(
                "{} that {} it only over a hub",
                plural(n, "caller", "callers"),
                if n == 1 { "reaches" } else { "reach" }
            ),
            _ => format!("{k} {n}"),
        })
        .collect();
    // ENG-251: the blockers lead; an absence is said only as "none found outside them", never as a bare "no … was
    // found" a reader takes for "all clear".
    if a.witness_count > 0 {
        format!(
            "  plain reading: unknown because of {}; {found}",
            why.join(", ")
        )
    } else {
        format!(
            "  plain reading: unknown because of {}, any of which could hide {}; none was found outside them",
            why.join(", "),
            a_population(a.question)
        )
    }
}

/// explain's "callers' context" section for one card (agent-tasks §6.6): the
/// three answers' one-line forms, and their JSON (`callersContext`). `None`
/// when the routine is not in the sited graph.
#[must_use]
pub fn section(cx: &CallersCx<'_>, root: &str, hcx: &HumanCx<'_>) -> Option<CallersSection> {
    let nodes = cx.g.nodes_with_stable_id(root);
    if nodes.is_empty() {
        return None;
    }
    // Output validation V2 (§5.1, F29): the section leads the card, and each
    // answer names its evidence: a `yes` its first witness (tier, what and
    // where, its path), an `unknown` every blocker kind and the input that
    // removes one. Round-2 G24: an answer that found nothing says among
    // which population (the direct callers the walk analyzed), and the
    // three answers' short forms are the card's `answer:` line.
    // r3 H7: a lock edit's answer leads with its limit: no lock facts are
    // kept for the callers (round-2 G24, G48), so the block's first line
    // says their held locks are not analyzed.
    let mut lines = vec![
        "for adding a COMMIT, an error or UI here (callers' context):".to_string(),
        "  locks held by callers: not analyzed (no lock facts)".to_string(),
    ];
    let mut short: Vec<String> = Vec::new();
    let mut json = serde_json::Map::new();
    for q in [
        CallersQuestion::PendingWrites,
        CallersQuestion::InterceptErrors,
        CallersQuestion::NonInteractive,
    ] {
        let a = answer(q, &nodes, cx);
        short.push(short_answer(&a));
        let first = a
            .witnesses
            .iter()
            .find(|w| w.tier != Tier::OnlyOpen && !w.after_unknown_code);
        if a.answer == ProveAnswer::Yes
            && let Some(w) = first
        {
            let what = match (&w.words, &w.file, w.line) {
                (Some(words), _, _) => words.clone(),
                (None, Some(f), Some(l)) => format!("{} at {f}:{l}", w.detail),
                _ => w.detail.clone(),
            };
            lines.push(format!(
                "  {}; first [{}]: {what}",
                summary_line(&a),
                crate::engine::vocab::tier(w.tier)
            ));
            lines.extend(crate::engine::path_segments::elide(vec![format!(
                "    path: {}",
                path_text(&w.path)
            )]));
        } else if a.answer == ProveAnswer::Unknown {
            lines.push(format!("  {}", found_among_line(&a)));
        } else {
            lines.push(format!("  {}", summary_line(&a)));
        }
        if a.answer == ProveAnswer::Unknown
            && let Some(l) = reanalysis_line(&a, false, hcx)
        {
            lines.push(format!("    {}", l.trim_start()));
        }
        let mut follow_ups: Vec<serde_json::Value> = Vec::new();
        if let Some(f) = reanalysis_follow_up(&a, hcx) {
            follow_ups.push(f.json());
        }
        let mut row = serde_json::json!({
            "answer": a.answer.as_str(),
            "evidenceCount": a.witness_count,
            "entries": a.entries,
            "blockedByCounts": a.blocked_counts,
            "followUps": follow_ups,
            "directCallersAnalyzed": a.direct_callers,
        });
        add_commit_assumptions(&mut row, &a);
        json.insert(q.id().into(), row);
    }
    // Round-2 G24 (G48's output limitation): no lock facts are kept for the
    // callers, so their held locks are not analyzed (the first line above;
    // the `answer:` summary says so too).
    short.push("caller-held locks and their order: not analyzed".to_string());
    json.insert(
        "locksHeldByCallers".into(),
        serde_json::json!({"analyzed": false, "reason": "no lock facts"}),
    );
    // §6.1: one complete call; the other two questions take the same form.
    let ask = crate::engine::follow_up::FollowUp::prove(
        hcx.fcx,
        hcx.selector,
        CallersQuestion::PendingWrites.id(),
        "witnesses and blockers",
    );
    lines.push(format!(
        "  ask: {} (or question {} | {}) for witnesses and blockers",
        ask.text(hcx.fcx.surface),
        CallersQuestion::InterceptErrors.id(),
        CallersQuestion::NonInteractive.id()
    ));
    Some(CallersSection {
        json: serde_json::Value::Object(json),
        lines,
        answer: short.join("; "),
    })
}

/// explain's callers' context section for one card (round-2 G24).
pub struct CallersSection {
    /// JSON `callersContext`.
    pub json: serde_json::Value,
    /// The section's human lines.
    pub lines: Vec<String>,
    /// The three answers' short forms, the card's `answer:` line
    /// (`pending writes: yes (8 witnesses); intercepted errors: unknown; …`).
    pub answer: String,
}

/// One answer's short form for the `answer:` line (round-2 G24).
fn short_answer(a: &CallersAnswer) -> String {
    let label = match a.question {
        CallersQuestion::PendingWrites => "pending writes",
        CallersQuestion::InterceptErrors => "intercepted errors",
        CallersQuestion::NonInteractive => "non-interactive",
    };
    match a.answer {
        ProveAnswer::Yes => format!(
            "{label}: yes ({})",
            plural(a.witness_count, "witness", "witnesses")
        ),
        ProveAnswer::No if !a.unseen_code.is_empty() || !a.commit_assumptions.is_empty() => {
            format!("{label}: no, under an assumption (below)")
        }
        ProveAnswer::No if a.client_user_only => {
            format!("{label}: no, for a user in the client")
        }
        ProveAnswer::No => format!("{label}: no"),
        ProveAnswer::Unknown => format!("{label}: unknown"),
    }
}

/// An `unknown`'s line (round-2 G24): what was found among the computed
/// population (the direct callers the walk analyzed), then why the answer
/// is unknown in plain words.
fn found_among_line(a: &CallersAnswer) -> String {
    let label = match a.question {
        CallersQuestion::PendingWrites => "pending writes",
        CallersQuestion::InterceptErrors => "intercepted errors",
        CallersQuestion::NonInteractive => "non-interactive",
    };
    let among = plural(
        a.direct_callers,
        "analyzed direct caller",
        "analyzed direct callers",
    );
    let found = if a.uncertain_witness_count > 0 {
        // ENG-382: candidates after unknown code (it may have ended the transaction).
        format!(
            "none established among {among} ({} over {} or after {})",
            plural(a.open_witness_count, "candidate", "candidates"),
            passed(a).0,
            may_end(a)
        )
    } else if a.open_witness_count > 0 {
        format!(
            "none established among {among} ({} over {})",
            plural(a.open_witness_count, "candidate", "candidates"),
            passed(a).0
        )
    } else {
        format!("none found among {among}")
    };
    let why: Vec<String> = blocker_counts(a)
        .into_iter()
        .map(|(k, n)| match k.as_str() {
            "external callers" => external_words(a, n),
            // Round-3 c02: a noun phrase after "because of".
            "over a hub" => format!(
                "{} that {} it only over a hub",
                plural(n, "caller", "callers"),
                if n == 1 { "reaches" } else { "reach" }
            ),
            _ => format!("{k} {n}"),
        })
        .collect();
    // ENG-251: the blockers lead; what was (not) found among the callers follows.
    format!("{label}: unknown because of {}; {found}", why.join(", "))
}

/// ENG-322: what a `no` past a page's code is about.
const CLIENT_USER_ONLY: &str =
    ", for a user in the client (not for a test that takes the page with a handler)";

/// ENG-322: what a `no` does not cover and what it assumes; nothing for a plain `no`.
fn no_limits(a: &CallersAnswer) -> String {
    let scope = if a.client_user_only {
        CLIENT_USER_ONLY
    } else {
        ""
    };
    let (above, unseen): (Vec<_>, Vec<_>) =
        (a.unseen_code.iter()).partition(|c| c.kind.0 == COLLECTS_ABOVE.0);
    let above: String = (above.iter())
        .map(|c| {
            let more = match c.count {
                0 | 1 => String::new(),
                // Their way here may be another one.
                n => format!(", +{} more to check", n - 1),
            };
            let name = c.examples.first().map_or("", String::as_str);
            let when = c.kind.1;
            format!(
                ", assuming that no procedure that collects errors opened the page: {name} could have, {when}{more}"
            )
        })
        .collect();
    let unseen: Vec<String> = (unseen.iter())
        .map(|c| assumed_kind(c.kind.1, c.count, &c.examples))
        .collect();
    let unseen = if unseen.is_empty() {
        String::new()
    } else {
        format!(
            ", assuming that no code the analysis cannot see catches it: {}",
            unseen.join(", ")
        )
    };
    format!("{scope}{unseen}{above}{}", assumed_words(a))
}

/// prove's human answer for a callers' context question.
#[must_use]
pub fn format_human(header: &str, a: &CallersAnswer, detail: bool, hcx: &HumanCx<'_>) -> String {
    let q = a.question;
    let mut lines = vec![
        format!("--- {header} ---"),
        format!(
            "  question: {} — callers' context (not about the routine's own effects)",
            q.id()
        ),
    ];
    let candidates = a.open_witness_count;
    let established = a.witness_count - candidates;
    let kinds = blocker_counts(a);
    lines.push(match a.answer {
        ProveAnswer::Yes => format!("  answer:   yes — {}", q.yes_text()),
        ProveAnswer::No => format!(
            "  answer:   {} — {}{}",
            no_words(a),
            q.no_text(),
            no_limits(a)
        ),
        // §3.1 (F10): only candidates over a hub were found; the answer
        // names the hub kinds on their paths, never presents them as
        // evidence.
        ProveAnswer::Unknown if candidates > a.uncertain_witness_count => {
            let hubs = candidate_hubs(a, 3);
            let (over, _) = passed(a);
            // ENG-251: the blocker (the hub) leads.
            format!(
                "  answer:   unknown — blocked by: {} {over}{}; no {} without {over} was established \
                 in the analyzed graph",
                plural(
                    candidates - a.uncertain_witness_count,
                    "candidate passes",
                    "candidates pass"
                ),
                if hubs.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", hubs.join(", "))
                },
                population(q)
            )
        }
        // ENG-251: the blockers lead, and the line never says "no … was found" (read as "all clear").
        ProveAnswer::Unknown => format!(
            "  answer:   unknown — blocked by: {}; any of these could hide {}",
            blockers_named(&kinds, 3, false, hcx),
            a_population(q)
        ),
    });
    // §4.4 (F19-F21, F79): on `unknown`, the plain reading, the conclusion
    // the answer does not support, and the input that removes a blocker.
    if a.answer == ProveAnswer::Unknown {
        lines.push(plain_reading(a));
        // Round 2 G20: the blockers that carry an action, first.
        if let Some(l) = narrow_line(a) {
            lines.push(l);
        }
        lines.push(format!("  not established: {}", not_established(q)));
        if let Some(l) = reanalysis_line(a, detail, hcx) {
            lines.push(l);
        }
    }
    let shown_max = if detail { usize::MAX } else { 3 };
    let witness_line = |w: &Witness| -> String {
        let tier = crate::engine::vocab::tier(w.tier);
        let hops = plural(w.hops as usize, "hop", "hops");
        match (w.entry, &w.words) {
            (Some(k), Some(words)) => {
                let (kind, ctx) = crate::engine::vocab::entry_key(k);
                // TLS-55: the entry's own word, not its context key's.
                let kind = w.entry_word.unwrap_or(kind);
                let ctx = ctx.map(|c| format!(" [context: {c}]")).unwrap_or_default();
                format!("    [{tier}] {kind}{ctx}: {words} ({hops})")
            }
            // r3 H4: a pending write inside a call names its own words (the
            // write's site, the call it is inside, both call locations).
            (None, Some(words)) => format!("    [{tier}] {}: {words} ({hops})", w.kind),
            _ => {
                let place = match (&w.file, w.line) {
                    (Some(f), Some(l)) => format!(" at {f}:{l}"),
                    _ => String::new(),
                };
                let dep = if w.caller_dependent {
                    " (only when the caller passes a physical record)"
                } else {
                    ""
                };
                format!("    [{tier}] {}: {}{place}{dep} ({hops})", w.kind, w.detail)
            }
        }
    };
    // ENG-382: a candidate after unknown code says so, and every witness's guards print as
    // conditions not evaluated (design §6).
    let witness_lines = |w: &Witness, lines: &mut Vec<String>| {
        let mut l = witness_line(w);
        if w.after_unknown_code {
            l.push_str(&format!(" — {} may have ended the transaction", may_end(a)));
        }
        lines.push(l);
        lines.push(format!("      path: {}", path_text(&w.path)));
        if !w.guards.is_empty() {
            let conds: Vec<String> = w
                .guards
                .iter()
                .map(|(f, g)| format!("{} {}: not evaluated ({f}:{})", g.kind, g.text, g.line + 1))
                .collect();
            lines.push(format!("      condition: {}", conds.join("; ")));
        }
    };
    // §3.1: established witnesses first (or `none`), then the candidates,
    // each labelled; every witness line starts with its tier.
    let witnesses_start = lines.len();
    if a.witness_count > 0 {
        let firm: Vec<&Witness> = a
            .witnesses
            .iter()
            .filter(|w| w.tier != Tier::OnlyOpen && !w.after_unknown_code)
            .collect();
        let open: Vec<&Witness> = a
            .witnesses
            .iter()
            .filter(|w| w.tier == Tier::OnlyOpen || w.after_unknown_code)
            .collect();
        if established == 0 {
            lines.push("  established witnesses: none".into());
        } else {
            let by = entry_words_line(a, false);
            lines.push(format!(
                "  established witnesses: {} (nearest first){}",
                established,
                if by.is_empty() || q != CallersQuestion::NonInteractive {
                    String::new()
                } else {
                    format!("; by context (contexts may overlap): {by}")
                }
            ));
            let shown = firm.len().min(shown_max);
            for w in &firm[..shown] {
                witness_lines(w, &mut lines);
            }
            if established > shown {
                lines.push(format!(
                    "    … {} more established ({})",
                    established - shown,
                    more_words(firm.len() - shown, established - firm.len(), hcx.detail())
                ));
            }
        }
        if candidates > 0 {
            let by = entry_words_line(a, true);
            let label = match a.uncertain_witness_count {
                0 => format!("candidates over {}", passed(a).0),
                u if u == candidates => {
                    format!(
                        "candidates after {} (it may have ended the transaction)",
                        may_end(a)
                    )
                }
                u => format!(
                    "candidates ({} over {}, {u} after {})",
                    candidates - u,
                    passed(a).0,
                    may_end(a)
                ),
            };
            lines.push(format!(
                "  {label}: {candidates}{}",
                if by.is_empty() || q != CallersQuestion::NonInteractive {
                    String::new()
                } else {
                    format!("; by context (contexts may overlap): {by}")
                }
            ));
            // Round-2 G33: one candidate by default (the counts by context
            // are on the line above); `detail` lists every kept one.
            let shown = open.len().min(if detail { usize::MAX } else { 1 });
            for w in &open[..shown] {
                witness_lines(w, &mut lines);
            }
            if candidates > shown {
                // Round-3 c02: say what `detail` adds, the kept candidates
                // (at most OPEN_WITNESSES), and what no option lists.
                lines.push(format!(
                    "    … {} more candidates ({})",
                    candidates - shown,
                    more_words(open.len() - shown, candidates - open.len(), hcx.detail())
                ));
            }
        }
    }
    // §7.5 (F45): a run of hops several witnesses share prints once, under
    // a stable segment id, listed after the witnesses.
    // Round-2 G33: then the repeated object and file elided on consecutive
    // hops.
    let witnesses = lines.split_off(witnesses_start);
    lines.extend(crate::engine::path_segments::elide(
        crate::engine::path_segments::segment(witnesses),
    ));
    // The entries reached: for non-interactive they are the witnesses'
    // entries (printed on the witness lines above); for the other two they
    // are not the witnesses (traps, pending writes) and print here.
    if (q != CallersQuestion::NonInteractive || a.witness_count == 0) && !a.entry_words.is_empty() {
        let label = match q {
            CallersQuestion::PendingWrites => "entries reached with a write pending",
            CallersQuestion::InterceptErrors => "uncaught at (entries reached with no trap)",
            CallersQuestion::NonInteractive => "non-interactive entries",
        };
        // §8.2 (F53): the unit, and how the kinds relate.
        let unit = if q == CallersQuestion::NonInteractive {
            " (distinct entries per context; contexts may overlap, not summed)"
        } else {
            " (distinct entries; an entry is counted once, in its own kind)"
        };
        for (over_hub, tag) in [(false, ""), (true, " [via-hub]")] {
            let by = entry_words_line(a, over_hub);
            if !by.is_empty() {
                lines.push(format!("  {label}{tag}: {by}{unit}"));
            }
        }
    }
    if detail
        && q == CallersQuestion::InterceptErrors
        && let Some((tier, hops, path)) = &a.uncaught_route
    {
        lines.push(format!(
            "  one uncaught route [{}] ({}): {}",
            crate::engine::vocab::tier(*tier),
            plural(*hops as usize, "hop", "hops"),
            path_text(path)
        ));
    }
    if !a.stopped.is_empty() {
        lines.push(format!(
            "  stopped: {}",
            a.stopped
                .iter()
                .map(|(k, n)| format!("{} at {}", plural(*n, "path", "paths"), stop_words(k)))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    match q {
        CallersQuestion::PendingWrites => {
            if a.commit_behavior.is_empty() {
                lines.push("  commit behavior: none on the paths".into());
            } else {
                for c in &a.commit_behavior {
                    lines.push(format!("  commit behavior: {c}"));
                }
            }
            if !a.try_function_callers.is_empty() {
                lines.push(format!(
                    "  TryFunction callers: {} ({}) — a COMMIT under a try function is not \
                     modelled",
                    a.try_function_callers.len(),
                    a.try_function_callers.join(", ")
                ));
            }
        }
        CallersQuestion::InterceptErrors => {
            for n in &a.not_intercepted {
                lines.push(format!("  not intercepted: {n}"));
            }
        }
        CallersQuestion::NonInteractive => {
            if a.test_entries > 0 {
                lines.push(format!(
                    "  test entries: {} (UI needs a handler in each; not counted as witnesses)",
                    a.test_entries
                ));
            }
        }
    }
    if !a.blocked_by.is_empty() {
        lines.push(blocked_by_line(a, &kinds, detail, hcx));
        if detail {
            let mut by: BTreeMap<&str, usize> = BTreeMap::new();
            for b in &a.blocked_by {
                let n = by.entry(b.kind).or_default();
                *n += 1;
                if *n > BLOCKER_SAMPLES {
                    continue;
                }
                lines.push(format!(
                    "    [{}] {}{}",
                    crate::engine::vocab::blocker(b.kind),
                    b.detail,
                    blocker_place(b)
                ));
            }
        }
    }
    // §7.5 (F83): the traversal statistic (states over nodes) is in the
    // JSON (`states`, `nodes`), not in the human text.
    for c in &a.commit_assumptions {
        lines.push(format!(
            "  assumptions: no CommitBehavior::Ignore comes through {}",
            c.kind.names().1
        ));
    }
    lines.push(format!(
        "  assumptions: {}",
        if a.assume_no_dependents {
            "assumeNoDependents (no app outside the program calls it)"
        } else if !a.commit_assumptions.is_empty() {
            "apps that depend on this app are not loaded (their other calls block a no)"
        } else {
            "none (apps that depend on this app are not loaded; their calls block a no)"
        }
    ));
    lines.join("\n") + "\n"
}

#[path = "committing_calls.rs"]
mod committing_calls;
#[path = "callers_gui_checks.rs"]
mod gui_checks;
mod isolated_event;
#[path = "callers_may_edges.rs"]
mod may_edges;
use may_edges::{MAY_RUN, UNNAMED};

#[cfg(test)]
#[path = "callers_context_tests.rs"]
mod tests;
