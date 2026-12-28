//! The detector event graph's model: event symbols (one per published event),
//! subscription edges, and how a publisher routine becomes a symbol.
//!
//! Moved out of `program::model::events` in engine-switch S4.2a (spec
//! `docs/superpowers/specs/2026-10-06-engine-switch-design.md`, G7). The program
//! engine fills it ([`program_event_graph`]); L3's own `build_event_graph` was
//! deleted in S9.6.

use super::workspace::{ModelParameter, ModelRoutine};
use crate::program::attributes::{AttributeInfo, bool_arg, find_attribute};
use al_syntax::IdentifierFoldExt;

/// One evidence record. The R2c surface only ever carries `{source}` (+ an optional
/// `note` on synthesized symbols).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Evidence {
    pub source: String,
    pub note: Option<String>,
}

impl Evidence {
    /// Provenance: this edge was derived from STRUCTURAL/SYNTACTIC analysis (the
    /// parsed AST), as opposed to symbol-table resolution or a heuristic. The
    /// serialized `source` string is `"tree-sitter"` — a STABLE provenance LABEL
    /// retained for golden compatibility, NOT a live dependency: since the Phase 5
    /// seal the syntactic evidence comes from the owned `al-syntax` IR, and the
    /// engine no longer links tree-sitter. (Renaming the serialized label would
    /// churn the event/policy goldens for no behavior change; the label's meaning —
    /// "syntactic provenance" — is unchanged.)
    pub(crate) fn tree_sitter() -> Evidence {
        Evidence {
            source: "tree-sitter".to_string(),
            note: None,
        }
    }
    pub(crate) fn with_note(note: &str) -> Evidence {
        Evidence {
            source: "tree-sitter".to_string(),
            note: Some(note.to_string()),
        }
    }
}

/// One EventSymbol (publisher or synthesized). Ids in INTERNAL form.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EventSymbol {
    /// Internal event id (`${publisherObjectId}/event/${eventName_lc}`).
    pub id: String,
    /// Internal ObjectId (conforming) for real/maybe; the sentinel string for unknown.
    pub publisher_object_id: String,
    /// Internal RoutineId of the publisher — None for synthesized symbols.
    pub publisher_routine_id: Option<String>,
    /// StableRoutineId of the publisher (projection convenience) — None when synthesized.
    pub publisher_stable_routine_id: Option<String>,
    pub event_name: String,
    pub event_kind: String,
    pub element_name: Option<String>,
    pub signature_hash: String,
    pub parameters: Vec<ModelParameter>,
    pub isolated: Option<bool>,
    pub provenance: Vec<Evidence>,
    /// The publisher when it is not a model routine (engine-switch S4.2): then
    /// `publisher_routine_id` is `None` although subscriptions to the event are
    /// bound. `None` for a model publisher and for a synthesized symbol.
    pub publisher_ref: Option<PublisherRef>,
}

/// A bound event publisher that is not a routine of the detector model.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PublisherRef {
    /// A dependency routine. `target` is [`super::model_routine_key`]; `body` is
    /// the registry's body state (`None` when the registry has no entry).
    Dependency {
        target: String,
        body: Option<crate::program::registry::BodyState>,
    },
    /// The platform raises the event itself (a table's `OnAfterInsertEvent`, a
    /// page's `OnOpenPageEvent`, …); no routine declares it. `target` names the
    /// program engine's synthetic publisher.
    Platform { target: String },
}

/// One EventEdge. Ids in INTERNAL form.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct EventEdge {
    pub event_id: String,
    pub subscriber_routine_id: String,
    /// StableRoutineId of the subscriber (projection convenience).
    pub subscriber_stable_routine_id: String,
    pub subscriber_app_id: String,
    pub resolution: String,
    pub provenance: Vec<Evidence>,
    /// The subscription may be skipped at dispatch: some merged reading carries
    /// a condition (`Subscription::conditional_any`, #107 Design 2). Not
    /// projected (`PEventEdge` has no such field).
    pub conditional: bool,
    /// The merged readings disagree on a dispatch condition: `conditional` is
    /// set while the intersected `Subscription::conditions` is empty. Read only
    /// by the l4 summaries census (#107). Not projected.
    pub mixed_readings: bool,
}

/// The internal event graph.
#[derive(Debug, Clone, Default)]
pub struct EventGraph {
    pub events: Vec<EventSymbol>,
    pub edges: Vec<EventEdge>,
    /// Code the parser lost, subscribers included (ENG-593).
    pub lost_code: LostCode,
    /// ENG-312 4b: the objects whose run may evaluate an expression outside a routine
    /// (folded kind, folded name; an extension's under the object it extends). al-sem
    /// does not follow those expressions, so such a run is a coverage gap.
    pub expression_runs: std::collections::BTreeSet<(String, String)>,
}

/// ENG-593: the source files whose parse has errors. Recovery drops whole
/// procedures without a trace in the model, so an answer their code may change
/// is `unknown`, never a definite `no`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LostCode {
    /// Sorted by path.
    pub files: Vec<crate::snapshot::parse::RecoveredFile>,
    /// Model ids of the objects declared in those files, and of the extensions of
    /// their pages and reports.
    pub objects: std::collections::BTreeSet<String>,
    /// Folded names of the tables whose record operations may run a trigger
    /// those files lost: the tables in them, and the ones they extend.
    pub tables_lc: std::collections::BTreeSet<String>,
}

impl LostCode {
    /// The lost code may run from any routine of the program.
    #[must_use]
    pub fn anywhere(&self) -> bool {
        self.files.iter().any(|f| f.anywhere)
    }

    /// Whether lost code may call `r`: a `local` routine only from its own object.
    #[must_use]
    pub fn may_call(&self, r: &super::workspace::ModelRoutine) -> bool {
        self.objects.contains(&r.object_id)
            || (r.widest_access() != Some("local") && self.anywhere())
    }

    /// The files to name beside an `unknown`; `None` when nothing was lost.
    #[must_use]
    pub fn named(&self) -> Option<String> {
        crate::snapshot::parse::name_recovered(&self.files)
    }

    /// ENG-1237: `App::src/a.al:12`, one per file, where `#if` cuts the header of an object that is
    /// therefore not read; of the app named `app` only, when given.
    pub(crate) fn cut_headers(&self, app: Option<&str>) -> Vec<String> {
        (self.files.iter())
            .filter(|f| app.is_none_or(|a| f.path.split("::").next() == Some(a)))
            .filter_map(|f| Some(format!("{}:{}", f.path, f.cut_header?)))
            .collect()
    }

    /// What an answer adds to "no such name" (ENG-1237); `None` when nothing was lost.
    pub(crate) fn may_hold_the_name(&self) -> Option<String> {
        self.named().map(|files| {
            format!(
                "the name may be declared in source that could not be read whole (a parse error, or \
                 an object header with `#if`): {files}"
            )
        })
    }

    pub(crate) fn of(ctx: &crate::program::resolve::full::ProgramContext) -> Self {
        let files = ctx.lost_files();
        if files.is_empty() {
            return Self::default();
        }
        // shortcut: an object knows only that its file has errors, so beside a file that
        // lost code the objects of one that did not are in doubt too; keep the file on
        // `ObjectNode` if that shows on real code.
        let graph = ctx.graph();
        let mut out = Self {
            files,
            ..Self::default()
        };
        for o in graph.objects.iter().filter(|o| o.parse_incomplete) {
            out.objects.insert(super::model_object_id(graph, &o.id));
            let fold =
                |name: &crate::program::str_pool::SharedStr| al_syntax::fold_identifier(name);
            match o.id.kind {
                al_syntax::ir::ObjectKind::Table => out.tables_lc.extend([fold(&o.name)]),
                al_syntax::ir::ObjectKind::TableExtension => {
                    out.tables_lc.extend(o.bases().map(fold));
                }
                _ => {}
            }
            // A run of a page or report that lost its triggers still goes into its
            // extensions' triggers, so it looks resolved: those are in doubt too. By name
            // only: another app's page of that name makes the answer more careful.
            let by = match o.id.kind {
                al_syntax::ir::ObjectKind::Page => al_syntax::ir::ObjectKind::PageExtension,
                al_syntax::ir::ObjectKind::Report => al_syntax::ir::ObjectKind::ReportExtension,
                _ => continue,
            };
            let name = al_syntax::fold_identifier(&o.name);
            out.objects.extend(
                graph
                    .objects
                    .iter()
                    .filter(|x| x.id.kind == by)
                    .filter(|x| x.bases().any(|t| fold(t) == name))
                    .map(|x| super::model_object_id(graph, &x.id)),
            );
        }
        out
    }
}

/// Determine the event kind from a publisher routine's structured attributes.
fn publisher_event_kind(attrs: &[AttributeInfo]) -> &'static str {
    if find_attribute(attrs, "IntegrationEvent").is_some() {
        "integration"
    } else if find_attribute(attrs, "BusinessEvent").is_some() {
        "business"
    } else if find_attribute(attrs, "InternalEvent").is_some() {
        "internal"
    } else {
        "unknown"
    }
}

/// Parse the `Isolated` boolean. `[IntegrationEvent(.,.,Isolated)]` (index 2) /
/// `[BusinessEvent(.,Isolated)]` / `[InternalEvent(.,Isolated)]` (index 1). EVERY
/// reading of each kind is read (several per-build readings, #104): isolated in
/// any build is an isolation barrier. Returns Some(true) when any reading is
/// `true` or carries the arg as a non-literal (conservative, Rule 5: prefer
/// exclusion over a false weave); None when every reading is absent /
/// explicit-false. (`InternalEvent` was not read while internal events were no
/// publishers, G10.) ABI ingestion reads a symbol-only publisher with it too
/// (`RoutineNode::publisher_isolated`).
pub(crate) fn parse_isolated(attrs: &[AttributeInfo]) -> Option<bool> {
    let isolated = attrs.iter().any(|a| {
        let index = match a.name.fold_identifier().as_str() {
            "integrationevent" => 2,
            "businessevent" | "internalevent" => 1,
            _ => return false,
        };
        // explicit false → not isolated; true → isolated; present non-literal →
        // conservative isolated; absent → not isolated.
        bool_arg(a, index).unwrap_or(a.args.get(index).is_some())
    });
    isolated.then_some(true)
}

/// `encodeEventId(publisherObjectId, eventName)` — folds the eventName with the
/// identifier fold, as the subscriber side reads the attribute's event name
/// (ENG-131: `to_lowercase` here split a publisher `OnΒΣ` or `OnCalcµg` from its
/// subscribers). Byte-identical for ASCII names.
pub fn encode_event_id(publisher_object_id: &str, event_name: &str) -> String {
    format!(
        "{publisher_object_id}/event/{}",
        al_syntax::fold_identifier(event_name)
    )
}

/// The event name (folded) of a PAGE's event id (`<app>/Page/<n>/event/<name>`), else `None`.
/// ENG-837: on a platform-event edge it tells a page run, which raises every one of its events,
/// from a builtin call, whose events are alternatives.
#[must_use]
pub fn page_event_name(event_id: &str) -> Option<&str> {
    let (publisher, name) = event_id.rsplit_once("/event/")?;
    (publisher.rsplit('/').nth(1) == Some("Page")).then_some(name)
}

/// ENG-837: each page extension's object id -> the id of the page it extends, for
/// [`PageRunStep::of_trigger`]. The model keeps the page's name only, so an extension is left out
/// when no page, or more than one, has that name, or when its rows (a header `#if` splits)
/// extend different pages.
#[must_use]
pub fn extended_pages(
    objects: &[crate::program::model::workspace::ModelObject],
) -> std::collections::HashMap<&str, &str> {
    let mut pages: std::collections::HashMap<String, Option<&str>> = Default::default();
    for o in objects.iter().filter(|o| o.object_type == "Page") {
        pages
            .entry(o.name.fold_identifier())
            .and_modify(|id| {
                // An `#if`-split page has a row per arm, all with one id.
                if *id != Some(o.id.as_str()) {
                    *id = None;
                }
            })
            .or_insert(Some(&o.id));
    }
    let mut extended: std::collections::HashMap<&str, Option<&str>> = Default::default();
    for o in objects.iter().filter(|o| o.object_type == "PageExtension") {
        let base = o.extends_target_name.as_deref();
        let page = base.and_then(|b| pages.get(&b.fold_identifier()).copied().flatten());
        extended
            .entry(o.id.as_str())
            .and_modify(|p| {
                if *p != page {
                    *p = None;
                }
            })
            .or_insert(page);
    }
    (extended.into_iter())
        .filter_map(|(extension, page)| Some((extension, page?)))
        .collect()
}

/// ENG-837: one thing a page run runs: a trigger, or the subscribers of a page event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRunStep<'a> {
    /// The object id of the page; of the page extension, where the page it extends is not known.
    object: &'a str,
    /// 0 `OnInit`, 1 `OnOpenPage`, 3 `OnClosePage`, 2 whatever runs between, in any order.
    rank: u8,
    event: bool,
}

impl<'a> PageRunStep<'a> {
    fn new(object: &'a str, trigger_lc: &str, event: bool) -> Self {
        let rank = match trigger_lc {
            "oninit" => 0,
            "onopenpage" => 1,
            "onclosepage" => 3,
            _ => 2,
        };
        Self {
            object,
            rank,
            event,
        }
    }

    /// The step of a page's event id; `None` for any other event.
    #[must_use]
    pub fn of_event(event_id: &'a str) -> Option<Self> {
        let name = page_event_name(event_id)?;
        let (object, _) = event_id.rsplit_once("/event/")?;
        Some(Self::new(
            object,
            name.strip_suffix("event").unwrap_or(name),
            true,
        ))
    }

    /// The step of trigger `name` of the page (or page extension) `object`; `extended`:
    /// [`extended_pages`].
    #[must_use]
    pub fn of_trigger(
        object: &'a str,
        name: &str,
        extended: &std::collections::HashMap<&'a str, &'a str>,
    ) -> Self {
        let page = extended.get(object).copied().unwrap_or(object);
        Self::new(page, &name.fold_identifier(), false)
    }

    /// Whether this is an event the page raises again when its trigger runs again
    /// (`OnAfterGetRecordEvent` once per record, ...): every one but the open and the close.
    #[must_use]
    pub fn is_repeated_event(&self) -> bool {
        self.event && self.rank == 2
    }

    /// Whether this step may run before `other` in one run of the page. On one page an event
    /// follows its trigger, the page extensions' included (measured on the BC 28.4 Linux
    /// sidecar, not confirmed on Windows: ENG-868), and the ranks are the order. Between two
    /// pages (a host and its part) only this is used: a close comes after everything that is no
    /// close.
    ///
    /// A write of the open is taken as maybe pending at the close, for `Page.Run` as for
    /// `RunModal`. Measured on the sidecar with a test handler that closes the page, not yet in a
    /// real client, where `Page.Run` may return, and its caller commit, before the close
    /// (ENG-867). Every reader has it as a "may": `pending_order_unknown_tables`,
    /// `escapes-if-write-pending`.
    #[must_use]
    pub fn may_precede(&self, other: &Self) -> bool {
        if self.object != other.object {
            return self.rank != 3 || other.rank == 3;
        }
        match self.rank.cmp(&other.rank) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Greater => false,
            std::cmp::Ordering::Equal => self.rank == 2 || !self.event || other.event,
        }
    }
}

/// `EventEdge::resolution` of an `[EventSubscriber]` the engine could not read.
pub const UNREADABLE_RESOLUTION: &str = "unreadable";

/// What an unreadable `[EventSubscriber]` may be for: the parts the engine
/// could read; `None` means that part is unknown and matches anything. Read
/// from an `unreadable` edge's event id (`program_event_graph`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadableGap<'a> {
    pub object_type_lc: Option<&'a str>,
    pub publisher_id: Option<i64>,
    pub publisher_name_lc: Option<&'a str>,
    pub event_lc: Option<&'a str>,
    /// The field, when the attribute named one the engine could read.
    pub element_lc: Option<&'a str>,
}

/// A table a record operation runs on, as an unreadable subscription's
/// publisher is matched against it (`None` where the table is not known).
#[derive(Debug, Clone, Copy)]
pub struct OpTable<'a> {
    pub name: &'a str,
    pub number: i64,
}

impl UnreadableGap<'_> {
    /// Whether the subscription may be to an event of this publisher. A
    /// publisher of an extension object is checked by kind alone: the event is
    /// published on the extended object (`index::PublisherExtensions`), whose
    /// name the attribute would give.
    #[must_use]
    pub fn may_match(&self, object_type: &str, name: &str, number: i64, event: &str) -> bool {
        use al_syntax::IdentifierFoldExt;
        let object_type = object_type.fold_identifier();
        let extension = object_type.ends_with("extension");
        let publisher_known = self.publisher_id.is_some() || self.publisher_name_lc.is_some();
        self.object_type_lc
            .is_none_or(|t| t == object_type || (extension && object_type.starts_with(t)))
            && (!publisher_known
                || extension
                || self.publisher_id == Some(number)
                || self.publisher_name_lc.is_some_and(|n| same_name(n, name)))
            && self
                .event_lc
                .is_none_or(|e| e.fold_identifier() == event.fold_identifier())
    }

    /// Whether the subscription may be to the table event record operation
    /// `op` raises on `table` (`None`: table not known), with `field` the
    /// operation's own field when it is a `Validate` of one.
    #[must_use]
    pub fn may_match_table_op(
        &self,
        op: &str,
        table: Option<OpTable<'_>>,
        field: Option<&str>,
    ) -> bool {
        use al_syntax::IdentifierFoldExt;
        let stem = match op.fold_identifier().as_str() {
            "insert" => "insert",
            "modify" | "modifyall" => "modify",
            "delete" | "deleteall" => "delete",
            "rename" => "rename",
            "validate" => "validate",
            _ => return false,
        };
        self.object_type_lc
            .is_none_or(|t| t == "table" || t == "tableextension")
            && self.event_lc.is_none_or(|e| {
                e == format!("onbefore{stem}event") || e == format!("onafter{stem}event")
            })
            && match (table, self.publisher_id, self.publisher_name_lc) {
                (Some(t), Some(n), _) => n == t.number,
                (Some(t), None, Some(want)) => same_name(want, t.name),
                _ => true,
            }
            && match (stem, self.element_lc, field) {
                // ENG-604: the element is already the field's real name; the op's
                // field is source text, read once: its outer quote pair off (not
                // `trim_matches`, which ate the closing `"` of a `""`), then `""` as `"`.
                // Not `same_name`, which would read a real `""` in the element again.
                ("validate", Some(want), Some(f)) => {
                    want.fold_identifier()
                        == crate::program::body::scope::unescape_al_identifier(
                            crate::program::body::node_util::strip_quotes(f.trim()),
                        )
                        .fold_identifier()
                }
                _ => true,
            }
    }
}

/// Whether two names may be one object or field. Either side may still hold a quoted
/// name's `""` for one `"` (ENG-592), so both are read as one.
fn same_name(a: &str, b: &str) -> bool {
    let logical =
        |s: &str| crate::program::body::scope::unescape_al_identifier(s).fold_identifier();
    logical(a) == logical(b)
}

/// The gap an `unreadable` edge states; `None` for any other edge.
#[must_use]
pub fn unreadable_gap(edge: &EventEdge) -> Option<UnreadableGap<'_>> {
    if edge.resolution != UNREADABLE_RESOLUTION {
        return None;
    }
    let rest = edge.event_id.strip_prefix("unknown/unreadable/")?;
    let (parts, event) = rest.rsplit_once("/event/")?;
    let (object_type, parts) = parts.split_once(':')?;
    let (number, parts) = parts.split_once(':')?;
    let (name, element) = parts.rsplit_once('\u{1f}')?;
    fn part(s: &str) -> Option<&str> {
        (!s.is_empty()).then_some(s)
    }
    Some(UnreadableGap {
        object_type_lc: part(object_type),
        publisher_id: number.parse().ok(),
        publisher_name_lc: part(name),
        event_lc: part(event),
        element_lc: part(element),
    })
}

/// Build the EventSymbol for a real publisher routine.
pub fn build_event_symbol(routine: &ModelRoutine) -> EventSymbol {
    let isolated = parse_isolated(&routine.attributes_parsed);
    EventSymbol {
        id: encode_event_id(&routine.object_id, &routine.name),
        publisher_object_id: routine.object_id.clone(),
        publisher_routine_id: Some(routine.id.clone()),
        publisher_stable_routine_id: Some(routine.stable_routine_id.clone()),
        event_name: routine.name.clone(),
        event_kind: publisher_event_kind(&routine.attributes_parsed).to_string(),
        element_name: None,
        signature_hash: routine.normalized_signature_hash.clone(),
        parameters: routine.parameters.clone(),
        isolated: if isolated == Some(true) {
            Some(true)
        } else {
            None
        },
        provenance: vec![Evidence::tree_sitter()],
        publisher_ref: None,
    }
}

// ---------------------------------------------------------------------------
// The detector event graph from the program engine (engine-switch S4.2, G7).
// ---------------------------------------------------------------------------

/// How [`program_event_graph`] built its graph. `unmapped_subscribers` and
/// `bound_model_missing` lose or degrade a subscription and are expected to be 0.
/// `model_subscribers` and `unmapped_subscribers` count model ROWS; every other
/// counter counts each subscriber routine id once (#103: the rows of an `#if`
/// duplicate share one id). `unmapped_subscribers` counts only the rows of an
/// id that NO row maps: when one row of an `#if` duplicate maps, its edges
/// cover the others, so nothing is lost.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventCensus {
    /// Model routines of kind `event-subscriber`.
    pub model_subscribers: usize,
    /// Model subscribers with no physical row, so no program node: their
    /// subscriptions are not in the graph.
    pub unmapped_subscribers: usize,
    /// Model subscribers whose program node has no parsed subscription (an
    /// attribute neither engine can read).
    pub subscribers_without_subscription: usize,
    pub bound_model: usize,
    pub bound_dependency: usize,
    pub bound_platform: usize,
    /// Bound to a workspace publisher that has no model publisher symbol; the edge
    /// degrades to `maybe`.
    pub bound_model_missing: usize,
    pub ambiguous: usize,
    pub orphaned: usize,
    pub object_unresolved: usize,
}

impl EventCensus {
    /// One `name\tcount` row per counter.
    pub fn lines(&self) -> Vec<String> {
        [
            ("model_subscribers", self.model_subscribers),
            ("unmapped_subscribers", self.unmapped_subscribers),
            (
                "subscribers_without_subscription",
                self.subscribers_without_subscription,
            ),
            ("bound_model", self.bound_model),
            ("bound_dependency", self.bound_dependency),
            ("bound_platform", self.bound_platform),
            ("bound_model_missing", self.bound_model_missing),
            ("ambiguous", self.ambiguous),
            ("orphaned", self.orphaned),
            ("object_unresolved", self.object_unresolved),
        ]
        .iter()
        .map(|(k, v)| format!("{k}\t{v}"))
        .collect()
    }
}

/// The detector event graph built from the program engine, and how.
#[derive(Debug, Clone, Default)]
pub struct ProgramEvents {
    pub graph: EventGraph,
    pub census: EventCensus,
    /// What runs on each table's record operations, from the whole program
    /// (ENG-167; [`super::table_events`]). `None`: not built, because no
    /// demand declared `ViewNeeds::table_events`. Read it through
    /// [`ProgramEvents::tables`], which says so loudly.
    pub table_events: Option<super::table_events::TableEventInventory>,
}

impl ProgramEvents {
    /// The per-table event inventory.
    ///
    /// # Panics
    /// When the model was built without it: "not built" must never read as
    /// "no subscriber, every global trigger off".
    #[must_use]
    pub fn tables(&self) -> &super::table_events::TableEventInventory {
        self.table_events.as_ref().expect(
            "table-event inventory not built: declare ViewNeeds::table_events \
             (AssemblyNeeds::table_events)",
        )
    }
}

/// Collect the set of internal EventIds whose publisher routine carries an
/// `Isolated` event attribute (`EventSymbol.isolated === true`). Used by the
/// R4-F ordering engine (Rule 5 §0.5) to promote isolated event-dispatch links
/// to barriers. EventId form matches the witness hop's `event_id`
/// (`${publisherObjectId}/event/${eventName_lc}`).
pub fn isolated_event_ids(routines: &[ModelRoutine]) -> std::collections::HashSet<String> {
    let mut ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for routine in routines {
        if !routine.declares_event() {
            continue;
        }
        let symbol = build_event_symbol(routine);
        if symbol.isolated == Some(true) {
            ids.insert(symbol.id);
        }
    }
    ids
}

/// Engine limits B2: the ids of the events [`isolated_event_ids`] holds that
/// are isolated in SOME builds only. Their isolating attribute is
/// conditional (`#if X [IntegrationEvent(false, false, true)] #else
/// [IntegrationEvent(false, false, false)] #endif`, an `#if` in its
/// arguments, or one publisher row of an `#if`-split routine), so a build
/// that does not isolate the event runs its subscribers in the raising
/// transaction. A reader that would call the dispatch a trap, or word it as
/// one, must not for these. A publisher known only from symbols is one
/// compiled build and is never here.
pub fn isolated_in_some_builds_only(
    routines: &[ModelRoutine],
) -> std::collections::HashSet<String> {
    // Per event id: (isolated in some build, isolated in every build).
    let mut by_id: std::collections::HashMap<String, (bool, bool)> =
        std::collections::HashMap::new();
    for routine in routines.iter().filter(|r| r.declares_event()) {
        let symbol = build_event_symbol(routine);
        let any = symbol.isolated == Some(true);
        let definite: Vec<AttributeInfo> = routine
            .attributes_parsed
            .iter()
            .filter(|a| !a.conditional)
            .cloned()
            .collect();
        let every = parse_isolated(&definite) == Some(true);
        let e = by_id.entry(symbol.id).or_insert((false, true));
        e.0 |= any;
        e.1 &= every;
    }
    by_id
        .into_iter()
        .filter(|(_, (any, every))| *any && !*every)
        .map(|(id, _)| id)
        .collect()
}

/// The guids of the apps whose routines `ws` holds, lowercased.
fn model_guids(ws: &super::workspace::ModelEntities) -> std::collections::HashSet<String> {
    ws.routines
        .iter()
        .map(|r| r.app_guid.to_ascii_lowercase())
        .collect()
}

/// Build the detector event graph from the program engine's subscription
/// inventory (`SubscriberIndex::subscriptions`) for the model `ws`.
///
/// - Symbols for the model's publisher routines come first, exactly as L3's
///   `build_event_graph` made them.
/// - Edges: for each model subscriber routine id (model order; the first row of
///   that id that maps to a program node), one edge per subscription of its
///   program node (attribute order). Bound -> `resolved`;
///   ambiguous overload -> `ambiguous`; publisher object found but no publisher
///   routine -> `maybe`; publisher object not found -> `unknown`. Only `resolved`
///   is a proven subscriber; every consumer tests `!= "resolved"`.
/// - A platform event with an element filter (a field's `OnAfterValidateEvent`,
///   an action's `OnAfterActionEvent`) is one event per element: its id gains
///   `/{element}` and the symbol carries `element_name`.
/// - A publisher that is not a model routine (a dependency routine, or the
///   platform's own table/page event) gets one symbol with
///   `publisher_routine_id: None` and a [`PublisherRef`]. Consumers that key on the
///   publisher routine (combined graph, cones, fan-out, d43, d45) therefore do not
///   change; `subscribers_by_event` gains the workspace subscribers of such events.
///
/// Each subscriber row's program node is its true node (`row_nodes.node_of`,
/// #160 step 11b §4.2); a row with no node has no edges.
///
/// `read`: the per-table inventory, when it was built already (from `ctx`, before its
/// dependency trees were freed).
#[must_use]
pub fn program_event_graph(
    ctx: &crate::program::resolve::full::ProgramContext,
    ws: &super::workspace::ModelEntities,
    row_nodes: &super::workspace::RowNodes,
    table_events: bool,
    read: Option<super::table_events::TableEventInventory>,
) -> ProgramEvents {
    use crate::engine::ids::sha256_hex;
    use crate::program::node::RoutineNodeId;
    use crate::program::registry::TargetParams;
    use crate::program::resolve::event::PublisherKind;
    use crate::program::resolve::index::{SubscriberIndex, Subscription, SubscriptionOutcome};
    use std::collections::{HashMap, HashSet};

    let graph = ctx.graph();
    let primary = ctx.primary_app_ref;
    let registry = ctx.registry();
    let index = SubscriberIndex::build(graph);
    // FxHash (TLS-66): keyed by routine id over the whole graph.
    let mut subs_by_node: crate::fxhash::FxHashMap<&RoutineNodeId, Vec<&Subscription>> =
        crate::fxhash::FxHashMap::default();
    for s in index.subscriptions() {
        subs_by_node.entry(&s.subscriber).or_default().push(s);
    }
    // A cross-app model (engine-switch S7.3) also holds dependency routines.
    let model_guids = model_guids(ws);
    let in_model = |app: crate::program::node::AppRef| {
        model_guids.contains(&graph.apps.resolve(app).guid.to_ascii_lowercase())
    };
    // Sized up front (TLS-66): at most one entry per graph routine.
    let mut routine_by_id = crate::fxhash::FxHashMap::with_capacity_and_hasher(
        graph.routines.len(),
        Default::default(),
    );
    for r in &graph.routines {
        routine_by_id.entry(&r.id).or_insert(r);
    }

    let mut c = EventCensus::default();
    let mut events: Vec<EventSymbol> = Vec::new();
    let mut event_ix: HashMap<String, usize> = HashMap::new();
    let mut real: HashSet<String> = HashSet::new();
    // One symbol per publisher row; a collided publisher's symbols are the
    // full-value union of its rows', at its first row's place (#160 step 11b
    // §4.6, R4b: equal arms make one symbol; `event_ix` names the last).
    let rows = super::projection::RowsOfId::build(&ws.routines);
    let is_publisher = |r: &&ModelRoutine| r.declares_event();
    let mut merged: HashSet<&str> = HashSet::new();
    for r in ws.routines.iter().filter(is_publisher) {
        let syms = if rows.is_collided(&r.id) {
            if !merged.insert(r.id.as_str()) {
                continue;
            }
            let per_row = rows
                .rows(&r.id)
                .iter()
                .map(|ix| &ws.routines[ix.get()])
                .filter(is_publisher)
                .map(|q| vec![build_event_symbol(q)])
                .collect();
            super::projection::union_by_value(per_row, |s| s.id.clone())
        } else {
            vec![build_event_symbol(r)]
        };
        for s in syms {
            real.insert(s.id.clone());
            event_ix.insert(s.id.clone(), events.len());
            events.push(s);
        }
    }
    drop(rows);
    // A symbol for an event no bound publisher stands behind (L3's synthesized
    // `maybe`/`unknown` symbols).
    fn synth(
        events: &mut Vec<EventSymbol>,
        event_ix: &mut HashMap<String, usize>,
        id: &str,
        publisher_object_id: String,
        s: &Subscription,
        note: &str,
    ) {
        if event_ix.contains_key(id) {
            return;
        }
        event_ix.insert(id.to_string(), events.len());
        events.push(EventSymbol {
            id: id.to_string(),
            publisher_object_id,
            publisher_routine_id: None,
            publisher_stable_routine_id: None,
            event_name: s.event_name_lc.clone(),
            event_kind: "unknown".to_string(),
            element_name: s.element.clone(),
            signature_hash: sha256_hex(id),
            parameters: Vec::new(),
            isolated: None,
            provenance: vec![Evidence::with_note(note)],
            publisher_ref: None,
        });
    }

    let mut edges: Vec<EventEdge> = Vec::new();
    // A routine declared in several `#if` arms is several model rows with ONE
    // id (issue #103). The id emits the full-value union of the subscriptions
    // of its rows' DISTINCT nodes (R4, #160 step 11b §4.6): each (id, node)
    // emits once, and an id with two or more nodes has its edges sorted by full
    // value and equal ones collapsed (`union_multi_node_edges`), at the place
    // of its first edge, so they do not depend on row order. When the rows
    // share one node (every CDO and corpus group) that is the first mapped
    // row's edges, as before. A row without a node (`node_of` is `None`: a
    // dependency row of an app the graph does not know, the fail-closed guard
    // below) hides nothing. `model_subscribers` and `unmapped_subscribers` stay
    // per row (the latter only for ids no row maps); every later counter is per
    // (id, node), counted before the union.
    let mut processed: HashSet<&str> = HashSet::new();
    let mut processed_nodes: HashSet<(&str, &RoutineNodeId)> = HashSet::new();
    let mut multi_node: HashSet<&str> = HashSet::new();
    // Unmapped rows, by id: counted after the loop, and only for an id no row
    // mapped. An unmapped row of an id another row mapped loses nothing.
    let mut unmapped: Vec<&str> = Vec::new();
    for (ri, r) in ws.routines.iter().enumerate() {
        if r.kind != "event-subscriber" {
            continue;
        }
        c.model_subscribers += 1;
        // `None` (a dependency row of an app the graph does not know) is the
        // fail-closed guard (11b D7).
        let Some(node) = row_nodes.node_of.get(ri).and_then(Option::as_ref) else {
            unmapped.push(r.id.as_str());
            continue;
        };
        let first_mapped_row = processed.insert(r.id.as_str());
        if !processed_nodes.insert((r.id.as_str(), node)) {
            continue;
        }
        if !first_mapped_row {
            multi_node.insert(r.id.as_str());
        }
        let subs = subs_by_node.get(node).map(Vec::as_slice).unwrap_or(&[]);
        if subs.is_empty() {
            c.subscribers_without_subscription += 1;
        }
        for s in subs {
            let (event_id, resolution) = match &s.outcome {
                SubscriptionOutcome::Bound(pid) => {
                    let node = routine_by_id.get(pid);
                    // Decided once, by the index, from the chosen publisher.
                    let platform = s.platform;
                    let object_id = super::model_object_id(graph, &pid.object);
                    let mut id = encode_event_id(&object_id, &s.event_name_lc);
                    // A platform field or action event fires per element:
                    // `OnAfterValidateEvent` for 'No.' never fires when 'Name'
                    // is validated. Each element is its own event, so two
                    // subscribers of different fields are not co-subscribers
                    // (d44 would otherwise pair them).
                    let element = if platform { s.element.clone() } else { None };
                    if let Some(e) = &element {
                        id = format!("{id}/{e}");
                    }
                    if (pid.object.app == primary || in_model(pid.object.app)) && !platform {
                        if real.contains(&id) {
                            c.bound_model += 1;
                            (id, "resolved")
                        } else {
                            c.bound_model_missing += 1;
                            synth(
                                &mut events,
                                &mut event_ix,
                                &id,
                                object_id,
                                s,
                                "publisher not indexed",
                            );
                            (id, "maybe")
                        }
                    } else {
                        if platform {
                            c.bound_platform += 1;
                        } else {
                            c.bound_dependency += 1;
                        }
                        if !event_ix.contains_key(&id) {
                            let target = super::model_routine_key(graph, pid);
                            let dep = registry.target(pid);
                            let parameters = match dep.as_ref().map(|t| &t.params) {
                                Some(TargetParams::Known(ps)) => ps
                                    .iter()
                                    .enumerate()
                                    .map(|(i, p)| {
                                        let ty = p.ty.clone().unwrap_or_default();
                                        ModelParameter {
                                            index: i as u32,
                                            name: p.name.clone(),
                                            is_var: p.by_ref,
                                            is_record: crate::program::body::ir_walk::is_record_type_str(&ty),
                                            table_name: crate::program::body::ir_walk::parse_record_table_name(&ty),
                                            type_text: ty,
                                            // The registry does not keep the keyword; no reader asks an event row.
                                            declared_temporary: false,
                                            copied: Default::default(),
                                        }
                                    })
                                    .collect(),
                                _ => Vec::new(),
                            };
                            let (publisher_ref, note) = if platform {
                                (PublisherRef::Platform { target }, "platform event")
                            } else {
                                (
                                    PublisherRef::Dependency {
                                        target,
                                        body: dep.as_ref().map(|t| t.body),
                                    },
                                    "dependency publisher",
                                )
                            };
                            // `event_kind` (and `event_name`) stay first-wins from
                            // `routine_by_id` on purpose: they can differ from
                            // `s.platform` only if two physical routines share one
                            // id, which the index's single platform decision (#104)
                            // already treats as not occurring.
                            let event_kind = match node.and_then(|n| n.publisher_kind) {
                                Some(PublisherKind::Integration) => "integration",
                                Some(PublisherKind::Business) => "business",
                                Some(PublisherKind::Internal) => "internal",
                                Some(PublisherKind::Platform) => "trigger",
                                None => "unknown",
                            };
                            event_ix.insert(id.clone(), events.len());
                            events.push(EventSymbol {
                                id: id.clone(),
                                publisher_object_id: object_id,
                                publisher_routine_id: None,
                                publisher_stable_routine_id: None,
                                event_name: node
                                    .map(|n| n.name.to_string())
                                    .unwrap_or_else(|| s.event_name_lc.clone()),
                                event_kind: event_kind.to_string(),
                                element_name: element,
                                signature_hash: sha256_hex(&id),
                                parameters,
                                // The dependency publisher's own `Isolated`
                                // argument (source or symbols), read at
                                // node extraction.
                                isolated: node
                                    .is_some_and(|n| n.publisher_isolated)
                                    .then_some(true),
                                provenance: vec![Evidence {
                                    source: "program".to_string(),
                                    note: Some(note.to_string()),
                                }],
                                publisher_ref: Some(publisher_ref),
                            });
                        }
                        (id, "resolved")
                    }
                }
                SubscriptionOutcome::Ambiguous {
                    publisher_object, ..
                } => {
                    c.ambiguous += 1;
                    let object_id = super::model_object_id(graph, publisher_object);
                    let id = encode_event_id(&object_id, &s.event_name_lc);
                    synth(
                        &mut events,
                        &mut event_ix,
                        &id,
                        object_id,
                        s,
                        "publisher overload ambiguous",
                    );
                    (id, "ambiguous")
                }
                SubscriptionOutcome::Orphaned { publisher_object } => {
                    c.orphaned += 1;
                    let object_id = super::model_object_id(graph, publisher_object);
                    let id = encode_event_id(&object_id, &s.event_name_lc);
                    synth(
                        &mut events,
                        &mut event_ix,
                        &id,
                        object_id,
                        s,
                        "publisher not indexed",
                    );
                    (id, "maybe")
                }
                SubscriptionOutcome::ObjectUnresolved => {
                    c.object_unresolved += 1;
                    // L3's sentinel shape: `unknown/{type}/0:{name}`; the
                    // number stands in for the name when the attribute uses one.
                    let reference = match s.publisher_id {
                        Some(n) => n.to_string(),
                        None => s.publisher_name.clone(),
                    };
                    let sentinel = format!("unknown/{}/0:{reference}", s.publisher_object_type);
                    let id = encode_event_id(&sentinel, &s.event_name_lc);
                    synth(
                        &mut events,
                        &mut event_ix,
                        &id,
                        sentinel,
                        s,
                        "target object not in indexed source",
                    );
                    (id, "unknown")
                }
            };
            let edge = EventEdge {
                event_id,
                subscriber_routine_id: r.id.clone(),
                subscriber_stable_routine_id: r.stable_routine_id.clone(),
                subscriber_app_id: r.app_guid.clone(),
                resolution: resolution.to_string(),
                provenance: vec![Evidence::tree_sitter()],
                conditional: s.conditional_any,
                mixed_readings: s.conditional_any && s.conditions.is_empty(),
            };
            edges.push(edge);
        }
    }
    // Engine limits B2: every `[EventSubscriber]` the engine could not read, of
    // any app (a subscriber with no model row still may run): one edge per
    // attribute, `unreadable`, naming the event it may be for by the parts it
    // could read (`unreadable_gap`). `combined_graph` turns it into a coverage
    // gap at each publisher it may match.
    for r in graph.routines.iter() {
        for s in r.event_subscribers.iter().filter(|s| s.is_unreadable()) {
            let row = row_nodes
                .j2_row
                .get(&r.id)
                .map(|&ri| &ws.routines[ri as usize]);
            edges.push(EventEdge {
                event_id: format!(
                    "unknown/unreadable/{}:{}:{}\u{1f}{}/event/{}",
                    s.publisher_object_type,
                    s.publisher_id.map(|n| n.to_string()).unwrap_or_default(),
                    s.publisher_name,
                    s.element
                        .as_deref()
                        .filter(|e| *e != crate::program::resolve::event::UNREADABLE_ELEMENT)
                        .unwrap_or_default(),
                    s.event_name
                ),
                subscriber_routine_id: row.map_or_else(
                    || {
                        format!(
                            "{}/{}",
                            super::model_object_id(graph, &r.id.object),
                            r.id.name_lc
                        )
                    },
                    |row| row.id.clone(),
                ),
                subscriber_stable_routine_id: row
                    .map(|row| row.stable_routine_id.clone())
                    .unwrap_or_default(),
                subscriber_app_id: graph.apps.resolve(r.id.object.app).guid.clone(),
                resolution: UNREADABLE_RESOLUTION.to_string(),
                provenance: vec![Evidence::tree_sitter()],
                conditional: false,
                mixed_readings: false,
            });
        }
    }
    c.unmapped_subscribers = unmapped
        .iter()
        .filter(|id| !processed.contains(*id))
        .count();
    let edges = if multi_node.is_empty() {
        edges
    } else {
        union_multi_node_edges(edges, &multi_node)
    };
    // ENG-167: the per-table inventory, only when a demand declared it (each
    // program routine's model row id, where the model has one).
    let table_events = table_events.then(|| {
        let _s = crate::engine::perf_trace::span("b3", "b3.table_events");
        let model_ids: HashMap<&RoutineNodeId, &str> = ws
            .routines
            .iter()
            .enumerate()
            .filter_map(|(ri, r)| {
                let node = row_nodes.node_of.get(ri).and_then(Option::as_ref)?;
                Some((node, r.id.as_str()))
            })
            .collect();
        let mut inv = read.unwrap_or_else(|| super::table_events::build(ctx, &index));
        inv.set_model_ids(graph, &model_ids);
        inv
    });
    ProgramEvents {
        graph: EventGraph {
            events,
            edges,
            lost_code: LostCode::of(ctx),
            expression_runs: Default::default(),
        },
        census: c,
        table_events,
    }
}

/// R4's union for the subscriber ids of `multi` (two or more distinct nodes):
/// each such id's edges, wherever its rows emitted them, are sorted by full
/// value, equal ones collapse, and the run takes the place of the id's first
/// edge. Every other edge keeps its place.
fn union_multi_node_edges(
    edges: Vec<EventEdge>,
    multi: &std::collections::HashSet<&str>,
) -> Vec<EventEdge> {
    let mut groups: std::collections::HashMap<String, Vec<Vec<EventEdge>>> =
        std::collections::HashMap::new();
    // `Err(id)` marks where the id's run goes.
    let mut slots: Vec<Result<EventEdge, String>> = Vec::with_capacity(edges.len());
    for e in edges {
        if multi.contains(e.subscriber_routine_id.as_str()) {
            let group = groups.entry(e.subscriber_routine_id.clone()).or_default();
            if group.is_empty() {
                slots.push(Err(e.subscriber_routine_id.clone()));
            }
            group.push(vec![e]);
        } else {
            slots.push(Ok(e));
        }
    }
    slots
        .into_iter()
        .flat_map(|slot| match slot {
            Ok(e) => vec![e],
            Err(id) => {
                super::projection::union_by_value(groups.remove(&id).expect("the id's run"), |_| ())
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Stable projection — the golden / vector comparison surface (`tests/r2c-goldens`).
// Mirrors scripts/r2c-l3eg-projection.ts EXACTLY. Moved from
// `program::model::events` in engine-switch S9.5e: the r2c goldens now project
// the program engine's event graph (`program_event_graph`).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PEvidence {
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PParameter {
    pub index: u32,
    pub name: String,
    #[serde(rename = "typeText")]
    pub type_text: String,
    #[serde(rename = "isVar")]
    pub is_var: bool,
    #[serde(rename = "isRecord")]
    pub is_record: bool,
    #[serde(rename = "tableName", skip_serializing_if = "Option::is_none")]
    pub table_name: Option<String>,
}

/// One projected EventSymbol (stable id form). Field ORDER mirrors al-sem's
/// `projectEventSymbol` key order so a byte-level golden compare aligns:
/// id, publisherObjectId, eventName, eventKind, signatureHash, parameters,
/// provenance, then the optionals publisherRoutineId / isolated / elementName.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PEventSymbol {
    pub id: String,
    #[serde(rename = "publisherObjectId")]
    pub publisher_object_id: String,
    #[serde(rename = "eventName")]
    pub event_name: String,
    #[serde(rename = "eventKind")]
    pub event_kind: String,
    #[serde(rename = "signatureHash")]
    pub signature_hash: String,
    pub parameters: Vec<PParameter>,
    pub provenance: Vec<PEvidence>,
    #[serde(rename = "publisherRoutineId", skip_serializing_if = "Option::is_none")]
    pub publisher_routine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isolated: Option<bool>,
    #[serde(rename = "elementName", skip_serializing_if = "Option::is_none")]
    pub element_name: Option<String>,
}

/// One projected EventEdge (stable id form).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct PEventEdge {
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "subscriberRoutineId")]
    pub subscriber_routine_id: String,
    #[serde(rename = "subscriberAppId")]
    pub subscriber_app_id: String,
    pub resolution: String,
    pub provenance: Vec<PEvidence>,
}

/// The full event-graph projection — the golden / vector document shape.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct EventGraphProjection {
    pub events: Vec<PEventSymbol>,
    pub edges: Vec<PEventEdge>,
}

/// `toStableEventId(publisher, eventName, signatureHash)`.
fn to_stable_event_id(publisher: &str, event_name: &str, signature_hash: &str) -> String {
    format!("{publisher}::{event_name}::{signature_hash}")
}

/// Stable event id FROM an EventSymbol (DUMB `/`→`:` on publisherObjectId; NEVER
/// parse the raw eventId). For the sentinel `unknown/type/0:ref` the dumb replace
/// yields `unknown:type:0:ref` — an opaque deterministic comparison id.
fn stable_event_id_from_symbol(sym: &EventSymbol) -> String {
    to_stable_event_id(
        &crate::engine::ids::to_stable_object_id(&sym.publisher_object_id),
        &sym.event_name,
        &sym.signature_hash,
    )
}

fn project_parameter(p: &ModelParameter) -> PParameter {
    PParameter {
        index: p.index,
        name: p.name.clone(),
        type_text: p.type_text.clone(),
        is_var: p.is_var,
        is_record: p.is_record,
        table_name: p.table_name.clone(),
    }
}

fn project_evidence(e: &Evidence) -> PEvidence {
    PEvidence {
        source: e.source.clone(),
        note: e.note.clone(),
    }
}

fn project_event_symbol(sym: &EventSymbol) -> PEventSymbol {
    PEventSymbol {
        id: stable_event_id_from_symbol(sym),
        publisher_object_id: crate::engine::ids::to_stable_object_id(&sym.publisher_object_id),
        event_name: sym.event_name.clone(),
        event_kind: sym.event_kind.clone(),
        signature_hash: sym.signature_hash.clone(),
        parameters: sym.parameters.iter().map(project_parameter).collect(),
        provenance: sym.provenance.iter().map(project_evidence).collect(),
        publisher_routine_id: sym.publisher_stable_routine_id.clone(),
        isolated: if sym.isolated == Some(true) {
            Some(true)
        } else {
            None
        },
        element_name: sym.element_name.clone(),
    }
}

/// Project an internal `EventGraph` to the stable event-graph projection.
/// Events sorted by stable id (byte order, al-sem `cmpStable`); edges by (stable
/// eventId, subscriberRoutineId). The edge eventId is mapped THROUGH the
/// rawEventId→stableEventId map (LAST-wins on raw-id collision); a missing
/// mapping keeps the raw id so a divergence is VISIBLE.
pub fn project_event_graph(graph: &EventGraph) -> EventGraphProjection {
    // rawEventId → stableEventId (walk events[] in emitted order, LAST-wins).
    let mut raw_to_stable: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for sym in &graph.events {
        raw_to_stable.insert(sym.id.clone(), stable_event_id_from_symbol(sym));
    }

    let mut events: Vec<PEventSymbol> = graph.events.iter().map(project_event_symbol).collect();
    events.sort_by(|a, b| a.id.cmp(&b.id));

    let mut edges: Vec<PEventEdge> = graph
        .edges
        .iter()
        .map(|edge| {
            let stable_event_id = raw_to_stable
                .get(&edge.event_id)
                .cloned()
                .unwrap_or_else(|| edge.event_id.clone());
            PEventEdge {
                event_id: stable_event_id,
                subscriber_routine_id: edge.subscriber_stable_routine_id.clone(),
                subscriber_app_id: edge.subscriber_app_id.clone(),
                resolution: edge.resolution.clone(),
                provenance: edge.provenance.iter().map(project_evidence).collect(),
            }
        })
        .collect();
    edges.sort_by(|a, b| {
        a.event_id
            .cmp(&b.event_id)
            .then_with(|| a.subscriber_routine_id.cmp(&b.subscriber_routine_id))
    });

    EventGraphProjection { events, edges }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ENG-837: the extended page is read by name, so only a name one page has decides it.
    ///
    /// Discrimination (2026-12-22): the second page of a name not dropping it -> the extension of `Two` is
    /// given the first one; a second row of one page dropping it too -> the extension of `One` is
    /// left out. Each restored, it passes.
    #[test]
    fn an_extension_of_an_ambiguous_page_name_is_left_out() {
        let obj = |id: &str, ty: &str, name: &str, ext: Option<&str>| {
            super::super::workspace::ModelObject {
                id: id.to_string(),
                app_guid: "app".to_string(),
                object_type: ty.to_string(),
                object_number: 1,
                object_key: "1".to_string(),
                name: name.to_string(),
                source_table_name: None,
                extends_target_name: ext.map(str::to_string),
                namespace: Default::default(),
                implements_interfaces: None,
                interface_bases: Vec::new(),
                interface_members: Vec::new(),
                object_subtype: None,
                page_type: None,
                inherent_commit_behavior: None,
                inherent_commit_behavior_conditional: false,
                source_table_temporary: None,
                real_record_tables: Vec::new(),
                page_controls: Vec::new(),
                single_instance: None,
                editable: None,
                insert_allowed: None,
                modify_allowed: None,
                delete_allowed: None,
                source_anchor: None,
                declaration_only_routines: Vec::new(),
                run_actions: None,
                enum_impls: None,
                enum_values: Vec::new(),
                declared_refs: None,
            }
        };
        let objects = [
            obj("a/Page/1", "Page", "One", None),
            obj("a/Page/1", "Page", "One", None), // the other `#if` arm of the same page
            obj("a/Page/2", "Page", "Two", None),
            obj("b/Page/3", "Page", "TWO", None),
            obj("a/Table/4", "Table", "One", None),
            obj("a/PageExtension/5", "PageExtension", "X5", Some("one")),
            obj("a/PageExtension/6", "PageExtension", "X6", Some("Two")),
            obj("a/PageExtension/7", "PageExtension", "X7", Some("Gone")),
            // ENG-1186: headers `#if` splits, over two pages, and over one and a page not here.
            obj("a/Page/8", "Page", "Eight", None),
            obj("a/PageExtension/9", "PageExtension", "X9", Some("One")),
            obj("a/PageExtension/9", "PageExtension", "X9", Some("Eight")),
            obj("a/PageExtension/10", "PageExtension", "X10", Some("Gone")),
            obj("a/PageExtension/10", "PageExtension", "X10", Some("Eight")),
        ];
        assert_eq!(
            extended_pages(&objects),
            [("a/PageExtension/5", "a/Page/1")].into()
        );
    }
    use crate::engine::l4::db_effect_solver::tests::pd_routine;
    use crate::program::attributes::AttributeArg;

    /// One publisher-attribute READING `[name(bools…)]` (#104).
    fn attr(name: &str, bools: &[bool]) -> AttributeInfo {
        AttributeInfo {
            name: name.to_string(),
            args: bools
                .iter()
                .map(|b| AttributeArg {
                    kind: "boolean".to_string(),
                    text: b.to_string(),
                    value: Some(b.to_string()),
                    qualifier: None,
                    member: None,
                })
                .collect(),
            raw: String::new(),
            conditional: false,
            another_declaration_lacks: false,
        }
    }

    /// An `event-publisher` model routine `OnFoo` carrying `readings`.
    fn publisher(readings: Vec<AttributeInfo>) -> ModelRoutine {
        let mut r = pd_routine("OnFoo");
        r.kind = "event-publisher".to_string();
        r.attributes_parsed = readings;
        r
    }

    /// Whether `build_event_symbol` and `isolated_event_ids` both call the
    /// publisher isolated.
    fn isolated(readings: Vec<AttributeInfo>) -> (Option<bool>, bool) {
        let r = publisher(readings);
        let symbol = build_event_symbol(&r);
        let ids = isolated_event_ids(std::slice::from_ref(&r));
        (symbol.isolated, ids.contains(&symbol.id))
    }

    /// A6 (#104): `Isolated` in ANY reading makes the event isolated (an
    /// isolation barrier in some build). Here only the SECOND reading is.
    #[test]
    fn isolated_in_the_second_reading_makes_the_event_isolated() {
        assert_eq!(
            isolated(vec![
                attr("IntegrationEvent", &[false, false, false]),
                attr("IntegrationEvent", &[false, false, true]),
            ]),
            (Some(true), true)
        );
    }

    /// A6c (#104): readings of different publisher kinds are each read at their
    /// own `Isolated` index (IntegrationEvent arg 2, BusinessEvent arg 1); and a
    /// publisher isolated in every reading stays isolated.
    #[test]
    fn isolated_is_read_from_every_reading_of_every_kind() {
        assert_eq!(
            isolated(vec![
                attr("IntegrationEvent", &[false, false, true]),
                attr("IntegrationEvent", &[false, false, true]),
            ]),
            (Some(true), true),
            "isolated in every reading"
        );
        assert_eq!(
            isolated(vec![
                attr("IntegrationEvent", &[false, false, false]),
                attr("BusinessEvent", &[false, true]),
            ]),
            (Some(true), true),
            "IntegrationEvent(false,false,false) + BusinessEvent(false,true)"
        );
        assert_eq!(
            isolated(vec![
                attr("BusinessEvent", &[false, false]),
                attr("BusinessEvent", &[false, true]),
            ]),
            (Some(true), true),
            "isolated reading is the second BusinessEvent"
        );
        assert_eq!(
            isolated(vec![
                attr("IntegrationEvent", &[false, false, false]),
                attr("BusinessEvent", &[false, false]),
                attr("IntegrationEvent", &[false, false, true]),
            ]),
            (Some(true), true),
            "isolated reading is the second IntegrationEvent, a BusinessEvent between"
        );
        assert_eq!(
            isolated(vec![attr("BusinessEvent", &[false, false, true])]),
            (None, false),
            "BusinessEvent is not read at index 2"
        );
    }

    /// Single-attribute behaviour: a non-literal `Isolated` arg is conservatively
    /// isolated; explicit false / absent are not; `InternalEvent` reads index 1.
    #[test]
    fn isolated_single_attribute_table() {
        let mut non_literal = attr("IntegrationEvent", &[false, false]);
        non_literal.args.push(AttributeArg {
            kind: "identifier".to_string(),
            text: "SomeConst".to_string(),
            value: None,
            qualifier: None,
            member: None,
        });
        assert_eq!(
            isolated(vec![non_literal]),
            (Some(true), true),
            "non-literal"
        );
        assert_eq!(
            isolated(vec![attr("IntegrationEvent", &[false, false, false])]),
            (None, false),
            "explicit false"
        );
        assert_eq!(
            isolated(vec![attr("IntegrationEvent", &[false, false])]),
            (None, false),
            "absent"
        );
        assert_eq!(
            isolated(vec![attr("InternalEvent", &[false, true])]),
            (Some(true), true),
            "InternalEvent(IncludeSender, Isolated = true)"
        );
        assert_eq!(
            isolated(vec![attr("InternalEvent", &[false, false])]),
            (None, false),
            "InternalEvent(IncludeSender, Isolated = false)"
        );
    }

    /// ENG-604: an unreadable validate subscription to field `Qty "A"` may match
    /// `Validate("Qty ""A""", …)` (the op's field as written); another field not.
    ///
    /// A field whose real name holds `""` (`A""B`, written `"A""""B"`) is read
    /// once: it matches its own element, not the field `A"B`.
    ///
    /// DISCRIMINATION (2026-12-16): `trim_matches('"')` for `strip_quotes` in
    /// `may_match_table_op` fails the first assert (`Qty ""A` is no field);
    /// `same_name` (both sides unescaped) for the one-sided read fails the
    /// `A""B` asserts.
    #[test]
    fn an_unreadable_validate_gap_matches_a_field_with_doubled_quotes() {
        let gap = |element: &'static str| UnreadableGap {
            object_type_lc: Some("table"),
            publisher_id: None,
            publisher_name_lc: None,
            event_lc: Some("onaftervalidateevent"),
            element_lc: Some(element),
        };
        let qty = gap(r#"qty "a""#);
        assert!(qty.may_match_table_op("Validate", None, Some(r#""Qty ""A""""#)));
        assert!(!qty.may_match_table_op("Validate", None, Some("B")));
        let two = gap(r#"a""b"#);
        assert!(two.may_match_table_op("Validate", None, Some(r#""A""""B""#)));
        assert!(!two.may_match_table_op("Validate", None, Some(r#""A""B""#)));
    }
}
