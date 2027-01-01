//! cli-b/b2 — PROVE ENGINE + CLI pipeline.
//!
//! Ports:
//!   - `src/prove/prove-questions.ts`   → ProveQuestion / parse_question / question_ids
//!   - `src/prove/prove-engine.ts`       → prove (tristate logic, blockers, obligations)
//!   - `src/contracts/prove.ts`          → project_prove_document (envelope kind "prove" 1.2.0)
//!   - `src/cli/prove.ts`                → format_prove_human / run_prove_pipeline
//!
//! ## Tristate semantics
//!
//! MAY-questions (may-commit, writes-table, publishes-event, reaches-ui, throws-error):
//!   yes     = ≥1 matching effect (blockers irrelevant for yes).
//!   (`reaches-ui` is interactive UI only: Message, Confirm, StrMenu, a page or
//!   report run, Hyperlink. An `Error` is `throws-error`'s, never UI's.)
//!   no      = zero matches AND ALL obligations clear.
//!   unknown = zero matches + ≥1 obligation failure.
//!
//! MUST-question (commits-on-success-path):
//!   yes     = ≥1 COMMIT with conditionality "unconditional-on-success" AND obligations clear.
//!   no      = zero COMMIT effects of ANY conditionality AND obligations clear.
//!   unknown = everything else (conditional COMMIT → non-unconditional-effect-exists blocker).
//!
//! ## Blocker sort
//!   Deterministic: (kind, anchor file, anchor line, detail) ascending NUL-delimited.

use crate::engine::batch::job::{
    Doc, Job, JobFailure, PlanPart, ResolveCx, SideDoc, SideIx, ViewCx, ViewDemand, ViewFailure,
    ViewNeeds, WorkspaceRead,
};
use crate::engine::batch::output::JobOutput;
use crate::engine::gate::format_json::serialize_document_value;
use crate::engine::l4::capability_cone::BINDING_UNDECIDED;
#[cfg(doc)]
use crate::engine::l4::effect_query_cli::RECEIVER_TEMP_STATE;
use crate::engine::l4::effect_query_cli::{OwnerIndex, owner_qualified};
use crate::engine::l5::conditionality::UNCONDITIONAL;
use crate::engine::l5::digest_cli::{
    ChangedInput, DbTempStates, DigestEffectFull, DigestEntryFull, FullAnchor, finish_default_run,
    primary_guid_of, resolve_changed_roots, run_digest_query_full_from_entries,
};
use crate::engine::l5::global_writes::{self, NotFollowed, StoredWrite};
use crate::engine::l5::unresolved_cone::UnresolvedConeItem;
use crate::engine::line_base::{shown, shown_opt};
use crate::engine::session::{Cell, prove_plan};
use crate::program::model::calls::CallTarget;
use al_syntax::IdentifierFoldExt;
use std::collections::{BTreeMap, HashMap, HashSet};

// ---------------------------------------------------------------------------
// ProveQuestion
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProveQuestion {
    MayCommit,
    CommitsOnSuccessPath,
    WritesTable { table: String },
    PublishesEvent { event: String },
    ReachesUi,
    ThrowsError,
}

impl ProveQuestion {
    /// `writes-table:T` for each of `tables` (explain's and digest's `--writes-table`).
    pub(crate) fn of_tables(tables: &[String]) -> Vec<ProveQuestion> {
        let ask = |t: &String| ProveQuestion::WritesTable { table: t.clone() };
        tables.iter().map(ask).collect()
    }
}

/// Parse a question text string into a ProveQuestion. Returns None for invalid input.
pub fn parse_question(text: &str) -> Option<ProveQuestion> {
    match text {
        // ENG-165: `commit-between` is evaluated over may-commit's effects
        // (its `no` implies commit-between's), then answered by its slice
        // ([`crate::engine::l5::commit_between`]).
        "may-commit" | COMMIT_BETWEEN => Some(ProveQuestion::MayCommit),
        "commits-on-success-path" => Some(ProveQuestion::CommitsOnSuccessPath),
        "reaches-ui" => Some(ProveQuestion::ReachesUi),
        "throws-error" => Some(ProveQuestion::ThrowsError),
        _ => {
            if let Some(rest) = text.strip_prefix("writes-table:") {
                if rest.is_empty() {
                    None
                } else {
                    Some(ProveQuestion::WritesTable {
                        table: rest.to_string(),
                    })
                }
            } else if let Some(rest) = text.strip_prefix("publishes-event:") {
                if rest.is_empty() {
                    None
                } else {
                    Some(ProveQuestion::PublishesEvent {
                        event: rest.to_string(),
                    })
                }
            } else {
                None
            }
        }
    }
}

/// ENG-165: the ordered question `commit-between --after A --before B`.
pub const COMMIT_BETWEEN: &str = "commit-between";

/// Return all valid question id strings (for error messages).
pub fn question_ids() -> &'static [&'static str] {
    &[
        "may-commit",
        "commit-between (with --after <file:line[:col]> --before <file:line[:col]>)",
        "commits-on-success-path",
        "writes-table:<table>",
        "publishes-event:<event>",
        "reaches-ui",
        "throws-error",
        "callers-have-pending-writes",
        "callers-intercept-errors",
        "callers-may-run-noninteractive",
    ]
}

/// Whether `text` is a valid prove question: an existing-effects one
/// ([`parse_question`]) or a callers' context one
/// ([`crate::engine::l5::callers_context::CallersQuestion`]).
#[must_use]
pub fn is_question(text: &str) -> bool {
    parse_question(text).is_some()
        || crate::engine::l5::callers_context::CallersQuestion::parse(text).is_some()
}

// ---------------------------------------------------------------------------
// ProveResult types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProveAnswer {
    Yes,
    No,
    Unknown,
}

impl ProveAnswer {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProveAnswer::Yes => "yes",
            ProveAnswer::No => "no",
            ProveAnswer::Unknown => "unknown",
        }
    }
}

/// Anchor for a blocker. `source_kind` is "source" for callsite-derived blockers, but
/// can be "source" OR "symbol" for the non-unconditional-effect-exists blocker (it
/// carries the effect's evidence anchor verbatim — kept whenever sourceKind !=
/// "unavailable", mirroring TS prove-engine.ts:386).
#[derive(Debug, Clone)]
pub struct BlockerAnchor {
    pub source_kind: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProveBlocker {
    pub kind: &'static str,
    pub detail: String,
    pub anchor: Option<BlockerAnchor>,
}

#[derive(Debug, Clone)]
pub struct ProveObligations {
    pub unresolved_callsites: usize,
    pub open_world_rows: usize,
    pub analysis_gaps: usize,
    pub coverage_complete: bool,
    pub cone_truncated: bool,
    /// The world the obligations were counted in, the open-world interface
    /// rows it waived because the cone already follows every loaded
    /// implementation ([`world_waives`]), and whether coverage counted as
    /// complete only by that assumption. 0/false in the strict world.
    pub world: World,
    pub waived_rows: usize,
    pub coverage_closed_by_assumption: bool,
    /// The coverage is partial only through interface open world (its one
    /// reason): a closed world would close it too (output validation V2,
    /// the `re-analysis under an assumption:` line names it among what
    /// `closedWorld` removes).
    pub coverage_open_world_only: bool,
    /// Round-4 literal routes: the cone's unresolved sites no route from the
    /// root can reach under its literal arguments (they block nothing and
    /// are left out of the counts above). When every coverage reason is a
    /// kind of such a site and none of the cone's sites is left, the
    /// coverage counts as complete.
    pub literal_dead_sites: usize,
    /// r4 final (m02, c15): the cone's unresolved interface calls whose
    /// implementation every route's literal arguments fix (an enum value's
    /// own implementation, which no extension can change): they run, but
    /// only into code the cone already follows, so they block nothing and
    /// are left out of the counts above. They close coverage as
    /// `literal_dead_sites` do.
    pub literal_narrowed_sites: usize,
    /// The answer holds only in `world`: the strict world answers differently
    /// ([`prove_with_callers`]). The [`World::label`] label.
    pub answer_relies_on_world: bool,
    /// The answer is a `no` whose cone raises an event an app outside the
    /// program may subscribe to ([`events_raised`]): it holds
    /// only if no subscriber beyond the loaded ones exists. The
    /// `loaded-subscribers` label, when no stronger world's label applies.
    pub relies_on_loaded_subscribers: bool,
    /// r3 E2: the evidence (or the answer) differs from the strict world's
    /// because rows were ruled out only by these publishers' loaded
    /// subscribers keeping a value (`literal_reach`'s flow): the answer
    /// states them. Empty otherwise.
    pub(crate) flow_assumed: Vec<crate::engine::l5::literal_reach::AssumptionRecord>,
    /// r3 §7 R1: what a `no` resting on [`Self::relies_on_loaded_subscribers`]
    /// raises that a subscriber could hear, for its words.
    pub(crate) events_raised: Option<EventsRaised>,
    /// r3 §7 R1: the universe whose subscribers the answer considered
    /// (`literal_reach::universe_words`); empty when not set.
    pub(crate) universe: String,
    /// B4/L16: the commits no route runs as a commit (a `[CommitBehavior]`
    /// ignores them or makes them an error), which a commit answer names
    /// with why. From the entry.
    pub(crate) suppressed_commits: Vec<crate::engine::l5::digest::SuppressedCommit>,
    /// ENG-762: the places only a configured dispatch reaches, of every effect. From the entry;
    /// an answer states the question's ([`places_asked`]).
    pub(crate) arm_places: crate::engine::l5::arm_places::ArmPlaces,
    /// ENG-345: what a `no` to `throws-error` did not check ([`not_checked`]). From the entry.
    pub(crate) not_checked: crate::engine::l5::not_checked::NotCheckedCalls,
    /// B7 review: a `no` or `unknown` that left out an error caught by a
    /// trap, where a checked `Codeunit.Run` with no write pending within the
    /// root may be the trap: it holds only if the root's own callers have
    /// no write pending when they call it (a checked run inside a write
    /// transaction is itself a run-time error). Stated as an assumption.
    pub(crate) trap_assumes_clean_entry: bool,
    /// B7 review round 2: as `trap_assumes_clean_entry`, where the clean run
    /// may be clean only because a `Commit()` before it ends the write: it
    /// also holds only if the callers do not call the root under
    /// `[CommitBehavior(Ignore)]` or `(Error)`.
    pub(crate) trap_assumes_normal_commit: bool,
    /// ENG-1134: who may collect an error left out as caught.
    pub(crate) collected_above: Option<crate::engine::l5::traps::CollectedAbove>,
    /// ENG-10: the root is a `[TryFunction]` that may run a refused write
    /// (`traps::try_root_assumption`). From the entry.
    pub(crate) try_root_refusal: bool,
    /// ENG-201: the global triggers a `no` did not follow ([`note_global_triggers`]).
    pub(crate) global_triggers: Option<NotFollowed>,
}

/// r3 §7 R1: the events a cone raises that an unloaded subscriber could
/// hear ([`events_raised`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct EventsRaised {
    /// It writes or validates a record (the platform table events).
    pub table_events: bool,
    /// Live explicit event publications.
    pub publications: usize,
    /// Live page opens (the platform page events), and window-opening calls whose kind is not known.
    pub pages: usize,
    /// ENG-876: live report runs.
    pub reports: usize,
    /// Those of them that show, or may show, a request page.
    pub request_pages: usize,
    /// ENG-06: a record operation that may hold any table, kept closed because
    /// no loaded table could run anything there
    /// (`UnresolvedCone::any_table_loaded_only`): its triggers too are the
    /// loaded tables' only (owner answer q-20261111T044238-cead8f76).
    pub any_table_ops: bool,
}

impl EventsRaised {
    /// `table events of its record operations, 2 event publications, 1
    /// page opened (what a user then does on it is not followed)`: a page run
    /// reaches what opening the page runs, not its actions, validations and
    /// record changes, nor the subscribers of their events (ENG-837).
    fn words(&self) -> String {
        use crate::engine::l5::routine_rollup::plural;
        let mut parts = Vec::new();
        if self.table_events {
            parts.push("the table events of its record operations".to_string());
        }
        if self.any_table_ops {
            parts.push(
                "the triggers of a record operation on a table not known, of the loaded tables \
                 only"
                    .to_string(),
            );
        }
        if self.publications > 0 {
            parts.push(plural(
                self.publications,
                "event publication",
                "event publications",
            ));
        }
        if self.pages > 0 {
            parts.push(format!(
                "{} opened (what a user then does on {} is not followed)",
                plural(self.pages, "page", "pages"),
                if self.pages == 1 { "it" } else { "them" }
            ));
        }
        if self.reports > 0 {
            let runs = plural(self.reports, "report run", "report runs");
            parts.push(if self.request_pages > 0 {
                format!("{runs} (what a user then does on a request page is not followed)")
            } else {
                runs
            });
        }
        parts.join(", ")
    }
}

impl ProveObligations {
    /// The answer's `assumptions` label: the weakest world it holds in, one
    /// tier (a closed-world answer assumes loaded subscribers too).
    #[must_use]
    pub fn assumption(&self) -> Option<&'static str> {
        if self.answer_relies_on_world {
            self.world.label()
        } else if self.relies_on_loaded_subscribers {
            World::LoadedSubscribers.label()
        } else {
            None
        }
    }

    /// The JSON `assumptions` of the answer: [`Self::assumption`], and
    /// [`PAGE_USER_ACTIONS`] exactly where the text says it
    /// ([`EventsRaised::words`]). Empty when it assumes nothing.
    fn assumption_labels(&self) -> Vec<&'static str> {
        let page = self.relies_on_loaded_subscribers
            && self
                .events_raised
                .is_some_and(|e| e.pages + e.request_pages > 0);
        let global = self.except_global_triggers();
        self.assumption()
            .into_iter()
            .chain(page.then_some(PAGE_USER_ACTIONS))
            .chain(global.map(|_| NotFollowed::LABEL))
            .collect()
    }

    /// The global triggers a `no` leaves out; `None` for the `unknown` one of them certainly makes.
    fn except_global_triggers(&self) -> Option<&NotFollowed> {
        self.global_triggers.as_ref().filter(|g| !g.certain)
    }
}

/// The answer follows what opening a page runs, not what a user then does on it.
const PAGE_USER_ACTIONS: &str = "page-user-actions-not-followed";

/// Effects that raise an event any app may subscribe to: an explicit event
/// publication, and opening a page (the platform page events). Table events
/// are read off the cone's record operations
/// (`UnresolvedCone::fires_table_events`): a `Validate` is no effect.
const SUBSCRIBABLE_EFFECTS: &[&str] = &["EVENT_PUBLISH", "UI_WINDOW_OPEN"];

/// Q6: the cone follows the LOADED subscribers of every event it raises (a
/// table event through its record operation's table-event edges since F1,
/// spec `2026-11-06-db-event-subscribers.md`; before that it did not, and a
/// `no` here could hide a loaded subscriber's write), so
/// an event is closed over them, unlike an interface, which is open. A `yes`
/// stands on its witness whatever else subscribes; a `no` (MAY: no matching
/// effect; MUST: not on every success path) could be overturned by a
/// subscriber in an app that is not loaded, as soon as the cone raises an
/// event: a table write or `Validate` (the platform table events, raised for
/// temporary records and with `RunTrigger = false` too), an explicit
/// publisher, or a page opened. Over-approximates: an internal publisher only
/// the declaring app's friends can subscribe to counts as well.
///
/// r3 §7 R1: what such a `no` rests on (the events raised, for its words);
/// `None` when the answer does not rest on the loaded subscribers.
fn events_raised(
    result: &ProveResult,
    entry: &DigestEntryFull,
    cone: ConeEvents,
) -> Option<EventsRaised> {
    use crate::engine::l5::ui_call::{RequestPage, WindowCall};
    let live = |ty: &'static str| {
        entry
            .effects
            .iter()
            .filter(move |e| !e.literal_unreachable && e.effect_type == ty)
    };
    // ENG-876: a `StrMenu` opens no page: it raises no event.
    let windows = |report: bool| {
        live("UI_WINDOW_OPEN")
            .filter(|e| e.window != Some(WindowCall::StrMenu))
            .filter(|e| matches!(e.window, Some(WindowCall::Report(_))) == report)
            .count()
    };
    debug_assert_eq!(SUBSCRIBABLE_EFFECTS, ["EVENT_PUBLISH", "UI_WINDOW_OPEN"]);
    let raised = EventsRaised {
        table_events: cone.fires_table_events,
        publications: live("EVENT_PUBLISH").count(),
        pages: windows(false),
        reports: windows(true),
        request_pages: live("UI_WINDOW_OPEN")
            .filter(|e| matches!(e.window, Some(WindowCall::Report(p)) if p != RequestPage::Off))
            .count(),
        any_table_ops: cone.any_table_loaded_only,
    };
    (result.answer == ProveAnswer::No
        && (raised.table_events
            || raised.any_table_ops
            || raised.publications + raised.pages + raised.reports > 0))
        .then_some(raised)
}

/// What a root's cone raises that code outside the loaded apps could run on
/// (`UnresolvedCone::fires_table_events`, `UnresolvedCone::any_table_loaded_only`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ConeEvents {
    pub fires_table_events: bool,
    pub any_table_loaded_only: bool,
}

impl ConeEvents {
    /// The facts of a cone counted on prove's plan.
    pub(crate) fn of(c: &crate::engine::l5::digest_cli::UnresolvedCone) -> Self {
        ConeEvents {
            fires_table_events: c
                .fires_table_events
                .expect("prove's plan reads the cone's table events"),
            any_table_loaded_only: c
                .any_table_loaded_only
                .expect("prove's plan reads the cone's any-table operations"),
        }
    }
}

/// Sets `r`'s [`ProveObligations::relies_on_loaded_subscribers`] and what it
/// rests on.
fn note_loaded_subscribers(r: &mut ProveResult, entry: &DigestEntryFull, cone: ConeEvents) {
    let raised = events_raised(r, entry, cone);
    r.obligations.relies_on_loaded_subscribers = raised.is_some();
    r.obligations.events_raised = raised;
}

/// ENG-1201: the blocker that names the program's extensions whose base can't be told, for an `unknown`
/// that `said` doesn't name them in: what is not known there may be such an extension's trigger or
/// procedure, and most reasons don't say so.
pub(super) fn shared_bases_blocker(
    calls: &crate::program::model::calls::ResolvedCalls,
    said: &[ProveBlocker],
) -> Option<ProveBlocker> {
    let names = calls.shared_bases_text(None)?;
    if said.iter().any(|b| b.detail.contains(&names)) {
        return None;
    }
    Some(ProveBlocker {
        kind: crate::program::model::workspace::NamesVary::BaseName.kind(),
        detail: format!(
            "what is not known here may be the code of an extension whose base's name doesn't say \
             which object it is: {names}"
        ),
        anchor: None,
    })
}

/// [`shared_bases_blocker`] added to an `unknown`.
fn note_shared_bases(r: &mut ProveResult, model: &crate::program::model::workspace::Model) {
    if r.answer != ProveAnswer::Unknown {
        return;
    }
    let mut blockers = r.blocked_by.take().unwrap_or_default();
    blockers.extend(shared_bases_blocker(&model.calls, &blockers));
    r.blocked_by = Some(sort_blockers(blockers));
}

/// ENG-201: says of a final `no` which global triggers of `writes` it did not follow. A `yes` stands
/// on its witness, and an `unknown` claims nothing. Where one of them certainly runs, the `no` of `root`
/// is an `unknown`. `between`: for `commit-between`, those of `writes` between its two places
/// ([`writes_between`]), of which alone "certainly runs" is said. The others leave the exception too: a
/// subscriber may commit and run A or B itself, whatever path the write is on.
fn note_global_triggers(
    r: &mut ProveResult,
    model: &crate::program::model::workspace::Model,
    root: &str,
    writes: &[StoredWrite],
    between: Option<&[StoredWrite]>,
    records: &crate::engine::l5::pending_writes::SettledParams<'_>,
) {
    if r.answer != ProveAnswer::No {
        r.obligations.global_triggers = None;
        return;
    }
    // ENG-1104: a record that is temporary whoever calls `root` runs no trigger.
    let is_stored = |w: &&StoredWrite| w.param.is_none_or(|i| !records.temporary(root, i));
    let stored =
        |w: &[StoredWrite]| -> Vec<StoredWrite> { w.iter().filter(is_stored).copied().collect() };
    let mut global = NotFollowed::of(model, &stored(writes));
    if let Some(g) = &mut global {
        g.anywhere = between.is_some();
        let blockers = global_writes::blockers(model, root, &stored(between.unwrap_or(writes)), g);
        if !blockers.is_empty() {
            g.certain = true;
            r.replace(ProveAnswer::Unknown, Some(sort_blockers(blockers)));
        }
    }
    r.obligations.global_triggers = global;
}

/// Those of `writes` whose global trigger runs after A returns and before B in the code we read, in one
/// of `walks` at least.
pub(super) fn writes_between(
    model: &crate::program::model::workspace::Model,
    writes: &[StoredWrite],
    walks: &[&crate::engine::l5::commit_between::BetweenOut],
) -> Vec<StoredWrite> {
    let between = |w: &&StoredWrite| {
        let (routine, op) = w.at(model);
        walks.iter().filter(|b| b.b_follows).any(|b| {
            b.region_sites.contains(&op.id)
                || b.region_whole.contains(&routine.stable_routine_id)
                || b.a_route.contains(&op.id)
                || b.b_ids.contains(&op.id)
        })
    };
    writes.iter().filter(between).copied().collect()
}

/// What a prove run assumes about code outside the loaded program, weakest
/// first: strict < loaded-subscribers < closed-world. Each world waives the
/// open-world rows of the one before it and more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum World {
    /// Nothing: an interface site may reach an implementer not loaded, an
    /// event a subscriber not loaded.
    Strict,
    /// The default (Q6, G29): no subscriber exists beyond the loaded ones. The
    /// cone already follows only loaded subscribers. A publisher-scoped
    /// interface site (`Telemetry Logger`) falls under it too: a logger exists
    /// only through an `OnRegisterTelemetryLogger` subscriber that registers
    /// it, so an unloaded app's logger is an unloaded subscriber.
    LoadedSubscribers,
    /// `--closed-world` (G24): no interface implementer exists beyond the
    /// loaded ones either.
    Closed,
}

impl World {
    /// The `assumptions` label of an answer that holds only in this world.
    #[must_use]
    pub fn label(self) -> Option<&'static str> {
        match self {
            World::Strict => None,
            World::LoadedSubscribers => Some("loaded-subscribers"),
            World::Closed => Some("closed-world"),
        }
    }

    /// The world a prove run's flags ask for.
    #[must_use]
    pub fn of_flags(closed_world: bool) -> World {
        if closed_world {
            World::Closed
        } else {
            World::LoadedSubscribers
        }
    }
}

/// G24/G29: in a world beyond the strict one, an open-world interface site
/// whose every implementer is in the model is no obligation when the world
/// assumes no other implementer exists: the cone follows each loaded
/// implementation. The closed world assumes it of every site, the
/// loaded-subscribers world of a publisher-scoped site only. A site with an
/// implementer outside the model (a body not loaded, an enum value mapped to a
/// codeunit that is not loaded, an implementer no route reached) is still
/// open, in every world.
fn world_waives(item: &UnresolvedConeItem, world: World) -> bool {
    let assumed = match world {
        World::Strict => false,
        World::LoadedSubscribers => item.publisher_scoped,
        World::Closed => true,
    };
    assumed && item.open_world == Some(true) && item.closed_world_followable
}

/// The coverage reason an open-world interface site gives the routine.
const INTERFACE_OPEN_WORLD: &str = "interface-open-world";

#[derive(Debug, Clone)]
pub struct ProveResult {
    pub answer: ProveAnswer,
    /// Indices into the effect slice for matching effects.
    pub evidence: Option<Vec<usize>>,
    pub blocked_by: Option<Vec<ProveBlocker>>,
    pub obligations: ProveObligations,
}

impl ProveResult {
    /// Another answer in place of this one, with nothing of what this one was shown by or assumed. What
    /// a checked call assumes (`trap_...`) stays: it is said of an `unknown` too.
    fn replace(&mut self, answer: ProveAnswer, blocked_by: Option<Vec<ProveBlocker>>) {
        self.answer = answer;
        self.evidence = None;
        self.blocked_by = blocked_by;
        let o = &mut self.obligations;
        o.answer_relies_on_world = false;
        o.flow_assumed.clear();
        o.relies_on_loaded_subscribers = false;
        o.events_raised = None;
    }
}

// ---------------------------------------------------------------------------
// Internal: Obligation computation
// (the gaps-in-cone count is `digest_cli::count_gaps_in_cone`, #160 step 9)
// ---------------------------------------------------------------------------

fn compute_obligations(
    entry: &DigestEntryFull,
    gaps_in_cone_count: usize,
    world: World,
) -> ProveObligations {
    let mut unresolved_callsites = 0usize;
    let mut open_world_rows = 0usize;
    let mut waived_rows = 0usize;

    for item in &entry.unresolved {
        if world_waives(item, world) {
            waived_rows += 1;
        } else if item.open_world == Some(true) {
            open_world_rows += 1;
        } else {
            // Both "polymorphic" (without openWorld) and non-polymorphic non-openWorld
            // count as unresolved-callsite (mirrors TS prove-engine.ts lines 127-136).
            unresolved_callsites += 1;
        }
    }

    // Coverage that is partial ONLY through interface open world is complete
    // in a world that waived every open-world site (at least one: a reason
    // with no site here to waive stays partial).
    let complete = entry.coverage_status == "complete";
    let coverage_closed_by_assumption = !complete
        && world != World::Strict
        && waived_rows > 0
        && open_world_rows == 0
        && entry.coverage_status == "partial"
        && !entry.coverage_reasons.is_empty()
        && entry
            .coverage_reasons
            .iter()
            .all(|r| r == INTERFACE_OPEN_WORLD);

    // Round-4 literal routes: coverage partial only through call sites the
    // literal arguments rule out (every reason a call-site kind, no site of
    // the cone left, the cone not cut) is complete for this root.
    let coverage_closed_by_literals = !complete
        && entry.unresolved_literal_dead + entry.unresolved_literal_narrowed > 0
        && entry.unresolved.is_empty()
        && !entry.unresolved_traversal.truncated
        && entry.coverage_status == "partial"
        && !entry.coverage_reasons.is_empty()
        && entry
            .coverage_reasons
            .iter()
            .all(|r| blocker_kind_of_coverage_reason(r).is_some());

    ProveObligations {
        unresolved_callsites,
        open_world_rows,
        analysis_gaps: gaps_in_cone_count,
        coverage_complete: complete || coverage_closed_by_assumption || coverage_closed_by_literals,
        literal_dead_sites: entry.unresolved_literal_dead,
        literal_narrowed_sites: entry.unresolved_literal_narrowed,
        cone_truncated: entry.unresolved_traversal.truncated,
        world,
        waived_rows,
        coverage_closed_by_assumption,
        coverage_open_world_only: !complete
            && entry.coverage_status == "partial"
            && !entry.coverage_reasons.is_empty()
            && entry
                .coverage_reasons
                .iter()
                .all(|r| r == INTERFACE_OPEN_WORLD),
        answer_relies_on_world: false,
        relies_on_loaded_subscribers: false,
        flow_assumed: Vec::new(),
        events_raised: None,
        universe: String::new(),
        suppressed_commits: entry.suppressed_commits.clone(),
        arm_places: entry.arm_places.clone(),
        not_checked: entry.not_checked.clone(),
        trap_assumes_clean_entry: false,
        trap_assumes_normal_commit: false,
        collected_above: None,
        try_root_refusal: entry.try_root_refusal,
        global_triggers: None,
    }
}

/// W2-8 (2h, design §4.7 P4): where the obligations point. The unresolved
/// call sites the answer's world still counts (not waived), split by where
/// the call site is and by kind, and the most frequent callees.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObligationPointers {
    /// In workspace code: calls not resolved (dynamic targets and the like).
    pub workspace_unresolved: usize,
    /// In workspace code: interface calls counted open world.
    pub workspace_open_world: usize,
    /// The three most frequent callees, `(display, count)`.
    pub top_callees: Vec<(String, usize)>,
    /// Round-2 G31: the three most frequent callees by kind, for the human
    /// lines: calls not resolved, and interface calls counted open world
    /// (`interface dispatch (open world)`, never "not resolved").
    pub top_not_resolved: Vec<(String, usize)>,
    pub top_open_world: Vec<(String, usize)>,
}

impl ObligationPointers {
    /// Over `entry`'s unresolved cone, in `world`.
    #[must_use]
    pub fn of(entry: &DigestEntryFull, world: World) -> ObligationPointers {
        let mut p = ObligationPointers::default();
        let mut callees: BTreeMap<&str, usize> = BTreeMap::new();
        let mut not_resolved: BTreeMap<&str, usize> = BTreeMap::new();
        let mut open_world: BTreeMap<&str, usize> = BTreeMap::new();
        for item in entry.unresolved.iter().filter(|i| !world_waives(i, world)) {
            if item
                .callsite_file
                .as_deref()
                .is_some_and(|f| f.starts_with("ws:"))
            {
                if item.open_world == Some(true) {
                    p.workspace_open_world += 1;
                } else {
                    p.workspace_unresolved += 1;
                }
            }
            *callees.entry(item.callee_display.as_str()).or_default() += 1;
            let by_kind = if item.open_world == Some(true) {
                &mut open_world
            } else {
                &mut not_resolved
            };
            *by_kind.entry(item.callee_display.as_str()).or_default() += 1;
        }
        let top = |m: BTreeMap<&str, usize>| {
            let mut top: Vec<(String, usize)> =
                m.into_iter().map(|(c, n)| (c.to_string(), n)).collect();
            top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            top.truncate(3);
            top
        };
        p.top_callees = top(callees);
        p.top_not_resolved = top(not_resolved);
        p.top_open_world = top(open_world);
        p
    }

    fn to_value(&self) -> serde_json::Value {
        serde_json::json!({
            "unresolvedInWorkspace": {
                "notResolved": self.workspace_unresolved,
                "openWorld": self.workspace_open_world,
            },
            "topUnresolvedCallees": self.top_callees.iter()
                .map(|(c, n)| serde_json::json!({"callee": c, "count": n}))
                .collect::<Vec<_>>(),
        })
    }
}

fn obligations_clear(oblg: &ProveObligations, witness_truncated: bool) -> bool {
    oblg.unresolved_callsites == 0
        && oblg.open_world_rows == 0
        && oblg.analysis_gaps == 0
        && oblg.coverage_complete
        && !oblg.cone_truncated
        && !witness_truncated
}

/// ENG-1126: the called procedures an undecided page save waits for, by name.
fn row_changed_by(entry: &DigestEntryFull) -> Option<String> {
    let names = &entry.row_changed_by;
    (!names.is_empty()).then(|| {
        format!(
            "called before the save, {} may change the row",
            names.join(", ")
        )
    })
}

fn build_obligation_blockers(
    entry: &DigestEntryFull,
    oblg: &ProveObligations,
    witness_truncated: bool,
) -> Vec<ProveBlocker> {
    let mut blockers: Vec<ProveBlocker> = Vec::new();

    // Unresolved callsites (non-openWorld first, then open-world)
    for item in &entry.unresolved {
        if item.open_world == Some(true) {
            continue;
        }
        let anchor = item.callsite_file.as_ref().map(|f| BlockerAnchor {
            source_kind: "source".to_string(),
            file: Some(f.clone()),
            line: item.callsite_line,
            column: item.callsite_column,
            excerpt: None, // callsite anchors never carry excerpt
        });
        blockers.push(ProveBlocker {
            kind: "unresolved-callsite",
            detail: format!("{} in {}", item.callee_display, item.owning_routine_display),
            anchor,
        });
    }

    // Open-world dispatch rows (less the ones a closed world waived)
    for item in &entry.unresolved {
        if item.open_world != Some(true) || world_waives(item, oblg.world) {
            continue;
        }
        let anchor = item.callsite_file.as_ref().map(|f| BlockerAnchor {
            source_kind: "source".to_string(),
            file: Some(f.clone()),
            line: item.callsite_line,
            column: item.callsite_column,
            excerpt: None, // callsite anchors never carry excerpt
        });
        blockers.push(ProveBlocker {
            kind: "open-world-dispatch",
            detail: format!("{} in {}", item.callee_display, item.owning_routine_display),
            anchor,
        });
    }

    // ENG-762 rule A: those of them that only a configured dispatch reaches, named as such
    // once, at the first.
    let behind: Vec<&UnresolvedConeItem> = entry
        .unresolved
        .iter()
        .filter(|i| i.arm_only && !world_waives(i, oblg.world))
        .collect();
    if let Some(first) = behind.first() {
        let what = format!(
            "{} in {}",
            first.callee_display, first.owning_routine_display
        );
        blockers.push(ProveBlocker {
            kind: CONFIGURED_DISPATCH,
            detail: configured_detail(&match behind.len() {
                1 => format!("a call not resolved ({what})"),
                n => format!("{n} calls not resolved (the first: {what})"),
            }),
            anchor: first.callsite_file.as_ref().map(|f| BlockerAnchor {
                source_kind: "source".to_string(),
                file: Some(f.clone()),
                line: first.callsite_line,
                column: first.callsite_column,
                excerpt: None,
            }),
        });
    }

    if oblg.analysis_gaps > 0 {
        blockers.push(ProveBlocker {
            kind: "analysis-gap",
            detail: format!("{} analysis gap(s) in cone", oblg.analysis_gaps),
            anchor: None,
        });
    }

    // Round 2 G13: `coverage incomplete` is a blocker of its own only when
    // a reason of it is not already a listed blocker; when every reason is
    // (interface open world as open-world rows, a call not resolved as an
    // unresolved call site), it shows as the analysis line's reason and is
    // not counted twice.
    if !oblg.coverage_complete && !coverage_reasons_listed(&entry.coverage_reasons, &blockers) {
        blockers.push(ProveBlocker {
            kind: "coverage-incomplete",
            detail: {
                use crate::engine::l4::combined_graph::{
                    RECORD_TABLE_UNRESOLVED, SOURCE_LOST, STATEMENT_VARIES_BY_BUILD,
                    UNREADABLE_SUBSCRIBER,
                };
                let has = |k: &str| entry.coverage_reasons.iter().any(|r| r == k);
                // ENG-593, ENG-78, ENG-1186: these reasons carry their text, so each is the note itself.
                let placed = entry
                    .coverage_reasons
                    .iter()
                    .map(String::as_str)
                    .filter(|r| {
                        r.starts_with(SOURCE_LOST)
                            || r.starts_with(STATEMENT_VARIES_BY_BUILD)
                            || crate::program::model::workspace::NamesVary::of_reason(r).is_some()
                    });
                let row_changed_by = row_changed_by(entry);
                let notes: Vec<&str> = [
                    (
                        UNREADABLE_SUBSCRIBER,
                        "an [EventSubscriber] the engine could not read may run for an event \
                         raised here",
                    ),
                    (
                        RECORD_TABLE_UNRESOLVED,
                        "a record operation or FieldRef.Validate on a table not known here (or \
                         whose code is loaded from symbols only) may run triggers and table \
                         events the engine cannot see",
                    ),
                    (
                        crate::engine::l4::combined_graph::EXPRESSION_NOT_FOLLOWED,
                        "an object run here has expressions outside its routines (a field's \
                         source, a property value) that may call code the engine does not follow",
                    ),
                    (
                        crate::engine::l4::combined_graph::CALL_VARIES_BY_BUILD,
                        "a call here holds an #if, so another build may call other code that the \
                         engine does not follow",
                    ),
                    (
                        crate::engine::l4::combined_graph::PAGE_SAVE_UNDECIDED,
                        "a page saves its row here, and whether the row has an unsaved change, or \
                         its key changed, before that is not known; the save may write it and run \
                         triggers",
                    ),
                ]
                .into_iter()
                .filter(|(k, _)| has(k))
                .map(|(_, note)| note)
                .chain(row_changed_by.as_deref())
                .chain(placed)
                .collect();
                if notes.is_empty() {
                    format!("coverage status: {}", entry.coverage_status)
                } else {
                    format!(
                        "coverage status: {} ({})",
                        entry.coverage_status,
                        notes.join("; ")
                    )
                }
            },
            anchor: None,
        });
    }

    if oblg.cone_truncated {
        blockers.push(ProveBlocker {
            kind: "cone-truncated",
            detail: "transitive cone BFS was truncated".to_string(),
            anchor: None,
        });
    }

    if witness_truncated {
        blockers.push(ProveBlocker {
            kind: "witness-truncated",
            detail: "witness path reconstruction was truncated or evidence unavailable".to_string(),
            anchor: None,
        });
    }

    blockers
}

/// The blocker kind that lists a coverage reason's sites, or `None` for a
/// reason no blocker lists (a cap, an opaque body, a parse gap, …).
fn blocker_kind_of_coverage_reason(reason: &str) -> Option<&'static str> {
    match reason {
        INTERFACE_OPEN_WORLD => Some("open-world-dispatch"),
        // ENG-382: an undecided site is an unresolved call (an `Unknown` edge, a listed item).
        "unresolved-call" | "member-not-found" | "ambiguous-overload" | "dynamic-dispatch"
        | BINDING_UNDECIDED => Some("unresolved-callsite"),
        _ => None,
    }
}

/// Round 2 G13: whether every coverage reason is a blocker already listed
/// (so `coverage-incomplete` would count it twice). No reason at all (an
/// unknown coverage record) is not listed.
fn coverage_reasons_listed(reasons: &[String], blockers: &[ProveBlocker]) -> bool {
    !reasons.is_empty()
        && reasons.iter().all(|r| {
            blocker_kind_of_coverage_reason(r).is_some_and(|k| blockers.iter().any(|b| b.kind == k))
        })
}

/// Deterministic blocker sort key: NUL-delimited (kind, anchor file, 10-digit line, detail).
fn blocker_sort_key(b: &ProveBlocker) -> String {
    let file = b
        .anchor
        .as_ref()
        .and_then(|a| a.file.as_deref())
        .unwrap_or("");
    let line = b.anchor.as_ref().and_then(|a| a.line).unwrap_or(0);
    let line_str = format!("{:010}", line);
    format!("{}\x00{}\x00{}\x00{}", b.kind, file, line_str, b.detail)
}

fn sort_blockers(mut blockers: Vec<ProveBlocker>) -> Vec<ProveBlocker> {
    blockers.sort_by(|a, b| {
        let ka = blocker_sort_key(a);
        let kb = blocker_sort_key(b);
        // Ordinal `.cmp()` is correct here: every key component is ASCII (kind literals,
        // normalized ws:/app: paths, zero-padded digits, ASCII details), so Rust's byte
        // ordering == TS's UTF-16 code-unit ordering. This is the engine-wide tracked
        // UTF-16-comparator item — consistent with the rest of the engine.
        ka.cmp(&kb)
    });
    blockers
}

// ---------------------------------------------------------------------------
// Effect predicate matching
// ---------------------------------------------------------------------------

const DB_WRITE_TYPES: &[&str] = &["DB_INSERT", "DB_MODIFY", "DB_DELETE"];
/// What `reaches-ui` counts as UI: INTERACTIVE UI, a dialog or window a user
/// must see or answer (`Message`, `Confirm`, `StrMenu`, `Page`/`Report`
/// `Run`/`RunModal`, `Hyperlink`, a client file dialog, a progress window).
/// `UI_WINDOW_OPEN` was missing (G15), so a routine opening a page answered
/// `no` with full coverage claimed; file dialogs and progress windows had no
/// effect at all (G26), and routines reaching one answered `yes` only through
/// an `Error` on the same path until G18.
///
/// An `Error` is not counted (G18): it is `throws-error`'s question, and as UI
/// it was wrong where it never surfaces, e.g. an `Error('')` caught by a
/// `[TryFunction]`. The two questions no longer overlap.
pub(crate) const UI_TYPES: &[&str] = &[
    "UI_MESSAGE",
    "UI_CONFIRM",
    "UI_WINDOW_OPEN",
    "UI_HYPERLINK",
    "UI_FILE_DIALOG",
    "UI_PROGRESS",
];

/// G40: whether `query` names a real table of the model, by name (case-
/// insensitive) or by number, the two ways [`name_or_id_matches`] matches a
/// write. An extension stub is not a table.
fn names_a_known_table(model: &crate::program::model::workspace::Model, query: &str) -> bool {
    tables_named(model, query).next().is_some()
}

/// The reason of an answer about a table that [`names_a_known_table`] does not find.
fn no_table_of_that_name(model: &crate::program::model::workspace::Model) -> String {
    let mut said = "no table of the loaded apps has that name or number".to_string();
    if let Some(why) = model.events.graph.lost_code.may_hold_the_name() {
        said = format!("{said}; {why}");
    }
    said
}

/// The tables [`names_a_known_table`] finds.
fn tables_named<'a>(
    model: &'a crate::program::model::workspace::Model,
    query: &'a str,
) -> impl Iterator<Item = &'a crate::program::model::workspace::ModelTable> {
    let q = query.trim();
    model.workspace.tables.iter().filter(move |t| {
        !t.is_extension_stub
            && (t.name.eq_fold_identifier(q) || t.id.rsplit('/').next().is_some_and(|n| n == q))
    })
}

/// ENG-1047: whether every table `question` asks about is `TableType = Temporary` wherever it is
/// declared, in every build: it has no rows in the database, so nothing writes it, whatever else
/// may run.
///
/// ENG-1315: an app that the model doesn't hold may have a stored table of the same name, or of the
/// same number when ours has moved there. So this needs every app, and a table that no build marks as
/// moved or removed: the app it moved to may need ours, and then nothing here says that it is missing.
fn asks_only_temporary_tables(
    model: &crate::program::model::workspace::Model,
    question: &ProveQuestion,
) -> bool {
    let ProveQuestion::WritesTable { table } = question else {
        return false;
    };
    let scope = model.table_scope.as_deref();
    let stays = |id: &str| scope.is_none_or(|s| !s.may_be_gone(id));
    let mut tables = tables_named(model, table).peekable();
    tables.peek().is_some()
        && tables.all(|t| t.is_temporary && stays(&t.id))
        && model.has_every_app()
}

/// Case-insensitive match of `query` against the resourceDisplay or the
/// trailing segment of the resourceId (after the last '/').
fn resource_name_matches(detail: &[(String, String)], query: &str) -> bool {
    let mut resource_display: Option<&str> = None;
    let mut resource_id: Option<&str> = None;

    for (k, v) in detail {
        if k == "resourceDisplay" {
            resource_display = Some(v.as_str());
        }
        if k == "resourceId" {
            resource_id = Some(v.as_str());
        }
    }
    name_or_id_matches(resource_display, resource_id, query)
}

/// [`resource_name_matches`]'s rule over one resource: its display, or the
/// trailing segment of its id, equals `query` case-insensitively, without the
/// spaces around it ([`tables_named`] finds the table without them too).
pub(crate) fn name_or_id_matches(
    resource_display: Option<&str>,
    resource_id: Option<&str>,
    query: &str,
) -> bool {
    let target = query.trim().fold_identifier();
    if let Some(disp) = resource_display
        && disp.fold_identifier() == target
    {
        return true;
    }

    if let Some(rid) = resource_id
        && !rid.is_empty()
    {
        let trailing = match rid.rfind('/') {
            Some(sep) => &rid[sep + 1..],
            None => rid,
        };
        if trailing.fold_identifier() == target {
            return true;
        }
    }

    false
}

/// An effect's resource matches `query`: its own detail, or, for a boundary
/// group, any member of its full resource set (#160 step 9 D2 (6)), whose
/// `detail` lists only the first 10.
fn effect_resource_matches(eff: &DigestEffectFull, query: &str) -> bool {
    resource_name_matches(&eff.detail, query)
        || eff
            .group_resources
            .iter()
            .any(|(id, display)| name_or_id_matches(Some(display), Some(id), query))
}

/// The record temp states a DB effect's `tempState` detail lists (several when
/// its originating operations disagree), e.g. `["known(true)"]`; empty when the
/// detail is absent.
fn temp_states(eff: &DigestEffectFull) -> Vec<&str> {
    crate::engine::l5::rollup::temp_states(&eff.detail)
}

/// G17: the write is to a temporary record on every path: no table is
/// written. W2-1: the shared classifier's `Temporary` class.
fn writes_only_temporary(eff: &DigestEffectFull) -> bool {
    crate::engine::l5::rollup::classify(&temp_states(eff))
        == crate::engine::l5::rollup::WriteClass::Temporary
}

/// G17b: the write is to a record parameter whose temporariness is the
/// caller's (`parameter-dependent(i)`), and to nothing known to be persistent.
/// Asked of the routine itself the answer depends on its callers; a caller's
/// own frame resolves it (known(true) for a temporary argument). W2-1: the
/// shared classifier's `CallerDependent` class.
fn writes_caller_dependent(eff: &DigestEffectFull) -> bool {
    matches!(
        crate::engine::l5::rollup::classify(&temp_states(eff)),
        crate::engine::l5::rollup::WriteClass::CallerDependent(_)
    )
}

/// The `temp-state-depends-on-caller` blocker's text. A write whose every
/// caller-dependent state is the routine's own implicit `Rec`
/// ([`RECEIVER_TEMP_STATE`], G49) names that record: the routine has no
/// parameter a reader could look up.
fn caller_dependent_detail(eff: &DigestEffectFull) -> String {
    let receiver_only = crate::engine::l5::rollup::classify(&temp_states(eff))
        == crate::engine::l5::rollup::WriteClass::CallerDependent(
            crate::engine::l5::rollup::CallerReason::ImplicitRec,
        );
    if receiver_only {
        format!(
            "{} on the implicit Rec: a table write only if the record the routine runs \
             on is not temporary",
            eff.effect_type
        )
    } else {
        format!(
            "{} on a record parameter: a table write only if the caller passes \
             a record that is not temporary",
            eff.effect_type
        )
    }
}

/// A reachable table write that names no table (no resource, not a boundary
/// group, which names its resources) and is not known to write a temporary
/// record. A group whose every resource cannot run (G33) names none any more,
/// and is no unknown write. A group that also holds writes whose table is not
/// known (`unresolvedResources`) is one: its resource list is not all it
/// writes.
pub(crate) fn writes_unknown_table(eff: &DigestEffectFull) -> bool {
    writes_unknown_table_in(eff, World::LoadedSubscribers)
}

/// [`writes_unknown_table`] in `world` ([`ruled_out`]).
fn writes_unknown_table_in(eff: &DigestEffectFull, world: World) -> bool {
    let has = |key: &str| eff.detail.iter().any(|(k, _)| k == key);
    DB_WRITE_TYPES.contains(&eff.effect_type.as_str())
        && !ruled_out(eff, world)
        && (!(has("resourceId") || has("boundary")) || has("unresolvedResources"))
        && !writes_only_temporary(eff)
}

/// G23: whether the root cannot reach `eff` under literal arguments, in
/// `world`. r3 E2: a row ruled out only because a publisher's loaded
/// subscribers keep a value counts in the strict world, which does not
/// assume them.
fn ruled_out(eff: &DigestEffectFull, world: World) -> bool {
    eff.literal_unreachable
        && !(world == World::Strict
            && eff
                .flow_notes
                .as_ref()
                .is_some_and(|n| !n.assumed.is_empty()))
}

/// `writes-table`'s table and write kind, temp state aside.
fn is_table_write(eff: &DigestEffectFull, table: &str) -> bool {
    DB_WRITE_TYPES.contains(&eff.effect_type.as_str()) && effect_resource_matches(eff, table)
}

fn effect_matches(eff: &DigestEffectFull, question: &ProveQuestion) -> bool {
    match question {
        ProveQuestion::MayCommit => eff.effect_type == "COMMIT",
        ProveQuestion::CommitsOnSuccessPath => eff.effect_type == "COMMIT",
        ProveQuestion::WritesTable { table } => {
            // A temporary record is no table write (G17); a caller-dependent
            // one is decided below, as neither a yes nor a no (G17b).
            is_table_write(eff, table)
                && !writes_only_temporary(eff)
                && !writes_caller_dependent(eff)
        }
        ProveQuestion::PublishesEvent { event } => {
            if eff.effect_type != "EVENT_PUBLISH" {
                return false;
            }
            effect_resource_matches(eff, event)
        }
        ProveQuestion::ReachesUi => UI_TYPES.contains(&eff.effect_type.as_str()),
        // An explicit Error, or an implicit runtime error (G20: an unguarded
        // record op in statement position, TestField, FieldError; the rule is
        // `ui_events_error::implicit_error_record_op` / `implicit_error_call`).
        ProveQuestion::ThrowsError => {
            eff.effect_type == "ERROR_THROW" || eff.effect_type == "ERROR_IMPLICIT"
        }
    }
}

/// ENG-762 stage (e): the blocker kind of a conditional row that matches the question.
pub(crate) const CONFIGURED_DISPATCH: &str = "configured-dispatch";

/// The `configured-dispatch` blocker's text for `what`.
fn configured_detail(what: &str) -> String {
    format!(
        "{what} only through a configured dispatch ({})",
        crate::program::impact_graph::configured_dispatch::CATALOG
            .iter()
            .map(|d| d.name)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// ENG-762 stage (e): whether a conditional row (what the root may do only through a
/// configured dispatch, `DigestEntryFull::conditional`) is of the question's kind and
/// resource, by [`effect_matches`]' rules on type and name.
fn conditional_matches(
    c: &crate::engine::l5::digest::ConditionalEffect,
    question: &ProveQuestion,
) -> bool {
    is_asked(
        c.effect_type,
        c.resource_id.as_deref(),
        c.resource_display.as_deref(),
        question,
    )
}

/// [`conditional_matches`] of an effect by its type and resource.
fn is_asked(ty: &str, id: Option<&str>, display: Option<&str>, question: &ProveQuestion) -> bool {
    let named = |q: &str| name_or_id_matches(display, id, q);
    match question {
        ProveQuestion::MayCommit | ProveQuestion::CommitsOnSuccessPath => ty == "COMMIT",
        ProveQuestion::WritesTable { table } => {
            // One with no table may write any (a code row's `unknown-table-write`).
            DB_WRITE_TYPES.contains(&ty) && (id.is_none() || named(table))
        }
        ProveQuestion::PublishesEvent { event } => ty == "EVENT_PUBLISH" && named(event),
        ProveQuestion::ReachesUi => UI_TYPES.contains(&ty),
        ProveQuestion::ThrowsError => matches!(ty, "ERROR_THROW" | "ERROR_IMPLICIT"),
    }
}

/// ENG-762: the places of the question's effects only a configured dispatch reaches, whatever
/// the answer: a `yes` by code says nothing of them otherwise.
fn places_asked(
    question: &str,
    o: &ProveObligations,
) -> Option<crate::engine::l5::arm_places::ArmPlaces> {
    let q = parse_question(question)?;
    let p = o.arm_places.only(|e| {
        is_asked(
            e.effect_type,
            e.resource_id.as_deref(),
            e.resource_display.as_deref(),
            &q,
        )
    });
    (!p.is_empty()).then_some(p)
}

/// ENG-762 stage (e), plan F1 and rule A: one blocker per conditional row matching
/// `question`. A conditional row never matches as a code effect (it is never a `yes`, so
/// never a MUST `yes` either: rule B); it only blocks a `no`. A slice answer, judged site by
/// site, has the same rule in [`over_arms`].
fn configured_blockers(entry: &DigestEntryFull, question: &ProveQuestion) -> Vec<ProveBlocker> {
    entry
        .conditional
        .iter()
        .filter(|c| conditional_matches(c, question))
        .map(|c| ProveBlocker {
            kind: CONFIGURED_DISPATCH,
            detail: configured_detail(&format!(
                "{}{}",
                c.effect_type,
                c.resource_display
                    .as_deref()
                    .or(c.resource_id.as_deref())
                    .or(DB_WRITE_TYPES
                        .contains(&c.effect_type)
                        .then_some("on a table that is not known"))
                    .map_or_else(String::new, |r| format!(" {r}")),
            )),
            anchor: c.evidence.as_ref().map(|a| BlockerAnchor {
                source_kind: "source".to_string(),
                file: Some(a.file.clone()),
                line: a.line,
                column: a.column,
                excerpt: None,
            }),
        })
        .collect()
}

/// ENG-1056: the blocker kind of a row that runs only on a lost table.
pub(crate) const LOST_TABLE: &str = "record-table-lost";

/// The blocker kind of a write on a record the caller chooses (G25), and (ENG-1026) of a row that
/// runs only if such a record is not temporary.
pub(crate) const TEMP_BY_CALLER: &str = "temp-state-depends-on-caller";

/// ENG-1026: the blocker kind of a write on a record that is not known, so it may be temporary.
pub(crate) const RECORD_LOST: &str = "record-not-known";

/// ENG-1134: the blocker kind of an error that a trap catches, but a collecting procedure above it
/// may raise again.
pub(crate) const COLLECTED_ERROR: &str = "error-may-be-collected";

/// ENG-345: the blocker kind of an error a call raises only for a value that is not followed (the
/// row's resource has the same name).
pub(crate) const CALL_MAY_RAISE: &str = crate::engine::l4::capability_cone::CALL_MAY_RAISE;

pub(crate) fn is_call_may_raise(e: &DigestEffectFull) -> bool {
    e.effect_type == "ERROR_IMPLICIT"
        && e.detail
            .iter()
            .any(|(k, v)| k == "resourceId" && v == CALL_MAY_RAISE)
}

/// ENG-345: what `r`, an answer to `question`, did not check: only a `no` to `throws-error` says
/// so, a `yes` and an `unknown` claim no absence.
fn not_checked<'r>(
    question: &str,
    r: &'r ProveResult,
) -> Option<&'r crate::engine::l5::not_checked::NotCheckedCalls> {
    let says =
        r.answer == ProveAnswer::No && parse_question(question) == Some(ProveQuestion::ThrowsError);
    says.then_some(&r.obligations.not_checked)
}

/// ENG-1056: whether an answer to one of `asks` may read a live row of `effects`: a superset of
/// the rows [`evaluate_may_question`] and [`evaluate_must_question`] match.
pub(crate) fn reads_a_row(
    asks: &[ProveQuestion],
    effects: &[crate::engine::l5::digest::DigestEffectResult],
) -> bool {
    let reads = |e: &crate::engine::l5::digest::DigestEffectResult, q: &ProveQuestion| {
        let ty = e.effect_type.as_str();
        let held = |key: &str| {
            e.detail
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        // A group is its resources (its writes with no known table are never a `yes`).
        if e.boundary_group && !e.group_resources.is_empty() {
            let mut resources = e.group_resources.iter();
            return resources.any(|(id, display)| is_asked(ty, Some(id), Some(display), q));
        }
        is_asked(ty, held("resourceId"), held("resourceDisplay"), q)
    };
    effects
        .iter()
        .filter(|e| !e.literal_unreachable)
        .any(|e| asks.iter().any(|q| reads(e, q)))
}

/// ENG-1056: why row `i` of `entry`, which matches `question`, is no `yes`: it runs only if a
/// RecordRef's lost table is the one a check asks for. A group's asked resources must all rest on
/// that.
fn lost_table<'e>(
    entry: &'e DigestEntryFull,
    i: usize,
    question: &ProveQuestion,
) -> Option<&'e crate::engine::l5::literal_reach::lost::LostTable> {
    let eff = &entry.effects[i];
    // Nobody judged the rows for this question: a defect ([`reads_a_row`] missed the row), and no
    // `yes` may rest on it.
    if let Some(why) = entry.lost_unsaid.as_deref()
        && !eff.literal_unreachable
    {
        debug_assert!(
            false,
            "a {} row {question:?} reads was not judged",
            eff.effect_type
        );
        return Some(why);
    }
    let notes = eff.flow_notes.as_deref()?;
    if notes.lost.is_some() {
        return notes.lost.as_deref();
    }
    let why = |id: &str| notes.lost_resources.iter().find(|(r, _)| r == id);
    let mut first = None;
    for (id, display) in &eff.group_resources {
        let ty = eff.effect_type.as_str();
        if !is_asked(ty, Some(id), Some(display.as_str()), question) {
            continue;
        }
        let (_, l) = why(id)?;
        first.get_or_insert(&**l);
    }
    first
}

/// ENG-1056: one blocker per reason among the rows `lost`.
fn lost_blockers(
    entry: &DigestEntryFull,
    lost: &[usize],
    question: &ProveQuestion,
) -> Vec<ProveBlocker> {
    let mut seen: Vec<&crate::engine::l5::literal_reach::lost::LostTable> = Vec::new();
    for l in lost.iter().filter_map(|&i| lost_table(entry, i, question)) {
        if !seen.contains(&l) {
            seen.push(l);
        }
    }
    seen.into_iter()
        .map(|l| ProveBlocker {
            kind: l.kind,
            detail: l.detail.clone(),
            anchor: l.at.as_ref().map(|(file, line, column)| BlockerAnchor {
                source_kind: "source".to_string(),
                file: Some(file.clone()),
                line: Some(*line),
                column: Some(*column),
                excerpt: None,
            }),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// MAY-question evaluation
// ---------------------------------------------------------------------------

fn evaluate_may_question(
    entry: &DigestEntryFull,
    mut oblg: ProveObligations,
    question: &ProveQuestion,
    witness_truncated: bool,
    via_callers: &HashMap<usize, CallerRef>,
    field_guarded: &HashMap<usize, bool>,
    settled: &HashSet<usize>,
) -> ProveResult {
    // A caller-dependent write a caller resolves to a real table counts (G25),
    // as does a field-guarded write the asked table has the field of (G36).
    let matching: Vec<usize> = entry
        .effects
        .iter()
        .enumerate()
        // G23: an effect the root cannot reach under literal arguments does not.
        // B7/L23: nor does an error a definite trap catches on every route
        // (a checked Codeunit.Run, a TryFunction whose result is used,
        // asserterror): it never leaves the root, and shows no error dialog
        // (`UI_ERROR`, `reaches-ui`). Only error rows carry a trap verdict.
        .filter(|(i, e)| {
            (effect_matches(e, question)
                || via_callers.contains_key(i)
                || field_guarded.get(i) == Some(&true))
                && !ruled_out(e, oblg.world)
                && caught_at(e).is_none()
        })
        .map(|(i, _)| i)
        .collect();
    // ENG-1056: a row that runs only on a lost table is no `yes`; it rules out `no` below.
    let (matching, lost): (Vec<usize>, Vec<usize>) = matching
        .into_iter()
        .partition(|&i| lost_table(entry, i, question).is_none());
    // ENG-345: nor is an error a call raises only for a value that is not followed.
    let (matching, may_raise): (Vec<usize>, Vec<usize>) = matching
        .into_iter()
        .partition(|&i| !is_call_may_raise(&entry.effects[i]));
    // ENG-1134: nor is one that a collecting procedure may raise again above its trap.
    let (matching, collected): (Vec<usize>, Vec<usize>) = matching
        .into_iter()
        .partition(|&i| collected_words(&entry.effects[i]).is_none());

    if !matching.is_empty() {
        return ProveResult {
            answer: ProveAnswer::Yes,
            evidence: Some(matching),
            blocked_by: None,
            obligations: oblg,
        };
    }
    // B7 review: an error left out as caught, where the trap may be a
    // checked run, holds only if the root's callers have no write pending.
    let caught_notes = || {
        entry
            .effects
            .iter()
            .filter(|e| effect_matches(e, question) && caught_at(e).is_some())
            .filter_map(|e| e.flow_notes.as_deref())
    };
    oblg.trap_assumes_clean_entry = caught_notes().any(|n| n.trap_assumes_clean_entry);
    // Round 2: ... and, when a `Commit()` before the run ends the write,
    // that the callers set no `[CommitBehavior]` that stops it.
    oblg.trap_assumes_normal_commit = caught_notes().any(|n| n.trap_assumes_normal_commit);
    oblg.collected_above = caught_notes()
        .filter_map(|n| n.collected_above.clone())
        .min();

    // G17b: writes whose table is real only if the caller passes a persistent
    // record. They rule out `no`, but they are no `yes` either. ENG-1104: unless every caller there
    // can be hands over a temporary one (`settled`).
    let caller_dependent: Vec<ProveBlocker> = match question {
        ProveQuestion::WritesTable { table } => entry
            .effects
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                is_table_write(e, table) && writes_caller_dependent(e) && !settled.contains(i)
            })
            .map(|(_, e)| ProveBlocker {
                kind: TEMP_BY_CALLER,
                detail: caller_dependent_detail(e),
                anchor: Some(BlockerAnchor {
                    source_kind: e.evidence.source_kind.to_string(),
                    file: e.evidence.file.clone(),
                    line: e.evidence.line,
                    column: e.evidence.column,
                    excerpt: e.evidence.excerpt.clone(),
                }),
            })
            .collect(),
        _ => Vec::new(),
    };
    // A write whose table is not known (a RecordRef opened on a computed
    // number, a record type that did not resolve) may write the asked table:
    // it rules out `no`. It was no match, so the answer was `no`. One whose
    // field guard the asked table cannot pass does not (G36).
    let unknown_table: Vec<ProveBlocker> = match question {
        ProveQuestion::WritesTable { .. } => entry
            .effects
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                writes_unknown_table_in(e, oblg.world) && field_guarded.get(i) != Some(&false)
            })
            .map(|(_, e)| e)
            .map(|e| ProveBlocker {
                kind: "unknown-table-write",
                detail: format!("{} on a table that is not known", e.effect_type),
                anchor: Some(BlockerAnchor {
                    source_kind: e.evidence.source_kind.to_string(),
                    file: e.evidence.file.clone(),
                    line: e.evidence.line,
                    column: e.evidence.column,
                    excerpt: e.evidence.excerpt.clone(),
                }),
            })
            .collect(),
        _ => Vec::new(),
    };

    // ENG-762 rule A: what the root may do only through a configured dispatch rules out `no`.
    let configured = configured_blockers(entry, question);

    if caller_dependent.is_empty()
        && unknown_table.is_empty()
        && configured.is_empty()
        && lost.is_empty()
        && may_raise.is_empty()
        && collected.is_empty()
        && obligations_clear(&oblg, witness_truncated)
    {
        return ProveResult {
            answer: ProveAnswer::No,
            evidence: None,
            blocked_by: None,
            obligations: oblg,
        };
    }

    let mut blockers = build_obligation_blockers(entry, &oblg, witness_truncated);
    blockers.extend(caller_dependent);
    blockers.extend(unknown_table);
    blockers.extend(configured);
    blockers.extend(lost_blockers(entry, &lost, question));
    blockers.extend(collected.iter().map(|&i| {
        let at = &entry.effects[i].evidence;
        ProveBlocker {
            kind: COLLECTED_ERROR,
            detail: collected_words(&entry.effects[i]).unwrap_or_default(),
            anchor: Some(BlockerAnchor {
                source_kind: at.source_kind.to_string(),
                file: at.file.clone(),
                line: at.line,
                column: at.column,
                excerpt: at.excerpt.clone(),
            }),
        }
    }));
    blockers.extend(may_raise.iter().map(|&i| {
        let at = &entry.effects[i].evidence;
        // Behind a dependency's entry the anchor is the entry: name the call itself.
        let text = match &entry.effects[i].group_terminal_path {
            Some(Ok(path)) => path.terminal.may_raise.as_deref(),
            _ => entry.effects[i].may_raise.as_deref(),
        };
        let text = text.unwrap_or("this platform call can raise an error if a value does not fit");
        ProveBlocker {
            kind: CALL_MAY_RAISE,
            detail: format!("{text}, and whether that happens here is not known"),
            anchor: Some(BlockerAnchor {
                source_kind: at.source_kind.to_string(),
                file: at.file.clone(),
                line: at.line,
                column: at.column,
                excerpt: at.excerpt.clone(),
            }),
        }
    }));
    ProveResult {
        answer: ProveAnswer::Unknown,
        evidence: None,
        blocked_by: Some(sort_blockers(blockers)),
        obligations: oblg,
    }
}

// ---------------------------------------------------------------------------
// MUST-question evaluation (commits-on-success-path)
// ---------------------------------------------------------------------------

fn evaluate_must_question(
    entry: &DigestEntryFull,
    oblg: ProveObligations,
    witness_truncated: bool,
) -> ProveResult {
    // G23, as for the MAY questions: a COMMIT the root cannot reach under
    // literal arguments is no commit on any path, successful or not.
    let commit_indices: Vec<usize> = entry
        .effects
        .iter()
        .enumerate()
        .filter(|(_, e)| e.effect_type == "COMMIT" && !ruled_out(e, oblg.world))
        .map(|(i, _)| i)
        .collect();

    let unconditional_indices: Vec<usize> = commit_indices
        .iter()
        .copied()
        .filter(|&i| entry.effects[i].conditionality == UNCONDITIONAL)
        .collect();

    let non_unconditional_indices: Vec<usize> = commit_indices
        .iter()
        .copied()
        .filter(|&i| entry.effects[i].conditionality != UNCONDITIONAL)
        .collect();

    // YES: ≥1 unconditional COMMIT AND all obligations clear
    if !unconditional_indices.is_empty() && obligations_clear(&oblg, witness_truncated) {
        return ProveResult {
            answer: ProveAnswer::Yes,
            evidence: Some(unconditional_indices),
            blocked_by: None,
            obligations: oblg,
        };
    }

    // ENG-762: a commit only through a configured dispatch is never a MUST `yes` (it is no
    // effect above; rule B) and rules out `no` (rule A).
    let configured = configured_blockers(entry, &ProveQuestion::CommitsOnSuccessPath);

    // NO: zero COMMIT effects of ANY conditionality AND obligations clear
    if commit_indices.is_empty()
        && configured.is_empty()
        && obligations_clear(&oblg, witness_truncated)
    {
        return ProveResult {
            answer: ProveAnswer::No,
            evidence: None,
            blocked_by: None,
            obligations: oblg,
        };
    }

    // UNKNOWN: everything else — obligation blockers + non-unconditional-effect-exists
    let mut blockers: Vec<ProveBlocker> = Vec::new();

    // Obligation blockers first
    let ob = build_obligation_blockers(entry, &oblg, witness_truncated);
    blockers.extend(ob);
    blockers.extend(configured);
    blockers.extend(lost_blockers(
        entry,
        &commit_indices,
        &ProveQuestion::CommitsOnSuccessPath,
    ));

    // non-unconditional-effect-exists blockers for each non-unconditional COMMIT
    for idx in &non_unconditional_indices {
        let eff = &entry.effects[*idx];
        // Anchor from effect evidence — full evidence anchor (includes excerpt),
        // kept when sourceKind !== "unavailable" (i.e. BOTH "source" AND "symbol"),
        // mirroring TS prove-engine.ts:386. A COMMIT from a `.app` symbol routine
        // (sourceKind "symbol") still carries its anchor + excerpt.
        let anchor = if eff.evidence.source_kind != "unavailable" {
            Some(BlockerAnchor {
                source_kind: eff.evidence.source_kind.to_string(),
                file: eff.evidence.file.clone(),
                line: eff.evidence.line,
                column: eff.evidence.column,
                excerpt: eff.evidence.excerpt.clone(),
            })
        } else {
            None
        };
        blockers.push(ProveBlocker {
            kind: "non-unconditional-effect-exists",
            detail: format!("COMMIT with conditionality \"{}\"", eff.conditionality),
            anchor,
        });
    }

    let evidence = if !commit_indices.is_empty() {
        Some(commit_indices)
    } else {
        None
    };

    ProveResult {
        answer: ProveAnswer::Unknown,
        evidence,
        blocked_by: Some(sort_blockers(blockers)),
        obligations: oblg,
    }
}

// ---------------------------------------------------------------------------
// prove — main tristate evaluation
// ---------------------------------------------------------------------------

/// The caller through which a caller-dependent write resolves (G25).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerRef {
    pub stable_id: String,
    pub display: String,
}

/// How many caller levels G25 climbs while a write stays caller-dependent.
const CALLER_DEPTH: usize = 6;

/// G25: `writes-table`'s caller-dependent writes (G17b), asked in the frames of
/// the routine's callers in the loaded world. A write that a caller's frame
/// resolves to a stored record (`known(false)`; ENG-1026: not `unknown`, which may be temporary)
/// is a table write the routine MAY make, through that caller; one that is
/// still `parameter-dependent` there climbs to that caller's callers, up to
/// [`CALLER_DEPTH`] levels. Returns, per effect index of `entry`, the first
/// such caller (callers in model order, breadth first). A write every caller
/// passes a temporary record to, or no caller at all, is not resolved here: the
/// routine may still be called from outside the world ([`settled_writes`] asks).
pub(crate) fn resolve_caller_dependent_writes(
    model: &crate::program::model::workspace::Model,
    temp_states: &crate::engine::l5::digest_cli::DbTempStates,
    root_stable: &str,
    entry: &DigestEntryFull,
    question: &ProveQuestion,
) -> HashMap<usize, CallerRef> {
    use crate::engine::l4::effect_lattice::TempStateKind;
    let ProveQuestion::WritesTable { table } = question else {
        return HashMap::new();
    };
    let routines = &model.workspace.routines;
    let stable_of: HashMap<&str, (&str, &str)> = routines
        .iter()
        .map(|r| {
            (
                r.id.as_str(),
                (r.stable_routine_id.as_str(), r.name.as_str()),
            )
        })
        .collect();
    let Some(root_id) = routines
        .iter()
        .find(|r| r.stable_routine_id == root_stable)
        .map(|r| r.id.as_str())
    else {
        return HashMap::new();
    };
    // ENG-835: kept callers only (a cut model keeps no dependency caller). A caller missed here
    // leaves the write caller-dependent (an `unknown`, never a `no`).
    let mut callers_of: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in model.calls.kept_edges() {
        match &e.target {
            CallTarget::One(to) => (callers_of.entry(to.as_str()).or_default()).push(&e.from),
            // A missed caller: see above.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => {}
        }
    }
    let mut out = HashMap::new();
    for (i, eff) in entry.effects.iter().enumerate() {
        if !(is_table_write(eff, table) && writes_caller_dependent(eff)) {
            continue;
        }
        let mut visited: HashSet<&str> = HashSet::from([root_id]);
        let mut frontier = vec![root_id];
        'climb: for _ in 0..CALLER_DEPTH {
            let mut next = Vec::new();
            for callee in frontier {
                for &caller in callers_of.get(callee).into_iter().flatten() {
                    if !visited.insert(caller) {
                        continue;
                    }
                    let Some(&(stable, name)) = stable_of.get(caller) else {
                        continue;
                    };
                    let join =
                        temp_states.for_effect(stable, &eff.origin_operation_ids, eff.effect_is_kt);
                    if join.states.contains(&TempStateKind::Known(false)) {
                        out.insert(
                            i,
                            CallerRef {
                                stable_id: stable.to_string(),
                                display: name.to_string(),
                            },
                        );
                        break 'climb;
                    }
                    if join
                        .states
                        .iter()
                        .any(|s| matches!(s, TempStateKind::ParameterDependent(_)))
                    {
                        next.push(caller);
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
    }
    out
}

pub fn prove(
    entry: &DigestEntryFull,
    gaps_in_cone_count: usize,
    question: &ProveQuestion,
) -> ProveResult {
    prove_with_callers(
        entry,
        gaps_in_cone_count,
        question,
        &HashMap::new(),
        &HashMap::new(),
        &HashSet::new(),
        World::Strict,
    )
}

/// [`prove`] with the caller-dependent writes resolved through callers
/// ([`resolve_caller_dependent_writes`]): those effects count as matches (G25);
/// `field_guarded` says which field-guarded writes of unknown table may write
/// the asked table and which cannot
/// ([`crate::engine::l5::field_guard::resolve_field_guarded_writes`], G36);
/// `world` waives the open-world rows [`world_waives`] (G24, G29).
///
/// An answer is labelled with the WEAKEST world, up to `world`, whose answer
/// DIFFERS from the strict one: it holds only under that world's assumption
/// ([`World::label`]). A decided answer the strict world gives too (a `yes`
/// with its witness) rests on no world's assumption: the strict result,
/// unlabelled here. When every world stays `unknown`, the result of `world`,
/// unlabelled: its blockers are what is left once the assumption is made, so
/// a verifier sees what to fix next.
pub fn prove_with_callers(
    entry: &DigestEntryFull,
    gaps_in_cone_count: usize,
    question: &ProveQuestion,
    via_callers: &HashMap<usize, CallerRef>,
    field_guarded: &HashMap<usize, bool>,
    settled: &HashSet<usize>,
    world: World,
) -> ProveResult {
    let run = |w| {
        prove_in_world(
            entry,
            gaps_in_cone_count,
            question,
            via_callers,
            field_guarded,
            settled,
            w,
        )
    };
    let strict = run(World::Strict);
    // r3 E2: the publisher keeps the strict world's evidence holds and an
    // assumed world's does not: the rows only they rule out.
    // r3 §7 R1: with the sites each rules out.
    let flow_assumed =
        |assumed: &ProveResult| -> Vec<crate::engine::l5::literal_reach::AssumptionRecord> {
            crate::engine::l5::digest_cli::assumption_records(
                &entry.effects,
                strict
                    .evidence
                    .iter()
                    .flatten()
                    .copied()
                    .filter(|i| !assumed.evidence.as_ref().is_some_and(|e| e.contains(i))),
            )
        };
    let mut last = None;
    for w in [World::LoadedSubscribers, World::Closed] {
        if w > world {
            break;
        }
        let mut assumed = run(w);
        if assumed.answer != strict.answer {
            assumed.obligations.answer_relies_on_world = true;
            assumed.obligations.flow_assumed = flow_assumed(&assumed);
            return assumed;
        }
        last = Some(assumed);
    }
    match last {
        Some(assumed) if assumed.answer == ProveAnswer::Unknown => assumed,
        // The same answer on other evidence: the strict world counted rows
        // the loaded subscribers rule out. The assumed world's evidence leads,
        // and the answer states the assumption it rests on.
        Some(mut assumed) if assumed.evidence != strict.evidence => {
            assumed.obligations.flow_assumed = flow_assumed(&assumed);
            if assumed.obligations.flow_assumed.is_empty() {
                strict
            } else {
                assumed
            }
        }
        _ => strict,
    }
}

fn prove_in_world(
    entry: &DigestEntryFull,
    gaps_in_cone_count: usize,
    question: &ProveQuestion,
    via_callers: &HashMap<usize, CallerRef>,
    field_guarded: &HashMap<usize, bool>,
    settled: &HashSet<usize>,
    world: World,
) -> ProveResult {
    let oblg = compute_obligations(entry, gaps_in_cone_count, world);

    // G22: a truncated witness caps how many via paths an effect lists, and an
    // unavailable evidence anchor loses where it sits; the effect itself stays
    // in `entry.effects` either way. A MAY question decides on which effects
    // exist, so neither can hide a match: a `no` stands. The MUST question
    // judges "unconditional" over a COMMIT's paths, so a COMMIT whose paths
    // were cut short still blocks it. (It blocked every question on any
    // effect's truncation, which left many claims undecided.)
    match question {
        ProveQuestion::CommitsOnSuccessPath => {
            let commit_paths_truncated = entry
                .effects
                .iter()
                .any(|e| e.effect_type == "COMMIT" && e.via_paths_truncated);
            evaluate_must_question(entry, oblg, commit_paths_truncated)
        }
        ProveQuestion::WritesTable { table } => {
            evaluate_writes_table(entry, oblg, table, via_callers, field_guarded, settled)
        }
        _ => evaluate_may_question(
            entry,
            oblg,
            question,
            false,
            via_callers,
            field_guarded,
            settled,
        ),
    }
}

/// MCP output wave 2, W2-1 (design §3.2.1): THE answer to "does the root
/// write table `table`", shared by every reader that states a table-specific
/// answer: the write classification (`rollup::classify`) plus field-guarded
/// matches (G36), caller resolution (`via_callers`, G25) and the complete
/// obligation rules. A field-guarded write on a table not resolved can make it
/// `yes`; an absent match can be `unknown` on ordinary obligations alone.
pub(crate) fn evaluate_writes_table(
    entry: &DigestEntryFull,
    oblg: ProveObligations,
    table: &str,
    via_callers: &HashMap<usize, CallerRef>,
    field_guarded: &HashMap<usize, bool>,
    settled: &HashSet<usize>,
) -> ProveResult {
    let question = ProveQuestion::WritesTable {
        table: table.to_string(),
    };
    evaluate_may_question(
        entry,
        oblg,
        &question,
        false,
        via_callers,
        field_guarded,
        settled,
    )
}

/// ENG-1104: the caller-dependent writes on `table` (G17b), when every single write of it that code
/// may run is on a record that is temporary whoever calls ([`SettledParams::temporary`]). A row's own
/// state does not say so: it joins several writes and may keep only the nearest one's.
///
/// [`SettledParams::temporary`]: crate::engine::l5::pending_writes::SettledParams::temporary
fn settled_writes(
    records: &crate::engine::l5::pending_writes::SettledParams<'_>,
    root: &str,
    entry: &DigestEntryFull,
    table: &str,
) -> HashSet<usize> {
    let settled = |e: &DigestEffectFull| {
        let id = e.detail.iter().find(|(k, _)| k == "resourceId");
        let writes = entry.ops_run.writes.as_ref().zip(id);
        let of = writes.and_then(|(w, (_, id))| w.get(id));
        let mut of = of.into_iter().flatten().peekable();
        of.peek().is_some() && of.all(|(_, i)| i.is_some_and(|i| records.temporary(root, i)))
    };
    let effects = entry.effects.iter().enumerate();
    effects
        .filter(|(_, e)| is_table_write(e, table) && writes_caller_dependent(e) && settled(e))
        .map(|(i, _)| i)
        .collect()
}

/// Everything "does the root write table T" reads (design §3.2.1, R3a; the
/// W2-2 gap (a)): the root's passed and joined entry, the L4 temp states for
/// the caller-frame question, the cone's gap count and table-event bit, the
/// world. Prove's `writes-table`, explain's and digest's `--writes-table` all
/// answer through [`TableQuestions::answer`], so the three tools give ONE
/// answer by construction (T-W2-16 leg 2).
pub(crate) struct TableQuestions<'a> {
    pub model: &'a crate::program::model::workspace::Model,
    pub temp_states: &'a crate::engine::l5::digest_cli::DbTempStates<'a>,
    pub root: &'a str,
    pub entry: &'a DigestEntryFull,
    pub gaps_in_cone_count: usize,
    pub cone_events: ConeEvents,
    pub world: World,
    pub records: &'a crate::engine::l5::pending_writes::SettledParams<'a>,
}

/// One table's answer and the caller-resolved writes its evidence cites.
pub(crate) struct TableAnswer {
    pub result: ProveResult,
    pub via_callers: HashMap<usize, CallerRef>,
}

impl TableQuestions<'_> {
    /// `writes-table:<table>`: `Err` for a table the program does not know
    /// (G40: matching no write would read as a proven `no`).
    pub(crate) fn answer(&self, table: &str) -> Result<TableAnswer, String> {
        if !names_a_known_table(self.model, table) {
            return Err(format!(
                "unknown table '{table}': {}",
                no_table_of_that_name(self.model)
            ));
        }
        let question = ProveQuestion::WritesTable {
            table: table.to_string(),
        };
        // G25: caller-dependent writes asked in the callers' frames.
        let via_callers = resolve_caller_dependent_writes(
            self.model,
            self.temp_states,
            self.root,
            self.entry,
            &question,
        );
        // G36: field-guarded RecordRef writes, judged against the table.
        let field_guarded = crate::engine::l5::field_guard::resolve_field_guarded_writes(
            self.model,
            crate::engine::l5::digest_cli::primary_guid_of(self.model).unwrap_or(""),
            self.entry,
            table,
        );
        let mut result = prove_with_callers(
            self.entry,
            self.gaps_in_cone_count,
            &question,
            &via_callers,
            &field_guarded,
            &settled_writes(self.records, self.root, self.entry, table),
            self.world,
        );
        if asks_only_temporary_tables(self.model, &question) {
            // Nothing is assumed for it either.
            result.replace(ProveAnswer::No, None);
        } else {
            note_loaded_subscribers(&mut result, self.entry, self.cone_events);
        }
        result.obligations.universe = crate::engine::l5::literal_reach::universe_words(self.model);
        Ok(TableAnswer {
            result,
            via_callers,
        })
    }
}

/// A table answer as explain and digest print it in JSON: the table, prove's
/// `answer`, `blockedBy` and `assumptions` in prove's own serialization, and
/// how many evidence rows it cites.
pub(crate) fn table_answer_value(table: &str, a: &TableAnswer) -> serde_json::Value {
    let r = &a.result;
    let mut v = serde_json::json!({
        "table": table,
        "answer": r.answer.as_str(),
        "evidence": r.evidence.as_ref().map_or(0, Vec::len),
        "blockedBy": r.blocked_by.as_ref().map_or_else(Vec::new, |b| b.iter().map(blocker_to_value).collect()),
    });
    let labels = r.obligations.assumption_labels();
    if !labels.is_empty() {
        v["assumptions"] = serde_json::json!(labels);
    }
    if let Some(g) = &r.obligations.global_triggers {
        v["globalTriggers"] = g.json();
    }
    v
}

/// Per root stable id: the JSON values and human lines of its
/// `--writes-table` answers (explain and digest, W2-2 gap (a)).
pub(crate) type TableAnswers = HashMap<String, (Vec<serde_json::Value>, Vec<String>)>;

/// Every `tables` answer for every root of `entries`, in the default world,
/// through [`TableQuestions::answer`]. `cones`: per root, its cone's gap
/// count and table-event bit ([`cone_facts`], read before the entries are
/// joined, which takes the cones).
pub(crate) fn cone_facts(
    cones: &BTreeMap<String, crate::engine::l5::digest_cli::UnresolvedCone>,
) -> HashMap<String, (usize, ConeEvents)> {
    cones
        .iter()
        .map(|(r, c)| {
            (
                r.clone(),
                (
                    c.gaps_in_cone
                        .expect("a --writes-table plan counts the gaps in the cone"),
                    ConeEvents::of(c),
                ),
            )
        })
        .collect()
}

/// [`table_answers`] needs [`cone_facts`] of a plan through
/// `session::counting_cone_gaps`. `edges`: the relation's typed ones (`Cell::Rel`, ENG-1104).
pub(crate) fn table_answers(
    model: &crate::program::model::workspace::Model,
    edges: &[crate::engine::l4::combined_graph::TypedEdge],
    temp_states: &crate::engine::l5::digest_cli::DbTempStates<'_>,
    entries: &[DigestEntryFull],
    cones: &HashMap<String, (usize, ConeEvents)>,
    tables: &[String],
) -> TableAnswers {
    let mut out = TableAnswers::new();
    if tables.is_empty() {
        return out;
    }
    let roots = entries.iter().map(|e| e.routine_id.as_str());
    let records = crate::engine::l5::pending_writes::SettledParams::new(model, edges, roots);
    for entry in entries {
        let &(gaps_in_cone_count, cone_events) = cones
            .get(&entry.routine_id)
            .expect("a --writes-table plan counts each root's cone");
        let q = TableQuestions {
            model,
            temp_states,
            root: &entry.routine_id,
            entry,
            gaps_in_cone_count,
            cone_events,
            world: World::of_flags(false),
            records: &records,
        };
        let (mut values, mut lines) = (Vec::new(), Vec::new());
        for t in tables {
            match q.answer(t) {
                Ok(mut a) => {
                    let asked = ProveQuestion::WritesTable { table: t.clone() };
                    if !asks_only_temporary_tables(model, &asked) {
                        let root = &entry.routine_id;
                        let r = &mut a.result;
                        note_global_triggers(r, model, root, &entry.stored, None, &records);
                    }
                    note_shared_bases(&mut a.result, model);
                    values.push(table_answer_value(t, &a));
                    lines.push(table_answer_human(t, &a));
                }
                Err(e) => {
                    values.push(serde_json::json!({"table": t, "error": e}));
                    lines.push(format!("writes-table:{t}: {e}"));
                }
            }
        }
        out.insert(entry.routine_id.clone(), (values, lines));
    }
    out
}

/// The human line of a table answer.
pub(crate) fn table_answer_human(table: &str, a: &TableAnswer) -> String {
    let r = &a.result;
    let mut s = format!("writes-table:{table}: {}", r.answer.as_str());
    if let Some(g) = r.obligations.except_global_triggers() {
        s.push_str(&format!(", except may via {}", g.words()));
    }
    let n = r.evidence.as_ref().map_or(0, Vec::len);
    if n > 0 {
        s.push_str(&format!(" ({n} evidence)"));
    }
    if let Some(b) = r.blocked_by.as_ref().filter(|b| !b.is_empty()) {
        s.push_str(&format!(" (blocked by {})", b.len()));
    }
    // r3 §7 R1: the assumptions in prove's words, never the bare label.
    for a in assumption_sentences(&r.obligations) {
        if a.starts_with("assumes ") {
            s.push_str(&format!("; {a}"));
        } else {
            s.push_str(&format!("; assumes {a}"));
        }
    }
    s.push_str(" — the answer alsem prove gives");
    s
}

// ---------------------------------------------------------------------------
// JSON anchor helper
// ---------------------------------------------------------------------------

fn anchor_to_json(
    source_kind: &str,
    file: Option<&str>,
    line: Option<u32>,
    column: Option<u32>,
    excerpt: Option<&str>,
) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("sourceKind".into(), source_kind.into());
    if let Some(f) = file {
        m.insert("file".into(), f.into());
    }
    // The model's 0-based row, written 1-based (`lineBase: 1`).
    if let Some(l) = shown_opt(line) {
        m.insert("line".into(), l.into());
    }
    if let Some(c) = column {
        m.insert("column".into(), c.into());
    }
    if let Some(x) = excerpt {
        m.insert("excerpt".into(), x.into());
    }
    serde_json::Value::Object(m)
}

pub(crate) fn blocker_to_value(b: &ProveBlocker) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    if let Some(ref a) = b.anchor {
        let anch = anchor_to_json(
            &a.source_kind,
            a.file.as_deref(),
            a.line,
            a.column,
            a.excerpt.as_deref(),
        );
        m.insert("anchor".into(), anch);
    }
    m.insert("detail".into(), b.detail.clone().into());
    m.insert("kind".into(), b.kind.into());
    serde_json::Value::Object(m)
}

/// The most route guards a `condition:` line names.
const ROUTE_GUARDS_SHOWN: usize = 4;

/// The longest condition text a `condition:` line prints per guard.
const ROUTE_GUARD_TEXT: usize = 40;

/// r3 E2: one route guard in plain words: its condition, the value the route
/// needs, whether the flow evaluated it, and where it is.
fn route_guard_text(g: &crate::engine::l5::literal_reach::RouteGuard) -> String {
    use crate::engine::l5::literal_reach::GuardKind;
    let at = match g.line {
        Some(l) => format!("{} line {l}", g.routine),
        None => g.routine.clone(),
    };
    let how = if g.evaluated {
        "evaluated"
    } else {
        "not evaluated"
    };
    let text = if g.text.chars().count() > ROUTE_GUARD_TEXT {
        g.text
            .chars()
            .take(ROUTE_GUARD_TEXT - 1)
            .collect::<String>()
            + "…"
    } else {
        g.text.clone()
    };
    match &g.kind {
        GuardKind::Must(b) if g.evaluated => format!("{text}: {b}, {how} ({at})"),
        GuardKind::Must(b) => format!("{text}: must be {b}, {how} ({at})"),
        GuardKind::Arm(_) => format!("case {text}: this arm, {how} ({at})"),
        GuardKind::CaseElse => format!("case {text}: its else, {how} ({at})"),
        GuardKind::Exit if g.evaluated => format!("earlier exit if {text}: false, {how} ({at})"),
        GuardKind::Exit => format!("earlier exit if {text}: must be false, {how} ({at})"),
        GuardKind::Loop(l) if *l == crate::engine::l5::literal_reach::LoopKind::Repeat => {
            format!("repeat … until {text}: continuation, {how} ({at})")
        }
        GuardKind::Loop(l) => format!("{} {text}: loop body, {how} ({at})", l.construct()),
    }
}

/// r3 E2: an effect's `condition:` text from its witness route's guards
/// (`None`: no route was replayed, or a route with no guard, whose effect's
/// class (unconditional, in a loop, …) says what there is to say).
/// r3 §7 R5: the event publishers `root` (a stable routine id) subscribes
/// to, each `Codeunit "X"::OnSomething` with whether the event is isolated
/// (`EventSymbol::isolated`, for workspace and dependency publishers alike),
/// and whether it is isolated in every build, sorted and distinct; empty for
/// a routine that subscribes to none.
///
/// Engine limits B2: `EventSymbol::isolated` is "isolated in some build"
/// (#104); an event isolated in some builds only
/// (`events::isolated_in_some_builds_only`) has `false` as its third field.
fn subscribed_publishers(
    cx: &crate::engine::l5::routine_rollup::RollupCx<'_>,
    root: &str,
) -> Vec<(String, bool, bool)> {
    use crate::engine::l5::routine_rollup::format_object;
    let graph = &cx.model.events.graph;
    let some_builds =
        crate::program::model::events::isolated_in_some_builds_only(&cx.model.workspace.routines);
    let mut out: Vec<(String, bool, bool)> = graph
        .edges
        .iter()
        .filter(|e| e.subscriber_stable_routine_id == root)
        .map(|e| {
            let ev = graph.events.iter().find(|s| s.id == e.event_id);
            let isolated = ev.is_some_and(|s| s.isolated == Some(true));
            let every_build = isolated && !some_builds.contains(&e.event_id);
            let routine = ev
                .and_then(|s| s.publisher_stable_routine_id.as_deref())
                .and_then(|s| cx.names.display_with(s, false));
            let name = routine.unwrap_or_else(|| {
                let (object, name) = match ev {
                    Some(s) => (s.publisher_object_id.as_str(), s.event_name.clone()),
                    None => {
                        let (o, n) = e
                            .event_id
                            .split_once("/event/")
                            .unwrap_or((e.event_id.as_str(), ""));
                        (o, n.to_string())
                    }
                };
                let mut shown = cx.object_display(object);
                if shown == object
                    && let Some(t) = cx
                        .model
                        .workspace
                        .tables
                        .iter()
                        .find(|t| t.id == object && !t.is_extension_stub)
                {
                    shown = format_object("Table", &t.name, Some(t.table_number));
                }
                format!("{shown}::{name}")
            });
            (name, isolated, every_build)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// r3 E2 + H2, r3 §7 R5: a row's short condition: its replayed route's
/// guards (`literal_reach::route_condition_words`), the class label only
/// when no route was replayed. prove, explain and digest print this form.
pub(crate) fn condition_words(eff: &DigestEffectFull) -> String {
    condition_words_of(eff, eff.flow_notes.as_deref())
}

/// [`condition_words`] over `notes`: the row's own, or those of the witness
/// prove prints for it (a group resource's).
fn condition_words_of(
    eff: &DigestEffectFull,
    notes: Option<&crate::engine::l5::literal_reach::FlowNotes>,
) -> String {
    let base = if let Some(w) = crate::engine::l5::literal_reach::route_condition_words(notes) {
        w
    } else {
        // A replayed route with no guard: the class label, unless it says the
        // condition was not resolved (the replay resolved it).
        let replayed = notes.is_some_and(|n| n.guards.is_some());
        if replayed && eff.conditionality == crate::engine::l5::conditionality::UNKNOWN {
            "no guard on the route".to_string()
        } else {
            crate::engine::vocab::condition(eff.conditionality).to_string()
        }
    };
    // B7/L23, L30: the traps and error collection on the routes.
    match trap_words(notes) {
        Some(t) => format!("{base}; {t}"),
        None => base,
    }
}

/// B7/L23 + L30: an error row's route-level condition in words: an
/// isolated event that catches it unless a write is pending, a trap on the
/// first route found while another route escapes, and the routines that
/// collect it when it is raised as a collectible ErrorInfo. `None` when
/// none applies. (A row caught on every route is not printed as an effect;
/// [`caught_at`] has it.)
pub(crate) fn trap_words(
    notes: Option<&crate::engine::l5::literal_reach::FlowNotes>,
) -> Option<String> {
    use crate::engine::l5::literal_reach::TrapVerdict;
    let n = notes?;
    let mut parts: Vec<String> = Vec::new();
    match &n.trap {
        Some(TrapVerdict::UnlessWritePending(at)) => parts.push(at.unless_pending_words()),
        Some(TrapVerdict::SomeRoutes(at)) => parts.push(format!(
            "escapes on a route with no trap; caught on others (the {})",
            at.words()
        )),
        Some(TrapVerdict::Collected { at, by }) => parts.push(at.collected_words(by)),
        Some(TrapVerdict::Caught(_)) | None => {}
    }
    if !n.collected_by.is_empty() {
        parts.push(format!(
            "if raised as a collectible ErrorInfo, collected under \
             [ErrorBehavior(ErrorBehavior::Collect)] of {}: the code goes on and the error is \
             raised when that procedure ends, unless the code clears it",
            n.collected_by.join(", ")
        ));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// B7/L23 (additive JSON): an error row's trap verdict, `{verdict, kind,
/// routine, file, line}` (`line` 1-based); `None` when it has none.
pub(crate) fn trap_value(eff: &DigestEffectFull) -> Option<serde_json::Value> {
    use crate::engine::l5::literal_reach::TrapVerdict;
    let (verdict, at) = match eff.flow_notes.as_deref()?.trap.as_ref()? {
        TrapVerdict::Caught(at) => ("caught", at),
        // ENG-10: a try call's refusal error is raised by the server's
        // refusal, not by a pending write.
        TrapVerdict::UnlessWritePending(at)
            if at.kind == crate::engine::l5::traps::TrapKind::TryRefusal =>
        {
            ("escapes-if-write-refused", at)
        }
        TrapVerdict::UnlessWritePending(at) => ("escapes-if-write-pending", at),
        TrapVerdict::SomeRoutes(at) => ("trapped-on-some-routes", at),
        TrapVerdict::Collected { at, .. } => ("may-be-collected", at),
    };
    let mut m = serde_json::Map::new();
    m.insert("verdict".into(), verdict.into());
    m.insert("kind".into(), at.kind.id().into());
    m.insert("routine".into(), at.routine.clone().into());
    if let Some(f) = &at.file {
        m.insert("file".into(), f.clone().into());
    }
    if let Some(l) = at.line {
        m.insert("line".into(), shown(l).into());
    }
    // ENG-762 (additive): the verdict holds on code routes only.
    if escapes_by_arm(eff) {
        m.insert("escapesThroughConfiguredDispatch".into(), true.into());
    }
    Some(serde_json::Value::Object(m))
}

/// B7/L23: the effect types of `question` a trap acts on (its errors, or
/// the error dialogs of `reaches-ui`); empty for any other question.
fn caught_types(question: &str) -> &'static [&'static str] {
    match parse_question(question) {
        Some(ProveQuestion::ThrowsError) => &["ERROR_THROW", "ERROR_IMPLICIT"],
        Some(ProveQuestion::ReachesUi) => &["UI_ERROR"],
        _ => &[],
    }
}

/// B7/L23: the error rows of `effects` of `types` a definite trap catches
/// on every route.
fn caught_rows<'e>(
    effects: &'e [DigestEffectFull],
    types: &[&str],
) -> impl Iterator<Item = &'e DigestEffectFull> {
    effects.iter().filter(move |e| {
        types.contains(&e.effect_type.as_str()) && !e.literal_unreachable && caught_at(e).is_some()
    })
}

/// B7 review: how many [`caught_rows`] there are.
fn caught_count(effects: &[DigestEffectFull], types: &[&str]) -> usize {
    caught_rows(effects, types).count()
}

/// How many error sites `rows` are, those raised for some values only apart (ENG-345).
fn sites_words(rows: &[&DigestEffectFull]) -> String {
    let some = rows.iter().filter(|e| is_call_may_raise(e)).count();
    crate::engine::l5::routine_rollup::plural_some(rows.len(), some, "error site", "error sites")
}

/// An error row's type in words.
fn type_words(e: &DigestEffectFull) -> &str {
    if is_call_may_raise(e) {
        crate::engine::l5::routine_rollup::SOME_ERROR_KIND
    } else {
        &e.effect_type
    }
}

/// B7/L23: the one line naming the error rows of `effects` a definite trap
/// catches on every route: their count, and the first one's site and trap.
/// `None` when there is none.
pub(crate) fn caught_line(effects: &[DigestEffectFull], types: &[&str]) -> Option<String> {
    use crate::engine::l5::traps::TrapKind;
    // ENG-762: what holds on code routes only is no "every route": a line of its own.
    let (by_arm, caught): (Vec<&DigestEffectFull>, Vec<&DigestEffectFull>) =
        caught_rows(effects, types).partition(|e| escapes_by_arm(e));
    // ENG-22: a checked run's own error with no write pending at the run is
    // not raised at all, which is no trap catching it: a line of its own.
    let (unraised, caught): (Vec<&DigestEffectFull>, Vec<&DigestEffectFull>) = caught
        .into_iter()
        .partition(|e| caught_at(e).is_some_and(|a| a.kind == TrapKind::RunCheck));
    // ENG-10: so is a try call's refusal error when nothing inside it may be
    // refused.
    let (unrefused, caught): (Vec<&DigestEffectFull>, Vec<&DigestEffectFull>) = caught
        .into_iter()
        .partition(|e| caught_at(e).is_some_and(|a| a.kind == TrapKind::TryRefusal));
    let site = |e: &DigestEffectFull| {
        e.site_text()
            .unwrap_or_else(|| "no position kept".to_string())
    };
    let mut lines: Vec<String> = Vec::new();
    if let Some(first) = by_arm.first() {
        lines.push(format!(
            "  may escape {}: {} (first: {} at {}, on every code route held by the {}); not counted",
            crate::engine::l5::routine_rollup::ONLY_CONFIGURED,
            sites_words(&by_arm),
            type_words(first),
            site(first),
            caught_at(first)?.words()
        ));
    }
    if let Some(first) = caught.first() {
        let at = caught_at(first)?;
        lines.push(format!(
            "  {}: {} (first: {} at {}, by the {}); not counted",
            crate::engine::l5::traps::caught_words(
                (caught.iter())
                    .filter_map(|e| e.flow_notes.as_deref()?.collected_above.as_ref())
                    .min()
            ),
            sites_words(&caught),
            type_words(first),
            site(first),
            at.words()
        ));
    }
    if let Some(first) = unraised.first() {
        lines.push(format!(
            "  not raised: {} (first: at {}): no write may be pending at the run on any route \
             from the routine; not counted",
            crate::engine::l5::routine_rollup::plural(
                unraised.len(),
                "checked Codeunit.Run's own error",
                "checked Codeunit.Runs' own errors"
            ),
            site(first)
        ));
    }
    if let Some(first) = unrefused.first() {
        lines.push(format!(
            "  not raised: {} (first: at {}): nothing inside the try call may write, lock or \
             commit; not counted",
            crate::engine::l5::routine_rollup::plural(
                unrefused.len(),
                "try call's write-refusal error",
                "try calls' write-refusal errors"
            ),
            site(first)
        ));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// B7/L23: where an error row is caught, when a definite trap is on every
/// route from the root to it ([`crate::engine::l5::literal_reach::TrapVerdict::Caught`]):
/// the error does not escape the root, so no forward error answer counts
/// it.
pub(crate) fn caught_at(
    eff: &DigestEffectFull,
) -> Option<&crate::engine::l5::literal_reach::TrapAt> {
    match eff.flow_notes.as_deref()?.trap.as_ref()? {
        crate::engine::l5::literal_reach::TrapVerdict::Caught(at) => Some(at),
        _ => None,
    }
}

/// ENG-1134: why an error row is neither caught nor known to escape
/// ([`crate::engine::l5::literal_reach::TrapVerdict::Collected`]); `None` for any other row.
fn collected_words(eff: &DigestEffectFull) -> Option<String> {
    match eff.flow_notes.as_deref()?.trap.as_ref()? {
        crate::engine::l5::literal_reach::TrapVerdict::Collected { at, by } => {
            Some(at.collected_words(by))
        }
        _ => None,
    }
}

/// ENG-762: an error row caught on every code route that may leave the root through a
/// configured dispatch (`FlowNotes::escapes_by_arm`).
pub(crate) fn escapes_by_arm(eff: &DigestEffectFull) -> bool {
    eff.flow_notes.as_deref().is_some_and(|n| n.escapes_by_arm)
}

/// The witness prove prints for a group row: with a `writes-table`
/// question, the asked table's resource path; otherwise the row's own
/// terminal witness.
fn printed_witness<'e>(
    eff: &'e DigestEffectFull,
    asked_table: Option<&str>,
) -> Option<&'e crate::engine::l5::group_path::GroupPathOutcome> {
    match asked_table {
        Some(table) => eff.group_resource_paths.iter().find_map(|(id, w)| {
            let display = eff
                .group_resources
                .iter()
                .find(|(r, _)| r == id)
                .map(|(_, d)| d.as_str());
            name_or_id_matches(display, Some(id), table).then_some(w)
        }),
        None => eff.group_terminal_path.as_ref(),
    }
}

/// r3 §7 R5: the notes of a group's witness (its route's guards), when it
/// kept them.
fn witness_notes(
    w: Option<&crate::engine::l5::group_path::GroupPathOutcome>,
) -> Option<crate::engine::l5::literal_reach::FlowNotes> {
    let set = w?.as_ref().ok()?.guards.as_ref()?;
    Some(crate::engine::l5::literal_reach::FlowNotes {
        assumed: Vec::new(),
        guards: Some(set.guards.clone()),
        beyond_unanalyzed: set.unanalyzed > 0,
        ..Default::default()
    })
}

/// The `condition:` text of a replayed route's guards (`notes`: the row's
/// own, or its printed group witness's).
fn route_guards_text_of(
    notes: Option<&crate::engine::l5::literal_reach::FlowNotes>,
) -> Option<String> {
    let guards = notes?.guards.as_ref()?;
    if guards.is_empty() {
        return None;
    }
    // A long route names its evaluated guards first, then the innermost
    // others (nearest the effect), in route order; JSON keeps them all.
    let mut shown: Vec<usize> = (0..guards.len())
        .filter(|&i| guards[i].evaluated)
        .take(ROUTE_GUARDS_SHOWN)
        .collect();
    for i in (0..guards.len()).rev() {
        if shown.len() >= ROUTE_GUARDS_SHOWN {
            break;
        }
        if !shown.contains(&i) {
            shown.push(i);
        }
    }
    shown.sort_unstable();
    let mut parts: Vec<String> = shown
        .iter()
        .map(|&i| route_guard_text(&guards[i]))
        .collect();
    if guards.len() > shown.len() {
        parts.push(shown_of_words(shown.len(), guards));
    }
    Some(parts.join("; "))
}

/// r4 final (c05): how many of a route's guards a `condition:` line shows,
/// in `prove --site`'s words (`shown (k of M enclosing conditions)`): `M`
/// is the route's full count of enclosing conditions
/// (`literal_reach::route_guard_counts`, the count the row's `N guards on
/// the route` prints), the earlier exits named apart.
fn shown_of_words(shown: usize, guards: &[crate::engine::l5::literal_reach::RouteGuard]) -> String {
    let (enclosing, _, exits, _) = crate::engine::l5::literal_reach::route_guard_counts(guards);
    let conds = if enclosing == 1 {
        "1 enclosing condition".to_string()
    } else {
        format!("{enclosing} enclosing conditions")
    };
    match exits {
        0 => format!("… shown ({shown} of {conds})"),
        1 => format!("… shown ({shown} of {conds} and 1 earlier exit)"),
        e => format!("… shown ({shown} of {conds} and {e} earlier exits)"),
    }
}

/// r3 E2 (additive): an effect's witness route guards as JSON
/// (`routeGuards`), outermost first.
fn route_guards_value(eff: &DigestEffectFull) -> Option<serde_json::Value> {
    use crate::engine::l5::literal_reach::GuardKind;
    let guards = eff
        .flow_notes
        .as_ref()?
        .guards
        .as_ref()
        .filter(|g| !g.is_empty())?;
    Some(
        guards
            .iter()
            .map(|g| {
                let mut m = serde_json::Map::new();
                m.insert("routine".into(), g.routine.clone().into());
                if let Some(l) = g.line {
                    m.insert("line".into(), l.into());
                }
                m.insert("condition".into(), g.text.clone().into());
                match &g.kind {
                    GuardKind::Must(b) => {
                        m.insert("kind".into(), "if".into());
                        m.insert("mustBe".into(), (*b).into());
                    }
                    GuardKind::Arm(i) => {
                        m.insert("kind".into(), "case-arm".into());
                        m.insert("arm".into(), (*i as u64).into());
                    }
                    GuardKind::CaseElse => {
                        m.insert("kind".into(), "case-else".into());
                    }
                    // r4 final (c05): a loop the site sits in (`for`,
                    // `foreach`, `repeat`), and an earlier `if … then exit`
                    // (not an enclosing condition).
                    GuardKind::Loop(l) => {
                        m.insert("kind".into(), l.construct().into());
                    }
                    GuardKind::Exit => {
                        m.insert("kind".into(), "exit".into());
                        m.insert("mustBe".into(), false.into());
                    }
                }
                m.insert("evaluated".into(), g.evaluated.into());
                serde_json::Value::Object(m)
            })
            .collect(),
    )
}

/// Round-4 literal routes: the one line saying how many unresolved call
/// sites the literal arguments ruled out (no blocker, no gap); `None` for
/// none.
pub(crate) fn literal_dead_sites_line(n: usize) -> Option<String> {
    (n > 0).then(|| {
        format!(
            "  ruled out by literal arguments: {} not resolved that no route from here can \
             reach (not counted as blockers)",
            crate::engine::l5::routine_rollup::plural(n, "call site", "call sites")
        )
    })
}

/// r4 final (m02, c15): the one line saying how many interface calls the
/// literal arguments narrowed to a known implementation (no blocker, not
/// open world); `None` for none.
pub(crate) fn literal_narrowed_sites_line(n: usize) -> Option<String> {
    (n > 0).then(|| {
        format!(
            "  fixed by literal arguments: {} whose implementation every route's enum value \
             selects (not open world, not counted as blockers)",
            crate::engine::l5::routine_rollup::plural(n, "interface call", "interface calls")
        )
    })
}

fn obligations_to_value(o: &ProveObligations) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("analysisGaps".into(), (o.analysis_gaps as u64).into());
    m.insert("coneTruncated".into(), o.cone_truncated.into());
    m.insert("coverageComplete".into(), o.coverage_complete.into());
    m.insert("openWorldRows".into(), (o.open_world_rows as u64).into());
    m.insert(
        "unresolvedCallsites".into(),
        (o.unresolved_callsites as u64).into(),
    );
    // G24: under `--closed-world` only. G29: the default world names its
    // waived rows only when it waived one, so a document no publisher-scoped
    // site touched is unchanged.
    let waived_key = match o.world {
        World::Strict => None,
        World::LoadedSubscribers => (o.waived_rows > 0).then_some("loadedSubscribersRows"),
        World::Closed => Some("closedWorldRows"),
    };
    if let Some(key) = waived_key {
        m.insert(key.into(), (o.waived_rows as u64).into());
    }
    // Round-4 literal routes: present only when a site was ruled out.
    if o.literal_dead_sites > 0 {
        m.insert(
            "literalDeadSites".into(),
            (o.literal_dead_sites as u64).into(),
        );
    }
    // r4 final: present only when an interface call was narrowed.
    if o.literal_narrowed_sites > 0 {
        m.insert(
            "literalNarrowedSites".into(),
            (o.literal_narrowed_sites as u64).into(),
        );
    }
    // B7 review (additive): present only when a caught error may rest on a
    // checked run, which holds only if the callers have no write pending.
    if o.trap_assumes_clean_entry {
        m.insert("assumesNoPendingWriteAtEntry".into(), true.into());
    }
    // B7 review round 2 (additive): present only when such a ruling may
    // also rest on a `Commit()` before the run ending the write.
    if o.trap_assumes_normal_commit {
        m.insert("assumesNoCommitBehaviorAtEntry".into(), true.into());
    }
    // ENG-1134 (additive): present only when an error left out as caught may be collectible.
    match &o.collected_above {
        Some(crate::engine::l5::traps::CollectedAbove::Loaded(by)) => {
            m.insert("collectedAbove".into(), by.clone().into());
        }
        Some(crate::engine::l5::traps::CollectedAbove::NotFound) => {
            m.insert("assumesNoCollectorAbove".into(), true.into());
        }
        None => {}
    }
    // ENG-10 (additive): present only when the root is a try function that
    // may run a refused write.
    if o.try_root_refusal {
        m.insert("assumesStatementCallsOnly".into(), true.into());
    }
    serde_json::Value::Object(m)
}

// ---------------------------------------------------------------------------
// project_prove_document
// ---------------------------------------------------------------------------

pub struct ProveDocumentArgs<'a> {
    pub workspace_fp: &'a str,
    pub routine_stable_id: &'a str,
    pub routine_display: &'a str,
    pub object_display: &'a str,
    pub routine_anchor: Option<&'a FullAnchor>,
    pub question: &'a str,
    pub prove_result: &'a ProveResult,
    pub effects: &'a [DigestEffectFull],
    /// Evidence effects resolved through a caller (G25): their evidence entry
    /// carries `viaCaller` ({stableId, display}).
    pub via_callers: &'a HashMap<usize, CallerRef>,
    pub diagnostics_json: serde_json::Value,
    pub alsem_ver: &'a str,
    pub deterministic: bool,
    /// W2-8: where the obligations point (`None` for the no-root document).
    pub pointers: Option<&'a ObligationPointers>,
    /// Agent-tasks E1: a filtered question's slice. Its matching sites are
    /// the evidence; `payload.filter` and `payload.slice` are added and the
    /// document is [`PROVE_SLICE_SCHEMA_VERSION`]. `None`: the document is
    /// byte-identical to an unfiltered one.
    pub slice: Option<&'a crate::engine::l5::prove_slice::SliceOut>,
    /// V3 §2.1 (2.6.0): the root's one display and identity fields, added to
    /// `payload.routine` (`qualifiedDisplay`, `signature`, `member`,
    /// `selector`, `handle`). Empty for the no-root document.
    pub routine_identity: serde_json::Map<String, serde_json::Value>,
    /// V3 §2.3 (2.6.0): the question's target as resolved,
    /// `payload.result.table` / `payload.result.event` (and `tables` when a
    /// name or number names several).
    pub resolved_target: serde_json::Map<String, serde_json::Value>,
}

/// W2-0b: a group path's structured witness (`groupWitness`): per hop the
/// edge kind, its site id, the routine entered (stable id and qualified
/// display) and where the edge leaves its calling routine (1-based line);
/// then the terminal operation.
pub(crate) fn group_witness_value(
    path: &crate::engine::l5::group_path::GroupPath,
) -> serde_json::Value {
    let line = |l: Option<u32>| l.map(crate::engine::line_base::shown);
    let hops: Vec<serde_json::Value> = path
        .steps
        .iter()
        .map(|s| {
            serde_json::json!({
                "edge": s.edge,
                "edgeId": s.edge_id,
                "to": s.to,
                "display": s.display,
                "file": s.file,
                "line": line(s.line),
            })
        })
        .collect();
    serde_json::json!({
        "hops": hops,
        "terminal": {
            "operationId": path.terminal.operation_id,
            "file": path.terminal.file,
            "line": line(path.terminal.line),
        },
    })
}

/// The target of a `writes-table` or `publishes-event` question as resolved
/// (output validation V3, §2.3): the JSON fields for `payload.result`
/// (`table: {id, name, number, app, appId}`, plus `tables` when the name or
/// number names more than one; `event: {name, kind, publishers}`) and the
/// The tables a `writes-table` name or number names (every app's, by id,
/// once): prove's `payload.result.table` is the first.
fn table_hits<'m>(
    model: &'m crate::program::model::workspace::Model,
    q: &str,
) -> Vec<&'m crate::program::model::workspace::ModelTable> {
    let mut hits: Vec<&crate::program::model::workspace::ModelTable> = model
        .workspace
        .tables
        .iter()
        .filter(|t| {
            !t.is_extension_stub
                && (t.name.eq_fold_identifier(q) || t.id.rsplit('/').next().is_some_and(|n| n == q))
        })
        .collect();
    hits.sort_by(|a, b| a.id.cmp(&b.id));
    hits.dedup_by(|a, b| a.id == b.id);
    hits
}

/// A resolved table as prove's `payload.result.table` writes it: `{id,
/// name, number, app, appId}`.
fn table_row_json(
    cx: &crate::engine::l5::routine_rollup::RollupCx<'_>,
    t: &crate::program::model::workspace::ModelTable,
) -> serde_json::Value {
    serde_json::json!({
        "id": t.id,
        "name": t.name,
        "number": t.table_number,
        "app": cx.app_label(&t.app_guid),
        "appId": t.app_guid,
    })
}

/// A `writes-table` input's resolved table in prove's own shape (round-2
/// G42: digest's `tableAnswers[].tableRef`), or `null` when it names no
/// table.
pub(crate) fn table_ref(
    model: &crate::program::model::workspace::Model,
    cx: &crate::engine::l5::routine_rollup::RollupCx<'_>,
    table: &str,
) -> serde_json::Value {
    table_hits(model, table.trim())
        .first()
        .map_or(serde_json::Value::Null, |t| table_row_json(cx, t))
}

/// question as the human answer line prints it
/// (`writes-table:CDO E-Mail Job (table 6175283, this app)`). Any other
/// question: no field, the question as typed.
fn resolved_target(
    model: &crate::program::model::workspace::Model,
    cx: &crate::engine::l5::routine_rollup::RollupCx<'_>,
    question: &ProveQuestion,
    question_text: &str,
) -> (serde_json::Map<String, serde_json::Value>, String) {
    use serde_json::json;
    let mut out = serde_json::Map::new();
    let primary = model.primary_app.as_ref().map(|p| p.app_guid.as_str());
    let app_words = |guid: &str| {
        if primary.is_some_and(|p| p.eq_ignore_ascii_case(guid)) {
            "this app".to_string()
        } else {
            cx.app_label(guid)
        }
    };
    match question {
        ProveQuestion::WritesTable { table } => {
            let q = table.trim();
            let hits = table_hits(model, q);
            let row = |t: &crate::program::model::workspace::ModelTable| table_row_json(cx, t);
            let Some(first) = hits.first() else {
                return (out, question_text.to_string());
            };
            out.insert("table".into(), row(first));
            let human = if hits.len() == 1 {
                format!(
                    "writes-table:{} (table {}, {})",
                    first.name,
                    first.table_number,
                    app_words(&first.app_guid)
                )
            } else {
                out.insert("tables".into(), hits.iter().map(|t| row(t)).collect());
                let each: Vec<String> = hits
                    .iter()
                    .map(|t| {
                        format!(
                            "{} (table {}, {})",
                            t.name,
                            t.table_number,
                            app_words(&t.app_guid)
                        )
                    })
                    .collect();
                format!(
                    "writes-table:{q} ({} tables: {})",
                    hits.len(),
                    each.join("; ")
                )
            };
            (out, human)
        }
        ProveQuestion::PublishesEvent { event } => {
            let q = event.trim();
            let mut name: Option<&str> = None;
            let mut kind: Option<&str> = None;
            let mut publishers: Vec<(String, String)> = Vec::new();
            for e in &model.events.graph.events {
                // A symbol synthesized from a subscription whose publisher
                // the program does not hold (`unknown/…`) names no publisher.
                if !e.event_name.eq_fold_identifier(q)
                    || e.publisher_object_id.starts_with("unknown")
                {
                    continue;
                }
                name.get_or_insert(e.event_name.as_str());
                kind.get_or_insert(e.event_kind.as_str());
                let (id, display) = match &e.publisher_stable_routine_id {
                    Some(s) => (s.clone(), cx.qualified(s)),
                    None => (
                        e.publisher_object_id.clone(),
                        cx.object_display(&e.publisher_object_id),
                    ),
                };
                if !publishers.iter().any(|(i, _)| *i == id) {
                    publishers.push((id, display));
                }
            }
            let Some(name) = name else {
                out.insert(
                    "event".into(),
                    json!({"name": q, "kind": null, "publishers": []}),
                );
                return (
                    out,
                    format!(
                        "publishes-event:{q} (no loaded publisher declares it; only subscriptions \
                         name it)"
                    ),
                );
            };
            publishers.sort();
            out.insert(
                "event".into(),
                json!({
                    "name": name,
                    "kind": kind,
                    "publishers": publishers
                        .iter()
                        .map(|(id, d)| json!({"stableId": id, "display": d}))
                        .collect::<Vec<_>>(),
                }),
            );
            const SHOWN: usize = 3;
            let mut by: Vec<String> = publishers
                .iter()
                .take(SHOWN)
                .map(|(_, d)| d.clone())
                .collect();
            if publishers.len() > SHOWN {
                by.push(format!("+{} more", publishers.len() - SHOWN));
            }
            (
                out,
                format!("publishes-event:{name} (published by {})", by.join(", ")),
            )
        }
        _ => (out, question_text.to_string()),
    }
}

/// prove's document `schemaVersion`. 2.10.0 (output validation V4,
/// additive): `payload.result.scope` (F76) and `payload.result.followUps`
/// (§6.1). 2.11.0 (round-2 output validation W4, additive): `volatile`
/// (G44). 2.13.0 (ENG-762, additive): the blocker kind `configured-dispatch` and
/// `transactionContextReason`; 2.12.0 was taken by the filtered document. 2.15.0 (ENG-591,
/// additive): `payload.result.candidateSelectors` and `payload.routine.declarations`; 2.14.0
/// was taken by the filtered document, which has neither. 2.16.0 (ENG-1056, additive): the
/// blocker kind `record-table-lost`. 2.18.0 (ENG-1026, additive): the
/// coverage reason `call-varies-by-build` and the blocker kind `record-not-known`; 2.17.0 was
/// taken by the filtered document. 2.20.0 (ENG-345, additive): the blocker kind
/// `call-may-raise` and `payload.result.notChecked`; 2.19.0 was taken by the filtered document.
/// 2.22.0 (ENG-322, additive): `payload.result.clientUserOnly` and `payload.result.assumedPageOpeners`;
/// 2.21.0 was taken by the filtered document. 2.24.0 (ENG-1095, additive):
/// `payload.result.assumedCommitsNotIgnored` (`count`, `examples`, `kinds`) and the assumption
/// `commits-not-ignored`; 2.23.0 was taken by the filtered document. 2.26.0 (ENG-1099):
/// `assumedPageOpeners` is now `assumedUnseenCode`, with `kinds` (the count per kind) beside
/// `count` and `examples`. 2.28.0 (ENG-1122, ENG-1134, additive): the blocker kind
/// `error-may-be-collected`, the trap verdict `may-be-collected` and the kinds
/// `unloaded-app-opens-page` and `collects-errors-further-up` of `assumedUnseenCode`; 2.27.0 was taken by the filtered document.
/// 2.30.0 (ENG-1126, additive): the blocker kind `page-save-undecided` (`commit-between`); 2.29.0
/// was taken by the filtered document. 2.32.0 (ENG-78, additive): the coverage reason and
/// `commit-between` blocker kind `statement-varies-by-build`; 2.31.0 was taken by the filtered document.
/// Before 2.32.0 was released, ENG-1186 added `base-varies-by-build` and ENG-1201
/// `base-name-ambiguous`, also as both.
/// 2.34.0 (ENG-201, additive): `result.globalTriggers`, the assumption `global-triggers-not-followed` and the
/// blocker kind `global-trigger-not-followed`; 2.33.0 was taken by the filtered document.
/// Before 2.34.0 was released, ENG-1307 added `own-record-varies-by-build`, also as both.
pub const PROVE_SCHEMA_VERSION: &str = "2.34.0";

/// A filtered prove document's `schemaVersion` (agent-tasks E1, additive:
/// `payload.filter`, `payload.slice`, slice-shaped evidence rows). An
/// unfiltered document keeps [`PROVE_SCHEMA_VERSION`], byte for byte (E-5).
/// 2.11.0: V4's `result.scope` and `result.followUps`, as unfiltered.
/// 2.12.0: `volatile` (round-2 G44), as unfiltered.
/// 2.14.0: ENG-762's additions, as unfiltered 2.13.0.
/// 2.17.0: ENG-1056's blocker kind, as unfiltered 2.16.0.
/// 2.19.0: ENG-1026's coverage reason and blocker kind, as unfiltered 2.18.0.
/// 2.21.0: ENG-345's additions, as unfiltered 2.20.0.
/// 2.23.0: ENG-322's keys, as unfiltered 2.22.0.
/// 2.27.0: `assumedUnseenCode`, as unfiltered 2.26.0.
/// 2.29.0: what may be collected, as unfiltered 2.28.0.
/// 2.31.0: ENG-1126's blocker kind, as unfiltered 2.30.0.
/// 2.33.0: ENG-78's coverage reason and blocker kind, as unfiltered 2.32.0.
/// 2.35.0: ENG-201's additions, as unfiltered 2.34.0.
pub const PROVE_SLICE_SCHEMA_VERSION: &str = "2.35.0";

/// Build the DocumentEnvelope<"prove", ProvePayload> as a serde_json::Value,
/// then serialize with serialize_document_value (sorted keys, null-drop, trailing \n).
pub fn project_prove_document(args: ProveDocumentArgs<'_>) -> String {
    let ProveDocumentArgs {
        workspace_fp,
        routine_stable_id,
        routine_display,
        object_display,
        routine_anchor,
        question,
        prove_result,
        effects,
        via_callers,
        diagnostics_json,
        alsem_ver,
        deterministic,
        pointers,
        slice,
        routine_identity,
        resolved_target,
    } = args;

    // result sub-object
    let mut result_obj = serde_json::Map::new();
    result_obj.insert("answer".into(), prove_result.answer.as_str().into());
    result_obj.extend(resolved_target);

    // evidence — only when present (and non-empty)
    if let Some(ref indices) = prove_result.evidence
        && !indices.is_empty()
    {
        // Prove's own serializer (W2-2, design §4.7): the 2.x effect shape
        // another program that reads the output needs; a write resolved through a caller says
        // which (G25).
        let ev: Vec<serde_json::Value> = indices
            .iter()
            .map(|&i| {
                let mut v = evidence_value(&effects[i]);
                if let (Some(c), Some(obj)) = (via_callers.get(&i), v.as_object_mut()) {
                    obj.insert(
                        "viaCaller".into(),
                        serde_json::json!({"stableId": c.stable_id, "display": c.display}),
                    );
                }
                // G35: a group matched on the asked table shows how its code
                // reaches that table.
                if let (Some(ProveQuestion::WritesTable { table }), Some(obj)) =
                    (parse_question(question), v.as_object_mut())
                {
                    let eff = &effects[i];
                    let hit = eff.group_resource_paths.iter().find_map(|(id, path)| {
                        let display = eff
                            .group_resources
                            .iter()
                            .find(|(r, _)| r == id)
                            .map(|(_, d)| d.as_str());
                        name_or_id_matches(display, Some(id), &table).then_some((display, path))
                    });
                    match hit {
                        Some((display, Ok(path))) => {
                            obj.insert(
                                "groupPath".into(),
                                serde_json::json!({"resource": display.unwrap_or_default(), "hops": path.hops}),
                            );
                            // W2-0b (prove 2.2.0, additive): the crossing,
                            // whether the path traverses it, and the
                            // structured witness beside the string hops.
                            obj.insert("crossing".into(), path.crossing.clone().into());
                            obj.insert("throughEntryPoint".into(), path.through_entry_point.into());
                            if let Some(reason) = path.reason {
                                obj.insert("throughEntryPointReason".into(), reason.into());
                            }
                            obj.insert("groupWitness".into(), group_witness_value(path));
                        }
                        // W2-0b: no path is invented; the reason is stated.
                        Some((_, Err(none))) => {
                            obj.insert("crossing".into(), none.crossing.clone().into());
                            obj.insert("groupPathUnavailable".into(), none.reason.into());
                        }
                        None => {}
                    }
                }
                // W2-6 (2f, prove 2.3.0): a resource-less group's terminal
                // witness, for any question that cites it.
                if let (Some(w), Some(obj)) = (&effects[i].group_terminal_path, v.as_object_mut())
                {
                    match w {
                        Ok(path) => {
                            obj.insert(
                                "groupPath".into(),
                                serde_json::json!({"hops": path.hops}),
                            );
                            obj.insert("crossing".into(), path.crossing.clone().into());
                            obj.insert("throughEntryPoint".into(), path.through_entry_point.into());
                            if let Some(reason) = path.reason {
                                obj.insert("throughEntryPointReason".into(), reason.into());
                            }
                            obj.insert("groupWitness".into(), group_witness_value(path));
                        }
                        Err(none) => {
                            obj.insert("crossing".into(), none.crossing.clone().into());
                            obj.insert("groupPathUnavailable".into(), none.reason.into());
                        }
                    }
                }
                v
            })
            .collect();
        result_obj.insert("evidence".into(), serde_json::Value::Array(ev));
    }
    // Agent-tasks E1: a filtered answer's evidence is its matching sites.
    if let Some(s) = slice {
        let ev: Vec<serde_json::Value> = s
            .matching()
            .map(crate::engine::l5::prove_slice::site_value)
            .collect();
        if !ev.is_empty() {
            result_obj.insert("evidence".into(), serde_json::Value::Array(ev));
        }
        // Output validation V2 (§4.3, additive): the filter is part of the
        // verdict, and the other reachable sites are listed beside it.
        result_obj.insert("filter".into(), s.request.to_value());
        result_obj.insert(
            "otherSites".into(),
            crate::engine::l5::prove_slice::other_sites_value(s),
        );
    }

    // blockedBy — only when present (and non-empty)
    if let Some(ref blockers) = prove_result.blocked_by
        && !blockers.is_empty()
    {
        let bv: Vec<serde_json::Value> = blockers.iter().map(blocker_to_value).collect();
        result_obj.insert("blockedBy".into(), serde_json::Value::Array(bv));
    }

    let mut obligations = obligations_to_value(&prove_result.obligations);
    // W2-8 (2h, prove 2.3.0, additive): where the obligations point.
    if let (Some(m), Some(serde_json::Value::Object(o))) = (
        obligations.as_object_mut(),
        pointers.map(ObligationPointers::to_value),
    ) {
        m.extend(o);
    }
    result_obj.insert("obligations".into(), obligations);
    // B4/L16 (additive): a commit question names the commits a
    // `[CommitBehavior]` ignores or turns into an error, with why.
    if is_commit_question(question) && !prove_result.obligations.suppressed_commits.is_empty() {
        result_obj.insert(
            "suppressedCommits".into(),
            serde_json::Value::Array(
                prove_result
                    .obligations
                    .suppressed_commits
                    .iter()
                    .map(crate::engine::l5::digest_cli::suppressed_commit_value)
                    .collect(),
            ),
        );
    }
    // ENG-762 (additive); a filtered answer's are its slice's own (`armSites`).
    if slice.is_none()
        && let Some(p) = places_asked(question, &prove_result.obligations)
    {
        result_obj.insert("conditionalPlaces".into(), p.json(true));
    }
    if let Some(n) = not_checked(question, prove_result) {
        result_obj.insert("notChecked".into(), n.json());
    }
    // G24/G29: the label a KB needs for an answer that holds only in a world
    // beyond the open one.
    let o = &prove_result.obligations;
    let labels = o.assumption_labels();
    if !labels.is_empty() {
        result_obj.insert("assumptions".into(), serde_json::json!(labels));
    }
    if let Some(g) = &o.global_triggers {
        result_obj.insert("globalTriggers".into(), g.json());
    }
    // r3 E2 (additive): the publishers whose loaded subscribers keep a value
    // the evidence (or the answer) rests on, with the subscribers considered.
    if !o.flow_assumed.is_empty() {
        result_obj.insert(
            "subscriberAssumptions".into(),
            o.flow_assumed
                .iter()
                .map(|r| {
                    let k = &r.keep;
                    serde_json::json!({
                        "publisher": k.publisher,
                        "parameter": k.parameter,
                        "subscribers": k.subscribers,
                        "statement": k.statement(),
                    })
                })
                .collect(),
        );
        // r3 §7 R1 (additive): each with its universe and the sites it
        // rules out.
        result_obj.insert(
            "assumptionRecords".into(),
            o.flow_assumed
                .iter()
                .map(crate::engine::l5::literal_reach::AssumptionRecord::to_json)
                .collect(),
        );
    }

    // routine ref
    let mut routine_ref = serde_json::Map::new();
    if let Some(anch) = routine_anchor {
        let anch_val = anchor_to_json(
            anch.source_kind,
            anch.file.as_deref(),
            anch.line,
            anch.column,
            anch.excerpt.as_deref(),
        );
        routine_ref.insert("anchor".into(), anch_val);
    }
    routine_ref.insert("display".into(), routine_display.into());
    routine_ref.insert("objectDisplay".into(), object_display.into());
    routine_ref.insert("stableId".into(), routine_stable_id.into());
    routine_ref.extend(routine_identity);

    // payload
    let mut payload = serde_json::Map::new();
    payload.insert("question".into(), question.into());
    // G13 / MCP output plan 1a: every `line` in this document (anchors,
    // evidence, via-path hops) is 1-based, as `alsem graph`'s are.
    payload.insert(
        "lineBase".into(),
        crate::engine::line_base::LINE_BASE.into(),
    );
    payload.insert("result".into(), serde_json::Value::Object(result_obj));
    payload.insert("routine".into(), serde_json::Value::Object(routine_ref));
    payload.insert("workspaceFingerprint".into(), workspace_fp.into());
    if let Some(s) = slice {
        payload.insert("filter".into(), s.request.to_value());
        payload.insert(
            "slice".into(),
            crate::engine::l5::prove_slice::slice_value(s),
        );
    }

    // envelope
    let generated_at = crate::engine::gate::format_json::pinned_or_now_iso8601(deterministic);

    let mut env = serde_json::Map::new();
    env.insert("alsemVersion".into(), alsem_ver.into());
    env.insert("deterministic".into(), deterministic.into());
    env.insert("diagnostics".into(), diagnostics_json);
    env.insert("generatedAt".into(), generated_at.into());
    env.insert("kind".into(), "prove".into());
    env.insert("payload".into(), serde_json::Value::Object(payload));
    env.insert(
        "volatile".into(),
        crate::engine::result_header::volatile(deterministic),
    );
    // 1.4.0: effects' `detail.tempState` is digest's per-operation, class-
    // filtered join (#69 D4).
    // 2.0.0 (MCP output plan 1a): every `line` is 1-based (`lineBase: 1`).
    // 2.1.0 (plan 1d): evidence effects carry digest 2.1.0's group fields.
    // 2.2.0 (wave 2, W2-0b, additive): a writes-table group match's
    // `groupPath` traverses its crossing, and carries `crossing`,
    // `throughEntryPoint` and the structured `groupWitness` beside it.
    // 2.3.0 (W2-6, additive): a resource-less group's evidence (COMMIT,
    // HTTP, UI, …) carries the same fields for its own terminal witness.
    // 2.4.0 (agent tasks A, additive): the callers' context questions
    // (`callers-have-pending-writes`, `callers-intercept-errors`,
    // `callers-may-run-noninteractive`, `payload.questionScope:
    // "callers-context"`); the existing-effects questions' JSON is unchanged.
    // 2.5.0 (agent-tasks E1, additive, filtered documents only): `payload.
    // filter`, `payload.slice`, and evidence rows that are the slice's sites
    // (`evidence.{file, line}` kept); an unfiltered document stays 2.4.0.
    // 2.6.0 unfiltered / 2.7.0 filtered (output validation V3, additive; the
    // spec's "2.5.0" was already the filtered number): `payload.routine`
    // gains `qualifiedDisplay` (the one display), `signature`, `member`,
    // `selector` and `handle`; `payload.result.table` (and `tables`) for
    // `writes-table`, `payload.result.event` for `publishes-event`.
    // 2.8.0 unfiltered / 2.9.0 filtered (output validation V2, additive;
    // the spec's "2.5.0" and "2.6.0" were taken by E1 and V3): the callers'
    // context result gains `establishedWitnesses`, `candidateWitnesses`
    // (`{count, byTier}`) and each evidence row `pathTier` (the §8.1 word
    // beside the legacy `tier`); a filtered result gains `result.filter`
    // and `result.otherSites[]`.
    // 2.11.0 unfiltered / 2.12.0 filtered (round-2 output validation W4,
    // additive): `volatile` beside `deterministic` (G44); a routine's
    // `objectDisplay` and the resolved table's display names go through the
    // one formatter (G41).
    let version = if slice.is_some() {
        PROVE_SLICE_SCHEMA_VERSION
    } else {
        PROVE_SCHEMA_VERSION
    };
    env.insert("schemaVersion".into(), version.into());

    // §9.8 (F78): every location says what it is.
    let mut env = serde_json::Value::Object(env);
    crate::engine::result_header::tag_location_roles(&mut env);
    serialize_document_value(env)
}

// ---------------------------------------------------------------------------
// Human formatter (formatProveHuman)
// ---------------------------------------------------------------------------

/// What the human answer needs to print paths (W2-6): the model joins and
/// the root's stable id. `None` for the no-root document.
pub struct HumanPaths<'c, 'm> {
    pub cx: &'c crate::engine::l5::routine_rollup::RollupCx<'m>,
    pub root: &'c str,
    /// W2-8: where the obligations point.
    pub pointers: &'c ObligationPointers,
    /// `--detail`: every blocker, not the first few per kind.
    pub detail: bool,
    /// `--surface` and `--single-app` (output validation §6.1): the words and
    /// scope of every follow-up.
    pub fcx: crate::engine::follow_up::Cx,
}

impl HumanPaths<'_, '_> {
    /// The root's selector (the follow-ups' `routine`).
    fn selector(&self) -> String {
        self.cx.names.selector(self.root)
    }
}

/// `detail` in `surface`'s words, for prove's fold notes.
fn detail_words(fcx: Option<crate::engine::follow_up::Cx>) -> &'static str {
    crate::engine::follow_up::input(
        fcx.map(|c| c.surface).unwrap_or_default(),
        crate::engine::follow_up::Input::Detail,
    )
}

/// A group's `boundary` (`Codeunit X Y::A`, the unquoted matching key the
/// effect keeps) in the one display, the object name quoted where it needs
/// it (`Codeunit "X Y"::A`, round-3 m04).
/// A shape it does not know (a quoted member, no `::`) is left as it is.
fn quoted_boundary(b: &str) -> String {
    // A chain of crossings is `X::A, Table Y::OnInsert`: each part alone.
    let one = |p: &str| -> Option<String> {
        let (ty, rest) = p.split_once(' ')?;
        let (name, routine) = rest.rsplit_once("::")?;
        (!name.contains('"') && !name.contains("::")).then(|| {
            crate::engine::l4::effect_query_cli::owner_qualified(
                &crate::engine::l4::effect_query_cli::object_display(ty, name),
                routine,
            )
        })
    };
    b.split(", ")
        .map(one)
        .collect::<Option<Vec<_>>>()
        .map_or_else(|| b.to_string(), |parts| parts.join(", "))
}

/// What prove's four header lines need beyond the answer's own lines
/// (output validation §5.2).
pub(crate) struct ProveHeaderCx {
    pub fcx: crate::engine::follow_up::Cx,
    /// The dependencies' rows (`dependencies: N apps`, and those not loaded).
    pub deps: Vec<serde_json::Value>,
    pub detail: bool,
    /// The root's selector, for the follow-ups (`None`: no root resolved).
    pub selector: Option<String>,
    pub question: String,
    /// No routine resolved: `answer: no answer — <why>`, `not analyzed`.
    pub no_answer: Option<String>,
}

/// A prove answer as the header's four lines and its body (output
/// validation §5.2): the renderers (existing effects, filtered, callers'
/// context) print their routine line, `question:`, `answer:`, analysis,
/// `assumptions:` and `limits:` lines; those become the header, every other
/// line stays in the body, in order. The routine line is `--- <display> ---`.
/// Returns the text and the header it printed (`None`: the text had no routine
/// line), for `result.scope`.
pub(crate) fn header_and_body(
    text: &str,
    hc: &ProveHeaderCx,
) -> (String, Option<crate::engine::result_header::Header>) {
    use crate::engine::follow_up::{FollowUp, Input, Tool};
    use crate::engine::result_header::{Analysis, Header, dependencies_clause};
    let mut routine = String::new();
    let mut question = hc.question.clone();
    let mut scope_words = String::new();
    let mut answer = String::new();
    let mut analysis = Analysis::Complete;
    let mut assumptions: Vec<String> = Vec::new();
    let mut limits: Vec<String> = Vec::new();
    let mut body: Vec<String> = Vec::new();
    let mut gaps_follow_up = false;
    let mut folded = false;
    let mut tops: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(r) = line
            .strip_prefix("--- ")
            .and_then(|l| l.strip_suffix(" ---"))
            .filter(|_| routine.is_empty())
        {
            routine = r.to_string();
        } else if let Some(q) = line.strip_prefix("  question: ") {
            match q.split_once(" — ") {
                Some((q, s)) => {
                    question = q.to_string();
                    scope_words = s.to_string();
                }
                None => question = q.to_string(),
            }
        } else if let Some(a) = line.strip_prefix("  answer:   ") {
            answer = a.to_string();
        } else if let Some(rest) = line
            .strip_prefix("  analysis complete")
            .map(|r| (true, r))
            .or_else(|| line.strip_prefix("  analysis partial").map(|r| (false, r)))
        {
            let (complete, rest) = rest;
            let mut parts = rest.split("; ");
            let first = parts.next().unwrap_or("");
            let reasons: Vec<String> = first
                .strip_prefix(" — ")
                .map(|p| vec![p.to_string()])
                .unwrap_or_default();
            analysis = Analysis::of(complete, reasons);
            for p in parts {
                if let Some(top) = p.strip_prefix("top: ") {
                    tops.push(format!("  top callees not resolved: {top}"));
                } else if let Some(top) = p.strip_prefix("top open world: ") {
                    tops.push(format!("  top interface dispatch (open world): {top}"));
                } else if p.starts_with("alsem explain lists") {
                    gaps_follow_up = true;
                }
            }
        } else if let Some(a) = line.strip_prefix("  assumptions: ") {
            assumptions.push(a.to_string());
        } else if let Some(l) = line.strip_prefix("  limits: ") {
            if l != "none" {
                limits.extend(l.split("; ").map(str::to_string));
            }
        } else {
            // Round-2 G25: the header counts the stopped paths; the
            // `stopped:` line below says where (one copy of the line).
            if let Some(s) = line.strip_prefix("  stopped: ") {
                let n: usize = s
                    .split("; ")
                    .filter_map(|p| p.split(' ').next()?.replace(',', "").parse::<usize>().ok())
                    .sum();
                let paths = if n == 1 { "path" } else { "paths" };
                analysis = analysis.and(Analysis::Partial(vec![format!(
                    "{} {paths} stopped; stopped: says where",
                    crate::engine::l5::routine_rollup::thousands(n)
                )]));
            }
            if line.contains(" lists every one") || line.contains(" lists them") {
                folded = true;
            }
            body.push(line.to_string());
        }
    }
    if routine.is_empty() {
        return (text.to_string(), None);
    }
    // Round-2 G31: a top-callees line prints only when it adds to the
    // blocker list (some callee it names is not on a body line already).
    // r3 H2(a): a `yes` leads with what decides it; the unresolved lists do
    // not change it (the header keeps `analysis partial` and its counts).
    if answer.starts_with("yes") {
        tops.clear();
    }
    for t in tops {
        let names = t.split_once(": ").map_or("", |(_, r)| r);
        let adds = names.split(", ").any(|c| {
            let callee = c.rsplit_once(" ×").map_or(c, |(n, _)| n);
            !body.iter().any(|l| l.contains(callee))
        });
        if adds {
            body.push(t);
        }
    }
    let mut h = Header::new(
        "prove",
        format!("{routine} {question}"),
        hc.fcx.single_app,
        &hc.deps,
    );
    h.answer = answer;
    h.analysis = analysis;
    if let Some(why) = &hc.no_answer {
        h.answer = format!("no answer — {why}");
        h.analysis = Analysis::NotAnalyzed("no routine resolved".to_string());
    }
    h.assumptions = assumptions;
    h.limits.extend(limits);
    let mut scope = Vec::new();
    if !scope_words.is_empty() {
        scope.push(scope_words);
    }
    scope.push(dependencies_clause(&hc.deps));
    h.scope = scope.join("; ");
    let s = hc.fcx.surface;
    if folded && !hc.detail {
        h.more.push(format!(
            "{} lists every blocker and row",
            Input::Detail.on(s)
        ));
    }
    h.more.push(format!(
        "{} for every evidence row and its hops",
        Input::FormatJson.on(s)
    ));
    // Trailing blank lines of the body are the answer's own end.
    while body.last().is_some_and(String::is_empty) {
        body.pop();
    }
    if gaps_follow_up && let Some(sel) = &hc.selector {
        let f = FollowUp::new(Tool::Explain, hc.fcx, "lists the workspace ones under gaps")
            .arg("routines", vec![sel.clone()]);
        body.push(format!("  next: {} — {}", f.text(s), f.why));
    }
    let mut out = h.human();
    for l in body {
        out.push_str(&l);
        out.push('\n');
    }
    (out, Some(h))
}

/// The follow-ups a prove answer names (§6.1), for its JSON `followUps`:
/// the `re-analysis under an assumption:` call of an `unknown` (conditional),
/// and explain for the workspace gaps.
pub(crate) fn effect_follow_ups(
    hc: &ProveHeaderCx,
    result: &ProveResult,
    pointers: Option<&ObligationPointers>,
) -> Vec<crate::engine::follow_up::FollowUp> {
    use crate::engine::follow_up::{FollowUp, Tool};
    let mut out = Vec::new();
    let Some(sel) = &hc.selector else {
        return out;
    };
    let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
    if result.answer == ProveAnswer::Unknown
        && blockers.iter().any(|b| b.kind == "open-world-dispatch")
        && result.obligations.world != World::Closed
    {
        out.push(closed_world_follow_up(hc.fcx, sel, &hc.question));
    }
    if pointers.is_some_and(|p| {
        !p.top_callees.is_empty() && p.workspace_unresolved + p.workspace_open_world > 0
    }) {
        out.push(
            FollowUp::new(Tool::Explain, hc.fcx, "lists the workspace ones under gaps")
                .arg("routines", vec![sel.clone()]),
        );
    }
    out
}

/// The `closedWorld: true` re-analysis of an existing-effects question.
fn closed_world_follow_up(
    fcx: crate::engine::follow_up::Cx,
    selector: &str,
    question: &str,
) -> crate::engine::follow_up::FollowUp {
    crate::engine::follow_up::FollowUp::prove(
        fcx,
        selector,
        question,
        "removes the open-world interface blockers, only if the deployment has no other \
         implementations of these interfaces",
    )
    .arg("closedWorld", true)
    .conditional()
}

pub fn format_prove_human(
    routine_display: &str,
    object_display: &str,
    question: &str,
    prove_result: &ProveResult,
    effects: &[DigestEffectFull],
    paths: Option<&HumanPaths<'_, '_>>,
) -> String {
    use crate::engine::l5::routine_rollup::{is_group, no_path_reason, plural};
    let mut lines: Vec<String> = Vec::new();

    // Routine header: the one display (V3 §2.1) when the root is known.
    let routine_header = match paths {
        Some(p) => {
            p.cx.names
                .display_with(p.root, true)
                .unwrap_or_else(|| owner_qualified(object_display, routine_display))
        }
        None => owner_qualified(object_display, routine_display),
    };
    lines.push(format!("--- {} ---", routine_header));
    // Agent-tasks §5: the six older questions are about the routine's
    // EXISTING effects; the callers' context ones say so on their own line.
    if crate::engine::l5::callers_context::CallersQuestion::parse(question).is_some() {
        lines.push(format!(
            "  question: {question} — callers' context (not about the routine's own effects)"
        ));
    } else {
        lines.push(format!(
            "  question: {question} — existing effects (what the routine and its callees \
             already do)"
        ));
    }
    // W2-8 (R3e): prove's own answer is authoritative. An `unknown` with no
    // evidence is an absence the obligations block: say so; `yes` and `no`
    // print bare, `no` followed by its coverage and assumptions below.
    let no_evidence = prove_result.evidence.as_ref().is_none_or(Vec::is_empty);
    let blockers: &[ProveBlocker] = prove_result.blocked_by.as_deref().unwrap_or(&[]);
    let kinds = blocker_kind_counts(blockers);
    let answer_line = lines.len();
    lines.push(match &prove_result.answer {
        // (`paths` is `None` only for the no-root document: nothing was
        // looked at there.) Output validation V2 (§8.1): an `unknown` names
        // its blockers in the negative-certainty form, never softened.
        // ENG-251: with a blocker the answer leads with it and never says "no matching effect was found": a reader
        // skimming the line took that for "all clear" while the blocker (an unresolved write's table) could be one.
        ProveAnswer::Unknown if paths.is_some() && !kinds.is_empty() => format!(
            "  answer:   unknown — blocked by: {}; {}",
            named_kinds(&kinds, 3),
            if no_evidence {
                "any of these could be or hide a matching effect"
            } else {
                "matching effects exist, none established on every success path"
            }
        ),
        ProveAnswer::Unknown if no_evidence && paths.is_some() => {
            "  answer:   unknown — no matching effect was found in the analyzed cone".to_string()
        }
        // r3 H3: an existing-effects `no` (a may question: no site and every
        // obligation clear) prints the one negative form.
        ProveAnswer::No
            if paths.is_some()
                && let Some(site) = effect_site_noun(question) =>
        {
            // B7 review: a `no` that left errors out as caught says so in
            // the headline, not only on the caught line below.
            // ENG-22: a checked run's own error that is not raised (no
            // write may be pending at the run) is counted apart.
            let unraised = caught_rows(effects, caught_types(question))
                .filter(|e| {
                    caught_at(e)
                        .is_some_and(|a| a.kind == crate::engine::l5::traps::TrapKind::RunCheck)
                })
                .count();
            // ENG-10: so is a try call's refusal error nothing inside it raises.
            let unrefused = caught_rows(effects, caught_types(question))
                .filter(|e| {
                    caught_at(e)
                        .is_some_and(|a| a.kind == crate::engine::l5::traps::TrapKind::TryRefusal)
                })
                .count();
            let caught = caught_count(effects, caught_types(question)) - unraised - unrefused;
            let mut left_out: Vec<String> = Vec::new();
            if caught > 0 {
                // The checked runs' and try calls' own errors are never of this kind.
                let some = caught_rows(effects, caught_types(question))
                    .filter(|e| is_call_may_raise(e))
                    .count();
                left_out.push(format!(
                    "{} {}",
                    crate::engine::l5::routine_rollup::plural_some(
                        caught,
                        some,
                        "error site",
                        "error sites"
                    ),
                    crate::engine::l5::traps::caught_words(
                        caught_rows(effects, caught_types(question))
                            .filter_map(|e| e.flow_notes.as_deref()?.collected_above.as_ref())
                            .min()
                    )
                ));
            }
            if unraised > 0 {
                left_out.push(format!(
                    "{} not raised (no write may be pending at the run)",
                    crate::engine::l5::routine_rollup::plural(
                        unraised,
                        "checked Codeunit.Run's own error",
                        "checked Codeunit.Runs' own errors"
                    )
                ));
            }
            if unrefused > 0 {
                left_out.push(format!(
                    "{} not raised (nothing inside the try call may write)",
                    crate::engine::l5::routine_rollup::plural(
                        unrefused,
                        "try call's write-refusal error",
                        "try calls' write-refusal errors"
                    )
                ));
            }
            if left_out.is_empty() {
                negative_answer(&site)
            } else {
                format!(
                    "  answer:   no — no {site} escapes the routine; {} (every candidate \
                     decided; {})",
                    left_out.join("; "),
                    crate::engine::l5::prove_slice::STATIC_LABEL
                )
            }
        }
        a => format!("  answer:   {}", a.as_str()),
    });
    // B4/L16: the commits a `[CommitBehavior]` ignores or turns into an
    // error are no commit; a commit answer says so and why.
    if is_commit_question(question) {
        for s in &prove_result.obligations.suppressed_commits {
            lines.push(format!(
                "  commit behavior: {}",
                crate::engine::l5::digest_cli::suppressed_commit_words(s)
            ));
        }
    }
    // §4.4 (F19, F21): on `unknown`, the plain reading, what the answer does
    // not establish, and every input that removes a blocker kind.
    if prove_result.answer == ProveAnswer::Unknown
        && let Some(p) = paths
    {
        lines.extend(unknown_lines(
            question,
            &kinds,
            no_evidence,
            &prove_result.obligations,
            p,
        ));
    }

    let asked_table = match parse_question(question) {
        Some(ProveQuestion::WritesTable { table }) => Some(table),
        _ => None,
    };
    // Evidence (W2-6, design §4.7): where each effect sits, and the path to it
    // (prefix and terminal of one witness, never invented).
    let evidence_start = lines.len();
    if let Some(ref indices) = prove_result.evidence
        && !indices.is_empty()
    {
        lines.push(format!(
            "  evidence: {}",
            plural(indices.len(), "effect", "effects")
        ));
        // MCP output step 2: by default one witnessed row per effect type
        // (its shortest path), then at most `FOLDED_ROWS` more as locations,
        // then a count; `--detail` prints every row with its path.
        let detail = paths.is_none_or(|p| p.detail);
        let path_len = |i: usize| -> usize {
            let e = &effects[i];
            e.via_paths
                .iter()
                .filter(|v| !v.is_empty())
                .map(Vec::len)
                .min()
                .or_else(|| {
                    e.group_terminal_path
                        .as_ref()?
                        .as_ref()
                        .ok()
                        .map(|w| w.steps.len())
                })
                .unwrap_or(usize::MAX)
        };
        // Round 2 G16: workspace sites before dependency ones, for the
        // witnessed row (then the shortest path) and the folded rows alike.
        // Rank: 0 a workspace site of the effect itself, 1 an effect beyond
        // a dependency call entered from workspace code (the effect is in
        // dependency code), 2 a dependency site.
        let in_dependency = |i: usize| -> u8 {
            let ws = effects[i]
                .evidence
                .file
                .as_deref()
                .is_some_and(|f| f.starts_with("ws:"));
            match (ws, is_group(&effects[i])) {
                (true, false) => 0,
                (true, true) => 1,
                (false, _) => 2,
            }
        };
        // r3 H2(b): among the witnesses still eligible after the literal
        // analysis (the evidence holds no literal-unreachable row), workspace
        // sites first, then the least restrictive condition (unconditional
        // before conditional; a condition not resolved last), then the
        // shortest path.
        let condition_rank = |i: usize| -> u32 {
            crate::engine::l5::conditionality::rank(effects[i].conditionality).unwrap_or(u32::MAX)
        };
        let witness_key = |i: usize| (in_dependency(i), condition_rank(i), path_len(i));
        // Rows in witness order (a stable sort: ties keep the input order);
        // each type's witness is its first row.
        let mut ordered: Vec<usize> = indices.clone();
        ordered.sort_by_key(|&i| witness_key(i));
        let mut witnessed: BTreeMap<&str, usize> = BTreeMap::new();
        for &i in &ordered {
            witnessed
                .entry(effects[i].effect_type.as_str())
                .or_insert(i);
        }
        // Where a row's own anchor is.
        let at_of = |eff: &DigestEffectFull| -> String {
            match (&eff.evidence.file, eff.evidence.line) {
                (Some(f), Some(l)) => match paths {
                    Some(p) => p.cx.location(f, l),
                    None => format!("{f}:{}", shown(l)),
                },
                (Some(f), None) => f.clone(),
                _ => "no position kept".to_string(),
            }
        };
        // Round-3 m04, r3 H2(c): a group's witness ends at an operation in
        // dependency code; every row names it and where it is, never only
        // the dependency entry.
        // r3 §7 R3: the witness a group row prints (the asked table's), so
        // its terminal operation and site are the printed path's.
        let terminal_of = |eff: &DigestEffectFull| -> Option<(String, String)> {
            let p = paths?;
            if !is_group(eff) {
                return None;
            }
            let w = printed_witness(eff, asked_table.as_deref())?
                .as_ref()
                .ok()?;
            let kind =
                p.cx.terminal_kind(&w.terminal.operation_id, &eff.effect_type)
                    .to_string();
            let loc = match (&w.terminal.file, w.terminal.line) {
                (Some(f), Some(l)) => format!("at {}, ", p.cx.location(f, l)),
                _ => String::new(),
            };
            Some((kind, loc))
        };
        // A row's place: its anchor, or for a group its terminal site, the
        // boundary it is beyond and where workspace code enters it.
        let place_of = |eff: &DigestEffectFull| -> String {
            let at = at_of(eff);
            match eff.detail.iter().find(|(k, _)| k == "boundary") {
                Some((_, b)) if is_group(eff) => format!(
                    "{}beyond {}, entered at {at}",
                    terminal_of(eff).map_or(String::new(), |(_, loc)| loc),
                    quoted_boundary(b)
                ),
                _ => format!("at {at}"),
            }
        };
        // The operation a row names: an implicit error names its operation
        // (G17), a group's its terminal one; else the effect type.
        let what_of = |eff: &DigestEffectFull| -> String {
            // B4/L16: a commit a `[CommitBehavior]` turns into an error.
            if let Some((_, why)) = eff.detail.iter().find(|(k, _)| k == "commitBehavior") {
                return format!("COMMIT (an error: {why})");
            }
            // ENG-09: a checked run's own commit, anchored at the run.
            if crate::engine::l5::digest_cli::is_run_commit_row(eff) {
                return crate::engine::l5::digest_cli::RUN_COMMIT_LABEL.to_string();
            }
            // ENG-22: the error a checked run raises itself.
            if crate::engine::l5::digest_cli::is_run_error_row(&eff.effect_type, &eff.detail) {
                return crate::engine::l5::digest_cli::RUN_ERROR_LABEL.to_string();
            }
            // ENG-10: the error a try call raises when a write inside it is refused.
            if crate::engine::l5::digest_cli::is_try_refusal_row(&eff.effect_type, &eff.detail) {
                return crate::engine::l5::digest_cli::TRY_REFUSAL_LABEL.to_string();
            }
            // ENG-482: the error BC raises at a `Truncate`.
            if let Some(l) =
                crate::engine::l5::digest_cli::error_marker_label(&eff.effect_type, &eff.detail)
            {
                return l.to_string();
            }
            match (eff.effect_type.as_str(), paths) {
                ("ERROR_IMPLICIT", Some(p)) => {
                    let terminal = terminal_of(eff)
                        .map(|(k, _)| k)
                        .filter(|k| *k != eff.effect_type);
                    terminal
                        .or_else(|| {
                            eff.origin_operation_ids
                                .iter()
                                .find_map(|o| p.cx.op_kind(o))
                                .map(str::to_string)
                        })
                        .map_or_else(
                            || eff.effect_type.clone(),
                            |k| format!("{k} (implicit error)"),
                        )
                }
                _ => eff.effect_type.clone(),
            }
        };
        // r3 E2 + H2: a replayed route's guards decide the short condition
        // text; the class label only when no route was replayed.
        // r3 §7 R5: the form explain and digest print too.
        // A group row's are its printed witness's.
        let notes_of =
            |eff: &DigestEffectFull| -> Option<crate::engine::l5::literal_reach::FlowNotes> {
                is_group(eff)
                    .then(|| witness_notes(printed_witness(eff, asked_table.as_deref())))
                    .flatten()
                    .or_else(|| eff.flow_notes.as_deref().cloned())
            };
        let cond_of =
            |eff: &DigestEffectFull| -> String { condition_words_of(eff, notes_of(eff).as_ref()) };
        // Round 2 G16: a `yes` names its first witness's site and condition
        // on the answer line.
        if prove_result.answer == ProveAnswer::Yes
            && let Some(&first) = witnessed.values().min_by_key(|&&i| witness_key(i))
        {
            let eff = &effects[first];
            let place = place_of(eff);
            let more = if indices.len() > 1 {
                format!(
                    ", and {} more",
                    crate::engine::l5::routine_rollup::thousands(indices.len() - 1)
                )
            } else {
                String::new()
            };
            let what = what_of(eff);
            let cond = cond_of(eff);
            lines[answer_line] = format!("  answer:   yes — {what} {place} ({cond}){more}");
        }
        // Per type: the folded rows' places, and how many more.
        let mut folded: BTreeMap<&str, (Vec<String>, usize)> = BTreeMap::new();
        // r3 §7 R5: a row whose route's guards are the previous row's says
        // so (two rows through one entry share their guards), counted so no
        // two lines are the same.
        let mut last_guards: Option<(String, usize)> = None;
        let mut guards_line = |g: String| -> String {
            match &mut last_guards {
                Some((was, n)) if *was == g => {
                    *n += 1;
                    format!(
                        "      condition: the same guards as the row above ({n} rows with them)"
                    )
                }
                _ => {
                    let line = format!("      condition: {g}");
                    last_guards = Some((g, 1));
                    line
                }
            }
        };
        for &i in &ordered {
            let eff = &effects[i];
            let t = eff.effect_type.as_str();
            if !detail && witnessed.get(t) != Some(&i) {
                let (listed, hidden) = folded.entry(t).or_default();
                if listed.len() >= FOLDED_ROWS {
                    *hidden += 1;
                    continue;
                }
            }
            let full = detail || witnessed.get(t) == Some(&i);
            let group = is_group(eff);
            let what = what_of(eff);
            let named = what != eff.effect_type;
            if !full {
                // A folded row: its operation (when it names one), place and
                // conditionality, no path.
                let place = if named {
                    format!("{what} {}", place_of(eff))
                } else {
                    place_of(eff)
                };
                let notes = notes_of(eff);
                folded.entry(t).or_default().0.push(
                    if eff.conditionality != "unknown"
                        || notes.as_ref().is_some_and(|n| n.guards.is_some())
                    {
                        format!("{place} ({})", condition_words_of(eff, notes.as_ref()))
                    } else {
                        place
                    },
                );
                continue;
            }
            // Round 2 G17: an implicit error names its operation, c27's form
            // (`Get (implicit error) at …:50 (in a loop)`); r3 H2(c): a
            // group's too, with its terminal site before the boundary.
            if named {
                lines.push(format!("    {what} {} ({})", place_of(eff), cond_of(eff)));
                // r3 E2: the route's guards, evaluated or not.
                if let Some(g) = route_guards_text_of(notes_of(eff).as_ref()) {
                    lines.push(guards_line(g));
                }
            } else {
                lines.push(format!("    [{}] {}", eff.effect_type, place_of(eff)));
                // B6: an operation the platform performs says why.
                if let Some(reason) = paths.and_then(|p| p.cx.platform_reason(eff)) {
                    lines.push(format!("      platform: {reason}"));
                }
                // r3 E2: the route's guards, evaluated or not; r3 H2(d): the
                // class label's `condition:` form only when no route was
                // replayed.
                if let Some(g) = route_guards_text_of(notes_of(eff).as_ref()) {
                    lines.push(guards_line(g));
                } else if eff.conditionality != "unknown" {
                    lines.push(format!(
                        "      condition: {}",
                        crate::engine::vocab::condition_line(eff.conditionality)
                    ));
                }
                // B7/L23 + L30: the route's traps and error collection (the
                // class label above is the site's own condition).
                if let Some(t) = trap_words(notes_of(eff).as_ref()) {
                    lines.push(format!("      on the routes: {t}"));
                }
            }
            let Some(p) = paths else {
                continue;
            };
            let witness = if group {
                printed_witness(eff, asked_table.as_deref())
            } else {
                None
            };
            match witness {
                Some(Ok(w)) => lines.push(format!(
                    "      path: {}",
                    p.cx.witness_line(
                        p.root,
                        w,
                        None,
                        p.cx.terminal_kind(&w.terminal.operation_id, &eff.effect_type)
                    )
                )),
                Some(Err(n)) => {
                    lines.push(format!("      no path kept: {}", no_path_reason(n.reason)))
                }
                None if !group => {
                    if let Some(v) = eff
                        .via_paths
                        .iter()
                        .filter(|v| !v.is_empty())
                        .min_by_key(|v| v.len())
                    {
                        lines.push(format!("      path: {}", p.cx.path_line(p.root, v)));
                    } else {
                        // Final CDO review, item 2: the searched witness of
                        // a row whose listed paths cannot run, or why none.
                        match &eff.own_path {
                            Some(Ok(w)) => {
                                let mut s = p.cx.own_path_line(p.root, w);
                                // Path and anchor of one witness: say where
                                // it ends when that is another of the row's
                                // operations.
                                if (&w.terminal.file, w.terminal.line)
                                    != (&eff.evidence.file, eff.evidence.line)
                                    && let (Some(f), Some(l)) = (&w.terminal.file, w.terminal.line)
                                {
                                    s.push_str(&format!(" (ends at {})", p.cx.location(f, l)));
                                }
                                lines.push(format!("      path: {s}"));
                            }
                            Some(Err(n)) => lines
                                .push(format!("      no path kept: {}", no_path_reason(n.reason))),
                            None => {}
                        }
                    }
                }
                None => {}
            }
        }
        for (t, (listed, hidden)) in &folded {
            // The type's full count beside its fold (T-W2-3).
            let total = indices
                .iter()
                .filter(|&&i| effects[i].effect_type == *t)
                .count();
            let more = if *hidden > 0 {
                format!("; … +{hidden} rows; {total} rows of this type in all")
            } else {
                String::new()
            };
            lines.push(format!(
                "    also [{t}]: {}{more} ({} lists every row with its path)",
                listed.join("; "),
                detail_words(paths.map(|p| p.fcx))
            ));
        }
    }
    // Output validation §7.5 (F45): a run of hops several evidence paths
    // share prints once, under a segment id.
    let evidence = lines.split_off(evidence_start);
    lines.extend(crate::engine::path_segments::segment(evidence));

    // B7/L23: the errors a definite trap catches on every route, counted
    // and the first one placed (they are no evidence).
    if let Some(line) = caught_line(effects, caught_types(question)) {
        lines.push(line);
    }
    if let Some(p) = paths
        && let Some(places) = places_asked(question, &prove_result.obligations)
    {
        lines.extend(crate::engine::l5::routine_rollup::place_lines(
            &places, p.cx, true, "",
        ));
    }

    // Round 2 G17: on `throws-error`, the root's own TryFunction
    // declaration (printed only when it is one) and the follow-up that asks
    // whether a caller traps the error.
    if matches!(parse_question(question), Some(ProveQuestion::ThrowsError))
        && prove_result.answer != ProveAnswer::No
        && let Some(p) = paths
    {
        let try_function =
            p.cx.model
                .workspace
                .routines
                .iter()
                .filter(|r| r.stable_routine_id == p.root)
                .any(|r| {
                    crate::program::attributes::find_attribute(&r.attributes_parsed, "TryFunction")
                        .is_some()
                });
        if try_function {
            lines.push(
                "  declared TryFunction; interception depends on how the caller invokes it (an \
                 error still propagates when the caller ignores the Boolean result)"
                    .to_string(),
            );
        }
        // r3 §7 R5: a subscriber's error stops its publisher only if it
        // escapes the dispatch. An isolated event catches it (Microsoft
        // Learn, "Isolated events in AL"), except with a write pending in the
        // raising transaction or during an install or upgrade. For a normal
        // event it is not established here: whether it escapes depends on
        // the publisher's callers (callers-intercept-errors asks that).
        let publishers = subscribed_publishers(p.cx, p.root);
        let (isolated, normal): (Vec<_>, Vec<_>) = publishers.into_iter().partition(|(_, i, _)| *i);
        let (isolated, some_builds): (Vec<_>, Vec<_>) =
            isolated.into_iter().partition(|(_, _, every)| *every);
        if !normal.is_empty() {
            let names: Vec<String> = normal.into_iter().map(|(n, _, _)| n).collect();
            lines.push(format!(
                "  whether it escapes {}: not established",
                names.join(", ")
            ));
        }
        // Engine limits B2: an event isolated in some builds only.
        if !some_builds.is_empty() {
            let names: Vec<String> = some_builds.into_iter().map(|(n, _, _)| n).collect();
            lines.push(format!(
                "  whether it escapes {}: not established (the event is isolated in some \
                 builds only; where it is, an error escapes only with a write pending in the \
                 raising transaction or during an install or upgrade)",
                names.join(", ")
            ));
        }
        if !isolated.is_empty() {
            let names: Vec<String> = isolated.into_iter().map(|(n, _, _)| n).collect();
            lines.push(format!(
                "  whether it escapes {}: no, unless the raising transaction has a write \
                 pending or an extension is being installed or upgraded (an isolated event \
                 runs each subscriber in a transaction of its own; an error rolls back the \
                 subscriber's database changes and the publisher goes on)",
                names.join(", ")
            ));
        }
        let f = crate::engine::follow_up::FollowUp::prove(
            p.fcx,
            &p.selector(),
            "callers-intercept-errors",
            "whether a caller traps it",
        );
        lines.push(format!(
            "  whether a caller traps it: {}",
            f.text(p.fcx.surface)
        ));
    }

    // Blockers
    if let Some(ref blockers) = prove_result.blocked_by
        && !blockers.is_empty()
    {
        lines.extend(blocker_lines(
            blockers,
            paths.is_some_and(|p| p.detail),
            paths.map(|p| p.fcx),
        ));
    }
    // Round-4 literal routes: said once, blockers or not.
    if let Some(l) = literal_dead_sites_line(prove_result.obligations.literal_dead_sites) {
        lines.push(l);
    }
    if let Some(l) = literal_narrowed_sites_line(prove_result.obligations.literal_narrowed_sites) {
        lines.push(l);
    }

    // W2-8 (2h, design §3.7, §4.7): coverage, assumptions and limits, always
    // visible; the answer above is prove's own and is never qualified here.
    lines.extend(coverage_lines(
        &prove_result.obligations,
        paths.map(|p| p.pointers),
        not_checked(question, prove_result),
    ));
    say_except(&mut lines, &prove_result.obligations);

    lines.push(String::new());
    lines.join("\n")
}

/// The blocker kinds of an answer in the §8.1 words with their counts,
/// largest first (ties by word): `[(key, words, count)]`.
fn blocker_kind_counts(blockers: &[ProveBlocker]) -> Vec<(&'static str, String, usize)> {
    let mut by: BTreeMap<&'static str, usize> = BTreeMap::new();
    for b in blockers {
        *by.entry(b.kind).or_default() += 1;
    }
    let mut v: Vec<(&'static str, String, usize)> = by
        .into_iter()
        .map(|(k, n)| (k, crate::engine::vocab::blocker(k), n))
        .collect();
    v.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)));
    v
}

/// At most `cap` blocker kinds named with their counts, the rest counted.
fn named_kinds(kinds: &[(&'static str, String, usize)], cap: usize) -> String {
    let mut s = kinds
        .iter()
        .take(cap)
        .map(|(_, w, n)| format!("{w} {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    if kinds.len() > cap {
        let more = kinds.len() - cap;
        s.push_str(&format!(
            ", and {more} more {}",
            if more == 1 { "kind" } else { "kinds" }
        ));
    }
    s
}

/// What an existing-effects `unknown` does not establish (§4.4), in the
/// question's terms.
/// r3 H3: the site a may question's `no` names (`COMMIT site`, `error site`,
/// …); `None` for the must question and the callers' context ones, which
/// keep their own subject.
fn effect_site_noun(question: &str) -> Option<String> {
    Some(match parse_question(question)? {
        ProveQuestion::MayCommit => "COMMIT site".to_string(),
        ProveQuestion::ReachesUi => "UI site".to_string(),
        ProveQuestion::ThrowsError => "error site".to_string(),
        ProveQuestion::WritesTable { table } => format!("write site on {table}"),
        ProveQuestion::PublishesEvent { event } => format!("site raising {event}"),
        ProveQuestion::CommitsOnSuccessPath => return None,
    })
}

/// B4/L16: a question about the routine's commits (`may-commit`,
/// `commits-on-success-path`), whose answer names the commits a
/// `[CommitBehavior]` ignores or turns into an error.
fn is_commit_question(question: &str) -> bool {
    matches!(
        parse_question(question),
        Some(ProveQuestion::MayCommit | ProveQuestion::CommitsOnSuccessPath)
    )
}

/// r3 H3: the one negative form of an effect question, `no — no <effect>
/// site in the analyzed cone (every candidate decided; …)`. Only a `no`
/// prints it: an answer with blockers stays `unknown`.
fn negative_answer(site: &str) -> String {
    format!(
        "  answer:   no — no {site} in the analyzed cone (every candidate decided; {})",
        crate::engine::l5::prove_slice::STATIC_LABEL
    )
}

fn not_established_effect(question: &str) -> String {
    match parse_question(question) {
        Some(ProveQuestion::MayCommit) => "that it never commits".to_string(),
        Some(ProveQuestion::CommitsOnSuccessPath) => {
            "that it commits on every success path, or that it never does".to_string()
        }
        Some(ProveQuestion::ReachesUi) => "that it never shows UI".to_string(),
        Some(ProveQuestion::ThrowsError) => "that it never raises an error".to_string(),
        Some(ProveQuestion::WritesTable { table }) => format!("that it never writes {table}"),
        Some(ProveQuestion::PublishesEvent { event }) => format!("that it never raises {event}"),
        None => "the asked conclusion".to_string(),
    }
}

/// The lines after an existing-effects `unknown` (§4.4): the plain reading,
/// `not established:`, and `re-analysis under an assumption:` for every
/// input that removes a blocker kind (`closedWorld: true` removes the
/// open-world interface dispatches), with what it removes and what stays.
fn unknown_lines(
    question: &str,
    kinds: &[(&'static str, String, usize)],
    no_evidence: bool,
    o: &ProveObligations,
    p: &HumanPaths<'_, '_>,
) -> Vec<String> {
    let detail = p.detail;
    let mut out = Vec::new();
    if !kinds.is_empty() {
        // ENG-251: the blocker first; the absence of a found effect only after it, and only as "none found outside
        // them", so the line never reads as a clean "no".
        out.push(if no_evidence {
            format!(
                "  plain reading: unknown because of {}, any of which could be or hide a matching effect; none was \
                 found outside them",
                named_kinds(kinds, 3)
            )
        } else {
            format!(
                "  plain reading: unknown because of {}; the matching effects found do not hold on every success path",
                named_kinds(kinds, 3)
            )
        });
    }
    out.push(format!(
        "  not established: {}",
        not_established_effect(question)
    ));
    if kinds.iter().any(|(k, _, _)| *k == "open-world-dispatch") && o.world != World::Closed {
        // A closed world also closes the coverage when interface open world
        // is its only reason (`compute_obligations`'
        // `coverage_closed_by_assumption`).
        let coverage_too = o.coverage_open_world_only;
        let stay: Vec<(&'static str, String, usize)> = kinds
            .iter()
            .filter(|(k, _, _)| {
                *k != "open-world-dispatch" && !(coverage_too && *k == "coverage-incomplete")
            })
            .cloned()
            .collect();
        let removed: Vec<String> = kinds
            .iter()
            .filter(|k| !stay.contains(k))
            .map(|(_, w, n)| format!("{w} {n}"))
            .collect();
        let removes = if stay.is_empty() {
            format!(
                "removes every blocker of this answer ({})",
                removed.join(", ")
            )
        } else {
            format!(
                "removes {}; stay: {}",
                removed.join(", "),
                named_kinds(&stay, if detail { stay.len() } else { 3 })
            )
        };
        // §6.1: at `--surface=mcp` the complete call; on the CLI the flag.
        let how = match p.fcx.surface {
            crate::engine::follow_up::Surface::Mcp => {
                closed_world_follow_up(p.fcx, &p.selector(), question).text(p.fcx.surface)
            }
            crate::engine::follow_up::Surface::Cli => crate::engine::follow_up::Input::ClosedWorld
                .cli()
                .to_string(),
        };
        out.push(format!(
            "  re-analysis under an assumption: {how} — only if the deployment has no other \
             implementations of these interfaces; it changes the assumption, not what runs; \
             {removes}"
        ));
    }
    out
}

/// How many evidence rows of one effect type the default prints as places
/// after the witnessed one (the rest are counted).
pub const FOLDED_ROWS: usize = 3;

/// How many blockers of one kind the default prints (the rest are counted).
pub const BLOCKERS_PER_KIND: usize = 3;

/// Where a blocker's call site is: workspace code, dependency code, or not
/// placed (no anchor). The order the human answer lists them in: workspace
/// ones first, since those are the ones the user can act on.
fn blocker_place(b: &ProveBlocker) -> u8 {
    match b.anchor.as_ref().and_then(|a| a.file.as_deref()) {
        Some(f) if f.starts_with("ws:") => 0,
        Some(_) => 1,
        None => 2,
    }
}

/// One blocker as a line item: its detail and, when it has one, its anchor.
fn blocker_item(b: &ProveBlocker) -> String {
    // TS (prove.ts:60-63) gates on `anchor?.file !== undefined` — present
    // (even if "", which never occurs in practice), NOT on non-empty.
    match b.anchor.as_ref().and_then(|a| a.file.as_ref()) {
        Some(f) => {
            let line_str = b
                .anchor
                .as_ref()
                .and_then(|a| a.line)
                .map(|l| format!(":{}", shown(l)))
                .unwrap_or_default();
            format!("{} @ {}{}", b.detail, f, line_str)
        }
        None => b.detail.clone(),
    }
}

/// The human `blockedBy:` block (final CDO review, item 1): the blockers
/// grouped by kind, in the order the kinds first appear, each kind with its
/// count split by where the call site is (this workspace, dependency code,
/// not placed) and its first [`BLOCKERS_PER_KIND`] items, workspace ones
/// first. `detail` (`--detail`) lists every item. On the pinned baseline
/// workspace a routine can have so many blockers that one line each
/// goes over the 40 KiB inline cap. The JSON
/// (`blockedBy`) is unchanged and always complete.
fn blocker_lines(
    blockers: &[ProveBlocker],
    detail: bool,
    fcx: Option<crate::engine::follow_up::Cx>,
) -> Vec<String> {
    use crate::engine::l5::routine_rollup::{fold, plural};
    let detail_input = detail_words(fcx);
    let mut kinds: Vec<(&str, Vec<&ProveBlocker>)> = Vec::new();
    for b in blockers {
        match kinds.iter_mut().find(|(k, _)| *k == b.kind) {
            Some((_, v)) => v.push(b),
            None => kinds.push((b.kind, vec![b])),
        }
    }
    // The header says how the items are cut only when a kind is cut.
    let folds = !detail
        && kinds.iter().any(|(_, v)| {
            crate::engine::l5::routine_rollup::fold_len(v.len(), BLOCKERS_PER_KIND, false) < v.len()
        });
    let mut out = vec![format!(
        "  blockedBy: {} in {}{}",
        plural(blockers.len(), "blocker", "blockers"),
        plural(kinds.len(), "kind", "kinds"),
        if folds {
            format!(
                " (at most {BLOCKERS_PER_KIND} each, workspace ones first; {detail_input} lists \
                 every one)"
            )
        } else {
            String::new()
        }
    )];
    for (kind, mut items) in kinds {
        // A stable sort: within a place, the engine's own order.
        items.sort_by_key(|b| blocker_place(b));
        let mut at = [0usize; 3];
        for b in &items {
            at[usize::from(blocker_place(b))] += 1;
        }
        let split: Vec<String> = [
            (at[0], "in this workspace"),
            (at[1], "in dependency code"),
            (at[2], "not placed"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, w)| format!("{} {w}", crate::engine::l5::routine_rollup::thousands(*n)))
        .collect();
        let total = items.len();
        // Where the call sites are, when any blocker of the kind has one (a
        // coverage or routine-not-found blocker names no place).
        let kind = crate::engine::vocab::blocker(kind);
        out.push(if at[0] + at[1] > 0 {
            format!(
                "    {kind}: {} ({})",
                crate::engine::l5::routine_rollup::thousands(total),
                split.join(", ")
            )
        } else {
            format!(
                "    {kind}: {}",
                crate::engine::l5::routine_rollup::thousands(total)
            )
        });
        let f = fold(
            items.into_iter().map(blocker_item).collect(),
            BLOCKERS_PER_KIND,
            "blockers",
            detail,
        );
        for item in &f.shown {
            out.push(format!("      {item}"));
        }
        if f.hidden > 0 {
            out.push(format!(
                "      … +{} (of {}; {detail_input} lists them)",
                plural(f.hidden, "blocker", "blockers"),
                plural(total, "blocker", "blockers")
            ));
        }
    }
    out
}

/// The always-visible `coverage:`, `assumptions:` and `limits:` lines of a
/// prove answer (W2-8, design §3.7): the obligations with counts and where
/// they point, the answer's world, the analysis incompleteness.
/// r3 §7 R1: the answer's assumptions, each a sentence: the world's (closed
/// world; loaded subscribers, by what decides it), then each publisher
/// assumption a route was decided by, a site that needs several stated with
/// all of them ([`AssumptionRecord::sentences`]).
/// Empty when the answer assumes nothing.
///
/// [`AssumptionRecord::sentences`]: crate::engine::l5::literal_reach::AssumptionRecord::sentences
fn assumption_sentences(o: &ProveObligations) -> Vec<String> {
    let universe = if o.universe.is_empty() {
        "the loaded program"
    } else {
        o.universe.as_str()
    };
    let mut out = Vec::new();
    if o.answer_relies_on_world && o.world == World::Closed {
        // Not a subscriber assumption: its label stays.
        out.push(World::Closed.label().unwrap_or("closed-world").to_string());
    } else if o.answer_relies_on_world && o.waived_rows > 0 {
        out.push(format!(
            "assumes no subscribers beyond those considered in {universe}: an interface call \
             whose implementations only an event subscriber registers reaches only the loaded \
             ones"
        ));
    }
    if let Some(e) = o
        .events_raised
        .filter(|_| o.relies_on_loaded_subscribers)
        .map(|e| e.words())
        .filter(|w| !w.is_empty())
    {
        out.push(format!(
            "assumes no subscribers beyond those considered in {universe} to the events its \
             cone raises ({e}); the analysis follows the loaded ones"
        ));
    }
    out.extend(crate::engine::l5::literal_reach::AssumptionRecord::sentences(&o.flow_assumed));
    out.extend(crate::engine::l5::traps::entry_assumption(
        o.trap_assumes_clean_entry,
        o.trap_assumes_normal_commit,
    ));
    out.extend(o.collected_above.as_ref().map(|a| a.words()));
    out.extend(crate::engine::l5::traps::try_root_assumption(
        o.try_root_refusal,
    ));
    if out.is_empty() && o.assumption().is_some() {
        out.push(format!(
            "assumes no subscribers beyond those considered in {universe}; the analysis follows \
             the loaded ones"
        ));
    }
    out.extend(o.except_global_triggers().map(|g| {
        if g.anywhere {
            "a stored write in this routine, or in what it calls, may run a global trigger \
             subscriber, which the analysis does not follow; that is not to say that the write is \
             between A and B"
        } else {
            "assumes that no global database trigger its writes may run changes the answer; the \
             analysis does not follow their subscribers"
        }
        .to_string()
    }));
    out
}

/// ENG-201: the answer line of a `no` names the global triggers it did not follow, so that nobody
/// reads it as a firm one.
fn say_except(lines: &mut [String], o: &ProveObligations) {
    const NO: &str = "  answer:   no";
    let Some(g) = o.except_global_triggers() else {
        return;
    };
    for l in lines {
        if let Some(rest) = l.strip_prefix(NO) {
            *l = format!("{NO}, except may via {}{rest}", g.words());
        }
    }
}

/// `not_checked`: what the answer leaves out ([`not_checked`]).
fn coverage_lines(
    o: &ProveObligations,
    pointers: Option<&ObligationPointers>,
    not_checked: Option<&crate::engine::l5::not_checked::NotCheckedCalls>,
) -> Vec<String> {
    use crate::engine::l5::routine_rollup::plural;
    let ws = |n: usize| match pointers {
        Some(_) => format!(" ({n} in this workspace)"),
        None => String::new(),
    };
    let mut parts = Vec::new();
    if o.unresolved_callsites > 0 {
        parts.push(format!(
            "{} not resolved{}",
            plural(o.unresolved_callsites, "call", "calls"),
            ws(pointers.map_or(0, |p| p.workspace_unresolved))
        ));
    }
    if o.open_world_rows > 0 {
        parts.push(format!(
            "{} open world{}",
            plural(o.open_world_rows, "interface call", "interface calls"),
            ws(pointers.map_or(0, |p| p.workspace_open_world))
        ));
    }
    if let Some(g) = &o.global_triggers {
        parts.push(g.words());
    }
    // §8.1 completeness: always with its subject.
    let mut coverage = if o.coverage_complete && o.global_triggers.is_none() {
        "analysis complete".to_string()
    } else {
        "analysis partial".to_string()
    };
    if !parts.is_empty() {
        coverage.push_str(&format!(" — {}", parts.join(", ")));
    }
    if let Some(p) = pointers.filter(|p| !p.top_callees.is_empty()) {
        // Round-2 G31: by kind; an interface call is open world, not "not
        // resolved".
        for (label, top) in [
            ("top", &p.top_not_resolved),
            ("top open world", &p.top_open_world),
        ] {
            if !top.is_empty() {
                coverage.push_str(&format!(
                    "; {label}: {}",
                    top.iter()
                        .map(|(c, n)| format!("{c} ×{n}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        if p.workspace_unresolved + p.workspace_open_world > 0 {
            coverage.push_str("; alsem explain lists the workspace ones under gaps");
        }
    }
    // r3 §7 R1: every assumption in words, never the bare label.
    let assumptions = match assumption_sentences(o) {
        s if !s.is_empty() => format!("assumptions: {}", s.join("; also ")),
        _ if o.world != World::Closed => "assumptions: none (default world: an interface \
             call may reach an implementation that is not loaded)"
            .to_string(),
        _ => "assumptions: none (closedWorld asked; the answer does not rely on it)".to_string(),
    };
    let mut limits = Vec::new();
    if o.analysis_gaps > 0 {
        limits.push(plural(o.analysis_gaps, "analysis gap", "analysis gaps"));
    }
    if o.cone_truncated {
        limits.push("cone truncated".to_string());
    }
    limits.extend(not_checked.iter().flat_map(|n| n.limits()));
    let limits = if limits.is_empty() {
        "limits: none".to_string()
    } else {
        format!("limits: {}", limits.join("; "))
    };
    vec![
        format!("  {coverage}"),
        format!("  {assumptions}"),
        format!("  {limits}"),
    ]
}

// ---------------------------------------------------------------------------
// ProveRunResult
// ---------------------------------------------------------------------------

pub struct ProveRunResult {
    pub json_text: String,
    pub human_text: String,
    /// Exit code: 0 = answered, 2 = routine not resolved (dummy-doc)
    pub exit_code: u8,
    /// The answer line and obligations, for a file answer (MCP output plan
    /// 1e); `null` for the dummy document.
    pub summary: serde_json::Value,
}

/// Run the full prove pipeline for a workspace + routine selector + question text.
///
/// `maxPaths` is hardcoded to 3 (prove.ts:124) inside the digest substrate — there is
/// no caller-tunable knob, so no parameter is exposed.
///
/// Returns:
///   Ok(result) with exit_code 0 (answered) or 2 (routine not resolved → dummy-doc).
///   Err(message) for workspace/pipeline errors → emit to stderr, exit 1.
pub fn run_prove_pipeline(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    routine_selector: &str,
    question_text: &str,
    alsem_ver: &str,
    deterministic: bool,
    single_app: bool,
) -> Result<ProveRunResult, String> {
    prove_pipeline_with(
        crate::engine::l5::detectors::default_detectors(),
        inputs,
        routine_selector,
        question_text,
        alsem_ver,
        deterministic,
        single_app,
    )
}

/// [`run_prove_pipeline`] over a given detector set: the plan is digest's,
/// built from `detectors` (#160 §4.4.4). Prove is digest with one root
/// (#160 step 9 D2): the cross-app view by default (`single_app` the
/// workspace alone), the root resolved from the model before `prepare`, its
/// effects, unresolved cone and gap count read off the view's tree inside it.
pub(crate) fn prove_pipeline_with(
    detectors: Vec<crate::engine::l5::registry::Detector>,
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    routine_selector: &str,
    question_text: &str,
    alsem_ver: &str,
    deterministic: bool,
    single_app: bool,
) -> Result<ProveRunResult, String> {
    let job = ProveJob {
        detectors,
        inputs,
        routine_selector,
        question_text,
        alsem_ver,
        deterministic,
        single_app,
        closed_world: false,
        assume_no_dependents: false,
        human: false,
        detail: false,
        out: None,
        slice: None,
        surface: Default::default(),
    };
    crate::engine::batch::run_doc(&job)
        .one()
        .unwrap_or_else(|f| unreachable!("prove fails no side: {f:?}"))
}

/// One evidence row of prove's JSON (W2-2, design §4.7, A9/F8): prove's own
/// 2.x contract, started as a copy of the digest 2.x effect serializer so a
/// change to the digest document never moves prove's. Another program that
/// reads the output needs `evidence.{file, line}`; prove's additive fields go on top.
pub(crate) fn evidence_value(eff: &DigestEffectFull) -> serde_json::Value {
    use crate::engine::l5::digest_cli::{anchor_to_value, scoped_guarantee_to_value};
    let mut m = serde_json::Map::new();
    m.insert("type".into(), eff.effect_type.clone().into());
    let mut detail_obj = serde_json::Map::new();
    for (k, v) in &eff.detail {
        detail_obj.insert(k.clone(), v.clone().into());
    }
    m.insert("detail".into(), serde_json::Value::Object(detail_obj));
    if !eff.group_resources.is_empty() {
        let all: Vec<serde_json::Value> = eff
            .group_resources
            .iter()
            .map(|(id, display)| serde_json::json!({"id": id, "display": display}))
            .collect();
        m.insert("resources".into(), serde_json::Value::Array(all));
    }
    m.insert("provenance".into(), eff.provenance.into());
    m.insert("evidence".into(), anchor_to_value(&eff.evidence));
    let via: Vec<serde_json::Value> = eff
        .via_paths
        .iter()
        .map(|path| {
            serde_json::Value::Array(
                path.iter()
                    .map(|h| crate::engine::l5::digest::hop_to_json_value(&h.inner))
                    .collect(),
            )
        })
        .collect();
    m.insert("viaPaths".into(), serde_json::Value::Array(via));
    m.insert("viaPathsTruncated".into(), eff.via_paths_truncated.into());
    if eff.literal_unreachable {
        m.insert("literalUnreachable".into(), true.into());
    }
    m.insert("confidence".into(), "static".into());
    m.insert("conditionality".into(), eff.conditionality.into());
    // r3 E2 (additive): the guards on the listed witness route.
    if let Some(g) = route_guards_value(eff) {
        m.insert("routeGuards".into(), g);
    }
    // B7/L23 + L30 (additive): the traps on the routes, and error collection.
    if let Some(t) = trap_value(eff) {
        m.insert("trap".into(), t);
    }
    if let Some(n) = eff.flow_notes.as_deref()
        && !n.collected_by.is_empty()
    {
        m.insert("collectedBy".into(), n.collected_by.clone().into());
    }
    eff.transaction_context.insert_into(&mut m);
    let guarantees: Vec<serde_json::Value> =
        eff.guarantees.iter().map(|g| g.clone().into()).collect();
    m.insert("guarantees".into(), serde_json::Value::Array(guarantees));
    m.insert("factId".into(), eff.fact_id.clone().into());
    let sg: Vec<serde_json::Value> = eff
        .scoped_guarantees
        .iter()
        .map(scoped_guarantee_to_value)
        .collect();
    m.insert("scopedGuarantees".into(), serde_json::Value::Array(sg));
    serde_json::Value::Object(m)
}

/// [`prove_pipeline_with`] on a target built already: a test hand-states the
/// model's precondition between the build and the job (CLAUDE.md).
#[cfg(test)]
pub(crate) fn prove_on_target(
    detectors: Vec<crate::engine::l5::registry::Detector>,
    target: crate::engine::gate::run::AnalysisTarget,
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    routine_selector: &str,
    question_text: &str,
    alsem_ver: &str,
    deterministic: bool,
) -> Result<ProveRunResult, String> {
    let job = ProveJob {
        detectors,
        inputs,
        routine_selector,
        question_text,
        alsem_ver,
        deterministic,
        single_app: matches!(
            target,
            crate::engine::gate::run::AnalysisTarget::SingleApp(_)
        ),
        closed_world: false,
        assume_no_dependents: false,
        human: false,
        detail: false,
        out: None,
        slice: None,
        surface: Default::default(),
    };
    crate::engine::batch::run_on_target(&job, target)
        .unwrap_or_else(|f| unreachable!("prove fails no side: {f:?}"))
        .take()
}

/// `alsem prove` as a batch job (#277 D1; case B, #160 step 9 D2): digest with
/// one root, on the cross-app view by default (`single_app` the workspace
/// alone). `resolve` resolves the root from the model; the view's tree over it
/// gives its effects, unresolved cone and gap count. Its document is
/// `Result<ProveRunResult, String>`; its writes are the `--format` text (to
/// `--out` or stdout), or an error line and exit 1.
pub struct ProveJob<'a> {
    pub detectors: Vec<crate::engine::l5::registry::Detector>,
    /// Handed to the driver; compute reads `ViewCx::inputs` (#277 R7-1).
    pub inputs: &'a dyn WorkspaceRead,
    pub routine_selector: &'a str,
    pub question_text: &'a str,
    pub alsem_ver: &'a str,
    pub deterministic: bool,
    /// `--single-app`: the workspace alone.
    pub single_app: bool,
    /// `--closed-world` (G24): an interface call dispatches only to the loaded
    /// implementations.
    pub closed_world: bool,
    /// `--no-dependents` (agent-tasks §3.5): no app outside the program
    /// calls the workspace, so external callers do not block a callers'
    /// context `no`. Its own flag, not `closed_world`.
    pub assume_no_dependents: bool,
    /// `--format human`: the human text, else the JSON.
    pub human: bool,
    /// `--detail`: the human answer lists every blocker (the JSON always
    /// does).
    pub detail: bool,
    pub out: Option<&'a str>,
    /// Agent-tasks E1: `--match`, `--site`, `--op`, `--table` (validated by
    /// [`crate::engine::l5::prove_slice::SliceRequest::of`]). `None`: the
    /// unfiltered answer, byte-identical to before.
    pub slice: Option<crate::engine::l5::prove_slice::SliceRequest>,
    /// `--surface` (output validation §6.1): the words of every follow-up.
    pub surface: crate::engine::follow_up::Surface,
}

impl ProveJob<'_> {
    /// The callers' context question asked, if it is one.
    fn callers_question(&self) -> Option<crate::engine::l5::callers_context::CallersQuestion> {
        crate::engine::l5::callers_context::CallersQuestion::parse(self.question_text)
    }

    /// The follow-ups' surface and scope inputs.
    fn fcx(&self) -> crate::engine::follow_up::Cx {
        crate::engine::follow_up::Cx::new(self.surface, self.single_app)
    }
}

impl Job for ProveJob<'_> {
    fn name(&self) -> &'static str {
        "prove"
    }
    fn reads_names(&self) -> bool {
        true
    }
    fn demands(&self) -> Vec<ViewDemand> {
        // A callers' context question walks the sited graph beside the model.
        // A filtered question reads the message texts (rules) and the guard
        // arms (agent-tasks E1); no other prove builds them.
        let needs = if self.callers_question().is_some() {
            ViewNeeds::MODEL_SITED
        } else if self.slice.is_some() {
            ViewNeeds::PROVE_SLICE
        } else {
            ViewNeeds::MODEL
        };
        // Every prove runs the default set (`prove_plan`).
        let needs = needs.union(ViewNeeds::default_set());
        ViewDemand::one(self.inputs, self.single_app, false, needs)
    }

    fn resolve(&self, _: SideIx, cx: &ResolveCx<'_>) -> Result<PlanPart, JobFailure> {
        // The root is resolved before the composition, from the model alone
        // (#160 step 9 D2); the owner index dies here, the identity table
        // with the resolve step.
        let model = cx.model();
        let changed_input = ChangedInput {
            files: None,
            routines: Some(vec![self.routine_selector.to_string()]),
            diff_text: None,
            diff_root: Default::default(),
            // No file inputs here; any would need the workspace files (#339).
            workspace_files: &[],
        };
        let mut changed_roots = resolve_changed_roots(
            cx.ids(),
            model,
            &changed_input,
            primary_guid_of(model),
            &OwnerIndex::build(model),
        );
        // ENG-591: a routine split per declaration (`#if` arms that subscribe differently)
        // resolves to several roots with bodies of their own. An effect question reads one root,
        // so one declaration's answer would pass for the other's: ambiguous, each asked by its
        // id. A callers' question reads them all (`callers_answer`).
        if self.callers_question().is_none() && changed_roots.roots.len() > 1 {
            let mut candidates = std::mem::take(&mut changed_roots.roots);
            let names = crate::engine::l5::routine_rollup::RoutineNames::new(model, &[]);
            // By place, as an ambiguous overload's: the ids are hashes.
            candidates.sort_by_key(|id| root_header(model, &names, id).anchor);
            let listed = candidates
                .iter()
                .map(|id| crate::engine::l5::selector_index::AmbiguousCandidate::of(&names, id))
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default();
            changed_roots.diagnostics.push(
                crate::engine::l5::digest_cli::ChangedRootsDiagnostic::SelectorAmbiguous {
                    selector: self.routine_selector.to_string(),
                    candidates,
                    routines: Vec::new(),
                    listed,
                },
            );
        }
        // Digest's plan over the one root prove reads;
        // none resolved: no tree, the run's diagnostics only. A callers'
        // context question reads no tree (its walk goes up, over the sited
        // graph): the run's detector artifacts only.
        let tree_root = if self.callers_question().is_some() {
            None
        } else {
            changed_roots.roots.first().cloned()
        };
        let asks: Vec<ProveQuestion> = parse_question(self.question_text).into_iter().collect();
        let plan = match &self.slice {
            Some(s) => crate::engine::session::prove_slice_plan(
                self.detectors.clone(),
                tree_root,
                &asks,
                s.clone(),
            ),
            None => prove_plan(self.detectors.clone(), tree_root, &asks),
        };
        // ENG-382: the pending-writes callers' question reads the relation's unknown-code
        // facts (`callers_answer`), so it declares `rel`: in a batch, an earlier demand on the
        // same view would release it otherwise. ENG-1104, ENG-201: so does every effect question.
        let mut reads = vec![Cell::Det, Cell::L4, Cell::Effects];
        // As `callers_answers` reads it.
        if (self.callers_question()).is_none_or(|q| {
            q != crate::engine::l5::callers_context::CallersQuestion::NonInteractive
        }) {
            reads.push(Cell::Rel);
        }
        Ok(PlanPart {
            plan,
            reads,
            carry: Some(Box::new(changed_roots)),
        })
    }

    fn compute(&self, _: SideIx, cx: &mut ViewCx<'_>) -> Result<SideDoc, JobFailure> {
        Ok(SideDoc::new(prove_view(cx, self)))
    }

    fn view_failed(&self, _: SideIx, failure: &ViewFailure) -> Result<SideDoc, JobFailure> {
        Ok(SideDoc::new(Err::<ProveRunResult, _>(
            failure.target.message("prove"),
        )))
    }

    fn serialize(&self, doc: Doc) -> JobOutput {
        let r = doc
            .one::<Result<ProveRunResult, String>>()
            .unwrap_or_else(|f| unreachable!("prove fails no side: {f:?}"));
        JobOutput::text_with_summary(
            self.out,
            r.map(|r| {
                let text = if self.human {
                    r.human_text
                } else {
                    r.json_text
                };
                (text, r.exit_code, r.summary)
            }),
        )
    }
}

/// Prove off its prepared view.
fn prove_view(cx: &mut ViewCx<'_>, job: &ProveJob<'_>) -> Result<ProveRunResult, String> {
    let ProveJob {
        routine_selector,
        question_text,
        alsem_ver,
        deterministic,
        closed_world,
        ..
    } = *job;
    // The roots `resolve` resolved off the model, before the composition.
    let changed_roots: crate::engine::l5::digest_cli::ChangedRootsResult = cx.take_carry();
    let key = cx.keys()[0].clone();
    let workspace_fp =
        crate::engine::l5::snapshot_full::workspace_fingerprint_of(cx.inputs(), alsem_ver);
    // A callers' context question walks the reverse cone while the detector
    // artifacts (summaries, cone writes) are alive (agent-tasks §6).
    let callers = match job.callers_question() {
        Some(q) if !changed_roots.roots.is_empty() => {
            Some(callers_answer(cx, job, q, &changed_roots.roots)?)
        }
        _ => None,
    };
    // ENG-1104: an effect answer reads the typed edges after the run let the relation go.
    let edges = job
        .callers_question()
        .is_none()
        .then(|| std::sync::Arc::clone(cx.view().rel().cone_shared()));
    let (diagnostics_json, tx_ctx_map) = finish_default_run(cx, &key);
    if let Some((answer, header)) = callers {
        cx.release(Cell::L4);
        cx.release(Cell::Effects);
        let deps = cx.view().target().dependencies().apps;
        let mut doc =
            callers_document(job, &answer, &header, &workspace_fp, diagnostics_json, deps);
        // F5 (2g): readable dependency locations, as the effects path prints
        // them (the JSON keeps the guid).
        doc.human_text = cx
            .view()
            .target()
            .dependencies()
            .readable_locations(doc.human_text);
        return Ok(doc);
    }

    // EXIT CODE 2: routine not resolved (zero roots → dummy-doc)
    if changed_roots.roots.is_empty() {
        // Dummy ProveResult: answer=unknown, zeroed obligations (coverageComplete=false)
        let dummy_oblg = ProveObligations {
            unresolved_callsites: 0,
            open_world_rows: 0,
            analysis_gaps: 0,
            coverage_complete: false,
            cone_truncated: false,
            world: World::Strict,
            waived_rows: 0,
            coverage_closed_by_assumption: false,
            coverage_open_world_only: false,
            literal_dead_sites: 0,
            literal_narrowed_sites: 0,
            answer_relies_on_world: false,
            relies_on_loaded_subscribers: false,
            flow_assumed: Vec::new(),
            events_raised: None,
            universe: String::new(),
            suppressed_commits: Vec::new(),
            arm_places: Default::default(),
            not_checked: Default::default(),
            trap_assumes_clean_entry: false,
            trap_assumes_normal_commit: false,
            collected_above: None,
            try_root_refusal: false,
            global_triggers: None,
        };
        // G42: say WHY there is no answer (an `unknown` with no blocker read
        // like an answer and hid a mistyped id or a missing app-guid prefix):
        // the selector names no routine, or several. Exit 2 stays the
        // no-root code digest and fingerprint share.
        use crate::engine::l5::digest_cli::ChangedRootsDiagnostic;
        let apps = cx.view().target().dependencies().apps;
        let blocker = match changed_roots.diagnostics.iter().find_map(|d| match d {
            ChangedRootsDiagnostic::SelectorAmbiguous {
                candidates,
                routines,
                listed,
                ..
            } => Some((candidates, routines, listed)),
            _ => None,
        }) {
            // V3 §2.4: each candidate with its complete parameter list and
            // the ready `routines` value.
            Some((candidates, routines, listed)) => ProveBlocker {
                kind: "routine-ambiguous",
                detail: if listed.is_empty() {
                    crate::engine::l5::explain::ambiguity_text(
                        "",
                        routine_selector,
                        candidates,
                        routines,
                    )
                } else {
                    crate::engine::l5::selector_index::ambiguity_lines("", routine_selector, listed)
                        .join("\n    ")
                },
                anchor: None,
            },
            // V3 §2.4: the nearest names (or where the name is found only in
            // dependency code) and the selector forms.
            None => {
                let hints = changed_roots.diagnostics.iter().find_map(|d| match d {
                    ChangedRootsDiagnostic::SelectorUnmatched { hints, .. } => Some(hints),
                    _ => None,
                });
                let mut lines = vec![crate::engine::l5::explain::unmatched_line(
                    "",
                    routine_selector,
                )];
                if let Some(h) = hints {
                    lines.extend(
                        crate::engine::l5::selector_index::hint_lines(h, &apps)
                            .into_iter()
                            .map(|l| format!("      {l}")),
                    );
                }
                ProveBlocker {
                    kind: "routine-not-found",
                    detail: lines.join("\n"),
                    anchor: None,
                }
            }
        };
        let listed = changed_roots.diagnostics.iter().find_map(|d| match d {
            ChangedRootsDiagnostic::SelectorAmbiguous { listed, .. } => Some(listed.as_slice()),
            _ => None,
        });
        let listed = listed.unwrap_or_default();
        let dummy_result = ProveResult {
            answer: ProveAnswer::Unknown,
            evidence: None,
            blocked_by: Some(vec![blocker]),
            obligations: dummy_oblg,
        };

        // As digest's no-root path: `l4` and the (unfilled) effects die
        // before the projection, so the release sequence is digest's.
        cx.release(Cell::L4);
        cx.release(Cell::Effects);
        cx.view().census_output();
        let json_text = project_prove_document(ProveDocumentArgs {
            workspace_fp: &workspace_fp,
            routine_stable_id: routine_selector,
            routine_display: routine_selector,
            object_display: "",
            routine_anchor: None,
            question: question_text,
            prove_result: &dummy_result,
            effects: &[],
            via_callers: &HashMap::new(),
            diagnostics_json,
            alsem_ver,
            deterministic,
            pointers: None,
            slice: None,
            routine_identity: serde_json::Map::new(),
            // As in `explain` and `query`: what to ask with, for every candidate.
            resolved_target: if listed.is_empty() {
                serde_json::Map::new()
            } else {
                let sels: Vec<&str> = listed.iter().map(|c| c.selector.as_str()).collect();
                serde_json::Map::from_iter([("candidateSelectors".into(), sels.into())])
            },
        });

        // Round-2 G40: a lookup miss prints its failure sentence once (the
        // `answer:` line), then the candidates or nearest names and the
        // complete calls; no analysis, assumptions or scope clause.
        let detail = dummy_result
            .blocked_by
            .as_deref()
            .and_then(|b| b.first())
            .map_or(String::new(), |b| b.detail.clone());
        let mut detail_lines = detail.lines().map(str::trim_start);
        let first = detail_lines
            .next()
            .unwrap_or("the selector names no routine");
        let mut h = crate::engine::result_header::Header::new(
            "prove",
            format!("{routine_selector} {question_text}"),
            job.fcx().single_app,
            // A miss prints no limits (`miss_human`).
            &[],
        );
        h.answer = format!("no answer — {first}");
        let mut human_text = h.miss_human();
        for l in detail_lines {
            // Candidate lines keep their numbering under the answer.
            human_text.push_str(&format!("  {l}\n"));
        }
        if !listed.is_empty() {
            let sels: Vec<String> = listed.iter().map(|c| c.selector.clone()).collect();
            for l in crate::engine::l5::selector_index::complete_call_lines(
                crate::engine::follow_up::Tool::Prove,
                job.fcx(),
                &sels,
                &[("question", serde_json::Value::from(question_text))],
            ) {
                human_text.push_str(&l);
                human_text.push('\n');
            }
        }
        // r3 §5.2 (n06, m08): a typo's recovery, ready to send.
        if let Some(n) = changed_roots.diagnostics.iter().find_map(|d| match d {
            ChangedRootsDiagnostic::SelectorUnmatched { hints, .. } => hints.nearest.first(),
            _ => None,
        }) {
            human_text.push_str(&crate::engine::l5::selector_index::corrected_call_line(
                crate::engine::follow_up::Tool::Prove,
                job.fcx(),
                &n.selector,
                n.overloads,
                &[("question", serde_json::Value::from(question_text))],
            ));
            human_text.push('\n');
        }

        // §6.3 (round-2 n08): the outcome from the blockers' kinds
        // (`routine-ambiguous` / `routine-not-found`), not from the words.
        let summary = crate::engine::result_header::outcome_of_kinds(
            dummy_result.blocked_by.iter().flatten().map(|b| b.kind),
        )
        .map_or(
            serde_json::Value::Null,
            |o| serde_json::json!({"kind": "prove", "outcome": o}),
        );
        return Ok(ProveRunResult {
            json_text,
            human_text,
            exit_code: 2,
            summary,
        });
    }

    // The one root (`ProveJob::resolve` refuses several).
    let root_id = &changed_roots.roots[0];

    // (5) The root's S4 entry, unresolved cone and gap count, read off the
    // view's tree inside `prepare` (the tree is gone).
    let mut effects = cx.take_effects();
    // Agent-tasks E1: the slice the plan read off the tree (a filtered
    // question only).
    let mut slice = effects.slice.take();
    // ENG-165: a site `commit-between` could not resolve is a usage error.
    if let Some(msg) = slice
        .as_ref()
        .and_then(|s| s.between.as_ref())
        .and_then(|b| b.refused.clone())
    {
        return Err(msg);
    }
    let cone = effects
        .unresolved
        .get(root_id)
        .ok_or_else(|| "prove: internal error — no unresolved cone for the root".to_string())?;
    let gaps_in_cone_count = cone
        .gaps_in_cone
        .expect("prove's plan counts the gaps in the cone");
    let cone_events = ConeEvents::of(cone);
    let resolved = cx.view().model();

    // The L4 db-effect store, for DB_* `detail.tempState` (#65): the view's `l4`.
    let temp_states = DbTempStates::new(resolved, &cx.view().l4().bundle);
    let owners = OwnerIndex::build(resolved);

    // Run full digest query for this single root
    let query_full = run_digest_query_full_from_entries(
        &mut effects,
        std::slice::from_ref(root_id),
        &tx_ctx_map,
        &temp_states,
        &changed_roots,
        &owners,
    );
    // Parse question (already validated at CLI layer, but re-check cleanly)
    let parsed_question = parse_question(question_text)
        .ok_or_else(|| format!("prove: unknown question '{}'", question_text))?;
    // G40: a table the model does not know answers nothing. Matching no write
    // would read as a proven `no`. ENG-1366: nor does matching no error of `--table`.
    let asked_table = match (&parsed_question, &slice) {
        (ProveQuestion::WritesTable { table }, _) => Some((table, question_text.to_string())),
        (_, Some(s)) => (s.request.table.as_ref()).map(|t| (t, format!("--table {t}"))),
        _ => None,
    };
    if let Some((table, asked)) = asked_table
        && !names_a_known_table(resolved, table)
    {
        return Err(format!(
            "prove: unknown table '{table}' in '{asked}': {}",
            no_table_of_that_name(resolved)
        ));
    }
    // G47: the same for an event no publisher of the program declares.
    if let ProveQuestion::PublishesEvent { event } = &parsed_question
        && !resolved
            .events
            .graph
            .events
            .iter()
            .any(|e| e.event_name.eq_fold_identifier(event.trim()))
    {
        // ENG-593: its publisher may be in the lost code.
        let lost = resolved.events.graph.lost_code.named();
        return Err(format!(
            "prove: unknown event '{event}' in '{question_text}': {}",
            lost.map_or_else(
                || "no publisher of the program declares an event of that name".to_string(),
                |f| format!(
                    "no publisher of that name was found; {}",
                    crate::snapshot::parse::lost_code_reason(&f)
                ),
            )
        ));
    }
    // `writes-table`: THE shared table answer (design §3.2.1), while the
    // bundle is alive; explain and digest `--writes-table` call the same.
    let table_answer = match (&parsed_question, query_full.entries.first()) {
        (ProveQuestion::WritesTable { table }, Some(entry)) => Some(
            TableQuestions {
                model: resolved,
                temp_states: &temp_states,
                root: root_id,
                entry,
                gaps_in_cone_count,
                cone_events,
                world: World::of_flags(closed_world),
                records: &crate::engine::l5::pending_writes::SettledParams::new(
                    resolved,
                    edges
                        .as_deref()
                        .expect("an effect question keeps the edges"),
                    std::iter::once(root_id.as_str()),
                ),
            }
            .answer(table)
            .map_err(|e| format!("prove: internal error — {e}"))?,
        ),
        _ => None,
    };
    // G25: caller-dependent writes asked in the callers' frames (a question
    // other than writes-table resolves none).
    let other_via_callers = match (&table_answer, query_full.entries.first()) {
        (None, Some(entry)) => resolve_caller_dependent_writes(
            resolved,
            &temp_states,
            root_id,
            entry,
            &parsed_question,
        ),
        _ => HashMap::new(),
    };
    // r3 §7 R1: the universe the answer's subscribers come from.
    let universe = crate::engine::l5::literal_reach::universe_words(resolved);
    // The bundle's only borrower is dead: release `l4`.
    drop(temp_states);
    drop(owners);
    drop(effects);
    cx.release(Cell::L4);
    cx.release(Cell::Effects);

    if query_full.entries.is_empty() {
        return Err("prove: internal error — entry missing after resolution".to_string());
    }

    let entry = &query_full.entries[0];

    // Run tristate evaluation
    let (prove_result, via_callers) = match table_answer {
        Some(a) => (a.result, a.via_callers),
        None => {
            let mut r = prove_with_callers(
                entry,
                gaps_in_cone_count,
                &parsed_question,
                &other_via_callers,
                &HashMap::new(),
                &HashSet::new(),
                World::of_flags(closed_world),
            );
            note_loaded_subscribers(&mut r, entry, cone_events);
            r.obligations.universe = universe;
            (r, other_via_callers)
        }
    };

    // Agent-tasks E1: a filtered question answers over the slice's sites,
    // under the unfiltered answer's obligations.
    let always_no = asks_only_temporary_tables(cx.view().model(), &parsed_question);
    // ENG-1104: the slice asks no caller what record it hands over; the unfiltered `no` did.
    if matches!(parsed_question, ProveQuestion::WritesTable { .. })
        && prove_result.answer == ProveAnswer::No
        && let Some(s) = &mut slice
    {
        s.settle_temporary();
    }
    let judged = slice.as_ref().filter(|_| !always_no);
    let filtered = judged.map(|s| match &s.between {
        Some(b) if b.knob_cone_truncated || b.knob_analysis_gaps => {
            // Test knobs (review r3 item 4): set the obligations, the guards'
            // own inputs.
            let mut r = prove_result.clone();
            r.obligations.cone_truncated |= b.knob_cone_truncated;
            if b.knob_analysis_gaps {
                r.obligations.analysis_gaps = r.obligations.analysis_gaps.max(1);
            }
            between_in_worlds(entry, &r, s, World::of_flags(closed_world))
        }
        Some(_) => between_in_worlds(entry, &prove_result, s, World::of_flags(closed_world)),
        None => slice_result(entry, &prove_result, s),
    });
    let mut prove_result = match filtered {
        // ENG-201: the unfiltered answer may be a `yes`, which rests on no subscriber.
        Some(mut r) if r.answer == ProveAnswer::No => {
            note_loaded_subscribers(&mut r, entry, cone_events);
            r
        }
        Some(r) => r,
        None => prove_result,
    };
    // W2-8 (2h): where the obligations point, in the answer's world.
    let pointers = ObligationPointers::of(entry, prove_result.obligations.world);
    // ENG-382 (design §4.2): an endpoint the root does not reach is a usage error only when
    // nothing in the root's cone may reach it (the answer would be `no`).
    if let Some(msg) = slice
        .as_ref()
        // ENG-762: reached only through an arm is reached.
        .map(|s| s.uncut.as_deref().unwrap_or(s))
        .and_then(|s| s.between.as_ref())
        .and_then(|b| b.unreached.clone())
        && prove_result.answer == ProveAnswer::No
    {
        return Err(msg);
    }
    if !always_no && prove_result.answer == ProveAnswer::No {
        let model = cx.view().model();
        let root = entry.routine_id.as_str();
        let edges = edges
            .as_deref()
            .expect("an effect question keeps the edges");
        let records = crate::engine::l5::pending_writes::SettledParams::new(
            model,
            edges,
            std::iter::once(root),
        );
        // ENG-762: what runs between only through an arm is in the walk over every edge.
        let walks = slice.iter().flat_map(|s| [Some(s), s.uncut.as_deref()]);
        let between: Vec<_> = (walks.flatten())
            .filter_map(|s| s.between.as_deref())
            .collect();
        let between = (!between.is_empty()).then(|| writes_between(model, &entry.stored, &between));
        let r = &mut prove_result;
        note_global_triggers(r, model, root, &entry.stored, between.as_deref(), &records);
    }
    note_shared_bases(&mut prove_result, cx.view().model());

    // W2-6: the human answer's paths read the model's names (and, W2-7, the
    // loaded apps' names); V3 §2.1: so do the root's identity fields.
    let dependencies = cx.view().target().dependencies();
    let rollup_cx = cx.names().rollup();
    let mut routine_identity = rollup_cx.names.identity_json(root_id);
    if let Some(d) = routine_identity.remove("display") {
        routine_identity.insert("qualifiedDisplay".into(), d);
    }
    let handle = rollup_cx.handle(root_id);
    if !handle.is_empty() {
        routine_identity.insert("handle".into(), handle.into());
    }
    // V3 §2.3: the question's target as resolved.
    let (resolved_target, question_human) = resolved_target(
        cx.view().model(),
        rollup_cx,
        &parsed_question,
        question_text,
    );

    let paths = HumanPaths {
        cx: rollup_cx,
        root: root_id,
        pointers: &pointers,
        detail: job.detail,
        fcx: job.fcx(),
    };
    let human_text = match &slice {
        Some(s) => format_prove_slice_human(
            &entry.routine_display,
            &entry.object_display,
            question_text,
            &prove_result,
            s,
            &paths,
        ),
        None => format_prove_human(
            &entry.routine_display,
            &entry.object_display,
            question_text,
            &prove_result,
            &entry.effects,
            Some(&paths),
        ),
    };
    // V3 §2.3: the question line names the target as resolved.
    let human_text = human_text.replacen(
        &format!("  question: {question_text} "),
        &format!("  question: {question_human} "),
        1,
    );
    // Output validation §5.2: the four header lines; JSON `result.scope`
    // and `result.followUps` (§6.1), additive (2.10.0 / 2.11.0).
    let hc = ProveHeaderCx {
        fcx: job.fcx(),
        deps: dependencies.apps.clone(),
        detail: job.detail,
        selector: Some(rollup_cx.names.selector(root_id)),
        question: question_text.to_string(),
        no_answer: None,
    };
    let (human_text, header) = header_and_body(&human_text, &hc);
    let mut resolved_target = resolved_target;
    if let Some(h) = &header {
        resolved_target.insert("scope".into(), h.scope_json(serde_json::Map::new()));
    }
    resolved_target.insert(
        "followUps".into(),
        crate::engine::follow_up::json_list(&effect_follow_ups(
            &hc,
            &prove_result,
            Some(&pointers),
        )),
    );
    // W2-7 (2g): readable dependency locations (the JSON keeps the guid).
    let human_text = dependencies.readable_locations(human_text);

    // Project document
    cx.view().census_output();
    let json_text = project_prove_document(ProveDocumentArgs {
        workspace_fp: &workspace_fp,
        routine_stable_id: root_id,
        routine_display: &entry.routine_display,
        object_display: &entry.object_display,
        routine_anchor: entry.routine_anchor.as_ref(),
        question: question_text,
        prove_result: &prove_result,
        effects: &entry.effects,
        via_callers: &via_callers,
        diagnostics_json,
        alsem_ver,
        deterministic,
        pointers: Some(&pointers),
        slice: slice.as_ref(),
        routine_identity,
        resolved_target,
    });

    let mut summary = serde_json::json!({
        "kind": "prove",
        "routine": rollup_cx.qualified(root_id),
        "question": question_text,
        "answer": prove_result.answer.as_str(),
        "evidence": match &slice {
            Some(s) => s.matching().count(),
            None => prove_result.evidence.as_ref().map_or(0, Vec::len),
        },
        "blockedBy": prove_result.blocked_by.as_ref().map_or(0, Vec::len),
        "obligations": obligations_to_value(&prove_result.obligations),
    });
    // §4.3: a filtered answer's summary carries its filter, so a reader of
    // `answer: "no"` reads what it is "no" about.
    if let Some(s) = &slice {
        summary["filter"] = s.request.to_value();
        summary["otherSites"] = serde_json::json!(
            s.sites
                .iter()
                .filter(|x| !matches!(
                    x.outcome,
                    crate::engine::l5::prove_slice::Outcome::Match { .. }
                ))
                .count()
        );
    }
    // Output validation §5.2: the answer line, the analysis, and the
    // assumption inputs with what each removes (the conditional follow-ups);
    // the routine and its verdict as the result index row.
    if let Some(h) = &header {
        summary["answerLine"] = h.answer.clone().into();
        summary["analysis"] = h.analysis.human().into();
        summary["assumptions"] = serde_json::json!(h.assumptions);
    }
    summary["followUps"] = crate::engine::follow_up::json_list(&effect_follow_ups(
        &hc,
        &prove_result,
        Some(&pointers),
    ));
    let mut row = serde_json::json!({
        "routine": summary["routine"],
        "selector": hc.selector,
        "stableId": root_id,
        "question": question_text,
        "answer": prove_result.answer.as_str(),
        "filter": summary.get("filter").cloned(),
    });
    // ENG-201: `answer` alone reads as a firm `no`.
    if let Some(g) = &prove_result.obligations.global_triggers {
        summary["globalTriggers"] = g.json();
        row["globalTriggers"] = g.json();
    }
    let summary = crate::engine::result_index::with_index(summary, "", "", vec![row]);
    Ok(ProveRunResult {
        json_text,
        human_text,
        exit_code: 0,
        summary,
    })
}

/// ENG-762 (F3), the one rule of every slice answer, whatever its filter: `code` is the answer
/// over code routes, `uncut` the same question over every edge (`SliceOut::uncut`). A code
/// `yes` stands. Any other answer is the uncut one, so a `no` needs both; and what the uncut
/// walk alone finds is no `yes`: `unknown`, blocked by the configured dispatch at `found`.
fn over_arms(
    code: ProveResult,
    uncut: Option<ProveResult>,
    found: impl FnOnce() -> (String, Option<BlockerAnchor>),
) -> ProveResult {
    let Some(mut uncut) = uncut.filter(|_| code.answer != ProveAnswer::Yes) else {
        return code;
    };
    if uncut.answer == ProveAnswer::Yes {
        let (what, anchor) = found();
        let mut blockers = code.blocked_by.unwrap_or_default();
        blockers.push(ProveBlocker {
            kind: CONFIGURED_DISPATCH,
            detail: configured_detail(&what),
            anchor,
        });
        uncut.answer = ProveAnswer::Unknown;
        uncut.evidence = None;
        uncut.blocked_by = Some(sort_blockers(blockers));
    } else if code.answer == ProveAnswer::No && uncut.answer == ProveAnswer::Unknown {
        // Rule A: only the arms brought the doubt. The uncut walk's own blockers stay.
        let mut blockers = uncut.blocked_by.take().unwrap_or_default();
        if blockers.iter().all(|b| b.kind != CONFIGURED_DISPATCH) {
            blockers.push(ProveBlocker {
                kind: CONFIGURED_DISPATCH,
                detail: configured_detail("a site that is not decided is reached"),
                anchor: blockers.iter().find_map(|b| b.anchor.clone()),
            });
        }
        uncut.blocked_by = Some(sort_blockers(blockers));
    }
    uncut
}

/// `commit-between` with `--closed-world`: in the weakest world that gives a `no`, which then names that world.
/// The unfiltered answer's own world says nothing about it: a `yes` there holds in the strict one.
/// Without the option the unfiltered answer's world stays, and a `no` for which it waived a call says so.
fn between_in_worlds(
    entry: &DigestEntryFull,
    unfiltered: &ProveResult,
    slice: &crate::engine::l5::prove_slice::SliceOut,
    world: World,
) -> ProveResult {
    let mut first = slice_result(entry, unfiltered, slice);
    if first.answer == ProveAnswer::Yes || unfiltered.answer == ProveAnswer::No {
        return first;
    }
    if world != World::Closed {
        let o = &mut first.obligations;
        o.answer_relies_on_world |= first.answer == ProveAnswer::No && o.waived_rows > 0;
        return first;
    }
    let of = |w: World| {
        let mut u = unfiltered.clone();
        let at = compute_obligations(entry, u.obligations.analysis_gaps, w);
        let o = &mut u.obligations;
        o.world = w;
        o.waived_rows = at.waived_rows;
        o.open_world_rows = at.open_world_rows;
        o.coverage_complete = at.coverage_complete;
        o.coverage_closed_by_assumption = at.coverage_closed_by_assumption;
        let mut r = slice_result(entry, &u, slice);
        r.obligations.answer_relies_on_world = r.answer == ProveAnswer::No && w != World::Strict;
        r
    };
    ([World::Strict, World::LoadedSubscribers]
        .into_iter()
        .map(of))
    .find(|r| r.answer == ProveAnswer::No)
    .unwrap_or_else(|| of(World::Closed))
}

/// A slice's answer ([`filtered_result`] or [`between_result`]) under [`over_arms`].
pub(crate) fn slice_result(
    entry: &DigestEntryFull,
    unfiltered: &ProveResult,
    slice: &crate::engine::l5::prove_slice::SliceOut,
) -> ProveResult {
    let one = |s: &crate::engine::l5::prove_slice::SliceOut| match &s.between {
        Some(b) => between_result(entry, unfiltered, b),
        None => filtered_result(entry, unfiltered, s),
    };
    let at = |file: &Option<String>, line: Option<u32>, column: Option<u32>| {
        file.as_ref().map(|f| BlockerAnchor {
            source_kind: "source".to_string(),
            file: Some(f.clone()),
            line,
            column,
            excerpt: None,
        })
    };
    over_arms(
        one(slice),
        slice.uncut.as_deref().map(one),
        || match slice.uncut.as_deref() {
            Some(u) if u.between.is_some() => ("COMMIT between A and B".to_string(), None),
            Some(u) => u.matching().next().map_or((String::new(), None), |s| {
                (
                    match &s.table {
                        Some(t) => format!("{} {t}", s.effect_type),
                        None => s.effect_type.to_string(),
                    },
                    at(&s.file, s.line, s.column),
                )
            }),
            None => (String::new(), None),
        },
    )
}

/// Agent-tasks E1 (design §9.3): the answer of a filtered question, from its
/// slice and the unfiltered answer `unfiltered` (whose obligations it keeps).
///
/// - `yes`: a matching site is reachable (its row and route are the slice's).
/// - `no`: no site matches, every reachable site is decided against the
///   filter (an unknown message, a placeholder text, a site with no
///   position, … is not), the root's search completed, and the cone's
///   obligations are clear.
/// - `unknown` otherwise, blocked by each undecided site (its reason is the
///   blocker kind) and the obligations that are not clear.
///
/// An unfiltered `yes` whose slice finds no site at all is `unknown`
/// (`slice-found-no-site`): the two reads disagree, so nothing is concluded.
///
/// ENG-762 (F3): the slice's sites are code ([`crate::engine::l5::literal_reach::LiteralReach::code_only`]),
/// so its `yes` is a code `yes`; [`over_arms`] weakens any other answer.
pub(crate) fn filtered_result(
    entry: &DigestEntryFull,
    unfiltered: &ProveResult,
    slice: &crate::engine::l5::prove_slice::SliceOut,
) -> ProveResult {
    let mut oblg = unfiltered.obligations.clone();
    if slice.matching().next().is_some() {
        return ProveResult {
            answer: ProveAnswer::Yes,
            evidence: None,
            blocked_by: None,
            obligations: oblg,
        };
    }
    // B7 review: a site left out as caught, where the trap may be a checked
    // run, holds only if the root's callers have no write pending.
    oblg.trap_assumes_clean_entry |= slice.caught_assumes_clean_entry;
    oblg.trap_assumes_normal_commit |= slice.caught_assumes_normal_commit;
    oblg.collected_above = crate::engine::l5::traps::CollectedAbove::first(
        oblg.collected_above.take(),
        slice.collected_above.clone(),
    );
    let mut blockers: Vec<ProveBlocker> = Vec::new();
    if !slice.complete {
        blockers.push(ProveBlocker {
            kind: "slice-search-capped",
            detail: "the root's search over literal arguments stopped at its state cap; no \
                     site was judged"
                .to_string(),
            anchor: None,
        });
    }
    // One blocker per undecided kind, with its count and its first site
    // (`payload.slice.undecided` lists the first few of each).
    for (kind, sites) in slice.undecided() {
        let s = sites[0];
        blockers.push(ProveBlocker {
            kind,
            detail: crate::engine::l5::prove_slice::undecided_detail(kind, sites.len()),
            anchor: s.file.as_ref().map(|f| BlockerAnchor {
                source_kind: "source".to_string(),
                file: Some(f.clone()),
                line: s.line,
                column: s.column,
                excerpt: None,
            }),
        });
    }
    if unfiltered.answer == ProveAnswer::Yes && slice.complete && slice.sites.is_empty() {
        blockers.push(ProveBlocker {
            kind: "slice-found-no-site",
            detail: "the unfiltered answer has evidence, but the slice found no reachable site \
                     of the question's kinds"
                .to_string(),
            anchor: None,
        });
    }
    if !obligations_clear(&oblg, false) {
        blockers.extend(build_obligation_blockers(entry, &oblg, false));
    }
    ProveResult {
        answer: if blockers.is_empty() {
            ProveAnswer::No
        } else {
            ProveAnswer::Unknown
        },
        evidence: None,
        blocked_by: (!blockers.is_empty()).then(|| sort_blockers(blockers)),
        obligations: oblg,
    }
}

/// ENG-165 (design §5): the answer of `commit-between` from its slice and
/// may-commit's answer `unfiltered` (whose obligations it keeps).
///
/// - `no` when may-commit is `no` (no commit at all), with its obligations;
/// - `yes` when a class-1 commit may run between A and B;
/// - `no` when none may, every route pair was judged, and nothing in the
///   root's cone is unresolved that may run A or B (a call site no edge
///   leaves, an open-world interface call, in the answer's world);
/// - `unknown` otherwise, blocked by what could not be followed.
///
/// ENG-762 (F3): the walk's commits are code ([`crate::engine::l5::literal_reach::LiteralReach::code_only`]);
/// [`over_arms`] weakens any answer but `yes`.
pub(crate) fn between_result(
    entry: &DigestEntryFull,
    unfiltered: &ProveResult,
    b: &crate::engine::l5::commit_between::BetweenOut,
) -> ProveResult {
    let oblg = unfiltered.obligations.clone();
    if !b.between.is_empty() {
        return ProveResult {
            answer: ProveAnswer::Yes,
            evidence: None,
            blocked_by: None,
            obligations: oblg,
        };
    }
    if unfiltered.answer == ProveAnswer::No {
        return ProveResult {
            answer: ProveAnswer::No,
            evidence: None,
            blocked_by: None,
            obligations: oblg,
        };
    }
    let mut blockers: Vec<ProveBlocker> = b
        .blockers
        .iter()
        .map(|(kind, detail)| ProveBlocker {
            kind,
            detail: detail.clone(),
            anchor: None,
        })
        .collect();
    // Review B2: what the cone could not follow at all (a truncated cone,
    // analysis gaps) blocks a `no` as it blocks a filtered one.
    if oblg.cone_truncated {
        blockers.push(ProveBlocker {
            kind: "cone-truncated",
            detail: "the root's cone was truncated; a commit between A and B may lie beyond it"
                .to_string(),
            anchor: None,
        });
    }
    if oblg.analysis_gaps > 0 {
        blockers.push(ProveBlocker {
            kind: "analysis-gaps",
            detail: format!(
                "{} analysis gap(s) in the root's cone (code the engine could not read)",
                oblg.analysis_gaps
            ),
            anchor: None,
        });
    }
    // ENG-382 (design §4.2): no region to be positional about (an endpoint the firm graph
    // does not reach, one dead under literals, B never after A, A and B in no one build):
    // unknown code anywhere in the root's cone may reach A or B, so it blocks the `no`.
    let no_region = b.unreached.is_some()
        || matches!(
            b.relation,
            Some(
                "a-dead-under-literals"
                    | "b-dead-under-literals"
                    | "b-never-after-a"
                    | "not-in-one-build"
            )
        );
    // §5.5: the root's unresolved cone. ENG-1198: outside the region too, unknown code may run A,
    // commit and run B. Also where only `local` code leads to A and B: a call that an extension of
    // ours answers, a notification's action and a dependency's own calls get there without an edge.
    for item in &entry.unresolved {
        if world_waives(item, oblg.world) {
            continue;
        }
        let in_region = !no_region
            && (b.region_sites.contains(&item.callsite_id)
                || b.region_routines.contains(&item.owning_routine));
        let open_world = item.open_world == Some(true);
        let (kind, what) = match (in_region, open_world) {
            (true, true) => ("region-open-world", "may run between A and B"),
            (true, false) => ("region-unresolved-call", "may run between A and B"),
            // The kind that names `--closed-world` as the way to answer without it.
            (false, true) => (
                "open-world-dispatch",
                "may run an implementation in an app that isn't loaded, which may reach A or B,",
            ),
            (false, false) => ("cone-unresolved-call", "may reach A or B"),
        };
        blockers.push(ProveBlocker {
            kind,
            detail: format!(
                "{} in {} {what} and is not followed",
                item.callee_display, item.owning_routine_display
            ),
            anchor: item.callsite_file.as_ref().map(|f| BlockerAnchor {
                source_kind: "source".to_string(),
                file: Some(f.clone()),
                line: item.callsite_line,
                column: item.callsite_column,
                excerpt: None,
            }),
        });
    }
    // ENG-602, ENG-1198: a record write on a table not known anywhere in the root's cone blocks
    // too, as an unresolved call does above (it may fire code that reaches B). One in the region
    // has its own row already.
    let named = |kind: &str| b.blockers.iter().any(|(k, _)| *k == kind);
    let rtu = crate::engine::l4::combined_graph::RECORD_TABLE_UNRESOLVED;
    if !named(rtu) && entry.coverage_reasons.iter().any(|r| r == rtu) {
        blockers.push(ProveBlocker {
            kind: rtu,
            detail: "a record operation or FieldRef.Validate on a table not known in the root's \
                     cone may run triggers and table events that reach A or B"
                .to_string(),
            anchor: None,
        });
    }
    let save = crate::engine::l4::combined_graph::PAGE_SAVE_UNDECIDED;
    if !named(save) && entry.coverage_reasons.iter().any(|r| r == save) {
        blockers.push(ProveBlocker {
            kind: save,
            detail: std::iter::once(
                "a page in the root's cone saves its row, and whether the row has an unsaved \
                 change, or its key changed, before that is not known; the triggers it runs may \
                 reach A or B"
                    .to_string(),
            )
            .chain(row_changed_by(entry))
            .collect::<Vec<_>>()
            .join("; "),
            anchor: None,
        });
    }
    // ENG-1198: any other reason why the root's cone was not seen whole (a page part whose app isn't
    // loaded, a call that varies by build), as it blocks may-commit.
    if blockers.is_empty() {
        blockers.extend(
            build_obligation_blockers(entry, &oblg, false)
                .into_iter()
                .filter(|b| b.kind == "coverage-incomplete"),
        );
    }
    ProveResult {
        answer: if blockers.is_empty() {
            ProveAnswer::No
        } else {
            ProveAnswer::Unknown
        },
        evidence: None,
        blocked_by: (!blockers.is_empty()).then(|| sort_blockers(blockers)),
        obligations: oblg,
    }
}

/// The human answer of a filtered question (agent-tasks E1, design §9.4):
/// the answer over the slice, each matching site with its message, route and
/// selected guards, the other sites, then blockers and coverage as for any
/// question.
fn format_prove_slice_human(
    routine_display: &str,
    object_display: &str,
    question: &str,
    result: &ProveResult,
    slice: &crate::engine::l5::prove_slice::SliceOut,
    paths: &HumanPaths<'_, '_>,
) -> String {
    use crate::engine::l5::prove_slice::{STATIC_LABEL, human_lines};
    use crate::engine::l5::routine_rollup::plural;
    let mut lines: Vec<String> = Vec::new();
    let header = owner_qualified(object_display, routine_display);
    lines.push(format!("--- {header} ---"));
    lines.push(format!(
        "  question: {question} {} — existing effects (what the routine and its callees \
         already do), filtered",
        slice.request.label()
    ));
    let matching = slice.matching().count();
    // Output validation V2 (§4.3): the filter is part of the verdict.
    let filtered = match &slice.request.op {
        Some(op) => format!("{op} site"),
        None => format!("site {}", slice.request.label()),
    };
    let kinds = blocker_kind_counts(result.blocked_by.as_deref().unwrap_or(&[]));
    if let Some(b) = &slice.between {
        lines.push(match result.answer {
            ProveAnswer::Yes => format!(
                "  answer:   yes — {} may run between A and B ({STATIC_LABEL})",
                plural(
                    b.between.len(),
                    "commit that ends the caller's transaction",
                    "commits that end the caller's transaction"
                )
            ),
            ProveAnswer::No => format!(
                "  answer:   no — no commit that ends the caller's transaction runs after A \
                 returns and before the next B{}",
                b.relation.map(|r| format!(" ({r})")).unwrap_or_default()
            ),
            // ENG-382 review J: no route was searched; say which endpoint is not reached.
            ProveAnswer::Unknown if b.unreached.is_some() => format!(
                "  answer:   unknown — blocked by: {}; {}, by a known route; code these name \
                 may reach it ({STATIC_LABEL})",
                named_kinds(&kinds, 3),
                b.unreached
                    .as_deref()
                    .unwrap_or_default()
                    .trim_start_matches("prove: ")
            ),
            // ENG-251: the blockers lead; the absence follows only as "none outside them".
            ProveAnswer::Unknown => format!(
                "  answer:   unknown — blocked by: {}; any of these could be or hide a commit between A and B; \
                 none was found outside them ({STATIC_LABEL})",
                named_kinds(&kinds, 3)
            ),
        });
    } else {
        lines.push(match result.answer {
        ProveAnswer::Yes => format!(
            "  answer:   yes — {} reachable from {header} ({STATIC_LABEL})",
            plural(matching, "matching site", "matching sites")
        ),
        ProveAnswer::No => negative_answer(&filtered),
        // ENG-251: the blockers lead; the absence follows only as "none outside them".
        ProveAnswer::Unknown => format!(
            "  answer:   unknown — blocked by: {}; any of these could be or hide a reachable {filtered}; \
             none was found outside them ({STATIC_LABEL})",
            named_kinds(&kinds, 3)
        ),
    });
    }
    if result.answer == ProveAnswer::Unknown {
        let unreached = slice
            .between
            .as_ref()
            .is_some_and(|b| b.unreached.is_some());
        lines.extend(
            unknown_lines(question, &kinds, true, &result.obligations, paths)
                .into_iter()
                // ENG-382 review J: with an endpoint not reached, no route was searched.
                .map(|l| {
                    if unreached {
                        l.replace(
                            "none was found outside them",
                            "no route to A and B was searched",
                        )
                    } else {
                        l
                    }
                }),
        );
    }
    lines.extend(human_lines(
        slice,
        // A `yes` keeps no word of a held error in its obligations.
        crate::engine::l5::traps::CollectedAbove::first(
            result.obligations.collected_above.clone(),
            slice.collected_above.clone(),
        ),
        paths.cx,
        paths.root,
        paths.detail,
        paths.fcx.surface,
    ));
    if let Some(blockers) = &result.blocked_by
        && !blockers.is_empty()
    {
        lines.extend(blocker_lines(blockers, paths.detail, Some(paths.fcx)));
    }
    lines.extend(coverage_lines(
        &result.obligations,
        Some(paths.pointers),
        not_checked(question, result),
    ));
    say_except(&mut lines, &result.obligations);
    lines.push(String::new());
    lines.join("\n")
}

/// The root of a callers' context answer, as prove's document names it.
pub(crate) struct RootHeader {
    stable_id: String,
    routine_display: String,
    object_display: String,
    /// The declaration's unit and 0-based line.
    anchor: Option<(String, u32)>,
    /// The one routine display (V3 §2.1, with the member's caption).
    qualified: String,
    /// The JSON identity fields (`signature`, `member`, `selector`).
    identity: serde_json::Map<String, serde_json::Value>,
    /// How many declarations the answer reads (ENG-591: a split routine's, asked by name).
    declarations: usize,
}

/// The root's header off the model (the routine row with that stable id).
pub(crate) fn root_header(
    model: &crate::program::model::workspace::Model,
    names: &crate::engine::l5::routine_rollup::RoutineNames<'_>,
    stable_id: &str,
) -> RootHeader {
    let row = model
        .workspace
        .routines
        .iter()
        .find(|r| r.stable_routine_id == stable_id);
    let object = row.and_then(|r| model.workspace.objects.iter().find(|o| o.id == r.object_id));
    let object_display =
        object.map_or_else(String::new, |o| format!("{} {}", o.object_type, o.name));
    let routine_display = row.map_or_else(|| stable_id.to_string(), |r| r.name.clone());
    let mut identity = names.identity_json(stable_id);
    identity.remove("display");
    RootHeader {
        stable_id: stable_id.to_string(),
        qualified: names
            .display_with(stable_id, true)
            .unwrap_or_else(|| owner_qualified(&object_display, &routine_display)),
        identity,
        declarations: 1,
        routine_display,
        object_display,
        anchor: row.map(|r| {
            (
                r.source_anchor.source_unit_id.to_string(),
                r.source_anchor.start_line,
            )
        }),
    }
}

/// A callers' context question's answer for the routine `roots` (one id, or each declaration's
/// of a split routine, ENG-591: a caller of any counts, and the header names them all, at the
/// first one's place; agent-tasks §6), off the view's model, detector artifacts and sited graph.
pub(crate) fn callers_answer(
    cx: &ViewCx<'_>,
    job: &ProveJob<'_>,
    q: crate::engine::l5::callers_context::CallersQuestion,
    roots: &[String],
) -> Result<
    (
        crate::engine::l5::callers_context::CallersAnswer,
        RootHeader,
    ),
    String,
> {
    use crate::engine::l5::callers_context::{CallersCx, answer};
    let g = cx
        .sited()
        .ok_or_else(|| "prove: the sited graph's build did not finish (cancelled)".to_string())?;
    let mut nodes = Vec::new();
    for root in roots {
        let found = g.nodes_with_stable_id(root);
        if found.is_empty() {
            return Err(format!(
                "prove: the routine '{root}' is not in the call graph (a symbol-only routine has \
                 no callers the analysis can see)"
            ));
        }
        nodes.extend(found);
    }
    let model = cx.view().model();
    let det = cx.view().det();
    // ENG-382: unknown code may commit what callers have pending (design §4.1). ENG-1097: it may
    // raise an error that can be collected.
    let unknown =
        (q != crate::engine::l5::callers_context::CallersQuestion::NonInteractive).then(|| {
            crate::engine::l5::pending_writes::UnknownCode::kept(
                cx.view().rel().unknown_facts(),
                model,
                det,
            )
        });
    let names = cx.names().bare();
    let handed = |routine: &str, i: u32| {
        crate::engine::l5::pending_writes::HandedRecords::kept(model, det).of(routine, i)
    };
    let only_physical = |routine: &str, i: u32| {
        crate::engine::l5::pending_writes::HandedRecords::kept(model, det).only_physical(routine, i)
    };
    let ccx = CallersCx {
        handed: &handed,
        only_physical: &only_physical,
        model,
        g,
        summaries: &det.summaries,
        cone_derived: &det.cone_derived,
        inputs: Some(cx.inputs()),
        assume_no_dependents: job.assume_no_dependents,
        cancel: None,
        unknown: unknown.as_ref(),
        names,
        page_openers: &det.page_openers,
        sure_writes: &det.sure_writes,
    };
    // The first by place: the ids are hashes.
    let mut header = roots
        .iter()
        .map(|root| root_header(model, names, root))
        .min_by_key(|h| h.anchor.clone())
        .ok_or("prove: no routine to answer for")?;
    if roots.len() > 1 {
        // The answer is about every declaration, so its names must ask for them all too.
        header.declarations = roots.len();
        if let Some(origin) = crate::program::model::workspace::split_origin(&roots[0]) {
            header.stable_id = origin.to_string();
        }
        let id = &mut header.identity;
        id.insert("selector".into(), job.routine_selector.into());
        id.insert("declarations".into(), roots.len().into());
    }
    Ok((answer(q, &nodes, &ccx), header))
}

/// prove's document, human text and summary for a callers' context answer.
fn callers_document(
    job: &ProveJob<'_>,
    a: &crate::engine::l5::callers_context::CallersAnswer,
    header: &RootHeader,
    workspace_fp: &str,
    diagnostics_json: serde_json::Value,
    deps: Vec<serde_json::Value>,
) -> ProveRunResult {
    use crate::engine::l5::callers_context::{
        HumanCx, format_human, reanalysis_follow_up, result_value,
    };
    let selector = header
        .identity
        .get("selector")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&header.stable_id)
        .to_string();
    let hcx = HumanCx {
        fcx: job.fcx(),
        selector: &selector,
    };
    let hc = ProveHeaderCx {
        fcx: job.fcx(),
        deps,
        detail: job.detail,
        selector: Some(selector.clone()),
        question: job.question_text.to_string(),
        no_answer: None,
    };
    let shown = match header.declarations {
        1 => header.qualified.clone(),
        n => format!("{} (all {n} declarations)", header.qualified),
    };
    let (human_text, h) = header_and_body(&format_human(&shown, a, job.detail, &hcx), &hc);
    let mut result = result_value(a);
    if let Some(h) = &h {
        result["scope"] = h.scope_json(serde_json::Map::new());
    }
    result["followUps"] = crate::engine::follow_up::json_list(
        &reanalysis_follow_up(a, &hcx)
            .into_iter()
            .collect::<Vec<_>>(),
    );
    let mut routine_ref = serde_json::Map::new();
    if let Some((file, line)) = &header.anchor {
        routine_ref.insert(
            "anchor".into(),
            anchor_to_json("source", Some(file), Some(*line), None, None),
        );
    }
    routine_ref.insert("display".into(), header.routine_display.clone().into());
    routine_ref.insert("objectDisplay".into(), header.object_display.clone().into());
    routine_ref.insert("stableId".into(), header.stable_id.clone().into());
    // V3 §2.1 (2.5.0, additive): the one display and its parts.
    routine_ref.insert("qualifiedDisplay".into(), header.qualified.clone().into());
    routine_ref.extend(header.identity.clone());
    let mut payload = serde_json::Map::new();
    payload.insert("question".into(), job.question_text.into());
    payload.insert("questionScope".into(), "callers-context".into());
    payload.insert(
        "lineBase".into(),
        crate::engine::line_base::LINE_BASE.into(),
    );
    payload.insert("result".into(), result.clone());
    payload.insert("routine".into(), serde_json::Value::Object(routine_ref));
    payload.insert("workspaceFingerprint".into(), workspace_fp.into());
    let mut env = serde_json::Map::new();
    env.insert("alsemVersion".into(), job.alsem_ver.into());
    env.insert("deterministic".into(), job.deterministic.into());
    env.insert("diagnostics".into(), diagnostics_json);
    env.insert(
        "generatedAt".into(),
        crate::engine::gate::format_json::pinned_or_now_iso8601(job.deterministic).into(),
    );
    env.insert("kind".into(), "prove".into());
    env.insert("payload".into(), serde_json::Value::Object(payload));
    env.insert("schemaVersion".into(), PROVE_SCHEMA_VERSION.into());
    env.insert(
        "volatile".into(),
        crate::engine::result_header::volatile(job.deterministic),
    );
    let mut env = serde_json::Value::Object(env);
    crate::engine::result_header::tag_location_roles(&mut env);
    let json_text = serialize_document_value(env);
    let routine = header.qualified.clone();
    let mut row = serde_json::json!({
        "routine": routine,
        "selector": selector,
        "stableId": header.stable_id,
        "question": job.question_text,
        "answer": a.answer.as_str(),
    });
    crate::engine::l5::callers_context::add_commit_assumptions(&mut row, a);
    let mut summary = serde_json::json!({
        "kind": "prove",
        "routine": routine,
        "question": job.question_text,
        "questionScope": "callers-context",
        "answer": a.answer.as_str(),
        "evidence": a.witness_count,
        // §3.1: established witnesses and candidates over a hub, apart.
        "establishedWitnesses": a.witness_count - a.open_witness_count,
        "candidateWitnesses": a.open_witness_count,
        "blockedBy": a.blocked_counts.values().sum::<usize>(),
        // Output validation §5.2: the answer line, the analysis, the
        // assumption input and what it removes.
        "answerLine": h.as_ref().map(|h| h.answer.clone()),
        "analysis": h.as_ref().map(|h| h.analysis.human()),
        "followUps": result["followUps"],
    });
    crate::engine::l5::callers_context::add_commit_assumptions(&mut summary, a);
    let summary = crate::engine::result_index::with_index(summary, "", "", vec![row]);
    ProveRunResult {
        json_text,
        human_text,
        exit_code: 0,
        summary,
    }
}

// ---------------------------------------------------------------------------
// Native oracles for corpus-invisible blocker types
//
// The prove corpus (18 entries) exercises: unresolved-callsite,
// non-unconditional-effect-exists, coverage-incomplete. The following types
// are NOT in any golden but ARE in the TS source — we verify them unit-wise:
//   - open-world-dispatch  (item.openWorld == true → separate blocker kind)
//   - analysis-gap         (gapsInCone.length > 0)
//   - cone-truncated       (entry.unresolvedTraversal.truncated == true)
//   - witness-truncated    (any effect.viaPathsTruncated OR evidence-unavailable diag)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::gate::run::AnalysisTarget;
    use crate::engine::l5::digest_cli::{
        DigestEffectFull, DigestEntryFull, EntryDiagnostic, FullAnchor,
    };
    use crate::engine::l5::unresolved_cone::{UnresolvedConeItem, UnresolvedTraversal};

    /// The cross-app target of `write_fixture_rule_b` (`CallWrite` → the
    /// source dependency's `Dep Rec Lib.Write`) with `Write` hand-stated
    /// body-less: a body-less demanded row of an app WITH source. No AL source
    /// makes one (a routine with no body there is an interface or
    /// declaration-only member, which the resolver never targets), so the
    /// precondition is stated by assignment (CLAUDE.md).
    fn bodyless_source_row_target(ws: &std::path::Path) -> AnalysisTarget {
        let inputs = crate::program::inputs::WorkspaceInputs::read(ws, &Default::default());
        let mut target = AnalysisTarget::build(&inputs, false, "prove").expect("cross-app base");
        let AnalysisTarget::CrossApp(b) = &mut target else {
            panic!("precondition: a cross-app target")
        };
        let primary = b
            .resolved
            .primary_app
            .as_ref()
            .expect("primary app")
            .app_guid
            .clone();
        let mut stated = 0;
        for r in b.resolved.workspace.routines.iter_mut() {
            if r.name == "Write" && !r.app_guid.eq_ignore_ascii_case(&primary) {
                assert!(r.body_available, "precondition: Write has a body before");
                r.body_available = false;
                stated += 1;
            }
        }
        assert_eq!(stated, 1, "precondition: one dependency Write row");
        target
    }

    /// #160 step 9 T2 (a'), spec §5: `prove CallWrite may-commit` cross-app,
    /// where `CallWrite` calls a body-less row of a source dependency app.
    /// Preconditions (asserted on the same hand-stated model's tree): the
    /// `CallWrite → Write` ledger row is `unfetched-dependency`, and the tree's
    /// one gap is `body-unavailable` on `Write` (D9: its app has source, so no
    /// app-level `symbol-only-boundary`; Task 2 asserted that, Task 5 switched it).
    /// Assertion: the blockers are exactly the callsite, the gap and
    /// coverage. DISCRIMINATION: B1, `into_unfetched` forced false
    /// (`snapshot.rs`) drops the callsite blocker; B2, `gaps_in_cone` forced 0
    /// (`digest_effects`) drops the gap blocker.
    #[test]
    fn prove_one_hop_ledger_and_gap() {
        use crate::engine::l4::cone_derived::{ConeScope, WitnessScope};
        use crate::engine::l5::detector_context::{compose_capabilities, det_cone_inputs};
        let tmp = tempfile::tempdir().unwrap();
        crate::engine::l5::test_support::write_fixture_rule_b(tmp.path());

        // Preconditions, off a tree of the same hand-stated model.
        let target = bodyless_source_row_target(tmp.path());
        let AnalysisTarget::CrossApp(b) = &target else {
            unreachable!()
        };
        let model = &b.resolved;
        let (mut caps, raw) = compose_capabilities(
            model,
            b.rel(),
            det_cone_inputs(model, b.rel()),
            ConeScope {
                derived: true,
                raw: WitnessScope::None,
            },
            1,
        );
        let pd = std::borrow::Cow::Owned(caps.pd.take().unwrap_or_default());
        let tree = crate::engine::l5::snapshot::compose_tree(
            model,
            b.rel().cone(),
            b.dependency_calls_or_empty(),
            &caps,
            crate::engine::l5::snapshot::TreeRaw::Drain(raw),
            pd,
            &crate::engine::l5::snapshot::TreeApps {
                names: Default::default(),
                source_less: crate::engine::l5::snapshot::source_less_apps(&b.dependency_apps),
            },
        );
        let call_write = model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "CallWrite")
            .expect("CallWrite");
        let rows: Vec<&str> = tree
            .callsite_resolutions
            .iter()
            .filter(|r| r.from == call_write.stable_routine_id)
            .map(|r| r.status.as_str())
            .collect();
        assert_eq!(
            rows,
            ["unfetched-dependency"],
            "precondition: CallWrite → Write is unfetched-dependency"
        );
        // D9 (#160 step 9 Task 5): the gap is the routine's `body-unavailable`,
        // never an app-level `symbol-only-boundary` (XRec has source).
        let write = model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Write" && !r.body_available)
            .expect("the hand-stated Write");
        let kinds: Vec<(&str, &str)> = tree
            .analysis_gaps
            .iter()
            .map(|g| (g.kind.as_str(), g.subject.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [("body-unavailable", write.stable_routine_id.as_str())],
            "precondition: the tree's gap for Write"
        );
        drop(tree);
        drop(target);

        // The claim, through prove's pipeline on a fresh hand-stated target.
        let inputs = crate::program::inputs::WorkspaceInputs::read(
            tmp.path(),
            &crate::program::inputs::WorkspaceNeeds {
                fingerprint_rows: true,
                ..Default::default()
            },
        );
        let r = prove_on_target(
            crate::engine::l5::detectors::default_detectors(),
            bodyless_source_row_target(tmp.path()),
            &inputs,
            "CallWrite",
            "may-commit",
            "t",
            true,
        )
        .expect("prove runs");
        let doc: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
        let result = &doc["payload"]["result"];
        assert_eq!(result["answer"], "unknown", "{}", r.json_text);
        let mut got: Vec<(String, String)> = result["blockedBy"]
            .as_array()
            .expect("blockedBy")
            .iter()
            .map(|b| {
                (
                    b["kind"].as_str().unwrap().to_string(),
                    b["detail"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                (
                    "analysis-gap".to_string(),
                    "1 analysis gap(s) in cone".to_string()
                ),
                (
                    "coverage-incomplete".to_string(),
                    "coverage status: partial".to_string()
                ),
                (
                    "unresolved-callsite".to_string(),
                    "Lib.Write in CallWrite".to_string()
                ),
            ],
            "{}",
            r.json_text
        );
    }

    /// #160 step 9 T27 (D9, spec §4.10): a source dependency app (`XRec`,
    /// precondition: `has_source`) with one body-less demanded row (`Write`,
    /// hand-stated). Assertions: the tree's gaps hold `body-unavailable` for
    /// `Write` and no `symbol-only-boundary` for the app; the cross-app
    /// inventory assembly over that tree does not panic. DISCRIMINATION: every body-less row's app back into
    /// `opaque_apps` (D9's filter removed) fails the gap assertion.
    #[test]
    fn source_app_bodyless_row_gets_body_unavailable_gap() {
        use crate::engine::l4::cone_derived::{ConeScope, WitnessScope};
        use crate::engine::l5::detector_context::{compose_capabilities, det_cone_inputs};
        use crate::engine::l5::snapshot_full::{
            FullSnapshotOptions, SnapshotKeys, SnapshotUniverse, assemble_full_snapshot,
        };
        let tmp = tempfile::tempdir().unwrap();
        crate::engine::l5::test_support::write_fixture_rule_b(tmp.path());
        let target = bodyless_source_row_target(tmp.path());
        let AnalysisTarget::CrossApp(b) = &target else {
            unreachable!()
        };
        let dep_guid = "bbbb1604-0000-0000-0000-000000000160"; // the fixture's XRec
        assert!(
            b.dependency_apps
                .iter()
                .any(|a| a.guid.eq_ignore_ascii_case(dep_guid) && a.has_source),
            "precondition: XRec ships source"
        );
        let model = &b.resolved;
        let (mut caps, raw) = compose_capabilities(
            model,
            b.rel(),
            det_cone_inputs(model, b.rel()),
            ConeScope {
                derived: true,
                raw: WitnessScope::None,
            },
            1,
        );
        let pd = std::borrow::Cow::Owned(caps.pd.take().unwrap_or_default());
        let tree = crate::engine::l5::snapshot::compose_tree(
            model,
            b.rel().cone(),
            b.dependency_calls_or_empty(),
            &caps,
            crate::engine::l5::snapshot::TreeRaw::Drain(raw),
            pd,
            &crate::engine::l5::snapshot::TreeApps {
                names: Default::default(),
                source_less: crate::engine::l5::snapshot::source_less_apps(&b.dependency_apps),
            },
        );
        let write = model
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Write" && !r.body_available)
            .expect("the hand-stated Write");
        assert!(
            tree.analysis_gaps
                .iter()
                .any(|g| g.kind == "body-unavailable" && g.subject == write.stable_routine_id),
            "body-unavailable for Write: {:?}",
            tree.analysis_gaps
        );
        assert!(
            tree.analysis_gaps
                .iter()
                .all(|g| g.kind != "symbol-only-boundary"),
            "no app-level gap for an app with source: {:?}",
            tree.analysis_gaps
        );
        let inputs = crate::program::inputs::WorkspaceInputs::read(tmp.path(), &Default::default());
        let keys = assemble_full_snapshot(
            model,
            tree,
            crate::engine::gate::cbor::CborValue::Array(vec![]),
            &FullSnapshotOptions {
                inputs: &inputs,
                driver_version: "t",
                deterministic: true,
                roots_config_ignored: false,
                universe: SnapshotUniverse::of(&target),
            },
            SnapshotKeys::Inventory,
        );
        assert_eq!(keys.len(), 5, "the inventory assembled without a panic");
    }

    /// Build a minimal DigestEntryFull for oracle tests.
    fn minimal_entry(
        coverage_status: &str,
        unresolved: Vec<UnresolvedConeItem>,
        effects: Vec<DigestEffectFull>,
        entry_diagnostics: Vec<EntryDiagnostic>,
        cone_truncated: bool,
    ) -> DigestEntryFull {
        DigestEntryFull {
            routine_id: "test-routine".to_string(),
            routine_display: "TestRoutine".to_string(),
            object_display: "".to_string(),
            routine_anchor: None,
            routine_anchors: Vec::new(),
            coverage_status: coverage_status.to_string(),
            coverage_reasons: Vec::new(),
            effects,
            unresolved,
            unresolved_literal_dead: 0,
            unresolved_literal_narrowed: 0,
            unresolved_traversal: UnresolvedTraversal {
                truncated: cone_truncated,
                max_depth: 64,
                visited_routines: 1,
                dependency_routines: 0,
            },
            entry_diagnostics,
            declaration_only: false,
            suppressed_commits: Vec::new(),
            try_root_refusal: false,
            conditional: Vec::new(),
            arm_places: Default::default(),
            not_checked: Default::default(),
            lost_unsaid: None,
            ops_run: Default::default(),
            row_changed_by: Vec::new(),
            stored: Default::default(),
        }
    }

    fn unresolved_item(open_world: Option<bool>) -> UnresolvedConeItem {
        UnresolvedConeItem {
            callsite_id: "cs".to_string(),
            callsite_file: Some("ws:src/Test.al".to_string()),
            callsite_line: Some(10),
            callsite_column: Some(8),
            callee_display: "SomeCallee".to_string(),
            status: if open_world == Some(true) {
                "open-world".to_string()
            } else {
                "unresolved".to_string()
            },
            candidates: None,
            open_world,
            closed_world_followable: false,
            publisher_scoped: false,
            arm_only: false,
            owning_routine: "test-routine".to_string(),
            owning_routine_display: "TestRoutine".to_string(),
        }
    }

    // -- open-world-dispatch oracle ------------------------------------------

    /// An unresolved item with openWorld=true produces an open-world-dispatch
    /// blocker (not an unresolved-callsite blocker).
    #[test]
    fn open_world_dispatch_blocker_kind() {
        let entry = minimal_entry(
            "complete",
            vec![unresolved_item(Some(true))],
            vec![],
            vec![],
            false,
        );
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::Unknown);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].kind, "open-world-dispatch");
        // obligations: openWorldRows=1, unresolvedCallsites=0
        assert_eq!(result.obligations.open_world_rows, 1);
        assert_eq!(result.obligations.unresolved_callsites, 0);
    }

    /// Round 2 G16: a `yes` names its first witness on the answer line, and a
    /// workspace site is that witness before a dependency one (n01: the
    /// pathed witness was a dependency activation-wizard commit). Hand-stated:
    /// a dependency COMMIT listed first, then a workspace COMMIT in a loop.
    #[test]
    fn a_yes_leads_with_a_workspace_witness() {
        let commit = |file: &str, line: u32, cond: &'static str| DigestEffectFull {
            effect_type: "COMMIT".to_string(),
            detail: vec![],
            provenance: "transitive",
            evidence: crate::engine::l5::digest_cli::FullAnchor {
                source_kind: "source",
                file: Some(file.to_string()),
                line: Some(line),
                column: None,
                excerpt: None,
            },
            via_paths: vec![],
            via_paths_truncated: false,
            conditionality: cond,
            transaction_context: crate::engine::l5::digest_cli::TX_UNKNOWN,
            guarantees: vec![],
            fact_id: format!("f{line}"),
            scoped_guarantees: vec![],
            group_resources: vec![],
            group_resource_paths: vec![],
            group_terminal_path: None,
            own_path: None,
            origin_operation_ids: vec![],
            effect_is_kt: false,
            window: None,
            may_raise: None,
            literal_unreachable: false,
            flow_notes: None,
            crossing: None,
        };
        let entry = minimal_entry(
            "complete",
            vec![],
            vec![
                commit("dep:Core:src/Wizard.al", 117, "unconditional-on-success"),
                commit("ws:src/Dispatcher.al", 228, "loop-body"),
            ],
            vec![],
            false,
        );
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::Yes);
        let text = format_prove_human(
            "TestRoutine",
            "",
            "may-commit",
            &result,
            &entry.effects,
            None,
        );
        assert!(
            text.contains(
                "  answer:   yes — COMMIT at ws:src/Dispatcher.al:229 (in a loop), and 1 more"
            ),
            "{text}"
        );
        let ws = text
            .find("[COMMIT] at ws:src/Dispatcher.al:229")
            .expect("ws row");
        let dep = text.find("dep:Core:src/Wizard.al:118").expect("dep row");
        assert!(ws < dep, "workspace site first: {text}");
    }

    /// r3 H2(b, d): among workspace witnesses, an unconditional one leads
    /// before a conditional one, whatever the input order; a witness the
    /// literal analysis rules out is never the lead; the IsHandled class is
    /// printed as a condition not evaluated, never as the guard. Hand-stated:
    /// a guarded-by-IsHandled COMMIT listed first, a literal-unreachable
    /// unconditional COMMIT, then an unconditional COMMIT.
    ///
    /// DISCRIMINATION (2026-11-08): ranking by workspace tier then path only
    /// (dropping `condition_rank` from `witness_key`) fails the first assert:
    /// the headline names `ws:src/Mail.al:124 (condition not evaluated:
    /// IsHandled pattern)`; restored, passes. Counting a literal-unreachable
    /// row (`evaluate_may_question` without `!e.literal_unreachable`) fails
    /// it too: the headline names `ws:src/Mail.al:10`; restored, passes.
    #[test]
    fn a_yes_leads_with_an_unconditional_eligible_workspace_witness() {
        let commit = |line: u32, cond: &'static str, dead: bool| DigestEffectFull {
            effect_type: "COMMIT".to_string(),
            detail: vec![],
            provenance: "transitive",
            evidence: crate::engine::l5::digest_cli::FullAnchor {
                source_kind: "source",
                file: Some("ws:src/Mail.al".to_string()),
                line: Some(line),
                column: None,
                excerpt: None,
            },
            via_paths: vec![],
            via_paths_truncated: false,
            conditionality: cond,
            transaction_context: crate::engine::l5::digest_cli::TX_UNKNOWN,
            guarantees: vec![],
            fact_id: format!("f{line}"),
            scoped_guarantees: vec![],
            group_resources: vec![],
            group_resource_paths: vec![],
            group_terminal_path: None,
            own_path: None,
            origin_operation_ids: vec![],
            effect_is_kt: false,
            window: None,
            may_raise: None,
            literal_unreachable: dead,
            crossing: None,
            flow_notes: None,
        };
        let entry = minimal_entry(
            "complete",
            vec![],
            vec![
                commit(123, "guarded-by-IsHandled", false),
                commit(9, "unconditional-on-success", true),
                commit(300, "unconditional-on-success", false),
            ],
            vec![],
            false,
        );
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::Yes);
        let text = format_prove_human(
            "TestRoutine",
            "",
            "may-commit",
            &result,
            &entry.effects,
            None,
        );
        assert!(
            text.contains(
                "  answer:   yes — COMMIT at ws:src/Mail.al:301 (unconditional on success), and 1 \
                 more"
            ),
            "{text}"
        );
        assert!(!text.contains("Mail.al:10"), "literal-unreachable: {text}");
        assert!(
            text.contains("      condition: not evaluated (IsHandled pattern)"),
            "{text}"
        );
        assert!(!text.contains("guarded-by-IsHandled"), "{text}");
    }

    /// r3 H3: an existing-effects `no` prints the one negative form, naming
    /// the effect's site and the analyzed cone; the callers' context and
    /// must questions keep their own subject.
    #[test]
    fn an_effect_no_names_its_site_in_the_analyzed_cone() {
        assert_eq!(
            negative_answer(&effect_site_noun("may-commit").unwrap()),
            "  answer:   no — no COMMIT site in the analyzed cone (every candidate decided; \
             static candidates, not an observed trace)"
        );
        assert_eq!(
            effect_site_noun("writes-table:Customer").as_deref(),
            Some("write site on Customer")
        );
        assert!(effect_site_noun("commits-on-success-path").is_none());
        assert!(effect_site_noun("callers-intercept-errors").is_none());
    }

    /// Round 2 G13: partial coverage whose only reason is interface open
    /// world, with that open-world row listed, is one blocker (the row), not
    /// two; a coverage reason no blocker lists (an opaque body) keeps
    /// `coverage-incomplete` as a blocker. Hand-stated reasons.
    #[test]
    fn coverage_incomplete_is_not_counted_twice() {
        let mut entry = minimal_entry(
            "partial",
            vec![unresolved_item(Some(true))],
            vec![],
            vec![],
            false,
        );
        entry.coverage_reasons = vec![INTERFACE_OPEN_WORLD.to_string()];
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::Unknown);
        let kinds: Vec<&str> = result
            .blocked_by
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|b| b.kind)
            .collect();
        assert_eq!(kinds, ["open-world-dispatch"], "{kinds:?}");
        entry.coverage_reasons = vec![INTERFACE_OPEN_WORLD.to_string(), "opaque-body".to_string()];
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        let kinds: Vec<&str> = result
            .blocked_by
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|b| b.kind)
            .collect();
        assert_eq!(
            kinds,
            ["coverage-incomplete", "open-world-dispatch"],
            "an unlisted reason stays a blocker: {kinds:?}"
        );
    }

    /// ENG-1198: `commit-between` gives no `no` over a cone that was not seen whole, whatever the
    /// reason: the known ones, one nobody has listed, and none at all. Hand-stated reasons.
    #[test]
    fn every_coverage_reason_blocks_a_no_of_commit_between() {
        use crate::engine::l4::combined_graph as cg;
        use crate::engine::l5::commit_between::BetweenOut;
        let between = |status: &str, reasons: &[&str], unfiltered: &ProveAnswer| {
            let mut entry = minimal_entry(status, vec![], vec![], vec![], false);
            entry.coverage_reasons = reasons.iter().map(|r| r.to_string()).collect();
            let mut u = prove(&entry, 0, &ProveQuestion::MayCommit);
            u.answer = unfiltered.clone();
            between_result(&entry, &u, &BetweenOut::default()).answer
        };
        for unfiltered in &[ProveAnswer::Yes, ProveAnswer::Unknown] {
            let seen = between("complete", &[], unfiltered);
            assert_eq!(seen, ProveAnswer::No, "the control");
            for reason in [
                "a reason nobody has listed",
                "opaque-body",
                "external-target",
                "unresolved-call",
                INTERFACE_OPEN_WORLD,
                cg::UNREADABLE_SUBSCRIBER,
                cg::RECORD_TABLE_UNRESOLVED,
                cg::PAGE_SAVE_UNDECIDED,
                cg::BINDING_UNDECIDED,
                cg::METHOD_MAYBE_NOT_FOLLOWED,
                cg::CALL_VARIES_BY_BUILD,
                cg::STATEMENT_VARIES_BY_BUILD,
                cg::SOURCE_LOST,
                cg::EXPRESSION_NOT_FOLLOWED,
            ] {
                let is = between("partial", &[reason], unfiltered);
                assert_eq!(is, ProveAnswer::Unknown, "{reason}");
            }
            let unknown = between("unknown", &[], unfiltered);
            assert_eq!(unknown, ProveAnswer::Unknown, "no reason given");
        }
    }

    /// Verify that open-world rows do NOT contribute to unresolvedCallsites.
    #[test]
    fn open_world_counted_separately_from_unresolved() {
        let entry = minimal_entry(
            "complete",
            vec![
                unresolved_item(None),       // → unresolvedCallsites
                unresolved_item(Some(true)), // → openWorldRows
            ],
            vec![],
            vec![],
            false,
        );
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.obligations.unresolved_callsites, 1);
        assert_eq!(result.obligations.open_world_rows, 1);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
        // Two blockers: one unresolved-callsite, one open-world-dispatch
        assert_eq!(blockers.len(), 2);
        let kinds: Vec<&str> = blockers.iter().map(|b| b.kind).collect();
        assert!(kinds.contains(&"unresolved-callsite"));
        assert!(kinds.contains(&"open-world-dispatch"));
    }

    // -- analysis-gap oracle ------------------------------------------------

    /// Gaps in cone produce an analysis-gap blocker with count in the detail.
    #[test]
    fn analysis_gap_blocker_kind() {
        let entry = minimal_entry("complete", vec![], vec![], vec![], false);
        let result = prove(&entry, 3, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::Unknown);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].kind, "analysis-gap");
        assert!(
            blockers[0].detail.contains("3"),
            "detail should mention gap count: {}",
            blockers[0].detail
        );
        assert_eq!(result.obligations.analysis_gaps, 3);
    }

    // -- cone-truncated oracle ----------------------------------------------

    /// cone_truncated=true produces a cone-truncated blocker.
    #[test]
    fn cone_truncated_blocker_kind() {
        let entry = minimal_entry("complete", vec![], vec![], vec![], true);
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::Unknown);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].kind, "cone-truncated");
        assert!(result.obligations.cone_truncated);
    }

    // -- witness-truncated oracle -------------------------------------------

    /// G22: another effect's truncated via paths do not block a MAY `no`: the
    /// effect is still listed, only its paths are capped, so it cannot hide a
    /// match. The MUST question still blocks on a COMMIT whose paths were cut
    /// short ([`a_truncated_commit_still_blocks_the_must_question`]).
    #[test]
    fn a_truncated_witness_does_not_block_a_may_no() {
        use crate::engine::l5::conditionality::UNKNOWN;
        let effect = DigestEffectFull {
            effect_type: "EVENT_PUBLISH".to_string(),
            detail: vec![],
            provenance: "direct",
            evidence: FullAnchor {
                source_kind: "source",
                file: Some("ws:src/Test.al".to_string()),
                line: Some(5),
                column: Some(4),
                excerpt: None,
            },
            via_paths: vec![],
            via_paths_truncated: true, // ← the key flag
            conditionality: UNKNOWN,
            transaction_context: crate::engine::l5::digest_cli::TX_UNKNOWN,
            guarantees: vec![],
            fact_id: "abcdef1234567890".to_string(),
            scoped_guarantees: vec![],
            group_resources: vec![],
            group_resource_paths: vec![],
            group_terminal_path: None,
            own_path: None,
            origin_operation_ids: vec![],
            effect_is_kt: false,
            window: None,
            may_raise: None,
            literal_unreachable: false,
            flow_notes: None,
            crossing: None,
        };
        let entry = minimal_entry("complete", vec![], vec![effect], vec![], false);
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::No, "{:?}", result.blocked_by);
        assert!(result.blocked_by.is_none());
    }

    /// ENG-382 (design §2): the `binding-undecided` coverage reason comes from an undecided
    /// site's `Unknown` edge, which is also a listed unresolved item. It is listed by that
    /// item's `unresolved-callsite` blocker (no second `coverage-incomplete`), and with the
    /// item there it never answers `no`. Hand-stated: the reason and one item.
    /// DISCRIMINATION: map `BINDING_UNDECIDED` to `None` in
    /// `blocker_kind_of_coverage_reason` → a `coverage-incomplete` blocker joins; this fails.
    #[test]
    fn eng382_an_undecided_reason_is_an_unresolved_callsite() {
        let mut entry = minimal_entry(
            "partial",
            vec![unresolved_item(None)],
            vec![],
            vec![],
            false,
        );
        entry.coverage_reasons = vec![BINDING_UNDECIDED.to_string()];
        let r = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(r.answer, ProveAnswer::Unknown);
        let kinds: Vec<&str> = r
            .blocked_by
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|b| b.kind)
            .collect();
        assert_eq!(kinds, vec!["unresolved-callsite"]);
    }

    /// The MUST question judges "unconditional" over a COMMIT's paths, so a
    /// COMMIT with truncated paths blocks it with `witness-truncated`.
    #[test]
    fn a_truncated_commit_still_blocks_the_must_question() {
        let commit = DigestEffectFull {
            effect_type: "COMMIT".to_string(),
            detail: vec![],
            provenance: "direct",
            evidence: FullAnchor {
                source_kind: "source",
                file: Some("ws:src/Test.al".to_string()),
                line: Some(5),
                column: Some(4),
                excerpt: None,
            },
            via_paths: vec![],
            via_paths_truncated: true,
            conditionality: crate::engine::l5::conditionality::UNCONDITIONAL,
            transaction_context: crate::engine::l5::digest_cli::TX_UNKNOWN,
            guarantees: vec![],
            fact_id: "abcdef1234567890".to_string(),
            scoped_guarantees: vec![],
            group_resources: vec![],
            group_resource_paths: vec![],
            group_terminal_path: None,
            own_path: None,
            origin_operation_ids: vec![],
            effect_is_kt: false,
            window: None,
            may_raise: None,
            literal_unreachable: false,
            flow_notes: None,
            crossing: None,
        };
        let entry = minimal_entry("complete", vec![], vec![commit], vec![], false);
        let result = prove(&entry, 0, &ProveQuestion::CommitsOnSuccessPath);
        assert_eq!(result.answer, ProveAnswer::Unknown);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
        assert!(
            blockers.iter().any(|b| b.kind == "witness-truncated"),
            "expected witness-truncated blocker; got: {:?}",
            blockers.iter().map(|b| b.kind).collect::<Vec<_>>()
        );
    }

    /// G22: an unavailable evidence anchor does not block a MAY `no` either: the
    /// effect it belongs to is still listed.
    #[test]
    fn evidence_unavailable_does_not_block_a_may_no() {
        let entry = minimal_entry(
            "complete",
            vec![],
            vec![],
            vec![EntryDiagnostic {
                kind: "evidence-unavailable",
                effect_type: Some("COMMIT".to_string()),
                fact_subject: Some("some-fact".to_string()),
                fact_id: None,
                operation_id: None,
                reason: None,
            }],
            false,
        );
        let result = prove(&entry, 0, &ProveQuestion::MayCommit);
        assert_eq!(result.answer, ProveAnswer::No, "{:?}", result.blocked_by);
        assert!(result.blocked_by.is_none());
    }

    // -- Blocker sort oracle ------------------------------------------------

    /// Blockers are sorted deterministically by the FULL key tier:
    /// (kind, anchor file, anchor line, detail). This drives all four tiers:
    ///   - kind:   "analysis-gap" < "open-world-dispatch" < "unresolved-callsite"
    ///   - file:   same file for the two unresolved-callsite rows
    ///   - line:   5 before 20
    ///   - detail: "A in TestRoutine" < "Z in TestRoutine"
    #[test]
    fn blockers_are_deterministically_sorted() {
        // Two unresolved-callsite items in reverse callee/line order, one open-world
        // item, plus an analysis gap (count > 0). The expected sorted output exercises
        // every tier of the key.
        let entry = minimal_entry(
            "complete",
            vec![
                {
                    let mut item = unresolved_item(None);
                    item.callee_display = "Z".to_string();
                    item.callsite_line = Some(20);
                    item
                },
                {
                    let mut item = unresolved_item(None);
                    item.callee_display = "A".to_string();
                    item.callsite_line = Some(5);
                    item
                },
                {
                    let mut item = unresolved_item(Some(true));
                    item.callee_display = "OW".to_string();
                    item.callsite_line = Some(9);
                    item
                },
            ],
            vec![],
            vec![],
            false,
        );
        // gaps_in_cone_count = 2 → one analysis-gap blocker
        let result = prove(&entry, 2, &ProveQuestion::MayCommit);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);

        // Expected canonical order: analysis-gap < open-world-dispatch < unresolved-callsite,
        // and within unresolved-callsite (same file) by line then detail.
        let seq: Vec<(&str, Option<u32>, &str)> = blockers
            .iter()
            .map(|b| {
                (
                    b.kind,
                    b.anchor.as_ref().and_then(|a| a.line),
                    b.detail.as_str(),
                )
            })
            .collect();
        assert_eq!(
            seq,
            vec![
                ("analysis-gap", None, "2 analysis gap(s) in cone"),
                ("open-world-dispatch", Some(9), "OW in TestRoutine"),
                ("unresolved-callsite", Some(5), "A in TestRoutine"),
                ("unresolved-callsite", Some(20), "Z in TestRoutine"),
            ],
            "blockers must be sorted by (kind, file, line, detail) tiers"
        );
    }

    // -- #1 symbol-evidence anchor survives oracle --------------------------

    /// A non-unconditional COMMIT whose evidence has sourceKind "symbol" (a `.app`
    /// dependency routine) STILL produces a blocker with the FULL anchor (incl. excerpt),
    /// because the TS gate is `sourceKind !== "unavailable"` (BOTH source AND symbol),
    /// not `== "source"`. Corpus-invisible — the prove corpus only has "source" commits.
    #[test]
    fn non_unconditional_symbol_evidence_keeps_anchor() {
        use crate::engine::l5::conditionality::LOOP_BODY;
        let effect = DigestEffectFull {
            effect_type: "COMMIT".to_string(),
            detail: vec![],
            provenance: "transitive",
            evidence: FullAnchor {
                source_kind: "symbol", // ← from a .app symbol routine
                file: Some("app:dep/src/Sym.al".to_string()),
                line: Some(42),
                column: Some(8),
                excerpt: Some("Commit()".to_string()),
            },
            via_paths: vec![],
            via_paths_truncated: false,
            conditionality: LOOP_BODY, // non-unconditional
            transaction_context: crate::engine::l5::digest_cli::TX_UNKNOWN,
            guarantees: vec![],
            fact_id: "1234567890abcdef".to_string(),
            scoped_guarantees: vec![],
            group_resources: vec![],
            group_resource_paths: vec![],
            group_terminal_path: None,
            own_path: None,
            origin_operation_ids: vec![],
            effect_is_kt: false,
            window: None,
            may_raise: None,
            literal_unreachable: false,
            flow_notes: None,
            crossing: None,
        };
        let entry = minimal_entry("complete", vec![], vec![effect], vec![], false);
        let result = prove(&entry, 0, &ProveQuestion::CommitsOnSuccessPath);
        assert_eq!(result.answer, ProveAnswer::Unknown);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
        let nu = blockers
            .iter()
            .find(|b| b.kind == "non-unconditional-effect-exists")
            .expect("expected non-unconditional-effect-exists blocker");
        let anchor = nu
            .anchor
            .as_ref()
            .expect("symbol-evidence anchor must survive (sourceKind != unavailable)");
        assert_eq!(anchor.source_kind, "symbol");
        assert_eq!(anchor.file.as_deref(), Some("app:dep/src/Sym.al"));
        assert_eq!(anchor.line, Some(42));
        assert_eq!(
            anchor.excerpt.as_deref(),
            Some("Commit()"),
            "the full evidence anchor (incl. excerpt) must be kept"
        );
    }

    /// Counter-case: an "unavailable" evidence anchor on a non-unconditional COMMIT
    /// drops the blocker anchor (the only sourceKind that drops it).
    #[test]
    fn non_unconditional_unavailable_evidence_drops_anchor() {
        use crate::engine::l5::conditionality::LOOP_BODY;
        let effect = DigestEffectFull {
            effect_type: "COMMIT".to_string(),
            detail: vec![],
            provenance: "transitive",
            evidence: FullAnchor {
                source_kind: "unavailable",
                file: None,
                line: None,
                column: None,
                excerpt: None,
            },
            via_paths: vec![],
            via_paths_truncated: false,
            conditionality: LOOP_BODY,
            transaction_context: crate::engine::l5::digest_cli::TX_UNKNOWN,
            guarantees: vec![],
            fact_id: "fedcba0987654321".to_string(),
            scoped_guarantees: vec![],
            group_resources: vec![],
            group_resource_paths: vec![],
            group_terminal_path: None,
            own_path: None,
            origin_operation_ids: vec![],
            effect_is_kt: false,
            window: None,
            may_raise: None,
            literal_unreachable: false,
            flow_notes: None,
            crossing: None,
        };
        let entry = minimal_entry("complete", vec![], vec![effect], vec![], false);
        let result = prove(&entry, 0, &ProveQuestion::CommitsOnSuccessPath);
        let blockers = result.blocked_by.as_deref().unwrap_or(&[]);
        let nu = blockers
            .iter()
            .find(|b| b.kind == "non-unconditional-effect-exists")
            .expect("expected non-unconditional-effect-exists blocker");
        assert!(
            nu.anchor.is_none(),
            "unavailable evidence must drop the blocker anchor"
        );
    }

    /// Final CDO output review, item 1: the human `blockedBy:` block groups
    /// the blockers by kind (first-seen order), states each kind's count
    /// split by where the call site is, and lists at most
    /// [`BLOCKERS_PER_KIND`] items per kind, workspace ones first; the rest
    /// are counted on one line that also states the kind's total.
    /// `--detail` lists every item. Hand-stated blockers: one coverage row
    /// (no anchor) and five open-world rows whose two workspace ones come
    /// LAST in the engine's order, so only a workspace-first sort lists them.
    ///
    /// Discrimination (2026-11-05): dropping `items.sort_by_key(...)` in
    /// `blocker_lines` fails at "workspace ones first" (the first dependency
    /// row is listed); restored, passes.
    #[test]
    fn human_blockers_fold_by_kind_workspace_first() {
        let at = |file: Option<&str>, line: u32| {
            file.map(|f| BlockerAnchor {
                source_kind: "source".to_string(),
                file: Some(f.to_string()),
                line: Some(line),
                column: None,
                excerpt: None,
            })
        };
        let b = |kind, detail: &str, anchor| ProveBlocker {
            kind,
            detail: detail.to_string(),
            anchor,
        };
        let blockers = vec![
            b("coverage-incomplete", "coverage status: partial", None),
            b(
                "open-world-dispatch",
                "D1 in A",
                at(Some("dep:Base:a.al"), 0),
            ),
            b(
                "open-world-dispatch",
                "D2 in A",
                at(Some("dep:Base:a.al"), 1),
            ),
            b("open-world-dispatch", "N1 in B", None),
            b("open-world-dispatch", "W1 in C", at(Some("ws:src/c.al"), 2)),
            b("open-world-dispatch", "W2 in C", at(Some("ws:src/c.al"), 3)),
        ];
        let lines = blocker_lines(&blockers, false, None);
        let text = lines.join("\n");
        assert_eq!(
            lines[0],
            "  blockedBy: 6 blockers in 2 kinds (at most 3 each, workspace ones first; \
             --detail lists every one)",
            "{text}"
        );
        assert_eq!(lines[1], "    coverage incomplete: 1", "no place: {text}");
        assert_eq!(lines[2], "      coverage status: partial", "{text}");
        assert_eq!(
            lines[3],
            "    interface dispatch (open world): 5 (2 in this workspace, 2 in dependency code, 1 not placed)",
            "{text}"
        );
        assert_eq!(
            &lines[4..6],
            [
                "      W1 in C @ ws:src/c.al:3",
                "      W2 in C @ ws:src/c.al:4"
            ],
            "workspace ones first: {text}"
        );
        assert_eq!(lines[6], "      D1 in A @ dep:Base:a.al:1", "{text}");
        assert_eq!(
            lines[7], "      … +2 blockers (of 5 blockers; --detail lists them)",
            "{text}"
        );
        assert_eq!(lines.len(), 8, "{text}");
        // --detail: every item, the same grouping.
        let all = blocker_lines(&blockers, true, None);
        assert_eq!(all[0], "  blockedBy: 6 blockers in 2 kinds", "{all:?}");
        assert_eq!(all.len(), 1 + 2 + 1 + 5, "{all:?}");
        assert!(all.iter().all(|l| !l.contains("… +")), "{all:?}");
    }
}
