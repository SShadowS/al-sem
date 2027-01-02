//! The call-resolution SHAPE the detector model carries: edges, upgraded argument
//! bindings, diagnostics, declared dependencies.
//!
//! Moved verbatim out of `program::model::calls` in engine-switch S2b.2: the
//! model ([`super::workspace::Model::calls`]) holds a [`ResolvedCalls`], and
//! the program engine fills it (`program_calls`, the B3 adapter). The legacy L3
//! resolver that also produced this shape was deleted in S9.6.

use super::taxonomy::{DispatchKind, Resolution};
use std::collections::{BTreeMap, HashMap, HashSet};

// ---------------------------------------------------------------------------
// Edge model (the resolver's internal-id shape).
// ---------------------------------------------------------------------------

/// Interface-dispatch metadata, attached to ONLY the first emitted edge (after
/// the sort-by-`to`) or the single unknown edge. The dump lifts this to the
/// callsite-group level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchMeta {
    pub interface_name: String,
    pub total_impls: usize,
    /// (internal objectId, reason) for each impl that did not resolve.
    pub unresolved_impls: Vec<(String, String)>,
    /// internal object ids of enum implementers (metadata only).
    pub enum_implementers: Vec<String>,
    /// #264: model object ids (sorted) of the closed enums the receiver
    /// provably holds a value of, or (G28) the model object id of the interface
    /// itself when it is internal and no unloaded app can implement it
    /// (`ProgramGraph::closed_internal_interfaces`). Non-empty only when every candidate is a
    /// model routine (no dependency target, no unresolved implementer): the
    /// site's candidate set is then closed. Empty = open.
    pub closed_over: Vec<String>,
    /// G29: the interface is one of [`PUBLISHER_SCOPED_INTERFACES`]: the
    /// implementation a call reaches is one registered by an app whose
    /// publisher is on the call stack, never an arbitrary app's.
    pub publisher_scoped: bool,
}

/// G29: interfaces whose implementations are selected by the publishers on the
/// call stack, as (declaring app GUID, folded interface name). System
/// Application's `Telemetry Logger`: `Telemetry Impl.` logs through the loggers
/// that `Telemetry Loggers.GetTelemetryLogger(Publisher, …)` and
/// `GetRelevantTelemetryLoggers` return, the ones registered (in the
/// `OnRegisterTelemetryLogger` event) by an app of a publisher on the call
/// stack. A logger exists only through such a subscriber, so when no
/// subscriber exists beyond the loaded ones the loaded implementers are all a
/// call can reach: prove's `loaded-subscribers` assumption.
pub const PUBLISHER_SCOPED_INTERFACES: &[(&str, &str)] =
    &[("63ca2fa4-4f03-4f2b-a480-172fef340d3f", "telemetry logger")];

/// An external (out-of-index) type reference on a member edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalTypeRef {
    pub kind: String,
    pub name: String,
}

/// Why a `resolution == "unknown"` edge could not be resolved. DIAGNOSTIC-only
/// metadata (never projected to a golden — `CallEdge` is not `Serialize`); it lets
/// `aldump --l3-unknown-breakdown` attribute the residual real-`unknown` rate to
/// its causes, which is the work-list for the later typed-resolution phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownReason {
    /// Bare call, not own-object, not a global builtin.
    BareUnresolved,
    /// Member call whose receiver is a compound expression (`a.b.M()`, `(x).M()`,
    /// indexed) — `simple_receiver_name` declined it.
    CompoundReceiver,
    /// Member call whose receiver name is not a local/param/global in the routine
    /// (object globals not captured, `CurrPage`/`CurrReport`, return-value chains).
    UntrackedReceiver,
    /// Member call on a `Record`-typed receiver whose method is NOT a builtin — a
    /// real table procedure (resolvable by the later Record-dispatch phase).
    RecordTableProcedure,
    /// Member call on a RecordRef/FieldRef/KeyRef/framework receiver whose method is
    /// not in the intrinsic catalog (a catalog gap to fill).
    FrameworkMethodNotInCatalog,
    /// Member call whose declared receiver type is a primitive / Variant /
    /// unrecognized type (no object, no catalog kind).
    NonObjectReceiverType,
    /// Member call on an enum-typed receiver (enum statics are not callable here).
    EnumStatic,
    /// The L2 callee itself could not be parsed (`PCallee::Unknown`).
    CalleeUnknown,
    /// Interface dispatch where NO implementer resolved (open-world / no impls).
    InterfaceNoImpl,
    /// Object-run whose target is a dynamic variable (not a static ref) -- the
    /// dispatch kind is `dynamic`; target is unknowable without runtime info.
    DynamicObjectRunTarget,
    /// Member call on a `Variant`-typed receiver -- the held type (and the dispatch)
    /// is RUNTIME-determined. Emitted with `dispatch_kind == Dynamic` so it classifies
    /// `dynamic` (NOT real-`unknown`): genuinely indeterminate, not a failure.
    DynamicReceiver,
    /// The program engine produced no usable edge for this call site (no edge at
    /// its span, a shape/callee/caller mismatch, or a workspace callee the model
    /// has no routine for). Engine-switch S3: these used to fall back to the legacy
    /// resolver; now they are an honest unknown.
    NoProgramSite,
    /// ENG-06: a record operation that can fire a table trigger, or a
    /// `FieldRef.Validate`, whose table (or field) is not known: it may run any
    /// table's triggers and table events. Carried by a to-less
    /// `ImplicitTrigger` edge keyed by the operation; the combined graph makes
    /// it the `record-table-unresolved` uncertainty.
    RecordTableUnresolved,
    /// ENG-1126: a page saves its row from code, and whether the row has an unsaved change there, or
    /// its key changed before, is not known: the save may write it and run its triggers, or do
    /// nothing. A to-less `ImplicitTrigger` edge at the call site.
    PageSaveUndecided,
    /// ENG-382: the call's spelling names a platform call, but the resolver could not
    /// search a scope that may declare the name: the platform call or an unknown user
    /// procedure. A to-less edge, unknown code at the site.
    BindingUndecided,
}

impl UnknownReason {
    /// Stable kebab-case label for the diagnostic breakdown histogram.
    pub fn label(self) -> &'static str {
        match self {
            UnknownReason::BareUnresolved => "bare-unresolved",
            UnknownReason::CompoundReceiver => "compound-receiver",
            UnknownReason::UntrackedReceiver => "untracked-receiver",
            UnknownReason::RecordTableProcedure => "record-table-procedure",
            UnknownReason::FrameworkMethodNotInCatalog => "framework-method-not-in-catalog",
            UnknownReason::NonObjectReceiverType => "non-object-receiver-type",
            UnknownReason::EnumStatic => "enum-static",
            UnknownReason::CalleeUnknown => "callee-unknown",
            UnknownReason::InterfaceNoImpl => "interface-no-impl",
            UnknownReason::DynamicObjectRunTarget => "dynamic-objectrun-target",
            UnknownReason::DynamicReceiver => "dynamic-receiver",
            UnknownReason::NoProgramSite => "no-program-site",
            UnknownReason::RecordTableUnresolved => "record-table-unresolved",
            UnknownReason::PageSaveUndecided => "page-save-undecided",
            UnknownReason::BindingUndecided => "binding-undecided",
        }
    }
}

/// #264: the call sites whose interface dispatch is closed over closed enums,
/// the ONE answer every reader (combined graph, snapshot) uses. A call-site id
/// can belong to several model rows: two `#if` alternatives of one routine share
/// its routine id and its call-site ids. A site is closed only when EVERY row
/// with an edge at it has a meta-carrying edge with non-empty `closed_over`, so
/// one open arm (or a row that typed the receiver otherwise) keeps it open.
/// Implicit-trigger edges are not call-site edges and are ignored.
#[must_use]
pub fn closed_interface_sites<'a>(
    edges: impl IntoIterator<Item = &'a CallEdge>,
) -> std::collections::HashSet<&'a str> {
    let mut rows: HashMap<&str, HashMap<super::ix::RoutineIx, bool>> = HashMap::new();
    for e in edges {
        // ENG-691: nor a builtin's platform-event edges nor a test's handler edges.
        if matches!(
            e.dispatch_kind,
            DispatchKind::ImplicitTrigger
                | DispatchKind::TableEvent
                | DispatchKind::PlatformEvent
                | DispatchKind::TestHandler
        ) {
            continue;
        }
        let closed = e
            .dispatch_meta
            .as_ref()
            .is_some_and(|dm| !dm.closed_over.is_empty());
        let row = rows
            .entry(e.callsite_id.as_str())
            .or_default()
            .entry(e.from_ix)
            .or_insert(false);
        *row |= closed;
    }
    rows.into_iter()
        .filter(|(_, by_row)| by_row.values().all(|closed| *closed))
        .map(|(site, _)| site)
        .collect()
}

/// ENG-1243: which routine a [`CallEdge`] runs. A reader names all three cases, without a `_` arm or an
/// `if let`, so that none forgets [`CallTarget::OneOf`]: its call runs one of them, and which is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallTarget {
    /// This routine (internal id).
    One(String),
    /// One of these routines (internal ids), and nothing says which. Empty: none of them is in the model.
    OneOf { ids: Vec<String>, why: OpenChoice },
    /// No routine of the model is named: a platform method, one outside the model, or not resolved
    /// (`CallEdge::resolution` tells).
    NotKnown,
}

impl CallTarget {
    /// Whether the build chooses which routine runs.
    pub fn build_chooses(&self) -> bool {
        match self {
            CallTarget::OneOf { why, .. } => *why == OpenChoice::OverloadByBuild,
            CallTarget::One(_) | CallTarget::NotKnown => false,
        }
    }
}

/// Why it is open which of the routines of a [`CallTarget::OneOf`] runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenChoice {
    /// The type of an argument, and with it the overload, depends on the build
    /// (`DispatchShape::OverloadByBuild`).
    OverloadByBuild,
    /// Anything else: an argument's type is not known, or the name has two readings.
    Other,
}

/// A resolved (or unresolved) call edge. Ids are INTERNAL until projected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEdge {
    pub from: String,
    /// The row of `from` that emitted this edge (#160 step 11b §4.3): rows that
    /// share one string id tell their edges apart by it.
    pub from_ix: super::ix::RoutineIx,
    pub target: CallTarget,
    pub callsite_id: String,
    pub operation_id: String,
    pub dispatch_kind: DispatchKind,
    pub resolution: Resolution,
    pub external_type_ref: Option<ExternalTypeRef>,
    /// method-dispatch receiver's declared type.
    pub receiver_type: Option<String>,
    pub dispatch_meta: Option<DispatchMeta>,
    /// For `FrameworkMethodNotInCatalog` unknown edges: the `"Kind::method_lc"`
    /// detail string that identifies the catalog gap. For a `PageSaveUndecided` one the called
    /// procedure that may have changed the row, where that is why. `None` on all other edges.
    pub unknown_method_name: Option<String>,
    /// DIAGNOSTIC-only receiver shape tag for `UntrackedReceiver` /
    /// `CompoundReceiver` / `RecordTableProcedure` edges — sub-characterizes the
    /// bucket so `--l3-unknown-breakdown` can attribute `implicit-rec`, `currpage`,
    /// `currreport`, `member-of-member`, `call-result`, `indexed`, and (for record
    /// table procedures) `table-unresolved::<declType>::<method>` vs
    /// `proc-not-found::<declType>::<method>`. `None` on all other edges.
    pub receiver_shape: Option<String>,
    /// `ImplicitTrigger` edges: whether the trigger runs every time its
    /// record operation executes. Decided ONCE, by the adapter that builds the
    /// edge from the op (#96); the typed graph copies it. B6 round 2: also a
    /// call site's run edge into a trigger the run may finish without running
    /// (`resolver::run_trigger_may_not_run`: a report's `OnAfterGetRecord`, …),
    /// always `Maybe`. `None` on every other edge.
    pub fires: Option<crate::engine::l4::combined_graph::TriggerFires>,
    /// `TableEvent` edges only (F1): the platform table event the record
    /// operation raises, in the event graph's id form
    /// (`program::model::events::encode_event_id`, with the field for a
    /// validate event), and whether the subscription may be skipped (a manual
    /// or conditional subscriber). `None` on every other edge.
    pub table_event: Option<TableEventMeta>,
    /// B4: the call starts an object (a run, a report save, a query open, …)
    /// rather than calling one of its procedures: the resolver's
    /// `SiteFacts::starts_object`, on every edge of the call site. Its
    /// dispatch kind does not say so for a variable form (`Rep.Run()` is a
    /// `Method` edge). Read by the commit scope
    /// (`engine::l5::commit_scope`), whose `[CommitBehavior]` only MAY
    /// follow into a started object. `Undecided` (B6: the platform's method
    /// or the object's own procedure, the argument types do not tell) is read
    /// there as a run too, a "may", so no definite answer rests on it.
    pub starts_object: crate::program::resolve::dataset::ObjectStart,
}

/// The platform event behind a `TableEvent` [`CallEdge`] (F1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableEventMeta {
    /// The event graph's id of the event (`…/event/onaftermodifyevent`, or
    /// `…/event/onaftervalidateevent/<field>`).
    pub event_id: String,
    /// The program route carries a dispatch condition: the subscriber may be
    /// unbound, or bound as several instances that each run (`Manual`).
    pub conditional: bool,
    /// ENG-1262: one of those conditions is the binding by hand (`EventSubscriberInstance = Manual`).
    pub by_hand: bool,
    /// The situations the subscriber exits on first thing that the raising
    /// site does not decide (`if Rec.IsTemporary() then exit;` on a record
    /// whose temp state the caller decides, `if not RunTrigger then exit;`
    /// with a computed RunTrigger; `program::table_event_guard`). They may
    /// skip it, but never make it run more than once.
    pub may_exit: crate::program::table_event_guard::EntryExits,
}

impl TableEventMeta {
    /// Whether the subscriber may do nothing for one raise, for either reason.
    #[must_use]
    pub fn may_not_run(&self) -> bool {
        self.conditional || !self.may_exit.is_empty()
    }
}

impl CallEdge {
    pub(crate) fn base(
        from_ix: super::ix::RoutineIx,
        from: &str,
        callsite_id: &str,
        operation_id: &str,
    ) -> CallEdge {
        CallEdge {
            from: from.to_string(),
            from_ix,
            target: CallTarget::NotKnown,
            callsite_id: callsite_id.to_string(),
            operation_id: operation_id.to_string(),
            dispatch_kind: DispatchKind::Unresolved,
            resolution: Resolution::Unknown(UnknownReason::CalleeUnknown),
            external_type_ref: None,
            receiver_type: None,
            dispatch_meta: None,
            unknown_method_name: None,
            receiver_shape: None,
            fires: None,
            table_event: None,
            starts_object: crate::program::resolve::dataset::ObjectStart::No,
        }
    }

    /// For the unit tests: the one target, `None` in both other cases. Product code matches
    /// [`CallEdge::target`] itself.
    #[cfg(test)]
    pub(crate) fn one(&self) -> Option<&str> {
        match &self.target {
            CallTarget::One(to) => Some(to),
            CallTarget::OneOf { .. } | CallTarget::NotKnown => None,
        }
    }

    /// For the unit tests: sets the one target.
    #[cfg(test)]
    pub(crate) fn set_one(&mut self, to: impl Into<String>) {
        self.target = CallTarget::One(to.into());
    }
}

/// The post-upgrade state of one argument binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradedBinding {
    pub parameter_index: u32,
    pub callee_parameter_is_var: bool,
    /// "non-record-arg" | "unresolved-callee" | "resolved" | "ambiguous".
    pub binding_resolution: String,
}

/// A diagnostic (the resolver only emits the double-upgrade warning).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: String,
    pub stage: String,
    pub message: String,
}

/// A declared dependency (the L3-relevant subset of al-sem's ManifestDependency).
#[derive(Debug, Clone)]
pub struct DeclaredDependency {
    pub app_guid: String,
}

/// Which dependency routine a site reaches, and the state of its body
/// (engine-switch S3.3). For a call site the edge itself stays to-less (the model
/// holds workspace routines only); this keeps the target's identity for S7/S8 and
/// says whether an empty fact set for it could ever mean "no effects" (it cannot,
/// unless `AnalyzedClean`). Since S3.6 it also holds every dependency candidate of
/// an ambiguous overload, and every dependency table trigger a record operation
/// reaches; those operations have no edge (`callsite_id` is then the operation's
/// id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalTargetRef {
    pub callsite_id: String,
    /// `"{app guid}/{type}/{number}::{routine name, folded}/{arity}"`; a field
    /// trigger's name is `"{field, folded}::{trigger}"`.
    pub target: String,
    /// `None` when the program graph has no routine node with that identity. In
    /// practice that is the resolver's placeholder entry-trigger key of a run into
    /// a dependency object that declares no entry trigger (on CDO/DO: only
    /// `OnOpenPage` of Base/System Application pages): no routine exists there.
    pub body: Option<crate::program::registry::BodyState>,
}

/// Which callers' edges a [`ResolvedCalls`] keeps (ENG-835). Set where the store is
/// made and never changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage {
    /// Every caller's edges: a single-app model, or a cross-app model before its split.
    Complete,
    /// Only the primary app's callers' edges: a cross-app model after the split
    /// (`capability_cone::cross_app_base_of`). A dependency routine's edges are not kept.
    Cut { primary_app_guid: String },
}

/// The full call-resolution result: every KEPT edge (see [`Coverage`]) + the per-callsite
/// upgraded bindings (keyed by internal callsite id) + diagnostics.
///
/// ENG-835: the edges are private. A reader asks [`Self::keeps`] whether a caller's edges
/// are kept (the detectors through `SiteEdges`, which answers `NotKept` for one that is
/// not); a whole-store walk goes through [`Self::kept_edges`], whose readers state what they
/// do about callers not kept ([`Self::is_cut`]), or [`Self::all_edges`], which only a
/// complete store answers.
#[derive(Clone)]
pub struct ResolvedCalls {
    edges: Vec<CallEdge>,
    coverage: Coverage,
    /// internal callsite id → upgraded argument bindings (in argument order).
    pub upgraded_bindings: HashMap<String, Vec<UpgradedBinding>>,
    pub diagnostics: Vec<Diagnostic>,
    /// The dependency routines this resolution's to-less dependency edges reach
    /// (S3.3), in edge order. Empty from the legacy resolver.
    pub external_targets: Vec<ExternalTargetRef>,
    /// internal callsite id → the codeunits a background start at that site
    /// starts (callgraph F3, `program::resolve::background`). The model's
    /// edges never follow a start (its effects are not the starter's); this
    /// side table only names the target, for explain's and digest's
    /// `BACKGROUND_TASK` line. Shared, so a clone of the calls is cheap.
    pub background_starts: std::sync::Arc<HashMap<String, BackgroundStart>>,
    /// ENG-06: the routines (stable ids) holding a trigger-firing record
    /// operation on a table not known that got NO open edge, because no loaded
    /// table could run anything there (`OpenFamilies`). A `no` through such a
    /// routine holds only within the loaded apps: prove states it in its
    /// assumptions (`prove::EventsRaised::any_table_ops`).
    pub loaded_only_tables: std::sync::Arc<std::collections::HashSet<String>>,
    /// ENG-137: the call sites the resolver classified as platform methods, over EVERY edge of
    /// the resolution (both halves: a cross-app model's `edges` keep the workspace callers'
    /// only, this set keeps the dependency code's too). Shared, never recomputed per reader.
    pub platform_sites: std::sync::Arc<PlatformSites>,
    /// ENG-762: the sites in a catalogued configured-dispatch arm, over every row (both halves
    /// of a cross-app split), with the catalog's report. Shared, never recomputed per reader.
    pub configured: std::sync::Arc<ConfiguredSites>,
    /// ENG-312: the routines (internal ids) an expression outside a routine may call (a
    /// page field's source, a property value). It makes no edge, so "no edge reaches it"
    /// is no "nobody calls it" for them. Set at attach; empty without a program build.
    pub expression_called: std::sync::Arc<std::collections::HashSet<String>>,
    /// ENG-1259, ENG-1283: those of them that a field, column or caption of their own page or report surely
    /// calls, with what may run before it.
    pub surely_shown: std::sync::Arc<BTreeMap<String, Shown>>,
    /// ENG-1092: the operations on a parameter that every caller hands a temporary record, whose edges to
    /// subscribers that exit for one are dropped. For a walk over another graph, which still has them.
    pub(crate) temporary_operations: std::sync::Arc<std::collections::BTreeSet<String>>,
    /// ENG-1026: the app declares dependencies, and this is a workspace-only build or one of them is not
    /// loaded. Set at attach; for "may a dependency call it" ask [`Self::misses_dependency_calls`].
    pub(crate) dependencies_left_out: bool,
    /// ENG-1365: an app that ours needs is loaded, with source or from symbols only. Set at attach.
    pub(crate) needed_app_loaded: bool,
    /// ENG-1201: each extension (its model id) whose base's name doesn't say one object, in words that
    /// name it, the objects it may extend and their apps. Set at attach. Read it through
    /// [`Self::shared_bases_text`].
    pub(crate) shared_bases: std::sync::Arc<std::collections::BTreeMap<String, String>>,
}

/// What may run before the expression that surely calls a routine (`program::expression_calls::SureCall`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    /// The page or report, the one it extends and that one's other extensions (internal object ids).
    pub objects: std::collections::BTreeSet<String>,
    /// Their triggers, and what their other expressions call, that may run before (internal routine ids).
    pub before: std::collections::BTreeSet<String>,
    /// The model holds not all of those, or not every subscriber to the page's events.
    pub unread: bool,
    /// An app that isn't loaded may bring another one.
    pub missing_app: bool,
}

/// ENG-762: the sites of the model's rows that lie in an arm of a catalogued configured
/// dispatch (`impact_graph::configured_dispatch::configured_arm`, the decider the impact graph
/// labels its sites with), keyed `(routine id, site)` and uncollapsed (no dead-site or
/// collided-id reduction has run). A call site and every kind of operation is keyed by its id
/// (`SiteKey`). Built once, in `attach_program_calls`.
#[derive(Debug, Default)]
pub struct ConfiguredSites {
    /// Routine id -> its configured sites -> (catalog entry, arm label as written).
    pub sites: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<
            crate::program::impact_graph::configured_dispatch::SiteKey,
            (u16, Box<str>),
        >,
    >,
    /// Every catalog entry's outcome in this build (a mismatch configures nothing).
    pub catalog: crate::program::impact_graph::configured_dispatch::CatalogReport,
    /// Routine id -> its arms, for a reader of places that are no site (a field use).
    pub regions: std::collections::BTreeMap<
        String,
        crate::program::impact_graph::configured_dispatch::Region,
    >,
}

impl ConfiguredSites {
    /// What an answer says when a catalogued dispatcher is loaded but not shaped as the
    /// catalog has it: nothing of it is labelled, so its arms count as code. `None` when every
    /// entry matched or its object is not there (the app not loaded, or loaded without it). A
    /// statement about the program, not about one answer.
    #[must_use]
    pub fn mismatch_words(&self) -> Option<String> {
        use crate::program::impact_graph::configured_dispatch::{CATALOG, Status};
        let names: Vec<&str> = CATALOG
            .iter()
            .zip(&self.catalog.entries)
            .filter(|(_, s)| matches!(s, Status::Mismatch { .. }))
            .map(|(d, _)| d.name)
            .collect();
        (!names.is_empty()).then(|| {
            format!(
                "in this program the arms of {} could not be told apart (its source is not the \
                 shape alsem knows) and count as code",
                names.join(", ")
            )
        })
    }

    /// Whether `at`, a place in routine `routine` that has no site id, lies in a configured
    /// arm's body.
    pub fn in_arm(&self, routine: &str, at: crate::program::resolve::edge::SourcePos) -> bool {
        self.regions
            .get(routine)
            .is_some_and(|r| r.arms.iter().any(|a| a.holds(at)))
    }

    /// The rule for a finding with two ends in one routine: does only a configured dispatch
    /// bring `effect` (a call, a `Commit`, a table operation) together with its `cause` (the
    /// loop round it, the raise before it)? Yes unless both are in the same arm of the one
    /// dispatch, or both outside its arms: another arm and the `else` are not the same arm.
    /// Both in one arm is that arm's own code, there whenever it runs. With the cause in a
    /// routine further up (a walk's step, [`Self::at_arm_site`]) an arm's site is always yes.
    pub fn only_an_arm_joins(
        &self,
        routine: &str,
        effect: crate::program::resolve::edge::SourcePos,
        cause: crate::program::resolve::edge::SourcePos,
    ) -> bool {
        self.regions.get(routine).is_some_and(|r| {
            let arm = |at| r.arms.iter().position(|a| a.holds(at));
            arm(effect) != arm(cause)
        })
    }

    /// Whether one of `ids` (call site or operation ids of routine `routine`: an edge's, a
    /// direct fact's witness) is in an arm. An event dispatch edge has no id: never.
    pub fn at_arm_site<'a>(
        &self,
        routine: &str,
        ids: impl IntoIterator<Item = Option<&'a str>>,
    ) -> bool {
        self.sites.contains_key(routine)
            && ids
                .into_iter()
                .flatten()
                .any(|id| self.arm(routine, id).is_some())
    }

    /// Whether routine `routine`'s site `site` is configured; `site` is built only for a
    /// routine that has configured sites (most have none).
    pub fn contains(
        &self,
        routine: &str,
        site: impl FnOnce() -> crate::program::impact_graph::configured_dispatch::SiteKey,
    ) -> bool {
        self.sites
            .get(routine)
            .is_some_and(|s| s.contains_key(&site()))
    }

    /// The arm that holds routine `routine`'s call site or operation `id`: its catalog entry
    /// and its label.
    pub fn arm(&self, routine: &str, id: &str) -> Option<&(u16, Box<str>)> {
        use crate::program::impact_graph::configured_dispatch::SiteKey;
        let sites = self.sites.get(routine)?;
        sites
            .get(&SiteKey::Call(id.to_string()))
            .or_else(|| sites.get(&SiteKey::Operation(id.to_string())))
    }
}

/// Every field of a [`ResolvedCalls`], borrowed: the model compare and
/// fingerprint destructure it without `..`, so a field added to the store does not compile
/// until they place it (TLS-81).
pub(crate) struct CallsParts<'a> {
    pub edges: &'a [CallEdge],
    pub coverage: &'a Coverage,
    pub upgraded_bindings: &'a HashMap<String, Vec<UpgradedBinding>>,
    pub diagnostics: &'a [Diagnostic],
    pub external_targets: &'a [ExternalTargetRef],
    pub background_starts: &'a HashMap<String, BackgroundStart>,
    pub loaded_only_tables: &'a std::collections::HashSet<String>,
    pub platform_sites: &'a PlatformSites,
    pub configured: &'a ConfiguredSites,
    pub expression_called: &'a std::collections::HashSet<String>,
    pub surely_shown: &'a BTreeMap<String, Shown>,
    pub temporary_operations: &'a std::collections::BTreeSet<String>,
    pub dependencies_left_out: bool,
    pub needed_app_loaded: bool,
    pub shared_bases: &'a std::collections::BTreeMap<String, String>,
}

impl ResolvedCalls {
    /// A store over `edges` with the given coverage; every side table empty (fill the
    /// public fields after).
    #[must_use]
    pub fn new(edges: Vec<CallEdge>, coverage: Coverage) -> Self {
        ResolvedCalls {
            edges,
            coverage,
            upgraded_bindings: HashMap::new(),
            diagnostics: Vec::new(),
            external_targets: Vec::new(),
            background_starts: Default::default(),
            loaded_only_tables: Default::default(),
            platform_sites: Default::default(),
            configured: Default::default(),
            expression_called: Default::default(),
            surely_shown: Default::default(),
            temporary_operations: Default::default(),
            dependencies_left_out: false,
            needed_app_loaded: false,
            shared_bases: Default::default(),
        }
    }

    /// ENG-1201: the extensions whose base can't be told, with what each may extend (at most five);
    /// `only`: the one with this model id. `None` when there is none.
    #[must_use]
    pub fn shared_bases_text(&self, only: Option<&str>) -> Option<String> {
        const SHOWN: usize = 5;
        let of = |id: &str| only.is_none_or(|o| o == id);
        let all: Vec<&str> = (self.shared_bases.iter())
            .filter(|(id, _)| of(id))
            .map(|(_, text)| text.as_str())
            .collect();
        let shown = all.iter().take(SHOWN).copied().collect::<Vec<_>>();
        match all.len() {
            0 => None,
            n if n > SHOWN => Some(format!("{}; and {} more", shown.join("; "), n - SHOWN)),
            _ => Some(shown.join("; ")),
        }
    }

    /// Which callers' edges this store keeps.
    #[must_use]
    pub fn coverage(&self) -> &Coverage {
        &self.coverage
    }

    /// Whether some caller's edges are not kept (a cut cross-app model): a whole-store
    /// reader of [`Self::kept_edges`] then misses the dependency code's calls.
    #[must_use]
    pub fn is_cut(&self) -> bool {
        matches!(self.coverage, Coverage::Cut { .. })
    }

    /// Whether a declared dependency may make calls this store does not hold: it is cut (every
    /// cross-app model is, a missing dependency included), or the build read the workspace alone.
    /// Ask it, with `dependency_may_run_test`, before "these are all its callers".
    #[must_use]
    pub fn misses_dependency_calls(&self) -> bool {
        self.is_cut() || self.dependencies_left_out
    }

    /// Whether this store keeps the edges of callers in app `app_guid`: always when
    /// [`Coverage::Complete`], else only for the primary app (the role rule,
    /// [`super::role::role_of_app_guid`]).
    #[must_use]
    pub fn keeps_app(&self, app_guid: &str) -> bool {
        match &self.coverage {
            Coverage::Complete => true,
            Coverage::Cut { primary_app_guid } => {
                super::role::role_of_app_guid(Some(primary_app_guid), app_guid)
                    == super::role::Role::Primary
            }
        }
    }

    /// Whether this store keeps `row`'s edges ([`Self::keeps_app`] of its app).
    #[must_use]
    pub fn keeps(&self, row: &super::workspace::ModelRoutine) -> bool {
        self.keeps_app(&row.app_guid)
    }

    /// Every kept edge, in emission order: every edge when [`Coverage::Complete`], the
    /// primary app's callers' only when cut.
    #[must_use]
    pub fn kept_edges(&self) -> &[CallEdge] {
        &self.edges
    }

    /// Drops the edges `dead` names.
    pub(crate) fn drop_edges(&mut self, dead: impl Fn(&CallEdge) -> bool) {
        self.edges.retain(|e| !dead(e));
    }

    /// Every edge of the resolution, only when the store keeps them all.
    #[must_use]
    pub fn all_edges(&self) -> Option<&[CallEdge]> {
        matches!(self.coverage, Coverage::Complete).then_some(&self.edges[..])
    }

    /// The split of a complete cross-app store (#160 step 4): the cut store, with
    /// [`Coverage::Cut`] at `primary_app_guid`, keeping the edges whose CALLER ROW (`from_ix`
    /// into `routines`) it keeps ([`Self::keeps`], the role rule), and the other edges (the
    /// dependency code's), each half in emission order. One rule decides both the split and
    /// every later `keeps` answer, so a kept caller never loses its edges (a routine id shared
    /// across apps included). Every side table stays with the cut store.
    ///
    /// # Panics
    /// When the store is cut already.
    pub(crate) fn cut(
        self,
        primary_app_guid: &str,
        routines: &[super::workspace::ModelRoutine],
    ) -> (ResolvedCalls, Vec<CallEdge>) {
        assert_eq!(self.coverage, Coverage::Complete, "a store is cut once");
        let ResolvedCalls {
            edges,
            coverage: _,
            upgraded_bindings,
            diagnostics,
            external_targets,
            background_starts,
            loaded_only_tables,
            platform_sites,
            configured,
            expression_called,
            surely_shown,
            temporary_operations,
            dependencies_left_out,
            needed_app_loaded,
            shared_bases,
        } = self;
        // Mutable: its fields are filled after the split, which asks it `keeps`.
        let mut cut = ResolvedCalls::new(
            Vec::new(),
            Coverage::Cut {
                primary_app_guid: primary_app_guid.to_string(),
            },
        );
        let (primary, dependency): (Vec<CallEdge>, Vec<CallEdge>) = edges
            .into_iter()
            .partition(|e| cut.keeps(&routines[e.from_ix.get()]));
        cut.edges = primary;
        cut.upgraded_bindings = upgraded_bindings;
        cut.diagnostics = diagnostics;
        cut.external_targets = external_targets;
        cut.background_starts = background_starts;
        cut.loaded_only_tables = loaded_only_tables;
        cut.platform_sites = platform_sites;
        cut.configured = configured;
        cut.expression_called = expression_called;
        cut.surely_shown = surely_shown;
        cut.temporary_operations = temporary_operations;
        cut.dependencies_left_out = dependencies_left_out;
        cut.needed_app_loaded = needed_app_loaded;
        cut.shared_bases = shared_bases;
        (cut, dependency)
    }

    /// Every field, borrowed ([`CallsParts`]).
    pub(crate) fn parts(&self) -> CallsParts<'_> {
        let ResolvedCalls {
            edges,
            coverage,
            upgraded_bindings,
            diagnostics,
            external_targets,
            background_starts,
            loaded_only_tables,
            platform_sites,
            configured,
            expression_called,
            surely_shown,
            temporary_operations,
            dependencies_left_out,
            needed_app_loaded,
            shared_bases,
        } = self;
        CallsParts {
            edges,
            coverage,
            upgraded_bindings,
            diagnostics,
            external_targets,
            background_starts,
            loaded_only_tables,
            platform_sites,
            configured,
            expression_called,
            surely_shown,
            temporary_operations,
            dependencies_left_out: *dependencies_left_out,
            needed_app_loaded: *needed_app_loaded,
            shared_bases,
        }
    }

    /// The edges, to mutate (tests that state a precondition by assignment; `pub` only for
    /// an integration test, tests/gap). A complete store only: a cut store is never edited,
    /// so its edges always match the rule that split them.
    ///
    /// # Panics
    /// On a cut store.
    #[doc(hidden)]
    pub fn edges_mut(&mut self) -> &mut Vec<CallEdge> {
        assert_eq!(
            self.coverage,
            Coverage::Complete,
            "a cut store is never edited"
        );
        &mut self.edges
    }
}

/// ENG-704: a call of which it is not decided which of several routines it runs ([`OpenChoice::Other`]):
/// neither one whose arguments the build decides, nor one behind an interface.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UndecidedCall {
    pub from: Box<str>,
    /// Its call site id.
    pub site: Box<str>,
    /// The candidates that the model holds, never none. One alone: the other is a method of the platform, or
    /// in no loaded app.
    pub ids: Vec<Box<str>>,
}

/// ENG-137: the call sites the resolver classified as platform methods: a
/// `Resolution::Builtin` edge and no edge with a target (a site some edge
/// gives a routine may run that routine, so its name decides nothing). The one
/// source of `param_guard::SiteCallees::Platform`: a site is a platform method
/// only when the resolver said so, never by its name. A resolution, so it is
/// kept beside the calls, never on the per-file body rows.
#[derive(Debug, Default)]
pub struct PlatformSites {
    platform: crate::fxhash::FxHashSet<Box<str>>,
    /// ENG-1243: [`Self::build_chooses`].
    by_build: crate::fxhash::FxHashSet<Box<str>>,
    /// ENG-1243: [`Self::may_run_by_build`].
    of_several: crate::fxhash::FxHashSet<Box<str>>,
    /// ENG-1243: [`Self::chosen`].
    chosen: Vec<(Box<str>, Vec<Box<str>>)>,
    /// ENG-1227: whether each of `chosen`, in its order, is a table event.
    chosen_events: Vec<bool>,
    /// ENG-704: [`Self::undecided`].
    undecided: Vec<UndecidedCall>,
    /// ENG-1227: [`Self::only_opened`], by caller and callee.
    opened: std::collections::BTreeSet<(String, String)>,
    /// ENG-1227: [`Self::opened_subscribers`], by operation.
    opened_events: std::collections::BTreeMap<String, Vec<String>>,
    /// ENG-1303: [`Self::enum_is_shared`].
    shared_enums: crate::fxhash::FxHashSet<Box<str>>,
}

impl PlatformSites {
    pub(super) fn set_shared_enums(&mut self, names: crate::fxhash::FxHashSet<Box<str>>) {
        self.shared_enums = names;
    }

    /// ENG-1303: whether `name` (folded, without its namespace) is the name of more than one loaded
    /// enum, or of an enum and one of AL's own option types: the name alone doesn't say which.
    pub fn enum_is_shared(&self, name: &str) -> bool {
        self.shared_enums.contains(name)
    }

    /// ENG-1227: with the handovers `opened` (caller, callee) that lost their certain target. One that
    /// another of `edges` makes for certain is left out.
    #[must_use]
    pub(super) fn with_opened(
        mut self,
        opened: impl IntoIterator<Item = (String, String)>,
        opened_events: std::collections::BTreeMap<String, Vec<String>>,
        edges: &[CallEdge],
    ) -> Self {
        self.opened = opened.into_iter().collect();
        self.opened_events = opened_events;
        for e in edges {
            match &e.target {
                CallTarget::One(to) => {
                    self.opened.remove(&(e.from.clone(), to.clone()));
                }
                CallTarget::OneOf { .. } | CallTarget::NotKnown => {}
            }
        }
        self
    }

    /// ENG-1227: the table-event subscribers whose edge from the record operation `op` was opened, where that
    /// is all that is open there. Empty for every other operation.
    #[must_use]
    pub fn opened_subscribers(&self, op: &str) -> &[String] {
        self.opened_events.get(op).map_or(&[], Vec::as_slice)
    }

    /// ENG-1227: whether `from` runs `to` only by handing over a record that some build takes as a copy.
    /// The impact graph keeps that step, because `to` does run: a walk over it that asks what `to` does to
    /// the database asks this too.
    #[must_use]
    pub fn only_opened(&self, from: &str, to: &str) -> bool {
        !self.opened.is_empty() && self.opened.contains(&(from.to_string(), to.to_string()))
    }

    /// The platform-method sites among `edges`.
    pub fn of<'e>(edges: impl IntoIterator<Item = &'e CallEdge> + Clone) -> Self {
        let targeted: crate::fxhash::FxHashSet<&str> = edges
            .clone()
            .into_iter()
            // ENG-691: a platform event's subscriber, keyed by the builtin's own call site, is
            // no target of the call: the builtin stays a platform method.
            .filter(|e| e.dispatch_kind != DispatchKind::PlatformEvent)
            .filter(|e| match &e.target {
                CallTarget::One(_) => true,
                // Its site has no `Builtin` edge beside it, so it is no platform method either way.
                CallTarget::OneOf { .. } | CallTarget::NotKnown => false,
            })
            .map(|e| e.callsite_id.as_str())
            .collect();
        let mut by_build = crate::fxhash::FxHashSet::default();
        let mut of_several = crate::fxhash::FxHashSet::default();
        let mut chosen = Vec::new();
        let mut chosen_events = Vec::new();
        let mut undecided = Vec::new();
        for e in edges.clone() {
            match &e.target {
                CallTarget::OneOf {
                    ids,
                    why: OpenChoice::OverloadByBuild,
                } => {
                    by_build.insert(Box::from(e.callsite_id.as_str()));
                    let ids: Vec<Box<str>> = ids.iter().map(|id| Box::from(id.as_str())).collect();
                    of_several.extend(ids.iter().cloned());
                    chosen.push((Box::from(e.from.as_str()), ids));
                    chosen_events.push(e.dispatch_kind == DispatchKind::TableEvent);
                }
                CallTarget::OneOf {
                    ids,
                    why: OpenChoice::Other,
                } => {
                    if !ids.is_empty() {
                        undecided.push(UndecidedCall {
                            from: Box::from(e.from.as_str()),
                            site: Box::from(e.callsite_id.as_str()),
                            ids: ids.iter().map(|id| Box::from(id.as_str())).collect(),
                        });
                    }
                }
                CallTarget::One(_) | CallTarget::NotKnown => {}
            }
        }
        let platform = edges
            .into_iter()
            .filter(|e| {
                e.resolution == Resolution::Builtin && !targeted.contains(e.callsite_id.as_str())
            })
            .map(|e| Box::from(e.callsite_id.as_str()))
            .collect();
        Self {
            platform,
            by_build,
            of_several,
            chosen,
            chosen_events,
            undecided,
            opened: Default::default(),
            opened_events: Default::default(),
            shared_enums: Default::default(),
        }
    }

    /// ENG-1243: the caller and the overloads of each such call, in every app: a cross-app model keeps
    /// no edge of a call in dependency code.
    pub fn chosen(&self) -> Vec<(&str, Vec<&str>)> {
        (self.chosen.iter())
            .map(|(from, ids)| (&**from, ids.iter().map(|id| &**id).collect()))
            .collect()
    }

    /// ENG-1227: for each of [`Self::chosen`], in its order, whether a table event runs it, not a call.
    pub fn chosen_events(&self) -> &[bool] {
        &self.chosen_events
    }

    /// ENG-704: each [`UndecidedCall`], in every app.
    pub fn undecided(&self) -> &[UndecidedCall] {
        &self.undecided
    }

    /// Whether `site` (a call site id) is a platform method.
    pub fn contains(&self, site: &str) -> bool {
        self.platform.contains(site)
    }

    /// ENG-1243: whether the build chooses the overload that the call `site` runs. Such a site is not
    /// decided, also when another edge gives it a certain target: an interface call runs one implementer
    /// or the other.
    pub fn build_chooses(&self, site: &str) -> bool {
        self.by_build.contains(site)
    }

    /// ENG-1243: whether such a call may run `routine` (an internal routine id): then it has a caller
    /// that no edge names.
    pub fn may_run_by_build(&self, routine: &str) -> bool {
        self.of_several.contains(routine)
    }

    /// The platform sites, the ones of [`Self::build_chooses`] and the routines of
    /// [`Self::may_run_by_build`], each sorted (a model fingerprint's view).
    pub fn sorted(&self) -> [Vec<&str>; 3] {
        [&self.platform, &self.by_build, &self.of_several].map(|sites| {
            let mut v: Vec<&str> = sites.iter().map(|s| &**s).collect();
            v.sort_unstable();
            v
        })
    }

    /// What [`Self::only_opened`], [`Self::opened_subscribers`] and [`Self::undecided`] answer from (for the
    /// same view).
    pub fn all_opened(&self) -> impl std::fmt::Debug + use<> {
        let mut undecided = self.undecided.clone();
        undecided.sort_unstable();
        (self.opened.clone(), self.opened_events.clone(), undecided)
    }
}

/// ENG-1243: for each routine, those it runs in some build only, at any depth: up from the calls whose
/// overload the build chooses. `chosen` is the caller and the overloads of each such call, `callers` the
/// callers of a routine by the calls that are certain. What such an overload runs in every build is not
/// listed again.
pub fn runs_by_build<'a>(
    chosen: &[(&'a str, Vec<&'a str>)],
    callers: impl Fn(&str) -> Vec<&'a str>,
) -> HashMap<&'a str, HashSet<&'a str>> {
    let mut out: HashMap<&str, HashSet<&str>> = HashMap::new();
    // What an overload runs in some build only, its possible callers run too.
    let mut possible: HashMap<&str, Vec<&str>> = HashMap::new();
    for (from, ids) in chosen {
        for id in ids {
            possible.entry(id).or_default().push(from);
        }
    }
    for (from, ids) in chosen {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut stack = vec![*from];
        while let Some(routine) = stack.pop() {
            if seen.insert(routine) {
                out.entry(routine).or_default().extend(ids);
                stack.extend(callers(routine));
                stack.extend(possible.get(routine).into_iter().flatten());
            }
        }
    }
    out
}

/// What a background start starts (`StartSession`, `Session.StartSession`,
/// `TaskScheduler.CreateTask`, `CurrPage.EnqueueBackgroundTask`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundStart {
    /// The started codeunit.
    pub codeunit: StartedCodeunit,
    /// `TaskScheduler.CreateTask`'s failure codeunit; `None` when absent or
    /// `0` (no failure codeunit).
    pub on_failure: Option<StartedCodeunit>,
}

/// One codeunit argument of a background start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartedCodeunit {
    /// A literal codeunit (`Codeunit::X`, `Codeunit::"X"`, `50100`): its
    /// display, `Codeunit <name>` with the declared name when the program
    /// engine resolved it, else as written.
    Literal(String),
    /// Not a literal: the codeunit is decided at run time.
    RunTime,
}

impl StartedCodeunit {
    fn phrase(&self) -> &str {
        match self {
            StartedCodeunit::Literal(d) => d,
            StartedCodeunit::RunTime => "a codeunit decided at run time",
        }
    }
}

impl BackgroundStart {
    /// The start's target in words: `Codeunit X`, or `a codeunit decided at
    /// run time`, then `, on failure Codeunit F` for a failure codeunit.
    #[must_use]
    pub fn phrase(&self) -> String {
        match &self.on_failure {
            None => self.codeunit.phrase().to_string(),
            Some(f) => format!("{}, on failure {}", self.codeunit.phrase(), f.phrase()),
        }
    }
}

/// Map an object-run objectKind to its dispatch kind.
pub(crate) fn object_run_dispatch_kind(object_kind: &str) -> DispatchKind {
    match object_kind {
        "Page" => DispatchKind::PageRun,
        "Report" => DispatchKind::ReportRun,
        _ => DispatchKind::CodeunitRun,
    }
}

// ---------------------------------------------------------------------------
// Upgraded-binding side table (the `upgradeBindings` mutation, captured out of
// band because the model's PCallArgumentBinding does not carry the upgrade
// fields). Moved from `program::model::calls` in engine-switch S9.4.
// ---------------------------------------------------------------------------

/// Per-callsite upgraded bindings. `upgraded` guards `upgrade_bindings` so it
/// runs EXACTLY once per callsite (reproducing al-sem's double-upgrade guard).
pub(crate) struct BindingState {
    pub(crate) bindings: Vec<UpgradedBinding>,
}

/// Derive the INITIAL bindingResolution for a callsite's bindings, matching
/// al-sem's `intraprocedural-body.ts` construction:
///   - non-identifier arg (sourceKind "expression") → "non-record-arg"
///   - identifier bound to a record variable → "unresolved-callee" (upgradable)
///   - the object's implicit `Rec`/`xRec` ("implicit-rec") → "unresolved-callee"
///     (#272: it binds like a declared record; it has no record-variable id, its
///     table comes from the object)
///   - any other identifier (param / unknown) → "non-record-arg"
///
/// `calleeParameterIsVar` starts `false` (upgraded later).
pub(crate) fn initial_binding_state(
    call_site: &crate::program::body::features::PCallSite,
) -> BindingState {
    let bindings = call_site
        .argument_bindings
        .iter()
        .map(|b| {
            let resolution = if b.source_kind == "expression" {
                "non-record-arg"
            } else if b.source_record_variable_id.is_some() || b.source_kind == "implicit-rec" {
                "unresolved-callee"
            } else {
                "non-record-arg"
            };
            UpgradedBinding {
                parameter_index: b.parameter_index,
                callee_parameter_is_var: false,
                binding_resolution: resolution.to_string(),
            }
        })
        .collect();
    BindingState { bindings }
}

/// Upgrade a callsite's bindings with callee-side var-ness once the callee is
/// known. Sets `bindingResolution = "resolved"` + `calleeParameterIsVar` for any
/// binding not already "non-record-arg". Returns a diagnostic on double-upgrade
/// (and skips), reproducing al-sem's non-idempotence guard.
pub(crate) fn upgrade_bindings(
    state: &mut BindingState,
    callee: &super::workspace::ModelRoutine,
    callsite_id: &str,
) -> Option<Diagnostic> {
    upgrade_bindings_with(
        state,
        |i| callee.parameters.get(i).map(|p| p.is_var),
        callsite_id,
    )
}

/// [`upgrade_bindings`] from the callee's per-parameter `var` flags alone
/// (`None` past its last parameter), for a callee with no model routine (a
/// dependency routine, B3 adapter).
pub(crate) fn upgrade_bindings_with(
    state: &mut BindingState,
    param_is_var: impl Fn(usize) -> Option<bool>,
    callsite_id: &str,
) -> Option<Diagnostic> {
    for b in &state.bindings {
        if b.binding_resolution == "resolved" || b.binding_resolution == "ambiguous" {
            return Some(Diagnostic {
                severity: "warning".to_string(),
                stage: "resolve".to_string(),
                message: format!(
                    "call-resolver: argumentBindings for callsite {callsite_id} already upgraded (double-upgrade); skipping re-entrant resolution"
                ),
            });
        }
    }
    for (i, b) in state.bindings.iter_mut().enumerate() {
        if b.binding_resolution == "non-record-arg" {
            continue;
        }
        let Some(is_var) = param_is_var(i) else {
            continue; // arity mismatch — leave defaults
        };
        b.callee_parameter_is_var = is_var;
        b.binding_resolution = "resolved".to_string();
    }
    None
}

/// Mark all record-arg bindings "ambiguous" (leave "non-record-arg" untouched).
pub(crate) fn mark_bindings_ambiguous(state: &mut BindingState) {
    for b in &mut state.bindings {
        if b.binding_resolution == "non-record-arg" {
            continue;
        }
        b.binding_resolution = "ambiguous".to_string();
    }
}

#[cfg(test)]
mod target_reader_tests {
    //! ENG-1243: product code reads a [`super::CallTarget`] by naming its three cases, so a new reader
    //! can't pass over `OneOf` unseen. The compiler does not refuse a `_` arm or an `if let`: this does.

    /// The index after the bracket that closes the one at `open`.
    fn after_group(code: &str, open: usize) -> usize {
        let mut depth = 0;
        for (i, c) in code[open..].char_indices() {
            depth += i32::from("({[".contains(c)) - i32::from(")}]".contains(c));
            if depth == 0 {
                return open + i + 1;
            }
        }
        code.len()
    }

    /// The `{` of the block that holds `at`.
    fn block_of(code: &str, at: usize) -> Option<usize> {
        let mut depth = 0;
        for (i, c) in code[..at].char_indices().rev() {
            depth += i32::from(c == '}') - i32::from(c == '{');
            if depth < 0 {
                return Some(i);
            }
        }
        None
    }

    /// Whether an arm of the `match` block at `open` takes any value: a name or `_`, alone or inside
    /// another pattern (`Some(_)`).
    fn has_catch_all(code: &str, open: usize) -> bool {
        let block = &code[open + 1..after_group(code, open).saturating_sub(1)];
        let mut at = 0;
        while let Some(arrow) = block[at..].find("=>").map(|n| at + n) {
            let head = &block[at..arrow];
            let pattern = head.split(" if ").next().unwrap_or(head);
            let any = |n: &str| n.starts_with(|c: char| c == '_' || c.is_lowercase());
            let mut others = (pattern.split('|')).filter(|p| !p.contains("CallTarget::"));
            if others.any(|p| {
                let mut names = p.split(|c: char| !(c.is_alphanumeric() || "_:".contains(c)));
                names.any(|n| any(n) && !n.contains("::"))
            }) {
                return true;
            }
            // The arm's value ends at its own block or at the next comma outside brackets.
            at = arrow + 2;
            at += block[at..].len() - block[at..].trim_start().len();
            if block[at..].starts_with('{') {
                at = after_group(block, at);
                continue;
            }
            while let Some(c) = block[at..].chars().next().filter(|c| *c != ',') {
                let group = "({[".contains(c);
                at = if group {
                    after_group(block, at)
                } else {
                    at + c.len_utf8()
                };
            }
        }
        false
    }

    /// The lines (from 1) of `code` that read a `CallTarget` without naming every case.
    fn short_reads(code: &str) -> Vec<usize> {
        let mut code: String = (code.lines())
            .map(|l| l.split("//").next().unwrap_or("").to_string() + "\n")
            .collect();
        for bracket in ["'('", "')'", "'{'", "'}'", "'['", "']'"] {
            code = code.replace(bracket, "'.'");
        }
        let line_of = |at: usize| code[..at].matches('\n').count() + 1;
        let mut out = std::collections::BTreeSet::new();
        for (at, m) in code.match_indices("matches!(") {
            let end = after_group(&code, at + m.len() - 1);
            if code[at..end].contains("CallTarget::") {
                out.insert(line_of(at));
            }
        }
        for (i, line) in code.lines().enumerate() {
            let import = line.trim_start().starts_with("use ") && line.contains("CallTarget::");
            let compared = ["== CallTarget::", "!= CallTarget::", "CallTarget as "];
            if import || compared.iter().any(|w| line.contains(w)) {
                out.insert(i + 1);
            }
        }
        for (at, m) in code.match_indices("CallTarget::") {
            let rest = code[at + m.len()..].trim_start_matches(|c: char| c.is_alphanumeric());
            let open = code.len() - rest.trim_start().len();
            let after = if rest.trim_start().starts_with(['(', '{']) {
                after_group(&code, open)
            } else {
                open
            };
            // What follows a pattern, once the patterns around it are closed.
            let next =
                code[after..].trim_start_matches(|c: char| c.is_whitespace() || ")},.".contains(c));
            if next.starts_with("= ") {
                out.insert(line_of(at));
            } else if ["=>", "| ", "if "].iter().any(|t| next.starts_with(t)) {
                let mut block = block_of(&code, at);
                while let Some(b) = block.filter(|b| {
                    code[after_group(&code, *b)..]
                        .trim_start()
                        .starts_with("=>")
                }) {
                    block = block_of(&code, b);
                }
                if let Some(b) = block.filter(|b| has_catch_all(&code, *b)) {
                    out.insert(line_of(b));
                }
            }
        }
        out.into_iter().collect()
    }

    /// `text` with its test modules blank, so that line numbers stay.
    fn product_of(text: &str) -> String {
        let (mut out, mut in_tests, mut test_next) = (String::new(), false, false);
        for l in text.lines() {
            in_tests |= test_next && l.starts_with("mod ") && l.ends_with('{');
            test_next = l == "#[cfg(test)]";
            if !in_tests {
                out.push_str(l);
            }
            out.push('\n');
            in_tests &= l != "}";
        }
        out
    }

    #[test]
    fn a_short_read_is_seen() {
        for bad in [
            "if let CallTarget::One(to) = &e.target {",
            "let CallTarget::One(to) = &e.target else {",
            "let Some(CallTarget::One(to)) = x else {",
            "matches!(e.target, CallTarget::One(_))",
            "matches!(\n    e.target(),\n    CallTarget::One(_)\n)",
            "if e.target == CallTarget::NotKnown {",
            "use CallTarget::*;",
            "use super::calls::CallTarget::One;",
            "matches!(e.kind, Kind::A) && matches!(e.target, CallTarget::One(_))",
            "let CallEdge {\n    target: CallTarget::One(to),\n    ..\n} = e else {",
            "match &e.target {\n    CallTarget::One(to) => to,\n    _ => return,\n}",
            "match edge.map(|e| &e.target) {\n    Some(CallTarget::One(to)) => to,\n    Some(_) | None => return,\n}",
            "match &e.target {\n    CallTarget::One(to) => to,\n    CallTarget::OneOf { .. } | _ => return,\n}",
            "match (a, &e.target) {\n    (A::B, CallTarget::One(to)) => to,\n    (_, _) => return,\n}",
            "match edges\n    .iter()\n    .map(|e| &e.target)\n{\n    Some(CallTarget::One(to)) => f(to, 1),\n    _ => 2,\n}",
            "match &e.target {\n    CallTarget::One(to) => {\n        to\n    }\n    other => return,\n}",
        ] {
            assert_eq!(short_reads(bad).len(), 1, "{bad}");
        }
        for good in [
            "e.target = CallTarget::One(to);",
            "let target = CallTarget::One(to);",
            "matches!(e.kind, Kind::A) && f(CallTarget::NotKnown)",
            "match &e.target {\n    CallTarget::One(to) => match to {\n        _ => 1,\n    },\n    \
             CallTarget::OneOf { .. } | CallTarget::NotKnown => 2,\n}",
        ] {
            assert_eq!(short_reads(good), Vec::<usize>::new(), "{good}");
        }
    }

    #[test]
    fn every_product_reader_names_all_three_cases() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).expect("a readable src dir") {
                let p = e.expect("a dir entry").path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        let (mut readers, mut hits) = (0, Vec::new());
        for f in files {
            if f.to_string_lossy().ends_with("_tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&f).expect("a readable source");
            let product = product_of(&text);
            readers +=
                usize::from(product.contains("CallTarget::One(") && !f.ends_with("calls.rs"));
            let short = short_reads(&product).into_iter();
            hits.extend(short.map(|l| format!("{}:{l}", f.display())));
        }
        assert!(
            readers > 20,
            "precondition: the walk found the readers: {readers}"
        );
        assert!(hits.is_empty(), "\n{}", hits.join("\n"));
    }
}

#[cfg(test)]
mod coverage_tests {
    //! ENG-835: a complete and a cut store, read as production reads them: `keeps`,
    //! `kept_edges`, `all_edges` and the detectors' `SiteEdges`.
    use super::*;
    use crate::engine::l5::detector_context::{SiteEdge, SiteEdges};
    use crate::engine::l5::test_support::{call_site, routine};
    use crate::program::model::ix::RoutineIx;
    use crate::program::model::workspace::ModelRoutine;
    use std::sync::Arc;

    const PRIMARY: &str = "aaaa0000-0000-0000-0000-00000000000a";
    const DEP: &str = "bbbb0000-0000-0000-0000-00000000000b";

    /// One row per `(id, app, call sites)`.
    fn rows_of(spec: &[(&str, &str, &[&str])]) -> Vec<ModelRoutine> {
        spec.iter()
            .map(|(id, guid, sites)| {
                let mut r = routine(id, "procedure");
                r.app_guid = guid.to_string();
                r.call_sites = sites
                    .iter()
                    .map(|s| call_site(s, "X", Vec::new()))
                    .collect();
                r
            })
            .collect()
    }

    /// Rows: 0 primary `P`, 1 dependency `D`, 2 primary `E` (no edge).
    fn rows() -> Vec<ModelRoutine> {
        rows_of(&[
            ("P", PRIMARY, &["P/cs0", "P/cs1"]),
            ("D", DEP, &["D/cs0", "D/cs9"]),
            ("E", PRIMARY, &["E/cs0"]),
        ])
    }

    /// What `SiteEdges` answers for site `cs` of row `ix`: the edge's target, `"none"` or
    /// `"not kept"`.
    fn answer(s: &ResolvedCalls, r: &[ModelRoutine], ix: usize, cs: &str) -> String {
        let se = SiteEdges::of(Arc::new(s.clone()), r);
        let site = r[ix]
            .call_sites
            .iter()
            .find(|c| c.id == cs)
            .expect("precondition: the row holds the site");
        match se.get(&r[ix], site) {
            SiteEdge::Edge(e) => e.one().unwrap_or_default().to_string(),
            SiteEdge::None => "none".into(),
            SiteEdge::NotKept => "not kept".into(),
            SiteEdge::ByBuild => "by build".into(),
        }
    }

    fn edge(ix: usize, from: &str, cs: &str, op: &str, to: &str) -> CallEdge {
        let mut e = CallEdge::base(RoutineIx(ix as u32), from, cs, op);
        e.set_one(to);
        e
    }

    fn edges() -> Vec<CallEdge> {
        vec![
            edge(0, "P", "P/cs0", "P/cs0", "X1"),
            edge(1, "D", "D/cs0", "D/cs0", "X2"),
            edge(0, "P", "P/cs0", "P/cs0", "X3"),
            edge(0, "P", "P/cs1", "P/op1", "X4"),
        ]
    }

    fn cut() -> (ResolvedCalls, Vec<CallEdge>) {
        // The guid in another case: the role rule ignores case.
        ResolvedCalls::new(edges(), Coverage::Complete).cut(&PRIMARY.to_uppercase(), &rows())
    }

    #[test]
    fn a_complete_store_answers_every_caller() {
        let r = rows();
        let s = ResolvedCalls::new(edges(), Coverage::Complete);
        assert!(!s.is_cut());
        assert!(r.iter().all(|row| s.keeps(row)));
        assert_eq!(s.all_edges().map(<[CallEdge]>::len), Some(4));
        assert_eq!(s.kept_edges().len(), 4);
        assert_eq!(answer(&s, &r, 0, "P/cs0"), "X1");
        assert_eq!(answer(&s, &r, 1, "D/cs0"), "X2");
        assert_eq!(answer(&s, &r, 2, "E/cs0"), "none");
    }

    /// The NotKept rule: a dependency row's site answers NotKept in a cut store, never
    /// `None` ("calls nothing"); a primary row's answer is the complete store's.
    #[test]
    fn a_cut_store_answers_not_kept_for_a_dependency_caller() {
        let r = rows();
        let (s, dep) = cut();
        assert!(s.is_cut());
        assert!(
            s.all_edges().is_none(),
            "a cut store has no all-edges answer"
        );
        assert_eq!(s.kept_edges().len(), 3);
        assert_eq!(dep.len(), 1);
        assert_eq!(answer(&s, &r, 1, "D/cs0"), "not kept");
        // A site of the dependency row with no edge at all: still NotKept, not None.
        assert_eq!(answer(&s, &r, 1, "D/cs9"), "not kept");
        assert_eq!(answer(&s, &r, 0, "P/cs0"), "X1");
        assert_eq!(answer(&s, &r, 2, "E/cs0"), "none");
        assert!(s.keeps(&r[0]) && !s.keeps(&r[1]));
        // The cut was made at the uppercase spelling; PRIMARY is lowercase.
        assert!(s.keeps_app(PRIMARY));
    }

    /// One rule for the split and `keeps`: a primary row and a dependency row share an id
    /// (stated by assignment). The split goes by each edge's caller ROW, so the primary row
    /// keeps its edge and the dependency row's moves out; an id-keyed split would move both.
    #[test]
    fn a_cross_role_id_collision_splits_by_row() {
        let r = rows_of(&[("S", PRIMARY, &["S/cs0"]), ("S", DEP, &["S/cs1"])]);
        let (s, dep) = ResolvedCalls::new(
            vec![
                edge(0, "S", "S/cs0", "S/cs0", "PRIM"),
                edge(1, "S", "S/cs1", "S/cs1", "DEPT"),
            ],
            Coverage::Complete,
        )
        .cut(PRIMARY, &r);
        let tos = |es: &[CallEdge]| -> Vec<String> {
            es.iter()
                .filter_map(|e| e.one().map(str::to_string))
                .collect()
        };
        assert_eq!(tos(s.kept_edges()), vec!["PRIM".to_string()]);
        assert_eq!(tos(&dep), vec!["DEPT".to_string()]);
        assert_eq!(answer(&s, &r, 0, "S/cs0"), "PRIM");
        assert_eq!(answer(&s, &r, 1, "S/cs1"), "not kept");
    }

    /// ENG-762: the configured sites stay whole across the cut. The dependency caller's edges
    /// move out, but its arm site (stated here by assignment) stays configured: the relation
    /// is built over the dependency half with the cut store's set, and Base App's dispatcher
    /// is dependency code.
    #[test]
    fn a_cut_store_keeps_a_dependency_callers_configured_site() {
        use crate::program::impact_graph::configured_dispatch::SiteKey;
        let mut sites = ConfiguredSites::default();
        for (routine, site) in [("P", "P/cs0"), ("D", "D/cs0")] {
            sites
                .sites
                .entry(routine.into())
                .or_default()
                .insert(SiteKey::Call(site.into()), (0, "PostCode()".into()));
        }
        let mut whole = ResolvedCalls::new(edges(), Coverage::Complete);
        whole.configured = Arc::new(sites);
        let r = rows();
        let (s, dep) = whole.cut(PRIMARY, &r);
        assert!(!s.keeps(&r[1]), "precondition: D is not kept");
        assert_eq!(dep[0].callsite_id, "D/cs0", "precondition: its edge is out");
        assert!(s.configured.arm("D", "D/cs0").is_some());
        assert!(s.configured.arm("P", "P/cs0").is_some());
    }

    /// A store's coverage takes part in its equality-relevant parts (the session compare and
    /// fingerprint read `parts`).
    #[test]
    fn parts_carry_the_coverage() {
        let (s, _) = cut();
        let p = s.parts();
        assert!(matches!(p.coverage, Coverage::Cut { .. }));
        assert_eq!(p.edges.len(), 3);
    }

    #[test]
    #[should_panic(expected = "a cut store is never edited")]
    fn edges_mut_refuses_a_cut_store() {
        let (mut s, _) = cut();
        let _ = s.edges_mut();
    }
}
