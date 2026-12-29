//! ENG-167: what runs when a table's record is inserted, modified, deleted,
//! renamed or a field validated, per table, across every app whose source the
//! program holds (spec `docs/superpowers/specs/2026-11-25-eng167-table-subscribers-design.md`).
//!
//! Read from the program graph, not from the model's event graph: the
//! cross-app model holds only the dependency subscribers a workspace operation
//! demands (`program::resolve::demand`), so a dependency subscriber to a table
//! nobody in the workspace writes is only in the graph. Built once per model
//! by [`build`] (from `program_event_graph`) and kept in
//! [`super::events::ProgramEvents::tables`]; `alsem events table` and
//! [`super::global_triggers`] read it.
//!
//! Kept: every subscription bound to a table's platform event, every table and
//! table-extension trigger of the record-operation families, every subscriber
//! of the global-trigger events (codeunit 2000000002 "Global Triggers" and the
//! Base Application's re-publication in codeunit 49 "GlobalTriggerManagement",
//! a setup subscriber with what its body decides), every `[EventSubscriber]`
//! the engine could not read, the table catalog and the apps searched and not
//! (by GUID: their names and missing packages are the model's dependency
//! statement's). Every list is sorted.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::ObjectKind;

use super::global_triggers as gt;
use crate::program::body::loop_row_work::SESSION_VALUES;
use crate::program::graph::ProgramGraph;
use crate::program::node::{ObjKey, ObjectNodeId, RoutineNodeId};
use crate::program::resolve::edge::Condition;
use crate::program::resolve::index::{SubscriberIndex, Subscription, SubscriptionOutcome};

/// A table of the catalog.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TableRef {
    /// The app's GUID. App names are not kept here: the model's dependency
    /// statement and primary app hold them (one home), and an inline build
    /// names its app differently from the same app on disk.
    pub app_guid: String,
    pub number: Option<i64>,
    pub name: String,
}

impl TableRef {
    /// The internal table id `{guid}/table/{n}` the model's tables carry.
    #[must_use]
    pub fn id(&self) -> String {
        match self.number {
            Some(n) => format!("{}/table/{n}", self.app_guid),
            None => format!("{}/table/{}", self.app_guid, self.name.fold_identifier()),
        }
    }

    /// Whether `t` is this table: the same app and number (or name).
    #[must_use]
    pub fn is(&self, t: &TableRef) -> bool {
        self.app_guid.eq_fold_identifier(&t.app_guid)
            && self.number == t.number
            && self.name.fold_identifier() == t.name.fold_identifier()
    }
}

/// Where a routine is declared.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RoutineLoc {
    /// `Codeunit "T Subs"::DocAfterInsert`.
    pub routine: String,
    /// The routine in the model's terms ([`super::model_routine_key`]:
    /// `{model object id}::{name, folded}/{arity}`).
    pub routine_key: String,
    /// Its `ModelRoutine::id` when this (demand-trimmed) model holds it.
    pub model_id: Option<String>,
    pub app_guid: String,
    /// The app's source file, as the app spells it (`src/Probe.al`).
    pub path: String,
    /// 1-based line of the routine's name; 0 when not known.
    pub line: u32,
    /// The workspace app's routine.
    pub workspace: bool,
}

/// A subscription bound to a table's platform event.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TableEventSub {
    pub table: TableRef,
    /// The event as the platform names it (`OnAfterInsertEvent`).
    pub event: String,
    /// The field of a validate event.
    pub element: Option<String>,
    pub subscriber: RoutineLoc,
    /// `EventSubscriberInstance = Manual`: runs only while bound.
    pub manual: bool,
    pub skip_on_missing_license: bool,
    pub skip_on_missing_permission: bool,
    /// Some reading (an `#if` arm) carries a condition the others do not.
    pub mixed_readings: bool,
    /// The node's `#if` conditions (`(symbol, polarity)`), for the labels.
    pub preproc: Vec<(String, bool)>,
    /// ENG-652: those of `preproc` that its package's symbol listing decides (the
    /// codeunit's whole-object `#if`), for the labels: never the app's symbols.
    pub listed_arm: Vec<(String, bool)>,
    /// Whether the subscription is in the build: the ONE verdict every
    /// consumer reads (never `preproc` or another raw flag).
    pub presence: Presence,
}

/// Whether a subscriber's subscription, or a trigger, is in the build,
/// judged per declaration of its program node (each declaration whole: its
/// own `[EventSubscriber]`, guards and object copy, in its own file) and
/// combined over them ([`NodeDecls::presence`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Presence {
    /// In every build (every copy of its object declares it, compiled, with
    /// this very subscription).
    Yes,
    /// Only possibly: a guard the app's symbols do not decide, a copy of its
    /// object that may not be the compiled one, or an attribute that only
    /// may be the subscription.
    May,
    /// In no build.
    No,
}

use crate::snapshot::compilation::preproc_holds;

/// `presence`, never `Yes` for a subscription the index found in some builds
/// only (`Condition::SomeBuilds`, ENG-618): the two read the `#if`s apart, and
/// neither may make a definite answer of the other's "may".
fn at_most_may(presence: Presence, conditions: &[Condition]) -> Presence {
    if presence == Presence::Yes && conditions.contains(&Condition::SomeBuilds) {
        Presence::May
    } else {
        presence
    }
}

/// A table or table-extension trigger of a record-operation family.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TableTrigger {
    pub table: TableRef,
    /// `OnInsert`, `OnBeforeInsert`, `OnAfterValidate`, ….
    pub name: String,
    /// The field of a field trigger.
    pub field: Option<String>,
    pub trigger: RoutineLoc,
    /// Declared by a table extension.
    pub extension: bool,
}

/// A subscriber of a global-trigger event (either channel).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GlobalTriggerSub {
    /// The event as the attribute writes it (`OnDatabaseInsert`).
    pub event: String,
    /// Folded.
    pub event_lc: String,
    pub channel: gt::Channel,
    pub subscriber: RoutineLoc,
    pub manual: bool,
    /// A setup event's subscriber: what its body decides.
    pub setup: Option<gt::SetupScope>,
    /// Codeunit 49 GlobalTriggerManagement's own `GetDatabaseTableTriggerSetup`
    /// subscriber (by object number and name), read from source, raising
    /// `OnAfterGetDatabaseTableTriggerSetup` before any exit: channel 2's
    /// setup subscribers then run for every table set up.
    pub republishes: bool,
    /// Its `#if` conditions, as [`TableEventSub::preproc`] (labels only).
    pub preproc: Vec<(String, bool)>,
    /// As [`TableEventSub::presence`].
    pub presence: Presence,
}

impl GlobalTriggerSub {
    /// In no build: it neither enables nor runs.
    #[must_use]
    pub fn compiled_out(&self) -> bool {
        self.presence == Presence::No
    }

    /// Only possibly in the build ([`Presence::May`]).
    #[must_use]
    pub fn preproc_undecided(&self) -> bool {
        self.presence == Presence::May
    }

    /// Why it is only possibly in the build, as text.
    #[must_use]
    pub fn presence_condition(&self) -> String {
        presence_text(&self.subscriber.routine, &self.preproc)
    }

    /// Why it only may be dispatched (a runner): manual, or only possibly
    /// in the build.
    #[must_use]
    pub fn dispatch_condition(&self) -> Option<String> {
        let mut why = Vec::new();
        if self.manual {
            why.push(format!(
                "{} is a manual subscriber (BindSubscription): it runs only while bound",
                self.subscriber.routine
            ));
        }
        if self.preproc_undecided() {
            why.push(self.presence_condition());
        }
        (!why.is_empty()).then(|| why.join("; "))
    }
}

/// Why `routine` is only possibly in the build ([`Presence::May`]): its
/// `#if` conditions when it has any, else that not every declaration of it
/// is surely compiled with this subscription.
#[must_use]
pub fn presence_text(routine: &str, context: &[(String, bool)]) -> String {
    let under = if context.is_empty() {
        String::new()
    } else {
        format!("declared under #if {}; ", preproc_text(context))
    };
    format!(
        "{routine} is only possibly in the build ({under}not every declaration of it is surely compiled with this subscription: an #if its app's symbols do not decide, a copy of its object that may not be the one compiled, or an [EventSubscriber] the engine could not read)"
    )
}

/// `A and not B`: an `#if` context as text.
#[must_use]
pub fn preproc_text(context: &[(String, bool)]) -> String {
    context
        .iter()
        .map(|(sym, on)| {
            if *on {
                sym.clone()
            } else {
                format!("not {sym}")
            }
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

/// An `[EventSubscriber]` the engine could not read, or could read but not
/// bind to one publisher: the parts it knows, each `None` when unknown (it
/// then matches anything).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnreadableSub {
    pub object_type_lc: Option<String>,
    pub publisher_id: Option<i64>,
    pub publisher_name_lc: Option<String>,
    pub event_lc: Option<String>,
    pub element_lc: Option<String>,
    pub subscriber: RoutineLoc,
    /// Why it is here: `unreadable`, `ambiguous`, `orphaned`,
    /// `object unresolved`, or a symbol-only subscriber whose table the
    /// catalog does not name exactly once.
    pub why: String,
}

impl UnreadableSub {
    fn gap(&self) -> super::events::UnreadableGap<'_> {
        super::events::UnreadableGap {
            object_type_lc: self.object_type_lc.as_deref(),
            publisher_id: self.publisher_id,
            publisher_name_lc: self.publisher_name_lc.as_deref(),
            event_lc: self.event_lc.as_deref(),
            element_lc: self.element_lc.as_deref(),
        }
    }

    /// Whether it may subscribe to `event` of table `t`.
    #[must_use]
    pub fn may_match(&self, t: &TableRef, event: &str) -> bool {
        self.gap()
            .may_match("table", &t.name, t.number.unwrap_or(-1), event)
    }

    /// Whether it may subscribe to `event` of codeunit `name` (`number`).
    #[must_use]
    pub fn may_match_codeunit(&self, name: &str, number: i64, event: &str) -> bool {
        self.gap().may_match("codeunit", name, number, event)
    }
}

/// An app the program knows, and whether its code was searched.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct InventoryApp {
    pub guid: String,
    pub name: String,
    pub version: String,
    /// Its source was read; `false`: symbols only (its subscribers are not seen).
    pub source: bool,
    /// Codeunits it declares (a symbol-only app with none can subscribe to nothing).
    pub codeunits: usize,
    /// Tables and table extensions it declares (a symbol file carries no
    /// table trigger, so a symbol-only app's are not seen).
    pub table_objects: usize,
    /// A dependency of it, direct or not, is not loaded: which tables it sees is not known.
    pub dependency_missing: bool,
}

/// The per-table inventory (module doc).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableEventInventory {
    pub tables: Vec<TableRef>,
    pub subscribers: Vec<TableEventSub>,
    pub triggers: Vec<TableTrigger>,
    pub global: Vec<GlobalTriggerSub>,
    pub unreadable: Vec<UnreadableSub>,
    pub apps: Vec<InventoryApp>,
    /// Tables whose triggers are not all seen: declared, or extended, by an
    /// app loaded from symbols only (a symbol file has no table triggers),
    /// each with that app's guid.
    pub unseen_triggers: Vec<(TableRef, String)>,
    /// The [`SESSION_VALUES`] names some object declares a procedure of: where an object or a
    /// table is in scope, a bare name may be that procedure (ENG-758, d5).
    pub session_names_taken: Vec<String>,
}

impl TableEventInventory {
    /// Give each routine the id of its row in `model_ids` (none: the model does not hold it)
    /// for the graph number [`build`] left there, and sort the lists the id is a key of.
    pub(crate) fn set_model_ids(
        &mut self,
        graph: &ProgramGraph,
        model_ids: &std::collections::HashMap<&RoutineNodeId, &str>,
    ) {
        let subscribers = self.subscribers.iter_mut().map(|s| &mut s.subscriber);
        for at in subscribers
            .chain(self.triggers.iter_mut().map(|t| &mut t.trigger))
            .chain(self.global.iter_mut().map(|s| &mut s.subscriber))
            .chain(self.unreadable.iter_mut().map(|s| &mut s.subscriber))
        {
            at.model_id = at.model_id.take().and_then(|i| {
                let i: usize = i.parse().expect("a routine's number in the graph");
                model_ids.get(&graph.routines[i].id).map(|s| s.to_string())
            });
        }
        self.subscribers.sort();
        self.triggers.sort();
        self.global.sort();
        self.unreadable.sort();
    }

    pub fn subscribers_of(&self, t: &TableRef) -> impl Iterator<Item = &TableEventSub> + use<'_> {
        let t = t.clone();
        self.subscribers.iter().filter(move |s| s.table.is(&t))
    }

    pub fn triggers_of(&self, t: &TableRef) -> impl Iterator<Item = &TableTrigger> + use<'_> {
        let t = t.clone();
        self.triggers.iter().filter(move |s| s.table.is(&t))
    }

    /// The apps loaded from symbols only that declare a codeunit: their
    /// subscribers are not seen.
    pub fn unseen_code_apps(&self) -> impl Iterator<Item = &InventoryApp> {
        self.apps.iter().filter(|a| !a.source && a.codeunits > 0)
    }

    /// The apps loaded from symbols only that declare a table or table
    /// extension: their table triggers are not seen.
    pub fn unseen_trigger_apps(&self) -> impl Iterator<Item = &InventoryApp> {
        self.apps
            .iter()
            .filter(|a| !a.source && a.table_objects > 0)
    }

    /// Whether `t`'s triggers are not all seen ([`Self::unseen_triggers`]).
    #[must_use]
    pub fn triggers_unseen(&self, t: &TableRef) -> bool {
        self.unseen_triggers.iter().any(|(u, _)| u.is(t))
    }

    /// The symbol-only apps that declare or extend `t` (whose triggers on
    /// it are not seen).
    pub fn unseen_trigger_apps_of<'a>(&'a self, t: &'a TableRef) -> impl Iterator<Item = &'a str> {
        self.unseen_triggers
            .iter()
            .filter(move |(u, _)| u.is(t))
            .map(|(_, app)| app.as_str())
    }
}

/// The record-operation trigger families: a table's `On<Op>` and an
/// extension's `OnBefore<Op>`/`OnAfter<Op>` (alc 18.0.41 accepts all three in
/// a table extension), with `Validate` as a field trigger.
fn trigger_family(name_lc: &str) -> bool {
    let Some(rest) = name_lc.strip_prefix("on") else {
        return false;
    };
    let op = rest
        .strip_prefix("before")
        .or_else(|| rest.strip_prefix("after"))
        .unwrap_or(rest);
    matches!(op, "insert" | "modify" | "delete" | "rename" | "validate")
}

/// Whether an `#if` context holds for a routine at a location (`None`: not decided).
type PreprocActive<'a> = dyn Fn(&[(String, bool)], &RoutineLoc) -> Option<bool> + 'a;

/// The parsed files declaring each object, by (folded app guid, kind, key),
/// each with its app's guid as the parse units spell it.
type DeclIndex<'a> = std::collections::HashMap<
    (String, ObjectKind, ObjKey),
    Vec<(&'a str, &'a crate::snapshot::parse::ParsedFile)>,
>;

/// Every declaration of one program node (its `#if` arms, the copies of its
/// object in several files, split declarations), by declaration-node
/// identity, and the copies of its object (file, object index).
struct NodeDecls<'a> {
    /// (file, object index, routine index).
    decls: Vec<(&'a crate::snapshot::parse::ParsedFile, usize, usize)>,
    /// Copies of the object (file, object index), with a declaration of the node or not.
    copies: Vec<(&'a crate::snapshot::parse::ParsedFile, usize)>,
    /// The subscription asked about (the node's `[EventSubscriber]`, which
    /// the graph took from the union of its declarations): each declaration
    /// is judged by its OWN attribute against it ([`Self::subscribes`]).
    want: Option<crate::program::resolve::event::ParsedSubscriberArgs>,
    /// Its app ships source: with no parsed declaration (its trees not
    /// held), its declarations are not known, so it is never `Yes`.
    sourced: bool,
    /// ENG-652 (sol r2): a subscriber whose codeunit sits under a whole-object `#if` and is
    /// not in its package's symbols: that build did not compile it, so it is in no build.
    not_compiled: bool,
    /// ENG-652: a subscriber (a codeunit's routine): its object's whole-object `#if` is true
    /// only by a compiled fact (its package lists the codeunit, [`Self::listed`], or the
    /// app's compiled symbols hold it, [`Self::copy_live`]); else undecided, since the table
    /// it subscribes to exists whether the codeunit compiled or not. ENG-701: so is a table
    /// extension's trigger's. A table's own trigger's object arm is its table's own: where the
    /// table compiles, so does the trigger.
    object_arm_open: bool,
    /// ENG-652: its package's symbols list the subscriber's codeunit: some copy compiled.
    /// ENG-701: or the trigger's table extension.
    listed: bool,
    /// ENG-701: the open object arms met all the same: a table extension's arms its base
    /// table's presence holds, in the same app and symbols ([`base_presence_met`]).
    met: Vec<(String, bool)>,
    /// ENG-701 (sol r1 P2): the builds some copy of the object exists in, over all its copies
    /// (`build::survivor_context`, the rule of `ObjectNode::presence`): copies under `#if X` and
    /// `#if not X` together exist in every build. The open arm is judged on these, not per copy.
    /// Guarded copies in a file that sets its own symbols are not merged: one opaque entry.
    arm_presence: Box<[(String, bool)]>,
    /// ENG-652: the symbols the node's app WAS compiled with (a package manifest's,
    /// `CompilationContext::preproc_symbols_compiled`), the only facts that decide a copy's
    /// whole-object `#if` ([`Self::copy_dead`]). `None` for a workspace app: its `app.json`
    /// is not the build (`alc /define` may add symbols, ENG-618).
    compiled_syms: Option<&'a std::collections::BTreeSet<String>>,
    counters: &'a WorkCounters,
}

/// The inventory's counted work (perf-trace counters `table_events.*`):
/// deterministic, unlike wall time on a loaded host.
#[derive(Default)]
struct WorkCounters {
    /// `file_declaration_nodes` calls, and the routines they walk.
    fdn_calls: std::cell::Cell<u64>,
    fdn_routines: std::cell::Cell<u64>,
    /// `NodeDecls` built, and those the one-routine shortcut answered.
    node_decls: std::cell::Cell<u64>,
    node_decls_short: std::cell::Cell<u64>,
    /// Per-declaration verdict passes, and the declarations they judge.
    verdict_passes: std::cell::Cell<u64>,
    verdict_decls: std::cell::Cell<u64>,
    /// `trigger_family` calls.
    trigger_family: std::cell::Cell<u64>,
}

impl WorkCounters {
    fn add(c: &std::cell::Cell<u64>, n: u64) {
        c.set(c.get() + n);
    }

    fn emit(&self) {
        use crate::engine::perf_trace::counter;
        counter("table_events.fdn_calls", self.fdn_calls.get());
        counter("table_events.fdn_routines", self.fdn_routines.get());
        counter("table_events.node_decls", self.node_decls.get());
        counter("table_events.node_decls_short", self.node_decls_short.get());
        counter("table_events.verdict_passes", self.verdict_passes.get());
        counter("table_events.verdict_decls", self.verdict_decls.get());
        counter("table_events.trigger_family", self.trigger_family.get());
    }
}

/// Whether one declaration's own `[EventSubscriber]` attributes make the
/// subscription asked about. There is no "no": `build::split_declarations`
/// gives copies whose readable attributes subscribe differently nodes of
/// their own, so every readable declaration of a merged node carries the
/// subscription; one whose attributes do not read as it is at most `May`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subscribes {
    /// A readable attribute equal to it.
    Yes,
    /// Anything else (an attribute the engine could not read): the
    /// declaration may subscribe, never surely.
    May,
}

/// The declaration nodes of each parsed file (`file_declaration_nodes`),
/// computed once per file for the whole inventory.
type FileNodes<'a> = std::cell::RefCell<
    std::collections::HashMap<
        *const crate::snapshot::parse::ParsedFile,
        std::rc::Rc<Vec<Vec<RoutineNodeId>>>,
    >,
>;

/// The symbols each app was compiled with, by folded guid: only apps whose symbols are
/// compiled facts (`CompilationContext::preproc_symbols_compiled`).
type CompiledSyms<'a> = std::collections::HashMap<String, &'a std::collections::BTreeSet<String>>;

/// ENG-701: the arms of table extension `ext`'s trigger met through its base table: the
/// base's presence (what all its copies share), when the base is in the same app and no file
/// of either sets its own symbols, so the same arm is the same switch. Elsewhere none.
fn base_presence_met(
    graph: &ProgramGraph,
    index: &DeclIndex<'_>,
    ext: &NodeDecls<'_>,
    id: &RoutineNodeId,
) -> Vec<(String, bool)> {
    let base = graph
        .object(&id.object)
        .and_then(|o| graph.base_of(o))
        .filter(|b| b.id.app == id.object.app && !b.presence.is_empty());
    let Some(base) = base else {
        return Vec::new();
    };
    let app = graph.apps.resolve(id.object.app).guid.fold_identifier();
    let own = |text: &str| crate::program::build::sets_own_symbols(text);
    let base_files = index.get(&(app, ObjectKind::Table, base.id.key.clone()));
    if base_files.is_none_or(|fs| fs.iter().any(|(_, pf)| own(&pf.text)))
        || ext.copies.iter().any(|(pf, _)| own(&pf.text))
    {
        return Vec::new();
    }
    base.presence.to_vec()
}

/// [`NodeDecls`] of `id` from the parsed files that declare its object.
fn node_decls<'a>(
    graph: &ProgramGraph,
    index: &DeclIndex<'a>,
    file_nodes: &FileNodes<'_>,
    sourced: &std::collections::HashSet<String>,
    compiled: &CompiledSyms<'a>,
    counters: &'a WorkCounters,
    id: &RoutineNodeId,
) -> NodeDecls<'a> {
    WorkCounters::add(&counters.node_decls, 1);
    let app = graph.apps.resolve(id.object.app).guid.fold_identifier();
    let mut out = NodeDecls {
        decls: Vec::new(),
        copies: Vec::new(),
        want: None,
        sourced: sourced.contains(&app),
        not_compiled: false,
        object_arm_open: false,
        listed: false,
        met: Vec::new(),
        arm_presence: Box::default(),
        compiled_syms: compiled.get(&app).copied(),
        counters,
    };
    let Some(files) = index.get(&(app, id.object.kind, id.object.key.clone())) else {
        return out;
    };
    // The common case, without computing the file's declaration nodes: one
    // copy of the object, holding exactly one routine of the node's name.
    // The node's declarations are routines of its name in copies of its
    // object, so that routine is its one declaration.
    out.copies = files
        .iter()
        .flat_map(|(_, pf)| {
            pf.file
                .objects
                .iter()
                .enumerate()
                .filter(|(_, o)| {
                    o.kind == id.object.kind && ObjKey::from_source(o) == id.object.key
                })
                .map(move |(oi, _)| (*pf, oi))
        })
        .collect();
    if let [(pf, oi)] = out.copies[..] {
        let named: Vec<usize> = pf.file.objects[oi]
            .routines
            .iter()
            .enumerate()
            // No folded copy per routine: that allocation cost as much as
            // the shortcut saved (samply, 2026-11-27).
            .filter(|(_, r)| r.name.eq_fold_identifier(&id.name_lc))
            .map(|(ri, _)| ri)
            .collect();
        if let [ri] = named.as_slice() {
            WorkCounters::add(&counters.node_decls_short, 1);
            out.decls.push((pf, oi, *ri));
            return out;
        }
    }
    for (guid, pf) in files {
        let key = std::ptr::from_ref(*pf);
        let cached = file_nodes.borrow().get(&key).cloned();
        let nodes = cached.unwrap_or_else(|| {
            WorkCounters::add(&counters.fdn_calls, 1);
            WorkCounters::add(
                &counters.fdn_routines,
                pf.file
                    .objects
                    .iter()
                    .map(|o| o.routines.len() as u64)
                    .sum(),
            );
            let n = std::rc::Rc::new(crate::program::split_decls::file_declaration_nodes(
                graph,
                &pf.file,
                id.object.app,
                &crate::program::split_decls::unit_id(guid, &pf.virtual_path),
            ));
            file_nodes.borrow_mut().insert(key, std::rc::Rc::clone(&n));
            n
        });
        for (oi, ns) in nodes.iter().enumerate() {
            let o = &pf.file.objects[oi];
            if o.kind != id.object.kind || ObjKey::from_source(o) != id.object.key {
                continue;
            }
            out.decls.extend(
                ns.iter()
                    .enumerate()
                    .filter(|(_, n)| *n == id)
                    .map(|(ri, _)| (*pf, oi, ri)),
            );
        }
    }
    out
}

impl NodeDecls<'_> {
    /// ENG-652, ENG-701: opens the whole-object arm ([`Self::object_arm_open`]) and reads the
    /// package's listing of objects of type `ty` ([`Self::listed`]). Read from the parsed
    /// copies: a dependency's object need not be a graph object. A copy under a whole-object
    /// `#if` its package does not list was not compiled ([`Self::not_compiled`]).
    fn open_object_arm(
        &mut self,
        graph: &ProgramGraph,
        snap: &crate::snapshot::AppSetSnapshot,
        app: crate::program::node::AppRef,
        ty: crate::types::ObjectType,
    ) {
        self.object_arm_open = true;
        let parsed = self.copies.iter().map(|(pf, oi)| &pf.file.objects[*oi]);
        if !parsed.clone().any(|o| !o.preproc_context.is_empty()) {
            return;
        }
        let contexts: Vec<&[(String, bool)]> = parsed
            .clone()
            .map(|o| o.preproc_context.as_slice())
            .collect();
        // sol r2 P1: `#define` is per file, so the same name in two files' arms may be two
        // switches: copies in a file that sets its own symbols are not merged into one coverage
        // (`#define X` + `#if not X` beside `#if X` elsewhere compiles neither without X).
        let own = self
            .copies
            .iter()
            .any(|(pf, _)| crate::program::build::sets_own_symbols(&pf.text));
        // An unguarded copy exists in every build, whatever another file defines (Opus r2 P3-1).
        self.arm_presence = if own && contexts.len() > 1 && !contexts.iter().any(|c| c.is_empty()) {
            Box::new([(
                "(copies in files that set their own symbols)".to_string(),
                true,
            )])
        } else {
            crate::program::build::survivor_context(&contexts)
        };
        let guarded = parsed.clone().all(|o| !o.preproc_context.is_empty());
        let number = parsed.clone().find_map(|o| o.id);
        let guid = &graph.apps.resolve(app).guid;
        let listed = snap
            .apps
            .iter()
            .find(|a| a.id.guid.eq_fold_identifier(guid))
            .and_then(|a| a.abi.as_ref())
            .map(|p| {
                p.objects
                    .iter()
                    .any(|x| x.object_type == ty && number == Some(x.id))
            });
        self.listed = listed == Some(true);
        if guarded && listed == Some(false) {
            self.not_compiled = true;
        }
    }

    fn decl(&self, i: usize) -> &al_syntax::ir::RoutineDecl {
        let (pf, oi, ri) = self.decls[i];
        &pf.file.objects[oi].routines[ri]
    }

    /// Whether declaration `i`'s own attributes make [`Self::want`] (always
    /// `Yes` when nothing is asked, as for a trigger).
    fn subscribes(&self, i: usize) -> Subscribes {
        let Some(want) = &self.want else {
            return Subscribes::Yes;
        };
        let ir = &self.decls[i].0.file.ir;
        let attrs: Vec<crate::program::resolve::event::ParsedSubscriberArgs> = self
            .decl(i)
            .attributes_parsed
            .iter()
            .filter(|a| a.name.eq_fold_identifier("eventsubscriber"))
            .map(|a| crate::program::resolve::event::read_event_subscriber_ir(a, ir))
            .collect();
        if attrs.iter().any(|a| !a.is_unreadable() && a == want) {
            Subscribes::Yes
        } else {
            Subscribes::May
        }
    }

    /// Each declaration judged as a whole in its own file: its `#if`
    /// verdict (`#define`s are per file; `Some(true)` under no `#if`) with
    /// its own attribute: one that only may be the subscription is
    /// undecided at best. The whole-object arms around its copy are judged
    /// apart, from compiled facts only ([`Self::copy_dead`]); its own arms
    /// inside the object as before.
    fn own_verdicts(&self, at: &RoutineLoc, active: &PreprocActive<'_>) -> Vec<Option<bool>> {
        WorkCounters::add(&self.counters.verdict_passes, 1);
        WorkCounters::add(&self.counters.verdict_decls, self.decls.len() as u64);
        (0..self.decls.len())
            .map(|i| {
                let d = self.decl(i);
                let (pf, oi, _) = self.decls[i];
                let here = RoutineLoc {
                    path: pf.virtual_path.clone(),
                    ..at.clone()
                };
                // Its own arms only: the whole object's are judged by `copy_dead`.
                let object_ctx = &pf.file.objects[oi].preproc_context;
                let ctx: Vec<(String, bool)> = d
                    .preproc_context()
                    .iter()
                    .filter(|c| !object_ctx.contains(c))
                    .cloned()
                    .collect();
                let guard = if self.not_compiled || self.copy_dead(pf, oi) {
                    Some(false)
                } else {
                    let own = if ctx.is_empty() {
                        Some(true)
                    } else {
                        active(&ctx, &here)
                    };
                    // A subscriber's or extension's object arm no compiled fact decides (and
                    // its base does not meet): never surely in. Judged over all its copies:
                    // copies that together exist in every build leave nothing to decide.
                    if self.object_arm_open
                        && self.arm_presence.iter().any(|c| !self.met.contains(c))
                        && !self.listed
                        && !self.copy_live(pf, oi)
                    {
                        own.filter(|g| !*g)
                    } else {
                        own
                    }
                };
                match self.subscribes(i) {
                    Subscribes::May => guard.filter(|g| !*g),
                    Subscribes::Yes => guard,
                }
            })
            .collect()
    }

    /// Declaration `i`'s location (path and 1-based line).
    fn location(&self, i: usize) -> (String, u32) {
        (
            self.decls[i].0.virtual_path.clone(),
            self.decl(i).name_origin.start.row + 1,
        )
    }

    /// ENG-652: copy `oi` of file `pf` is not compiled: its whole-object `#if` guard
    /// (`ObjectDecl::preproc_context`) is DECIDED false by the symbols its app was compiled
    /// with ([`Self::compiled_syms`]), in a file that sets none of its own. Never from a
    /// workspace's `app.json` (ENG-618: not the build), so a workspace's copies are judged as
    /// before ENG-652 (any may be the one compiled).
    fn copy_dead(&self, pf: &crate::snapshot::parse::ParsedFile, oi: usize) -> bool {
        self.copy_compiled(pf, oi) == Some(false)
    }

    /// ENG-652: copy `oi` of file `pf` has a whole-object `#if` its app's compiled symbols
    /// decide TRUE ([`Self::copy_dead`]'s other side).
    fn copy_live(&self, pf: &crate::snapshot::parse::ParsedFile, oi: usize) -> bool {
        self.copy_compiled(pf, oi) == Some(true)
    }

    /// ENG-652: the whole-object `#if` its package's listing decides (one copy, listed, its
    /// arm not decided by compiled symbols), for the labels; empty otherwise.
    fn listed_arm(&self) -> Vec<(String, bool)> {
        match self.copies.as_slice() {
            [(pf, oi)] if self.listed && !self.copy_live(pf, *oi) => {
                pf.file.objects[*oi].preproc_context.to_vec()
            }
            _ => Vec::new(),
        }
    }

    /// The compiled symbols' verdict on a copy's whole-object `#if`: `None` with no such
    /// guard, no compiled symbols, or a file that sets its own.
    fn copy_compiled(&self, pf: &crate::snapshot::parse::ParsedFile, oi: usize) -> Option<bool> {
        let syms = self.compiled_syms?;
        let ctx = &pf.file.objects[oi].preproc_context;
        if ctx.is_empty() || crate::program::build::sets_own_symbols(&pf.text) {
            return None;
        }
        crate::snapshot::compilation::preproc_holds(ctx, syms)
    }

    /// The copies of the object not ruled out ([`Self::copy_dead`]); an undecided guard
    /// keeps the copy.
    fn live_copies(&self) -> Vec<(*const crate::snapshot::parse::ParsedFile, usize)> {
        self.copies
            .iter()
            .filter(|(pf, oi)| !self.copy_dead(pf, *oi))
            .map(|(pf, oi)| (std::ptr::from_ref(*pf), *oi))
            .collect()
    }

    /// [`Self::own_verdicts`] as candidates among the arms: with several
    /// live copies of the object ([`Self::live_copies`]: whole-object guards
    /// not decided false) a true one decides nothing, since either copy may
    /// be the one compiled; a false one still rules its declaration out.
    fn verdicts(&self, at: &RoutineLoc, active: &PreprocActive<'_>) -> Vec<Option<bool>> {
        let several = self.live_copies().len() > 1;
        self.own_verdicts(at, active)
            .into_iter()
            .map(|v| if several && v == Some(true) { None } else { v })
            .collect()
    }

    /// The node's one verdict ([`Presence`]), per live copy of its object
    /// ([`Self::live_copies`]: a copy whose whole-object guard is decided false
    /// is not compiled and counts for nothing; any live copy may be the one
    /// compiled):
    /// - a copy is IN when at least one of its declarations is definitely
    ///   applicable (its own attribute is the subscription, `Yes`, and its
    ///   guard is true); OUT when it holds none, or every one is definitely
    ///   out (a false guard, or an attribute that is not the subscription);
    ///   else undecided. Declarations definitely out never count against a
    ///   copy (a known-inactive arm beside a known-active one).
    /// - `Yes`: every live copy is IN (whichever copy a build takes, it is
    ///   in); `No`: every live copy is OUT (or none is live); `May`: anything
    ///   else.
    ///
    /// With no parsed declaration, the node's own context in the file it
    /// keeps (`fallback`).
    fn presence(
        &self,
        at: &RoutineLoc,
        active: &PreprocActive<'_>,
        fallback: &[(String, bool)],
    ) -> Presence {
        if self.not_compiled {
            return Presence::No;
        }
        if self.decls.is_empty() {
            return if self.sourced {
                // Its app has source but its trees are not held: its
                // declarations are not known, never a definite `Yes`. Not
                // reachable today, so no test pins it: only `FULL` and
                // `ON_DEMAND` builds carry this inventory's need, and both
                // hold every sourced app's trees (`ensure_dep_bodies`). It
                // guards a future profile that does not.
                Presence::May
            } else if fallback.is_empty() {
                Presence::Yes
            } else {
                match active(fallback, at) {
                    Some(true) => Presence::Yes,
                    Some(false) => Presence::No,
                    None => Presence::May,
                }
            };
        }
        let v = self.own_verdicts(at, active);
        // Each live copy: IN (`Some(true)`), OUT (`Some(false)`; also a copy
        // holding no declaration of it) or undecided (`None`).
        let mut copies: Vec<(
            *const crate::snapshot::parse::ParsedFile,
            usize,
            Option<bool>,
        )> = self
            .live_copies()
            .into_iter()
            .map(|(pf, oi)| (pf, oi, Some(false)))
            .collect();
        for (i, (pf, oi, _)) in self.decls.iter().enumerate() {
            let key = (std::ptr::from_ref(*pf), *oi);
            // A declaration in a dead copy is not compiled.
            let Some(c) = copies.iter_mut().find(|c| (c.0, c.1) == key) else {
                continue;
            };
            c.2 = match (c.2, v[i]) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (None, _) | (_, None) => None,
                (Some(false), Some(false)) => Some(false),
            };
        }
        let all_out = copies.iter().all(|c| c.2 == Some(false));
        let all_in = copies.iter().all(|c| c.2 == Some(true));
        if all_out {
            Presence::No
        } else if all_in {
            Presence::Yes
        } else {
            Presence::May
        }
    }

    /// Any declaration's object is `EventSubscriberInstance = Manual`.
    fn manual(&self) -> bool {
        self.decls.iter().any(|(pf, oi, _)| {
            crate::program::resolve::event::read_event_subscriber_instance(&pf.file.objects[*oi])
        })
    }
}

/// The tables (as written) a table extension's trigger may extend: the
/// target of each copy of the extension holding a declaration of THIS
/// trigger (`decls`: by exact node id, so another field's trigger of the
/// same name never lends its copy) that is not ruled out. Empty when none is
/// parsed.
fn arm_targets(decls: &NodeDecls<'_>, at: &RoutineLoc, active: &PreprocActive<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, v) in decls.own_verdicts(at, active).into_iter().enumerate() {
        if v == Some(false) {
            continue;
        }
        let (pf, oi, _) = decls.decls[i];
        let Some(target) = &pf.file.objects[oi].extends_target else {
            continue;
        };
        if !out.iter().any(|t| t.eq_fold_identifier(target)) {
            out.push(target.clone());
        }
    }
    out
}

/// Why an unbound subscription naming codeunit 49 is only a possible match.
const UNBOUND_GTM: &str = "not bound to the Base Application's codeunit 49 GlobalTriggerManagement (a possible match by its written publisher)";

/// Why a trigger is only possible ([`Presence::May`]).
const POSSIBLE_TRIGGER: &str = "a trigger only possibly in the build: under an #if its app's symbols do not decide, or declared in only some #if copies of its object (which copy compiles is not known)";

/// A table extension trigger whose table is not known: a may-match on each
/// candidate table's matching event (on any table when there is none), so
/// that operation reads `unknown`, never a silent none-observed.
fn push_unplaced_trigger(
    inv: &mut TableEventInventory,
    r: &crate::program::node_extract::RoutineNode,
    field: Option<&str>,
    candidates: &[String],
    at: RoutineLoc,
    why: Option<&str>,
) {
    let name = r.name.fold_identifier();
    let op = ["onbefore", "onafter", "on"]
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .unwrap_or(&name);
    let why = match why {
        Some(w) => w.to_string(),
        None if candidates.is_empty() => {
            "a table extension trigger whose table is not known".to_string()
        }
        None => format!(
            "a table extension trigger whose table is not known: its #if arms extend {}",
            candidates.join(", ")
        ),
    };
    let names: Vec<Option<String>> = if candidates.is_empty() {
        vec![None]
    } else {
        candidates
            .iter()
            .map(|c| Some(c.fold_identifier()))
            .collect()
    };
    for n in names {
        inv.unreadable.push(UnreadableSub {
            object_type_lc: Some("table".into()),
            publisher_id: None,
            publisher_name_lc: n,
            event_lc: Some(format!("onafter{op}event")),
            element_lc: field.map(|f| f.fold_identifier()),
            subscriber: at.clone(),
            why: why.clone(),
        });
    }
}

/// ENG-593: a file with parse errors may have lost a subscriber of any event
/// (`Recovery::anywhere`), or else a trigger of a table it declares.
fn push_lost_code(
    inv: &mut TableEventInventory,
    ctx: &crate::program::resolve::full::ProgramContext,
) {
    let lost = super::events::LostCode::of(ctx);
    let apps = &ctx.graph().apps;
    let wide = lost.anywhere();
    let tables: Vec<Option<String>> = if wide {
        vec![None]
    } else {
        lost.tables_lc.into_iter().map(Some).collect()
    };
    for f in lost.files.iter().filter(|f| f.anywhere || !wide) {
        let (app_name, path) = f.path.split_once("::").unwrap_or(("", f.path.as_str()));
        let app = apps.find_by_name(app_name);
        for table in &tables {
            inv.unreadable.push(UnreadableSub {
                object_type_lc: table.as_ref().map(|_| "table".into()),
                publisher_id: None,
                publisher_name_lc: table.clone(),
                event_lc: None,
                element_lc: None,
                subscriber: RoutineLoc {
                    routine: "a file with parse errors".into(),
                    routine_key: String::new(),
                    model_id: None,
                    app_guid: app.map_or_else(String::new, |a| apps.resolve(a).guid.clone()),
                    path: path.to_string(),
                    line: f.line,
                    workspace: app == Some(ctx.primary_app_ref),
                },
                why: "parse errors".into(),
            });
        }
    }
}

/// The Base Application, the only app whose codeunit 49 is GlobalTriggerManagement.
const BASE_APPLICATION: &str = "437dbf0e-84ff-417a-965d-ed2bb9650972";

/// ENG-758: whether `loc` is a routine of the Base Application's codeunit 49
/// "GlobalTriggerManagement". Its own setup subscribers are in every BC database and pass the
/// flags on to run-time settings (the change log, for one): a `Conditional` they give is a
/// condition of the database, not of the code d5 reads.
#[must_use]
pub fn is_base_global_trigger_management(loc: &RoutineLoc) -> bool {
    loc.app_guid.eq_fold_identifier(BASE_APPLICATION)
        && loc
            .routine
            .starts_with("Codeunit \"GlobalTriggerManagement\"::")
}

/// An object's declared id as a global-trigger identity: codeunit 49 counts
/// only in the Base Application (another app's codeunit 49 is not it).
fn identity_id(graph: &ProgramGraph, o: &crate::program::node_extract::ObjectNode) -> Option<i64> {
    o.declared_id.filter(|&d| {
        d != gt::GLOBAL_TRIGGER_MANAGEMENT_ID
            || graph
                .apps
                .resolve(o.id.app)
                .guid
                .eq_fold_identifier(BASE_APPLICATION)
    })
}

fn table_ref(graph: &ProgramGraph, id: &ObjectNodeId) -> Option<TableRef> {
    let o = graph.object(id)?;
    let app = graph.apps.resolve(id.app);
    Some(TableRef {
        app_guid: app.guid.clone(),
        number: match &id.key {
            ObjKey::Id(n) => Some(*n),
            ObjKey::Name(_) => o.declared_id,
        },
        name: o.name.to_string(),
    })
}

/// Build the inventory from the program (`index`: its subscriptions). It needs no model rows,
/// so it can be read before they are made and the dependency trees freed: each routine's
/// `model_id` is its number in the graph until [`TableEventInventory::set_model_ids`].
#[must_use]
pub fn build(
    ctx: &crate::program::resolve::full::ProgramContext,
    index: &SubscriberIndex,
) -> TableEventInventory {
    // Every node's declarations are judged from the dependency trees too:
    // hold them (an `OnDemand` build parses them now, as other readers of
    // dependency trees do), so a resident `--low-mem` revision answers as a
    // cold build does. A `Summary` build never holds them; a sourced app's
    // nodes would then read `May` (`NodeDecls::presence`), but no `Summary`
    // profile carries this inventory's need today.
    if ctx.dep_bodies().is_none()
        && ctx.profile().dependency_bodies == crate::program::profile::DependencyBodies::OnDemand
    {
        let _s = crate::engine::perf_trace::span("b3", "b3.table_events.dep_trees");
        ctx.ensure_dep_bodies();
    }
    let graph = ctx.graph();
    let surface = ctx.decl_surface();
    let workspace = ctx.primary_app_ref;
    let loc = |id: &RoutineNodeId| -> RoutineLoc {
        let app = graph.apps.resolve(id.object.app);
        let object = graph
            .object(&id.object)
            .map_or_else(|| "?".to_string(), |o| o.name.to_string());
        let meta = surface.get_with_path(id);
        // A symbol-only routine has no declaration meta: its node's name.
        let name = meta.map_or_else(
            || {
                graph.routines.find(id).map_or_else(
                    || id.name_lc.to_string(),
                    |i| graph.routines[i].name.to_string(),
                )
            },
            |(m, _)| m.name.to_string(),
        );
        let name = match meta.and_then(|(m, _)| m.enclosing_member.clone()) {
            Some(f) => format!("\"{f}\"::{name}"),
            None => name,
        };
        RoutineLoc {
            routine: format!("{:?} \"{object}\"::{name}", id.object.kind),
            routine_key: super::model_routine_key(graph, id),
            model_id: graph.routines.find(id).map(|i| i.to_string()),
            app_guid: app.guid.clone(),
            path: meta.map_or_else(String::new, |(_, p)| p.to_string()),
            line: meta.map_or(0, |(m, _)| m.name_origin.start.row + 1),
            workspace: id.object.app == workspace,
        }
    };
    let manual_of = |id: &RoutineNodeId| {
        graph
            .routines
            .find(id)
            .is_some_and(|i| graph.routines[i].subscriber_instance_manual)
    };
    // The `#if` verdict needs the app's real symbols and a file that defines
    // none of its own (`#define`/`#undef` change them for that file).
    let preproc_active = |context: &[(String, bool)], at: &RoutineLoc| -> Option<bool> {
        if context.is_empty() {
            return None;
        }
        let app = ctx
            .snapshot()
            .apps
            .iter()
            .find(|a| a.id.guid.eq_fold_identifier(&at.app_guid))?;
        if !app.compilation.preproc_symbols_known {
            return None;
        }
        let file = app
            .source
            .as_ref()?
            .files
            .iter()
            .find(|f| f.virtual_path == at.path)?;
        // Any case: alc reads `#DEFINE` as `#define` (ENG-652 sol r1, alc 18.0.41).
        if crate::program::build::sets_own_symbols(&file.text) {
            return None;
        }
        preproc_holds(context, &app.compilation.preproc_symbols)
    };
    // The parsed files declaring each object: a merged subscriber node's
    // declarations may sit in several, and every fact about the node comes
    // from all of them (never from the file the node keeps alone).
    let index_span = crate::engine::perf_trace::span("b3", "b3.table_events.decl_index");
    let mut decl_index: DeclIndex<'_> = std::collections::HashMap::new();
    for u in ctx
        .parsed()
        .iter()
        .chain(ctx.dep_bodies().into_iter().flatten())
    {
        let app = u.app.guid.fold_identifier();
        for pf in &u.files {
            for o in &pf.file.objects {
                let files = decl_index
                    .entry((app.clone(), o.kind, ObjKey::from_source(o)))
                    .or_default();
                if !files.iter().any(|(_, f)| std::ptr::eq(*f, pf)) {
                    files.push((u.app.guid.as_str(), pf));
                }
            }
        }
    }
    let file_nodes: FileNodes<'_> = std::cell::RefCell::default();
    let counters = WorkCounters::default();
    // The apps that ship source (folded guids).
    let sourced: std::collections::HashSet<String> = ctx
        .snapshot()
        .apps
        .iter()
        .filter(|a| a.source.as_ref().is_some_and(|s| !s.files.is_empty()))
        .map(|a| a.id.guid.fold_identifier())
        .collect();
    // The apps whose symbols are compiled facts (ENG-652, ENG-618).
    let compiled: CompiledSyms<'_> = ctx
        .snapshot()
        .apps
        .iter()
        .filter(|a| a.compilation.preproc_symbols_compiled)
        .map(|a| (a.id.guid.fold_identifier(), &a.compilation.preproc_symbols))
        .collect();
    // A node's raw `#if` context: for the labels only, never a verdict.
    let node_context = |node: Option<&crate::program::node_extract::RoutineNode>| {
        node.map_or_else(Vec::new, |n| n.preproc_context.to_vec())
    };
    // A subscriber row's location: the declaration that decides it (the
    // same arms `setup_scope` reads), not the kept one by default.
    let located = |kept: RoutineLoc, decls: &NodeDecls<'_>| -> RoutineLoc {
        if decls.decls.is_empty() {
            return kept;
        }
        let deciding = deciding_arms(&decls.verdicts(&kept, &preproc_active));
        deciding_location(kept, decls, &deciding)
    };

    let mut inv = TableEventInventory::default();
    for o in graph.objects.iter() {
        if o.id.kind == ObjectKind::Table
            && let Some(t) = table_ref(graph, &o.id)
        {
            inv.tables.push(t);
        }
    }
    drop(index_span);

    let subs_span = crate::engine::perf_trace::span("b3", "b3.table_events.subscriptions");
    for s in index.subscriptions() {
        let conditions = &s.conditions;
        let node = graph
            .routines
            .find(&s.subscriber)
            .map(|i| &graph.routines[i]);
        let mut decls = node_decls(
            graph,
            &decl_index,
            &file_nodes,
            &sourced,
            &compiled,
            &counters,
            &s.subscriber,
        );
        decls.want = node
            .and_then(|n| n.event_subscribers.get(s.ordinal))
            .cloned();
        // ENG-652 (Opus r1 P3-2, sol r2 P2): a package's symbols list the codeunits it
        // compiled, whatever symbols it was built with (alc 18.0.41, engine-notes/eng652/
        // alc-symref: an `Access = Internal` codeunit is listed, a `#if` copy its build left
        // out is not, though the package's source still holds it). One under a whole-object
        // `#if` that is not listed was not compiled, and a listed one was (some copy of it). An
        // unguarded one not listed only says the list is short. With no list (a workspace,
        // a package without symbols) its whole-object arm stays undecided
        // (`NodeDecls::object_arm_open`): `app.json` is not the build (ENG-618).
        if s.subscriber.object.kind == ObjectKind::Codeunit {
            decls.open_object_arm(
                graph,
                ctx.snapshot(),
                s.subscriber.object.app,
                crate::types::ObjectType::Codeunit,
            );
        }
        // Manual when any declaration's codeunit is (`manual_of` is the kept
        // copy's): such a copy may be the one compiled.
        let manual = conditions.contains(&Condition::ManualBinding)
            || manual_of(&s.subscriber)
            || decls.manual();
        let bound = match &s.outcome {
            SubscriptionOutcome::Bound(p) => graph.object(&p.object),
            _ => None,
        };
        if let Some(channel) = gt::channel_of(
            &s.publisher_object_type,
            s.publisher_id,
            &s.publisher_name,
            bound.map(|o| (identity_id(graph, o), o.name.as_ref())),
        ) {
            // Not bound: codeunit 49 named only by its written name or number
            // may be a lookalike (or a missing Base Application): a possible
            // match, never a read setup or runner.
            if bound.is_none() && channel == gt::Channel::GlobalTriggerManagement {
                let part = |x: &str| (!x.is_empty()).then(|| x.fold_identifier());
                inv.unreadable.push(UnreadableSub {
                    object_type_lc: Some("codeunit".into()),
                    publisher_id: s.publisher_id,
                    publisher_name_lc: part(&s.publisher_name),
                    event_lc: Some(s.event_name_lc.clone()),
                    element_lc: None,
                    subscriber: loc(&s.subscriber),
                    why: UNBOUND_GTM.to_string(),
                });
                continue;
            }
            let subscriber = located(loc(&s.subscriber), &decls);
            let preproc = node_context(node);
            let presence = at_most_may(
                decls.presence(&subscriber, &preproc_active, &preproc),
                conditions,
            );
            let event = graph
                .routines
                .find(&s.subscriber)
                .and_then(|i| {
                    graph.routines[i]
                        .event_subscribers
                        .get(s.ordinal)
                        .map(|a| a.event_name.to_string())
                })
                .unwrap_or_else(|| s.event_name_lc.clone());
            // Codeunit 49's own database setup subscriber, by object number
            // and name: is it read as raising the re-published setup event?
            let gtm_own = channel == gt::Channel::GlobalTriggers
                && s.event_name_lc == "getdatabasetabletriggersetup"
                && s.subscriber.object.kind == ObjectKind::Codeunit
                && graph.object(&s.subscriber.object).is_some_and(|o| {
                    identity_id(graph, o) == Some(gt::GLOBAL_TRIGGER_MANAGEMENT_ID)
                        && o.name.fold_identifier() == "globaltriggermanagement"
                });
            let (setup, republishes) = if gt::is_setup_event(channel, &s.event_name_lc) {
                let mask = s.event_name_lc.ends_with("tabletriggermask");
                let (scope, raises) = setup_scope(
                    ctx,
                    &surface,
                    &s.subscriber,
                    &decls,
                    mask,
                    &subscriber,
                    &preproc_active,
                );
                (Some(scope), gtm_own && raises)
            } else {
                (None, false)
            };
            inv.global.push(GlobalTriggerSub {
                event,
                event_lc: s.event_name_lc.clone(),
                channel,
                subscriber,
                manual,
                setup,
                republishes,
                preproc,
                presence,
            });
            continue;
        }
        let attr = node.and_then(|n| n.event_subscribers.get(s.ordinal));
        if !s.publisher_object_type.eq_fold_identifier("table")
            || attr.is_some_and(|a| a.is_unreadable())
        {
            // Not a table subscription, or one the unreadable loop below lists.
            continue;
        }
        match table_sub_kind(s) {
            TableSubKind::Event => {}
            TableSubKind::NotATriggerEvent => continue,
            TableSubKind::MayMatch(why) => {
                inv.unreadable
                    .push(may_match_entry(s, why, loc(&s.subscriber)));
                continue;
            }
        }
        let SubscriptionOutcome::Bound(pid) = &s.outcome else {
            continue;
        };
        let Some(table) = table_ref(graph, &pid.object) else {
            continue;
        };
        let event = graph.routines.find(pid).map_or_else(
            || s.event_name_lc.clone(),
            |i| graph.routines[i].name.to_string(),
        );
        let subscriber = located(loc(&s.subscriber), &decls);
        let preproc = node_context(node);
        let presence = at_most_may(
            decls.presence(&subscriber, &preproc_active, &preproc),
            conditions,
        );
        // Not compiled, by its package's symbols (above): no row, as a trigger in no build
        // (below). A `No` from a workspace's `app.json` stays listed: not the build (ENG-618).
        if decls.not_compiled {
            continue;
        }
        inv.subscribers.push(TableEventSub {
            table,
            event,
            // The field as the attribute writes it (the index keeps it
            // folded; `element_text` is the reader's display copy).
            element: attr
                .and_then(|a| a.element_text.as_deref().map(str::to_string))
                .or_else(|| s.element.clone()),
            manual,
            skip_on_missing_license: conditions.contains(&Condition::SkipOnMissingLicense),
            skip_on_missing_permission: conditions.contains(&Condition::SkipOnMissingPermission),
            mixed_readings: s.conditional_any && conditions.is_empty(),
            presence,
            preproc,
            listed_arm: decls.listed_arm(),
            subscriber,
        });
    }
    drop(subs_span);

    let triggers_span = crate::engine::perf_trace::span("b3", "b3.table_events.triggers");
    for r in graph.routines.iter() {
        if !r.is_trigger && SESSION_VALUES.contains(&&*r.id.name_lc) {
            inv.session_names_taken.push(r.id.name_lc.to_string());
        }
        for s in r.event_subscribers.iter().filter(|s| s.is_unreadable()) {
            let part = |x: &str| (!x.is_empty()).then(|| x.fold_identifier());
            inv.unreadable.push(UnreadableSub {
                object_type_lc: part(&s.publisher_object_type),
                publisher_id: s.publisher_id,
                publisher_name_lc: part(&s.publisher_name),
                event_lc: part(&s.event_name),
                element_lc: s
                    .element
                    .as_deref()
                    .filter(|e| *e != crate::program::resolve::event::UNREADABLE_ELEMENT)
                    .and_then(part),
                subscriber: loc(&r.id),
                why: "unreadable".to_string(),
            });
        }
        if !r.is_trigger || {
            WorkCounters::add(&counters.trigger_family, 1);
            !trigger_family(&r.id.name_lc)
        } {
            continue;
        }
        let meta = surface.get(&r.id);
        // ENG-604: the field's real name (`Qty "A"`, the IR keeps `Qty ""A""`), as
        // a `Validate` argument and a subscriber's element name it.
        let field = meta.and_then(|m| {
            m.enclosing_member
                .as_deref()
                .map(crate::program::body::scope::unescape_al_identifier)
        });
        // The trigger's one verdict, from its declarations each judged whole
        // (own guards, own copy of the object): `Yes` a definite trigger row,
        // `May` a may-match whatever the copy count, `No` nothing.
        let mut trigger_decls = node_decls(
            graph,
            &decl_index,
            &file_nodes,
            &sourced,
            &compiled,
            &counters,
            &r.id,
        );
        // ENG-701: a table extension's whole-object arm, as a subscriber's codeunit's: the
        // table it extends exists whether the extension compiled or not. Its arms its base
        // table's presence holds are met (where the table's operation runs, the table exists).
        if r.id.object.kind == ObjectKind::TableExtension {
            trigger_decls.open_object_arm(
                graph,
                ctx.snapshot(),
                r.id.object.app,
                crate::types::ObjectType::TableExtension,
            );
            if !trigger_decls.arm_presence.is_empty() {
                trigger_decls.met = base_presence_met(graph, &decl_index, &trigger_decls, &r.id);
            }
        }
        let exists = trigger_decls.presence(&loc(&r.id), &preproc_active, &r.preproc_context);
        if exists == Presence::No {
            continue;
        }
        let possible = exists == Presence::May;
        let (table_id, extension) = match r.id.object.kind {
            ObjectKind::Table => (Some(r.id.object.clone()), false),
            ObjectKind::TableExtension => {
                let resolve = |t: &str| {
                    graph
                        .resolve_object(r.id.object.app, ObjectKind::Table, t)
                        .map(|o| o.id.clone())
                };
                let node = graph.object(&r.id.object);
                let shared = node.filter(|o| o.base_name_is_shared());
                let target = node.and_then(|o| graph.base_of(o)).map(|b| b.id.clone());
                let target = match (target, shared) {
                    // ENG-1201: another table has the name, also when only one is loaded.
                    (_, Some(o)) => Err(o.bases().map(ToString::to_string).collect()),
                    (Some(t), None) => Ok(t),
                    // The `#if` copies of the extension extend different
                    // tables (the graph keeps no target): each candidate is
                    // the table of a copy holding a live declaration of THIS
                    // trigger (exact node id). A single candidate is its
                    // table; whether the trigger is definite is `possible`'s
                    // (below), the one rule for every trigger row.
                    (None, None) => {
                        match arm_targets(&trigger_decls, &loc(&r.id), &preproc_active).as_slice() {
                            [one] => resolve(one).ok_or_else(|| vec![one.clone()]),
                            many => Err(many.to_vec()),
                        }
                    }
                };
                match target {
                    Ok(t) => (Some(t), true),
                    Err(candidates) => {
                        let shared = shared.map(|o| {
                            let words = super::program_calls::shared_base_words(graph, o);
                            format!("a table extension trigger whose table is not known: {words}")
                        });
                        let only_some = (shared.as_deref())
                            .or_else(|| (candidates.len() == 1).then_some(POSSIBLE_TRIGGER));
                        push_unplaced_trigger(
                            &mut inv,
                            r,
                            field.as_deref(),
                            &candidates,
                            loc(&r.id),
                            only_some,
                        );
                        continue;
                    }
                }
            }
            _ => continue,
        };
        let Some(table) = table_id.and_then(|id| table_ref(graph, &id)) else {
            continue;
        };
        if possible {
            push_unplaced_trigger(
                &mut inv,
                r,
                field.as_deref(),
                std::slice::from_ref(&table.name),
                located(loc(&r.id), &trigger_decls),
                Some(POSSIBLE_TRIGGER),
            );
            continue;
        }
        inv.triggers.push(TableTrigger {
            table,
            name: meta.map_or_else(|| r.name.to_string(), |m| m.name.to_string()),
            field,
            trigger: loc(&r.id),
            extension,
        });
    }
    drop(triggers_span);

    let _apps_span = crate::engine::perf_trace::span("b3", "b3.table_events.apps");
    let snap = ctx.snapshot();
    for app in &snap.apps {
        let in_app = |o: &&crate::program::node_extract::ObjectNode| {
            graph
                .apps
                .resolve(o.id.app)
                .guid
                .eq_fold_identifier(&app.id.guid)
        };
        let objects: Vec<_> = graph.objects.iter().filter(in_app).collect();
        let codeunits = objects
            .iter()
            .filter(|o| o.id.kind == ObjectKind::Codeunit)
            .count();
        let table_objects: Vec<_> = objects
            .iter()
            .filter(|o| matches!(o.id.kind, ObjectKind::Table | ObjectKind::TableExtension))
            .collect();
        let source = app.source.as_ref().is_some_and(|s| !s.files.is_empty());
        inv.apps.push(InventoryApp {
            guid: app.id.guid.clone(),
            name: app.id.name.clone(),
            version: app.id.version.clone(),
            source,
            codeunits,
            table_objects: table_objects.len(),
            dependency_missing: objects
                .first()
                .is_some_and(|o| !graph.topology.closure_complete(o.id.app)),
        });
        if !source {
            // A symbol file carries no table trigger: the triggers of this
            // app's tables, and of the tables its extensions extend, are not
            // seen.
            for o in &table_objects {
                // ENG-1201: each table that an extension may extend.
                let tables = match o.id.kind {
                    ObjectKind::Table => vec![**o],
                    _ => graph.bases_of(o),
                };
                for t in tables.iter().filter_map(|t| table_ref(graph, &t.id)) {
                    inv.unseen_triggers.push((t, app.id.guid.clone()));
                }
            }
        }
        // A symbol-only app's non-local global-trigger subscribers are in its
        // symbols (its local ones are not): their bodies are not read.
        for o in app.abi.iter().filter(|_| !source).flat_map(|p| &p.objects) {
            if o.object_type != crate::types::ObjectType::Codeunit {
                continue;
            }
            for m in &o.methods {
                let Some([ty, publisher, event, element]) = &m.subscribes_to else {
                    continue;
                };
                let (id, name) = match publisher.trim().parse::<i64>() {
                    Ok(n) => (Some(n), String::new()),
                    Err(_) => (None, publisher.trim().trim_matches('"').to_string()),
                };
                // The publisher's identity, resolved among the loaded
                // codeunits (one match by number or name), and judged by the
                // source path's rules: a bound publisher by its identity (a
                // lookalike `GlobalTriggerManagement` is not codeunit 49); an
                // unbound codeunit 49 a possible match (an unreadable entry,
                // below); an unbound 2000000002 (a platform number no app can
                // declare) codeunit "Global Triggers" itself.
                let bound_obj: Vec<&crate::program::node_extract::ObjectNode> = graph
                    .objects
                    .iter()
                    .filter(|o| {
                        o.id.kind == ObjectKind::Codeunit
                            && match id {
                                Some(n) => o.declared_id == Some(n),
                                None => o.name.eq_fold_identifier(&name),
                            }
                    })
                    .collect();
                let bound = match bound_obj.as_slice() {
                    [o] => Some(*o),
                    _ => None,
                };
                let channel = gt::channel_of(
                    ty,
                    id,
                    &name,
                    bound.map(|o| (identity_id(graph, o), o.name.as_ref())),
                );
                // A table event: the table named by number or name, when the
                // catalog holds exactly one; otherwise a may-match below.
                let table = ty.eq_fold_identifier("table").then(|| {
                    let found: Vec<&TableRef> = inv
                        .tables
                        .iter()
                        .filter(|t| match id {
                            Some(n) => t.number == Some(n),
                            None => t.name.fold_identifier() == name.fold_identifier(),
                        })
                        .collect();
                    match found.as_slice() {
                        [t] => Some((*t).clone()),
                        _ => None,
                    }
                });
                if channel.is_none() && table.is_none() {
                    continue;
                }
                let event_lc = event.fold_identifier();
                let node = graph.routines.iter().find(|r| {
                    r.id.object.kind == ObjectKind::Codeunit
                        && r.id.object.key == ObjKey::Id(o.id)
                        && r.id.name_lc.as_ref() == m.name.fold_identifier()
                        && graph
                            .apps
                            .resolve(r.id.object.app)
                            .guid
                            .eq_fold_identifier(&app.id.guid)
                });
                let subscriber = node.map_or_else(
                    || RoutineLoc {
                        routine: format!("Codeunit \"{}\"::{}", o.name, m.name),
                        routine_key: String::new(),
                        model_id: None,
                        app_guid: app.id.guid.clone(),
                        path: String::new(),
                        line: 0,
                        workspace: false,
                    },
                    |r| loc(&r.id),
                );
                let manual = o.subscriber_instance_manual;
                match table {
                    Some(Some(table)) => {
                        inv.subscribers.push(TableEventSub {
                            table,
                            event: event.clone(),
                            element: (!element.is_empty()).then(|| element.clone()),
                            subscriber,
                            manual,
                            skip_on_missing_license: false,
                            skip_on_missing_permission: false,
                            mixed_readings: false,
                            preproc: Vec::new(),
                            listed_arm: Vec::new(),
                            // A symbol file keeps the compiled build only.
                            presence: Presence::Yes,
                        });
                        continue;
                    }
                    // Not exactly one table of that name or number: it may be
                    // any of them (never dropped).
                    Some(None) => {
                        inv.unreadable.push(UnreadableSub {
                            object_type_lc: Some("table".into()),
                            publisher_id: id,
                            publisher_name_lc: (!name.is_empty()).then(|| name.fold_identifier()),
                            event_lc: Some(event_lc),
                            element_lc: (!element.is_empty()).then(|| element.fold_identifier()),
                            subscriber,
                            why: "symbols only: its table is not one table of the loaded apps"
                                .to_string(),
                        });
                        continue;
                    }
                    None => {}
                }
                let Some(channel) = channel else { continue };
                // Not bound: codeunit 49 named only by its written publisher
                // is a possible match, as on the source path.
                if bound.is_none() && channel == gt::Channel::GlobalTriggerManagement {
                    inv.unreadable.push(UnreadableSub {
                        object_type_lc: Some("codeunit".into()),
                        publisher_id: id,
                        publisher_name_lc: (!name.is_empty()).then(|| name.fold_identifier()),
                        event_lc: Some(event_lc),
                        element_lc: None,
                        subscriber,
                        why: UNBOUND_GTM.to_string(),
                    });
                    continue;
                }
                let setup = gt::is_setup_event(channel, &event_lc).then(|| {
                    gt::SetupScope::Unreadable(format!(
                        "{} is loaded from symbols only",
                        app.id.name
                    ))
                });
                inv.global.push(GlobalTriggerSub {
                    event: event.clone(),
                    event_lc,
                    channel,
                    subscriber,
                    manual,
                    setup,
                    republishes: false,
                    // A symbol file keeps the compiled build only.
                    preproc: Vec::new(),
                    presence: Presence::Yes,
                });
            }
        }
    }
    push_lost_code(&mut inv, ctx);
    counters.emit();
    inv.tables.sort();
    inv.apps.sort();
    inv.unseen_triggers.sort();
    inv.unseen_triggers.dedup();
    inv.session_names_taken.sort();
    inv.session_names_taken.dedup();
    inv
}

/// How a table subscription the index read is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableSubKind {
    /// Bound to a table's platform event: a subscriber.
    Event,
    /// Bound to a table's own business/integration event: not a trigger event.
    NotATriggerEvent,
    /// Read, but bound to no one table event: it may be any table's of that
    /// name or number (`unknown`, never dropped), with why.
    MayMatch(&'static str),
}

/// [`TableSubKind`] of a table subscription.
pub(crate) fn table_sub_kind(s: &Subscription) -> TableSubKind {
    match &s.outcome {
        SubscriptionOutcome::Bound(pid) if s.platform && pid.object.kind == ObjectKind::Table => {
            TableSubKind::Event
        }
        SubscriptionOutcome::Bound(_) => TableSubKind::NotATriggerEvent,
        SubscriptionOutcome::Ambiguous { .. } => TableSubKind::MayMatch("ambiguous"),
        SubscriptionOutcome::Orphaned { .. } => TableSubKind::MayMatch("orphaned"),
        SubscriptionOutcome::ObjectUnresolved => TableSubKind::MayMatch("object unresolved"),
    }
}

/// The may-match entry of a table subscription bound to no one table event:
/// the parts it names (table name or number, event, field).
pub(crate) fn may_match_entry(
    s: &Subscription,
    why: &str,
    subscriber: RoutineLoc,
) -> UnreadableSub {
    UnreadableSub {
        object_type_lc: Some("table".into()),
        publisher_id: s.publisher_id,
        publisher_name_lc: (!s.publisher_name.is_empty())
            .then(|| s.publisher_name.fold_identifier()),
        event_lc: Some(s.event_name_lc.clone()),
        element_lc: s.element.as_deref().map(|e| e.fold_identifier()),
        subscriber,
        why: why.to_string(),
    }
}

/// What a setup subscriber's body decides ([`gt::SetupScope`]), and whether
/// it raises codeunit 49's re-published `OnAfterGetDatabaseTableTriggerSetup`
/// before any exit: the body parsed again from the app's source (a handful
/// of routines per program).
///
/// Every declaration of the subscriber's node is read, in every file of its
/// app (same-signature declarations in opposite `#if` arms, or in copies of
/// the codeunit in several files, collapse to one program node whose kept
/// location is one of them): the arm its app's symbols compile decides; when
/// they decide none and the arms differ, a flag any arm sets is `Runtime`
/// (never one arm's `Never`, a false Off).
#[allow(clippy::too_many_arguments)]
fn setup_scope(
    ctx: &crate::program::resolve::full::ProgramContext,
    surface: &crate::program::resolve::decl_surface::DeclSurface,
    id: &RoutineNodeId,
    decls: &NodeDecls<'_>,
    mask: bool,
    at: &RoutineLoc,
    active: &PreprocActive<'_>,
) -> (gt::SetupScope, bool) {
    let raises_event = "onaftergetdatabasetabletriggersetup";
    // Every declaration of THIS subscriber's node (`decls`: its `#if` arms
    // and the copies of its codeunit in every file of the app, split
    // declarations included), by declaration-node identity: an overload of
    // the same name is another node, never an arm of it. Each arm judged by
    // `NodeDecls::verdicts` (its own file's `#define`s; with several live
    // copies a true guard decides nothing).
    if !decls.decls.is_empty() {
        let arms: Vec<(Option<bool>, gt::SetupScope, bool)> = decls
            .verdicts(at, active)
            .into_iter()
            .enumerate()
            .map(|(i, on)| {
                let file = &decls.decls[i].0.file;
                let d = decls.decl(i);
                // Its own attribute only may be this subscription: its body
                // decides nothing for sure ("may", never "on").
                // ... and never proves the relay raises either.
                if decls.subscribes(i) == Subscribes::May {
                    return (
                        on,
                        gt::SetupScope::Unreadable(
                            "its [EventSubscriber] in this declaration could not be read".into(),
                        ),
                        false,
                    );
                }
                (
                    on,
                    gt::read_setup(file, &decls.decls[i].0.text, d, mask),
                    gt::raises_before_any_exit(file, d, raises_event),
                )
            })
            .collect();
        return combine_setup_arms(&arms);
    }
    let graph = ctx.graph();
    let guid = &graph.apps.resolve(id.object.app).guid;
    let Some((_, path)) = surface.get_with_path(id) else {
        return (
            gt::SetupScope::Unreadable("its declaration is not loaded".into()),
            false,
        );
    };
    // The file, with its app's guid as the parse units spell it.
    let found = ctx
        .snapshot()
        .apps
        .iter()
        .filter(|a| a.id.guid.eq_fold_identifier(guid))
        .filter_map(|a| a.source.as_ref().map(|s| (a, s)))
        .find_map(|(a, s)| {
            s.files
                .iter()
                .find(|f| f.virtual_path == path)
                .map(|f| (a.id.guid.clone(), f.text.to_string()))
        });
    let Some((guid, text)) = found else {
        return (
            gt::SetupScope::Unreadable(format!("its source file {path} is not loaded")),
            false,
        );
    };
    // No parsed unit holds the app (a dependency whose bodies are not
    // kept): its kept file parsed again, the declarations in it.
    let file = al_syntax::parse(&text);
    let nodes = crate::program::split_decls::file_declaration_nodes(
        graph,
        &file,
        id.object.app,
        &crate::program::split_decls::unit_id(&guid, path),
    );
    let mut arms: Vec<(Option<bool>, gt::SetupScope, bool)> = Vec::new();
    let mut copies = 0;
    for (o, ns) in file.objects.iter().zip(&nodes) {
        let before = arms.len();
        for (d, _) in o.routines.iter().zip(ns).filter(|(_, n)| *n == id) {
            arms.push((
                active(d.preproc_context(), at),
                gt::read_setup(&file, &text, d, mask),
                gt::raises_before_any_exit(&file, d, raises_event),
            ));
        }
        if arms.len() > before {
            copies += 1;
        }
    }
    if arms.is_empty() {
        return (
            gt::SetupScope::Unreadable(format!("its body was not found in {path}")),
            false,
        );
    }
    if copies > 1 {
        for arm in &mut arms {
            if arm.0 == Some(true) {
                arm.0 = None;
            }
        }
    }
    combine_setup_arms(&arms)
}

/// The arms that decide (indices): every arm not ruled out, or, when some
/// are compiled for sure, those.
fn deciding_arms(ons: &[Option<bool>]) -> Vec<usize> {
    let live = (0..ons.len()).filter(|&i| ons[i] != Some(false));
    if ons.contains(&Some(true)) {
        live.filter(|&i| ons[i] == Some(true)).collect()
    } else {
        live.collect()
    }
}

/// A subscriber row's location: the declaration that decides it, or, when
/// several do, the kept one marked as one of them (never another body's
/// path and line passed off as the deciding one's).
fn deciding_location(mut at: RoutineLoc, decls: &NodeDecls<'_>, deciding: &[usize]) -> RoutineLoc {
    match deciding {
        [] => at,
        [i] => {
            let (path, line) = decls.location(*i);
            at.path = path;
            at.line = line;
            at
        }
        many => {
            // A representative from the deciding set, never a ruled-out one.
            let (path, line) = decls.location(many[0]);
            at.path = path;
            at.line = line;
            at.routine = format!("{} (one of {} declarations)", at.routine, many.len());
            at
        }
    }
}

/// One setup routine's `#if` arms, each `(compiled under its app's symbols,
/// what its body decides, whether it raises codeunit 49's re-published
/// setup event)`, as one answer: an arm ruled out is dropped; the arms the
/// symbols compile decide, else every arm left; arms that differ make each
/// flag any of them sets `Runtime`, never one arm's `Never` (a false Off).
fn combine_setup_arms(arms: &[(Option<bool>, gt::SetupScope, bool)]) -> (gt::SetupScope, bool) {
    let ons: Vec<Option<bool>> = arms.iter().map(|(on, _, _)| *on).collect();
    let chosen: Vec<&(Option<bool>, gt::SetupScope, bool)> =
        deciding_arms(&ons).into_iter().map(|i| &arms[i]).collect();
    let raises = !chosen.is_empty() && chosen.iter().all(|(_, _, r)| *r);
    let scope = match chosen.as_slice() {
        // Every arm ruled out: it sets nothing in the build compiled.
        [] => gt::SetupScope::Read {
            filter: Vec::new(),
            flags: std::array::from_fn(|_| gt::FlagSet::Never),
        },
        [(_, s, _), rest @ ..] if rest.iter().all(|(_, r, _)| r == s) => s.clone(),
        many => {
            if let Some(why) = many.iter().find_map(|(_, s, _)| match s {
                gt::SetupScope::Unreadable(w) => Some(w.clone()),
                gt::SetupScope::Read { .. } => None,
            }) {
                gt::SetupScope::Unreadable(why)
            } else {
                let never = |i: usize| {
                    many.iter().all(|(_, s, _)| {
                        matches!(s, gt::SetupScope::Read { flags, .. } if flags[i] == gt::FlagSet::Never)
                    })
                };
                gt::SetupScope::Read {
                    filter: Vec::new(),
                    flags: std::array::from_fn(|i| {
                        if never(i) {
                            gt::FlagSet::Never
                        } else {
                            gt::FlagSet::Runtime(
                                "its #if arms set the flag differently (not decided by its app's symbols)"
                                    .to_string(),
                            )
                        }
                    }),
                }
            }
        }
    };
    (scope, raises)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::node::AppRef;

    fn object(kind: ObjectKind, n: i64) -> ObjectNodeId {
        ObjectNodeId {
            app: AppRef(0),
            kind,
            key: ObjKey::Id(n),
        }
    }

    /// A subscription to table `T Doc`'s `OnAfterInsertEvent`, with `outcome`,
    /// stated by assignment (no AL needed to produce it).
    fn subscription(outcome: SubscriptionOutcome, platform: bool) -> Subscription {
        Subscription {
            subscriber: RoutineNodeId {
                object: object(ObjectKind::Codeunit, 50120),
                name_lc: "docafterinsert".into(),
                enclosing_member_lc: None,
                params_count: 2,
                sig_fp: 0,
                request_page: false,
            },
            ordinal: 0,
            publisher_object_type: "table".into(),
            publisher_name: "t doc".into(),
            publisher_id: None,
            event_name_lc: "onafterinsertevent".into(),
            element: None,
            conditions: Vec::new(),
            conditional_any: false,
            outcome,
            platform,
        }
    }

    fn loc() -> RoutineLoc {
        RoutineLoc {
            routine: "Codeunit \"T Subs\"::DocAfterInsert".into(),
            routine_key: String::new(),
            model_id: None,
            app_guid: "a".into(),
            path: "src/Probe.al".into(),
            line: 1,
            workspace: true,
        }
    }

    fn t_doc() -> TableRef {
        TableRef {
            app_guid: "a".into(),
            number: Some(50100),
            name: "T Doc".into(),
        }
    }

    /// Review r1 item 3: a table subscription the index read but bound to no
    /// one table event (ambiguous, orphaned, object unresolved) is kept as a
    /// may-match of the tables it names, so the operation reads `unknown`
    /// with the reason; never dropped. A bound platform event is a
    /// subscriber; a table's own business event is no trigger event.
    ///
    /// DISCRIMINATION (2026-11-25): mapping `ObjectUnresolved` to
    /// `NotATriggerEvent` (dropping it) in `table_sub_kind` fails the first
    /// assert.
    #[test]
    fn an_unbound_table_subscription_is_a_may_match() {
        let unresolved = subscription(SubscriptionOutcome::ObjectUnresolved, false);
        assert_eq!(
            table_sub_kind(&unresolved),
            TableSubKind::MayMatch("object unresolved")
        );
        let orphaned = subscription(
            SubscriptionOutcome::Orphaned {
                publisher_object: object(ObjectKind::Table, 50100),
            },
            false,
        );
        assert_eq!(
            table_sub_kind(&orphaned),
            TableSubKind::MayMatch("orphaned")
        );
        let ambiguous = subscription(
            SubscriptionOutcome::Ambiguous {
                publisher_object: object(ObjectKind::Table, 50100),
                candidate_count: 2,
            },
            false,
        );
        assert_eq!(
            table_sub_kind(&ambiguous),
            TableSubKind::MayMatch("ambiguous")
        );
        let publisher = RoutineNodeId {
            object: object(ObjectKind::Table, 50100),
            name_lc: "onafterinsertevent".into(),
            enclosing_member_lc: None,
            params_count: 2,
            sig_fp: 0,
            request_page: false,
        };
        assert_eq!(
            table_sub_kind(&subscription(
                SubscriptionOutcome::Bound(publisher.clone()),
                true
            )),
            TableSubKind::Event
        );
        assert_eq!(
            table_sub_kind(&subscription(SubscriptionOutcome::Bound(publisher), false)),
            TableSubKind::NotATriggerEvent
        );
        // The entry names T Doc's insert event, and no other table's.
        let entry = may_match_entry(&unresolved, "object unresolved", loc());
        assert!(entry.may_match(&t_doc(), "onafterinsertevent"));
        assert!(!entry.may_match(&t_doc(), "onafterdeleteevent"));
        let other = TableRef {
            name: "T Line".into(),
            number: Some(50101),
            ..t_doc()
        };
        assert!(!entry.may_match(&other, "onafterinsertevent"));
        assert_eq!(entry.why, "object unresolved");
    }

    /// An `#if` context under a known symbol set: a plain symbol decides,
    /// one failed condition makes the arm inactive, and a condition kept
    /// whole (`"(A or B)"`) is not decided. Symbols are case-sensitive.
    ///
    /// DISCRIMINATION (2026-11-25): dropping the `return Some(false)` of a
    /// failed condition fails it (and the CLI's `a_subscriber_under_if_is_conditional`);
    /// deciding a whole-kept condition (`undecided` left false) fails it
    /// (`Some(true)` for `"(A or B)"`).
    #[test]
    fn an_if_context_is_judged_against_the_known_symbols() {
        let syms: std::collections::BTreeSet<String> = ["CLEAN98".to_string()].into();
        let c = |v: &[(&str, bool)]| -> Vec<(String, bool)> {
            v.iter().map(|(s, b)| (s.to_string(), *b)).collect()
        };
        assert_eq!(preproc_holds(&c(&[("CLEAN98", true)]), &syms), Some(true));
        assert_eq!(preproc_holds(&c(&[("CLEAN99", false)]), &syms), Some(true));
        assert_eq!(preproc_holds(&c(&[("CLEAN99", true)]), &syms), Some(false));
        assert_eq!(preproc_holds(&c(&[("clean98", true)]), &syms), Some(false));
        assert_eq!(preproc_holds(&c(&[("(A or B)", true)]), &syms), None);
        assert_eq!(
            preproc_holds(&c(&[("(A or B)", true), ("CLEAN99", true)]), &syms),
            Some(false)
        );
    }

    /// sol r2 item 3c: a setup routine's `#if` arms as one answer (stated by
    /// assignment). The kept arm does nothing; the compiled arm sets insert:
    /// insert is set, never one arm's `Never`. Undecided arms that differ
    /// make insert `Runtime`; a flag no arm sets stays `Never`.
    ///
    /// DISCRIMINATION (2026-11-26): `combine_setup_arms` taking the first
    /// arm left (the kept one's `Never`) fails it at the first assert.
    #[test]
    fn a_setup_is_combined_over_its_if_arms() {
        use gt::FlagSet::{Always, Never};
        let read = |insert: gt::FlagSet| gt::SetupScope::Read {
            filter: Vec::new(),
            flags: [insert, Never, Never, Never],
        };
        let flag = |s: &gt::SetupScope| match s {
            gt::SetupScope::Read { flags, .. } => flags[0].clone(),
            gt::SetupScope::Unreadable(w) => panic!("{w}"),
        };
        // The kept arm (undecided here) does nothing; the compiled one sets it.
        let (s, _) = combine_setup_arms(&[
            (None, read(Never), false),
            (Some(true), read(Always), false),
        ]);
        assert_eq!(flag(&s), Always);
        // The kept arm ruled out, the other compiled.
        let (s, _) = combine_setup_arms(&[
            (Some(false), read(Never), false),
            (Some(true), read(Always), false),
        ]);
        assert_eq!(flag(&s), Always);
        // Neither decided, and they differ: a run-time answer, never Off.
        let (s, _) = combine_setup_arms(&[(None, read(Never), false), (None, read(Always), false)]);
        assert!(matches!(flag(&s), gt::FlagSet::Runtime(_)), "{s:?}");
        match &s {
            gt::SetupScope::Read { flags, .. } => assert_eq!(flags[1], Never),
            gt::SetupScope::Unreadable(w) => panic!("{w}"),
        }
    }
}
