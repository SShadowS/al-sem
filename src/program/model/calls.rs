//! The call-resolution SHAPE the detector model carries: edges, upgraded argument
//! bindings, diagnostics, declared dependencies.
//!
//! Moved verbatim out of `program::model::calls` in engine-switch S2b.2: the
//! model ([`super::workspace::Model::calls`]) holds a [`ResolvedCalls`], and
//! the program engine fills it (`program_calls`, the B3 adapter). The legacy L3
//! resolver that also produced this shape was deleted in S9.6.

use super::taxonomy::{DispatchKind, Resolution};
use std::collections::HashMap;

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

/// A resolved (or unresolved) call edge. Ids are INTERNAL until projected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEdge {
    pub from: String,
    /// The row of `from` that emitted this edge (#160 step 11b §4.3): rows that
    /// share one string id tell their edges apart by it.
    pub from_ix: super::ix::RoutineIx,
    pub to: Option<String>,
    pub callsite_id: String,
    pub operation_id: String,
    pub dispatch_kind: DispatchKind,
    pub resolution: Resolution,
    /// candidates (internal routine ids), for ambiguous / member-not-found.
    pub candidates: Option<Vec<String>>,
    pub external_type_ref: Option<ExternalTypeRef>,
    /// method-dispatch receiver's declared type.
    pub receiver_type: Option<String>,
    pub dispatch_meta: Option<DispatchMeta>,
    /// For `FrameworkMethodNotInCatalog` unknown edges: the `"Kind::method_lc"`
    /// detail string that identifies the catalog gap. `None` on all other edges.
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
    /// The subscription may be skipped: its program route carries a dispatch
    /// condition, or the subscriber exits first thing on a situation the
    /// raising site does not decide (`if Rec.IsTemporary() then exit;` on a
    /// record whose temp state the caller decides, `if not RunTrigger then
    /// exit;` with a computed RunTrigger; `program::table_event_guard`).
    pub conditional: bool,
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
            to: None,
            callsite_id: callsite_id.to_string(),
            operation_id: operation_id.to_string(),
            dispatch_kind: DispatchKind::Unresolved,
            resolution: Resolution::Unknown(UnknownReason::CalleeUnknown),
            candidates: None,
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

/// The full call-resolution result: every edge + the per-callsite upgraded
/// bindings (keyed by internal callsite id) + diagnostics.
#[derive(Clone, Default)]
pub struct ResolvedCalls {
    pub edges: Vec<CallEdge>,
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

/// ENG-137: the call sites the resolver classified as platform methods: a
/// `Resolution::Builtin` edge and no edge with a target (a site some edge
/// gives a routine may run that routine, so its name decides nothing). The one
/// source of `param_guard::SiteCallees::Platform`: a site is a platform method
/// only when the resolver said so, never by its name. A resolution, so it is
/// kept beside the calls, never on the per-file body rows.
#[derive(Debug, Default)]
pub struct PlatformSites(crate::fxhash::FxHashSet<Box<str>>);

impl PlatformSites {
    /// The platform-method sites among `edges`.
    pub fn of<'e>(edges: impl IntoIterator<Item = &'e CallEdge> + Clone) -> Self {
        let targeted: crate::fxhash::FxHashSet<&str> = edges
            .clone()
            .into_iter()
            // ENG-691: a platform event's subscriber, keyed by the builtin's own call site, is
            // no target of the call: the builtin stays a platform method.
            .filter(|e| e.to.is_some() && e.dispatch_kind != DispatchKind::PlatformEvent)
            .map(|e| e.callsite_id.as_str())
            .collect();
        Self(
            edges
                .into_iter()
                .filter(|e| {
                    e.resolution == Resolution::Builtin
                        && !targeted.contains(e.callsite_id.as_str())
                })
                .map(|e| Box::from(e.callsite_id.as_str()))
                .collect(),
        )
    }

    /// Whether `site` (a call site id) is a platform method.
    pub fn contains(&self, site: &str) -> bool {
        self.0.contains(site)
    }

    /// The sites, sorted (a model fingerprint's view).
    pub fn sorted(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.0.iter().map(|s| &**s).collect();
        v.sort_unstable();
        v
    }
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
