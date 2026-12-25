//! D44 — event multi-subscriber overlap: subscribers of one event that touch the same table,
//! in an order AL does not define.
//!
//! Two kinds:
//!   - WRITE/WRITE (id `d44/…`, severity medium): two or more subscribers write the table. A
//!     table every writer only fills with fresh-key inserts is left out (ENG-464).
//!   - READ/WRITE (id `d44-rw/…`, severity low): one writes the table, another only reads it.
//!
//! **One finding per event, kind and subscriber in the user's own code** (ENG-757), located at
//! that subscriber and naming the others, with all the tables they share. The key holds the
//! subscriber and no table: a new own subscriber is a new finding, also against a baseline. A
//! baseline (and an `al-sem-ignore`) also hides a table or a dependency subscriber that joins an
//! accepted finding later.
//!   - An own subscriber that only reads takes part when another OWN subscriber writes the table;
//!     the pair is then reported at both.
//!   - The tables no own subscriber writes make one finding per event and kind, located at the
//!     event's publisher (a dependency's: a dependency cannot subscribe to the user's event), so
//!     `--scope primary` leaves it out and a new dependency subscriber never moves it. That covers
//!     **an own subscriber that reads what only dependencies write: it is named there, and not
//!     reported at the primary scope** (ENG-872).
//!
//! The evidence holds, for each subscriber named, what it does to the shared tables and the calls
//! by which it comes to the first of them ([`crate::engine::l5::table_paths`]).
//!
//! ENG-762: an overlap must HAPPEN, so who writes and reads is judged on code, and so are the
//! calls shown. What a subscriber does only when a workflow is configured (an arm of Base App's
//! `Workflow Response Handling`) names no table and no subscriber. "Only reads it" is judged with
//! the arms. The stats count both: [`Event::held_back`].

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::engine::l4::cone_derived::WithArms;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::event_flow::event_kind_of;
use crate::engine::l5::finding::{
    Evidence, EvidenceStep, Finding, FindingConfidence, FixOption, LooseSubject, SourceAnchor,
};
use crate::engine::l5::registry::{
    CONFIGURED_COVER, CONFIGURED_ONLY, DetectorError, DetectorOutput, DetectorStats,
};
use crate::engine::l5::table_paths::{TablePath, TablePaths, Touch};
use crate::program::model::events::EventSymbol;
use crate::program::model::workspace::{Model, ModelRoutine};

use super::anchor_of;

pub(crate) const DETECTOR: &str = "d44-event-multi-subscriber-overlap";
/// The tables a root cause spells out; the evidence and `affectedTables` hold them all.
const SHOWN_TABLES: usize = 5;

/// One subscriber of the event at hand.
struct Subscriber<'a> {
    routine: &'a ModelRoutine,
    /// In the user's own code.
    own: bool,
    /// Physical table -> what it does to it.
    writes: BTreeMap<String, Vec<&'static str>>,
    /// What it does by code or through an arm, when it reaches a configured dispatch (ENG-762).
    with_arms: Option<WithArms>,
}

/// Who touches one table on one event, as positions in the event's subscribers.
#[derive(Default)]
struct TableUse {
    writers: BTreeSet<usize>,
    /// A writer that does more than fresh-key inserts.
    ordinary: bool,
    /// The readers that do not write it.
    readers: BTreeSet<usize>,
}

/// Physical table -> who touches it.
type Tables = BTreeMap<String, TableUse>;

/// Adds what subscriber `n` does to `tables`: the tables it writes, each with whether only by
/// fresh-key inserts, and those it reads.
fn add_use(
    tables: &mut Tables,
    n: usize,
    writes: impl IntoIterator<Item = (String, bool)>,
    reads: impl IntoIterator<Item = String>,
) {
    for (table, fresh_only) in writes {
        let t = tables.entry(table).or_default();
        t.writers.insert(n);
        t.ordinary |= !fresh_only;
    }
    for table in reads {
        let t = tables.entry(table).or_default();
        if !t.writers.contains(&n) {
            t.readers.insert(n);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    WriteWrite,
    ReadWrite,
}

impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Kind::WriteWrite => "d44",
            Kind::ReadWrite => "d44-rw",
        }
    }

    fn holds(self, t: &TableUse) -> bool {
        match self {
            Kind::WriteWrite => t.writers.len() >= 2 && t.ordinary,
            Kind::ReadWrite => !t.writers.is_empty() && !t.readers.is_empty(),
        }
    }
}

pub fn detect_d44(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ix = &ctx.event_flow_indexes;
    let events: HashMap<&str, &EventSymbol> = ctx
        .event_graph
        .events
        .iter()
        .map(|e| (e.id.as_str(), e))
        .collect();

    let mut found: Vec<Event> = Vec::new();
    let (mut configured_only, mut configured_cover) = (0, 0);
    for (event_id, subs) in &ix.subscribers_by_event {
        let mut subscribers: Vec<Subscriber> = Vec::new();
        let mut tables = Tables::new();
        for sub in subs {
            let Some(routine) = ctx.routine_by_id.get(sub.as_str()).copied() else {
                continue;
            };
            let Some(summary) = ctx.summaries.get(&routine.id) else {
                continue;
            };
            let id = summary.routine_id.as_str();
            let n = subscribers.len();
            let cone = ctx.cone_derived.code_and_arms();
            let (fills, buffer_reads) = (ctx.fills_only(id), ctx.reads_only(id));
            let with_arms =
                (cone.arms.reaches_configured_dispatch(id)).then(|| ctx.stored_with_arms(id));
            // ENG-464: a table the cone writes only by fresh-key inserts (a Media import's Tenant
            // Media row) cannot collide with another such insert: each makes its own new row. It
            // still meets any other write, and it stays a writer for a reader: a scan sees the new
            // row, and the folded reads carry no op kind that would tell a scan from a keyed `Get`.
            let fresh_only = cone.code.fresh_key_insert_only_tables_of(id);
            let mut writes = cone.code.physical_table_write_ops_of(id);
            writes.retain(|t, _| !fills.contains(t));
            let mut reads = cone.code.physical_table_reads_of(id);
            reads.retain(|t| !buffer_reads.contains(t));
            // ENG-762: one that may write the table through an arm does not "only read" it.
            if let Some(w) = &with_arms {
                reads.retain(|t| !w.physical_writes.contains_key(t));
            }
            let by_code = writes.keys().map(|t| (t.clone(), fresh_only.contains(t)));
            add_use(&mut tables, n, by_code, reads);
            subscribers.push(Subscriber {
                routine,
                own: !ctx.dep_routine_ids.contains(&routine.id),
                writes,
                with_arms,
            });
        }

        let event = Event {
            id: event_id,
            symbol: events.get(event_id.as_str()).copied(),
            subscribers,
            tables,
            ctx,
        };
        let (only, cover) = event.held_back();
        configured_only += only;
        configured_cover += cover;
        found.push(event);
    }

    // The paths each finding shows, looked up per table for every routine that needs one.
    let mut wanted: BTreeMap<(&str, Touch), BTreeSet<&str>> = BTreeMap::new();
    let overlaps: Vec<(&Event, Vec<Overlap>)> = found.iter().map(|e| (e, e.overlaps())).collect();
    for (event, overlaps) in &overlaps {
        for o in overlaps {
            for n in event.participants(o) {
                let (table, touch) = event.shown_path(o, n);
                let routine = event.subscribers[n].routine.id.as_str();
                wanted.entry((table, touch)).or_default().insert(routine);
            }
        }
    }
    let mut paths = Paths::new();
    if !wanted.is_empty() {
        let program = TablePaths::new(resolved, ctx);
        for ((table, touch), from) in &wanted {
            paths.insert((*table, *touch), program.find(table, *touch, from));
        }
    }
    let mut findings: Vec<Finding> = overlaps
        .iter()
        .flat_map(|(event, overlaps)| overlaps.iter().map(|o| event.finding(o, &paths)))
        .collect();

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let mut stats = DetectorStats::new(DETECTOR, findings.len(), findings.len());
    stats.add_skip(CONFIGURED_ONLY, configured_only);
    stats.add_skip(CONFIGURED_COVER, configured_cover);
    Ok(DetectorOutput {
        findings,
        stats,
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}

/// The paths the findings show, by table and touch, then by subscriber.
type Paths<'a> = BTreeMap<(&'a str, Touch), BTreeMap<String, TablePath>>;

/// One event, with what its subscribers do.
struct Event<'a> {
    id: &'a str,
    symbol: Option<&'a EventSymbol>,
    subscribers: Vec<Subscriber<'a>>,
    tables: Tables,
    ctx: &'a DetectorContext<'a>,
}

/// What one finding is about: own subscriber `at` and the tables (not empty) it shares; `None`:
/// the tables no own subscriber writes.
struct Overlap<'a> {
    kind: Kind,
    at: Option<usize>,
    tables: Vec<&'a str>,
}

impl Event<'_> {
    /// ENG-762: how many of the event's tables lost a subscriber because an arm is not code
    /// ([`CONFIGURED_ONLY`]), and because a reader may write the table through one
    /// ([`CONFIGURED_COVER`]). Also when the table's findings stay and only name one less.
    fn held_back(&self) -> (u64, u64) {
        if self.subscribers.iter().all(|s| s.with_arms.is_none()) {
            return (0, 0);
        }
        let cone = self.ctx.cone_derived.code_only();
        let (mut by_code, mut with_arms) = (Tables::new(), Tables::new());
        for (n, s) in self.subscribers.iter().enumerate() {
            let id = &s.routine.id;
            let fresh_only = cone.fresh_key_insert_only_tables_of(id);
            let writes = s.writes.keys().map(|t| (t.clone(), fresh_only.contains(t)));
            let mut reads = cone.physical_table_reads_of(id);
            reads.retain(|t| !self.ctx.reads_only(id).contains(t));
            add_use(&mut by_code, n, writes.clone(), reads.clone());
            match &s.with_arms {
                Some(w) => add_use(
                    &mut with_arms,
                    n,
                    w.physical_writes.clone(),
                    w.physical_reads.clone(),
                ),
                None => add_use(&mut with_arms, n, writes, reads),
            }
        }
        /// Who takes part in which overlap: (kind, subscriber, table).
        fn places(tables: &Tables) -> BTreeSet<(Kind, usize, &str)> {
            let mut out = BTreeSet::new();
            for kind in [Kind::WriteWrite, Kind::ReadWrite] {
                for (table, t) in tables.iter().filter(|(_, t)| kind.holds(t)) {
                    let readers = t.readers.iter().filter(|_| kind == Kind::ReadWrite);
                    let who = t.writers.iter().chain(readers);
                    out.extend(who.map(|&n| (kind, n, table.as_str())));
                }
            }
            out
        }
        let reported = places(&self.tables);
        let by_code = places(&by_code);
        let cover: BTreeSet<&str> = by_code.difference(&reported).map(|p| p.2).collect();
        let only: BTreeSet<&str> = places(&with_arms)
            .into_iter()
            .filter(|p| !reported.contains(p) && !by_code.contains(p))
            .map(|p| p.2)
            .collect();
        (only.len() as u64, cover.len() as u64)
    }

    fn overlaps(&self) -> Vec<Overlap<'_>> {
        let mut out = Vec::new();
        for kind in [Kind::WriteWrite, Kind::ReadWrite] {
            let mut own: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
            let mut others: Vec<&str> = Vec::new();
            for (table, t) in self.tables.iter().filter(|(_, t)| kind.holds(t)) {
                if !t.writers.iter().any(|&w| self.subscribers[w].own) {
                    others.push(table);
                    continue;
                }
                let readers = t.readers.iter().filter(|_| kind == Kind::ReadWrite);
                for &n in t.writers.iter().chain(readers) {
                    if self.subscribers[n].own {
                        own.entry(n).or_default().push(table);
                    }
                }
            }
            let own = own.into_iter().map(|(n, ts)| (Some(n), ts));
            let others = (!others.is_empty()).then_some((None, others));
            out.extend(
                own.chain(others)
                    .map(|(at, tables)| Overlap { kind, at, tables }),
            );
        }
        out
    }

    /// Whether subscriber `n` writes (or, for read/write, reads) `table`.
    fn takes_part(&self, kind: Kind, n: usize, table: &str) -> bool {
        let t = &self.tables[table];
        t.writers.contains(&n) || (kind == Kind::ReadWrite && t.readers.contains(&n))
    }

    /// The subscribers a finding names, its own one first.
    fn participants(&self, o: &Overlap) -> Vec<usize> {
        let rest = (0..self.subscribers.len()).filter(|n| {
            Some(*n) != o.at && o.tables.iter().any(|t| self.takes_part(o.kind, *n, t))
        });
        o.at.into_iter().chain(rest).collect()
    }

    /// The path a finding shows for participant `n`: to the first of its tables `n` touches.
    fn shown_path<'t>(&self, o: &Overlap<'t>, n: usize) -> (&'t str, Touch) {
        let table = *o
            .tables
            .iter()
            .find(|t| self.takes_part(o.kind, n, t))
            .expect("a participant touches a table");
        let touch = if self.tables[table].writers.contains(&n) {
            Touch::Write
        } else {
            Touch::Read
        };
        (table, touch)
    }

    /// Participant `n`: what it does to the finding's tables, then the calls to the first of them.
    /// Every step starts with its name, so the chains of several subscribers stay apart.
    fn evidence(&self, o: &Overlap, n: usize, paths: &Paths) -> Vec<EvidenceStep> {
        let r = self.subscribers[n].routine;
        let (writes, reads): (Vec<&str>, Vec<&str>) = o
            .tables
            .iter()
            .filter(|t| self.takes_part(o.kind, n, t))
            .partition(|t| self.tables[**t].writers.contains(&n));
        let writes: Vec<String> = writes
            .iter()
            .map(|t| format!("{} ({})", self.table_name(t), self.ops(n, t)))
            .collect();
        let reads: Vec<&str> = reads.iter().map(|t| self.table_name(t)).collect();
        let mut does: Vec<String> = Vec::new();
        if !writes.is_empty() {
            does.push(format!("writes {}", writes.join(", ")));
        }
        if !reads.is_empty() {
            does.push(format!("reads {}", reads.join(", ")));
        }
        let (table, touch) = self.shown_path(o, n);
        let path = paths.get(&(table, touch)).and_then(|p| p.get(&r.id));
        if path.is_none() {
            does.push(format!("path to {} not found", self.table_name(table)));
        }
        let name = self.name(n);
        let mut steps = vec![EvidenceStep {
            routine_id: r.id.clone(),
            operation_id: None,
            callsite_id: None,
            loop_id: None,
            source_anchor: anchor_of(&r.source_anchor, r),
            note: format!("{name} {}", does.join("; ")),
        }];
        let Some(path) = path else {
            return steps;
        };
        for hop in &path.hops {
            let from = self.routine_name(&hop.from);
            let to = self.routine_name(&hop.to);
            steps.extend(self.step(
                &hop.from,
                hop.site.as_deref(),
                format!("{name}: {from} runs {to}"),
            ));
        }
        steps.extend(self.step(
            &path.routine,
            path.site.as_deref(),
            format!(
                "{name}: {} {} {}",
                self.routine_name(&path.routine),
                match path.op {
                    "insert" => "inserts into",
                    "modify" => "modifies",
                    "delete" => "deletes from",
                    "rename" => "renames a record in",
                    "read" => "reads",
                    _ => "changes",
                },
                self.table_name(table)
            ),
        ));
        steps
    }

    /// A step at `site` in `routine`, or at the routine itself for a site without a place of its
    /// own (an event's raise).
    fn step(&self, routine: &str, site: Option<&str>, note: String) -> Option<EvidenceStep> {
        let row = site
            .and_then(|s| self.ctx.routine_for_site(routine, s))
            .or_else(|| self.ctx.routine_by_id.get(routine).copied())?;
        let of = |id: &str| Some(id) == site;
        let call = row.call_sites.iter().find(|c| of(&c.id));
        let op = row.effect_operations().find(|o| of(&o.id));
        let anchor = call
            .map(|c| &c.source_anchor)
            .or(op.map(|o| &o.source_anchor))
            .unwrap_or(&row.source_anchor);
        Some(EvidenceStep {
            routine_id: row.id.clone(),
            operation_id: op.map(|o| o.id.to_string()),
            callsite_id: call.map(|c| c.id.to_string()),
            loop_id: None,
            source_anchor: anchor_of(anchor, row),
            note,
        })
    }

    fn finding(&self, o: &Overlap, paths: &Paths) -> Finding {
        let Overlap { kind, at, tables } = o;
        let (kind, at) = (*kind, *at);
        let who = self.participants(o);
        let evidence: Vec<EvidenceStep> = who
            .iter()
            .flat_map(|&n| self.evidence(o, n, paths))
            .collect();

        let key = format!("{}/{}|", kind.prefix(), self.id);
        let id = at.map_or_else(
            || key.clone(),
            |n| format!("{key}{}", self.subscribers[n].routine.id),
        );
        let mut finding = Finding {
            id: id.clone(),
            root_cause_key: id,
            detector: DETECTOR.to_string(),
            title: match kind {
                Kind::WriteWrite => "Multiple event subscribers write the same table",
                Kind::ReadWrite => "Event subscriber reads a table that another subscriber writes",
            }
            .into(),
            root_cause: self.root_cause(kind, &who, tables),
            severity: match kind {
                Kind::WriteWrite => "medium",
                Kind::ReadWrite => "low",
            }
            .to_string(),
            confidence: FindingConfidence {
                level: "likely".to_string(),
                capped_by: None,
                evidence: Vec::new(),
            },
            primary_location: match at {
                Some(n) => {
                    let r = self.subscribers[n].routine;
                    anchor_of(&r.source_anchor, r)
                }
                None => self.publisher_anchor(&who),
            },
            evidence_path: evidence,
            additional_paths: None,
            affected_objects: Vec::new(),
            affected_tables: tables.iter().map(|t| (*t).into()).collect(),
            fix_options: vec![FixOption {
                description: match kind {
                    Kind::WriteWrite => "Coordinate the writes (single subscriber, or merge intent) to avoid lost-update / ordering surprises.",
                    Kind::ReadWrite => "Make subscriber ordering explicit, or move the read into the writing subscriber.",
                }
                .into(),
                safety: "medium".into(),
            }],
            provenance: vec![Evidence {
                source: "tree-sitter",
                note: None,
            }],
            actionable_anchor: None,
            fingerprint: None,
            event_kind: self.symbol.map(|e| event_kind_of(&e.event_kind).to_string()),
            cross_extension_subscribers: self
                .ctx
                .cross_extension_subscribers
                .get(self.id)
                .filter(|v| !v.is_empty())
                .cloned(),
            cohort_contexts: None,
            // The event, not the table list, which changes with every shared table.
            loose_subject: Some(LooseSubject {
                object_id: None,
                key,
                own_table: false,
            }),
        };
        finding.fingerprint = Some(self.ctx.fingerprint_index.fingerprint_of(&finding));
        finding
    }

    fn root_cause(&self, kind: Kind, who: &[usize], tables: &[&str]) -> String {
        let list = |ns: &BTreeSet<usize>, ops: Option<&str>| -> String {
            // In the order of `who`: the finding's own subscriber first.
            let names: Vec<String> = who
                .iter()
                .filter(|n| ns.contains(n))
                .map(|&n| match ops {
                    Some(t) => format!("{} ({})", self.name(n), self.ops(n, t)),
                    None => self.name(n),
                })
                .collect();
            names.join(", ")
        };
        let mut shared: Vec<String> = tables
            .iter()
            .take(SHOWN_TABLES)
            .map(|id| {
                let t = &self.tables[*id];
                let writers = list(&t.writers, Some(id));
                match kind {
                    Kind::WriteWrite => format!("{}: {writers}", self.table_name(id)),
                    Kind::ReadWrite => format!(
                        "{}: written by {writers}; read by {}",
                        self.table_name(id),
                        list(&t.readers, None)
                    ),
                }
            })
            .collect();
        if tables.len() > SHOWN_TABLES {
            shared.push(format!("And {} more", tables.len() - SHOWN_TABLES));
        }
        let names: Vec<String> = who.iter().map(|&n| self.name(n)).collect();
        // "The same" only when every one of them touches every table; else the list below says who.
        let all_share = tables
            .iter()
            .all(|t| who.iter().all(|&n| self.takes_part(kind, n, t)));
        let what = match (kind, all_share) {
            (Kind::WriteWrite, false) => "each write a table that another of them writes".into(),
            (Kind::ReadWrite, false) => {
                "each write a table that another of them reads, or read one that another writes"
                    .into()
            }
            (_, true) => {
                let verb = match kind {
                    Kind::WriteWrite => "write",
                    Kind::ReadWrite => "write and read",
                };
                match tables.len() {
                    1 => format!("{verb} the same table"),
                    n => format!("{verb} the same {n} tables"),
                }
            }
        };
        format!(
            "On event {}, {} subscribers {what}, and AL does not define which of them runs first: {}. {}.",
            self.event_name(),
            who.len(),
            names.join(", "),
            shared.join(". ")
        )
    }

    fn ops(&self, n: usize, table: &str) -> String {
        self.subscribers[n].writes[table].join(", ")
    }

    fn table_name<'s>(&'s self, id: &'s str) -> &'s str {
        self.ctx.table_by_id.get(id).map_or(id, |t| &t.name)
    }

    fn object_name(&self, id: &str) -> String {
        match self.ctx.fingerprint_index.object_row_by_id(id) {
            Some(o) => format!("{} \"{}\"", o.object_type, o.name),
            None => id.to_string(),
        }
    }

    fn event_name(&self) -> String {
        self.symbol.map_or_else(
            || self.id.to_string(),
            |e| {
                format!(
                    "{} of {}",
                    e.event_name,
                    self.object_name(&e.publisher_object_id)
                )
            },
        )
    }

    /// `HandlePost in Codeunit "My Subscribers"`, or `... in dependency Codeunit "Theirs"`.
    fn name(&self, n: usize) -> String {
        self.name_of(self.subscribers[n].routine)
    }

    fn routine_name(&self, id: &str) -> String {
        let r = self.ctx.routine_by_id.get(id);
        r.map_or_else(|| id.to_string(), |r| self.name_of(r))
    }

    fn name_of(&self, r: &ModelRoutine) -> String {
        let dependency = if self.ctx.dep_routine_ids.contains(&r.id) {
            "dependency "
        } else {
            ""
        };
        let object = self.object_name(&r.object_id);
        format!("{} in {dependency}{object}", r.name)
    }

    /// The publisher's object: it does not depend on who subscribes. Without its source, the file
    /// and line are those of a dependency's subscriber among `who` (every writer is one): an own
    /// reader would pull the finding into `--scope primary`.
    fn publisher_anchor(&self, who: &[usize]) -> SourceAnchor {
        let object = self.symbol.and_then(|e| {
            self.ctx
                .fingerprint_index
                .object_row_by_id(&e.publisher_object_id)
        });
        if let Some(o) = object
            && o.source_anchor.is_some()
        {
            return super::d64::object_anchor(o);
        }
        let theirs = who.iter().find(|&&n| !self.subscribers[n].own);
        let r = self.subscribers[*theirs.expect("a dependency writes")].routine;
        let mut at = anchor_of(&r.source_anchor, r);
        if let Some(o) = object {
            at.enclosing_routine_id = o.id.clone();
        }
        at
    }
}

#[cfg(test)]
#[path = "d44_tests.rs"]
mod tests;
