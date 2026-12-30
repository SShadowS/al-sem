//! Global database triggers: per (table, operation), whether the platform runs
//! them, and which subscribers decide it and which run (ENG-167, shared with
//! ENG-201's explain / prove / query effects).
//!
//! # The Business Central facts this relies on
//!
//! Measured on BC 28.4 (kraken sidecar, 2026-11-25,
//! `/work/.al-sem/engine-notes/eng201-probe/MEASURED.md`):
//!
//! - Codeunit 2000000002 "Global Triggers" raises
//!   `GetDatabaseTableTriggerSetup(TableId, var OnDatabaseInsert, var
//!   OnDatabaseModify, var OnDatabaseDelete, var OnDatabaseRename)` ONCE per
//!   table per session, at the table's first write, and caches the answer.
//! - An enabled table runs `OnDatabase<Op>` on every write of that kind,
//!   `RunTrigger = false` included (`Insert(false)`, `Modify(false)`).
//! - A temporary record never runs it (unlike table events).
//! - `ModifyAll`/`DeleteAll` run it once per row.
//! - A setup subscriber with no table filter turns the kind on for every table
//!   it reaches; one bound later with `BindSubscription` reaches only tables
//!   not yet set up in that session.
//!
//! That probe measured the direct `OnDatabase<Op>` dispatch of codeunit
//! 2000000002 only: not the `GetGlobalTableTriggerMask` / `OnGlobal<Op>`
//! path, and not codeunit 49's re-publication. Those are read from the code
//! as described below, never measured; the CDO census is this module's own
//! output, not a run-time check of them.
//!
//! Per-call-site facts (temporary records, row multiplicity, the session
//! cache) are the caller's; this module answers per table and operation.
//!
//! # Enablement and dispatch
//!
//! A setup subscriber decides whether the platform raises an operation's
//! event (enablement); a runner subscriber is then dispatched like any
//! subscriber (dispatch). Both carry their own conditions: a subscriber
//! declared in an `#if` arm its app's symbols do not compile neither enables
//! nor runs; one in an arm they cannot decide, or a manual one
//! (`EventSubscriberInstance = Manual`), only may. An enabled operation whose
//! runners all only may run is `Conditional`, and [`OpVerdict::conditional_runners`]
//! names each such runner with its condition.
//!
//! # Channels
//!
//! [`Channel::GlobalTriggers`]: subscribers of codeunit 2000000002 itself.
//! [`Channel::GlobalTriggerManagement`]: the Base Application's codeunit 49
//! "GlobalTriggerManagement" subscribes to every Global Triggers event and
//! re-publishes them: `OnAfterGetDatabaseTableTriggerSetup` (raised with the
//! flags, unconditionally, from its own setup subscriber) is a second setup
//! source, and `OnBeforeOnDatabase<Op>`/`OnAfterOnDatabase<Op>` subscribers run
//! when its `OnDatabase<Op>` subscriber runs (Change Log subscribes there). The
//! `OnGlobal<Op>` family (`GetGlobalTableTriggerMask` / its re-publication)
//! is read too, but the mask's bits are not decoded: a setup that touches the
//! mask is `Conditional`.
//!
//! # Verdicts
//!
//! Per (table, op), over the setup subscribers of a family whose runners exist:
//! [`Verdict::On`] (a static setup whose literal `TableId` tests name the table,
//! or with no table filter, sets the op's flag unconditionally),
//! [`Verdict::Conditional`] (the flag is set under a run-time test or passed to
//! another routine, a manual `BindSubscription` setup, or channel 2 when codeunit
//! 49's own setup subscriber is not in loaded source), [`Verdict::Off`],
//! [`Verdict::Unknown`] (a setup body not read: unreadable, or a non-local
//! subscriber found in a symbol-only app's symbols; or an `[EventSubscriber]`
//! the engine could not read that may be one). Combined `On > Unknown >
//! Conditional > Off`. A symbol-only app's LOCAL subscribers are not in its
//! symbols at all (alc 18.0.41), and most subscribers are local: the verdict
//! stays the visible code's (a blanket unknown is no answer), and every
//! [`OpVerdict`] states the gap, [`OpVerdict::not_searched`], one entry per
//! such package (never a silent no).

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::{
    AlFile, BinaryOp, BlockId, BlockItem, ExprId, ExprKind, Literal, RoutineDecl, StmtId, StmtKind,
    UnaryOp,
};

use super::table_events::{InventoryApp, RoutineLoc, TableEventInventory, TableRef};
use super::workspace::Model;

/// The system codeunit that raises the database and global triggers.
pub const GLOBAL_TRIGGERS_ID: i64 = 2_000_000_002;
/// The Base Application codeunit that re-publishes them.
pub const GLOBAL_TRIGGER_MANAGEMENT_ID: i64 = 49;
const GLOBAL_TRIGGER_MANAGEMENT: &str = "globaltriggermanagement";

/// A record operation the global triggers fire for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DbOp {
    Insert,
    Modify,
    Delete,
    Rename,
}

impl DbOp {
    pub const ALL: [DbOp; 4] = [DbOp::Insert, DbOp::Modify, DbOp::Delete, DbOp::Rename];

    /// `insert`, `modify`, `delete`, `rename`.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            DbOp::Insert => "insert",
            DbOp::Modify => "modify",
            DbOp::Delete => "delete",
            DbOp::Rename => "rename",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Where a global-trigger subscription is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Channel {
    /// Codeunit 2000000002 "Global Triggers".
    GlobalTriggers,
    /// The Base Application's codeunit 49 "GlobalTriggerManagement".
    GlobalTriggerManagement,
}

/// The channel an `[EventSubscriber]` on `object_type`/`id`/`name` (as
/// written, `name` folded or not) is on; `bound`: the publisher object it bound
/// to (declared id, name). `None`: not a global-trigger publisher.
///
/// A bound publisher decides by its identity alone: a codeunit that only
/// shares the written name `GlobalTriggerManagement` is not codeunit 49 (the
/// caller passes codeunit 49's id only for the Base Application's). With no
/// binding the written number or name is all there is: a possible match.
#[must_use]
pub fn channel_of(
    object_type: &str,
    id: Option<i64>,
    name: &str,
    bound: Option<(Option<i64>, &str)>,
) -> Option<Channel> {
    if !object_type.eq_fold_identifier("codeunit") {
        return None;
    }
    let gtm = |n: &str| n.fold_identifier() == GLOBAL_TRIGGER_MANAGEMENT;
    if let Some((declared, bound_name)) = bound {
        return if declared == Some(GLOBAL_TRIGGERS_ID) {
            Some(Channel::GlobalTriggers)
        } else if declared == Some(GLOBAL_TRIGGER_MANAGEMENT_ID) && gtm(bound_name) {
            Some(Channel::GlobalTriggerManagement)
        } else {
            None
        };
    }
    let name = name.fold_identifier();
    if id == Some(GLOBAL_TRIGGERS_ID) || name == "global triggers" {
        Some(Channel::GlobalTriggers)
    } else if gtm(&name) || (name.is_empty() && id == Some(GLOBAL_TRIGGER_MANAGEMENT_ID)) {
        Some(Channel::GlobalTriggerManagement)
    } else {
        None
    }
}

/// Which setup family an event of `channel` is (folded name).
fn setup_family(channel: Channel, event_lc: &str) -> Option<Family> {
    match (channel, event_lc) {
        (Channel::GlobalTriggers, "getdatabasetabletriggersetup")
        | (Channel::GlobalTriggerManagement, "onaftergetdatabasetabletriggersetup") => {
            Some(Family::Database)
        }
        (Channel::GlobalTriggers, "getglobaltabletriggermask")
        | (Channel::GlobalTriggerManagement, "onaftergetglobaltabletriggermask") => {
            Some(Family::Mask)
        }
        _ => None,
    }
}

/// Whether `event_lc` of `channel` is a setup event.
#[must_use]
pub fn is_setup_event(channel: Channel, event_lc: &str) -> bool {
    setup_family(channel, event_lc).is_some()
}

/// Which family and operation a runner event of `channel` runs for.
fn runner_of(channel: Channel, event_lc: &str) -> Option<(Family, DbOp)> {
    let (family, rest) = match channel {
        Channel::GlobalTriggers => {
            if let Some(r) = event_lc.strip_prefix("ondatabase") {
                (Family::Database, r)
            } else {
                (Family::Mask, event_lc.strip_prefix("onglobal")?)
            }
        }
        Channel::GlobalTriggerManagement => {
            let r = event_lc
                .strip_prefix("onafteron")
                .or_else(|| event_lc.strip_prefix("onbeforeon"))?;
            if let Some(r) = r.strip_prefix("database") {
                (Family::Database, r)
            } else {
                (Family::Mask, r.strip_prefix("global")?)
            }
        }
    };
    let op = DbOp::ALL.into_iter().find(|o| o.word() == rest)?;
    Some((family, op))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// `GetDatabaseTableTriggerSetup` / `OnDatabase<Op>`.
    Database,
    /// `GetGlobalTableTriggerMask` / `OnGlobal<Op>`.
    Mask,
}

/// A table a literal names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TableLiteral {
    Number(i64),
    /// Folded.
    Name(String),
}

impl TableLiteral {
    #[must_use]
    pub fn names(&self, t: &TableRef) -> bool {
        match self {
            TableLiteral::Number(n) => t.number == Some(*n),
            TableLiteral::Name(n) => *n == t.name.fold_identifier(),
        }
    }
}

/// How a setup subscriber sets one operation's flag (past its table filter).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum FlagSet {
    /// It never touches the flag.
    Never,
    /// `Flag := true` at the top level: for every table the filter leaves.
    Always,
    /// `Flag := true` at the top level of a last literal `if`/`case` branch:
    /// for these tables.
    ForTables(Vec<TableLiteral>),
    /// Anything else: set under a run-time test, passed to another routine, …
    Runtime(String),
}

/// What a setup subscriber's body decides.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SetupScope {
    /// Read. `filter`: one set per leading literal guard; a table passes when
    /// EVERY set names it (each literal resolved against the table, so a
    /// number in one guard and a name in another agree). Empty: no table
    /// filter, kept as its own state, never expanded. `flags`: per [`DbOp`]
    /// (`DbOp as usize`).
    Read {
        filter: Vec<Vec<TableLiteral>>,
        flags: [FlagSet; 4],
    },
    /// Not read (why).
    Unreadable(String),
}

/// A verdict for one (table, op).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Off,
    Conditional(String),
    Unknown(String),
    On,
}

impl Verdict {
    /// `On > Unknown > Conditional > Off`.
    fn rank(&self) -> u8 {
        match self {
            Verdict::Off => 0,
            Verdict::Conditional(_) => 1,
            Verdict::Unknown(_) => 2,
            Verdict::On => 3,
        }
    }

    /// `on`, `conditional`, `off`, `unknown`.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Verdict::Off => "off",
            Verdict::Conditional(_) => "conditional",
            Verdict::Unknown(_) => "unknown",
            Verdict::On => "on",
        }
    }

    /// The reason of a `Conditional` or `Unknown`.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        match self {
            Verdict::Conditional(r) | Verdict::Unknown(r) => Some(r),
            _ => None,
        }
    }
}

/// One (table, op)'s answer: the verdict, the setup subscribers that decide it
/// (those giving the winning verdict) and the subscribers that may run on
/// this (table, op) (`OnDatabase<Op>`/`OnGlobal<Op>` and codeunit 49's
/// re-published `OnBefore`/`OnAfterOnDatabase<Op>`), only of a family whose
/// own verdict is not `Off` (none when the verdict is `Off`). Sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpVerdict {
    pub verdict: Verdict,
    pub setups: Vec<RoutineLoc>,
    pub runners: Vec<RoutineLoc>,
    /// The runners (each also in `runners`) that only may run, with why: a
    /// manual subscriber, one in an `#if` arm the app's symbols cannot
    /// decide, or one of a family whose own verdict is below this one (the
    /// mask family `Conditional` beside an `On` database family). Sorted.
    pub conditional_runners: Vec<(RoutineLoc, String)>,
    /// The stated gap: each package loaded from symbols only that declares a
    /// codeunit. A symbol file holds no local method, and most subscribers
    /// are local, so their local subscribers were not searched. The verdict
    /// is the visible code's; this list says what it could not see.
    pub not_searched: Vec<InventoryApp>,
}

/// The decider over one model's inventory (built once per model, in
/// `program_event_graph`).
pub struct GlobalTriggers<'m> {
    inv: &'m TableEventInventory,
    /// Table index by folded internal id, built once (a caller asks per site).
    by_id: std::collections::HashMap<String, usize>,
}

/// The model's global-trigger decider.
///
/// # Panics
/// When the model was built without the inventory (declare
/// `ViewNeeds::table_events`; [`super::events::ProgramEvents::tables`]).
#[must_use]
pub fn global_triggers(model: &Model) -> GlobalTriggers<'_> {
    GlobalTriggers::new(model.events.tables())
}

/// A table no literal can name: the answer for "any table".
fn nameless() -> TableRef {
    TableRef {
        app_guid: String::new(),
        number: None,
        name: "\u{0}".to_string(),
    }
}

impl<'m> GlobalTriggers<'m> {
    #[must_use]
    pub fn new(inv: &'m TableEventInventory) -> Self {
        let by_id = inv
            .tables
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id().fold_identifier(), i))
            .collect();
        GlobalTriggers { inv, by_id }
    }

    /// The table with internal id `{guid}/table/{n}` (the model's table id).
    #[must_use]
    pub fn table(&self, table_id: &str) -> Option<&'m TableRef> {
        self.by_id
            .get(&table_id.fold_identifier())
            .map(|&i| &self.inv.tables[i])
    }

    /// The verdict for a table no literal test names (what a setup with no
    /// filter or a run-time test gives every table).
    #[must_use]
    pub fn any_table(&self, op: DbOp) -> OpVerdict {
        self.verdict(&nameless(), op)
    }

    /// The verdict for `table`'s `op`.
    #[must_use]
    pub fn verdict(&self, table: &TableRef, op: DbOp) -> OpVerdict {
        let db = self.family(table, op, Family::Database);
        let mask = self.family(table, op, Family::Mask);
        let top = db.verdict.rank().max(mask.verdict.rank());
        let mut runners: Vec<RoutineLoc> = Vec::new();
        let mut conditional_runners: Vec<(RoutineLoc, String)> = Vec::new();
        let mut setups: Vec<RoutineLoc> = Vec::new();
        let mut verdict = Verdict::Off;
        // Each family's runners run only when that family's own verdict lets
        // them: an Off family adds none, a lower one adds them as conditional.
        for (word, f) in [("database", db), ("global mask", mask)] {
            if f.verdict == Verdict::Off {
                continue;
            }
            if f.verdict.rank() < top {
                let why = match f.verdict.reason() {
                    Some(r) => format!("its {word} trigger is {} ({r})", f.verdict.word()),
                    None => format!("its {word} trigger is {}", f.verdict.word()),
                };
                conditional_runners.extend(f.runners.iter().map(|r| (r.clone(), why.clone())));
            } else {
                setups.extend(f.setups);
                verdict = match (verdict, f.verdict) {
                    // Two families at one rank: every reason.
                    (Verdict::Conditional(a), Verdict::Conditional(b)) => {
                        Verdict::Conditional(format!("{a}; {b}"))
                    }
                    (Verdict::Unknown(a), Verdict::Unknown(b)) => {
                        Verdict::Unknown(format!("{a}; {b}"))
                    }
                    (_, v) => v,
                };
            }
            conditional_runners.extend(f.conditional_runners);
            runners.extend(f.runners);
        }
        runners.sort();
        runners.dedup();
        conditional_runners.sort();
        conditional_runners.dedup();
        setups.sort();
        setups.dedup();
        OpVerdict {
            verdict,
            setups,
            runners,
            conditional_runners,
            not_searched: self.inv.unseen_code_apps().cloned().collect(),
        }
    }

    /// Whether every table gets the same answer for `op`: no setup that
    /// counts for it names a table (no literal filter, no literal test).
    #[must_use]
    pub fn table_independent(&self, op: DbOp) -> bool {
        self.inv.global.iter().all(|g| match &g.setup {
            Some(SetupScope::Read { filter, flags }) => {
                filter.is_empty() && !matches!(flags[op.index()], FlagSet::ForTables(_))
            }
            _ => true,
        })
    }

    /// The tables a write to a table not known may be on, where setups tell tables apart: every one
    /// declared, and a stand-in for each a setup names that no loaded app declares (by number, by
    /// name, and by both, as one setup's guards may name one table in two ways).
    pub(crate) fn tables_named_or_declared(&self) -> Vec<TableRef> {
        let mut out = self.inv.tables.clone();
        for g in &self.inv.global {
            let Some(SetupScope::Read { filter, flags }) = &g.setup else {
                continue;
            };
            let named = flags.iter().filter_map(|f| match f {
                FlagSet::ForTables(tables) => Some(tables),
                _ => None,
            });
            let (mut numbers, mut names) = (vec![None], vec![nameless().name]);
            for l in filter.iter().chain(named).flatten() {
                match l {
                    _ if self.inv.tables.iter().any(|t| l.names(t)) => {}
                    TableLiteral::Number(n) => numbers.push(Some(*n)),
                    TableLiteral::Name(n) => names.push(n.clone()),
                }
            }
            for number in numbers {
                out.extend(names.iter().map(|name| TableRef {
                    app_guid: String::new(),
                    number,
                    name: name.clone(),
                }));
            }
        }
        out
    }

    /// The `[EventSubscriber]`s the engine could not read that may be on an
    /// event of either channel `want` accepts.
    fn unreadable(
        &self,
        want: &dyn Fn(Channel, &str) -> bool,
    ) -> Vec<&'m super::table_events::UnreadableSub> {
        let publishers = [
            (
                Channel::GlobalTriggers,
                "Global Triggers",
                GLOBAL_TRIGGERS_ID,
            ),
            (
                Channel::GlobalTriggerManagement,
                "GlobalTriggerManagement",
                GLOBAL_TRIGGER_MANAGEMENT_ID,
            ),
        ];
        self.inv
            .unreadable
            .iter()
            .filter(|u| {
                publishers.iter().any(|(c, name, id)| {
                    all_events(*c)
                        .iter()
                        .filter(|e| want(*c, e))
                        .any(|e| u.may_match_codeunit(name, *id, e))
                })
            })
            .collect()
    }

    fn family(&self, table: &TableRef, op: DbOp, family: Family) -> OpVerdict {
        // A runner its app's symbols do not compile never runs.
        let runner_subs: Vec<&super::table_events::GlobalTriggerSub> = self
            .inv
            .global
            .iter()
            .filter(|g| runner_of(g.channel, &g.event_lc) == Some((family, op)))
            .filter(|g| !g.compiled_out())
            .collect();
        let runners: Vec<RoutineLoc> = runner_subs.iter().map(|g| g.subscriber.clone()).collect();
        let mut conditional_runners: Vec<(RoutineLoc, String)> = runner_subs
            .iter()
            .filter_map(|g| g.dispatch_condition().map(|c| (g.subscriber.clone(), c)))
            .collect();
        let off = |runners: Vec<RoutineLoc>| OpVerdict {
            verdict: Verdict::Off,
            setups: Vec::new(),
            runners,
            conditional_runners: Vec::new(),
            not_searched: Vec::new(),
        };
        let unreadable_runners: Vec<RoutineLoc> = self
            .unreadable(&|c, e| runner_of(c, e) == Some((family, op)))
            .into_iter()
            .map(|u| u.subscriber.clone())
            .collect();
        if runners.is_empty() && unreadable_runners.is_empty() {
            return off(runners);
        }
        // Channel 2 is raised by codeunit 49's own setup subscriber: read
        // from source, it raises `OnAfterGetDatabaseTableTriggerSetup` at its
        // top level before any exit (`GlobalTriggerSub::republishes`).
        // The relay itself must be dispatched in every build and session:
        // not compiled out, not under an undecided `#if`, not manual.
        let gtm_setup_loaded = self
            .inv
            .global
            .iter()
            .any(|g| g.republishes && !g.compiled_out() && !g.preproc_undecided() && !g.manual);
        let mut decided: Vec<(Verdict, RoutineLoc)> = Vec::new();
        for g in &self.inv.global {
            // A setup its app's symbols do not compile enables nothing.
            if setup_family(g.channel, &g.event_lc) != Some(family) || g.compiled_out() {
                continue;
            }
            let v = match &g.setup {
                None | Some(SetupScope::Unreadable(_)) => Verdict::Unknown(format!(
                    "the body of setup subscriber {} was not read{}",
                    g.subscriber.routine,
                    match &g.setup {
                        Some(SetupScope::Unreadable(why)) => format!(" ({why})"),
                        _ => String::new(),
                    }
                )),
                Some(SetupScope::Read { filter, flags }) => {
                    if !filter.iter().all(|f| f.iter().any(|l| l.names(table))) {
                        Verdict::Off
                    } else {
                        // The table test first: a mask set only for other
                        // tables is off for this one, its bits unread or not.
                        let v = match &flags[op.index()] {
                            FlagSet::Never => Verdict::Off,
                            FlagSet::Always => Verdict::On,
                            FlagSet::ForTables(ts) => {
                                if ts.iter().any(|l| l.names(table)) {
                                    Verdict::On
                                } else {
                                    Verdict::Off
                                }
                            }
                            FlagSet::Runtime(why) => Verdict::Conditional(why.clone()),
                        };
                        match (family, v) {
                            (Family::Mask, Verdict::On | Verdict::Conditional(_)) => {
                                Verdict::Conditional(
                                    "the global table trigger mask is set (its bits are not read)"
                                        .to_string(),
                                )
                            }
                            (_, v) => v,
                        }
                    }
                }
            };
            let v = match v {
                Verdict::On if g.preproc_undecided() => Verdict::Conditional(format!(
                    "setup subscriber {}",
                    g.presence_condition()
                )),
                Verdict::On if g.manual => Verdict::Conditional(
                    "manual subscriber (BindSubscription): it reaches only tables not yet set up in the session"
                        .to_string(),
                ),
                Verdict::On
                    if g.channel == Channel::GlobalTriggerManagement && !gtm_setup_loaded =>
                {
                    Verdict::Conditional(
                        "raised by codeunit 49 GlobalTriggerManagement, whose own setup subscriber is not read from source as raising it before any exit"
                            .to_string(),
                    )
                }
                v => v,
            };
            decided.push((v, g.subscriber.clone()));
        }
        for u in self.unreadable(&|c, e| setup_family(c, e) == Some(family)) {
            decided.push((
                Verdict::Unknown(format!(
                    "{} has an [EventSubscriber] the engine could not read",
                    u.subscriber.routine
                )),
                u.subscriber.clone(),
            ));
        }
        let Some(rank) = decided.iter().map(|(v, _)| v.rank()).max() else {
            return off(runners);
        };
        // The deciding setups, and every distinct reason they give.
        let winners: Vec<&(Verdict, RoutineLoc)> =
            decided.iter().filter(|(v, _)| v.rank() == rank).collect();
        let mut reasons: Vec<&str> = winners.iter().filter_map(|(v, _)| v.reason()).collect();
        reasons.sort_unstable();
        reasons.dedup();
        let reason = reasons.join("; ");
        let best = match winners[0].0 {
            Verdict::Conditional(_) => Verdict::Conditional(reason),
            Verdict::Unknown(_) => Verdict::Unknown(reason),
            ref v => v.clone(),
        };
        let best = if runners.is_empty() && matches!(best, Verdict::On | Verdict::Conditional(_)) {
            Verdict::Unknown(
                "its only runners are [EventSubscriber]s the engine could not read".to_string(),
            )
        } else if best == Verdict::On && conditional_runners.len() == runners.len() {
            // Enabled, but no runner is dispatched in every build or session
            // (an unreadable may-match beside them is no definite runner).
            let mut why: Vec<&str> = conditional_runners
                .iter()
                .map(|(_, c)| c.as_str())
                .collect();
            why.sort_unstable();
            why.dedup();
            Verdict::Conditional(format!("its only runners only may run: {}", why.join("; ")))
        } else {
            best
        };
        let mut setups: Vec<RoutineLoc> = if rank == Verdict::Off.rank() {
            Vec::new()
        } else {
            winners.iter().map(|(_, l)| l.clone()).collect()
        };
        setups.sort();
        let mut runners = runners;
        for u in unreadable_runners {
            conditional_runners.push((
                u.clone(),
                format!(
                    "{} has an [EventSubscriber] the engine could not read: it may be a runner",
                    u.routine
                ),
            ));
            runners.push(u);
        }
        runners.sort();
        runners.dedup();
        conditional_runners.sort();
        conditional_runners.dedup();
        OpVerdict {
            verdict: best,
            setups,
            runners,
            conditional_runners,
            not_searched: Vec::new(),
        }
    }
}

/// Every setup and runner event of `channel`, folded.
fn all_events(channel: Channel) -> Vec<String> {
    let mut out = Vec::new();
    for op in DbOp::ALL {
        let w = op.word();
        match channel {
            Channel::GlobalTriggers => {
                out.push(format!("ondatabase{w}"));
                out.push(format!("onglobal{w}"));
            }
            Channel::GlobalTriggerManagement => {
                for p in ["onafteron", "onbeforeon"] {
                    out.push(format!("{p}database{w}"));
                    out.push(format!("{p}global{w}"));
                }
            }
        }
    }
    match channel {
        Channel::GlobalTriggers => {
            out.push("getdatabasetabletriggersetup".into());
            out.push("getglobaltabletriggermask".into());
        }
        Channel::GlobalTriggerManagement => {
            out.push("onaftergetdatabasetabletriggersetup".into());
            out.push("onaftergetglobaltabletriggermask".into());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Reading a setup subscriber's body.
// ---------------------------------------------------------------------------

/// What a setup subscriber's body decides: its leading literal guards on its
/// table parameter (`if TableId <> Database::X then exit;`, `if not (TableId
/// in [..]) then exit;`), then per operation how its flag parameter is set.
/// `mask`: a `GetGlobalTableTriggerMask` setup (one mask for every op). `source`: `file`'s text.
#[must_use]
pub fn read_setup(file: &AlFile, source: &str, decl: &RoutineDecl, mask: bool) -> SetupScope {
    let Some(body) = decl.body else {
        return SetupScope::Unreadable("it has no body".into());
    };
    if decl.parse_incomplete {
        return SetupScope::Unreadable("its body did not parse cleanly".into());
    }
    if crate::program::body::ir_walk::varying_statement(file, source, decl).is_some() {
        return SetupScope::Unreadable("it has an #if inside a statement".into());
    }
    // AL binds a subscriber's parameters to the publisher's BY NAME, and a
    // subscriber may leave any of them out (alc 18.0.41 accepts
    // `(TableId: Integer; var OnDatabaseDelete: Boolean)`). A flag left out
    // is never set; a missing table parameter means no table test.
    let param = |want: &str| {
        decl.params
            .iter()
            .map(|p| p.name.fold_identifier())
            .find(|n| n == want)
    };
    // "" matches no identifier: with no table parameter no guard is literal.
    let table = param("tableid").unwrap_or_default();
    let items = &file.ir.block(body).items;
    let mut filter: Vec<Vec<TableLiteral>> = Vec::new();
    let mut start = 0;
    for item in items {
        let BlockItem::Stmt(sid) = item else { break };
        let StmtKind::If {
            cond,
            then_block,
            else_block: None,
        } = &file.ir.stmt(*sid).kind
        else {
            break;
        };
        if !is_exit(file, *then_block) {
            break;
        }
        let Some(set) = excluded(file, &table, *cond) else {
            break;
        };
        filter.push(set);
        start += 1;
    }
    let rest = &items[start..];
    let flag = |i: usize| -> FlagSet {
        let want = if mask {
            "tabletriggermask".to_string()
        } else {
            format!("ondatabase{}", DbOp::ALL[i].word())
        };
        match param(&want) {
            Some(name) => read_flag(file, &table, &name, rest),
            None => FlagSet::Never,
        }
    };
    SetupScope::Read {
        filter,
        flags: [flag(0), flag(1), flag(2), flag(3)],
    }
}

/// Whether `decl`'s body raises `event_lc` (a plain call statement) at its
/// top level before any statement that may exit: codeunit 49's setup
/// subscriber raising its re-published `OnAfterGetDatabaseTableTriggerSetup`.
/// An `#if` block before it, or no body, answers `false`.
#[must_use]
pub fn raises_before_any_exit(file: &AlFile, decl: &RoutineDecl, event_lc: &str) -> bool {
    let Some(body) = decl.body.filter(|_| !decl.parse_incomplete) else {
        return false;
    };
    for item in &file.ir.block(body).items {
        let BlockItem::Stmt(sid) = item else {
            return false;
        };
        if let StmtKind::Call(e) = &file.ir.stmt(*sid).kind
            && let ExprKind::Call { function, .. } = &file.ir.expr(*e).kind
            && matches!(&file.ir.expr(*function).kind,
                ExprKind::Identifier(n) if n.fold_identifier() == event_lc)
        {
            return true;
        }
        if stmt_exits(file, *sid) {
            return false;
        }
    }
    false
}

/// How the statements `rest` set the flag `name` ([`FlagSet`]).
fn read_flag(file: &AlFile, table: &str, name: &str, rest: &[BlockItem]) -> FlagSet {
    let mut always = false;
    let mut tables: Vec<TableLiteral> = Vec::new();
    for (j, item) in rest.iter().enumerate() {
        let last = j + 1 == rest.len();
        let sid = match item {
            BlockItem::Stmt(s) => *s,
            BlockItem::Preproc(g) => {
                if g.branches.iter().any(|b| block_mentions(file, *b, name)) {
                    return FlagSet::Runtime("sets the flag under #if".into());
                }
                let exits = g.branches.iter().any(|b| {
                    block_stmts(file, *b)
                        .into_iter()
                        .any(|s| stmt_exits(file, s))
                });
                if exits {
                    return FlagSet::Runtime("may exit under #if before setting the flag".into());
                }
                continue;
            }
        };
        if !stmt_mentions(file, sid, name) {
            if stmt_exits(file, sid) {
                return FlagSet::Runtime(
                    "may exit on a run-time test before setting the flag".into(),
                );
            }
            continue;
        }
        if is_true_assign(file, sid, name) {
            always = true;
            continue;
        }
        if last {
            match &file.ir.stmt(sid).kind {
                StmtKind::If {
                    cond,
                    then_block,
                    else_block: None,
                } => {
                    if let (Some(set), Some(sets)) = (
                        members(file, table, *cond),
                        only_true_assigns(file, *then_block, name),
                    ) {
                        if sets {
                            tables.extend(set);
                        }
                        continue;
                    }
                }
                StmtKind::Case {
                    scrutinee,
                    branches,
                    else_block: None,
                } if is_param(file, table, *scrutinee) => {
                    let mut ok = true;
                    for b in branches {
                        let lits: Option<Vec<TableLiteral>> =
                            b.patterns.iter().map(|p| literal(file, *p)).collect();
                        match (lits, only_true_assigns(file, b.body, name)) {
                            (Some(l), Some(true)) => tables.extend(l),
                            (Some(_), Some(false)) => {}
                            _ => ok = false,
                        }
                    }
                    if ok {
                        continue;
                    }
                }
                _ => {}
            }
        }
        return FlagSet::Runtime(if stmt_passes(file, sid, name) {
            "passes the flag to another routine".into()
        } else {
            "sets the flag under a run-time test".into()
        });
    }
    if always {
        FlagSet::Always
    } else if !tables.is_empty() {
        tables.sort();
        tables.dedup();
        FlagSet::ForTables(tables)
    } else {
        FlagSet::Never
    }
}

/// `Some(true)`: the block's every mention of `name` is a top-level
/// `name := true` and there is one; `Some(false)`: no mention; `None`: any
/// other mention, or an exit.
fn only_true_assigns(file: &AlFile, block: BlockId, name: &str) -> Option<bool> {
    let mut sets = false;
    for item in &file.ir.block(block).items {
        let BlockItem::Stmt(sid) = item else {
            return None;
        };
        if is_true_assign(file, *sid, name) {
            sets = true;
        } else if stmt_mentions(file, *sid, name) || stmt_exits(file, *sid) {
            return None;
        }
    }
    Some(sets)
}

fn is_true_assign(file: &AlFile, sid: StmtId, name: &str) -> bool {
    matches!(
        &file.ir.stmt(sid).kind,
        StmtKind::Assignment { target, value, compound: false }
            if is_param(file, name, *target)
                && matches!(file.ir.expr(unparen(file, *value)).kind, ExprKind::Literal(Literal::Bool(true)))
    )
}

fn is_exit(file: &AlFile, block: BlockId) -> bool {
    match file.ir.block(block).items.as_slice() {
        [BlockItem::Stmt(s)] => match &file.ir.stmt(*s).kind {
            StmtKind::Exit(_) => true,
            StmtKind::Block(b) => is_exit(file, *b),
            _ => false,
        },
        _ => false,
    }
}

/// The child blocks and expressions of a statement.
fn stmt_parts(file: &AlFile, sid: StmtId) -> (Vec<BlockId>, Vec<ExprId>) {
    let mut blocks = Vec::new();
    let mut exprs = Vec::new();
    match &file.ir.stmt(sid).kind {
        StmtKind::Assignment { target, value, .. } => exprs.extend([*target, *value]),
        StmtKind::Call(e) => exprs.push(*e),
        StmtKind::If {
            cond,
            then_block,
            else_block,
        } => {
            exprs.push(*cond);
            blocks.push(*then_block);
            blocks.extend(*else_block);
        }
        StmtKind::Case {
            scrutinee,
            branches,
            else_block,
        } => {
            exprs.push(*scrutinee);
            for b in branches {
                exprs.extend(&b.patterns);
                blocks.push(b.body);
            }
            blocks.extend(*else_block);
        }
        StmtKind::While { cond, body } => {
            exprs.push(*cond);
            blocks.push(*body);
        }
        StmtKind::Repeat { body, until } => {
            exprs.push(*until);
            blocks.push(*body);
        }
        StmtKind::For {
            var,
            from,
            to,
            body,
            ..
        } => {
            exprs.extend([*var, *from, *to]);
            blocks.push(*body);
        }
        StmtKind::Foreach {
            var,
            iterable,
            body,
        } => {
            exprs.extend([*var, *iterable]);
            blocks.push(*body);
        }
        StmtKind::With { receiver, body } => {
            exprs.push(*receiver);
            blocks.push(*body);
        }
        StmtKind::Try { body, catch_block } => {
            blocks.push(*body);
            blocks.extend(*catch_block);
        }
        StmtKind::AssertError(b) | StmtKind::Block(b) => blocks.push(*b),
        StmtKind::Exit(e) => exprs.extend(*e),
        StmtKind::Break | StmtKind::Continue | StmtKind::Unknown => {}
    }
    (blocks, exprs)
}

fn block_stmts(file: &AlFile, block: BlockId) -> Vec<StmtId> {
    let mut out = Vec::new();
    for item in &file.ir.block(block).items {
        match item {
            BlockItem::Stmt(s) => out.push(*s),
            BlockItem::Preproc(g) => {
                for b in &g.branches {
                    out.extend(block_stmts(file, *b));
                }
            }
        }
    }
    out
}

fn block_mentions(file: &AlFile, block: BlockId, name: &str) -> bool {
    block_stmts(file, block)
        .into_iter()
        .any(|s| stmt_mentions(file, s, name))
}

/// Whether the statement mentions `name` anywhere (an unknown statement or
/// expression counts as a mention: it may).
fn stmt_mentions(file: &AlFile, sid: StmtId, name: &str) -> bool {
    if matches!(file.ir.stmt(sid).kind, StmtKind::Unknown) {
        return true;
    }
    let (blocks, exprs) = stmt_parts(file, sid);
    exprs.into_iter().any(|e| expr_mentions(file, e, name))
        || blocks.into_iter().any(|b| block_mentions(file, b, name))
}

fn stmt_exits(file: &AlFile, sid: StmtId) -> bool {
    match &file.ir.stmt(sid).kind {
        StmtKind::Exit(_) | StmtKind::Unknown => true,
        _ => stmt_parts(file, sid).0.into_iter().any(|b| {
            block_stmts(file, b)
                .into_iter()
                .any(|s| stmt_exits(file, s))
        }),
    }
}

/// Whether the statement passes `name` as a call argument.
fn stmt_passes(file: &AlFile, sid: StmtId, name: &str) -> bool {
    fn passes(file: &AlFile, e: ExprId, name: &str) -> bool {
        match &file.ir.expr(e).kind {
            ExprKind::Call { function, args } => {
                args.iter()
                    .any(|a| is_param(file, name, *a) || passes(file, *a, name))
                    || passes(file, *function, name)
            }
            _ => sub_exprs(file, e)
                .into_iter()
                .any(|x| passes(file, x, name)),
        }
    }
    let (blocks, exprs) = stmt_parts(file, sid);
    exprs.into_iter().any(|e| passes(file, e, name))
        || blocks.into_iter().any(|b| {
            block_stmts(file, b)
                .into_iter()
                .any(|s| stmt_passes(file, s, name))
        })
}

fn sub_exprs(file: &AlFile, e: ExprId) -> Vec<ExprId> {
    match &file.ir.expr(e).kind {
        ExprKind::Identifier(_)
        | ExprKind::QuotedIdentifier(_)
        | ExprKind::Literal(_)
        | ExprKind::DatabaseReference(..)
        | ExprKind::Unknown => Vec::new(),
        ExprKind::Member { object, .. } => vec![*object],
        ExprKind::Call { function, args } => {
            let mut v = vec![*function];
            v.extend(args);
            v
        }
        ExprKind::Index { base, index } => vec![*base, *index],
        ExprKind::Unary { operand, .. } => vec![*operand],
        ExprKind::Binary { lhs, rhs, .. } => vec![*lhs, *rhs],
        ExprKind::Parenthesized(x) => vec![*x],
        ExprKind::QualifiedEnum { enum_type, .. } => vec![*enum_type],
        ExprKind::RangeExpr { start, end } => vec![*start, *end],
        ExprKind::Ternary {
            cond,
            then_value,
            else_value,
        } => vec![*cond, *then_value, *else_value],
        ExprKind::TypeOp { value, .. } => vec![*value],
        ExprKind::List(items) => items.clone(),
    }
}

fn expr_mentions(file: &AlFile, e: ExprId, name: &str) -> bool {
    match &file.ir.expr(e).kind {
        ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => n.fold_identifier() == name,
        ExprKind::Unknown => true,
        _ => sub_exprs(file, e)
            .into_iter()
            .any(|x| expr_mentions(file, x, name)),
    }
}

fn unparen(file: &AlFile, mut e: ExprId) -> ExprId {
    while let ExprKind::Parenthesized(inner) = &file.ir.expr(e).kind {
        e = *inner;
    }
    e
}

fn is_param(file: &AlFile, param: &str, e: ExprId) -> bool {
    match &file.ir.expr(unparen(file, e)).kind {
        ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => n.fold_identifier() == param,
        _ => false,
    }
}

fn literal(file: &AlFile, e: ExprId) -> Option<TableLiteral> {
    // `DatabaseReference` keeps the whole text (`Database::"T Lone"`).
    let name = |s: &str| {
        let s = s.rsplit_once("::").map_or(s, |(_, n)| n);
        TableLiteral::Name(s.trim().trim_matches('"').fold_identifier())
    };
    match &file.ir.expr(unparen(file, e)).kind {
        ExprKind::Literal(Literal::Int(n)) => n.trim().parse().ok().map(TableLiteral::Number),
        // By its last name alone, as the written table of a record is (ENG-1288).
        ExprKind::DatabaseReference(n, _) => Some(name(n)),
        ExprKind::QualifiedEnum { enum_type, value } => match &file.ir.expr(*enum_type).kind {
            ExprKind::Identifier(t) if t.eq_fold_identifier("database") => Some(name(value)),
            _ => None,
        },
        _ => None,
    }
}

/// The set `e` is true for: `T = L`, `L = T`, `T in [L, …]`, `a or b`.
fn members(file: &AlFile, table: &str, e: ExprId) -> Option<Vec<TableLiteral>> {
    match &file.ir.expr(unparen(file, e)).kind {
        ExprKind::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
        } => {
            if is_param(file, table, *lhs) {
                literal(file, *rhs).map(|l| vec![l])
            } else if is_param(file, table, *rhs) {
                literal(file, *lhs).map(|l| vec![l])
            } else {
                None
            }
        }
        ExprKind::Binary {
            op: BinaryOp::In,
            lhs,
            rhs,
        } if is_param(file, table, *lhs) => match &file.ir.expr(unparen(file, *rhs)).kind {
            ExprKind::List(items) => items.iter().map(|i| literal(file, *i)).collect(),
            _ => None,
        },
        ExprKind::Binary {
            op: BinaryOp::Or,
            lhs,
            rhs,
        } => {
            let mut a = members(file, table, *lhs)?;
            a.extend(members(file, table, *rhs)?);
            Some(a)
        }
        _ => None,
    }
}

/// The set a guard that exits when `e` leaves: `T <> L`, `not <members>`,
/// `a and b`.
fn excluded(file: &AlFile, table: &str, e: ExprId) -> Option<Vec<TableLiteral>> {
    match &file.ir.expr(unparen(file, e)).kind {
        ExprKind::Binary {
            op: BinaryOp::Ne,
            lhs,
            rhs,
        } => {
            if is_param(file, table, *lhs) {
                literal(file, *rhs).map(|l| vec![l])
            } else if is_param(file, table, *rhs) {
                literal(file, *lhs).map(|l| vec![l])
            } else {
                None
            }
        }
        ExprKind::Unary {
            op: UnaryOp::Not,
            operand,
        } => members(file, table, *operand),
        ExprKind::Binary {
            op: BinaryOp::And,
            lhs,
            rhs,
        } => {
            let mut a = excluded(file, table, *lhs)?;
            a.extend(excluded(file, table, *rhs)?);
            Some(a)
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "global_triggers_tests.rs"]
mod tests;
