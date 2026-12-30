//! 1B.3a Task 3: `resolve_full_program` + self-reported taxonomy'd metric.
//!
//! # Coverage contract
//!
//! Every parsed call/event obligation (each [`CalleeShape`] site in every
//! workspace source routine + every publisher event routine in the program
//! graph) gets a stable [`ObligationId`], tracked INLINE during the single
//! resolution pass in [`resolve_full_program_from_parts`] (an
//! `obligation_id_set` built alongside `classified_edges` — see that
//! function's body). [`resolve_full_program`] resolves each obligation to
//! exactly one classified [`ClassifiedEdge`].
//!
//! The **COVERAGE CONTRACT** is **distinct-id SET equality**:
//!
//! ```text
//! set(obligation_ids) == set(classified_edge.obligation_id)
//! ```
//!
//! [`coverage_holds`] returns `true` iff the two sets are equal.
//! `Unknown`/`HonestDynamic`/`HonestEmpty` edges ARE valid classified edges;
//! they fulfil the coverage contract. Only a silently-absent edge (an
//! obligation that produced no edge at all) violates it.
//!
//! (Historical note, sigfp-and-ambiguous-reclassification plan Task 2: a
//! separate `pub fn obligation_inventory` used to enumerate obligations as a
//! standalone pre-pass — reviewer-confirmed DEAD CODE with zero callers
//! outside its own definition (coverage was, and is, computed by the inline
//! tracking above, never by comparing against that separate enumeration).
//! Its own [`RoutineNodeId`] reconstruction was one of the 5 audited
//! `sig_fp`-hardcoded-`0` sites; since it had no live caller, it was deleted
//! rather than migrated to [`crate::program::sig_fp::source_routine_node_id`].)

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::ObjectKind;
use rayon::prelude::*;

use crate::engine::perf_trace as pt;
use crate::program::build::{DepInput, DepLayer, assemble_program_graph, build_dep_layer_cached};
use crate::program::dep_cache::{DepCache, DepKey};
use crate::program::dep_summary::parse_for_build_reusing;
use crate::program::graph::ProgramGraph;
use crate::program::inputs::WorkspaceInputs;
use crate::program::node::{AppRef, ObjKey, ObjectNodeId, RoutineNodeId};
use crate::program::node_extract::ObjectNode;
use crate::program::profile::{BuildProfile, DependencyBodies};
use crate::program::resolve::abi_check::{
    AbiIntegrity, AbiIntegrityReport, abi_ingestion_integrity, build_raw_abi_index_from_snapshot,
};
use crate::program::resolve::arg_dispatch::{self, ArgDispatchInfo};
use crate::program::resolve::background;
use crate::program::resolve::dataset::{DatasetMode, DatasetRun, dataset_mode};
use crate::program::resolve::decl_surface::DeclSurface;
use crate::program::resolve::edge::{
    CanonicalSpan, Condition, DispatchShape, Edge, EdgeKind, Evidence, EvidenceKind, Histogram,
    OpenBound, OpenWorldReason, Route, RouteTarget, SetCompleteness, SiteId, UnknownReason,
    Witness, callee_fp, classify_obligation, record_trigger_op,
};
use crate::program::resolve::extract::{
    CalleeShape, WithState, extract_sites_for_routine, static_database_reference_target,
};
use crate::program::resolve::index::ResolveIndex;
use crate::program::resolve::member_catalog::{
    DispatchingBuiltin, dispatching_builtin, is_entry_dispatch_builtin,
};
use crate::program::resolve::reads::{GraphReads, IndexReads, SurfaceReads};
use crate::program::resolve::receiver::{
    FrameworkKind, ReceiverType, infer_receiver_type, is_atomic_receiver_token,
};
use crate::program::resolve::resolver::{
    SureArg, emit_event_flow_edges, possible_own_procedures, record_catalog_route,
    resolve_bare_with_args, resolve_implicit_trigger, resolve_member_with_args, resolve_object_run,
    surely_in_namespace, table_procedure_routes,
};
use crate::snapshot::{
    AppId, AppSetSnapshot, AppUnit, DependencySource, ParsedFile, ParsedUnit, SnapshotBuilder,
};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Stable identity of one parsed obligation.
///
/// - **`CallSite`** — mirrors [`SiteId`]: `(caller, span, callee_fp)`.
/// - **`Publisher`** — the publisher routine's node id.
///   One `Publisher` obligation per publisher routine in the graph.
/// - **`TableEvent`** — the platform table events a record op raises
///   ([`EdgeKind::TableEvent`]), keyed like its `CallSite`.
/// - **`Background`** — a static background start's target resolution (F3,
///   [`EdgeKind::BackgroundStart`]): the same `(caller, span, callee_fp)` as
///   the start's own `CallSite` obligation (the catalog call), kept apart so
///   the site has one obligation per edge. Only a site with at least one
///   literal codeunit argument has one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObligationId {
    CallSite {
        caller: RoutineNodeId,
        span: CanonicalSpan,
        callee_fp: u64,
    },
    Publisher(RoutineNodeId),
    Background {
        caller: RoutineNodeId,
        span: CanonicalSpan,
        callee_fp: u64,
    },
    /// The platform table events a record operation raises
    /// ([`EdgeKind::TableEvent`]): the same `(caller, span, callee_fp)` as the
    /// record op's own `CallSite` obligation (its `ImplicitTrigger` edge), kept
    /// apart so the site has one obligation per edge. Only a record op whose
    /// table has a loaded subscriber of one of those events has one.
    TableEvent {
        caller: RoutineNodeId,
        span: CanonicalSpan,
        callee_fp: u64,
    },
    /// ENG-691: the platform events a builtin call raises, and (ENG-837) the page events a page
    /// run raises ([`EdgeKind::PlatformEvent`]): the
    /// same `(caller, span, callee_fp)` as the builtin's own `CallSite` obligation, kept apart so
    /// the site has one obligation per edge. Only a call some loaded app subscribes to the event
    /// of has one.
    PlatformEvent {
        caller: RoutineNodeId,
        span: CanonicalSpan,
        callee_fp: u64,
    },
    /// ENG-691: the handlers a `[Test]` routine runs ([`EdgeKind::TestHandler`]): one per test
    /// that binds a handler, a routine-level obligation like `Publisher`, sited at the first
    /// `HandlerFunctions` argument (`callee_fp` of its text), so it is keyed like a site.
    TestHandler {
        caller: RoutineNodeId,
        span: CanonicalSpan,
        callee_fp: u64,
    },
}

/// Which [`ObligationId`] variant an edge was resolved from (ENG-87): the id's other parts are
/// the edge's own (see [`ClassifiedEdge::obligation_id`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObligationKind {
    CallSite,
    Publisher,
    Background,
    TableEvent,
    PlatformEvent,
    TestHandler,
}

/// A classified edge annotated with the obligation it was resolved from.
///
/// ENG-87: the obligation is stored as its kind only. Every obligation's other parts are the
/// edge's: a site obligation's `(caller, span, callee_fp)` is `edge.site`, a publisher's
/// routine is `edge.from`, so [`Self::obligation_id`] derives the id and an edge cannot carry
/// an obligation that disagrees with it. (It held a full copy, 128 bytes plus the span's file
/// text, on each of CDO's 438,823 retained dependency edges.)
#[derive(Clone)]
pub struct ClassifiedEdge {
    obligation: ObligationKind,
    pub edge: Edge,
    /// #160 step 10 (§4.2): the call site's key and `fires`, stamped when the
    /// resolution was given a file; `None` for publisher edges and the LSP's
    /// unstamped path.
    pub site: Option<crate::program::site_key::ProgramSite>,
}

/// The pre-ENG-87 derived form, with the derived id in its old field (sol review): the session's
/// program dump prints edges with `Debug`, and its bytes must not move with the storage.
impl std::fmt::Debug for ClassifiedEdge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClassifiedEdge")
            .field("obligation_id", &self.obligation_id())
            .field("edge", &self.edge)
            .field("site", &self.site)
            .finish()
    }
}

impl ClassifiedEdge {
    /// The edge of a `kind` obligation; the id is derived from `edge` ([`Self::obligation_id`]).
    #[must_use]
    pub fn new(
        kind: ObligationKind,
        edge: Edge,
        site: Option<crate::program::site_key::ProgramSite>,
    ) -> Self {
        ClassifiedEdge {
            obligation: kind,
            edge,
            site,
        }
    }

    /// The obligation this edge was resolved from.
    #[must_use]
    pub fn obligation_kind(&self) -> ObligationKind {
        self.obligation
    }

    /// A site obligation's `(caller, span, callee_fp)`, borrowed from the edge's own site (what
    /// [`Self::obligation_id`] puts in a `CallSite`, `Background`, `TableEvent`,
    /// `PlatformEvent` or `TestHandler` id); `None` for a publisher.
    #[must_use]
    pub fn obligation_site(&self) -> Option<(&RoutineNodeId, &CanonicalSpan, u64)> {
        let s = &self.edge.site;
        (self.obligation != ObligationKind::Publisher).then_some((
            &s.caller,
            &s.span,
            s.callee_fingerprint,
        ))
    }

    /// Whether `id` is this edge's obligation id ([`Self::obligation_id`] `== *id`), without
    /// building one.
    #[must_use]
    pub fn has_obligation(&self, id: &ObligationId) -> bool {
        let at_site = |caller: &RoutineNodeId, span: &CanonicalSpan, fp: u64| {
            let s = &self.edge.site;
            s.callee_fingerprint == fp && s.span == *span && s.caller == *caller
        };
        match (self.obligation, id) {
            (ObligationKind::Publisher, ObligationId::Publisher(p)) => self.edge.from == *p,
            (
                ObligationKind::CallSite,
                ObligationId::CallSite {
                    caller,
                    span,
                    callee_fp,
                },
            )
            | (
                ObligationKind::Background,
                ObligationId::Background {
                    caller,
                    span,
                    callee_fp,
                },
            )
            | (
                ObligationKind::TableEvent,
                ObligationId::TableEvent {
                    caller,
                    span,
                    callee_fp,
                },
            )
            | (
                ObligationKind::PlatformEvent,
                ObligationId::PlatformEvent {
                    caller,
                    span,
                    callee_fp,
                },
            )
            | (
                ObligationKind::TestHandler,
                ObligationId::TestHandler {
                    caller,
                    span,
                    callee_fp,
                },
            ) => at_site(caller, span, *callee_fp),
            _ => false,
        }
    }

    /// The obligation's id: the kind with the edge's own site (or, for a publisher, its
    /// routine).
    #[must_use]
    pub fn obligation_id(&self) -> ObligationId {
        let s = &self.edge.site;
        let site = || (s.caller.clone(), s.span.clone(), s.callee_fingerprint);
        match self.obligation {
            ObligationKind::Publisher => ObligationId::Publisher(self.edge.from.clone()),
            ObligationKind::CallSite => {
                let (caller, span, callee_fp) = site();
                ObligationId::CallSite {
                    caller,
                    span,
                    callee_fp,
                }
            }
            ObligationKind::Background => {
                let (caller, span, callee_fp) = site();
                ObligationId::Background {
                    caller,
                    span,
                    callee_fp,
                }
            }
            ObligationKind::TableEvent => {
                let (caller, span, callee_fp) = site();
                ObligationId::TableEvent {
                    caller,
                    span,
                    callee_fp,
                }
            }
            ObligationKind::PlatformEvent => {
                let (caller, span, callee_fp) = site();
                ObligationId::PlatformEvent {
                    caller,
                    span,
                    callee_fp,
                }
            }
            ObligationKind::TestHandler => {
                let (caller, span, callee_fp) = site();
                ObligationId::TestHandler {
                    caller,
                    span,
                    callee_fp,
                }
            }
        }
    }
}

/// Result of resolving ALL call-site obligations in ONE workspace file —
/// [`resolve_file_obligations`]'s return type. `flagged`/`indeterminate` are
/// this file's contribution to the T0.3 builtin-dispatch audit (see
/// [`FlaggedBuiltinDispatchSite`]/[`IndeterminateBuiltinDispatchSite`]);
/// [`resolve_full_program_from_parts`] aggregates every file's triple and
/// sorts the combined `flagged`/`indeterminate` populations once, after all
/// files have been processed.
///
/// A workspace session retains one per file, BEFORE the whole-program
/// refinement (`close_holder_sites`) rewrites its edges, and clones it into
/// each revision that reuses it (context-server design §6.6).
#[derive(Clone)]
pub(crate) struct FileResolution {
    pub edges: Vec<ClassifiedEdge>,
    pub flagged: Vec<FlaggedBuiltinDispatchSite>,
    pub indeterminate: Vec<IndeterminateBuiltinDispatchSite>,
    /// See [`ProgramReport::site_facts`].
    pub site_facts: Vec<(ObligationId, SiteFacts)>,
    /// The parens-less value reads this file's resolution kept as calls.
    pub parenless: Vec<al_syntax::ir::ExprId>,
    /// ENG-80: the bare calls to a [`BARE_VERDICT_NAMES`] name (and ENG-266: every bare
    /// `Commit`), with what they bind to.
    pub bare_verdicts: Vec<(al_syntax::ir::ExprId, PlatformVerdict)>,
    /// ENG-266: the member calls a reader asks about ([`member_verdict_asked`]: a keyword
    /// run, `CurrPage.EnqueueBackgroundTask`, `Session.LogMessage`, …), with what their
    /// receiver name binds to.
    pub member_verdicts: Vec<(al_syntax::ir::ExprId, PlatformVerdict)>,
    /// ENG-173: the record-operation calls a table procedure of their name may take
    /// ([`RareSiteFacts::table_procedure`]), with whether only it runs
    /// ([`RareSiteFacts::platform_cannot`]). ENG-625: also, with `true`, a parens-less read
    /// that is a field some build declares or the operation (an unresolved call, no operation).
    pub table_procedure: Vec<(al_syntax::ir::ExprId, bool)>,
    /// [`FileBindings::unsure_reads`].
    pub unsure_reads: Vec<al_syntax::ir::ExprId>,
    /// ENG-493: per extension object of the file (its index in the file), the `protected var`s
    /// of the base object it extends, as this resolution read them.
    pub inherited_protected: Vec<(usize, ProtectedVars)>,
    /// ENG-655: per report (extension) dataitem trigger (`(object index, routine index)` in the
    /// file), its implicit record as this resolution bound it ([`DataitemRec`]).
    pub dataitem_rec: Vec<((usize, usize), DataitemRec)>,
}

/// ENG-655: a report (extension) dataitem trigger's implicit record
/// ([`crate::program::resolve::receiver::report_dataitem_rec`]): its table's name (`None` when it
/// does not resolve or is not known: a base known only by its symbols, a name two dataitems take)
/// and its `UseTemporary` (`None` when not known or builds disagree). The body walk types the
/// implicit `Rec` from it, so a `modify(<dataitem>)` trigger's record is the base dataitem's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataitemRec {
    pub table: Option<crate::program::str_pool::SharedStr>,
    pub temporary: Option<bool>,
}

/// An object's `protected var`s, `(name folded, type text)`: [`ObjectNode::protected_vars`].
pub type ProtectedVars = Vec<(
    crate::program::str_pool::SharedStr,
    crate::program::str_pool::SharedStr,
)>;

/// What the resolver decided about one file's call sites that its body walk reads,
/// by expression: the parens-less value reads (`X.M` / `M` without `()`) it kept as
/// calls (the body walk takes these as calls too, so its call sites match the
/// program's edges), and the binding of the calls whose spelling names a platform call
/// some reader asks about (ENG-80, spec §4.1 rule 3; ENG-266): the bare names of
/// [`BARE_VERDICT_NAMES`] and `Commit`, and the member pairs of [`member_verdict_asked`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileBindings {
    pub parenless: HashSet<al_syntax::ir::ExprId>,
    pub bare: HashMap<al_syntax::ir::ExprId, PlatformVerdict>,
    /// ENG-266: the listed member calls (a keyword run, `Session.LogMessage`, …), by the
    /// call's expression, with what their receiver name binds to.
    pub member: HashMap<al_syntax::ir::ExprId, PlatformVerdict>,
    /// ENG-173: a record operation's call a table procedure of its name may take (BC 28.4: the
    /// procedure overloads, or with exactly a platform overload's types hides, the platform
    /// method), with whether only the procedure runs. The body walk makes it an ordinary call
    /// site (and, when only the procedure runs, no record operation), so every reader of call
    /// sites reads it: bindings, the statement tree, the operation order. ENG-625: `true` also
    /// marks a parens-less read that is a field some build declares or the operation.
    pub table_procedure: HashMap<al_syntax::ir::ExprId, bool>,
    /// ENG-1100: a record's member read without parentheses that is no field the resolver knows and
    /// may be a procedure of a table that is not loaded, or loaded too old. It is no call here;
    /// `program::body::checked_key` takes it for one.
    pub unsure_reads: HashSet<al_syntax::ir::ExprId>,
    /// ENG-493: by object index in the file, the base object's `protected var`s an extension
    /// sees (`(name folded, type text)`): the list the resolver's own scope read. The model's
    /// label scope takes them from here, so both read one source.
    pub inherited_protected: HashMap<usize, ProtectedVars>,
    /// ENG-655: by `(object index, routine index)` in the file, a report (extension) dataitem
    /// trigger's implicit record ([`DataitemRec`]).
    pub dataitem_rec: HashMap<(usize, usize), DataitemRec>,
    /// ENG-266: the resolver built these bindings. A listed site with no verdict then reads
    /// [`PlatformVerdict::Undecided`]. `false` for [`FileBindings::default`] (a walk with no
    /// resolution: lib tests, `aldump --l2`'s fallback), where every listed site reads as it
    /// did before ENG-266 and no routine is marked `binding-undecided`.
    pub resolved: bool,
}

impl FileBindings {
    /// No entry to keep: every resolved file keeps its entry (ENG-266), so "no entry"
    /// still means "no resolution" at every lookup.
    pub fn is_empty(&self) -> bool {
        !self.resolved
            && self.parenless.is_empty()
            && self.bare.is_empty()
            && self.member.is_empty()
            && self.table_procedure.is_empty()
            && self.unsure_reads.is_empty()
            && self.inherited_protected.is_empty()
            && self.dataitem_rec.is_empty()
    }

    /// ENG-266: the verdict of a listed bare site (or a `Commit`) at `call`.
    #[must_use]
    pub fn bare_verdict(&self, call: al_syntax::ir::ExprId) -> PlatformVerdict {
        self.verdict_in(&self.bare, call)
    }

    /// ENG-266: the verdict of a listed member site at `call`.
    #[must_use]
    pub fn member_verdict(&self, call: al_syntax::ir::ExprId) -> PlatformVerdict {
        self.verdict_in(&self.member, call)
    }

    /// A resolved file's listed site with no recorded verdict is `Undecided`; with no
    /// resolution at all every listed site reads as the platform, as before ENG-266.
    fn verdict_in(
        &self,
        map: &HashMap<al_syntax::ir::ExprId, PlatformVerdict>,
        call: al_syntax::ir::ExprId,
    ) -> PlatformVerdict {
        match map.get(&call) {
            Some(v) => *v,
            None if self.resolved => PlatformVerdict::Undecided,
            None => PlatformVerdict::Platform,
        }
    }
}

/// [`FileBindings`] by owning app and file (`ParsedFile::virtual_path`).
pub type ParenlessCalls = HashMap<(AppRef, String), FileBindings>;

/// The one list of bare-call names whose binding a reader asks (ENG-266): the names the
/// `Error` rule reads (ENG-80: `Error` itself and the catalog functions rule 2 accepts as
/// a Text argument), and the platform calls the capability, callers', rules and
/// substrate readers recognise by name. A bare `Commit` gets a verdict too (it is its
/// own call shape, `CalleeShape::Commit`).
pub const BARE_VERDICT_NAMES: [&str; 30] = [
    "error",
    "strsubstno",
    "format",
    "getlasterrortext",
    "copystr",
    "uppercase",
    "lowercase",
    "delchr",
    "convertstr",
    "selectstr",
    "padstr",
    "incstr",
    "message",
    "confirm",
    "strmenu",
    "hyperlink",
    "guiallowed",
    "logmessage",
    "startsession",
    "commit",
    "clear",
    "clearall",
    "evaluate",
    "copyarray",
    "uploadintostream",
    "downloadfromstream",
    "upload",
    "download",
    "fielderror",
    "setautocalcfields",
];

/// ENG-266: whether a reader asks the binding of the member call `receiver.method`
/// (both folded): the starts (`CurrPage.EnqueueBackgroundTask`,
/// `TaskScheduler.CreateTask`, `Session.StartSession`), telemetry (`Session.LogMessage`),
/// isolated storage, the keyword runs (`dataset::keyword_run_kind`), `CurrReport.Quit`,
/// `Database.Commit`, the `Dialog` calls the rules read and the `File` dialogs
/// (`ui_events_error::ui_dialog_call`).
#[must_use]
pub fn member_verdict_asked(receiver_lc: &str, method_lc: &str) -> bool {
    match receiver_lc {
        "currpage" => method_lc == "enqueuebackgroundtask",
        "taskscheduler" => method_lc == "createtask",
        "session" => matches!(method_lc, "startsession" | "logmessage"),
        "isolatedstorage" => matches!(
            method_lc,
            "get" | "contains" | "set" | "setencrypted" | "delete"
        ),
        "currreport" => method_lc == "quit",
        "database" => method_lc == "commit",
        "dialog" => matches!(method_lc, "confirm" | "message" | "strmenu"),
        "file" => matches!(
            method_lc,
            "uploadintostream" | "downloadfromstream" | "upload" | "download"
        ),
        "codeunit" | "page" | "report" | "xmlport" | "query" => {
            crate::program::resolve::dataset::keyword_run_kind(receiver_lc, method_lc).is_some()
        }
        _ => false,
    }
}

/// ENG-80 (spec §4.1 rule 3), widened by ENG-266: what a call whose spelling names a
/// platform call binds to. For a bare call it is taken from the resolver's own routes
/// for its site (no second lookup); for a member call, from its receiver name's
/// declared-value lookup (`receiver::declared_value_lookup`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlatformVerdict {
    /// The platform runs: exactly one `Catalog` route and every scope before the
    /// catalog searched in full, or a receiver name no declaration takes.
    Platform,
    /// A declaration takes the call: exactly one route to a user routine (source, ABI or
    /// opaque), every scope searched in full (inside `with R do`, `R`'s members come
    /// first), or a declared receiver name. An ordinary call.
    Declared,
    /// Anything else: no route, several, an `Unresolved` one, a `Catalog` route after a
    /// scope that could not be searched (a `with`, an unresolved base, a table not
    /// found), or a receiver name whose scope could not be searched. ENG-382: the site's
    /// edge is one `Unresolved(BindingUndecided)` route (unknown code), or the own procedures
    /// of which the build picks one (ENG-1243); the platform reading
    /// is only a candidate ([`RareSiteFacts::candidates`]).
    Undecided,
}

impl PlatformVerdict {
    /// The verdict of a member site from its receiver's declared-value lookup.
    #[must_use]
    pub(crate) fn of_lookup(lookup: crate::program::resolve::receiver::DeclaredValue) -> Self {
        use crate::program::resolve::receiver::DeclaredValue;
        match lookup {
            DeclaredValue::Declared => Self::Declared,
            DeclaredValue::NotDeclared => Self::Platform,
            DeclaredValue::Unsearchable => Self::Undecided,
        }
    }

    /// `in_every_build(route)`: the route's target exists in every build the call site
    /// runs in. A user routine declared only under a `#if` arm the call does not imply
    /// binds in some builds and the builtin in the others, so it is `Undecided` (ENG-80
    /// review F1).
    pub(crate) fn of(
        routes: &[crate::program::resolve::edge::Route],
        scope_complete: bool,
        in_every_build: impl Fn(&crate::program::resolve::edge::Route) -> bool,
    ) -> Self {
        use crate::program::resolve::edge::Evidence;
        match routes {
            [r] if matches!(r.evidence, Evidence::Catalog) && scope_complete => Self::Platform,
            [r] if scope_complete
                && in_every_build(r)
                && matches!(
                    r.evidence,
                    Evidence::Source | Evidence::Abi | Evidence::Opaque
                ) =>
            {
                Self::Declared
            }
            _ => Self::Undecided,
        }
    }
}

/// What the resolver knew about one call site beyond its edge, for the B3
/// adapter (engine-switch S3.2 interfaces, S6.0 receivers). Only member call
/// sites get an entry.
///
/// ENG-91: the facts most sites carry (`receiver`, the flags, `starts_object`)
/// are inline; the rest, which under 9% of sites use, sit in one box
/// ([`SiteFacts::rare`], [`SiteFacts::rare_mut`]). On CDO this took a site's
/// record from 592 to 72 bytes. `PartialEq` and `Debug` read through
/// [`SiteFacts::rare`], so a site with no box and one with an empty box are equal
/// and print the same, field for field, as before the split.
#[derive(Clone, Default)]
pub struct SiteFacts {
    /// The member call's receiver as the resolver typed it.
    pub receiver: Option<ReceiverFact>,
    /// S9.0d: a record operation written without a receiver (`Insert(true)` on
    /// the implicit `Rec`). The compiler's call graph has no trigger edges from
    /// one.
    pub unqualified_record_op: bool,
    /// B4: the call starts an object (runs its entry triggers) rather than
    /// calling one of its procedures: every keyword run (`Codeunit.Run(…)`,
    /// `Report.SaveAsPdf(Report::X, …)`, `Xmlport.Import(…)`, …,
    /// `extract::classify_call`) and every variable form the resolver
    /// dispatches to the run triggers (`Rep.Run()`, `Rep.SaveAsPdf(…)`,
    /// `Q.Open()`, …, [`crate::program::resolve::resolver::member_starts_object`]).
    /// Both read one list of methods,
    /// [`crate::program::resolve::dataset::starts_object`]. A variable form
    /// whose binding (B6) the argument types do not decide is
    /// [`ObjectStart::Undecided`](crate::program::resolve::dataset::ObjectStart),
    /// never a definite answer. The model carries it on the call's edges
    /// (`CallEdge::starts_object`).
    pub starts_object: crate::program::resolve::dataset::ObjectStart,
    /// ENG-21 (merged into ENG-19): the call runs a report whose request page
    /// may show, so the user may cancel it before `OnPreReport`
    /// ([`crate::program::resolve::resolver::request_page_may_cancel`]): the
    /// report's `OnPreReport`/`OnPostReport` may not run (the model's
    /// `TriggerFires::Maybe`).
    pub request_page_may_cancel: bool,
    /// ENG-80: a bare call's lookup searched every scope before the catalog in full
    /// ([`crate::program::resolve::resolver::resolve_bare_with_args`]'s
    /// `scope_complete`); read into the call's [`PlatformVerdict`]. `false` elsewhere.
    pub bare_scope_complete: bool,
    /// ENG-25: the record operation's table declares a FIELD of the method's
    /// name (`Count`, `Next`, …), so a parens-less `R.Count` there reads the
    /// field and is no call; ENG-647: or MAY declare one (a version that runs may add
    /// it, [`table_may_gain_field`]), then with
    /// [`Self::record_op_field_every_build`] `false`. `false` when the table is not known.
    pub record_op_field_named: bool,
    /// ENG-625: that field is declared in every build
    /// ([`crate::program::resolve::index::ResolveIndex::table_scope_field_in_every_build`]).
    /// When only some builds may declare it, the read is the field or the call: one
    /// unresolved call.
    pub record_op_field_every_build: bool,
    /// ENG-26: the receiver is a base object's `protected var` in an
    /// extension, so a parens-less use of it is a record operation (kept by
    /// the parens-less filter even when its table did not resolve).
    pub inherited_protected: bool,
    /// The facts few sites carry; `None` when every one is empty.
    rare: Option<Box<RareSiteFacts>>,
}

impl SiteFacts {
    /// The rarely set facts (all empty when the site has none).
    #[must_use]
    pub fn rare(&self) -> &RareSiteFacts {
        static EMPTY: std::sync::LazyLock<RareSiteFacts> =
            std::sync::LazyLock::new(RareSiteFacts::default);
        self.rare.as_deref().unwrap_or(&EMPTY)
    }

    /// The rarely set facts, to write; makes the box on first use.
    pub fn rare_mut(&mut self) -> &mut RareSiteFacts {
        self.rare.get_or_insert_with(Box::default)
    }

    /// Whether the site holds a box of rare facts (the census counts them).
    #[must_use]
    pub fn has_rare(&self) -> bool {
        self.rare.is_some()
    }

    /// ENG-382 (design §3.1): unset every fact the platform reading of a site gives, for a
    /// site whose binding is undecided: the start and run facts, the dataset metadata, the
    /// validate fields and the request page. The one place that unsets them; the sited
    /// graph's projection asserts an undecided site's facts are in this form.
    pub fn drop_platform_reading(&mut self) {
        self.starts_object = crate::program::resolve::dataset::ObjectStart::No;
        self.request_page_may_cancel = false;
        if let Some(r) = self.rare.as_deref_mut() {
            r.run_target = None;
            r.own_run = None;
            r.part_triggers.clear();
            r.part_hosts.clear();
            r.either_base_hosts.clear();
            r.run_trigger_excluded.clear();
            r.dataset_run = None;
            r.validate_field = None;
            r.field_ref_validate = None;
            r.start_method = None;
        }
        self.compact();
    }

    /// Drop the box when every rare fact is empty (after a writer cleared them).
    pub fn compact(&mut self) {
        if self
            .rare
            .as_deref()
            .is_some_and(|r| *r == RareSiteFacts::default())
        {
            self.rare = None;
        }
    }
}

impl From<RareSiteFacts> for SiteFacts {
    /// A site with only rare facts (tests, fixtures).
    fn from(rare: RareSiteFacts) -> Self {
        let mut f = SiteFacts {
            rare: Some(Box::new(rare)),
            ..SiteFacts::default()
        };
        f.compact();
        f
    }
}

impl PartialEq for SiteFacts {
    fn eq(&self, other: &Self) -> bool {
        let SiteFacts {
            receiver,
            unqualified_record_op,
            starts_object,
            request_page_may_cancel,
            bare_scope_complete,
            record_op_field_named,
            record_op_field_every_build,
            inherited_protected,
            rare: _,
        } = self;
        *receiver == other.receiver
            && *unqualified_record_op == other.unqualified_record_op
            && *starts_object == other.starts_object
            && *request_page_may_cancel == other.request_page_may_cancel
            && *bare_scope_complete == other.bare_scope_complete
            && *record_op_field_named == other.record_op_field_named
            && *record_op_field_every_build == other.record_op_field_every_build
            && *inherited_protected == other.inherited_protected
            && self.rare() == other.rare()
    }
}

impl Eq for SiteFacts {}

impl std::fmt::Debug for SiteFacts {
    /// The pre-split shape: one struct, every field in its old order.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Destructured, so a field added later cannot be left out of the print.
        let SiteFacts {
            receiver,
            unqualified_record_op,
            starts_object,
            request_page_may_cancel,
            bare_scope_complete,
            record_op_field_named,
            record_op_field_every_build,
            inherited_protected,
            rare: _,
        } = self;
        let RareSiteFacts {
            interface,
            interface_binding,
            interface_closed_over,
            interface_unmapped_enums,
            interface_holder,
            argument_codeunits,
            run_target,
            own_run,
            part_triggers,
            part_hosts,
            either_base_hosts: _,
            build_context,
            may_call,
            run_trigger_excluded,
            open,
            table_event_raise,
            dataset_run,
            may_run: _,
            validate_field,
            start_method,
            field_ref_validate,
            call_result_record,
            page_save,
            record_table_unresolved,
            table_procedure,
            platform_cannot,
            candidates,
        } = self.rare();
        f.debug_struct("SiteFacts")
            .field("interface", interface)
            .field("interface_binding", interface_binding)
            .field("interface_closed_over", interface_closed_over)
            .field("interface_unmapped_enums", interface_unmapped_enums)
            .field("interface_holder", interface_holder)
            .field("argument_codeunits", argument_codeunits)
            .field("receiver", receiver)
            .field("run_target", run_target)
            .field("own_run", own_run)
            .field("part_triggers", part_triggers)
            .field("part_hosts", part_hosts)
            .field("build_context", build_context)
            .field("may_call", may_call)
            .field("run_trigger_excluded", run_trigger_excluded)
            .field("unqualified_record_op", unqualified_record_op)
            .field("open", open)
            .field("table_event_raise", table_event_raise)
            .field("dataset_run", dataset_run)
            .field("starts_object", starts_object)
            .field("validate_field", validate_field)
            .field("request_page_may_cancel", request_page_may_cancel)
            .field("bare_scope_complete", bare_scope_complete)
            .field("start_method", start_method)
            .field("field_ref_validate", field_ref_validate)
            .field("call_result_record", call_result_record)
            .field("page_save", page_save)
            .field("record_op_field_named", record_op_field_named)
            .field("record_op_field_every_build", record_op_field_every_build)
            .field("inherited_protected", inherited_protected)
            .field("record_table_unresolved", record_table_unresolved)
            .field("table_procedure", table_procedure)
            .field("platform_cannot", platform_cannot)
            .field("candidates", candidates)
            .finish()
    }
}

/// ENG-1174: what a call on a receiver of known type may run ([`RareSiteFacts::may_run`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MayRun {
    /// This object.
    Object(ObjectNodeId),
    /// An object of this kind, which one is not known: none at all where the kind has no such
    /// method (a codeunit's own `Import`).
    Kind(ObjectKind),
}

/// The call to a table's own procedure that a record operation's site may be
/// ([`RareSiteFacts::table_procedure`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableProcedure {
    /// `Exact`, or [`DispatchShape::OverloadByBuild`] (ENG-1243).
    pub shape: DispatchShape,
    /// Never empty.
    pub routes: Vec<Route>,
}

/// The facts of a [`SiteFacts`] that few sites carry (ENG-91), boxed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RareSiteFacts {
    /// The interface (folded name) an interface-receiver call dispatched over.
    pub interface: Option<String>,
    /// ENG-152: that receiver's interface reference and what it bound to from
    /// its declaring scope, as the resolver dispatched (the model's dispatch
    /// meta asks the same candidate query).
    pub interface_binding: Option<(
        crate::program::node_extract::InterfaceRef,
        crate::program::graph::InterfaceBinding,
    )>,
    /// #264: the closed enums an interface call's receiver provably holds a
    /// value of (sorted), when the edge is `Complete` because of them
    /// ([`crate::program::resolve::closed_enum::closed_over`]). Empty = open.
    /// This is the program graph's answer (the candidate set is closed). The
    /// model passes it on as `DispatchMeta.closed_over` only when every
    /// candidate is a model routine; a symbol-only implementer keeps the
    /// model's site open (its body is not analysed).
    pub interface_closed_over: Vec<ObjectNodeId>,
    /// G24: the closed enums implementing the interface that map a value to a
    /// codeunit outside the program
    /// ([`ResolveIndex::unmapped_enum_implementers`]). The model lists them
    /// in `DispatchMeta.unresolved_impls`, so a closed-world `prove` keeps the
    /// site open.
    pub interface_unmapped_enums: Vec<ObjectNodeId>,
    /// G30: what every write to the object global this interface call's
    /// receiver names stores
    /// ([`crate::program::resolve::interface_holder::holder_sources`]); closed
    /// after phase 1 (`close_holder_sites`). `None` when not provable.
    pub interface_holder: Option<Vec<crate::program::resolve::interface_holder::HolderSource>>,
    /// G30: per argument, the codeunit of a codeunit variable passed there,
    /// when the call's one target has an `Interface` parameter
    /// ([`crate::program::resolve::interface_holder::argument_codeunits`]).
    pub argument_codeunits: Vec<Option<ObjectNodeId>>,
    /// The object an object run (`Page.Run(Page::X)`, `PageVar.RunModal()`)
    /// runs, when its entry triggers resolved to an EMPTY set (S9.0d: the
    /// object's source declares none). The edge itself then names no routine;
    /// the adapter needs the object to keep its run shape.
    pub run_target: Option<ObjectNodeId>,
    /// ENG-1059: the call names the running object itself (`CurrPage.RunModal()`, `this.Run()`,
    /// a bare `Run()`) and runs an object of this kind ([`own_object_run`]).
    pub own_run: Option<ObjectKind>,
    /// ENG-828: the run triggers of the pages a page run shows as parts, and
    /// of their parts ([`crate::program::resolve::resolver::page_part_triggers`]):
    /// they run when the page opens, beside the edge's own routes, which stay
    /// the run page's. A route of a page reached through an ambiguous part
    /// carries `AmbiguousDispatch`; a part naming no page is an Unknown route.
    pub part_triggers: Vec<Route>,
    /// ENG-828: a lookup run's pages that declare no run trigger (no route of the edge names
    /// them): the call graph runs them, so what they show is reached from the run: their parts, and
    /// (ENG-1122) the code a user starts there. `true`: the run may show another page instead
    /// (ENG-869).
    pub part_hosts: Vec<(ObjectNodeId, bool)>,
    /// ENG-1201: the lookup pages that only extensions whose base can't be told set: the run may show
    /// one of them, if its extension is one of this table. Its edge has an Unknown route for them.
    pub either_base_hosts: Vec<ObjectNodeId>,
    /// S9.0d: the build context the call site sits in (`Ir::preproc_context`:
    /// its `#if` branches and its routine's arm); empty for unconditional code.
    pub build_context: Vec<(String, bool)>,
    /// ENG-1091: what the call may call beside its routes, by name (folded): it did not resolve, or it
    /// holds an `#if` (`Ir::call_is_tainted`), so that another build may call something else here.
    pub may_call: Vec<String>,
    /// S9.0d: the trigger routines this record operation's `TriggerSiteRule`
    /// removed because its RunTrigger is false (a `false` literal, or left
    /// out). The compiler's call graph keeps such a trigger edge; the oracle
    /// audit reads this to tell that limit from a missing edge.
    pub run_trigger_excluded: Vec<RoutineNodeId>,
    /// #63: what this site may reach beyond its edge's routes, when the site is
    /// OPEN (see [`OpenBound`] and [`site_open_bounds`]). Empty for a site whose
    /// routes name every target. Read only by the call-graph export.
    pub open: Vec<OpenBound>,
    /// What a record operation that raises platform table events proves about
    /// the dispatch ([`crate::program::table_event_guard`]): its record is
    /// declared temporary, or it passes `RunTrigger = false`. `None` when it
    /// proves neither, or raises no table event. A subscriber that exits on
    /// such a situation first thing cannot run from this site; the
    /// `TableEvent` edge keeps it (the publisher is shared by every raising
    /// site), and its consumers drop it per site: the model's table-event
    /// edges (`program_calls`) and the sited graph's reverse walk.
    pub table_event_raise: Option<crate::program::table_event_guard::RaiseContext>,
    /// B6: the report, XmlPort or query this call runs, and the operations the
    /// platform performs on its dataset by itself
    /// ([`crate::program::resolve::dataset`]). `None` for any other call, and
    /// for a run whose target is not static.
    pub dataset_run: Option<DatasetRun>,
    /// ENG-1174: what a call named like a run may run, by its receiver's type; `None` when the type
    /// is not known. Kept past [`SiteFacts::drop_platform_reading`] for [`site_open_bounds`], which
    /// takes it: `None` in the facts of a finished site.
    pub may_run: Option<MayRun>,
    /// ENG-15 (sol round 3): the field a `Validate(Field, …)` site names,
    /// folded and unquoted as `TriggerSiteRule::validate_field` reads it from
    /// the call's own argument (a record operation's, a call result's). The
    /// compiler audit's `ValidateTrigger` verdict requires a validate trigger's
    /// field to be this one, so a route to another field's trigger is never
    /// explained away. `None` for any other call.
    pub validate_field: Option<String>,
    /// TLS-52: the start method (folded) of a call that starts an object (a
    /// keyword run, or a variable form that may start it), as its routes'
    /// trigger subset was cut by
    /// ([`crate::program::resolve::resolver::retain_started_triggers`]). The
    /// call graph sends a start that runs only part of an object to a start
    /// node (`impact_graph::project`). `None` for any other call.
    pub start_method: Option<String>,
    /// ENG-06 (engine limits B9): what a `FieldRef.Validate(…)` call
    /// validates ([`field_ref_validate`]). `None` for any other call.
    pub field_ref_validate: Option<FieldRefValidate>,
    /// ENG-12: a record operation on a function's returned record of a known
    /// table (`GetRef().Modify(true)`, `F().FindFirst()`): the model makes it a
    /// record operation of its own (`program_calls`, id
    /// `{call site}/callresult`), with these triggers and table events, as a
    /// `FieldRef.Validate(…)`'s. `None` for any other call.
    pub call_result_record: Option<CallResultRecord>,
    /// ENG-1126: the page's own row this call may write, and what that runs: the model makes it a
    /// `Modify` of its own (`program_calls`, id `{call site}/pagesave`).
    pub page_save: Option<crate::program::resolve::page_save::PageSave>,
    /// ENG-06: a record operation that can fire a table trigger (`Insert`,
    /// `Modify`, `Delete`, `Rename`, `Validate`, …) on a record whose table
    /// does not resolve, and how ([`UnresolvedTable`]). `None` for any other
    /// site. The model makes it an open edge when code may run there, and
    /// every answer through that edge is `unknown`, never `no`.
    pub record_table_unresolved: Option<UnresolvedTable>,
    /// ENG-173: a record operation on a Record whose table scope declares a procedure of the
    /// operation's name that may take the call (`E.Next(RR, true)` with the table's
    /// `Next(var R: RecordRef; B: Boolean)`): its routes. A table procedure OVERLOADS the platform
    /// method and alc binds by the arguments (BC 28.4, `platform_record_fit`), so the call may run
    /// it; the model makes call edges from the operation. `None` for any other site.
    pub table_procedure: Option<TableProcedure>,
    /// ENG-173: the platform method certainly cannot take the call
    /// ([`crate::program::resolve::platform_record_fit::Fit::Cannot`]), so only
    /// [`Self::table_procedure`] runs: no trigger, no table event, no database operation.
    pub platform_cannot: bool,
    /// ENG-382 (design §3.1): what an undecided site may bind to, for listings only: the
    /// platform reading's targets and each known user route. Never an edge, a route or a
    /// fact; empty for any other site.
    pub candidates: Vec<PlatformCandidate>,
}

/// ENG-382: one target an undecided site may bind to ([`RareSiteFacts::candidates`]).
/// Candidates are taken from the routes the site resolved to before it was made undecided,
/// plus a run's object with no entry trigger and a start's literal codeunits. So a site whose
/// only route was unresolved (a bare name whose table procedure collides with the builtin,
/// a run or start whose object is a run-time value) has no candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformCandidate {
    pub target: CandidateTarget,
    pub label: CandidateLabel,
}

/// What a [`PlatformCandidate`] names: a route's target (a catalog builtin, a run's trigger,
/// a started codeunit's `OnRun`, a user routine), or the object a run starts when it
/// declares no entry trigger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CandidateTarget {
    Route(RouteTarget),
    Object(ObjectNodeId),
}

/// Which reading of an undecided site a [`PlatformCandidate`] belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateLabel {
    /// The platform call the spelling names.
    PlatformBinding,
    /// A user routine the resolver found for the name.
    UserRoute,
}

impl CandidateLabel {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateLabel::PlatformBinding => "platform-binding",
            CandidateLabel::UserRoute => "user-route",
        }
    }
}

/// The per-site facts keyed by obligation, hashed with FxHash (TLS-66: one of
/// the CDO model build's hottest maps).
pub type SiteFactsByObligation = crate::fxhash::FxHashMap<ObligationId, SiteFacts>;

/// The dependency bodies' site facts, retained for the session's life (ENG-92).
///
/// A [`SiteFactsByObligation`] stores each 128-byte [`ObligationId`] key again, though
/// the edge of that call site already holds it. Here a key is found by its hash, and the
/// entry names the edge whose `obligation_id` IS the key, so a lookup compares against
/// the edge (a hash collision can never return the wrong facts). A key with no edge, or
/// one whose hash another key already took, is kept whole in `spill` (none on CDO).
/// Built from a finished map ([`DepSiteFacts::new`]), so it answers exactly what that map
/// answered, the last insert of a duplicate key included. On CDO this took the
/// dependency site facts from 137 to 52 MiB.
///
/// The index is shared (`Arc`) apart from the edges: a refresh that copies the resolution's
/// edges (`Arc::make_mut` to re-materialize witnesses) must re-point the facts at the copy
/// with [`DepSiteFacts::with_edges`], or the old vector stays alive beside it (Fable r1).
#[derive(Default, Clone)]
pub struct DepSiteFacts {
    /// The edges the entries point into: the resolution's own `edges` `Arc`.
    edges: Arc<Vec<ClassifiedEdge>>,
    index: Arc<DepIndex>,
}

#[derive(Default)]
struct DepIndex {
    /// The hash of a key, as `get` computes it (FxHash; a test injects collisions).
    hash: Option<fn(&ObligationId) -> u64>,
    /// The key's hash → its entry in `facts` (keys with an edge, first come).
    by_hash: crate::fxhash::FxHashMap<u64, u32>,
    /// `(where the key is, facts)`: an edge index below `edges.len()`, else
    /// `edges.len() + i` for `spill_keys[i]`.
    facts: Vec<(u32, SiteFacts)>,
    /// Keys not found through `by_hash`, whole, with their entry.
    spill: crate::fxhash::FxHashMap<ObligationId, u32>,
    spill_keys: Vec<ObligationId>,
}

fn fx_hash(k: &ObligationId) -> u64 {
    use std::hash::BuildHasher;
    crate::fxhash::FxBuildHasher::default().hash_one(k)
}

impl DepSiteFacts {
    /// The facts of `map`, keyed through `edges` (the resolution's own).
    #[must_use]
    pub fn new(edges: Arc<Vec<ClassifiedEdge>>, map: SiteFactsByObligation) -> Self {
        Self::new_with_hash(edges, map, fx_hash)
    }

    fn new_with_hash(
        edges: Arc<Vec<ClassifiedEdge>>,
        mut map: SiteFactsByObligation,
        hash: fn(&ObligationId) -> u64,
    ) -> Self {
        let n = u32::try_from(edges.len()).expect("under 4 G dependency edges");
        let mut index = DepIndex {
            hash: Some(hash),
            by_hash: crate::fxhash::FxHashMap::with_capacity_and_hasher(
                map.len(),
                Default::default(),
            ),
            facts: Vec::with_capacity(map.len()),
            ..DepIndex::default()
        };
        let mut spill_entries: Vec<(ObligationId, SiteFacts)> = Vec::new();
        // Walk the edges: a key found here has its edge (the first edge with that id).
        for (i, e) in edges.iter().enumerate() {
            let id = e.obligation_id();
            if let Some(v) = map.remove(&id) {
                let ix = u32::try_from(index.facts.len()).expect("under 4 G site facts");
                let h = hash(&id);
                if let std::collections::hash_map::Entry::Vacant(slot) = index.by_hash.entry(h) {
                    slot.insert(ix);
                    index.facts.push((i as u32, v));
                } else {
                    // Another key took this hash: kept whole.
                    spill_entries.push((id, v));
                }
            }
        }
        // Keys with no edge, then the hash-collided ones: kept whole.
        spill_entries.extend(map);
        for (k, v) in spill_entries {
            let ix = u32::try_from(index.facts.len()).expect("under 4 G site facts");
            let at = n
                .checked_add(u32::try_from(index.spill_keys.len()).expect("small spill"))
                .expect("under 4 G dependency edges and spilled keys");
            index.facts.push((at, v));
            index.spill.insert(k.clone(), ix);
            index.spill_keys.push(k);
        }
        let out = DepSiteFacts {
            edges,
            index: Arc::new(index),
        };
        // A miss reads as "no facts", so every entry the build stored must be found again by
        // its own key (mantra 5: never a quiet wrong answer).
        debug_assert!(
            out.iter()
                .all(|(k, f)| out.get(&k).is_some_and(|g| std::ptr::eq(g, f))),
            "a dependency site fact is not found by its own key"
        );
        out
    }

    /// The same facts over `edges`, a copy of this one's with only witnesses changed (the
    /// same ids at the same positions): shares the index, so the old vector can be freed.
    #[must_use]
    pub fn with_edges(&self, edges: Arc<Vec<ClassifiedEdge>>) -> Self {
        debug_assert_eq!(
            edges.len(),
            self.edges.len(),
            "the same edges, re-materialized"
        );
        debug_assert!(
            edges
                .iter()
                .zip(self.edges.iter())
                .all(|(a, b)| a.obligation_id() == b.obligation_id()),
            "the same obligation ids at the same positions"
        );
        DepSiteFacts {
            edges,
            index: Arc::clone(&self.index),
        }
    }

    /// Whether these facts point into exactly `edges` (the same allocation).
    #[must_use]
    pub fn keyed_through(&self, edges: &Arc<Vec<ClassifiedEdge>>) -> bool {
        Arc::ptr_eq(&self.edges, edges)
    }

    fn key_of(&self, at: u32) -> std::borrow::Cow<'_, ObligationId> {
        let n = self.edges.len();
        match (at as usize).checked_sub(n) {
            None => std::borrow::Cow::Owned(self.edges[at as usize].obligation_id()),
            Some(i) => std::borrow::Cow::Borrowed(&self.index.spill_keys[i]),
        }
    }

    #[must_use]
    pub fn get(&self, k: &ObligationId) -> Option<&SiteFacts> {
        let ix = &self.index;
        let h = ix.hash.unwrap_or(fx_hash)(k);
        if let Some(&i) = ix.by_hash.get(&h) {
            let (at, f) = &ix.facts[i as usize];
            let hit = match (*at as usize).checked_sub(self.edges.len()) {
                None => self.edges[*at as usize].has_obligation(k),
                Some(s) => ix.spill_keys[s] == *k,
            };
            if hit {
                return Some(f);
            }
        }
        ix.spill.get(k).map(|&i| &ix.facts[i as usize].1)
    }

    #[must_use]
    pub fn contains_key(&self, k: &ObligationId) -> bool {
        self.get(k).is_some()
    }

    /// Every entry once, in build order (unordered, as the map's iteration was).
    pub fn iter(&self) -> impl Iterator<Item = (std::borrow::Cow<'_, ObligationId>, &SiteFacts)> {
        self.index.facts.iter().map(|(at, f)| (self.key_of(*at), f))
    }

    pub fn values(&self) -> impl Iterator<Item = &SiteFacts> {
        self.index.facts.iter().map(|(_, f)| f)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.index.facts.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.facts.is_empty()
    }

    /// Keys kept whole (no edge, or a hash another key took): the census reads it.
    #[must_use]
    pub fn spilled(&self) -> usize {
        self.index.spill_keys.len()
    }
}

/// How a record operation's table failed to resolve (ENG-06).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedTable {
    /// A record whose type is not one table (a `RecordRef` parameter or global,
    /// one opened on a computed number): any table's triggers and table events
    /// may run, of the loaded tables in the world an answer states.
    AnyTable,
    /// A record of a named table the program does not hold (`Record "G/L
    /// Entry"` without its app): that table's own triggers are code the engine
    /// cannot see, so a trigger-firing operation on it is always open.
    NotLoaded,
    /// ENG-16: a known table whose code, or one of whose extensions' code, is
    /// loaded from symbols only ([`table_code_not_loaded`]): its triggers are
    /// unseen, so a trigger-firing operation on it is always open, as for
    /// [`Self::NotLoaded`] (missing data is never absence).
    CodeNotLoaded,
}

/// ENG-15/16 (ENG-69 folded in): THE opacity check every record-operation path
/// asks (a plain record operation, an operation on a call's returned record
/// or an inherited protected var, a decided `FieldRef.Validate`, a dataset's
/// insert or modify): the operation `op_lc` (folded) fires triggers, which
/// `rule` does not switch off (RunTrigger not false), on a table whose code is
/// not loaded ([`table_code_not_loaded`]). Then the operation is open
/// (`UnresolvedTable::CodeNotLoaded`): its triggers are unseen.
pub(crate) fn trigger_op_opens_unseen_code(
    op_lc: &str,
    rule: &crate::program::resolve::applicability::TriggerSiteRule,
    table: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    record_trigger_op(op_lc).is_some()
        && rule.run_trigger != Some(false)
        && table_code_not_loaded(table, graph, index)
}

/// ENG-16: whether `table`'s own triggers may be code the engine cannot see:
/// the table, or a table extension of it, is loaded from symbols only. ENG-1201: or one may extend
/// it or another table of its name, so whether its triggers run here is not known.
pub(crate) fn table_code_not_loaded(
    table: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    let symbol_only = |tier| tier == crate::snapshot::TrustTier::SymbolOnly;
    let has_trigger = |o: &ObjectNode| {
        o.parse_incomplete
            // A field's, too.
            || ["insert", "modify", "delete", "rename", "validate"].iter().any(|op| {
                ["on", "onbefore", "onafter"].iter().any(|when| {
                    let name = format!("{when}{op}");
                    (index.routines_in_object(graph, &o.id, &name).next()).is_some()
                })
            })
    };
    symbol_only(table.tier)
        || index
            .extensions_of(ObjectKind::TableExtension, &table.name.fold_identifier())
            .each()
            .filter_map(|(e, _)| graph.object_first(e))
            .any(|o| symbol_only(o.tier) || (o.base_name_is_shared() && has_trigger(o)))
}

/// ENG-1201: the extensions that may extend `table` or another table of its name and set the lookup page
/// (or may have lost it): with one of them, which page a run of `table`'s shows is not known.
fn lookup_page_unsure<'g>(
    table: &ObjectNodeId,
    graph: &'g dyn GraphReads,
    index: &dyn IndexReads,
) -> Vec<&'g ObjectNode> {
    let Some(node) = graph.object_first(table) else {
        return Vec::new();
    };
    index
        .extensions_of(ObjectKind::TableExtension, &node.name.fold_identifier())
        .each()
        .filter_map(|(e, _)| graph.object_first(e))
        .filter(|o| o.base_name_is_shared() && (o.parse_incomplete || !o.lookup_pages.is_empty()))
        .collect()
}

/// What a `FieldRef.Validate(…)` call validates (engine limits B9). The
/// platform runs the field's `OnValidate` trigger and raises the table's
/// `OnBeforeValidateEvent`/`OnAfterValidateEvent` for that field, as
/// `Rec.Validate(Field, …)` does; the FieldRef only hides which table and field.
/// ENG-12: a record operation on a function's returned record
/// ([`SiteFacts::call_result_record`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallResultRecord {
    /// The operation, as `record_ops::record_op_type` spells it (`Modify`).
    pub op: &'static str,
    /// The returned record's table (the function's declared return type);
    /// `None` for a RecordRef or a table not loaded (ENG-479: only a write that
    /// runs no trigger, the link family or `Truncate`).
    pub table: Option<ObjectNodeId>,
    /// ENG-26: whether the record is `temporary`, when a declaration says so
    /// (a base object's protected var); `None` for a call's result.
    pub temporary: Option<bool>,
    /// Its trigger routes, after the site's RunTrigger rule.
    pub triggers: Vec<Route>,
    /// Its platform table-event publishers.
    pub table_events: Vec<Route>,
    /// ENG-15/16: the operation fires triggers on a table whose code is not
    /// loaded ([`trigger_op_opens_unseen_code`]): the model adds the open
    /// record edge.
    pub code_not_loaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldRefValidate {
    /// Every binding of the FieldRef names this table's field.
    Decided {
        table: ObjectNodeId,
        /// The field's name, folded, as the triggers' `enclosing_member_lc`: as
        /// the source spells it, a `""` kept (ENG-604). The model reads it as a
        /// `Validate` argument's text; compare it with a site's field unescaped.
        field: String,
        /// That field's `OnValidate` triggers (the table's and its extensions').
        triggers: Vec<Route>,
        /// The table's validate-event publishers
        /// ([`crate::program::resolve::resolver::resolve_table_events`]).
        table_events: Vec<Route>,
        /// ENG-15/16: the table's code is not loaded
        /// ([`trigger_op_opens_unseen_code`]; a `Validate` always fires its
        /// field's triggers): the model adds the open record edge.
        code_not_loaded: bool,
    },
    /// The table or the field is not provable here: why, and how the table
    /// failed (a RecordRef bound only to tables not loaded is
    /// [`UnresolvedTable::NotLoaded`]; anything else may be any table).
    Undecided(&'static str, UnresolvedTable),
}

pub(crate) const FIELDREF_BINDING_UNREADABLE: &str =
    "the FieldRef is not bound here (a parameter, a global, or passed to a call)";
pub(crate) const FIELDREF_TABLE_UNKNOWN: &str = "the FieldRef's RecordRef has no one known table";
pub(crate) const FIELDREF_FIELD_UNKNOWN: &str = "the FieldRef's field is not a literal";
pub(crate) const FIELDREF_FIELD_NOT_FOUND: &str =
    "the table has no one field of that number or name";
pub(crate) const FIELDREF_BINDINGS_DIFFER: &str = "the FieldRef's bindings name different fields";

/// [`FieldRefValidate`] of a `FieldRef.Validate(…)` call whose receiver is
/// `receiver` (B9). The FieldRef's sources come from
/// [`crate::program::recordref_table::fieldref_sources`], each RecordRef's
/// table from [`recordref_constant_table`], each field from the table's
/// visible surface (by number or name).
#[allow(clippy::too_many_arguments)]
fn field_ref_validate(
    receiver: Option<al_syntax::ir::ExprId>,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    file: &al_syntax::ir::AlFile,
    obj_node: &ObjectNode,
    caller_app: AppRef,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
) -> FieldRefValidate {
    use crate::program::recordref_table::{FieldArg, fieldref_sources};
    let Some(sources) = receiver.and_then(|r| fieldref_sources(file, routine, r)) else {
        return FieldRefValidate::Undecided(FIELDREF_BINDING_UNREADABLE, UnresolvedTable::AnyTable);
    };
    let table_of = |recordref: &str| {
        recordref_constant_table(
            recordref, routine, obj, file, obj_node, caller_app, graph, index,
        )
    };
    // How an undecided FieldRef failed, over EVERY source: one whose RecordRef's
    // provable bindings name no one loaded table brings that table's unseen
    // triggers, whatever another source (an any-table parameter) says.
    let how = if sources.iter().any(|s| {
        table_of(&s.recordref).is_none()
            && crate::program::recordref_table::local_recordref_bindings(
                file,
                routine,
                &s.recordref,
            )
            .is_some()
    }) {
        UnresolvedTable::NotLoaded
    } else {
        UnresolvedTable::AnyTable
    };
    let mut decided: Option<(&ObjectNode, String)> = None;
    for src in &sources {
        let Some(table) = table_of(&src.recordref) else {
            return FieldRefValidate::Undecided(FIELDREF_TABLE_UNKNOWN, how);
        };
        let found = match &src.field {
            FieldArg::Number(n) => index.field_numbered_in_table(graph, obj_node, &table.id, *n),
            FieldArg::Name(name) => {
                index.field_with_owner_in_table(graph, obj_node, &table.id, &name.fold_identifier())
            }
            // `B.FieldNo(F)` is a NUMBER, field `F`'s in `B`'s table: on the
            // RecordRef's own table it names `F`; on another it names whichever
            // of the RecordRef's fields has that number.
            FieldArg::FieldNo { record, field } => {
                let record_table = match infer_receiver_type(
                    &record.fold_identifier(),
                    routine,
                    &crate::program::body::ir_walk::routine_globals(obj, routine),
                    obj_node,
                    graph,
                    index,
                    None,
                    None,
                ) {
                    ReceiverType::Record { table: Some(t) } => t,
                    _ => {
                        return FieldRefValidate::Undecided(FIELDREF_FIELD_UNKNOWN, how);
                    }
                };
                let field_lc = field.fold_identifier();
                if record_table == table.id {
                    index.field_with_owner_in_table(graph, obj_node, &table.id, &field_lc)
                } else {
                    let number = index
                        .field_with_owner_in_table(graph, obj_node, &record_table, &field_lc)
                        .and_then(|(f, _)| f.number);
                    match number {
                        Some(n) => index.field_numbered_in_table(graph, obj_node, &table.id, n),
                        None => {
                            return FieldRefValidate::Undecided(FIELDREF_FIELD_UNKNOWN, how);
                        }
                    }
                }
            }
            FieldArg::Unknown => {
                return FieldRefValidate::Undecided(FIELDREF_FIELD_UNKNOWN, how);
            }
        };
        let Some((field, _)) = found else {
            return FieldRefValidate::Undecided(FIELDREF_FIELD_NOT_FOUND, how);
        };
        let field = field.name_lc.to_string();
        match &decided {
            None => decided = Some((table, field)),
            Some((t, f)) if t.id == table.id && *f == field => {}
            Some(_) => {
                return FieldRefValidate::Undecided(FIELDREF_BINDINGS_DIFFER, how);
            }
        }
    }
    let Some((table, field)) = decided else {
        return FieldRefValidate::Undecided(FIELDREF_BINDING_UNREADABLE, UnresolvedTable::AnyTable);
    };
    let (_, _, mut triggers) = crate::program::resolve::resolver::resolve_implicit_trigger(
        "validate", table, graph, index, surface,
    );
    // The field's own `OnValidate` only, as `TriggerSiteRule::admits` keeps for
    // `Rec.Validate(F, …)`. A non-routine route (a collapse-marked trigger's
    // honest unknown) is kept here but, as for `Rec.Validate`, the model's
    // `trigger_edges` makes no edge of it.
    triggers.retain(|r| match &r.target {
        RouteTarget::Routine(id) => id.enclosing_member_lc.as_deref() == Some(field.as_str()),
        _ => true,
    });
    let table_events =
        crate::program::resolve::resolver::resolve_table_events("validate", table, graph);
    let code_not_loaded = trigger_op_opens_unseen_code(
        "validate",
        &crate::program::resolve::applicability::TriggerSiteRule {
            is_validate: true,
            run_trigger: None,
            validate_field: None,
        },
        table,
        graph,
        index,
    );
    FieldRefValidate::Decided {
        table: table.id.clone(),
        field,
        triggers,
        table_events,
        code_not_loaded,
    }
}

/// A member call's receiver (engine-switch S6.0): what the adapter used to ask
/// L3's receiver inference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiverFact {
    /// The receiver's type text: the declaration's, canonicalized like the
    /// model's variable types (`program::body::scope::canonicalize_type_text`),
    /// when the receiver is a parameter, local, named return value or object
    /// global; otherwise (implicit `Rec`, a `CurrPage` part, a dataitem, a call
    /// result) rendered from the resolved object, `Record <table>` /
    /// `<Kind> <object>`, with the object's own name. `None` when neither exists.
    pub type_text: Option<String>,
    pub ty: ReceiverFactType,
}

/// The receiver's type, as far as the adapter needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiverFactType {
    /// An object (`Codeunit`, `Page`, …): its kind, and its name as the
    /// declaration writes it (unquoted), else folded.
    Object {
        kind: ObjectKind,
        name: String,
    },
    /// A record; `table` is the resolved table, if any.
    Record {
        table: Option<ObjectNodeId>,
    },
    Other,
}

// ---------------------------------------------------------------------------
// T0.3: builtin-dispatch justification audit (diagnostic-only)
// ---------------------------------------------------------------------------

/// One call site whose `Route` resolved to `RouteTarget::Builtin` via a
/// [`crate::program::resolve::member_catalog::ENTRY_DISPATCH_BUILTIN_IDS`]
/// entry AND whose target object is PROVEN statically named — a missed
/// entry-trigger dispatch (T0.3; see that const's doc for the classifier
/// gaps this makes visible). `object` is `"{ObjectKind}::{name_lc}"`
/// (e.g. `"Page::some page"`), always lowercased for deterministic sorting
/// regardless of which extraction path produced it (a declared receiver's
/// own type, or a call argument's `Page::"X"` reference).
///
/// Diagnostic-only: never consulted by `classify_obligation`/
/// `ObligationOutcome`, never compared against a semantic golden — does not
/// change any route/edge/histogram.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FlaggedBuiltinDispatchSite {
    pub file: String,
    pub object: String,
    pub method: String,
    pub line: u32,
}

/// A call site whose method is in
/// [`crate::program::resolve::member_catalog::ENTRY_DISPATCH_BUILTIN_IDS`]
/// and whose route resolved to `Builtin`, but whose target could NOT be
/// proven statically (fail-closed — e.g. a runtime variable/expression
/// argument, or a receiver shape the audit does not attempt to prove).
/// Reported so the flagged population is honest about what it excludes,
/// never silently dropped. Diagnostic-only (see [`FlaggedBuiltinDispatchSite`]'s doc).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndeterminateBuiltinDispatchSite {
    pub file: String,
    pub method: String,
    pub line: u32,
}

/// T0.3 builtin-dispatch justification audit output: the deterministic,
/// sorted `flagged`/`indeterminate` populations produced by
/// [`resolve_full_program`]. See [`FlaggedBuiltinDispatchSite`]'s doc.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuiltinDispatchAudit {
    pub flagged: Vec<FlaggedBuiltinDispatchSite>,
    pub indeterminate: Vec<IndeterminateBuiltinDispatchSite>,
}

/// Per-call-site signal threaded out of [`resolve_call_site_obligation`] for
/// the T0.3 audit — populated ONLY by the `CalleeShape::Member` arm (every
/// other arm returns `None`); see [`builtin_dispatch_finding`].
enum BuiltinDispatchFinding {
    Flagged { object: String, method: String },
    Indeterminate { method: String },
}

/// Coverage report: the distinct-id SET equality contract.
#[derive(Clone, Debug)]
pub struct Coverage {
    /// Total distinct obligation ids (the DENOMINATOR).
    pub parsed_obligations: usize,
    /// Total distinct edge obligation ids (the NUMERATOR).
    pub classified_edges: usize,
    /// Obligation ids present in the inventory but absent from the edge set
    /// — obligations for which the resolver emitted no edge (contract failure).
    pub missing: Vec<ObligationId>,
    /// Edge obligation ids present in the edge set but absent from the
    /// inventory (edges emitted without a corresponding obligation).
    pub extra: Vec<ObligationId>,
}

/// Full result of [`resolve_full_program`].
pub struct ProgramReport {
    /// All classified edges (whole-program scope: all source-bearing routines +
    /// all publisher routines in all apps).
    pub edges: Vec<ClassifiedEdge>,
    /// Coverage: distinct-id set equality between obligations and edges.
    pub coverage: Coverage,
    /// Taxonomy'd histogram over ALL edges.
    pub histogram: Histogram,
    /// Taxonomy'd histogram over PRIMARY-SCOPED edges only
    /// (edges whose `from.object.app == primary_app_ref`).
    pub primary_histogram: Histogram,
    /// ABI ingestion integrity: `AbiSymbol` route keys vs. raw dep
    /// SymbolReference. `None` = not computed (the resolve declared
    /// [`AbiIntegrity::Skip`]), never "no ABI routes": read it through
    /// [`ProgramReport::abi_integrity`], which panics on `None`.
    pub(crate) abi_integrity: Option<AbiIntegrityReport>,
    /// The workspace app's [`AppRef`] (use with [`is_primary_scope`]).
    pub primary_app_ref: AppRef,
    /// Count of publisher `EventFlow` edges SKIPPED by [`resolver::
    /// emit_event_flow_edges`]'s Task 1 dual-publisher source-overload-alias
    /// collision guard (sigfp-and-ambiguous-reclassification plan) —
    /// [`resolver::dual_publisher_alias_skip_count`]. Expected `0` outside
    /// the CDO-measured known dual-publisher pairs; a nonzero value beyond
    /// those signatures is a threshold alert (investigate, don't mask —
    /// collision-guard-observability addendum).
    pub event_flow_dual_publisher_alias_skips: usize,
    /// File paths of every parsed source file whose parse hit tree-sitter
    /// error recovery (`ParseStatus::Recovered`) — Task 3 (preprocessor
    /// foundations plan). ADDITIVE diagnostic, never gates resolution: see
    /// [`crate::snapshot::parse::recovered_file_paths`]'s doc for the
    /// absence-claim invariant this surfaces. Expected empty on a
    /// well-formed workspace; any entry means that file's IR may be missing
    /// content tree-sitter could not parse.
    pub recovered_files: Vec<String>,
    /// `"<publisher>/<name>@<version>: <message>"` of every loaded symbol-only
    /// dependency whose ABI (`SymbolReference.json`) failed to ingest, sorted
    /// ([`crate::program::graph::ProgramGraph::abi_ingest_errors`]). Such an app
    /// looks empty to the resolver, so calls into it count as `unknown`; this
    /// says why. Diagnostic only, never gates resolution (TLS-47).
    pub abi_ingest_errors: Vec<String>,
    /// T0.3 builtin-dispatch justification audit — see [`BuiltinDispatchAudit`]'s
    /// doc. ADDITIVE diagnostic: never consulted by `histogram`/
    /// `classify_obligation`, does not change any route/edge.
    pub builtin_dispatch_audit: BuiltinDispatchAudit,
    /// Per member call site, keyed by its obligation: the interface it
    /// dispatched over (engine-switch S3.2) and its receiver (S6.0). The edge
    /// itself does not carry them; the B3 adapter needs them.
    pub site_facts: SiteFactsByObligation,
    /// See [`ParenlessCalls`]: the workspace files' parens-less calls.
    pub parenless_calls: ParenlessCalls,
}

impl ProgramReport {
    /// The ABI-integrity check of this resolve.
    ///
    /// # Panics
    ///
    /// When the resolve declared [`AbiIntegrity::Skip`] (every command build
    /// and the workspace session do): "not computed" must never read as "no
    /// ABI routes".
    #[must_use]
    pub fn abi_integrity(&self) -> &AbiIntegrityReport {
        self.abi_integrity.as_ref().expect(
            "ABI integrity not computed: resolve with AbiIntegrity::Check \
             (resolve_full_program, or resolve_full_program_with(.., AbiIntegrity::Check))",
        )
    }
}

// ---------------------------------------------------------------------------
// Public functions
// ---------------------------------------------------------------------------

/// Returns `true` when the coverage contract holds: every obligation has
/// exactly one classified edge and no edge was emitted without an obligation.
pub fn coverage_holds(c: &Coverage) -> bool {
    c.missing.is_empty() && c.extra.is_empty()
}

/// Returns `true` when this edge's `from` routine belongs to the workspace
/// (primary) app — mirrors `--l3-call-graph-stats-cross-app` scoping.
pub fn is_primary_scope(edge: &ClassifiedEdge, primary_app_ref: AppRef) -> bool {
    edge.edge.from.object.app == primary_app_ref
}

// ---------------------------------------------------------------------------
// Core resolution
// ---------------------------------------------------------------------------

/// The record operations the program resolver emits an `ImplicitTrigger` edge
/// for. `ModifyAll`/`DeleteAll` (with RunTrigger) fire `OnModify`/`OnDelete`
/// once per row; leaving them out dropped those existing program edges from the
/// model (#96). One function decides on both sides of the adapter's join (#160
/// §4.4): the resolver stamps it on each record-op site, the model reads it for
/// its own record ops.
pub(crate) fn can_fire_trigger(op: &str) -> bool {
    matches!(
        op,
        "insert" | "modify" | "delete" | "modifyall" | "deleteall" | "validate" | "rename"
    )
}

/// ENG-628: a declaration in app `decl` may not be the one that runs for a caller in `from`:
/// another app's, while `from`'s closure is not complete (a dependency missing or loaded below
/// the version required; ENG-584's condition). A parens-less name it takes may be a field in one
/// version and a procedure in another.
fn version_unsure(decl: AppRef, from: AppRef, graph: &dyn GraphReads) -> bool {
    decl != from && !graph.closure_complete(from)
}

/// ENG-647: a table whose app may not be the version that runs ([`version_unsure`]) may hold a
/// field of a name its loaded scope lacks, so a parens-less read of the name (`if R.Delete
/// then`, `with R do if Delete then`) may be that field, not the operation (alc 18.0.41, probe
/// `/work/.al-sem/engine-notes/eng647/probe.md`: the method without the field, the field with it).
fn table_may_gain_field(table: &ObjectNodeId, from: &ObjectNode, graph: &dyn GraphReads) -> bool {
    version_unsure(table.app, from.id.app, graph)
}

/// ENG-1046: whether `table` surely has no procedure `name_lc` for a caller in `from`: none is
/// declared, whatever its access (two `#if` copies are one row with the first one's access), and
/// none can be missing: the table and its extensions are loaded, in the version that runs, with no
/// parse error, and no extension of a table not known declares the name.
fn table_surely_lacks_procedure(
    table: &ObjectNodeId,
    name_lc: &str,
    from: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    let Some(node) = graph.object_first(table) else {
        return false;
    };
    !version_unsure(table.app, from.id.app, graph)
        && !node.parse_incomplete
        && index
            .extensions_of(ObjectKind::TableExtension, &node.name.fold_identifier())
            .each()
            .map(|(e, _)| e)
            .chain(index.untargeted_table_extensions_in(graph, from))
            .chain(index.guid_targeted_table_extensions_in(graph, from))
            .all(|e| graph.object_first(e).is_none_or(|e| !e.parse_incomplete))
        && !index.table_scope_has_routine(graph, from, table, name_lc)
        && !crate::program::resolve::resolver::unplaced_extension_declares(
            from, name_lc, graph, index,
        )
}

/// ENG-628: a parens-less site's routes all bind procedures, one of them a table's or a table
/// extension's in a [`version_unsure`] app: the version that runs may hold a field there.
fn binds_version_unsure_table_procedure(
    routes: &[Route],
    from: AppRef,
    graph: &dyn GraphReads,
) -> bool {
    let table_kind =
        |kind: ObjectKind| matches!(kind, ObjectKind::Table | ObjectKind::TableExtension);
    !routes.is_empty()
        && routes.iter().all(|r| {
            matches!(
                r.target,
                RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
            )
        })
        && routes.iter().any(|r| match &r.target {
            RouteTarget::Routine(rid) => {
                table_kind(rid.object.kind) && version_unsure(rid.object.app, from, graph)
            }
            RouteTarget::AbiSymbol { key } => {
                table_kind(crate::program::abi_ingest::object_kind_from_abi_type(
                    &key.object_type,
                )) && version_unsure(key.app, from, graph)
            }
            _ => false,
        })
}

/// ENG-628: a parens-less member or bare read takes a field of a table it reaches, declared
/// in a [`version_unsure`] app: the version that runs may hold a procedure of the name there.
/// A member's table is its record receiver's; a bare name's is a table's or table extension's
/// own record, else the first implicit record (ENG-595's places, in order, those with implicit
/// `with` off skipped as the resolver skips them) whose table scope may have the field. A field
/// whose declaring object is not known (two `#if` declarations, an extension not targeted by
/// name) counts as unsure.
fn reads_version_unsure_field(
    shape: &CalleeShape,
    facts: &SiteFacts,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    from: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    if graph.closure_complete(from.id.app) {
        return false;
    }
    let unsure = |table: &ObjectNodeId, name_lc: &str| {
        index
            .table_scope_may_have_field(graph, from, table, name_lc)
            .then(|| {
                version_unsure(table.app, from.id.app, graph)
                    || index
                        .field_with_owner_in_table(graph, from, table, name_lc)
                        .is_none_or(|(_, owner)| version_unsure(owner.app, from.id.app, graph))
            })
    };
    match shape {
        CalleeShape::Member { method, .. } => match facts.receiver.as_ref().map(|r| &r.ty) {
            Some(ReceiverFactType::Record { table: Some(t) }) => {
                unsure(t, &method.fold_identifier()).unwrap_or(false)
            }
            _ => false,
        },
        CalleeShape::Bare { name } => {
            use crate::program::resolve::receiver::{ImplicitRec, ImplicitWith, implicit_rec_of};
            let name_lc = name.fold_identifier();
            if matches!(from.id.kind, ObjectKind::Table | ObjectKind::TableExtension) {
                return crate::program::resolve::resolver::implicit_rec_table_id(
                    from, graph, index,
                )
                .and_then(|t| unsure(&t, &name_lc))
                .unwrap_or(false);
            }
            for place in implicit_rec_of(routine, obj, from, graph, index) {
                if place.with == ImplicitWith::Off {
                    continue;
                }
                let ImplicitRec::Table { table, .. } = &place.rec else {
                    return false;
                };
                if let Some(u) = unsure(table, &name_lc) {
                    return u;
                }
            }
            false
        }
        _ => false,
    }
}

/// Whether a field of `table`'s scope takes the bare name `name_lc` in `from`. `Some(true)`: in
/// every build and in the version that runs. `Some(false)`: maybe. `None`: no, there is none, or
/// `from` cannot see it (ENG-631, alc 18.0.41 probes c2, c3: the search goes past such a field,
/// as past a procedure it cannot see).
/// ENG-628: a field another app declares, while `from`'s closure is not complete, may be a
/// procedure in the version that runs. The table's app counts too: the workspace's own extension
/// field on it passes the index, but the receiver's type may differ there (sol r2 P1-2).
fn table_field_takes_name(
    table: &ObjectNodeId,
    name_lc: &str,
    from: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<bool> {
    use crate::program::node_extract::Access;
    if !index.table_scope_may_have_field(graph, from, table, name_lc) {
        return None;
    }
    let Some((field, owner)) = index.field_with_owner_in_table(graph, from, table, name_lc) else {
        return Some(false);
    };
    // alc is not asked about an app's `Internal` field in a friend (`internalsVisibleTo`).
    let friends_internal = field.access == Some(Access::Internal)
        && owner.app != from.id.app
        && graph.is_friend(owner.app, from.id.app);
    if version_unsure(table.app, from.id.app, graph)
        || version_unsure(owner.app, from.id.app, graph)
        || field.access.is_none()
        || friends_internal
    {
        return Some(false);
    }
    use crate::program::resolve::resolver::{Seen, object_access_visible_from};
    match object_access_visible_from(&owner, field.access, &from.id, graph, index) {
        Seen::No => return None,
        Seen::NotKnown => return Some(false),
        Seen::Yes => {}
    }
    Some(
        crate::program::resolve::resolver::extension_app_seen(&owner, table, from.id.app, graph)
            && index.table_scope_field_in_every_build(graph, from, table, name_lc),
    )
}

/// ENG-682: whether a column of `query` takes the member name `name_lc` read without parentheses
/// (alc 18.0.41, probe c1: `Q.Open` is the column `Open`, `Q.Open()` the method). `Some(false)`:
/// maybe, when only some builds or versions have the column, or it has a `Method` (alc is not
/// asked). `None`: no such column. A query of an unsure version, or whose file has errors, may
/// have one that the loaded text lacks (`Some(false)`, as [`table_may_gain_field`]).
fn query_column_takes_name(
    query: &ObjectNodeId,
    name_lc: &str,
    from: AppRef,
    graph: &dyn GraphReads,
) -> Option<bool> {
    let node = graph.object_first(query)?;
    let unsure = version_unsure(query.app, from, graph);
    let mut columns = node
        .query_columns
        .iter()
        .filter(|c| c.name_lc.as_ref() == name_lc)
        .peekable();
    if columns.peek().is_none() {
        let may_have = query.kind == ObjectKind::Query && (unsure || node.parse_incomplete);
        return may_have.then_some(false);
    }
    Some(!unsure && columns.all(|c| !c.conditional && !c.field_lc.is_empty()))
}

/// ENG-631, ENG-197: whether a field takes a parens-less bare name before the procedure the call
/// search found for it (`routes`). alc 18.0.41 looks in the implicit records first, in order
/// (ENG-595's places), and in each at its procedures, then its fields (probe b6page); the call
/// search reads the procedures only. `Some(true)`: a field surely takes it. `Some(false)`: not
/// known (a field [`table_field_takes_name`] is not sure of, a place's procedure only some
/// builds hold, implicit `with` not known, a record that cannot be searched). `None`: `routes`
/// stand. A table's or table extension's own record is no such place. `own_run`: the call would
/// run the object itself (ENG-1059), which a field takes before too.
#[allow(clippy::too_many_arguments)] // the bare call's own lookup inputs.
fn field_takes_bare_name(
    name_lc: &str,
    routes: &[Route],
    own_run: bool,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    from: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    build: &[(String, bool)],
) -> Option<bool> {
    use crate::program::resolve::receiver::{ImplicitRec, ImplicitWith, implicit_rec_of};
    let finds_procedure = own_run
        || routes.iter().any(|r| {
            matches!(
                r.target,
                RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
            )
        });
    // The search met a record or a base that is not loaded, so it did not answer with the
    // procedure of the name that the own object, its base or a sibling extension declares; that
    // procedure may still take it.
    let own_undecided = !finds_procedure
        && routes.iter().any(|r| {
            matches!(
                r.evidence,
                Evidence::Unknown(UnknownReason::ReceiverOutOfClosure)
            )
        })
        && (index
            .routines_in_object(graph, &from.id, name_lc)
            .any(|rid| rid.params_count == 0)
            || crate::program::resolve::resolver::base_or_sibling_declares(
                from, name_lc, 0, graph, index,
            ));
    if !finds_procedure && !own_undecided {
        return None;
    }
    // No place so far has a procedure that takes the name in some builds only.
    let mut sure = true;
    for place in implicit_rec_of(routine, obj, from, graph, index) {
        if place.with == ImplicitWith::Off {
            continue;
        }
        let ImplicitRec::Table { table, .. } = &place.rec else {
            return Some(false);
        };
        match crate::program::resolve::resolver::table_scope_takes_bare_name(
            from, table, name_lc, graph, index, surface, build,
        ) {
            Some(true) => break,
            Some(false) => sure = false,
            None => {}
        }
        if let Some(field) = table_field_takes_name(table, name_lc, from, graph, index) {
            return Some(sure && field && place.with == ImplicitWith::On);
        }
    }
    own_undecided.then_some(false)
}

/// ENG-639, ENG-627: what `with X do` makes of a bare name. X's members come before every
/// other scope, the routine's variables included.
enum WithFrame {
    /// X's table scope (or the platform's Record methods) takes the name: the call `X.Name`.
    Member(CalleeShape),
    /// X's table declares a field of the name in every build: a field read.
    Field,
    /// X's table scope surely lacks the name: the scopes outside the `with` decide it.
    Outer,
    /// Not known here: X is not a record of one loaded table, the `with`s nest, the parse
    /// only suggests a `with`, or X's table scope may or may not take the name.
    Unsure,
}

/// The [`WithFrame`] of a bare site inside a `with`.
#[allow(clippy::too_many_arguments)]
fn with_frame(
    name: &str,
    site: &crate::program::resolve::extract::RawSiteV2,
    file: &al_syntax::ir::AlFile,
    text: &str,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    from: Option<&ObjectNode>,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
) -> WithFrame {
    let (Some(r), Some(from), WithState::InsideWith) = (site.with_receiver, from, site.with_state)
    else {
        return WithFrame::Unsure;
    };
    let receiver_text = text[file.ir.expr(r).origin.byte()].to_string();
    let globals = crate::program::body::ir_walk::routine_globals(obj, routine);
    // The receiver stands outside the one `with` it opens.
    let recv = infer_receiver_type(
        &receiver_text.fold_identifier(),
        routine,
        &globals,
        from,
        graph,
        index,
        Some((file, r)),
        Some((surface, WithState::NoWithProven)),
    );
    let ReceiverType::Record { table: Some(table) } = &recv else {
        return WithFrame::Unsure;
    };
    let name_lc = name.fold_identifier();
    // A parens-less name X's table declares as a field reads the field, before any Record method
    // of the name (ENG-25: `if Delete then` on a field `Delete`). With parentheses a field of the
    // name leaves the call not known here. ENG-631: so does a field this caller cannot see, or a
    // procedure of the name beside it: alc is not asked about them inside a `with`.
    if index.table_scope_may_have_field(graph, from, table, &name_lc) {
        if !site.parenless {
            return WithFrame::Unsure;
        }
        return if table_field_takes_name(table, &name_lc, from, graph, index) == Some(true)
            && crate::program::resolve::resolver::table_scope_takes_bare_name(
                from,
                table,
                &name_lc,
                graph,
                index,
                surface,
                file.ir.preproc_context(site.expr),
            )
            .is_none()
        {
            WithFrame::Field
        } else {
            WithFrame::Unsure
        };
    }
    // A record-operation name the object also declares as a routine reaches here `Bare` (the
    // extractor and the body walk leave it to the routine); as `X.Name` on a plain variable it
    // would record no operation, so its write would be lost. alc binds X's (probe p6): not
    // known here until the operation is built (Opus r1 P1).
    if crate::record_ops::record_op_type(&name_lc).is_some()
        && obj
            .routines
            .iter()
            .any(|x| x.name.eq_fold_identifier(&name_lc))
    {
        return WithFrame::Unsure;
    }
    let (_, routes) = resolve_member_with_args(
        &recv,
        &name_lc,
        site.arity,
        from,
        graph,
        index,
        surface,
        &[],
        &[],
    );
    if !routes.is_empty()
        && routes
            .iter()
            .all(|x| !matches!(x.target, RouteTarget::Unresolved))
    {
        // ENG-647: the version of X's table that runs may declare a field of a record operation's
        // name, which a parens-less read then takes instead of the platform's operation. Only
        // when the platform's method takes it here: a procedure the loaded scope binds is
        // ENG-628's (sol r2), and a builtin that writes nothing reads alike either way.
        if site.parenless
            && crate::record_ops::record_op_type(&name_lc).is_some()
            && routes
                .iter()
                .all(|x| matches!(x.target, RouteTarget::Builtin(_)))
            && table_may_gain_field(table, from, graph)
        {
            return WithFrame::Unsure;
        }
        // A procedure some builds OF THIS CALL lack leaves the name to the outer scope there
        // (alc p3). ENG-652 (sol r1): the shared rule, so its object's presence and the call's
        // own `#if` both count as met (a `with R do Foo()` under the `#if X` that declares the
        // X copy's `Foo` binds the member).
        let build = file.ir.preproc_context(site.expr);
        let in_every_build = routes.iter().all(|x| match &x.target {
            RouteTarget::Routine(rid) => crate::program::resolve::resolver::routine_in_every_build(
                rid, build, &from.id, graph, index,
            ),
            _ => true,
        });
        return if in_every_build {
            WithFrame::Member(CalleeShape::Member {
                receiver_text,
                method: name.to_string(),
                receiver: Some(r),
            })
        } else {
            WithFrame::Unsure
        };
    }
    // Only "no candidate at all" is a miss; an ambiguous set or an access exclusion is not.
    if !routes
        .iter()
        .all(|x| matches!(x.evidence, Evidence::Unknown(UnknownReason::CatalogMiss)))
    {
        return WithFrame::Unsure;
    }
    // A procedure of the name at another arity is no proof of absence either.
    if index.table_scope_has_routine(graph, from, table, &name_lc) {
        return WithFrame::Unsure;
    }
    // ENG-584: a package missing or too old, or an extension whose table is not known, may
    // add the name to X's table.
    if !graph.closure_complete(from.id.app)
        || crate::program::resolve::resolver::unplaced_extension_declares(
            from, &name_lc, graph, index,
        )
    {
        return WithFrame::Unsure;
    }
    // Outside the `with`, a parens-less name an implicit record's table may hold as a field is
    // that field before any procedure; the procedure search (`NoWithProven`) does not weigh it.
    if site.parenless {
        use crate::program::resolve::receiver::{ImplicitRec, ImplicitWith, implicit_rec_of};
        let field_place = implicit_rec_of(routine, obj, from, graph, index)
            .into_iter()
            .filter(|p| p.with != ImplicitWith::Off)
            .any(|p| match &p.rec {
                ImplicitRec::Table { table, .. } => {
                    index.table_scope_may_have_field(graph, from, table, &name_lc)
                }
                _ => true,
            });
        if field_place {
            return WithFrame::Unsure;
        }
    }
    WithFrame::Outer
}

/// Inline helper: an Unknown-evidence Unresolved route (resolution failure).
/// Task 3: `reason` is REQUIRED — every call site supplies a diagnostic
/// [`UnknownReason`].
fn unknown_route(reason: UnknownReason) -> Route {
    Route {
        target: RouteTarget::Unresolved,
        evidence: Evidence::Unknown(reason),
        conditions: vec![],
        witness: Witness::None,
        receiver_tier: None,
    }
}

/// Task 3: classify `CalleeShape::Unknown`'s decline reason from the raw
/// callee text. A `callee_text` with >=2 dot separators (`A.B.C`) is a
/// multi-segment receiver chain the extractor structurally cannot classify
/// into a `Member { receiver_text, method }` shape (which only ever captures
/// ONE dot); anything else reaching `Unknown` is some other unclassifiable
/// call expression shape.
fn unclassified_callee_reason(callee_text: &str) -> UnknownReason {
    if callee_text.matches('.').count() >= 2 {
        UnknownReason::CompoundReceiver
    } else {
        UnknownReason::UnclassifiedCallee
    }
}

/// The kinds whose objects a method other than `Run` and `RunModal` runs (ENG-1174).
const DATASET_KINDS: [ObjectKind; 3] = [ObjectKind::Report, ObjectKind::XmlPort, ObjectKind::Query];

/// What an open call site may reach (#63, spec
/// `2026-10-13-callgraph-export-design.md` §4.5): empty when the site's routes
/// name every target. A site is open when a route is `Unknown`/`Unresolved` or
/// the shape is `DynamicOpen`; a route to a catalog builtin that runs user code
/// ([`dispatching_builtin`]) adds that builtin's bound. A record operation on an
/// unresolved table is bounded in the `RecordOp` arm itself, where the table
/// lookup happens.
///
/// A member call named like a record operation or a run is bounded by that
/// meaning AND by name: the extractor classifies a record operation only on a
/// known record variable (`extract::classify_call`), so `X.Insert(true)` on a
/// call result, a Dictionary value or a Variant arrives here as a member call,
/// and an untracked `X` may as well be a codeunit with a procedure `Insert`.
/// ENG-1174: a run is every method that starts an object (`dataset::starts_object`): `Q.Open` that
/// may be a column's value, or `R.SaveAsPdf(X)` that may be the report's own procedure, still may
/// run the object's triggers. `may_run` is what the receiver's type allows; without it, any object
/// of a kind with such a method. (`Run` and `RunModal` keep the bound "any object".)
///
/// Round-3 c02: a record bound is read with the site's arguments
/// (`trigger_rule(method)`): a RunTrigger left out or a literal `false` runs
/// no table trigger, only the platform table events
/// ([`OpenBound::RecordEvents`]).
pub(crate) fn site_open_bounds(
    site: &CalleeShape,
    arity: usize,
    shape: DispatchShape,
    routes: &[Route],
    may_run: Option<&MayRun>,
    trigger_rule: &dyn Fn(&str) -> crate::program::resolve::applicability::TriggerSiteRule,
) -> Vec<OpenBound> {
    let mut out: Vec<OpenBound> = Vec::new();
    for r in routes {
        if let RouteTarget::Builtin(bid) = &r.target {
            match dispatching_builtin(bid) {
                Some(DispatchingBuiltin::Run(kind)) => {
                    out.push(OpenBound::Run { kind: Some(kind) })
                }
                Some(DispatchingBuiltin::Record(op)) => {
                    // `RecordRef::modify` → `modify`, `Record::deleteall` → `deleteall`.
                    let method = bid.0.rsplit("::").next().unwrap_or(op);
                    out.push(OpenBound::record(op, &trigger_rule(method)));
                }
                None => {}
            }
        }
    }
    let open = shape == DispatchShape::DynamicOpen
        || routes.iter().any(|r| {
            r.evidence.kind() == EvidenceKind::Unknown || r.target == RouteTarget::Unresolved
        });
    if open {
        let by_name = |name: &str, out: &mut Vec<OpenBound>| {
            let name_lc = name.fold_identifier();
            if let Some(op) = record_trigger_op(&name_lc) {
                out.push(OpenBound::record(op, &trigger_rule(&name_lc)));
            }
            if matches!(name_lc.as_str(), "run" | "runmodal") {
                out.push(OpenBound::Run { kind: None });
            } else if let Some(MayRun::Object(object)) = may_run {
                out.push(OpenBound::Object(object.clone()));
            } else {
                // ENG-1174: the other methods that run an object, each of one or two kinds.
                for kind in DATASET_KINDS {
                    if matches!(may_run, Some(MayRun::Kind(known)) if *known != kind) {
                        continue;
                    }
                    if crate::program::resolve::dataset::starts_object(kind, &name_lc) {
                        out.push(OpenBound::Run { kind: Some(kind) });
                    }
                }
            }
            out.push(OpenBound::Name { name_lc, arity });
        };
        match site {
            CalleeShape::Bare { name } => by_name(name, &mut out),
            CalleeShape::Member { method, .. } => by_name(method, &mut out),
            CalleeShape::ObjectRun { object_kind, .. } => out.push(OpenBound::Run {
                kind: match object_kind.as_str() {
                    "Codeunit" => Some(ObjectKind::Codeunit),
                    "Page" => Some(ObjectKind::Page),
                    "Report" => Some(ObjectKind::Report),
                    "XmlPort" => Some(ObjectKind::XmlPort),
                    "Query" => Some(ObjectKind::Query),
                    _ => None,
                },
            }),
            CalleeShape::RecordOp { op: method, .. } => {
                let method_lc = method.fold_identifier();
                if let Some(op) = record_trigger_op(&method_lc) {
                    out.push(OpenBound::record(op, &trigger_rule(&method_lc)));
                }
            }
            CalleeShape::Commit | CalleeShape::Unknown => out.push(OpenBound::Any),
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Derive [`SetCompleteness`] from the shape for member and similar calls.
/// ENG-173: what the platform fit check ([`platform_record_fit::platform_can_take`]) reads of each
/// argument of a call on a record of `table`: whether it is a field of the table scope, and its
/// type class from `args_info` (`arg_dispatch`'s typing).
///
/// [`platform_record_fit::platform_can_take`]: crate::program::resolve::platform_record_fit::platform_can_take
fn record_arg_facts(
    call_args: &[al_syntax::ir::ExprId],
    args_info: &[ArgDispatchInfo],
    file: &al_syntax::ir::AlFile,
    from: &ObjectNode,
    table: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Vec<crate::program::resolve::platform_record_fit::ArgFacts> {
    use crate::program::resolve::platform_record_fit::{ArgClass, ArgFacts};
    use al_syntax::ir::ExprKind;
    call_args
        .iter()
        .enumerate()
        .map(|(k, &e)| {
            let mut x = e;
            while let ExprKind::Parenthesized(inner) = &file.ir.expr(x).kind {
                x = *inner;
            }
            // A field reference is a name; a literal or an operator expression never is. A member,
            // a call, an index or anything else is left open.
            let field = match &file.ir.expr(x).kind {
                // No field only when the name is a declared variable of the caller and no field
                // of the table scope: a system field (`SystemId`, `SystemModifiedAt`, …) is in
                // no table's declarations (Fable on ENG-173), so a name the scope does not
                // declare either may still be one.
                ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => (args_info
                    .get(k)
                    .is_some_and(|i| i.var_passable)
                    && !index.table_scope_may_have_field(graph, from, table, &n.fold_identifier()))
                .then_some(false),
                ExprKind::Literal(_)
                | ExprKind::Unary { .. }
                | ExprKind::Binary { .. }
                | ExprKind::RangeExpr { .. }
                | ExprKind::DatabaseReference(..)
                | ExprKind::QualifiedEnum { .. } => Some(false),
                _ => None,
            };
            let class = ArgClass::of(args_info.get(k));
            ArgFacts { field, class }
        })
        .collect()
}

/// ENG-1187: [`record_arg_facts`] for a bare call named like a record method, on its implicit
/// record. Empty (not known) for another name, a record whose table is not known, or several
/// records (a dataitem's and the request page's). An argument whose type is not certain
/// (`sure_args`) rules nothing out.
#[allow(clippy::too_many_arguments)] // `record_arg_facts`' inputs, the name, the routine and its records.
fn bare_record_arg_facts(
    name_lc: &str,
    call_args: &[al_syntax::ir::ExprId],
    args_info: &[ArgDispatchInfo],
    sure_args: &[SureArg],
    file: &al_syntax::ir::AlFile,
    routine: &al_syntax::ir::RoutineDecl,
    from: &ObjectNode,
    places: &[crate::program::resolve::receiver::RecPlace],
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Vec<crate::program::resolve::platform_record_fit::ArgFacts> {
    use crate::program::resolve::receiver::{ImplicitRec, infer_implicit_rec};
    if call_args.is_empty() || record_catalog_route(name_lc).is_none() {
        return Vec::new();
    }
    let table = match places {
        [] => match infer_implicit_rec(routine, from, graph, index) {
            ReceiverType::Record { table } => table,
            _ => None,
        },
        [one] => match &one.rec {
            ImplicitRec::Table { table, .. } => Some(table.clone()),
            ImplicitRec::Unsearchable { .. } => None,
        },
        _ => None,
    };
    let mut facts = table.map_or_else(Vec::new, |t| {
        record_arg_facts(call_args, args_info, file, from, &t, graph, index)
    });
    for (f, sure) in facts.iter_mut().zip(sure_args) {
        if *sure == SureArg::No {
            f.field = None;
            f.class = crate::program::resolve::platform_record_fit::ArgClass::Unknown;
        }
    }
    facts
}

/// Whether a page, report, query or XmlPort has a platform method `name_lc`.
fn of_the_object(name_lc: &str) -> bool {
    use crate::program::resolve::member_catalog::{MemberCatalogKind, member_builtin};
    [
        FrameworkKind::PageInstance,
        FrameworkKind::ReportInstance,
        FrameworkKind::QueryInstance,
        FrameworkKind::XmlPortInstance,
    ]
    .iter()
    .any(|k| member_builtin(MemberCatalogKind::Framework(k), name_lc))
}

/// Whether a record has a platform method `name_lc`.
fn of_a_record(name_lc: &str) -> bool {
    use crate::program::resolve::member_catalog::{MemberCatalogKind, member_builtin};
    member_builtin(MemberCatalogKind::Record, name_lc)
}

/// ENG-1187: whether the procedure `target` is no sure answer to the bare call `name_lc` from
/// `routine` of `obj`, whatever the arguments: a platform method comes first (alc 18.0.41, asked
/// for every name in the compiler's own file, in each kind of object).
fn platform_comes_first(
    name_lc: &str,
    arity: usize,
    obj: &al_syntax::ir::ObjectDecl,
    routine: &al_syntax::ir::RoutineDecl,
    from: &ObjectNodeId,
    has_record: bool,
    target: &RoutineNodeId,
) -> bool {
    use crate::program::resolve::member_catalog::{MemberCatalogKind, member_builtin};
    let in_request_page = |o: &al_syntax::ir::Origin| {
        obj.request_pages
            .iter()
            .any(|rp| rp.byte().contains(&o.byte().start))
    };
    match target.object.kind {
        // `CurrFieldNo.ToText()`.
        ObjectKind::Table | ObjectKind::TableExtension => {
            name_lc == "totext"
                && matches!(from.kind, ObjectKind::Table | ObjectKind::TableExtension)
        }
        // The record's, from runtime 18.
        _ if name_lc == "isdirty" && has_record => true,
        // `Run(<record>)` runs `OnRun`; only a codeunit with a `TableNo` has it.
        ObjectKind::Codeunit => {
            name_lc == "run" && arity == 1 && obj.properties.iter().any(|p| p.name == "tableno")
        }
        ObjectKind::Report | ObjectKind::ReportExtension | ObjectKind::XmlPort => {
            // A request page's own methods, in it.
            in_request_page(&routine.origin)
                && member_builtin(
                    MemberCatalogKind::Framework(&FrameworkKind::PageInstance),
                    name_lc,
                )
                // A procedure of a request page is seen in it alone: one of this object, or of
                // another report, whose declaration isn't at hand.
                || (of_a_record(name_lc) || of_the_object(name_lc))
                    && (target.object != *from
                        || obj.routines.iter().any(|r| {
                            r.name.eq_fold_identifier(name_lc) && in_request_page(&r.origin)
                        }))
        }
        _ => false,
    }
}

/// ENG-1187: for each argument of the bare call `name_lc`, whether the type `arg_dispatch` gives it
/// is certain. Empty for a name no platform method of a record or of the own object has: nobody asks.
///
/// A name is certain when one declaration alone can be meant: a local or parameter, a global that
/// is no field, system field, procedure or method of an implicit record nor a method of the object,
/// or a field of the one record. This is a closed list, each entry asked of alc 18.0.41 (a name, an
/// array's element, `Rec.<field>`, a literal or operation): everything else is not certain.
#[allow(clippy::too_many_arguments)] // the call, the names in scope and its records.
fn sure_arg_types(
    name_lc: &str,
    call_args: &[al_syntax::ir::ExprId],
    file: &al_syntax::ir::AlFile,
    routine: &al_syntax::ir::RoutineDecl,
    globals: &[al_syntax::ir::VarDecl],
    from: &ObjectNode,
    places: &[crate::program::resolve::receiver::RecPlace],
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Vec<SureArg> {
    use crate::program::resolve::receiver::{
        ImplicitRec, ImplicitWith, infer_implicit_rec, unquote_identifier,
    };
    use al_syntax::ir::ExprKind;
    if call_args.is_empty() || !(of_a_record(name_lc) || of_the_object(name_lc)) {
        return Vec::new();
    }
    // The tables whose members a bare name may be; `None`: one that is not known.
    let mut tables: Vec<Option<ObjectNodeId>> = places
        .iter()
        .filter(|p| p.with != ImplicitWith::Off)
        .map(|p| match &p.rec {
            ImplicitRec::Table { table, .. } => Some(table.clone()),
            ImplicitRec::Unsearchable { .. } => None,
        })
        .collect();
    if places.is_empty()
        && let ReceiverType::Record { table } = infer_implicit_rec(routine, from, graph, index)
    {
        tables.push(table);
    }
    let one_signature = routine.body.is_none_or(|b| file.ir.signature_complete(b));
    let sure_name = |n: &str| -> SureArg {
        let is = |x: &str| x.eq_fold_identifier(n);
        // A variable of one `#if` arm: without it the name is another's.
        let in_one_arm = |v: &al_syntax::ir::VarDecl| {
            let mut wrappers = file.ir.var_wrappers_from(&v.origin, &routine.origin);
            is(&v.name) && wrappers.next().is_some()
        };
        if routine.locals.iter().chain(globals).any(in_one_arm) {
            return SureArg::No;
        }
        if routine.locals.iter().any(|v| is(&v.name)) {
            return SureArg::Declared;
        }
        if routine.params.iter().any(|p| is(&p.name)) || routine.return_name().is_some_and(is) {
            return if one_signature {
                SureArg::Declared
            } else {
                SureArg::No
            };
        }
        // A request page's own variables, for one, are not among the globals.
        if routine.body.is_some_and(|b| !file.ir.globals_complete(b)) {
            return SureArg::No;
        }
        let global = globals.iter().any(|v| is(&v.name));
        let lc = unquote_identifier(n).fold_identifier();
        let record = !global && matches!(lc.as_str(), "rec" | "xrec");
        // A dataitem is typed as its record, also where a field has its name and comes first.
        if from.dataitems.iter().any(|d| d.name_lc == lc.as_str()) {
            return SureArg::No;
        }
        // In no table's declarations, but a field or a method of each.
        let of_each_table = lc == "systemrowversion"
            || of_a_record(&lc)
            || crate::program::model::workspace::SYSTEM_FIELDS
                .iter()
                .any(|f| f.0 == lc.as_str());
        if of_the_object(&lc) || of_each_table && !(global && tables.is_empty()) {
            return SureArg::No;
        }
        let mut fields = 0;
        for t in &tables {
            let Some(t) = t else { return SureArg::No };
            if index.table_scope_has_routine(graph, from, t, &lc) {
                return SureArg::No;
            }
            if index.table_scope_may_have_field(graph, from, t, &lc) {
                if global || record || !index.table_scope_field_in_every_build(graph, from, t, &lc)
                {
                    return SureArg::No;
                }
                fields += 1;
            }
        }
        match (global || record, fields) {
            (true, _) => SureArg::Declared,
            (false, 1) => SureArg::Field,
            _ => SureArg::No,
        }
    };
    call_args
        .iter()
        .map(|&e| {
            let mut x = e;
            while let ExprKind::Parenthesized(inner) = &file.ir.expr(x).kind {
                x = *inner;
            }
            let name_of = |e: al_syntax::ir::ExprId| match &file.ir.expr(e).kind {
                ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => Some(n.as_str()),
                _ => None,
            };
            match &file.ir.expr(x).kind {
                ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => sure_name(n),
                ExprKind::Literal(_)
                | ExprKind::Unary { .. }
                | ExprKind::Binary { .. }
                | ExprKind::DatabaseReference(..) => SureArg::Value,
                // An element of an array.
                ExprKind::Index { base, .. } => match name_of(*base).map(&sure_name) {
                    Some(SureArg::Declared) => SureArg::Declared,
                    _ => SureArg::No,
                },
                ExprKind::Member { object, member, .. } => {
                    let member_lc = unquote_identifier(member).fold_identifier();
                    match (name_of(*object), tables.as_slice()) {
                        (Some(base), [Some(t)])
                            if base.eq_fold_identifier("rec")
                                && sure_name(base) == SureArg::Declared
                                && !index.table_scope_has_routine(graph, from, t, &member_lc)
                                && index.table_scope_field_in_every_build(
                                    graph, from, t, &member_lc,
                                ) =>
                        {
                            SureArg::Field
                        }
                        _ => SureArg::No,
                    }
                }
                _ => SureArg::No,
            }
        })
        .collect()
}

/// ENG-1201: whether the extension `o`'s base is not known and a table that its record may be of
/// declares a procedure named `name_lc`, which would run in place of the platform's (ENG-173).
fn a_possible_own_table_declares(
    o: &ObjectNode,
    name_lc: &str,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    o.base_varies()
        && crate::program::resolve::receiver::possible_own_tables(o, graph, index)
            .iter()
            .any(|t| index.table_scope_has_routine(graph, o, t, name_lc))
}

/// ENG-173: whether the table procedure(s) `routes` resolved for a call of the record method
/// `method_lc` HIDE the platform method ([`platform_record_fit::platform_hidden_by`]: exactly an
/// overload's parameter types, alc AL0524). A symbol-only routine carries no parameter types, so
/// only its parameter count can tell, and only zero parameters are certain. ENG-651: it hides
/// only in the builds that have it, so a procedure some build of the call site (`build`, in
/// object `from`) lacks hides nothing for certain: the platform method is the other reading.
///
/// [`platform_record_fit::platform_hidden_by`]: crate::program::resolve::platform_record_fit::platform_hidden_by
fn table_procedure_hides(
    routes: &[Route],
    method_lc: &str,
    build: &[(String, bool)],
    from: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    hides_where_it_exists(routes, method_lc, graph)
        && routes.iter().all(|r| match &r.target {
            RouteTarget::Routine(id) => crate::program::resolve::resolver::routine_in_every_build(
                id, build, from, graph, index,
            ),
            _ => true,
        })
}

/// [`table_procedure_hides`] by the parameter types alone, for a caller that knows the call's
/// build has the procedures.
pub(crate) fn hides_where_it_exists(
    routes: &[Route],
    method_lc: &str,
    graph: &dyn GraphReads,
) -> bool {
    !routes.is_empty()
        && routes.iter().all(|r| {
            let types: Vec<String> = match &r.target {
                RouteTarget::Routine(id) => match graph.routine(id) {
                    Some(node) if !node.param_sig_key.is_empty() => {
                        node.param_sig_key.split('|').map(str::to_string).collect()
                    }
                    _ if id.params_count == 0 => Vec::new(),
                    _ => return false,
                },
                // A symbol-only procedure is an `AbiSymbol` route with no parameter types (sol
                // r2 on ENG-173): only zero parameters are certain.
                RouteTarget::AbiSymbol { key } if key.params_count == 0 => Vec::new(),
                _ => return false,
            };
            crate::program::resolve::platform_record_fit::platform_hidden_by(method_lc, &types)
        })
}

fn completeness_for_shape(shape: DispatchShape) -> SetCompleteness {
    match shape {
        DispatchShape::Exact => SetCompleteness::Complete,
        DispatchShape::Polymorphic => SetCompleteness::Partial {
            reason: OpenWorldReason::ReverseDependentImplementers,
        },
        DispatchShape::DynamicOpen => SetCompleteness::Partial {
            reason: OpenWorldReason::RuntimeTypeUnbounded,
        },
        DispatchShape::Multicast => SetCompleteness::Partial {
            reason: OpenWorldReason::ReverseDependentExtensions,
        },
        // Task 3 (sigfp-and-ambiguous-reclassification plan): a same-object
        // overload-ambiguity candidate set is a SNAPSHOT-ENUMERATED, CLOSED
        // set — unlike Polymorphic's open-world reverse-dependent
        // implementers, no future dependent app can add another overload
        // candidate to an already-compiled object. `Complete`, not `Partial`.
        DispatchShape::AmbiguousOverload | DispatchShape::OverloadByBuild => {
            SetCompleteness::Complete
        }
    }
}

/// T0.3 builtin-dispatch audit: classify one `CalleeShape::Member` call's
/// ALREADY-RESOLVED `routes` for the "entry-dispatching builtin absorbed a
/// statically-named target" bug class (see
/// `member_catalog::ENTRY_DISPATCH_BUILTIN_IDS`'s doc for the two classifier
/// gaps this makes visible). Returns `None` when no route in `routes`
/// actually landed on a flagged catalog entry — a no-op for the
/// overwhelming majority of member calls, including every OTHER
/// `PageInstance`/`ReportInstance` method (`SetRecord`, `Caption`, …).
///
/// Fail-closed (T0.3 constraint): a flagged method whose target cannot be
/// PROVEN static returns `Indeterminate`, never a guessed `Flagged`.
///
/// - `recv == ReceiverType::Object { kind, name_lc, .. }` (a declared
///   Page/Report-typed variable/param/global receiver, or the `CurrPage.
///   <part>.Page` subpage shape): the target is the receiver's OWN resolved
///   type — 100% proven, no argument inspection needed. `Flagged`.
/// - `recv == ReceiverType::Framework(PageInstance | ReportInstance)` (the
///   literal `Page`/`CurrPage`/`Report`/`CurrReport` singleton receiver,
///   `receiver.rs:714-715`): the target can ONLY come from a
///   `Page::"X"`/`Report::"X"`-shaped first argument
///   ([`static_database_reference_target`]). `Flagged` when present,
///   `Indeterminate` otherwise (e.g. a runtime variable/expression argument
///   — dynamic dispatch, or zero args — `CurrPage`/`CurrReport` self-dispatch,
///   deliberately not claimed as a foreign target by this audit).
/// - Any other receiver shape reaching a flagged route (not expected given
///   `member_catalog.rs`'s receiver-name-gated `Framework` mapping, but
///   fail-closed rather than assumed impossible): `Indeterminate`.
fn builtin_dispatch_finding(
    recv: &ReceiverType,
    method_lc: &str,
    routes: &[Route],
    file: &al_syntax::ir::AlFile,
    call_args: &[al_syntax::ir::ExprId],
) -> Option<BuiltinDispatchFinding> {
    let flagged = routes.iter().any(|r| match &r.target {
        RouteTarget::Builtin(bid) => is_entry_dispatch_builtin(bid),
        _ => false,
    });
    if !flagged {
        return None;
    }
    match recv {
        ReceiverType::Object { kind, name_lc, .. } => Some(BuiltinDispatchFinding::Flagged {
            object: format!("{kind:?}::{name_lc}"),
            method: method_lc.to_string(),
        }),
        ReceiverType::Framework(
            fk @ (FrameworkKind::PageInstance | FrameworkKind::ReportInstance),
        ) => {
            let kind_str = match fk {
                FrameworkKind::PageInstance => "Page",
                FrameworkKind::ReportInstance => "Report",
                _ => unreachable!("guarded by the outer match arm"),
            };
            match static_database_reference_target(file, call_args) {
                Some((target, _, _)) => Some(BuiltinDispatchFinding::Flagged {
                    object: format!("{kind_str}::{}", target.fold_identifier()),
                    method: method_lc.to_string(),
                }),
                None => Some(BuiltinDispatchFinding::Indeterminate {
                    method: method_lc.to_string(),
                }),
            }
        }
        _ => Some(BuiltinDispatchFinding::Indeterminate {
            method: method_lc.to_string(),
        }),
    }
}

/// The one table a local RecordRef receiver holds
/// ([`crate::program::recordref_table`]): every binding it gets in `routine`
/// resolves to the same table from the caller's app. `None` when a binding
/// may be anything else, resolves to no table, or two disagree.
#[allow(clippy::too_many_arguments)]
fn recordref_constant_table<'g>(
    receiver_text: &str,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    file: &al_syntax::ir::AlFile,
    obj_node: &ObjectNode,
    caller_app: AppRef,
    graph: &'g dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<&'g ObjectNode> {
    use crate::program::recordref_table::{Binding, local_recordref_bindings};
    let mut table: Option<ObjectNodeId> = None;
    for b in local_recordref_bindings(file, routine, receiver_text)? {
        let t = match b {
            Binding::Table {
                reference,
                is_name,
                namespace,
            } => {
                if namespace.is_some_and(|n| {
                    !surely_in_namespace(caller_app, ObjectKind::Table, &reference, &n, graph)
                }) {
                    return None;
                }
                crate::program::resolve::resolver::object_run_target(
                    caller_app,
                    ObjectKind::Table,
                    &reference,
                    is_name,
                    graph,
                    index,
                )?
                .id
                .clone()
            }
            Binding::GetTable(var) => match infer_receiver_type(
                &var.fold_identifier(),
                routine,
                &crate::program::body::ir_walk::routine_globals(obj, routine),
                obj_node,
                graph,
                index,
                None,
                None,
            ) {
                ReceiverType::Record { table: Some(t) } => t,
                _ => return None,
            },
        };
        match &table {
            None => table = Some(t),
            Some(x) if *x == t => {}
            Some(_) => return None,
        }
    }
    graph.object_first(&table?)
}

/// ENG-1059: the object a call runs when the running object names itself (`CurrPage.RunModal()`,
/// `CurrReport.Run()`, `currXMLport.Export()`, `this.Run()`, a bare `Run()`): its own object, an
/// extension's base for an extension. BC 28.4: a report, XMLport and codeunit run their own
/// triggers in the same instance; an open page answers that this same page is open already.
///
/// `routes`: what the receiver alone gave. Only a run whose object it does not name (a catalog
/// run), or a name found nowhere, is the object's own run: a procedure of the name wins.
/// `singleton`: the receiver is `Curr…` of this kind, never the keyword (`Page.Run(Id)`).
/// `None` too where the base is not known, and for a bare or `this.` call in a request page
/// (whose run it is there was not measured): the call stays as it was.
#[allow(clippy::too_many_arguments)] // the call's own lookup inputs.
fn own_object_run(
    from: &ObjectNode,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    singleton: Option<&FrameworkKind>,
    method_lc: &str,
    routes: &[Route],
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<ReceiverType> {
    if singleton.is_none()
        && obj
            .request_pages
            .iter()
            .any(|rp| rp.byte().contains(&routine.origin.byte().start))
    {
        return None;
    }
    let own = match crate::program::resolve::receiver::extension_base_object(from, graph, index) {
        None => from,
        // The version of the base that runs may declare the name (`Curr…` binds to no procedure).
        Some(_) if singleton.is_none() && !graph.closure_complete(from.id.app) => return None,
        Some(base) => base?,
    };
    let kind = own.id.kind;
    let names_itself = singleton.is_none_or(|fk| {
        matches!(
            (fk, kind),
            (FrameworkKind::PageInstance, ObjectKind::Page)
                | (FrameworkKind::ReportInstance, ObjectKind::Report)
                | (FrameworkKind::XmlPortInstance, ObjectKind::XmlPort)
        )
    });
    // Not proven by a test: with this left out every test still passes. The lookup through the
    // object's type decides by the arguments itself whether an own procedure is meant. Tried: an
    // own procedure with the call's parameters and with others, public and local, in a codeunit
    // and in a page extension, and one under `#if`. It stays so that a call left open for
    // another reason is not taken for the object's own run.
    let unnamed = !routes.is_empty()
        && routes.iter().all(|r| match &r.target {
            // The second: a bare `Export()` met the catalog of every type's methods.
            RouteTarget::Builtin(b) => {
                matches!(dispatching_builtin(b), Some(DispatchingBuiltin::Run(_)))
                    || b.0 == method_lc
            }
            // Found nowhere; a codeunit's or report's search ends with "and no record here".
            _ => matches!(
                r.evidence,
                Evidence::Unknown(
                    UnknownReason::MemberNotFound
                        | UnknownReason::CodeunitTableNoExcluded
                        | UnknownReason::ReportRecExcluded
                )
            ),
        });
    (names_itself && unnamed && crate::program::resolve::dataset::starts_object(kind, method_lc))
        .then(|| ReceiverType::Object {
            kind,
            name_lc: own.name.fold_identifier(),
            id: Some(own.id.clone()),
        })
}

/// Resolve one call-site obligation to `(kind, shape, completeness, routes,
/// builtin_dispatch_finding)`. The 5th element is the T0.3 audit signal
/// (`Some` only from the `CalleeShape::Member` arm — see
/// [`builtin_dispatch_finding`]); every other arm returns `None`.
#[allow(clippy::too_many_arguments)]
fn resolve_call_site_obligation(
    shape: &CalleeShape,
    arity: usize,
    callee_text: &str,
    obj_node_opt: Option<&ObjectNode>,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    // The app that owns the calling body (engine-switch S7.1): the primary app,
    // or a dependency for owning-app body resolution.
    caller_app: AppRef,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    with_state: WithState,
    // ENG-639, ENG-627: the one `with` around a bare call surely lacks its name
    // ([`WithFrame::Outer`]), so the name is resolved as outside it. Its arguments keep
    // `with_state`: the receiver's fields may name them.
    outer_of_with: bool,
    // Task 2 enabling primitive: the parsed `AlFile` this obligation's call
    // site was extracted from, so a `CalleeShape::Member.receiver` `ExprId`
    // can be dereferenced into `infer_receiver_type`'s `receiver_expr` param.
    // Task 3 is the first consumer (Step 5, `Func().Method()` compound
    // receivers) — Steps 0-4 remain unaffected.
    file: &al_syntax::ir::AlFile,
    // argtype-dispatch-and-page-catalog plan, Task 2: the call site's raw
    // argument expression ids (`RawSiteV2::args`), typed ONCE below into
    // `ArgDispatchInfo` and threaded to `resolve_bare_with_args`/
    // `resolve_member_with_args` so `resolve_in_object`'s fail-closed pick
    // has real argument evidence to work with.
    call_args: &[al_syntax::ir::ExprId],
    // S9.0e: the call site's build context (`Ir::preproc_context`), for the
    // overload build narrowing in `resolve_in_object`.
    build: &[(String, bool)],
    // Engine-switch S3.2 / S6.0: the member arm fills the interface (for an
    // `Interface`-typed receiver) and the receiver fact.
    facts_out: &mut SiteFacts,
    // Engine-switch S3.4: the file's source text, so a record operation's
    // `Validate` field argument can be read (`TriggerSiteRule`).
    text: &str,
    // The record-op arm fills the routes of the site's `TableEvent` edge (the
    // table's platform-event publishers, `resolve_table_events`); every other
    // arm leaves it empty.
    table_events_out: &mut Vec<Route>,
    // ENG-837: a page run's arm fills the routes of the site's `PlatformEvent` edge (the
    // events the run and its parts raise, `page_part_triggers`); every other leaves it empty.
    page_events_out: &mut Vec<Route>,
    // ENG-691: the record-op arm sets it for the platform's `SetFilter` (a record operation, so
    // its edge carries no `Record::setfilter` catalog route): `Some(table)`, the receiver's
    // table when known, for the site's `PlatformEvent` edge. Every other site leaves `None`.
    setfilter_out: &mut Option<Option<ObjectNodeId>>,
    // ENG-1046: the table of a receiver that is a record, never a RecordRef.
    record_table_out: &mut Option<ObjectNodeId>,
) -> (
    EdgeKind,
    DispatchShape,
    SetCompleteness,
    Vec<Route>,
    Option<BuiltinDispatchFinding>,
) {
    // Built ONCE per obligation (not per-arm): SOURCE-tier only (`arg_
    // dispatch`'s own SymbolOnly gate lives in `resolve_in_object`, but
    // there is nothing to type at all without a resolved calling object).
    // Task 2 review fix: `with_state` threads into arg typing too — a bare-
    // identifier arg can be REBOUND by an enclosing `with` block, exactly
    // the hazard `resolve_bare`'s Step 3 with-guard already exists to close
    // for bare CALLS (see `arg_dispatch`'s module doc, "`with`-scope gate
    // for bare-identifier args").
    // ENG-246 (Fable r2 N1): the globals this routine sees by name (a `TableNo` `OnRun` hides a global `Rec`).
    let globals = crate::program::body::ir_walk::routine_globals(obj, routine);
    let args_info: Vec<ArgDispatchInfo> = match obj_node_opt {
        Some(obj_node) => arg_dispatch::type_call_args(
            call_args,
            file,
            routine,
            &globals,
            &obj_node.id,
            graph,
            index,
            surface,
            with_state,
        ),
        None => Vec::new(),
    };

    // ENG-595 (review sol finding 6a): a bare record operation in a page extension whose
    // record may be switched off, where the base page or a sibling declares the name, is
    // resolved as the bare call it is spelled as.
    let as_bare;
    let mut record_op_as_call = false;
    let shape = match (shape, obj_node_opt) {
        (
            CalleeShape::RecordOp {
                op, receiver: None, ..
            },
            Some(obj_node),
        ) if crate::program::resolve::resolver::bare_record_op_is_a_call(
            routine,
            obj,
            obj_node,
            &op.fold_identifier(),
            arity,
            graph,
            index,
        ) =>
        {
            as_bare = CalleeShape::Bare { name: op.clone() };
            record_op_as_call = true;
            &as_bare
        }
        _ => shape,
    };
    // ENG-1059: a bare `Run()` that binds to nothing else runs the object itself, as
    // `this.Run()` does. Not where a `with`, a declared name (a dataitem, an XMLport element) or
    // an implicit record's procedure in a package that is not loaded may take the name.
    let as_own;
    let mut own_bare = false;
    let shape = match (shape, obj_node_opt) {
        (CalleeShape::Bare { name }, Some(obj_node))
            if (outer_of_with || with_state == WithState::NoWithProven)
                && crate::program::resolve::dataset::starts_object(
                    obj_node
                        .id
                        .kind
                        .extension_base_kind()
                        .unwrap_or(obj_node.id.kind),
                    &name.fold_identifier(),
                ) =>
        {
            let name_lc = name.fold_identifier();
            let places = crate::program::resolve::receiver::implicit_rec_of(
                routine, obj, obj_node, graph, index,
            );
            let (_, routes) = resolve_bare_with_args(
                obj_node,
                &name_lc,
                arity,
                graph,
                index,
                surface,
                WithState::NoWithProven,
                &args_info,
                build,
                &places,
                &mut facts_out.bare_scope_complete,
                &[],
                &[],
            );
            let records_searched = places
                .iter()
                .all(|p| p.with == crate::program::resolve::receiver::ImplicitWith::Off)
                || (graph.closure_complete(obj_node.id.app)
                    && !crate::program::resolve::resolver::unplaced_extension_declares(
                        obj_node, &name_lc, graph, index,
                    ));
            let undeclared = || {
                infer_receiver_type(
                    &name_lc, routine, &globals, obj_node, graph, index, None, None,
                ) == ReceiverType::Unknown
            };
            if records_searched
                && own_object_run(
                    obj_node, routine, obj, None, &name_lc, &routes, graph, index,
                )
                .is_some()
                && undeclared()
            {
                own_bare = true;
                as_own = CalleeShape::Member {
                    receiver_text: "this".to_string(),
                    method: name.clone(),
                    receiver: None,
                };
                &as_own
            } else if routes
                .iter()
                .any(|r| matches!(&r.target, RouteTarget::Builtin(b) if b.0 == name_lc))
            {
                // The catalog of every type's methods is no answer for `Export()`: open, as `Run()`.
                return (
                    EdgeKind::Call,
                    DispatchShape::Exact,
                    completeness_for_shape(DispatchShape::Exact),
                    vec![unknown_route(UnknownReason::MemberNotFound)],
                    None,
                );
            } else {
                shape
            }
        }
        _ => shape,
    };

    match shape {
        CalleeShape::Bare { name } => {
            let name_lc = name.fold_identifier();
            // Task 4 (sigfp-and-ambiguous-reclassification plan): thread the
            // REAL shape `resolve_bare` determined through — a bare call is
            // `DispatchShape::Exact` in every case except a genuine
            // same-object overload ambiguity, which is now
            // `DispatchShape::AmbiguousOverload` (previously hardcoded
            // `Exact` unconditionally, which would have mislabeled the
            // multi-route ambiguous case). `completeness_for_shape` maps
            // BOTH `Exact` and `AmbiguousOverload` to `SetCompleteness::
            // Complete`, so this is behavior-preserving for every other
            // shape.
            let (shape, routes) = if let Some(obj_node) = obj_node_opt {
                // The routine's implicit records (ENG-595).
                let places = crate::program::resolve::receiver::implicit_rec_of(
                    routine, obj, obj_node, graph, index,
                );
                let sure_args = sure_arg_types(
                    &name_lc, call_args, file, routine, &globals, obj_node, &places, graph, index,
                );
                let record_args = bare_record_arg_facts(
                    &name_lc, call_args, &args_info, &sure_args, file, routine, obj_node, &places,
                    graph, index,
                );
                let found = resolve_bare_with_args(
                    obj_node,
                    &name_lc,
                    arity,
                    graph,
                    index,
                    surface,
                    if outer_of_with {
                        WithState::NoWithProven
                    } else {
                        with_state
                    },
                    &args_info,
                    build,
                    &places,
                    &mut facts_out.bare_scope_complete,
                    &record_args,
                    &sure_args,
                );
                let not_sure = |r: &Route| {
                    matches!(&r.target, RouteTarget::Routine(id) if platform_comes_first(
                        &name_lc, arity, obj, routine, &obj_node.id, !places.is_empty(), id,
                    ))
                };
                if found.1.iter().any(not_sure) {
                    (
                        DispatchShape::Exact,
                        vec![unknown_route(UnknownReason::BindingUndecided)],
                    )
                } else {
                    found
                }
            } else {
                (
                    DispatchShape::Exact,
                    vec![unknown_route(UnknownReason::IndexIntegrationGap)],
                )
            };
            if record_op_as_call {
                // The body walk classed the site a record operation; ENG-173's facts make it a
                // call to these routes. When they name procedures only, the record is not the
                // receiver: no record operation runs. Otherwise (undecided) both may.
                facts_out.rare_mut().table_procedure = Some(TableProcedure {
                    shape: shape.beside(DispatchShape::Exact),
                    routes: routes.clone(),
                });
                facts_out.rare_mut().platform_cannot = routes
                    .iter()
                    .all(|r| matches!(r.target, RouteTarget::Routine(_)));
            }
            (
                EdgeKind::Call,
                shape,
                completeness_for_shape(shape),
                routes,
                None,
            )
        }

        CalleeShape::Member {
            receiver_text,
            method,
            receiver,
        } => {
            let receiver_lc = receiver_text.fold_identifier();
            let method_lc = method.fold_identifier();
            let mut finding: Option<BuiltinDispatchFinding> = None;
            let (member_shape, mut routes) = if let Some(obj_node) = obj_node_opt {
                let recv = if own_bare {
                    ReceiverType::SelfObject
                } else {
                    infer_receiver_type(
                        &receiver_lc,
                        routine,
                        &globals,
                        obj_node,
                        graph,
                        index,
                        receiver.map(|id| (file, id)),
                        Some((surface, with_state)),
                    )
                };
                if let ReceiverType::Record { table: Some(t) } = &recv {
                    *record_table_out = Some(t.clone());
                }
                if let ReceiverType::Interface { name_lc, .. } = &recv {
                    facts_out.rare_mut().interface = Some(name_lc.clone());
                    facts_out.rare_mut().interface_binding = recv.interface_binding(graph);
                }
                let (mut s, mut r) = resolve_member_with_args(
                    &recv, &method_lc, arity, obj_node, graph, index, surface, &args_info, build,
                );
                // ENG-1059: the object runs itself: as through a variable of its type.
                let own = match &recv {
                    ReceiverType::SelfObject => {
                        own_object_run(obj_node, routine, obj, None, &method_lc, &r, graph, index)
                    }
                    ReceiverType::Framework(fk) if receiver_lc.starts_with("curr") => {
                        own_object_run(
                            obj_node,
                            routine,
                            obj,
                            Some(fk),
                            &method_lc,
                            &r,
                            graph,
                            index,
                        )
                    }
                    _ => None,
                };
                let recv = match own {
                    Some(own) => {
                        (s, r) = resolve_member_with_args(
                            &own, &method_lc, arity, obj_node, graph, index, surface, &args_info,
                            build,
                        );
                        if let ReceiverType::Object { kind, .. } = &own {
                            facts_out.rare_mut().own_run = Some(*kind);
                        }
                        own
                    }
                    None => recv,
                };
                facts_out.receiver = Some(receiver_fact(
                    &recv,
                    // A bare call has no receiver: never a variable named `This`.
                    if own_bare { "" } else { &receiver_lc },
                    routine,
                    &globals,
                    obj_node,
                    graph,
                    index,
                ));
                // ENG-173: the table's procedure was found before the catalog, but it only
                // overloads the platform method of its name; alc binds by the arguments (BC 28.4:
                // `E.Find('-')` runs the platform over a user `Find(Text)`). When the platform may
                // take the call too, both may run.
                if let ReceiverType::Record { table: Some(tid) } = &recv
                    && !r.is_empty()
                    && r.iter().all(|x| {
                        matches!(
                            x.target,
                            RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
                        )
                    })
                    && let Some(platform) = record_catalog_route(&method_lc)
                {
                    let facts =
                        record_arg_facts(call_args, &args_info, file, obj_node, tid, graph, index);
                    // Not when the table's procedure has exactly an overload's types: it hides
                    // the platform method (alc AL0524; BC 28.4 ran a table's `GetFilters()`).
                    if crate::program::resolve::platform_record_fit::platform_can_take(
                        &method_lc, &facts,
                    ) == Some(crate::program::resolve::platform_record_fit::Fit::May)
                        && !table_procedure_hides(&r, &method_lc, build, &obj_node.id, graph, index)
                    {
                        // ENG-707: exactly one of the two binds, never both: by the build when
                        // the procedure is not in every build of the call (ENG-651), else by the
                        // argument types (ENG-173).
                        let why = if r.iter().all(|x| match &x.target {
                            RouteTarget::Routine(id) => {
                                crate::program::resolve::resolver::routine_in_every_build(
                                    id,
                                    build,
                                    &obj_node.id,
                                    graph,
                                    index,
                                )
                            }
                            _ => true,
                        }) {
                            crate::program::resolve::edge::Condition::AmbiguousDispatch
                        } else {
                            crate::program::resolve::edge::Condition::SomeBuilds
                        };
                        r.push(platform);
                        crate::program::resolve::edge::mark_two_readings(&mut r, why);
                        // ENG-707 review r1 (sol P1, Opus P2): one call of a closed set, the
                        // table's procedures and the platform method, exactly one binding: an
                        // Exact edge, never the table's own overload set (`AmbiguousOverload`),
                        // which counts `ambiguousResolved` and holds no platform method.
                        s = s.beside(DispatchShape::Exact);
                    }
                }
                if matches!(recv, ReceiverType::Record { table: None })
                    && a_possible_own_table_declares(obj_node, &method_lc, graph, index)
                {
                    r = vec![unknown_route(UnknownReason::ReceiverOutOfClosure)];
                }
                finding = builtin_dispatch_finding(&recv, &method_lc, &r, file, call_args);
                // ENG-12 (ENG-06 review gap (b)): a record operation on a
                // record no variable names (a call's result,
                // `GetRef().Modify(true)`, `GetRef().FindFirst()`; an array
                // element and `this.X` are record operations,
                // `record_ops::receiver_variable`). On CDO a few such sites, all in
                // dependency code and all RecordRef results
                // (`GetRef().Modify()`).
                // A known table: a record operation of its own
                // (`CallResultRecord`, built by the model as ENG-06's
                // `FieldRef.Validate` is); a RecordRef: an honest open dispatch;
                // a table not loaded: one unresolved route. Never a definite `no`.
                let trigger_op = crate::program::resolve::edge::record_trigger_op(&method_lc);
                // ENG-26: the declared type of a base object's protected var
                // this receiver names, if it does.
                let inherited: Option<String> = receiver
                    .and_then(|id| crate::record_ops::receiver_variable(&file.ir, id))
                    .filter(|v| !v.starts_with("this."))
                    .and_then(|v| inherited_protected_type(&v, obj_node, graph, index));
                // ENG-663: a report extension's base dataitem this receiver names (receiver
                // Step 2b through the base; a protected var of the name comes first, as there),
                // with its `UseTemporary`: like a protected var, no receiver set of this file
                // holds it, so its operation is built here.
                let base_dataitem: Option<Option<bool>> = receiver
                    .filter(|_| {
                        inherited.is_none()
                            && obj_node.id.kind == ObjectKind::ReportExtension
                            && matches!(recv, ReceiverType::Record { .. } | ReceiverType::RecordRef)
                            && (trigger_op.is_some()
                                || crate::record_ops::touches_table(&method_lc)
                                || matches!(method_lc.as_str(), "setrange" | "setfilter"))
                    })
                    .and_then(|id| crate::record_ops::receiver_variable(&file.ir, id))
                    .filter(|v| !v.starts_with("this."))
                    .map(|v| v.fold_identifier())
                    .filter(|v| {
                        crate::program::resolve::receiver::resolve_dataitem_source_table(
                            v, obj_node, graph, index,
                        )
                        .is_some()
                    })
                    .map(|v| {
                        crate::program::resolve::receiver::report_dataitem_temporary(
                            &v, obj_node, graph, index,
                        )
                    });
                // ENG-655 (sol r1): a dataitem of the base the receiver names, whose table is
                // not known (`#if` arms on different tables, a same-named procedure): the
                // receiver is not typed, so a parens-less `if Item.Delete then` would read as a
                // value and drop. Kept as one unresolved call (`unknown`, never `no`), as
                // ENG-26 keeps a protected var of a table not loaded.
                if inherited.is_none()
                    && obj_node.id.kind == ObjectKind::ReportExtension
                    && matches!(recv, ReceiverType::Unknown)
                    && (trigger_op.is_some()
                        || crate::record_ops::touches_table(&method_lc)
                        || matches!(method_lc.as_str(), "setrange" | "setfilter"))
                    && receiver
                        .and_then(|id| crate::record_ops::receiver_variable(&file.ir, id))
                        .filter(|v| !v.starts_with("this."))
                        .is_some_and(|v| {
                            crate::program::resolve::receiver::report_names_dataitem(
                                &v.fold_identifier(),
                                obj_node,
                                graph,
                                index,
                            )
                            // ENG-670: a base whose dataitems cannot be listed may hold it.
                            || crate::program::resolve::receiver::report_base_dataset_unknown(
                                obj_node, graph, index,
                            )
                        })
                {
                    facts_out.inherited_protected = true;
                }
                // ENG-26 (review): a filter too, whose FlowField reads its
                // source table (`Other.SetRange(Total, 1)`).
                if (trigger_op.is_some()
                    || crate::record_ops::touches_table(&method_lc)
                    || matches!(method_lc.as_str(), "setrange" | "setfilter"))
                    && matches!(recv, ReceiverType::Record { .. } | ReceiverType::RecordRef)
                    // Not a variable (`X`, `X[i]`): those are record operations.
                    // A `this.X` that reaches here is one a same-named local
                    // shadows in the receiver sets: the resolver typed it from
                    // the globals, so it takes this path (ENG-12 review round 3).
                    // ENG-26: nor is a base object's `protected var` record in
                    // an extension: no receiver set holds it (the body walk
                    // sees one file), so its operation is built here, typed by
                    // the variable's own declared table (receiver Step 2c).
                    && receiver.is_some_and(|id| {
                        match crate::record_ops::receiver_variable(&file.ir, id) {
                            None => true,
                            Some(v) if v.starts_with("this.") => true,
                            Some(_) => inherited.is_some() || base_dataitem.is_some(),
                        }
                    })
                {
                    facts_out.inherited_protected = inherited.is_some() || base_dataitem.is_some();
                    let table_node = match &recv {
                        ReceiverType::Record { table: Some(tid) } => graph.object_first(tid),
                        _ => None,
                    };
                    // ENG-479 (sol r3): only routes to a table procedure of the
                    // method's name (ENG-173: it hides the platform method, or
                    // the platform cannot take the call): no platform operation
                    // runs, so none is made (`GetRow().DeleteLinks()` with a
                    // table's own `DeleteLinks()` deletes no link).
                    let platform_may_run = r.is_empty()
                        || r.iter().any(|x| {
                            !matches!(
                                x.target,
                                RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
                            )
                        });
                    match (table_node, &recv) {
                        _ if !platform_may_run => {}
                        // A known table: the call stays the builtin call, and the
                        // model makes the operation a record operation of its
                        // own (`CallResultRecord`): its table, triggers (by the
                        // site's RunTrigger rule) and table events, through the
                        // ordinary record-operation path. No gap.
                        (Some(table_node), _)
                            if let Some(op) = crate::record_ops::record_op_type(&method_lc) =>
                        {
                            let mut triggers = Vec::new();
                            let mut code_not_loaded = false;
                            if trigger_op.is_some() {
                                let (_, _, mut trig) = resolve_implicit_trigger(
                                    &method_lc, table_node, graph, index, surface,
                                );
                                let rule =
                                    crate::program::resolve::applicability::TriggerSiteRule::of(
                                        &method_lc, call_args, file, text,
                                    );
                                trig.retain(|t| match &t.target {
                                    RouteTarget::Routine(id) => rule.admits(id),
                                    _ => true,
                                });
                                triggers = trig;
                                facts_out.rare_mut().validate_field = rule.validate_field.clone();
                                // ENG-15/16 (ENG-69 folded): the shared check.
                                code_not_loaded = trigger_op_opens_unseen_code(
                                    &method_lc, &rule, table_node, graph, index,
                                );
                            }
                            facts_out.rare_mut().call_result_record = Some(CallResultRecord {
                                op,
                                table: Some(table_node.id.clone()),
                                // A protected var's declaration says whether it
                                // is temporary; a call's result does not.
                                // The keyword only, never a word of a table's
                                // name (`Record "A temporary B"`, `Record Temporary`).
                                // ENG-663: a base dataitem's `UseTemporary` (unknown when
                                // its declarations disagree).
                                temporary: inherited
                                    .as_deref()
                                    .map(crate::program::model::workspace::declares_temporary)
                                    .or(base_dataitem.flatten()),
                                triggers,
                                table_events:
                                    crate::program::resolve::resolver::resolve_table_events(
                                        &method_lc, table_node, graph,
                                    ),
                                code_not_loaded,
                            });
                        }
                        // ENG-479 (sol r2): a write that runs no trigger and
                        // raises no table event (the link family, `Truncate`)
                        // on a RecordRef or a table not loaded: its operation
                        // all the same. The call stays the builtin call; the
                        // link family writes Record Link whatever the
                        // receiver, a `Truncate` a table that does not resolve.
                        (None, _)
                            if trigger_op.is_none()
                                && matches!(
                                    crate::record_ops::record_builtin_access(&method_lc),
                                    Some(crate::record_ops::DbAccess::Write(_))
                                ) =>
                        {
                            if let Some(op) = crate::record_ops::record_op_type(&method_lc) {
                                facts_out.rare_mut().call_result_record = Some(CallResultRecord {
                                    op,
                                    table: None,
                                    temporary: None,
                                    triggers: Vec::new(),
                                    table_events: Vec::new(),
                                    code_not_loaded: false,
                                });
                            }
                        }
                        // A RecordRef result: its table is runtime-typed, an
                        // honest open dispatch (no route, `DynamicOpen`).
                        (None, ReceiverType::RecordRef) => {
                            r = Vec::new();
                            s = DispatchShape::DynamicOpen;
                        }
                        // A record of a table not loaded: one unresolved route,
                        // never a definite `no`.
                        _ => {
                            r = vec![unknown_route(UnknownReason::CompoundReceiver)];
                            s = DispatchShape::Exact;
                        }
                    }
                }
                // B9: a `FieldRef.Validate(…)` validates a field of the table
                // the FieldRef holds.
                if r.iter().any(|rt| {
                    matches!(&rt.target, RouteTarget::Builtin(b) if b.0 == "FieldRef::validate")
                }) {
                    facts_out.rare_mut().field_ref_validate = Some(field_ref_validate(
                        *receiver, routine, obj, file, obj_node, caller_app, graph, index,
                        surface,
                    ));
                }
                // ENG-1174: a receiver of another known type runs no report, XMLport or query.
                // (A report extension runs its base report.)
                let known_kind = match &recv {
                    ReceiverType::Object { kind, .. } if *kind != ObjectKind::ReportExtension => {
                        Some(*kind)
                    }
                    ReceiverType::Interface { .. } => Some(ObjectKind::Interface),
                    ReceiverType::Record { .. } => Some(ObjectKind::Table),
                    _ => None,
                };
                if let Some(kind) = known_kind
                    && DATASET_KINDS
                        .iter()
                        .any(|k| crate::program::resolve::dataset::starts_object(*k, &method_lc))
                {
                    facts_out.rare_mut().may_run = Some(MayRun::Kind(kind));
                }
                // B4 + B6: whether the call starts its object, by the member
                // arm's own rule (`resolver::member_starts_object`), and the
                // dataset that start runs.
                if let ReceiverType::Object { kind, name_lc, id } = &recv
                    && crate::program::resolve::dataset::starts_object(*kind, &method_lc)
                    && let Some(target) = crate::program::resolve::resolver::object_receiver_target(
                        kind,
                        name_lc,
                        id.as_ref(),
                        obj_node,
                        graph,
                    )
                {
                    facts_out.starts_object =
                        crate::program::resolve::resolver::member_starts_object(
                            *kind, &method_lc, arity, &args_info, target, obj_node, graph, index,
                            surface, build,
                        );
                    facts_out.rare_mut().dataset_run =
                        member_dataset_run(*kind, &method_lc, target, facts_out.starts_object);
                    facts_out.rare_mut().may_run = Some(MayRun::Object(target.id.clone()));
                    if *kind == ObjectKind::Page && s == DispatchShape::Multicast {
                        facts_out.rare_mut().part_triggers =
                            crate::program::resolve::resolver::page_part_triggers(
                                std::slice::from_ref(&target.id),
                                graph,
                                index,
                                surface,
                                page_events_out,
                            );
                    }
                    if facts_out.starts_object == crate::program::resolve::dataset::ObjectStart::Yes
                    {
                        facts_out.rare_mut().start_method = Some(method_lc.clone());
                    }
                    // ENG-21: `Rep.Run()`/`Rep.RunModal()` may show the request
                    // page (a variable's `UseRequestPage(false)` is not read:
                    // the page may show, the safe side).
                    facts_out.request_page_may_cancel = *kind == ObjectKind::Report
                        && facts_out.starts_object
                            != crate::program::resolve::dataset::ObjectStart::No
                        && crate::program::resolve::resolver::request_page_may_cancel(
                            &method_lc, target, None,
                        );
                }
                // An empty `Multicast` from an object receiver is a run of an
                // object that declares no entry trigger (`dispatch_entry_trigger`).
                if s == DispatchShape::Multicast
                    && r.is_empty()
                    && let ReceiverType::Object { kind, name_lc, id } = &recv
                {
                    facts_out.rare_mut().run_target =
                        crate::program::resolve::resolver::object_receiver_target(
                            kind,
                            name_lc,
                            id.as_ref(),
                            obj_node,
                            graph,
                        )
                        .map(|o| o.id.clone());
                }
                if let (Some((iref, binding)), Some(receiver)) =
                    (recv.interface_binding(graph), receiver)
                {
                    let cx = crate::program::resolve::closed_enum::ClosedEnumCx {
                        file,
                        routine,
                        obj,
                        globals: &globals,
                        from_object: obj_node,
                        graph,
                        index,
                        surface,
                        with_state,
                    };
                    facts_out.rare_mut().interface_closed_over =
                        crate::program::resolve::closed_enum::closed_over(
                            &cx, *receiver, &binding, &r,
                        );
                    // G28: an internal interface no unloaded app can implement
                    // reaches exactly its routes, whatever the receiver holds.
                    // ENG-152: only an interface the receiver provably names.
                    let real = |x: &Route| {
                        !matches!(x.target, RouteTarget::Unresolved)
                            && !matches!(x.evidence, Evidence::Unknown(_))
                    };
                    if facts_out.rare().interface_closed_over.is_empty()
                        && !r.is_empty()
                        && r.iter().all(real)
                        && let Some(i) = binding.exact()
                        && graph.is_closed_internal_interface(i)
                    {
                        facts_out.rare_mut().interface_closed_over = vec![i.clone()];
                    }
                    // G30: an object global its own codeunit alone writes.
                    if facts_out.rare().interface_closed_over.is_empty() {
                        facts_out.rare_mut().interface_holder =
                            crate::program::resolve::interface_holder::holder_sources(
                                &cx, *receiver, &binding,
                            );
                    }
                    facts_out.rare_mut().interface_unmapped_enums =
                        index.unmapped_enum_implementers(graph, &binding, &iref);
                }
                (s, r)
            } else {
                (
                    DispatchShape::Exact,
                    vec![unknown_route(UnknownReason::IndexIntegrationGap)],
                )
            };
            // Task 3: a COMPOUND `receiver_text` (`A.B.C`, an UNQUOTED `.`
            // segment separator) means Phase A was asked to type a
            // multi-segment/compound receiver chain — AL variable/singleton/
            // framework/dataitem names never contain an unquoted dot, so
            // `infer_receiver_type` structurally cannot match one (except the
            // narrow `CurrPage.<part>.Page` shape, which resolves and never
            // reaches here). Relabel the generic `UntrackedReceiver` tag with
            // the more specific `CompoundReceiver` in that case.
            //
            // `is_atomic_receiver_token` (dataitem-receivers plan, Task 1)
            // replaces the naive `receiver_lc.contains('.')` check here: a
            // QUOTED receiver with an EMBEDDED period
            // (`"Sales Cr.Memo Header Filter"`) is a single ATOMIC identifier,
            // not a compound chain, so it must NOT be relabeled
            // `CompoundReceiver` — the naive check mislabeled it before this
            // fix, hiding a real dataitem-name receiver behind the wrong
            // Unknown reason.
            if !is_atomic_receiver_token(&receiver_lc) {
                for r in &mut routes {
                    if matches!(
                        r.evidence,
                        Evidence::Unknown(UnknownReason::UntrackedReceiver)
                    ) {
                        r.evidence = Evidence::Unknown(UnknownReason::CompoundReceiver);
                    }
                }
            }
            // #264: an interface receiver proven to hold only closed-enum values
            // reaches exactly its routes (spec §4); routes are unchanged.
            let completeness = if facts_out.rare().interface_closed_over.is_empty() {
                completeness_for_shape(member_shape)
            } else {
                SetCompleteness::Complete
            };
            (EdgeKind::Call, member_shape, completeness, routes, finding)
        }

        CalleeShape::ObjectRun {
            object_kind,
            target_ref,
            target_is_name,
            target_namespace,
            ..
        } => {
            // A keyword run starts its object (`extract::classify_call` made
            // it an `ObjectRun` by `dataset::starts_object`; ENG-266: a declared
            // receiver name never reaches here, `resolve_file_obligations` made it a
            // member call; an undecided one keeps the run).
            facts_out.starts_object = crate::program::resolve::dataset::ObjectStart::Yes;
            let okind_opt = match object_kind.as_str() {
                "Codeunit" => Some(ObjectKind::Codeunit),
                "Page" => Some(ObjectKind::Page),
                "Report" => Some(ObjectKind::Report),
                "XmlPort" => Some(ObjectKind::XmlPort),
                "Query" => Some(ObjectKind::Query),
                _ => None,
            };
            // ENG-1302: a target that isn't surely in the namespace written before it is not
            // known, as a run-time one. The one place that decides it for a keyword run.
            let named = match (target_ref, target_namespace, okind_opt) {
                (Some(t), Some(n), Some(kind)) => {
                    surely_in_namespace(caller_app, kind, t, n, graph)
                }
                (_, Some(_), None) => false,
                _ => true,
            };
            let target_ref = if named { target_ref } else { &None };
            // `Page.Run(0, Rec)` / `Page.RunModal(0, Rec)`: the lookup page of
            // `Rec`'s table, when that is a workspace table.
            let lookup = (okind_opt == Some(ObjectKind::Page) && target_ref.is_none())
                .then(|| zero_page_table(call_args, file, routine, obj, obj_node_opt, graph, index))
                .flatten()
                .and_then(|t| graph.lookup_pages(&t).map(|pages| (t, pages)));
            let method_lc = callee_text
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .fold_identifier();
            if let Some((table, pages)) = lookup {
                facts_out.rare_mut().start_method = Some(method_lc);
                let mut runs: Vec<(Option<ObjectNodeId>, Vec<Route>)> = Vec::new();
                // The lookup pages the run may show (ENG-828: their parts run too).
                let mut shown: Vec<ObjectNodeId> = Vec::new();
                let named =
                    |v: &str| match crate::program::impact_graph::facts::property_object_ref(v) {
                        crate::program::node_extract::ObjectRef::Id(n) => (n.to_string(), false),
                        crate::program::node_extract::ObjectRef::Name { raw, .. } => (raw, true),
                    };
                for v in pages {
                    let (text, is_name) = named(v);
                    let (_, _, mut r) = resolve_object_run(
                        caller_app,
                        ObjectKind::Page,
                        Some(&text),
                        is_name,
                        graph,
                        index,
                        surface,
                    );
                    let page = crate::program::resolve::resolver::object_run_target(
                        caller_app,
                        ObjectKind::Page,
                        &text,
                        is_name,
                        graph,
                        index,
                    );
                    // ENG-593, ENG-933: a page whose file has errors may have lost its trigger,
                    // so none left is not "runs nothing", whatever another lookup page runs.
                    if let Some(p) = page
                        && p.parse_incomplete
                        && r.is_empty()
                    {
                        r.push(crate::program::resolve::resolver::opaque_entry_route(
                            &p.id,
                            "onopenpage",
                        ));
                    }
                    shown.extend(page.map(|p| p.id.clone()));
                    runs.push((page.map(|p| p.id.clone()), r));
                }
                // ENG-933: a table whose file has errors and that names no lookup page may have
                // lost the property: any page may be the one shown.
                if graph
                    .object_first(&table)
                    .is_some_and(|t| t.parse_incomplete && t.lookup_pages.is_empty())
                {
                    runs.push((
                        None,
                        vec![crate::program::resolve::resolver::opaque_entry_route(
                            &table,
                            "onopenpage",
                        )],
                    ));
                }
                let unsure = lookup_page_unsure(&table, graph, index);
                if !unsure.is_empty() {
                    runs.push((None, vec![unknown_route(UnknownReason::BuildUnsure)]));
                    let pages = unsure.iter().flat_map(|o| &o.lookup_pages).filter_map(|v| {
                        let (text, is_name) = named(v);
                        let page = crate::program::resolve::resolver::object_run_target(
                            caller_app,
                            ObjectKind::Page,
                            &text,
                            is_name,
                            graph,
                            index,
                        );
                        page.map(|p| p.id.clone())
                    });
                    facts_out.rare_mut().either_base_hosts = pages.collect();
                }
                // ENG-869: one run shows one of the pages, so only what each of them shows is
                // certain. A page that is not found may be the one shown: then none is.
                let certain = if runs.iter().any(|(p, _)| p.is_none()) {
                    Vec::new()
                } else {
                    crate::program::resolve::resolver::pages_shown_by_all(&shown, graph, index)
                };
                let may = |p: &ObjectNodeId| !certain.contains(p);
                for (page, r) in &mut runs {
                    if page.as_ref().is_some_and(may) {
                        for r in r {
                            if !r.conditions.contains(&Condition::AmbiguousDispatch) {
                                r.conditions.push(Condition::AmbiguousDispatch);
                                r.conditions.sort();
                            }
                        }
                    }
                }
                facts_out.rare_mut().part_triggers =
                    crate::program::resolve::resolver::part_triggers_from(
                        &shown,
                        &certain,
                        graph,
                        index,
                        surface,
                        page_events_out,
                    );
                // A table with no lookup page: the platform shows a page of its
                // own, which runs no AL code (`program_calls`' empty run).
                let rare = facts_out.rare_mut();
                if runs.iter().all(|(_, r)| r.is_empty()) {
                    rare.run_target = Some(table);
                }
                rare.part_hosts = runs
                    .iter()
                    .filter(|(_, r)| r.is_empty())
                    .filter_map(|(p, _)| p.clone())
                    .map(|p| (p.clone(), may(&p)))
                    .collect();
                let routes: Vec<Route> = runs.into_iter().flat_map(|(_, r)| r).collect();
                // A table extension outside the program may set another page.
                (
                    EdgeKind::Run,
                    DispatchShape::Multicast,
                    SetCompleteness::Partial {
                        reason: OpenWorldReason::ReverseDependentExtensions,
                    },
                    routes,
                    None,
                )
            } else if let Some(okind) = okind_opt {
                // B6: `Report.Run(Report::X)`, `Xmlport.Import(Xmlport::X, …)`.
                if let (Some(mode), Some(t)) = (dataset_mode(okind, &method_lc), target_ref) {
                    let mode = xmlport_run_direction(mode, call_args, file);
                    facts_out.rare_mut().dataset_run =
                        crate::program::resolve::resolver::object_run_target(
                            caller_app,
                            okind,
                            t,
                            *target_is_name,
                            graph,
                            index,
                        )
                        .map(|o| DatasetRun {
                            object: o.id.clone(),
                            mode,
                            effects: Vec::new(),
                        });
                }
                let (shape, completeness, mut routes) = resolve_object_run(
                    caller_app,
                    okind,
                    target_ref.as_deref(),
                    *target_is_name,
                    graph,
                    index,
                    surface,
                );
                // ENG-19: `Report.RunRequestPage(…)` runs its request page only.
                crate::program::resolve::resolver::retain_started_triggers(&mut routes, &method_lc);
                facts_out.rare_mut().start_method = Some(method_lc.clone());
                // ENG-21: a request page shown may be cancelled before
                // `OnPreReport`; the second argument is `RequestWindow`.
                if okind == ObjectKind::Report
                    && let Some(t) = target_ref
                    && let Some(report) = crate::program::resolve::resolver::object_run_target(
                        caller_app,
                        okind,
                        t,
                        *target_is_name,
                        graph,
                        index,
                    )
                {
                    let request_window =
                        call_args.get(1).and_then(|&a| match &file.ir.expr(a).kind {
                            al_syntax::ir::ExprKind::Literal(al_syntax::ir::Literal::Bool(b)) => {
                                Some(*b)
                            }
                            _ => None,
                        });
                    facts_out.request_page_may_cancel =
                        crate::program::resolve::resolver::request_page_may_cancel(
                            &method_lc,
                            report,
                            request_window,
                        );
                }
                if okind == ObjectKind::Page
                    && shape == DispatchShape::Multicast
                    && let Some(t) = target_ref
                    && let Some(page) = crate::program::resolve::resolver::object_run_target(
                        caller_app,
                        okind,
                        t,
                        *target_is_name,
                        graph,
                        index,
                    )
                {
                    facts_out.rare_mut().part_triggers =
                        crate::program::resolve::resolver::page_part_triggers(
                            std::slice::from_ref(&page.id),
                            graph,
                            index,
                            surface,
                            page_events_out,
                        );
                }
                if shape == DispatchShape::Multicast
                    && routes.is_empty()
                    && let Some(t) = target_ref
                {
                    facts_out.rare_mut().run_target =
                        crate::program::resolve::resolver::object_run_target(
                            caller_app,
                            okind,
                            t,
                            *target_is_name,
                            graph,
                            index,
                        )
                        .map(|o| o.id.clone());
                }
                (EdgeKind::Run, shape, completeness, routes, None)
            } else {
                // Unrecognised object kind — honest Unknown.
                (
                    EdgeKind::Run,
                    DispatchShape::Exact,
                    SetCompleteness::Complete,
                    vec![unknown_route(UnknownReason::UnclassifiedCallee)],
                    None,
                )
            }
        }

        CalleeShape::RecordOp {
            receiver_text,
            op,
            receiver,
        } => {
            let receiver_lc = receiver_text.fold_identifier();
            let op_lc = op.fold_identifier();
            // ENG-246 (Fable r4 S1, r5 T1): a `this.X` receiver reads every global, the one a `TableNo` `OnRun`
            // hides by name included (`extract::this_receivers` guarantees nothing local declares it).
            let receiver_globals = crate::program::body::ir_walk::record_op_globals(
                file, routine, *receiver, &globals,
            );

            // Infer the record type from the receiver and look up its table
            // ObjectNode.  Falls back to honest-empty when the table is not found.
            // ENG-06: a record of a NAMED table the graph does not hold
            // (`Record "G/L Entry"` without its app) differs from a RecordRef
            // that may hold any table ([`UnresolvedTable`]).
            let mut named_not_loaded = false;
            // ENG-25: a field shadows the method only on a `Record`; a RecordRef
            // has no fields by name, so `RR.Count` stays the method whatever its
            // table declares.
            let mut record_receiver = false;
            let table_node_opt: Option<&ObjectNode> = if let Some(obj_node) = obj_node_opt {
                // ENG-12 (L36): the receiver expression, so an array element
                // `Recs[1]` is typed by its element type (step 6).
                let recv = infer_receiver_type(
                    &receiver_lc,
                    routine,
                    receiver_globals,
                    obj_node,
                    graph,
                    index,
                    receiver.map(|id| (file, id)),
                    Some((surface, with_state)),
                );
                match recv {
                    ReceiverType::Record {
                        table: Some(ref tid),
                    } => {
                        record_receiver = true;
                        *record_table_out = Some(tid.clone());
                        graph.object_first(tid)
                    }
                    ReceiverType::Record { table: None } => {
                        named_not_loaded = true;
                        if a_possible_own_table_declares(obj_node, &op_lc, graph, index) {
                            facts_out.rare_mut().table_procedure = Some(TableProcedure {
                                shape: DispatchShape::Exact,
                                routes: vec![unknown_route(UnknownReason::ReceiverOutOfClosure)],
                            });
                        }
                        None
                    }
                    // A local RecordRef bound only to one literal table
                    // (`R.Open(Database::"T")`): that table's operations,
                    // triggers and events, not the open record hub.
                    _ => {
                        let t = recordref_constant_table(
                            receiver_text,
                            routine,
                            obj,
                            file,
                            obj_node,
                            caller_app,
                            graph,
                            index,
                        );
                        // ENG-06: provable bindings that name no one loaded
                        // table (a literal of a table not loaded, or two
                        // tables) leave triggers the engine cannot see.
                        named_not_loaded = t.is_none()
                            && crate::program::recordref_table::local_recordref_bindings(
                                file,
                                routine,
                                receiver_text,
                            )
                            .is_some();
                        t
                    }
                }
            } else {
                None
            };

            // ENG-173: a procedure of the table scope named like the operation overloads it, and
            // alc binds the call by its arguments (BC 28.4): the table's procedure runs when it can
            // take the call, the platform when it can. The table's routes go to the model as call
            // edges of the operation; when the platform certainly cannot take the call, it is no
            // record operation at all: no trigger, no table event.
            if record_receiver
                && let (Some(obj_node), Some(table_node)) = (obj_node_opt, table_node_opt)
                && let Some(user) = table_procedure_routes(
                    obj_node,
                    table_node.id.clone(),
                    &op_lc,
                    arity,
                    graph,
                    index,
                    surface,
                    &args_info,
                    build,
                )
            {
                let facts = record_arg_facts(
                    call_args,
                    &args_info,
                    file,
                    obj_node,
                    &table_node.id,
                    graph,
                    index,
                );
                // Only the table's procedure runs when the platform cannot take the call, or when
                // the procedure has exactly a platform overload's types and so hides it (AL0524).
                let cannot =
                    crate::program::resolve::platform_record_fit::platform_can_take(&op_lc, &facts)
                        == Some(crate::program::resolve::platform_record_fit::Fit::Cannot)
                        || table_procedure_hides(
                            &user.routes,
                            &op_lc,
                            build,
                            &obj_node.id,
                            graph,
                            index,
                        );
                facts_out.rare_mut().table_procedure = Some(user.clone());
                if cannot {
                    // Only the procedure runs: the site is an ordinary call to it (its edge holds
                    // the routes, so the call graph, `alsem graph` and the histogram see a
                    // resolved call; Fable on ENG-173: an empty trigger edge counted `unknown`).
                    facts_out.rare_mut().platform_cannot = true;
                    return (
                        EdgeKind::Call,
                        user.shape,
                        SetCompleteness::Complete,
                        user.routes,
                        None,
                    );
                }
            }
            let (shape, completeness, routes) = if let Some(table_node) = table_node_opt {
                // ENG-25: a field of the method's name on a Record makes a
                // parens-less read of it a field read, not this call. Any
                // declaration counts, ambiguous or in an extension. ENG-625: only a
                // field declared in every build makes it no call; otherwise it is either.
                // ENG-647: so is a field the version that runs may add.
                facts_out.record_op_field_named = record_receiver
                    && obj_node_opt.is_some_and(|from| {
                        index.table_scope_may_have_field(graph, from, &table_node.id, &op_lc)
                            || table_may_gain_field(&table_node.id, from, graph)
                    });
                facts_out.record_op_field_every_build = facts_out.record_op_field_named
                    && obj_node_opt.is_some_and(|from| {
                        index.table_scope_field_in_every_build(graph, from, &table_node.id, &op_lc)
                    });
                let (shape, completeness, mut routes) =
                    resolve_implicit_trigger(&op_lc, table_node, graph, index, surface);
                // S3.4: emit only the triggers this site can fire (a literal
                // `RunTrigger = false` fires none; `Validate` fires its field's
                // `OnValidate` only). Non-routine routes (an honest unknown for a
                // collapse-marked trigger) are kept.
                let rule = crate::program::resolve::applicability::TriggerSiteRule::of(
                    &op_lc, call_args, file, text,
                );
                facts_out.rare_mut().validate_field = rule.validate_field.clone();
                if rule.run_trigger == Some(false) {
                    facts_out.rare_mut().run_trigger_excluded = routes
                        .iter()
                        .filter_map(|r| match &r.target {
                            RouteTarget::Routine(id) => Some(id.clone()),
                            _ => None,
                        })
                        .collect();
                }
                routes.retain(|r| match &r.target {
                    RouteTarget::Routine(id) => rule.admits(id),
                    _ => true,
                });
                // ENG-16: a known table whose code is loaded from symbols only
                // has triggers the engine cannot see: a trigger-firing op on it
                // is open, as on a table not loaded. A RunTrigger-false op runs
                // no trigger, and its table events are this known table's,
                // resolved exactly below: no gap (an open `RecordEvents` bound
                // would open on ANY table's subscriber of the family, Fable
                // round 2).
                if let Some(op) = record_trigger_op(&op_lc)
                    && trigger_op_opens_unseen_code(&op_lc, &rule, table_node, graph, index)
                {
                    facts_out.rare_mut().open.push(OpenBound::record(op, &rule));
                    facts_out.rare_mut().record_table_unresolved =
                        Some(UnresolvedTable::CodeNotLoaded);
                }
                // The platform table events: raised whatever the RunTrigger,
                // so the site rule above never filters them.
                *table_events_out = crate::program::resolve::resolver::resolve_table_events(
                    &op_lc, table_node, graph,
                );
                // What the site proves about those events' dispatch: a
                // subscriber exiting first thing on it cannot run from here.
                if !table_events_out.is_empty() {
                    let page_temp =
                        crate::program::table_event_guard::page_source_table_temporary(obj);
                    let ctx = crate::program::table_event_guard::RaiseContext {
                        record_temporary:
                            crate::program::table_event_guard::receiver_declared_temporary(
                                &file.ir,
                                receiver_text,
                                routine,
                                receiver_globals,
                                page_temp,
                            ),
                        run_trigger_false: rule.run_trigger == Some(false),
                        run_trigger_true: rule.run_trigger == Some(true),
                    };
                    if !ctx.is_empty() {
                        facts_out.rare_mut().table_event_raise = Some(ctx);
                    }
                }
                facts_out.unqualified_record_op = !callee_text.contains('.');
                (shape, completeness, routes)
            } else {
                // No table resolved: honest-empty Multicast (open-world, no
                // known triggers, but we cannot say there are none). On the
                // edge this looks like a table without triggers; the site fact
                // says it is open (#63).
                // Round-3 c02: a RunTrigger left out or `false` runs no
                // trigger of whatever table it is; the table events still run.
                if let Some(op) = record_trigger_op(&op_lc) {
                    let rule = crate::program::resolve::applicability::TriggerSiteRule::of(
                        &op_lc, call_args, file, text,
                    );
                    facts_out.rare_mut().open.push(OpenBound::record(op, &rule));
                    facts_out.rare_mut().record_table_unresolved = Some(if named_not_loaded {
                        UnresolvedTable::NotLoaded
                    } else {
                        UnresolvedTable::AnyTable
                    });
                }
                (
                    DispatchShape::Multicast,
                    SetCompleteness::Partial {
                        reason: OpenWorldReason::ReverseDependentExtensions,
                    },
                    vec![],
                )
            };
            if op_lc == "setfilter" {
                *setfilter_out = Some(table_node_opt.map(|t| t.id.clone()));
            }
            (EdgeKind::ImplicitTrigger, shape, completeness, routes, None)
        }

        CalleeShape::Commit => {
            // `commit` is a global builtin, but a procedure named `Commit` compiles
            // (alc 18.0.41, ENG-266 probe r2c: a table's `procedure Commit(a, b, c:
            // Boolean)`, called bare as `Commit(true, true, true)` from its extension,
            // binds to the procedure). So the call is resolved as the `Bare` arm resolves
            // one, at its real arity and with its scope recorded; the caller records the
            // verdict (`PlatformVerdict::of`), and a declared one is no commit.
            let (shape, routes) = if let Some(obj_node) = obj_node_opt {
                let places = crate::program::resolve::receiver::implicit_rec_of(
                    routine, obj, obj_node, graph, index,
                );
                resolve_bare_with_args(
                    obj_node,
                    "commit",
                    arity,
                    graph,
                    index,
                    surface,
                    with_state,
                    &args_info,
                    build,
                    &places,
                    &mut facts_out.bare_scope_complete,
                    &[],
                    &[],
                )
            } else {
                (
                    DispatchShape::Exact,
                    vec![unknown_route(UnknownReason::IndexIntegrationGap)],
                )
            };
            (
                EdgeKind::Call,
                shape,
                completeness_for_shape(shape),
                routes,
                None,
            )
        }

        CalleeShape::Unknown => {
            // Unclassifiable call expression — honest Unknown.
            (
                EdgeKind::Call,
                DispatchShape::Exact,
                SetCompleteness::Complete,
                vec![unknown_route(unclassified_callee_reason(callee_text))],
                None,
            )
        }
    }
}

/// Resolve ALL call-site obligations of ONE workspace file (T3 Task 6, the
/// LSP-migration arc's rung-1 incremental-updater primitive: re-resolving a
/// single saved file's obligations is exactly this call). Extracted
/// VERBATIM from [`resolve_full_program_from_parts`]'s Phase-1 per-file loop
/// body — same iteration order, same obligation-id construction. The
/// `ws_file_set` membership check stays in the caller (this function assumes
/// `pf` already passed it); `obligation_id_set`/`classified_edges`/`flagged`/
/// `indeterminate` are whole-run accumulators the caller owns — this
/// function returns its own contribution in a [`FileResolution`] instead of
/// mutating shared state, so per-file re-resolution (rung 1) never needs the
/// other files' accumulators in scope.
///
/// `file` (#160 step 10, §4.2/§4.2a): the file's [`crate::program::site_key::FileIx`]
/// when the caller has a `ProgramContext` file table; the LSP passes `None` (its
/// explicit unstamped path), and then every edge's `site` is `None`.
pub(crate) fn resolve_file_obligations(
    pf: &ParsedFile,
    caller_app: AppRef,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    obj_node_map: &HashMap<ObjectNodeId, &ObjectNode>,
    file: Option<crate::program::site_key::FileIx>,
) -> FileResolution {
    let mut edges: Vec<ClassifiedEdge> = Vec::new();
    let mut flagged: Vec<FlaggedBuiltinDispatchSite> = Vec::new();
    let mut indeterminate: Vec<IndeterminateBuiltinDispatchSite> = Vec::new();
    let mut site_facts: Vec<(ObligationId, SiteFacts)> = Vec::new();
    let mut parenless: Vec<al_syntax::ir::ExprId> = Vec::new();
    let mut bare_verdicts: Vec<(al_syntax::ir::ExprId, PlatformVerdict)> = Vec::new();
    let mut member_verdicts: Vec<(al_syntax::ir::ExprId, PlatformVerdict)> = Vec::new();
    let mut table_procedure: Vec<(al_syntax::ir::ExprId, bool)> = Vec::new();
    let mut unsure_reads: Vec<al_syntax::ir::ExprId> = Vec::new();
    let mut inherited_protected: Vec<(usize, ProtectedVars)> = Vec::new();
    let mut dataitem_rec: Vec<((usize, usize), DataitemRec)> = Vec::new();
    // ENG-1126, read once every call of the file is resolved.
    let mut page_saves = Vec::new();
    let mut page_called = crate::fxhash::FxHashMap::default();
    // Each declaration's own node (a split subscriber's declarations have
    // one each, `program::split_decls`).
    let decl_nodes = crate::program::split_decls::file_declaration_nodes(
        graph,
        &pf.file,
        caller_app,
        &crate::program::split_decls::unit_of_parsed(pf),
    );
    // ENG-87: the file's path, once: every site span and witness of the file shares it.
    let unit = crate::program::str_pool::SharedStr::from(pf.virtual_path.as_str());

    for (obj_idx, obj) in pf.file.objects.iter().enumerate() {
        let obj_key = ObjKey::from_source(obj);
        let obj_node_id = ObjectNodeId {
            app: caller_app,
            kind: obj.kind,
            key: obj_key,
        };
        let obj_node_opt: Option<&ObjectNode> = obj_node_map.get(&obj_node_id).copied();

        // Record-typed global variable names for RecordOp / receiver inference.
        let globals_rec: crate::fxhash::FxHashSet<String> = obj
            .globals
            .iter()
            .filter(|v| {
                v.ty.as_deref()
                    .is_some_and(crate::program::resolve::extract::is_record_ty)
            })
            .map(|v| v.name.fold_identifier())
            // Report dataitems and XmlPort table elements are record variables too
            // (S9.0e), so `Item.Modify(true)` on one is a record op with its trigger
            // edge. An object global of the same name shadows the element.
            // ponytail: a non-record LOCAL of the same name is not excluded here;
            // receiver inference still types it by the local.
            .chain(
                obj.dataitems
                    .iter()
                    .map(|(name, _)| name.fold_identifier())
                    .filter(|n| !obj.globals.iter().any(|g| g.name.eq_fold_identifier(n))),
            )
            .collect();

        // The object-level part of each routine's `shadows` below (its globals, and an
        // extension's base `protected var`s), built once per object (ENG-84). Looked up only
        // when the object has a routine, as before: on a dependency file the lookup is a
        // recorded read, and a routine-less extension made none (Fable, ENG-84).
        let base_object = obj_node_opt
            .filter(|_| !obj.routines.is_empty())
            .and_then(|o| {
                crate::program::resolve::receiver::extension_base_object(o, graph, index).flatten()
            });
        let object_shadows: crate::fxhash::FxHashSet<String> = obj
            .globals
            .iter()
            .map(|v| v.name.fold_identifier())
            // An extension sees its base object's `protected var` globals
            // as its own (receiver Step 2c).
            .chain(
                base_object
                    .into_iter()
                    .flat_map(|base| base.protected_vars.iter().map(|(n, _)| n.to_string())),
            )
            .collect();
        // ENG-26 (review): the object extends a base that has protected
        // vars, which a `with` frame here may name (see `with_inherited`).
        let base_has_protected = base_object.is_some_and(|base| !base.protected_vars.is_empty());
        // ENG-493: the same list, for the model's label scope.
        if let Some(base) = base_object.filter(|_| base_has_protected) {
            inherited_protected.push((obj_idx, base.protected_vars.clone()));
        }

        for (routine_idx, routine) in obj.routines.iter().enumerate() {
            let caller = decl_nodes[obj_idx][routine_idx].clone();

            // ENG-655: a dataitem trigger's implicit record, for the body walk.
            if let Some(obj_node) = obj_node_opt
                && let Some((table, temporary)) =
                    crate::program::resolve::receiver::report_dataitem_rec(
                        routine, obj_node, graph, index,
                    )
            {
                dataitem_rec.push((
                    (obj_idx, routine_idx),
                    DataitemRec {
                        // The model's (logical) name: a source object's graph name is raw
                        // (`A""B`, unescaped once), a symbol name already logical (#240).
                        table: table.and_then(|t| graph.object_first(&t)).map(|t| {
                            if t.tier == crate::snapshot::identity::TrustTier::SymbolOnly {
                                t.name.clone()
                            } else {
                                crate::program::body::scope::unescape_al_identifier(&t.name).into()
                            }
                        }),
                        temporary,
                    },
                ));
            }

            let sites = extract_sites_for_routine(
                &pf.file,
                &pf.text,
                &unit,
                &globals_rec,
                obj_idx,
                routine_idx,
            );

            // A declared variable shadows a same-named procedure, so a bare
            // parens-less read of one is a variable read, never a call. With
            // `object_shadows`: the routine's own names.
            let routine_shadows: crate::fxhash::FxHashSet<String> = routine
                .params
                .iter()
                .map(|p| p.name.fold_identifier())
                .chain(routine.locals.iter().map(|v| v.name.fold_identifier()))
                .chain(routine.return_name().map(|n| n.fold_identifier()))
                .collect();
            let shadows = |name_lc: &str| {
                routine_shadows.contains(name_lc) || object_shadows.contains(name_lc)
            };

            // ENG-1046: bare names at a record method's field positions, never a call.
            let mut field_names: crate::fxhash::FxHashSet<al_syntax::ir::ExprId> =
                Default::default();
            // The same positions where the table, or what its method binds to, is not known.
            let mut maybe_field_names = field_names.clone();

            for site in &sites {
                // A call comes before its arguments (`extract::collect_calls_v2`).
                if site.parenless && field_names.contains(&site.expr) {
                    // As a declared variable's read below: no GuiAllowed guard.
                    if matches!(&site.shape, CalleeShape::Bare { name }
                        if name.eq_fold_identifier("guiallowed"))
                    {
                        bare_verdicts.push((site.expr, PlatformVerdict::Declared));
                    }
                    continue;
                }
                // Inside such a `with`, the frame's record members come first,
                // so a same-named variable does not settle the name.
                // Only a bare RECORD-OPERATION name (`IsEmpty`): inside a `with`
                // on a record this file knows, such a name is classified a
                // record operation, never `Bare`; so a bare one means the
                // frame's receiver is not known here. A field or variable read
                // (`with SalesLine do … Quantity …`) stays as it was (Fable,
                // ENG-26 round 3).
                let inside_inherited_with = base_has_protected
                    && matches!(
                        site.with_state,
                        crate::program::resolve::extract::WithState::InsideWith
                    )
                    && matches!(&site.shape, CalleeShape::Bare { name }
                        if crate::record_ops::record_op_type(&name.fold_identifier()).is_some());
                // ENG-639, ENG-627: inside a `with`, the receiver's members take the name first.
                let with_frame = match &site.shape {
                    CalleeShape::Bare { name } if site.with_state != WithState::NoWithProven => {
                        Some(with_frame(
                            name,
                            site,
                            &pf.file,
                            &pf.text,
                            routine,
                            obj,
                            obj_node_opt,
                            graph,
                            index,
                            surface,
                        ))
                    }
                    _ => None,
                };
                let with_member = match &with_frame {
                    Some(WithFrame::Member(shape)) => Some(shape.clone()),
                    _ => None,
                };
                // A parens-less read the receiver may or may not take stays one unresolved call (a
                // listed name then reads undecided below, `bare_listed`, with its candidates).
                let with_unsure = site.parenless && matches!(with_frame, Some(WithFrame::Unsure));
                let outer_of_with = matches!(with_frame, Some(WithFrame::Outer));
                if site.parenless
                    && !inside_inherited_with
                    && with_member.is_none()
                    && !with_unsure
                    && let CalleeShape::Bare { name } = &site.shape
                    && shadows(&name.fold_identifier())
                {
                    // ENG-266: a declared `GuiAllowed` variable read in a condition is no
                    // GuiAllowed guard; the guard reads this verdict
                    // (`PConditionReference::platform`), not the condition text.
                    if name.eq_fold_identifier("guiallowed") {
                        bare_verdicts.push((site.expr, PlatformVerdict::Declared));
                    }
                    continue;
                }
                // ENG-25: so does it a bare name the extractor read as an
                // operation on the implicit `Rec` (no receiver expression; a
                // `with` frame has one, and its members come first there):
                // `exit(Count)` with a parameter `Count` reads the parameter.
                if site.parenless
                    && let CalleeShape::RecordOp {
                        op, receiver: None, ..
                    } = &site.shape
                    && shadows(&op.fold_identifier())
                {
                    continue;
                }
                let fp = callee_fp(&site.callee_text);
                let obl_id = ObligationId::CallSite {
                    caller: caller.clone(),
                    span: site.span.clone(),
                    callee_fp: fp,
                };

                let mut facts = SiteFacts::default();
                let build_context = pf.file.ir.preproc_context(site.expr);
                if !build_context.is_empty() {
                    facts.rare_mut().build_context = build_context.to_vec();
                }
                // ENG-266, the binding step: a listed member call (a keyword run included)
                // asks its receiver name's declared-value lookup first. A declared keyword
                // receiver (`Page: Codeunit X; Page.RunModal()`) makes the call the member
                // call it is; the run happens only when no declaration takes the name.
                let mut member_verdict: Option<PlatformVerdict> = None;
                let declared_run: Option<CalleeShape> = match &site.shape {
                    CalleeShape::ObjectRun {
                        object_kind,
                        receiver,
                        ..
                    } => {
                        let verdict = member_site_verdict(
                            &al_syntax::fold_identifier(object_kind),
                            routine,
                            obj,
                            obj_node_opt,
                            graph,
                            index,
                            surface,
                            site.with_state,
                        );
                        member_verdict = Some(verdict);
                        (verdict == PlatformVerdict::Declared).then(|| CalleeShape::Member {
                            receiver_text: pf.text[pf.file.ir.expr(*receiver).origin.byte()]
                                .to_string(),
                            method: site
                                .callee_text
                                .rsplit('.')
                                .next()
                                .unwrap_or_default()
                                .trim_matches('"')
                                .to_string(),
                            receiver: Some(*receiver),
                        })
                    }
                    CalleeShape::Member {
                        receiver_text,
                        method,
                        ..
                    } => {
                        let receiver_lc = receiver_text.fold_identifier();
                        // Unquoted, as the body walk reads a quoted receiver name.
                        if member_verdict_asked(
                            receiver_lc.trim_matches('"'),
                            &method.fold_identifier(),
                        ) {
                            member_verdict = Some(member_site_verdict(
                                &receiver_lc,
                                routine,
                                obj,
                                obj_node_opt,
                                graph,
                                index,
                                surface,
                                site.with_state,
                            ));
                        }
                        None
                    }
                    _ => None,
                };
                let site_shape: &CalleeShape = declared_run
                    .as_ref()
                    .or(with_member.as_ref())
                    .unwrap_or(&site.shape);
                let mut table_events: Vec<Route> = Vec::new();
                let mut page_events: Vec<Route> = Vec::new();
                let mut setfilter: Option<Option<ObjectNodeId>> = None;
                let mut record_table: Option<ObjectNodeId> = None;
                let (kind, shape, completeness, routes, finding) = resolve_call_site_obligation(
                    site_shape,
                    site.arity,
                    &site.callee_text,
                    obj_node_opt,
                    routine,
                    obj,
                    caller_app,
                    graph,
                    index,
                    surface,
                    site.with_state,
                    outer_of_with,
                    &pf.file,
                    &site.args,
                    pf.file.ir.preproc_context(site.expr),
                    &mut facts,
                    &pf.text,
                    &mut table_events,
                    &mut page_events,
                    &mut setfilter,
                    &mut record_table,
                );
                // ENG-1046: alc 18.0.41 takes only a member of the record there (AL0166), whatever
                // procedure has the name; not on a RecordRef (its arguments are numbers), nor
                // where a procedure of the table may take the call.
                let bare = |a: &al_syntax::ir::ExprId| {
                    matches!(
                        pf.file.ir.expr(*a).kind,
                        al_syntax::ir::ExprKind::Identifier(_)
                            | al_syntax::ir::ExprKind::QuotedIdentifier(_)
                    )
                };
                if let Some(from) = obj_node_opt
                    && let CalleeShape::RecordOp { op: method, .. }
                    | CalleeShape::Member { method, .. } = site_shape
                    && site.args.iter().any(bare)
                    && !matches!(
                        facts.receiver.as_ref().map(|r| &r.ty),
                        Some(ReceiverFactType::Object { .. })
                    )
                {
                    let method_lc = method.fold_identifier();
                    let names: Vec<_> = site
                        .args
                        .iter()
                        .enumerate()
                        .filter(|(k, a)| {
                            bare(a)
                                && crate::program::resolve::platform_record_fit::names_a_field(
                                    &method_lc, *k,
                                )
                        })
                        .map(|(_, a)| *a)
                        .collect();
                    maybe_field_names.extend(names.iter().copied());
                    if !names.is_empty()
                        && let Some(table) = record_table
                        && table_surely_lacks_procedure(&table, &method_lc, from, graph, index)
                    {
                        field_names.extend(names);
                    }
                }
                // ENG-1059: there `Run` is a field, or a value as before; never the object's run.
                if site.parenless
                    && facts.rare().own_run.is_some()
                    && maybe_field_names.contains(&site.expr)
                {
                    continue;
                }
                // B6: what the platform does with the run object's dataset.
                if facts.rare().dataset_run.is_some()
                    && let Some(run) = facts.rare_mut().dataset_run.as_mut()
                {
                    run.effects = crate::program::resolve::dataset::dataset_effects(
                        &run.object,
                        run.mode,
                        graph,
                        index,
                        surface,
                    );
                }
                // ENG-631, ENG-197: an implicit record's field takes the name before the procedure
                // found for it. Inside a `with`, `with_frame` weighed the fields already.
                let record_field = match (&site.shape, obj_node_opt) {
                    (CalleeShape::Bare { name }, Some(from))
                        if site.parenless && with_frame.is_none() =>
                    {
                        field_takes_bare_name(
                            &name.fold_identifier(),
                            &routes,
                            facts.rare().own_run.is_some(),
                            routine,
                            obj,
                            from,
                            graph,
                            index,
                            surface,
                            pf.file.ir.preproc_context(site.expr),
                        )
                    }
                    _ => None,
                };
                if record_field == Some(true) {
                    // As a declared variable's read above: no GuiAllowed guard.
                    if matches!(&site.shape, CalleeShape::Bare { name }
                        if name.eq_fold_identifier("guiallowed"))
                    {
                        bare_verdicts.push((site.expr, PlatformVerdict::Declared));
                    }
                    continue;
                }
                // ENG-682: so does a query's column, before the method that runs the query.
                let query_column = match (&site.shape, &facts.rare().dataset_run, obj_node_opt) {
                    (CalleeShape::Member { method, .. }, Some(run), Some(from))
                        if site.parenless =>
                    {
                        query_column_takes_name(
                            &run.object,
                            &method.fold_identifier(),
                            from.id.app,
                            graph,
                        )
                    }
                    _ => None,
                };
                if query_column == Some(true) {
                    continue;
                }
                // A parens-less value read is a call only when it reaches a
                // routine, or (ENG-25) is a record operation the extractor
                // classified (`if R.FindFirst then`, `exit(R.IsEmpty)`) whose
                // table declares no field of that name; otherwise it is a
                // variable, field or built-in read.
                let parenless_record_op = (matches!(site.shape, CalleeShape::RecordOp { .. })
                    && kind == EdgeKind::ImplicitTrigger
                    && !facts.record_op_field_named)
                    // ENG-26: a base object's protected record in an extension
                    // (`exit(Other.IsEmpty)`), unless its table has a field of
                    // that name (then a field read, as ENG-25's rule).
                    || facts.rare().call_result_record.as_ref().is_some_and(|cr| {
                        let method_lc = match &site.shape {
                            CalleeShape::Member { method, .. } => method.fold_identifier(),
                            _ => return false,
                        };
                        obj_node_opt.is_some_and(|from| {
                            cr.table.as_ref().is_none_or(|t| {
                                !index.table_scope_may_have_field(graph, from, t, &method_lc)
                            })
                        })
                    })
                    // A protected RecordRef (no fields) or a record of a table not
                    // loaded: kept, so its open or unresolved route answers
                    // `unknown`, never `no`.
                    || (facts.inherited_protected && facts.rare().call_result_record.is_none());
                // ENG-26 (review): a bare name inside a `with` whose receiver
                // this file does not resolve (a known record's frame makes a
                // record operation instead), in an extension whose base has
                // protected vars: the receiver may be one (`with Other do
                // exit(IsEmpty)`), which one file cannot see. Kept unresolved,
                // so the answer is `unknown`, never `no` (the cross-file fix is
                // its own task, ENG-63).
                let with_inherited = match &site.shape {
                    CalleeShape::Bare { name } => {
                        (site.parenless && (inside_inherited_with || with_unsure))
                            // ENG-646: with parentheses too, when the frame is not decided and
                            // the catalog fallback gave a builtin: X's table may hold a procedure
                            // of the name in the build that runs (alc p8/p8n). A listed name
                            // reads undecided on its own path below.
                            || (!site.parenless
                                && matches!(with_frame, Some(WithFrame::Unsure))
                                && !BARE_VERDICT_NAMES
                                    .iter()
                                    .any(|n| name.eq_fold_identifier(n))
                                && routes
                                    .iter()
                                    .any(|r| matches!(r.target, RouteTarget::Builtin(_))))
                    }
                    _ => false,
                };
                // ENG-625 (reviews r2): the table may declare a field of the name, but not in
                // every build (an `#if` arm, or a lookup that declined): the read is the field
                // or the operation, so the site is one unresolved call (`unknown`, never `no`
                // and never a definite write), for ENG-25's rule and ENG-26's alike.
                // ENG-631: so is a bare name a record's field may take before the procedure found.
                let field_maybe = site.parenless
                    && ((matches!(site.shape, CalleeShape::RecordOp { .. })
                        && kind == EdgeKind::ImplicitTrigger
                        && facts.record_op_field_named
                        && !facts.record_op_field_every_build)
                        || facts.rare().call_result_record.as_ref().is_some_and(|cr| {
                            let CalleeShape::Member { method, .. } = &site.shape else {
                                return false;
                            };
                            let method_lc = method.fold_identifier();
                            obj_node_opt.is_some_and(|from| {
                                cr.table.as_ref().is_some_and(|t| {
                                    // ENG-647: or the version that runs may add the field.
                                    (index.table_scope_may_have_field(graph, from, t, &method_lc)
                                        || table_may_gain_field(t, from, graph))
                                        && !index.table_scope_field_in_every_build(
                                            graph, from, t, &method_lc,
                                        )
                                })
                            })
                        })
                        // ENG-628: a procedure or a field of a table whose app may not be the
                        // version that runs: the other one may hold the name there.
                        || obj_node_opt.is_some_and(|from| {
                            binds_version_unsure_table_procedure(&routes, from.id.app, graph)
                                || reads_version_unsure_field(
                                    &site.shape,
                                    &facts,
                                    routine,
                                    obj,
                                    from,
                                    graph,
                                    index,
                                )
                        })
                        || record_field == Some(false)
                        || query_column == Some(false));
                let mut parenless_undecided = false;
                if site.parenless
                    && !parenless_record_op
                    && !with_inherited
                    && !field_maybe
                    // ENG-662 (sol r1 P1-b): a procedure that may be absent from the call's build
                    // was found, so the site is a call in the build that has it, never a value
                    // read to drop.
                    && !routes
                        .iter()
                        .any(|r| matches!(r.evidence, Evidence::Unknown(UnknownReason::BuildUnsure)))
                    && (kind != EdgeKind::Call
                        || routes.is_empty()
                        || !routes.iter().all(|r| {
                            matches!(
                                r.target,
                                RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
                            )
                        }))
                {
                    // ENG-266: a parens-less `GuiAllowed` read is no call, but a GuiAllowed
                    // guard reads its binding (`PConditionReference::platform`): a declared
                    // value of the name (a source-table field, a `with` record's field) takes
                    // it; else the platform's, when every scope before the catalog was
                    // searched and no routine takes the read. ENG-382 review E: every listed
                    // name is read so (`with L do S := GetLastErrorText;`), so an undecided
                    // one is kept below.
                    let listed = match &site.shape {
                        CalleeShape::Bare { name } => Some(name.fold_identifier())
                            .filter(|n| BARE_VERDICT_NAMES.contains(&n.as_str())),
                        _ => None,
                    };
                    if let Some(name_lc) = listed {
                        let verdict = match member_site_verdict(
                            &name_lc,
                            routine,
                            obj,
                            obj_node_opt,
                            graph,
                            index,
                            surface,
                            // ENG-639: a `with` proven not to take the name leaves it to the
                            // scopes outside, as for the call (`outer_of_with`).
                            if outer_of_with {
                                WithState::NoWithProven
                            } else {
                                site.with_state
                            },
                        ) {
                            PlatformVerdict::Platform
                                if facts.bare_scope_complete
                                    && !routes.iter().any(|r| {
                                        matches!(
                                            r.target,
                                            RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
                                        )
                                    }) =>
                            {
                                PlatformVerdict::Platform
                            }
                            PlatformVerdict::Platform => PlatformVerdict::Undecided,
                            v => v,
                        };
                        // ENG-382 (design §3.1): an undecided read may be a user procedure's
                        // call, so it is kept as a call (its edge and its parens-less entry).
                        if verdict == PlatformVerdict::Undecided {
                            parenless_undecided = true;
                        }
                        // Only the GuiAllowed guard reads a dropped read's verdict.
                        if parenless_undecided || name_lc == "guiallowed" {
                            bare_verdicts.push((site.expr, verdict));
                        }
                    }
                    // ENG-659 (ENG-706 plan review r1, Opus P1-3 / sol P1): a two-reading edge
                    // holding a user procedure (ENG-173's record pair, ENG-659's member and
                    // `this.X` pairs) is that procedure's call in the build that has it: never a
                    // value read to drop, or its effects vanish and a `no` can be false.
                    let user_reading = routes.iter().any(|r| {
                        matches!(
                            r.target,
                            RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
                        )
                    });
                    // ENG-682: `Ok := Q.Open;` and `if P.RunModal = Action::OK then` run the object,
                    // also one with no trigger of its own: a query's dataset is read, a page's
                    // window, events (ENG-837) and parts run. The start may be undecided too.
                    let starts =
                        facts.starts_object != crate::program::resolve::dataset::ObjectStart::No;
                    // ENG-603: an interface's, codeunit's, page's, report's or XMLport's member is
                    // never a value to read, so one that is not found is a call all the same,
                    // whatever the reason: an interface no loaded object implements, an object
                    // not loaded, or one loaded too old (the member missing, or there with other
                    // parameters or access). A table's member may be a field, a query's a column.
                    let unseen_call = if facts.rare().interface.is_some() {
                        routes.iter().all(|r| r.target == RouteTarget::Unresolved)
                    } else {
                        matches!(
                            facts.receiver.as_ref().map(|r| &r.ty),
                            Some(ReceiverFactType::Object {
                                kind: ObjectKind::Codeunit
                                    | ObjectKind::Page
                                    | ObjectKind::Report
                                    | ObjectKind::XmlPort,
                                ..
                            })
                        ) && routes
                            .iter()
                            .any(|r| matches!(r.evidence, Evidence::Unknown(_)))
                    };
                    // ENG-1186, ENG-1201: `if H.Run then` or `if Line then` in an extension whose base is
                    // not known: `H` may be a variable and `Line` a procedure of one of the bases, so
                    // what is not found may be a call. An operation here is a read of the known table's
                    // own field (`record_op_field_every_build`), and has no route.
                    let unseen_call = unseen_call
                        || obj_node_opt.is_some_and(ObjectNode::base_varies)
                            && kind != EdgeKind::ImplicitTrigger
                            && routes.iter().all(|r| r.target == RouteTarget::Unresolved);
                    if !parenless_undecided && !user_reading && !starts && !unseen_call {
                        if let CalleeShape::Member { method, .. } = &site.shape
                            && let Some(ReceiverFactType::Record { table }) =
                                facts.receiver.as_ref().map(|r| &r.ty)
                            // Such a procedure hides a platform method of its name (alc AL0524).
                            && (table.as_ref().zip(obj_node_opt).is_none_or(|(t, from)| {
                                version_unsure(t.app, from.id.app, graph)
                            }) || routes
                                .iter()
                                .any(|r| matches!(r.evidence, Evidence::Unknown(_))))
                            && !table.as_ref().zip(obj_node_opt).is_some_and(|(t, from)| {
                                let name_lc = method.fold_identifier();
                                index.table_scope_may_have_field(graph, from, t, &name_lc)
                            })
                        {
                            unsure_reads.push(site.expr);
                        }
                        continue;
                    }
                }
                // The `with` case above: whatever the bare name resolves to on
                // its own, its receiver is not known here, so the site is one
                // unresolved call (an `unknown`, never a decided `no`).
                let (kind, shape, completeness, routes) = if with_inherited {
                    (
                        EdgeKind::Call,
                        DispatchShape::Exact,
                        completeness_for_shape(DispatchShape::Exact),
                        vec![unknown_route(if inside_inherited_with && site.parenless {
                            UnknownReason::UntrackedReceiver
                        } else {
                            UnknownReason::WithScopeGuard
                        })],
                    )
                } else if field_maybe {
                    // Not the operation's trigger events, nor (ENG-26) the operation the model
                    // appends for a call-result record, nor (ENG-682) a query's run.
                    table_events.clear();
                    facts.drop_platform_reading();
                    if facts.rare().call_result_record.is_some() {
                        facts.rare_mut().call_result_record = None;
                    }
                    (
                        EdgeKind::Call,
                        DispatchShape::Exact,
                        completeness_for_shape(DispatchShape::Exact),
                        vec![unknown_route(UnknownReason::BindingUndecided)],
                    )
                } else {
                    (kind, shape, completeness, routes)
                };
                if site.parenless {
                    parenless.push(site.expr);
                }
                // A field-or-operation read is an ordinary call site, never the operation (the
                // body walk would take its write as certain): ENG-173's "only the call runs".
                if field_maybe {
                    table_procedure.push((site.expr, true));
                } else if facts.rare().table_procedure.is_some() {
                    table_procedure.push((site.expr, facts.rare().platform_cannot));
                }
                // ENG-80, ENG-266: what a bare call to a listed name (or a `Commit`) binds to.
                let bare_listed = match &site.shape {
                    CalleeShape::Bare { name } => BARE_VERDICT_NAMES
                        .iter()
                        .any(|n| name.eq_fold_identifier(n)),
                    CalleeShape::Commit => true,
                    _ => false,
                };
                // The parens-less `GuiAllowed` above recorded its own verdict.
                let mut bare_verdict: Option<PlatformVerdict> =
                    parenless_undecided.then_some(PlatformVerdict::Undecided);
                if bare_listed && !parenless_undecided {
                    // A target routine exists in every build of the call when some
                    // copy of it carries no build condition the call's own context
                    // does not already hold.
                    // ENG-651 (Opus r1): the shared rule, which compares only where the routine
                    // and the call read the same symbols.
                    let build = &facts.rare().build_context;
                    // ENG-652: a declaration in the caller's own object copy, in this file, read
                    // with the same symbols as the call (a file's `#define`s hold for both): it
                    // compiles wherever the call does when the call's context holds all its
                    // conditions, whatever the app (a dependency has no `same_symbols`) and
                    // whatever the object's other copies share (an id two copies hold in
                    // opposite builds leaves `presence` empty).
                    let in_own_copy = |rid: &RoutineNodeId| {
                        decl_nodes[obj_idx]
                            .iter()
                            .zip(&obj.routines)
                            .any(|(id, d)| {
                                id == rid && d.preproc_context().iter().all(|c| build.contains(c))
                            })
                    };
                    let in_every_build = |r: &Route| match &r.target {
                        RouteTarget::Routine(rid) => obj_node_opt.is_some_and(|o| {
                            crate::program::resolve::resolver::routine_in_every_build(
                                rid, build, &o.id, graph, index,
                            ) || in_own_copy(rid)
                        }),
                        _ => true,
                    };
                    let verdict =
                        PlatformVerdict::of(&routes, facts.bare_scope_complete, in_every_build);
                    bare_verdict = Some(verdict);
                    bare_verdicts.push((site.expr, verdict));
                }
                if let Some(verdict) = member_verdict {
                    member_verdicts.push((site.expr, verdict));
                }
                // ENG-382 (design §3.1): an undecided site is the platform call or an unknown
                // user procedure, so its edge is one unresolved call, the platform reading
                // only a candidate: no `Builtin` or run route, no start, no platform facts (one
                // exception below).
                let undecided = bare_verdict == Some(PlatformVerdict::Undecided)
                    || member_verdict == Some(PlatformVerdict::Undecided);
                let (kind, shape, completeness, routes, finding) = if undecided {
                    undecided_site(
                        site_shape,
                        &site.callee_text,
                        site.arity,
                        &routes,
                        &mut facts,
                        &pf.file,
                        &site.args,
                        caller_app,
                        graph,
                        index,
                        surface,
                    );
                    table_events.clear();
                    if shape == DispatchShape::OverloadByBuild {
                        // ENG-1243: own procedures of which the build picks one stay on the edge: whoever
                        // follows calls must see what they do. Where a build has none of them, the
                        // platform's route stays beside them; each route is one of some builds.
                        (kind, shape, completeness, routes, finding)
                    } else {
                        (
                            EdgeKind::Call,
                            DispatchShape::Exact,
                            completeness_for_shape(DispatchShape::Exact),
                            vec![unknown_route(UnknownReason::BindingUndecided)],
                            None,
                        )
                    }
                } else {
                    (kind, shape, completeness, routes, finding)
                };
                let may_run = facts.rare.as_deref_mut().and_then(|r| r.may_run.take());
                if may_run.is_some() {
                    facts.compact();
                }
                {
                    let rule = |method_lc: &str| {
                        crate::program::resolve::applicability::TriggerSiteRule::of(
                            method_lc, &site.args, &pf.file, &pf.text,
                        )
                    };
                    // An undecided platform name has its bounds already ([`undecided_site`]).
                    let mut open = match &facts.rare().open {
                        set if !set.is_empty() => set.clone(),
                        _ => site_open_bounds(
                            site_shape,
                            site.arity,
                            shape,
                            &routes,
                            may_run.as_ref(),
                            &rule,
                        ),
                    };
                    // ENG-1222: an undecided `X(...)` or `this.X(...)` may still be the object's own `X`,
                    // the bare one its implicit record's too.
                    let own_name = match site_shape {
                        CalleeShape::Bare { name } => Some(name.as_str()),
                        CalleeShape::Commit => Some("commit"),
                        CalleeShape::Member {
                            receiver_text,
                            method,
                            ..
                        } if receiver_text.eq_fold_identifier("this") => Some(method.as_str()),
                        _ => None,
                    };
                    if let (Some(name), Some(node)) = (own_name, obj_node_opt)
                        && open.iter().any(|b| matches!(b, OpenBound::Name { .. }))
                    {
                        use crate::program::resolve::receiver::{
                            ImplicitRec, ImplicitWith, implicit_rec_of,
                        };
                        let name_lc = name.fold_identifier();
                        let places = match site_shape {
                            CalleeShape::Member { .. } => Vec::new(),
                            _ => implicit_rec_of(routine, obj, node, graph, index),
                        };
                        let records: Vec<_> = (places.into_iter())
                            .filter(|p| p.with != ImplicitWith::Off)
                            .filter_map(|p| match p.rec {
                                ImplicitRec::Table { table, .. } => Some(table),
                                ImplicitRec::Unsearchable { .. } => None,
                            })
                            .collect();
                        open.extend(
                            possible_own_procedures(
                                node, &records, &name_lc, site.arity, graph, index,
                            )
                            .into_iter()
                            .map(OpenBound::Own),
                        );
                        open.sort();
                        open.dedup();
                    }
                    if !open.is_empty() {
                        facts.rare_mut().open = open;
                    }
                }
                // F3: a background start (by the catalog id the call resolved
                // to). Its literal codeunits get their own edge below; only a
                // dynamic one keeps the open "any codeunit" bound.
                let bg_start = routes
                    .iter()
                    .find_map(|r| match &r.target {
                        // ENG-659 (review r1, sol P2 / Opus P2-1): not one reading of two.
                        RouteTarget::Builtin(b) if r.fires_by_default() => {
                            background::starter_of_builtin(b)
                        }
                        _ => None,
                    })
                    .map(|s| start_targets_from(s, &pf.file, &site.args, caller_app, graph));
                if let Some((_, dynamic)) = &bg_start {
                    let any_codeunit = OpenBound::Run {
                        kind: Some(ObjectKind::Codeunit),
                    };
                    let open = &mut facts.rare_mut().open;
                    open.retain(|b| *b != any_codeunit);
                    if *dynamic {
                        open.push(any_codeunit);
                        open.sort();
                    }
                }
                // ENG-691: the platform events the builtin raises, to its subscribed publishers
                // (its own edge below).
                let mut platform_events = platform_event_routes(
                    &routes,
                    // The platform's `SetFilter`, still a record operation after the
                    // undecided / `with` / field-or-operation readings above.
                    setfilter
                        .as_ref()
                        .filter(|_| kind == EdgeKind::ImplicitTrigger),
                    facts.rare().table_procedure.is_some(),
                    site.arity,
                    &site.args,
                    &pf.file,
                    facts.receiver.as_ref(),
                    obj_node_opt,
                    graph,
                    index,
                );
                // ENG-837: the page events the run raises, while the site still is the run (an
                // undecided, `with` or field-or-operation reading above made it one unresolved
                // call, `Exact`). A page run binds no builtin that raises an event.
                if shape == DispatchShape::Multicast {
                    platform_events.append(&mut page_events);
                }
                // ENG-1126: a page that saves its row, and what the calls before it may do to it.
                if let Some(node) = obj_node_opt
                    && matches!(
                        obj.kind,
                        ObjectKind::Page
                            | ObjectKind::PageExtension
                            | ObjectKind::Report
                            | ObjectKind::ReportExtension
                            | ObjectKind::XmlPort
                    )
                {
                    use crate::program::resolve::page_save::{Called, binds_a_save};
                    if binds_a_save(&routes) {
                        page_saves.push((obj, routine, node, site.expr, obl_id.clone()));
                    }
                    let of_table = &facts.rare().table_procedure;
                    let called = if kind == EdgeKind::ImplicitTrigger && of_table.is_none() {
                        Called::record_method(&site.callee_text, site.args.len())
                    } else {
                        let routes = of_table.as_ref().map_or(&routes, |t| &t.routes);
                        let (run, args) = (kind == EdgeKind::Run, site.args.len());
                        Called::of(routes, run, &obj_node_id, args, surface)
                    };
                    page_called.insert(site.expr, called);
                }
                // G30: the codeunit variables passed to a routine's interface
                // parameters (`interface_holder::close_holder_sites` reads them).
                if let [route] = routes.as_slice()
                    && let RouteTarget::Routine(target) = &route.target
                {
                    let args = crate::program::resolve::interface_holder::argument_codeunits(
                        graph,
                        index,
                        &obj_node_id,
                        routine,
                        &crate::program::body::ir_walk::routine_globals(obj, routine),
                        &pf.file.ir,
                        &site.args,
                        target,
                    );
                    if args.iter().any(Option::is_some) {
                        facts.rare_mut().argument_codeunits = args;
                    }
                }
                let text = if pf.file.ir.call_is_tainted(site.expr) {
                    Some(&pf.text[pf.file.ir.expr(site.expr).origin.byte()])
                } else {
                    let unknown = |r: &Route| matches!(r.evidence, Evidence::Unknown(_));
                    routes.iter().any(unknown).then_some(&*site.callee_text)
                };
                if let Some(text) = text {
                    facts.rare_mut().may_call = crate::program::body::ir_walk::names_in(text);
                }
                // A writer may have made the box and left every rare fact empty.
                facts.compact();
                if facts != SiteFacts::default() {
                    site_facts.push((obl_id, facts));
                }

                match finding {
                    Some(BuiltinDispatchFinding::Flagged { object, method }) => {
                        flagged.push(FlaggedBuiltinDispatchSite {
                            file: pf.virtual_path.clone(),
                            object,
                            method,
                            line: site.span.start.line,
                        });
                    }
                    Some(BuiltinDispatchFinding::Indeterminate { method }) => {
                        indeterminate.push(IndeterminateBuiltinDispatchSite {
                            file: pf.virtual_path.clone(),
                            method,
                            line: site.span.start.line,
                        });
                    }
                    None => {}
                }

                // #155: `Commit()` and `Database.Commit()` alike. The routes
                // decide the member spelling, so a declared `Database` that
                // shadows the platform's (a variable, a field) is no commit.
                // ENG-266: a bare `Commit` a declared procedure takes is no commit.
                // ENG-382: nor is an undecided one; only the platform's is.
                let commit = (matches!(site.shape, CalleeShape::Commit)
                    && bare_verdict == Some(PlatformVerdict::Platform))
                    || routes.iter().any(|r| {
                        matches!(&r.target, RouteTarget::Builtin(b)
                            if crate::program::resolve::member_catalog::is_commit_builtin(b))
                    });
                edges.push(ClassifiedEdge {
                    obligation: ObligationKind::CallSite,
                    edge: Edge {
                        from: caller.clone(),
                        site: SiteId {
                            caller: caller.clone(),
                            span: site.span.clone(),
                            callee_fingerprint: fp,
                        },
                        kind,
                        shape,
                        completeness,
                        routes: crate::program::split_decls::expand_call_routes(
                            graph, kind, routes,
                        ),
                    },
                    // #160 §4.2, §4.4: the key, and whether a record op can fire
                    // a trigger (the extractor's own op name).
                    site: file.map(|file| crate::program::site_key::ProgramSite {
                        at: crate::program::site_key::SiteIx {
                            file,
                            expr: u32::try_from(site.expr.index())
                                .expect("an expression index fits u32"),
                        },
                        fires: matches!(
                            &site.shape,
                            CalleeShape::RecordOp { op, .. } if can_fire_trigger(&op.fold_identifier())
                        ),
                        commit,
                    }),
                });
                if !table_events.is_empty() {
                    edges.push(ClassifiedEdge {
                        obligation: ObligationKind::TableEvent,
                        edge: Edge {
                            from: caller.clone(),
                            site: SiteId {
                                caller: caller.clone(),
                                span: site.span.clone(),
                                callee_fingerprint: fp,
                            },
                            kind: EdgeKind::TableEvent,
                            shape: DispatchShape::Multicast,
                            // Another app may subscribe too.
                            completeness: SetCompleteness::Partial {
                                reason: OpenWorldReason::ReverseDependentSubscribers,
                            },
                            routes: std::mem::take(&mut table_events),
                        },
                        // No site key: the key is the record op's own (the model
                        // pairs the op with its `ImplicitTrigger` edge and finds
                        // this one by obligation).
                        site: None,
                    });
                }
                if let Some((targets, _)) = bg_start
                    && !targets.is_empty()
                {
                    let (shape, completeness, routes) =
                        background_routes(&targets, caller_app, graph, index, surface);
                    edges.push(ClassifiedEdge {
                        obligation: ObligationKind::Background,
                        edge: Edge {
                            from: caller.clone(),
                            site: SiteId {
                                caller: caller.clone(),
                                span: site.span.clone(),
                                callee_fingerprint: fp,
                            },
                            kind: EdgeKind::BackgroundStart,
                            shape,
                            completeness,
                            routes,
                        },
                        // No site key: the key is the call's own (the model
                        // pairs it with the catalog call, never with this).
                        site: None,
                    });
                }
                if !platform_events.is_empty() {
                    edges.push(ClassifiedEdge {
                        obligation: ObligationKind::PlatformEvent,
                        edge: Edge {
                            from: caller.clone(),
                            site: SiteId {
                                caller: caller.clone(),
                                span: site.span.clone(),
                                callee_fingerprint: fp,
                            },
                            kind: EdgeKind::PlatformEvent,
                            shape: DispatchShape::Multicast,
                            // Another app may subscribe too.
                            completeness: SetCompleteness::Partial {
                                reason: OpenWorldReason::ReverseDependentSubscribers,
                            },
                            routes: platform_events,
                        },
                        // No site key: the key is the call's own (the model finds this edge by
                        // obligation from the catalog call's site).
                        site: None,
                    });
                }
            }

            // ENG-691: the handlers a test runs (one routine-level edge per test).
            if let Some((arg, handlers)) =
                crate::program::resolve::member_catalog::bound_test_handlers(&pf.file, obj, routine)
            {
                let origin = &pf.file.ir.expr(arg).origin;
                let tier = obj_node_opt
                    .map_or(crate::snapshot::identity::TrustTier::Workspace, |o| o.tier);
                let routes: Vec<Route> = handlers
                    .iter()
                    .map(|&h| {
                        crate::program::resolve::resolver::make_routine_route(
                            &decl_nodes[obj_idx][h],
                            tier,
                            surface,
                            graph,
                        )
                    })
                    .collect();
                edges.push(ClassifiedEdge {
                    obligation: ObligationKind::TestHandler,
                    edge: Edge {
                        from: caller.clone(),
                        site: SiteId {
                            caller: caller.clone(),
                            span: CanonicalSpan {
                                unit: unit.clone(),
                                start: origin.start.into(),
                                end: origin.end.into(),
                            },
                            callee_fingerprint: callee_fp(&pf.text[origin.byte()]),
                        },
                        kind: EdgeKind::TestHandler,
                        // Every bound handler runs in a passing test (probe P1).
                        shape: DispatchShape::Multicast,
                        completeness: SetCompleteness::Complete,
                        routes,
                    },
                    site: None,
                });
            }
        }
    }

    // ENG-1126: what each saving call of a page writes and runs, with the page's own event.
    for (obj, routine, node, expr, obl_id) in page_saves {
        let caller = crate::program::resolve::page_save::Caller {
            file: &pf.file,
            obj,
            routine,
            node,
            graph,
            index,
            called: &page_called,
        };
        let Some((save, events)) =
            crate::program::resolve::page_save::PageSave::of(&caller, expr, surface)
        else {
            continue;
        };
        if !events.is_empty()
            && let ObligationId::CallSite {
                caller,
                span,
                callee_fp,
            } = &obl_id
        {
            edges.push(ClassifiedEdge {
                obligation: ObligationKind::PlatformEvent,
                edge: Edge {
                    from: caller.clone(),
                    site: SiteId {
                        caller: caller.clone(),
                        span: span.clone(),
                        callee_fingerprint: *callee_fp,
                    },
                    kind: EdgeKind::PlatformEvent,
                    shape: DispatchShape::Multicast,
                    // Another app may subscribe too.
                    completeness: SetCompleteness::Partial {
                        reason: OpenWorldReason::ReverseDependentSubscribers,
                    },
                    routes: events,
                },
                // As the platform events of any other call.
                site: None,
            });
        }
        let at = match site_facts.iter().rposition(|(id, _)| *id == obl_id) {
            Some(at) => at,
            None => {
                site_facts.push((obl_id, SiteFacts::default()));
                site_facts.len() - 1
            }
        };
        site_facts[at].1.rare_mut().page_save = Some(save);
    }

    FileResolution {
        edges,
        flagged,
        indeterminate,
        site_facts,
        parenless,
        bare_verdicts,
        member_verdicts,
        table_procedure,
        unsure_reads,
        inherited_protected,
        dataitem_rec,
    }
}

/// ENG-691: the routes of a call site's [`EdgeKind::PlatformEvent`] edge: when the site binds a
/// builtin that raises a platform event (`member_catalog::platform_events_raised`), each raised
/// event's publisher routine on the platform codeunit that some loaded app subscribes to
/// ([`GraphReads::subscribed_platform_publishers`], whatever the caller's closure sees). An
/// event the call only MAY raise, or a platform reading that may not bind (one of two), gets
/// [`Condition::MayRaise`]. Empty: no edge.
#[allow(clippy::too_many_arguments)]
fn platform_event_routes(
    routes: &[Route],
    // A record operation `SetFilter` (no catalog route on its edge): its table, when known.
    setfilter: Option<&Option<ObjectNodeId>>,
    // A table procedure of the name may take that `SetFilter` instead (ENG-173).
    setfilter_procedure_may_bind: bool,
    arity: usize,
    args: &[al_syntax::ir::ExprId],
    file: &al_syntax::ir::AlFile,
    receiver: Option<&ReceiverFact>,
    obj_node_opt: Option<&ObjectNode>,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Vec<Route> {
    use crate::program::resolve::member_catalog::{
        FilterField, FilterText, platform_events_raised,
    };
    use al_syntax::ir::{ExprKind, Literal};
    // `Rec.SetFilter(...)` is a record operation (`record_ops::record_op_type`): its edge holds
    // the table's triggers (none), never the catalog id, so the id is named here.
    let record_setfilter =
        crate::program::resolve::edge::BuiltinId("Record::setfilter".to_string());
    // The builtin, and whether its reading may not bind: a record `SetFilter` a table procedure
    // may take instead (ENG-173), or a catalog route one reading of two (ENG-707).
    let (b, platform_may_not_bind) = match setfilter {
        Some(_) => (&record_setfilter, setfilter_procedure_may_bind),
        None => match routes.iter().find_map(|r| match &r.target {
            RouteTarget::Builtin(b) => Some((b, !r.fires_by_default())),
            _ => None,
        }) {
            Some(x) => x,
            None => return Vec::new(),
        },
    };
    // The record's table: the record operation's, else the member call's receiver.
    let table: Option<&ObjectNodeId> = match setfilter {
        Some(t) => t.as_ref(),
        None => match receiver {
            Some(ReceiverFact {
                ty: ReceiverFactType::Record { table: Some(t) },
                ..
            }) => Some(t),
            _ => None,
        },
    };
    // A parenthesized literal (`('abc*')`) is the literal.
    let filter = |i: usize| {
        args.get(i).map(|&a| {
            match &file
                .ir
                .expr(crate::program::resolve::closed_enum::unparen(&file.ir, a))
                .kind
            {
                ExprKind::Literal(Literal::Text(t)) => FilterText::Literal(t.as_str()),
                _ => FilterText::Unseen,
            }
        })
    };
    // The type of the field a `Record.SetFilter(Field, ...)` names, on the receiver's table.
    let field_type = |f: FilterField<'_>| {
        let from = obj_node_opt?;
        let table = table?;
        let name = match f {
            FilterField::Arg(i) => match &file
                .ir
                .expr(crate::program::resolve::closed_enum::unparen(
                    &file.ir,
                    *args.get(i)?,
                ))
                .kind
            {
                ExprKind::Identifier(s) | ExprKind::QuotedIdentifier(s) => {
                    crate::program::resolve::receiver::unquote_identifier(s).fold_identifier()
                }
                _ => return None,
            },
            // A view names the field by its name (a caption would not match: unknown type).
            FilterField::Named(n) => n.fold_identifier(),
        };
        index
            .field_in_table(graph, from, table, &name)
            .map(|f| f.type_text.to_string())
    };
    let Some((codeunit, events)) = platform_events_raised(b, arity, filter, field_type) else {
        return Vec::new();
    };
    // The subscribed publishers whatever the caller's closure sees (review r1 3): the platform
    // raises the event for every loaded subscriber.
    let mut out: Vec<Route> = Vec::new();
    for &(event, maybe) in &events {
        for rid in graph.subscribed_platform_publishers(codeunit, event) {
            let evidence = match graph.object(&rid.object).map(|o| o.tier) {
                Some(crate::snapshot::identity::TrustTier::SymbolOnly) => Evidence::Abi,
                _ => Evidence::Source,
            };
            out.push(Route {
                target: RouteTarget::Routine(rid),
                evidence,
                // Review r1 (Opus P3-1): a platform reading that may not bind (a table's own
                // `SetFilter`, a two-reading call) raises the event only when it binds.
                conditions: if maybe || platform_may_not_bind {
                    vec![Condition::MayRaise]
                } else {
                    Vec::new()
                },
                witness: Witness::Platform,
                receiver_tier: None,
            });
        }
    }
    out.sort();
    out.dedup();
    out
}

/// ENG-266: the binding step of a listed member site (a keyword run included): its
/// receiver name's declared-value lookup, with the site's own `with` state (the same
/// `(surface, with_state)` pair the `Bare` arm passes). No calling object resolved: the
/// scope could not be searched.
#[allow(clippy::too_many_arguments)]
fn member_site_verdict(
    receiver_lc: &str,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    obj_node_opt: Option<&ObjectNode>,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
    with_state: WithState,
) -> PlatformVerdict {
    let Some(obj_node) = obj_node_opt else {
        return PlatformVerdict::Undecided;
    };
    let globals = crate::program::body::ir_walk::routine_globals(obj, routine);
    PlatformVerdict::of_lookup(crate::program::resolve::receiver::declared_value_lookup(
        receiver_lc,
        routine,
        &globals,
        obj_node,
        graph,
        index,
        Some((surface, with_state)),
        obj,
    ))
}

/// ENG-382 (design §3.1): the site facts of an undecided site, whose edge is one
/// `Unresolved(BindingUndecided)` route (ENG-1243: or keeps its own, when the build picks one of several
/// own procedures). `routes` are the ones the site resolved to before.
/// The platform reading leaves the facts ([`SiteFacts::drop_platform_reading`]) and becomes
/// candidates, with each known user route. Open bounds: the procedure NAME (a user procedure
/// of that name may run) and, when the platform reading runs or starts an object, a run of
/// that object KIND, so impact and test selection still reach the object through the run hub
/// (never a site to the object itself, which some readers would take as firm).
#[allow(clippy::too_many_arguments)]
fn undecided_site(
    site_shape: &CalleeShape,
    callee_text: &str,
    arity: usize,
    routes: &[Route],
    facts: &mut SiteFacts,
    file: &al_syntax::ir::AlFile,
    args: &[al_syntax::ir::ExprId],
    caller_app: AppRef,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
) {
    let method_lc = callee_text
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .trim_matches('"')
        .fold_identifier();
    let receiver_lc = match site_shape {
        CalleeShape::ObjectRun { object_kind, .. } => Some(object_kind.fold_identifier()),
        CalleeShape::Member { receiver_text, .. } => {
            Some(receiver_text.trim_matches('"').fold_identifier())
        }
        _ => None,
    };
    let starter = background::starter_of_callee(receiver_lc.as_deref(), &method_lc);
    let run_kind = receiver_lc
        .as_deref()
        .and_then(|r| crate::program::resolve::dataset::keyword_run_kind(r, &method_lc))
        .or(starter.map(|_| ObjectKind::Codeunit));

    let platform_run = matches!(site_shape, CalleeShape::ObjectRun { .. });
    let mut candidates: Vec<PlatformCandidate> = routes
        .iter()
        .filter(|r| r.target != RouteTarget::Unresolved)
        .map(|r| PlatformCandidate {
            label: if platform_run || matches!(r.target, RouteTarget::Builtin(_)) {
                CandidateLabel::PlatformBinding
            } else {
                CandidateLabel::UserRoute
            },
            target: CandidateTarget::Route(r.target.clone()),
        })
        .collect();
    if let Some(o) = facts.rare().run_target.clone() {
        candidates.push(PlatformCandidate {
            target: CandidateTarget::Object(o),
            label: CandidateLabel::PlatformBinding,
        });
    }
    if let Some(s) = starter {
        let (targets, _) = start_targets_from(s, file, args, caller_app, graph);
        let (_, _, started) = background_routes(&targets, caller_app, graph, index, surface);
        candidates.extend(
            started
                .into_iter()
                .filter(|r| r.target != RouteTarget::Unresolved)
                .map(|r| PlatformCandidate {
                    target: CandidateTarget::Route(r.target),
                    label: CandidateLabel::PlatformBinding,
                }),
        );
    }
    candidates.dedup();

    facts.drop_platform_reading();
    let mut open = vec![OpenBound::Name {
        name_lc: method_lc,
        arity,
    }];
    open.extend(run_kind.map(|kind| OpenBound::Run { kind: Some(kind) }));
    open.sort();
    let rare = facts.rare_mut();
    rare.open = open;
    rare.candidates = candidates;
}

/// [`background::start_targets`] of a start in code of `caller_app`.
fn start_targets_from(
    s: &background::Starter,
    file: &al_syntax::ir::AlFile,
    args: &[al_syntax::ir::ExprId],
    caller_app: AppRef,
    graph: &dyn GraphReads,
) -> (Vec<(background::StartTarget, bool)>, bool) {
    background::start_targets(s, file, args, &|name, namespace| {
        surely_in_namespace(caller_app, ObjectKind::Codeunit, name, namespace, graph)
    })
}

/// The routes of a background start's edge (F3): each literal codeunit's run
/// (`resolve_object_run`, as `Codeunit.Run(Codeunit::X)` resolves), the
/// failure codeunit's marked [`Condition::OnTaskFailure`]. One target keeps
/// its run's shape; two make a `Multicast`, `Partial` when either is.
fn background_routes(
    targets: &[(background::StartTarget, bool)],
    caller_app: AppRef,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
    surface: &dyn SurfaceReads,
) -> (DispatchShape, SetCompleteness, Vec<Route>) {
    let mut out: Option<(DispatchShape, SetCompleteness)> = None;
    let mut routes: Vec<Route> = Vec::new();
    for (t, failure) in targets {
        let background::StartTarget::Literal {
            target_ref,
            is_name,
        } = t
        else {
            continue;
        };
        let (shape, completeness, mut r) = resolve_object_run(
            caller_app,
            ObjectKind::Codeunit,
            Some(target_ref),
            *is_name,
            graph,
            index,
            surface,
        );
        if *failure {
            for x in &mut r {
                if x.evidence.kind() != EvidenceKind::Unknown {
                    x.conditions.push(Condition::OnTaskFailure);
                }
            }
        }
        routes.extend(r);
        out = Some(match out {
            None => (shape, completeness),
            Some((_, c)) => (
                DispatchShape::Multicast,
                if matches!(c, SetCompleteness::Partial { .. }) {
                    c
                } else {
                    completeness
                },
            ),
        });
    }
    let (shape, completeness) =
        out.unwrap_or((DispatchShape::Multicast, SetCompleteness::Complete));
    (shape, completeness, routes)
}

/// The table of `Rec` in `Page.Run(0, Rec)` / `Page.RunModal(0, Rec)`: the
/// first argument the literal `0`, the second a variable (the implicit `Rec`
/// included) typed as a record of a known table. `None` for any other shape.
fn zero_page_table(
    args: &[al_syntax::ir::ExprId],
    file: &al_syntax::ir::AlFile,
    routine: &al_syntax::ir::RoutineDecl,
    obj: &al_syntax::ir::ObjectDecl,
    obj_node: Option<&ObjectNode>,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<ObjectNodeId> {
    use al_syntax::ir::{ExprKind, Literal};
    let [first, second, ..] = args else {
        return None;
    };
    if !matches!(&file.ir.expr(*first).kind, ExprKind::Literal(Literal::Int(n)) if n.trim() == "0")
    {
        return None;
    }
    let name = match &file.ir.expr(*second).kind {
        ExprKind::Identifier(n) | ExprKind::QuotedIdentifier(n) => n.fold_identifier(),
        _ => return None,
    };
    match infer_receiver_type(
        &name,
        routine,
        &crate::program::body::ir_walk::routine_globals(obj, routine),
        obj_node?,
        graph,
        index,
        None,
        None,
    ) {
        ReceiverType::Record { table: Some(t) } => Some(t),
        _ => None,
    }
}

/// B6: an `Xmlport.Run(X, RequestWindow, Import, …)` with a literal
/// `RequestWindow = false` and a literal `Import` runs in that one direction
/// (Learn, "Xmlport.Run method": "Specify true to run the XmlPort and import
/// data; specify false to export data"). With a request page, or a value not
/// written as a literal, the user or the value may choose either: `mode`
/// stays as given ([`DatasetMode::XmlPortRun`] follows `Direction`).
fn xmlport_run_direction(
    mode: DatasetMode,
    call_args: &[al_syntax::ir::ExprId],
    file: &al_syntax::ir::AlFile,
) -> DatasetMode {
    use al_syntax::ir::{ExprKind, Literal};
    let literal = |i: usize| match call_args.get(i).map(|&a| &file.ir.expr(a).kind) {
        Some(ExprKind::Literal(Literal::Bool(b))) => Some(*b),
        _ => None,
    };
    match (mode, literal(1), literal(2)) {
        (DatasetMode::XmlPortRun, Some(false), Some(true)) => DatasetMode::Import,
        (DatasetMode::XmlPortRun, Some(false), Some(false)) => DatasetMode::Export,
        _ => mode,
    }
}

/// B6: the dataset run of a member call ([`SiteFacts::dataset_run`]): a
/// report, XmlPort or query variable's own method (`Rep.SaveAsPdf(…)`,
/// `Xp.Import()`, `Q.Open()`). A `CurrReport`/`CurrXmlPort` call names no
/// other object: `None`. The keyword forms (`Report.SaveAsPdf(Report::X, …)`,
/// `Query.SaveAsCsv(Query::X, …)`) are object runs
/// (`extract::classify_call`), whose arm sets the fact; a variable receiver
/// whose object is not in the graph resolves as unknown
/// (`resolver::resolve_member_with_args`), never as a run of nothing.
///
/// `start` is the call's [`SiteFacts::starts_object`], the resolver's one
/// rule (`resolver::member_starts_object`): a call that binds to the
/// object's own procedure of that name runs no dataset. An undecided one
/// resolves as unknown, which already keeps `prove` from a `no`; its dataset
/// is not claimed.
fn member_dataset_run(
    kind: ObjectKind,
    method_lc: &str,
    target: &ObjectNode,
    start: crate::program::resolve::dataset::ObjectStart,
) -> Option<DatasetRun> {
    let mode = dataset_mode(kind, method_lc)?;
    if start != crate::program::resolve::dataset::ObjectStart::Yes {
        return None;
    }
    Some(DatasetRun {
        object: target.id.clone(),
        mode,
        effects: Vec::new(),
    })
}

/// ENG-26: the declared type text of `name` (a bare variable receiver) when it
/// is a `protected var` of the object `from_object` extends. Shadowing needs no
/// check here: a record parameter, local or global of the same name is in the
/// receiver sets, so its call is a record operation and never reaches this
/// path, and any other type types the receiver as that type (receiver Step 2
/// comes before 2c).
fn inherited_protected_type(
    name: &str,
    from_object: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> Option<String> {
    let lc = name.fold_identifier();
    crate::program::resolve::receiver::extension_base_object(from_object, graph, index)
        .flatten()?
        .protected_vars
        .iter()
        .find(|(n, _)| **n == *lc)
        .map(|(_, ty)| ty.to_string())
}

/// The [`ReceiverFact`] for a member call whose receiver typed as `recv`
/// (engine-switch S6.0). An object's name is the declaration's as written when
/// the receiver is a declared variable naming that object, else the folded name.
fn receiver_fact(
    recv: &ReceiverType,
    receiver_lc: &str,
    routine: &al_syntax::ir::RoutineDecl,
    object_globals: &[al_syntax::ir::VarDecl],
    from_object: &ObjectNode,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> ReceiverFact {
    use crate::program::node_extract::ObjectRef;
    use crate::program::resolve::index::ObjectRefResolution;
    use crate::program::resolve::receiver::{
        ParsedType, classify_type_text, receiver_declared_type,
    };
    let declared = receiver_declared_type(receiver_lc, routine, object_globals);
    // The object's own name, by id or by a unique name in the caller's closure.
    let node_name =
        |id: Option<&ObjectNodeId>, kind: ObjectKind, name_lc: &str| -> Option<String> {
            let id = match id {
                Some(id) => id.clone(),
                None => match index.resolve_object_ref(
                    graph,
                    from_object.id.clone(),
                    kind,
                    &ObjectRef::Name {
                        raw: name_lc.to_string(),
                        normalized_lc: name_lc.to_string(),
                        namespace: None,
                    },
                ) {
                    ObjectRefResolution::Unique(id) => id,
                    _ => return None,
                },
            };
            Some(graph.object(&id)?.name.to_string())
        };
    // AL spelling: quoted when the name is not a plain identifier.
    let al_name = |n: &str| {
        if n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            n.to_string()
        } else {
            format!("\"{n}\"")
        }
    };
    let rendered = match recv {
        ReceiverType::Object { kind, name_lc, id } => {
            node_name(id.as_ref(), *kind, name_lc).map(|n| format!("{kind:?} {}", al_name(&n)))
        }
        ReceiverType::Record { table: Some(id) } => {
            node_name(Some(id), ObjectKind::Table, "").map(|n| format!("Record {}", al_name(&n)))
        }
        _ => None,
    };
    let ty = match recv {
        ReceiverType::Object { kind, name_lc, .. } => {
            let written = declared.and_then(|t| match classify_type_text(t) {
                ParsedType::Object {
                    kind: k,
                    object_ref: ObjectRef::Name { raw, .. },
                } if k == *kind => Some(raw),
                _ => None,
            });
            ReceiverFactType::Object {
                kind: *kind,
                name: written.unwrap_or_else(|| name_lc.clone()),
            }
        }
        ReceiverType::Record { table } => ReceiverFactType::Record {
            table: table.clone(),
        },
        _ => ReceiverFactType::Other,
    };
    ReceiverFact {
        type_text: declared
            .map(crate::program::body::scope::canonicalize_type_text)
            .or(rendered),
        ty,
    }
}

/// The object map `resolve_file_obligations` reads for files owned by `app`. Its
/// only lookups use ids built from the caller's app, so it holds that app's
/// objects only: any other app's would be dead weight, retained per root by the
/// idle updater.
pub fn app_object_map(graph: &ProgramGraph, app: AppRef) -> HashMap<ObjectNodeId, &ObjectNode> {
    graph
        .objects
        .iter()
        .filter(|o| o.id.app == app)
        .map(|o| (o.id.clone(), o))
        .collect()
}

/// Resolve all obligations and compute coverage.
///
/// This is the clean-room inner loop.  It does NOT call any L3 oracle.
/// Publishers are resolved via [`emit_event_flow_edges`]; all call-site
/// obligations are resolved via the shape-dispatch helpers.
///
/// `surface` is built by the caller (normally [`ProgramContext::decl_surface`]):
/// workspace decls over the dependency tier's frozen `dep_meta`.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn resolve_full_program_from_parts(
    graph: &ProgramGraph,
    parsed: &[ParsedUnit],
    surface: &DeclSurface,
    primary_app_ref: AppRef,
    ws_file_set: &HashSet<String>,
    files: &crate::program::site_key::FileTable,
    reuse: Option<&HashMap<String, Arc<FileResolution>>>,
    keep: bool,
) -> (
    Vec<ClassifiedEdge>,
    Coverage,
    BuiltinDispatchAudit,
    SiteFactsByObligation,
    ParenlessCalls,
    Option<KeptResolutions>,
) {
    let mut site_facts = SiteFactsByObligation::default();
    // Quick ObjectNodeId → &ObjectNode lookup.
    let obj_node_map = app_object_map(graph, primary_app_ref);

    let index = {
        let _s = pt::span("resolve", "resolve.index");
        ResolveIndex::build(graph)
    };
    let files_span = pt::span("resolve", "resolve.files");

    let mut obligation_id_set: HashSet<ObligationId> = HashSet::new();
    let mut classified_edges: Vec<ClassifiedEdge> = Vec::new();
    // T0.3: builtin-dispatch audit accumulators — sorted once, after the loop.
    let mut flagged: Vec<FlaggedBuiltinDispatchSite> = Vec::new();
    let mut indeterminate: Vec<IndeterminateBuiltinDispatchSite> = Vec::new();

    // ── Phase 1: resolve call-site obligations (workspace source routines) ────
    //
    // T3 Task 3 (F7): the ordered list of in-scope files is collected FIRST
    // (same nested-loop order as the old serial version: units in `parsed`
    // order, files in `unit.files` order, both already filtered to the
    // primary app / `ws_file_set`), then resolved with an INDEXED `par_iter`
    // — `collect()` on an indexed parallel iterator preserves that order, so
    // `file_results` is byte-identical in order to what the serial loop would
    // have produced one file at a time. Each `resolve_file_obligations` call
    // reads only immutable shared borrows (`graph`/`index`/`surface`/
    // `obj_node_map`) and returns its own `FileResolution` — no shared
    // mutable state crosses the parallel closure, so the accumulator inserts
    // below (which must stay sequential: `HashSet`/`Vec` accumulation order
    // matters for downstream determinism) are unaffected by evaluation order.
    //
    // Runs on a dedicated big-stack pool (`crate::big_stack`), not the rayon
    // global pool: the resolver's receiver/extraction walk recurses over the
    // AL expression tree and can overflow rayon's default ~1 MiB worker stack
    // on real BC files — the same hazard `snapshot::parse::parse_snapshot`
    // already guards against for the lowerer.
    let files_to_resolve: Vec<&ParsedFile> = parsed
        .iter()
        .filter(|unit| graph.apps.find(&unit.app) == Some(primary_app_ref))
        .flat_map(|unit| {
            unit.files
                .iter()
                .filter(|pf| ws_file_set.contains(&pf.virtual_path))
        })
        .collect();

    //
    // A workspace session (context-server design §6.6) hands back, in
    // `reuse`, the retained pre-refinement resolution of every file whose
    // parse it kept under a body-only revision: that file is not resolved
    // again; its clone is taken, its cross-file source witnesses
    // re-materialized against the current `surface` (§6.5). With `keep`, every
    // file's pre-refinement resolution is returned for the next revision.
    let file_results: Vec<(String, FileResolution, Option<Arc<FileResolution>>, bool)> =
        crate::big_stack::big_stack_pool().install(|| {
            files_to_resolve
                .par_iter()
                .map(|pf| {
                    let fresh = || {
                        resolve_file_obligations(
                            pf,
                            primary_app_ref,
                            graph,
                            &index,
                            surface,
                            &obj_node_map,
                            files.get(primary_app_ref, &pf.virtual_path),
                        )
                    };
                    let path = pf.virtual_path.clone();
                    if let Some(old) = reuse.and_then(|m| m.get(&pf.virtual_path)) {
                        let mut r = (**old).clone();
                        if rematerialize_witnesses(&mut r.edges, surface) {
                            return (path, r, keep.then(|| Arc::clone(old)), false);
                        }
                        // §6.5: a reused cross-file reference with no current
                        // declaration is an invariant failure. Debug panics;
                        // release resolves the file again against the current
                        // semantics (what a cold build yields).
                        debug_assert!(
                            false,
                            "a reused witness in {} has no current declaration",
                            pf.virtual_path
                        );
                        let r = fresh();
                        let k = keep.then(|| Arc::new(r.clone()));
                        return (path, r, k, true);
                    }
                    let r = fresh();
                    let k = keep.then(|| Arc::new(r.clone()));
                    (path, r, k, false)
                })
                .collect()
        });

    let mut kept = keep.then(|| KeptResolutions {
        files: Vec::with_capacity(file_results.len()),
        rematerialize_failures: 0,
    });
    let mut parenless_calls = ParenlessCalls::new();
    for (path, file_res, retained, failed) in file_results {
        if let (Some(k), Some(r)) = (kept.as_mut(), retained) {
            k.files.push((path.clone(), r));
            k.rematerialize_failures += usize::from(failed);
        }
        let bindings = FileBindings {
            parenless: file_res.parenless.into_iter().collect(),
            bare: file_res.bare_verdicts.into_iter().collect(),
            member: file_res.member_verdicts.into_iter().collect(),
            table_procedure: file_res.table_procedure.into_iter().collect(),
            unsure_reads: file_res.unsure_reads.into_iter().collect(),
            inherited_protected: file_res.inherited_protected.into_iter().collect(),
            dataitem_rec: file_res.dataitem_rec.into_iter().collect(),
            resolved: true,
        };
        // ENG-266: every resolved file keeps its entry (`is_empty` is false once resolved).
        if !bindings.is_empty() {
            parenless_calls.insert((primary_app_ref, path), bindings);
        }
        // T3 Task 6: `resolve_file_obligations` no longer inserts into
        // `obligation_id_set` inline (it has no access to this whole-run
        // accumulator) — insert from the returned edges' obligation ids
        // instead. Identical set contents: every call-site obligation
        // that would have been inserted inline produces EXACTLY one
        // `ClassifiedEdge` carrying that same id (see the function's own
        // loop), so deriving the id set from the edges post-hoc is a
        // no-op change to the set's membership.
        for ce in &file_res.edges {
            obligation_id_set.insert(ce.obligation_id());
        }
        classified_edges.extend(file_res.edges);
        flagged.extend(file_res.flagged);
        indeterminate.extend(file_res.indeterminate);
        site_facts.extend(file_res.site_facts);
    }
    drop(files_span);

    // ── Phase 1b (G30): interface sites on an object global its own codeunit
    // writes, closed once every call of the writing routines is known ────────
    // A span: the whole-program refinement every revision reruns
    // (context-server design r3 §6.6, §14).
    {
        let _s = pt::span("resolve", "resolve.close_holder_sites");
        crate::program::resolve::interface_holder::close_holder_sites(
            graph,
            &mut classified_edges,
            &mut site_facts,
        );
    }

    // ── Phase 2: publisher event flow obligations (all apps) ──────────────────
    // emit_event_flow_edges processes ALL graph.routines (no app filter).
    // We must track obligation ids in the same pass so coverage holds.
    let event_edges = {
        let _s = pt::span("resolve", "resolve.event_flow");
        emit_event_flow_edges(graph, surface)
    };
    for edge in event_edges {
        // Each publisher routine emits exactly one EventFlow edge.
        obligation_id_set.insert(ObligationId::Publisher(edge.from.clone()));
        classified_edges.push(ClassifiedEdge::new(ObligationKind::Publisher, edge, None));
    }

    // ── Coverage: distinct-id SET equality ────────────────────────────────────
    let edge_id_set: HashSet<ObligationId> = classified_edges
        .iter()
        .map(ClassifiedEdge::obligation_id)
        .collect();

    let mut missing: Vec<ObligationId> = obligation_id_set
        .difference(&edge_id_set)
        .cloned()
        .collect();
    missing.sort();

    let mut extra: Vec<ObligationId> = edge_id_set
        .difference(&obligation_id_set)
        .cloned()
        .collect();
    extra.sort();

    let coverage = Coverage {
        parsed_obligations: obligation_id_set.len(),
        classified_edges: edge_id_set.len(),
        missing,
        extra,
    };

    // T0.3: deterministic sort — the accumulation order above already follows
    // parsed-file/object/routine/site document order (no HashMap iteration),
    // but sorting here makes the output ORDER independent of that traversal
    // order too, per the audit's determinism constraint.
    flagged.sort();
    indeterminate.sort();
    let builtin_dispatch_audit = BuiltinDispatchAudit {
        flagged,
        indeterminate,
    };

    (
        classified_edges,
        coverage,
        builtin_dispatch_audit,
        site_facts,
        parenless_calls,
        kept,
    )
}

/// What a resolve kept for a workspace session (context-server design §6.6).
pub(crate) struct KeptResolutions {
    /// Every workspace file's pre-refinement resolution, by virtual path, in
    /// resolution order. A reused file's entry is the retained `Arc` itself.
    pub(crate) files: Vec<(String, Arc<FileResolution>)>,
    /// Reused files whose witnesses could not be re-materialized, so they were
    /// resolved again (release only; debug panics).
    pub(crate) rematerialize_failures: usize,
}

/// Re-materialize every cross-file source witness of `edges` through the
/// current declaration surface (context-server design §6.5): a route whose
/// target is a routine and whose witness is `SourceSpan` (the one form
/// `resolver::make_routine_route` gives a callee found in the surface) gets
/// that routine's current path and span, exactly as a cold resolve computes
/// them. Every other witness is left as it is: a symbol-only callee's
/// `AbiSymbol`, a source-tier miss's `None`, a catalog entry. Caller-local
/// positions (the obligation's and the site's span) are the owning file's and
/// are not touched.
///
/// Returns `false` when such a route's routine has no current declaration
/// (an invariant failure: a body-only revision keeps every declaration); the
/// edges are then partly rewritten and must be resolved again. No zero-span
/// or other invented witness is ever written.
/// Whether every cross-file source witness of `edges` already names its
/// routine's current path and span ([`rematerialize_witnesses`] would change
/// nothing): `Some(true)` / `Some(false)`, or `None` when one names a routine
/// the surface lacks. Lets a shared resolution be reused without a copy.
pub(crate) fn witnesses_current(edges: &[ClassifiedEdge], surface: &DeclSurface) -> Option<bool> {
    let mut current = true;
    for ce in edges {
        for route in &ce.edge.routes {
            let (RouteTarget::Routine(rid), Witness::SourceSpan { file, span }) =
                (&route.target, &route.witness)
            else {
                continue;
            };
            let (meta, path) = surface.get_with_path(rid)?;
            current &= file.as_str() == path
                && *span
                    == (
                        meta.origin.byte().start as u32,
                        meta.origin.byte().end as u32,
                    );
        }
    }
    Some(current)
}

pub(crate) fn rematerialize_witnesses(edges: &mut [ClassifiedEdge], surface: &DeclSurface) -> bool {
    for ce in edges {
        for route in &mut ce.edge.routes {
            let (RouteTarget::Routine(rid), Witness::SourceSpan { file, span }) =
                (&route.target, &mut route.witness)
            else {
                continue;
            };
            let Some((meta, path)) = surface.get_with_path(rid) else {
                return false;
            };
            if file.as_str() != path {
                *file = path.to_string();
            }
            *span = (
                meta.origin.byte().start as u32,
                meta.origin.byte().end as u32,
            );
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Full-program obligation coverage + self-reported taxonomy'd metric.
///
/// # Steps
///
/// 1. Build [`AppSetSnapshot`] from `workspace_root` (via [`SnapshotBuilder`]).
/// 2. Build [`ProgramGraph`] (intern apps, extract nodes, ingest ABI).
/// 3. Parse snapshot for call-site extraction and body lookup.
/// 4. Locate workspace app (primary scope).
/// 5. Resolve all obligations → [`ClassifiedEdge`] set.
/// 6. Compute coverage (distinct-id SET equality).
/// 7. Compute taxonomy'd histograms (whole-program + primary-scoped).
/// 8. Compute ABI ingestion integrity.
///
/// Returns `None` when snapshot build fails (fail-closed).
///
/// # L3 independence
///
/// This function does NOT invoke the L3 oracle.  It is the self-reported
/// north-star metric: the resolution outcome comes entirely from this engine.
#[must_use]
pub fn resolve_full_program(workspace_root: &Path) -> Option<ProgramReport> {
    let ctx = build_context(workspace_root)?;
    // The north-star stats entry: the whole report, the ABI-integrity check
    // included (`aldump --program-call-graph-stats` prints it).
    Some(resolve_full_program_with(&ctx, AbiIntegrity::Check))
}

/// The substrate-taking core of [`resolve_full_program`] (steps 5–8 of that
/// function's documented pipeline). Callers that already hold a
/// [`ProgramContext`] — e.g. a test harness that rebuilds the context once
/// and resolves it many times — call this directly instead of paying
/// `build_context`'s cost on every resolve. `abi` declares whether the
/// ABI-integrity check runs (see [`AbiIntegrity`]); it changes no other field.
#[must_use]
pub fn resolve_full_program_with(ctx: &ProgramContext, abi: AbiIntegrity) -> ProgramReport {
    resolve_full_program_reusing(ctx, None, false, abi).0
}

/// [`resolve_full_program_with`] for a workspace session (context-server
/// design §6.6): the files in `reuse` take their retained pre-refinement
/// resolution instead of being resolved again, and with `keep` every file's
/// pre-refinement resolution comes back for the next revision. Everything
/// whole-program (`close_holder_sites`, the event-flow edges, the coverage,
/// the histograms) is computed exactly as a cold resolve computes it.
pub(crate) fn resolve_full_program_reusing(
    ctx: &ProgramContext,
    reuse: Option<&HashMap<String, Arc<FileResolution>>>,
    keep: bool,
    abi: AbiIntegrity,
) -> (ProgramReport, Option<KeptResolutions>) {
    // ── Steps 1–4: shared setup (snapshot → graph → parse → primary app) ──────
    let ProgramContext {
        snap,
        graph,
        parsed,
        primary_app_ref,
        ws_file_set,
        ..
    } = ctx;
    let primary_app_ref = *primary_app_ref;

    // ── Step 5: Resolve all obligations ──────────────────────────────────────
    let surface = {
        let _s = pt::span("resolve", "resolve.decl_surface");
        ctx.decl_surface()
    };
    let (edges, coverage, builtin_dispatch_audit, site_facts, parenless_calls, kept) =
        resolve_full_program_from_parts(
            graph,
            parsed,
            &surface,
            primary_app_ref,
            ws_file_set,
            &ctx.files,
            reuse,
            keep,
        );

    // ── Step 6: Histograms ────────────────────────────────────────────────────
    // Collect references to all underlying Edge structs.
    let all_edge_refs: Vec<&Edge> = edges.iter().map(|ce| &ce.edge).collect();
    // `Histogram::of_edges` takes `&[Edge]` — we need owned slices.
    // Build by iterating manually to avoid cloning.
    let histogram = {
        let mut h = Histogram::default();
        for e in &all_edge_refs {
            count_into_histogram(&mut h, e);
        }
        h
    };
    let primary_histogram = {
        let mut h = Histogram::default();
        for ce in &edges {
            if is_primary_scope(ce, primary_app_ref) {
                count_into_histogram(&mut h, &ce.edge);
            }
        }
        h
    };

    // ── Step 7: ABI integrity ─────────────────────────────────────────────────
    // Build a raw ABI index from dep .app files (independent of graph nodes),
    // only when the caller declared it reads the check (0.8-1.0 s on CDO):
    // `AbiIntegrity`'s doc names who does.
    let abi_integrity = match abi {
        AbiIntegrity::Skip => None,
        AbiIntegrity::Check => {
            let _s = pt::span("resolve", "resolve.abi_integrity");
            let raw_abi_index = build_raw_abi_index_from_snapshot(snap, &graph.apps);
            // Collect all underlying edges for the ABI check.
            let plain_edges: Vec<Edge> = edges.iter().map(|ce| ce.edge.clone()).collect();
            Some(abi_ingestion_integrity(&plain_edges, &raw_abi_index))
        }
    };

    let event_flow_dual_publisher_alias_skips =
        crate::program::resolve::resolver::dual_publisher_alias_skip_count(&graph.routines);

    // Task 3 (preprocessor foundations plan): additive Recovered-parse
    // diagnostic — surfaced, never gating (see `recovered_files`'s doc).
    let recovered_files = ctx.recovered_files();
    let mut abi_ingest_errors: Vec<String> = graph
        .abi_ingest_errors
        .iter()
        .map(|e| format!("{}: {}", graph.apps.resolve(e.app).short(), e.message))
        .collect();
    abi_ingest_errors.sort();

    (
        ProgramReport {
            edges,
            coverage,
            histogram,
            primary_histogram,
            abi_integrity,
            primary_app_ref,
            event_flow_dual_publisher_alias_skips,
            recovered_files,
            abi_ingest_errors,
            builtin_dispatch_audit,
            site_facts,
            parenless_calls,
        },
        kept,
    )
}

/// Export-oriented entry: assemble the whole-program graph + classified edges +
/// primary app ref, WITHOUT computing histograms / coverage / ABI integrity.
///
/// Consumed by [`crate::program::graphify_export`], which needs the assembled
/// [`ProgramGraph`] (for node labels + app-name resolution) alongside the edges.
/// Returns `None` on snapshot build failure (fail-closed), same as
/// [`resolve_full_program`].
#[must_use]
pub fn resolve_full_program_for_export(
    workspace_root: &Path,
) -> Option<(ProgramGraph, Vec<ClassifiedEdge>, AppRef)> {
    let ctx = build_context(workspace_root)?;
    let (edges, _coverage, _builtin_dispatch_audit, _site_facts, _parenless, _kept) =
        resolve_full_program_from_parts(
            &ctx.graph,
            &ctx.parsed,
            &ctx.decl_surface(),
            ctx.primary_app_ref,
            &ctx.ws_file_set,
            &ctx.files,
            None,
            false,
        );
    Some((ctx.graph, edges, ctx.primary_app_ref))
}

/// Shared setup for the whole-program resolvers: snapshot → program graph →
/// parse → primary app ref + workspace file set. Single source of truth so
/// [`resolve_full_program`] and [`resolve_full_program_for_export`] cannot drift.
/// Returns `None` when the snapshot build fails or the workspace app is absent.
///
/// [`crate::lsp::snapshot::LspSnapshot::build_full`] is a second consumer of
/// this exact composition — it additionally needs the [`DepLayer`] this
/// function assembles `graph` from (to store as `Arc<DepLayer>` for a future
/// incremental rung-2 rebuild), so it calls this function directly rather
/// than re-deriving snapshot → parse → graph itself.
///
/// `pub` (shared-substrate refactor, 2026-07-15): a test harness that
/// resolves the same workspace many times builds this once via
/// [`build_context`] and resolves it repeatedly via
/// [`resolve_full_program_with`], instead of paying the full snapshot →
/// parse → graph cost on every resolve. Fields stay `pub(crate)` — external
/// consumers go through the `graph()`/`parsed()` accessors below.
pub struct ProgramContext {
    pub(crate) snap: AppSetSnapshot,
    pub(crate) graph: ProgramGraph,
    /// The workspace unit alone (empty when the workspace has no source).
    /// Dependency trees, when the profile keeps them, live in the dependency
    /// tier: see [`ProgramContext::dep_bodies`].
    pub(crate) parsed: Vec<ParsedUnit>,
    pub(crate) primary_app_ref: AppRef,
    pub(crate) ws_file_set: HashSet<String>,
    /// The immutable dep layer `graph` was assembled from. Pre-T3-Task-8 this
    /// was built and immediately dropped inside `build_program_graph_from_parsed`
    /// (see [`assemble_program_graph`]'s doc); kept here so a caller that wants
    /// to REUSE it across rebuilds doesn't have to re-derive it a second time.
    pub(crate) dep_layer: DepLayer,
    /// What this build was asked to keep (spec §4).
    pub(crate) profile: BuildProfile,
    /// #160 step 10 (§4.1): every parsed file of this build, numbered (the
    /// workspace's, then the dependency bodies' when kept). The only file table.
    pub(crate) files: crate::program::site_key::FileTable,
    /// `DependencyBodies::OnDemand` only: the dependency trees this build
    /// parsed (a tier miss's parse, or [`Self::ensure_dep_bodies`]). Never in
    /// the tier, so they die with this context.
    pub(crate) dep_trees: std::sync::OnceLock<Arc<Vec<ParsedUnit>>>,
    /// How many dependency files the build's own parse parsed (all of them on
    /// a tier miss, none on a hit).
    pub(crate) dep_files_parsed: usize,
    /// ENG-268: the workspace's definite duplicate objects
    /// ([`definite_duplicate_objects`] over the workspace unit alone). Empty
    /// unless the build was asked to [`OnDuplicate::Label`] them: a
    /// [`OnDuplicate::Refuse`] build with one returns
    /// [`ProgramBuildError::Refused`] instead.
    pub(crate) duplicate_objects: Vec<DuplicateObject>,
}

impl ProgramContext {
    /// What this build was asked to keep.
    #[must_use]
    pub fn profile(&self) -> BuildProfile {
        self.profile
    }

    /// The workspace's definite duplicate objects (ENG-268): non-empty only
    /// on a build that labels them ([`OnDuplicate::Label`], the LSP's).
    #[must_use]
    pub fn duplicate_objects(&self) -> &[DuplicateObject] {
        &self.duplicate_objects
    }

    /// The [`crate::program::site_key::FileIx`] of `path` in `app` (#160 §4.1).
    #[must_use]
    pub fn file_ix(&self, app: AppRef, path: &str) -> Option<crate::program::site_key::FileIx> {
        self.files.get(app, path)
    }

    /// The app-set snapshot the graph was built from.
    #[must_use]
    pub fn snapshot(&self) -> &AppSetSnapshot {
        &self.snap
    }

    /// Whether `app` is a dependency the workspace app requires, directly or
    /// transitively (its declared closure, the workspace itself excluded). An app
    /// that depends ON the workspace (a test app in an ancestor `.alpackages`) is
    /// loaded too, but is not part of the workspace's world (engine-switch S7.4).
    #[must_use]
    pub fn is_required_dependency(&self, app: &crate::snapshot::AppId) -> bool {
        self.graph.apps.find(app).is_some_and(|r| {
            r != self.primary_app_ref
                && self
                    .graph
                    .topology
                    .closure(self.primary_app_ref)
                    .contains(&r)
        })
    }

    /// The assembled whole-program graph (shared-substrate consumers only).
    #[must_use]
    pub fn graph(&self) -> &ProgramGraph {
        &self.graph
    }

    /// The workspace's parsed unit (at most one). Dependency trees are in
    /// [`Self::dep_bodies`].
    #[must_use]
    pub fn parsed(&self) -> &[ParsedUnit] {
        &self.parsed
    }

    /// The dependency `ParsedUnit`s, in `snap.apps` order: `Some` when the
    /// profile is `DependencyBodies::Keep` (a `Keep` build never shares a
    /// tier built without them — see `DepKey`), and under `OnDemand` once
    /// this build parsed them (a tier miss, or [`Self::ensure_dep_bodies`]).
    ///
    /// # Panics
    /// Under `Keep` after [`Self::take_dep_bodies`]: a reader that comes too late must
    /// not take "no trees" for an answer.
    #[must_use]
    pub fn dep_bodies(&self) -> Option<&[ParsedUnit]> {
        let held = self
            .dep_layer
            .dep_nodes
            .bodies
            .as_deref()
            .or(self.dep_trees.get().map(|t| &**t))
            .map(Vec::as_slice);
        assert!(
            held.is_some()
                || self.profile.dependency_bodies
                    != crate::program::profile::DependencyBodies::Keep,
            "the dependency trees are read after `take_dep_bodies` handed them out"
        );
        held
    }

    /// The dependency trees of a `Keep` build that shares its tier with nobody (a one-shot
    /// command), for a last reader that frees them as it goes. `None`, and the trees stay,
    /// when another build may read them: a workspace session's tier, or a cached one.
    pub(crate) fn take_dep_bodies(&mut self) -> Option<Vec<ParsedUnit>> {
        let tier = Arc::get_mut(&mut self.dep_layer.dep_nodes)?;
        Arc::try_unwrap(tier.bodies.take()?)
            .map_err(|shared| tier.bodies = Some(shared))
            .ok()
    }

    /// How many dependency files this build parsed: its own parse's (a tier
    /// miss), or [`Self::ensure_dep_bodies`]'s.
    #[must_use]
    pub fn dep_files_parsed(&self) -> usize {
        if self.dep_files_parsed > 0 {
            return self.dep_files_parsed;
        }
        self.dep_trees
            .get()
            .map_or(0, |t| t.iter().map(|u| u.files.len()).sum())
    }

    /// Parse the dependency trees now, when this `DependencyBodies::OnDemand`
    /// build does not hold them yet (its tier was a hit), from the snapshot's
    /// own text: the units and files [`Self::dep_bodies`] would hold under
    /// `Keep`. A no-op when they are held. Call it before any parallel work
    /// that reads them, never from inside it (declared-needs rule 7).
    ///
    /// # Panics
    /// Under `Summary`, which never reads dependency trees.
    pub fn ensure_dep_bodies(&self) {
        if self.dep_bodies().is_some() {
            return;
        }
        assert!(
            self.profile.dependency_bodies == crate::program::profile::DependencyBodies::OnDemand,
            "only an OnDemand build parses dependency trees on demand (profile {:?})",
            self.profile
        );
        self.dep_trees.get_or_init(|| {
            let _s = pt::span("preflight", "preflight.parse_dependency_bodies");
            Arc::new(crate::program::dep_summary::parse_dep_bodies(
                &self.snap,
                |_| true,
            ))
        });
    }

    /// ENG-312: what expressions outside routines may call. A build that reads no
    /// dependency tree (`Summary`: single-app, the LSP) has the workspace's expressions
    /// alone, as it has no dependency call sites. Others keep the answer of the apps the
    /// workspace requires with the dependency tier: AL has no circular dependencies, so a
    /// required app cannot refer to the workspace. Every other loaded app may (a test app
    /// does), so its expressions are read with the workspace's, on every build (ENG-915).
    #[must_use]
    pub(crate) fn expression_callers(&self) -> crate::program::expression_calls::ExpressionCallers {
        use crate::program::expression_calls::{
            ExpressionCallers, KeptExpressionCalls, expression_calls,
        };
        let _s = pt::span("resolve", "resolve.expression_callers");
        let (graph, workspace) = (&self.graph, self.primary_app_ref);
        // Never fill the cell from a build without trees: `Summary` and `OnDemand`
        // share their tier, and an empty answer would stay.
        if !self.profile.reads_dependency_trees() {
            return ExpressionCallers {
                workspace: expression_calls(graph, self.workspace_unit(), None),
                dependencies: Arc::default(),
            };
        }
        // A dependency that is not loaded can only make an app count as an "other" one. So
        // does an outdated package that still lists the workspace which now requires it.
        let closure = |a| graph.topology.closure(a);
        let required = closure(workspace);
        let others: BTreeSet<AppRef> = (self.snap.apps.iter())
            .filter_map(|u| graph.apps.find(&u.id))
            .filter(|&a| a != workspace)
            .filter(|&a| !required.contains(&a) || closure(a).contains(&workspace))
            .collect();
        let is_other = |app: &AppId| graph.apps.find(app).is_some_and(|a| others.contains(&a));
        let read_required = || {
            self.ensure_dep_bodies();
            let units = self.dep_bodies().unwrap_or_default().iter();
            let units = units.filter(|u| !is_other(&u.app));
            Arc::new(expression_calls(graph, units, Some(workspace)))
        };
        let kept =
            (self.dep_layer.dep_nodes.expression_calls).get_or_init(|| KeptExpressionCalls {
                calls: read_required(),
                others: others.clone(),
            });
        // The same packages under another `app.json` may be required differently.
        let dependencies = if kept.others == others {
            Arc::clone(&kept.calls)
        } else {
            read_required()
        };
        let parsed;
        let other_units = match self.dep_bodies() {
            _ if others.is_empty() => &[][..],
            Some(held) => held,
            None => {
                parsed = crate::program::dep_summary::parse_dep_bodies(&self.snap, is_other);
                &parsed
            }
        };
        let other_units = other_units.iter().filter(|u| is_other(&u.app));
        ExpressionCallers {
            workspace: expression_calls(
                graph,
                self.workspace_unit().iter().chain(other_units),
                None,
            ),
            dependencies,
        }
    }

    /// The retained census' line for the names in expressions al-sem cannot place (ENG-312).
    pub(crate) fn print_unplaced_expressions(&self) {
        let deps = self.dep_bodies().unwrap_or_default();
        let u =
            crate::program::expression_calls::unplaced(&self.graph, &[self.workspace_unit(), deps]);
        eprintln!("[expression-calls] unplaced calls={:?}", u.calls);
        eprintln!("[expression-calls] unplaced names={:?}", u.names);
    }

    /// Every parsed unit in `snap.apps` order (workspace first, then the
    /// dependency bodies): what `parse_snapshot` would give. Needs `Keep`.
    ///
    /// # Panics
    /// When the profile does not keep dependency bodies — a reader of
    /// dependency trees must declare `Keep` (spec §4).
    #[must_use]
    pub fn all_units(&self) -> Vec<&ParsedUnit> {
        let deps = self
            .dep_bodies()
            .expect("reading dependency trees needs DependencyBodies::Keep");
        self.parsed.iter().chain(deps).collect()
    }

    /// The workspace unit of `parsed` (at most one: `snap.apps` is
    /// GUID-deduped upstream) — the only unit the local `DeclSurface` tier
    /// and the workspace recovered list read.
    fn workspace_unit(&self) -> &[ParsedUnit] {
        self.parsed
            .iter()
            .position(|u| u.app == self.snap.workspace_app)
            .map_or(&[][..], |i| std::slice::from_ref(&self.parsed[i]))
    }

    /// Workspace decls over the dependency tier's frozen `dep_meta`. The
    /// dependency `RoutineMeta` always comes from the tier, never from
    /// dependency `ParsedUnit`s.
    #[must_use]
    pub fn decl_surface(&self) -> DeclSurface {
        DeclSurface::build(&self.graph, self.workspace_unit())
            .with_frozen(Arc::clone(&self.dep_layer.dep_nodes.dep_meta))
    }

    /// The dependency target registry (engine-switch S2b.5): every dependency
    /// routine's declaration and body state. No dependency body is analysed yet.
    #[must_use]
    pub fn registry(&self) -> crate::program::registry::DependencyRegistry<'_> {
        crate::program::registry::DependencyRegistry::new(
            &self.graph,
            &self.dep_layer.dep_nodes.dep_meta,
        )
    }

    /// `"<app name>::<virtual path>"` of every `Recovered` source file,
    /// sorted: the dependency tier's list plus the workspace's own. See
    /// [`crate::snapshot::parse::recovered_file_paths`] for the invariant.
    #[must_use]
    pub fn recovered_files(&self) -> Vec<String> {
        self.recovered().into_iter().map(|f| f.path).collect()
    }

    /// [`Self::recovered_files`]' files, with what each may have lost (ENG-593).
    #[must_use]
    pub fn recovered(&self) -> Vec<crate::snapshot::parse::RecoveredFile> {
        let mut files = self.dep_layer.dep_nodes.recovered.clone();
        files.extend(crate::snapshot::parse::recovered_files(
            self.workspace_unit(),
        ));
        files.sort();
        files
    }

    /// The [`Self::recovered`] files that may have lost code (ENG-593).
    #[must_use]
    pub fn lost_files(&self) -> Vec<crate::snapshot::parse::RecoveredFile> {
        let mut files = self.recovered();
        files.retain(|f| f.lost);
        files
    }

    /// Owning-app body resolution (engine-switch S7.1): every call site in every
    /// source-bearing dependency body, resolved from the dependency's own view —
    /// its declared closure, its visibility, its friends — exactly as a workspace
    /// file is resolved from the workspace's. Separate from [`ProgramReport`]: the
    /// north-star histogram stays the workspace's call sites plus event flow.
    ///
    /// Units in `snap.apps` order, files sorted by virtual path, each file's
    /// edges in document order.
    ///
    /// # Panics
    /// When the profile does not keep dependency bodies (`FULL`).
    #[must_use]
    pub fn resolve_dependency_bodies(&self) -> DependencyBodyResolution {
        let files = self.dependency_files();
        let index = ResolveIndex::build(&self.graph);
        let surface = self.decl_surface();
        let maps = self.dependency_object_maps(&files);
        let results: Vec<FileResolution> = crate::big_stack::big_stack_pool().install(|| {
            files
                .par_iter()
                .map(|(app, pf)| {
                    resolve_file_obligations(
                        pf,
                        *app,
                        &self.graph,
                        &index,
                        &surface,
                        &maps[app],
                        self.file_ix(*app, &pf.virtual_path),
                    )
                })
                .collect()
        });
        // Exactly sized: a workspace session keeps these for its whole life
        // (context-server stage 3), and the per-file route vectors are
        // push-built with as much spare capacity again as they hold.
        let total: usize = results.iter().map(|r| r.edges.len()).sum();
        // Sized up front too (TLS-66): growing it rehashed every key.
        let facts: usize = results.iter().map(|r| r.site_facts.len()).sum();
        let (mut edges, mut site_facts) = (
            Vec::with_capacity(total),
            SiteFactsByObligation::with_capacity_and_hasher(facts, Default::default()),
        );
        let mut parenless_calls = ParenlessCalls::new();
        for ((app, pf), r) in files.iter().zip(results) {
            edges.extend(r.edges.into_iter().map(|mut e| {
                al_syntax::ir::exact_size(&mut e.edge.routes);
                e
            }));
            site_facts.extend(r.site_facts);
            let bindings = FileBindings {
                parenless: r.parenless.into_iter().collect(),
                bare: r.bare_verdicts.into_iter().collect(),
                member: r.member_verdicts.into_iter().collect(),
                table_procedure: r.table_procedure.into_iter().collect(),
                unsure_reads: r.unsure_reads.into_iter().collect(),
                inherited_protected: r.inherited_protected.into_iter().collect(),
                dataitem_rec: r.dataitem_rec.into_iter().collect(),
                resolved: true,
            };
            if !bindings.is_empty() {
                parenless_calls.insert((*app, pf.virtual_path.clone()), bindings);
            }
        }
        let edges = Arc::new(edges);
        DependencyBodyResolution {
            site_facts: Arc::new(DepSiteFacts::new(Arc::clone(&edges), site_facts)),
            edges,
            parenless_calls,
        }
    }

    /// Every source-bearing dependency file, in resolution order: units in
    /// `snap.apps` order (the workspace's skipped), each unit's files sorted
    /// by virtual path.
    ///
    /// # Panics
    /// When the profile does not keep dependency bodies (`FULL`).
    pub(crate) fn dependency_files(&self) -> Vec<(AppRef, &ParsedFile)> {
        let bodies = self.dep_bodies().expect(
            "resolving dependency bodies needs DependencyBodies::Keep \
             (or OnDemand after ensure_dep_bodies)",
        );
        let mut files: Vec<(AppRef, &ParsedFile)> = Vec::new();
        for unit in bodies {
            let Some(app) = self.graph.apps.find(&unit.app) else {
                continue;
            };
            if app == self.primary_app_ref {
                continue;
            }
            let start = files.len();
            files.extend(unit.files.iter().map(|pf| (app, pf)));
            files[start..].sort_by(|a, b| a.1.virtual_path.cmp(&b.1.virtual_path));
        }
        files
    }

    /// Each dependency app's own objects by id (`resolve_file_obligations`'s
    /// `obj_node_map`): the objects of a dependency app, which the workspace
    /// never adds to (its own nodes carry the primary app).
    pub(crate) fn dependency_object_maps(
        &self,
        files: &[(AppRef, &ParsedFile)],
    ) -> HashMap<AppRef, HashMap<ObjectNodeId, &ObjectNode>> {
        let mut maps: HashMap<AppRef, HashMap<ObjectNodeId, &ObjectNode>> = HashMap::new();
        for (app, _) in files {
            maps.entry(*app)
                .or_insert_with(|| app_object_map(&self.graph, *app));
        }
        maps
    }

    /// One dependency file resolved through a [`Recorder`] (the reads
    /// facade, `resolve::reads`): its resolution, every query it made of the
    /// whole-program state, and what the tripwire's counting hook saw while
    /// it ran (always zero outside tests).
    pub(crate) fn resolve_dependency_file_recorded(
        &self,
        app: AppRef,
        pf: &ParsedFile,
        index: &ResolveIndex,
        surface: &DeclSurface,
        obj_node_map: &HashMap<ObjectNodeId, &ObjectNode>,
    ) -> (
        FileResolution,
        crate::fxhash::FxHashSet<crate::program::resolve::reads::Query>,
        crate::program::resolve::reads::HookCounts,
    ) {
        use crate::program::resolve::reads::{Recorder, scope};
        let file = self.file_ix(app, &pf.virtual_path);
        let rec = Recorder::new(&self.graph, index, surface);
        let hook = scope();
        let r = resolve_file_obligations(pf, app, &rec, &rec, &rec, obj_node_map, file);
        let counts = hook.finish();
        (r, rec.into_log(), counts)
    }
}

/// What [`ProgramContext::resolve_dependency_bodies`] returns.
#[derive(Default, Clone)]
pub struct DependencyBodyResolution {
    /// One edge per dependency call site; `edge.from.object.app` is the owning app.
    /// Shared (a workspace session hands one resolution to many revisions).
    pub edges: Arc<Vec<ClassifiedEdge>>,
    /// The receiver/interface facts of those sites (see [`SiteFacts`]), keyed through
    /// `edges` ([`DepSiteFacts`]). Shared.
    pub site_facts: Arc<DepSiteFacts>,
    /// See [`ParenlessCalls`]: the dependency files' parens-less calls.
    pub parenless_calls: ParenlessCalls,
}

/// What a context build does with a definite duplicate object (ENG-268): one
/// kind and key declared twice in the workspace outside every `#if` arm, which
/// alc refuses (AL0264 by number, AL0197 by name) and the program would merge
/// quietly. Required, with no default, like [`BuildProfile`]: every caller
/// states it, so no new caller gets the merge silently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnDuplicate {
    /// Return [`ProgramBuildError::Refused`]: the commands, the session.
    Refuse,
    /// Build as before and keep the fact on the context
    /// ([`ProgramContext::duplicate_objects`]): the language server, which
    /// labels the declarations instead of going dark.
    Label,
}

/// Why a program build gave no context (ENG-268).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramBuildError {
    /// The build failed: the reason, as before.
    Failed(String),
    /// The build refused the workspace: nothing it would answer is reliable.
    Refused(Refusal),
}

/// What a build refuses (ENG-268).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The workspace declares one object more than once (see [`OnDuplicate`]).
    DuplicateObjects(Vec<DuplicateObject>),
}

impl std::fmt::Display for ProgramBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProgramBuildError::Failed(why) => f.write_str(why),
            ProgramBuildError::Refused(r) => write!(f, "{r}"),
        }
    }
}

impl std::error::Error for ProgramBuildError {}

impl From<String> for ProgramBuildError {
    fn from(why: String) -> Self {
        ProgramBuildError::Failed(why)
    }
}

/// So a caller whose error is still a `String` keeps its `?`.
impl From<ProgramBuildError> for String {
    fn from(e: ProgramBuildError) -> Self {
        e.to_string()
    }
}

impl std::fmt::Display for Refusal {
    /// One paragraph per duplicate, in (kind, key) order.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::DuplicateObjects(dups) => {
                let paragraphs: Vec<String> =
                    dups.iter().map(DuplicateObject::refusal_text).collect();
                f.write_str(&paragraphs.join("\n\n"))
            }
        }
    }
}

pub fn build_context_res(workspace_root: &Path) -> Result<ProgramContext, ProgramBuildError> {
    build_context_from_snapshot(
        build_snapshot_res(workspace_root)?,
        BuildProfile::FULL,
        OnDuplicate::Refuse,
    )
}

/// [`build_context`] with an explicit [`DependencySource`] — the LSP server
/// and CLI index path, which let the user trade dependency depth for memory.
///
/// When `dep_cache` hits, the dependencies are not parsed again; a `Keep`
/// profile still gets [`ProgramContext::dep_bodies`] from the shared tier.
///
/// Dependency text is extracted only when something will read it
/// (engine-switch S10.1b). The snapshot is first built without the text of
/// any source the cache already knows. If such a source is present, the build
/// continues only on a live shared tier whose LSP products are already
/// built: the hit skips the dependency parse and `LspSnapshot::from_context`
/// reuses those products, so nothing reads dependency text. The tier is held
/// until the build returns, so it cannot die in between. Otherwise the
/// snapshot is built again with the text.
///
/// The error is the reason, worded like [`build_snapshot_res`]'s, so a caller
/// can tell the user why there is no program (#G2: it used to be dropped).
pub fn build_context_with(
    workspace_root: &Path,
    dependency_source: DependencySource,
    profile: BuildProfile,
    on_duplicate: OnDuplicate,
    dep_cache: &DepCache,
) -> Result<ProgramContext, ProgramBuildError> {
    let builder = SnapshotBuilder {
        workspace_root: workspace_root.to_path_buf(),
        // Local providers are NOT part of `DepKey`: a caller that sets them
        // must extend the key (provenance tier + content hash), or a local
        // checkout and the embedded source of the same `.app` would share.
        local_providers: vec![],
    };
    let snapshot_failed = |e: anyhow::Error| format!("snapshot build failed: {e:#}");
    let (snap, _dropped) = builder
        .build_deferring_dependency_text(dependency_source, dep_cache)
        .map_err(snapshot_failed)?;
    let mut held = None;
    let snap = if snap.has_deferred_dependency_text() {
        held = dep_cache
            .get(&DepKey::of(&snap, profile))
            .filter(|tier| tier.lsp.get().is_some());
        if held.is_some() {
            snap
        } else {
            drop(snap);
            builder
                .build_with_options(dependency_source, dep_cache)
                .map_err(snapshot_failed)?
                .0
        }
    } else {
        snap
    };
    crate::census_hook::mark("1.snapshot");
    let ctx = build_context_from_snapshot_cached(snap, profile, on_duplicate, dep_cache);
    drop(held);
    ctx
}

/// Step 1 of [`build_context_res`], split out so a caller can inspect the
/// snapshot BEFORE paying for parse + resolve.
pub fn build_snapshot_res(workspace_root: &Path) -> Result<AppSetSnapshot, String> {
    let _s = pt::span("preflight", "preflight.snapshot_build");
    (SnapshotBuilder {
        workspace_root: workspace_root.to_path_buf(),
        local_providers: vec![],
    })
    .build()
    .map_err(|e| format!("snapshot build failed: {e:#}"))
}

/// Steps 2-3 of [`build_context_res`]: parse the snapshot, build the layered
/// graph, and locate the primary app. Split from [`build_snapshot_res`] so a
/// caller can hold the snapshot first — behaviour is unchanged.
pub fn build_context_from_snapshot(
    snap: AppSetSnapshot,
    profile: BuildProfile,
    on_duplicate: OnDuplicate,
) -> Result<ProgramContext, ProgramBuildError> {
    build_context_from_snapshot_cached(snap, profile, on_duplicate, &DepCache::default())
}

/// [`build_context_from_snapshot`], sharing the dependency tier through
/// `dep_cache` with every other root that loads the same dependencies.
pub fn build_context_from_snapshot_cached(
    snap: AppSetSnapshot,
    profile: BuildProfile,
    on_duplicate: OnDuplicate,
    dep_cache: &DepCache,
) -> Result<ProgramContext, ProgramBuildError> {
    build_context_from_snapshot_reusing(snap, profile, on_duplicate, dep_cache, None)
}

/// [`build_context_from_snapshot_cached`], taking each workspace file's tree
/// from `reuse` when it has one (a workspace session's retained parse,
/// context-server design §6.3). Everything else is built as the cold build
/// builds it.
///
/// ENG-268: the one place a definite duplicate object is refused or labelled
/// (`on_duplicate`, see [`OnDuplicate`]). The check reads the workspace unit
/// alone, so two dependency apps sharing a number are never grouped.
pub fn build_context_from_snapshot_reusing(
    snap: AppSetSnapshot,
    profile: BuildProfile,
    on_duplicate: OnDuplicate,
    dep_cache: &DepCache,
    reuse: Option<&crate::snapshot::parse::ParseReuse<'_>>,
) -> Result<ProgramContext, ProgramBuildError> {
    // ws_file_set: the true workspace source virtual paths (first AppUnit).
    // Excludes embedded dep apps whose AppId matches the workspace AppId.
    let ws_file_set: HashSet<String> = snap
        .apps
        .first()
        .and_then(|u| u.source.as_ref())
        .map(|s| s.files.iter().map(|f| f.virtual_path.clone()).collect())
        .unwrap_or_default();

    // ── Step 2: Parse ONCE, then build the layered graph from that SAME parse ──
    // (T3 Task 5: previously `build_program_graph` parsed the whole snapshot
    // internally to extract nodes, AND this function separately ran its own
    // standalone `parse_snapshot` for the resolver's body-walk below — a full
    // double-parse of every source-bearing app, dependencies included.)
    //
    // T3 Task 8: inlines `build_program_graph_from_parsed`'s own two steps
    // (`build_dep_layer` + find-or-synthesize the workspace `ParsedUnit` +
    // `assemble_program_graph`) rather than calling that wrapper, so the
    // `DepLayer` it builds internally survives into `ProgramContext` instead
    // of being dropped the moment `graph` is assembled. Behavior-preserving:
    // this is exactly what `build_program_graph_from_parsed` does, in the
    // same order (see that function's own doc, and the
    // `assemble_program_graph_matches_build_program_graph_field_by_field`
    // characterization test in `program::build`).
    //
    // Each dependency file is summarized as it is parsed; under `Summary` its
    // tree dies right there, under `Keep` the trees go into the tier. A live
    // shared tier carries everything resolution reads from the dependencies
    // (`dep_meta`, `recovered`, and the bodies when the key keeps them), so on
    // a hit only the workspace is parsed. `parsed` is the workspace unit
    // alone, always.
    let shared_tier = dep_cache.get(&DepKey::of(&snap, profile));
    let mut parse = {
        let _s = pt::span("preflight", "preflight.parse_snapshot");
        parse_for_build_reusing(&snap, profile, shared_tier.is_some(), reuse)
    };
    let parsed: Vec<ParsedUnit> = parse.workspace.take().into_iter().collect();
    let dep_files_parsed = parse.dep_summaries.iter().map(|u| u.files.len()).sum();
    // `OnDemand`: the trees of a parse made anyway (a tier miss) stay with
    // this build; the tier never holds them. A hit parsed no dependency (its
    // list is empty, not the trees): nothing is held, and a step that reads
    // them asks (`ensure_dep_bodies`).
    let dep_trees = std::sync::OnceLock::new();
    if profile.dependency_bodies == crate::program::profile::DependencyBodies::OnDemand {
        let trees = parse.dep_bodies.take();
        if shared_tier.is_none()
            && let Some(trees) = trees
        {
            let _ = dep_trees.set(Arc::new(trees));
        }
    }
    crate::census_hook::mark("2.parse");
    let dep_layer = {
        let _s = pt::span("preflight", "preflight.dep_layer");
        build_dep_layer_cached(
            &snap,
            &crate::program::abi_ingest::AbiCache::new(),
            DepInput::Built(parse),
            profile,
            dep_cache,
        )
    };
    // `shared_tier` kept the entry alive, so the layer is built on it and the
    // dependency nodes never came from the dependency-less parse.
    assert!(
        shared_tier
            .as_ref()
            .is_none_or(|t| Arc::ptr_eq(t, &dep_layer.dep_nodes)),
        "dependency layer was not built on the held shared entry; \
         dependency nodes would come from a workspace-only parse"
    );
    drop(shared_tier);
    crate::census_hook::mark("3.dep_layer");

    // `snap.apps` is GUID-deduped upstream (H-2), so at most one parsed unit
    // can match the workspace identity.
    let empty_ws_unit;
    let ws_unit: &ParsedUnit = match parsed.iter().find(|u| u.app == snap.workspace_app) {
        Some(u) => u,
        None => {
            empty_ws_unit = ParsedUnit {
                app: snap.workspace_app.clone(),
                files: vec![],
            };
            &empty_ws_unit
        }
    };
    // ENG-268: the one refusal point. The workspace unit alone: a number two
    // dependency apps share is theirs to decline, never a duplicate.
    let duplicate_objects = definite_duplicate_objects([ws_unit]);
    if on_duplicate == OnDuplicate::Refuse && !duplicate_objects.is_empty() {
        return Err(ProgramBuildError::Refused(Refusal::DuplicateObjects(
            duplicate_objects,
        )));
    }
    let graph = {
        let _s = pt::span("preflight", "preflight.assemble_graph");
        assemble_program_graph(&dep_layer, ws_unit, &snap)
    };
    crate::census_hook::mark("4.assemble_graph");

    // ── Step 3: Locate primary (workspace) app ────────────────────────────────
    let primary_app_ref = graph.apps.find(&snap.workspace_app).ok_or_else(|| {
        format!(
            "workspace app '{}' not present in the assembled program graph",
            snap.workspace_app.name
        )
    })?;

    let files = if profile.dependency_bodies == crate::program::profile::DependencyBodies::OnDemand
    {
        // Numbered from the snapshot's file lists, whether or not this build
        // holds the trees: the units and files `parse_dep_bodies` would parse,
        // in its order, so every build of one snapshot numbers alike.
        let units: Vec<(&crate::snapshot::AppId, Vec<&str>)> = parsed
            .iter()
            .map(|u| {
                let paths = u.files.iter().map(|f| f.virtual_path.as_str()).collect();
                (&u.app, paths)
            })
            .chain(
                snap.apps
                    .iter()
                    .filter(|u| u.id != snap.workspace_app)
                    .filter_map(|u| {
                        let s = u.source.as_ref()?;
                        Some((
                            &u.id,
                            s.files.iter().map(|f| f.virtual_path.as_str()).collect(),
                        ))
                    }),
            )
            .collect();
        crate::program::site_key::FileTable::build_from(&graph, &units)
    } else {
        crate::program::site_key::FileTable::build(
            &graph,
            &parsed,
            dep_layer
                .dep_nodes
                .bodies
                .as_deref()
                .map_or(&[], Vec::as_slice),
        )
    };
    Ok(ProgramContext {
        files,
        snap,
        graph,
        parsed,
        primary_app_ref,
        ws_file_set,
        dep_layer,
        profile,
        dep_trees,
        dep_files_parsed,
        duplicate_objects,
    })
}

#[must_use]
pub fn build_context(workspace_root: &Path) -> Option<ProgramContext> {
    build_context_res(workspace_root).ok()
}

// ---------------------------------------------------------------------------
// Preflight coverage status (see
// `docs/superpowers/specs/2026-07-17-preflight-fresh-coverage-design.md` §1)
// ---------------------------------------------------------------------------

/// Preflight coverage status from the FRESH resolver — a narrow, cheap-to-hold
/// summary factored from the SAME pipeline `aldump --program-call-graph-stats`
/// drives (`build_context_res` → `resolve_full_program_with`), not a second
/// hand-rolled pass.
///
/// NOT a bare `usize`: `coverage_holds == false` and `recovered_files > 0` can
/// each coexist with `unknown == 0` and must not launder into "coverage
/// complete" — every field is surfaced so a caller can distinguish "verified
/// clean" from "the instrument itself can't vouch for this run" (instrument-
/// honesty doctrine, CLAUDE.md "Resolution Coverage").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshCoverage {
    /// `primaryScoped` `unknown` — TRUE resolution failures (`ambiguousResolved`
    /// excluded), the `realUnknownRate` definition.
    pub unknown: usize,
    /// The resolve run's own coverage contract (every obligation classified).
    pub coverage_holds: bool,
    /// Files whose parse was `ParseStatus::Recovered` — IR may have dropped
    /// content, so `unknown == 0` does NOT prove completeness over them.
    pub recovered_files: usize,
    /// Symbol-only dependency apps, from the FRESH snapshot
    /// (`AppUnit::source == None`) — one engine, one dependency universe.
    ///
    /// SCOPED to the primary app's reachable declared-dependency closure and
    /// excluding the primary itself: `load_all_apps` deliberately loads EVERY
    /// `.app` found in (ancestor) `.alpackages` folders without app.json
    /// filtering (`src/dependencies.rs`), so an unscoped scan would report
    /// unrelated cached packages as noise — and under `--require-dependencies`
    /// flip exit 4 on a package the primary app never actually depends on.
    ///
    /// EXEMPT: a symbol-only dep whose ABI surface (`AppUnit::abi`'s parsed
    /// `SymbolReference.json`) declares ZERO objects. No bodies exist to be
    /// opaque about — this mirrors the project's `honest_empty` doctrine
    /// (`src/program/resolve/edge.rs`'s `Histogram`). The motivating case is
    /// Microsoft's "Application" umbrella app (`Microsoft_Application_*.app`,
    /// present in ~every BC 24+ workspace): symbol-only with an empty
    /// `SymbolReference.json`, so the un-refined clause warned on every real
    /// workspace forever, devaluing the preflight. A symbol-only dep with
    /// ≥1 ABI object still counts (e.g. Base Application, which declares
    /// real tables/codeunits).
    ///
    /// Display identity = `AppId.name`; deduped, sorted (name, then guid) for
    /// deterministic messages.
    pub opaque_apps: Vec<String>,
    /// Every dependency of the primary app's reachable declared closure, as
    /// declared and as found (engine-switch S5.2, spec G14). Sorted by guid.
    pub ledger: Vec<LedgerEntry>,
    /// Dependency packages whose manifest could not be read, so their identity
    /// (and whether the primary needs them) is unknown: `"{path}: {error}"`,
    /// sorted.
    pub unidentified_packages: Vec<String>,
    /// The encrypted ones among them (G3): no manifest, symbols or source can
    /// be read, so the analysis cannot see into the app at all. Each is its
    /// package key (`.alpackages/<file>`, `../.alpackages/<file>` for an
    /// ancestor's cache, as in the dependency-closure digest), sorted. The file
    /// name is the only hint of what app it holds.
    pub encrypted_packages: Vec<String>,
    /// The primary app's `[EventSubscriber]`s that bound to no publisher
    /// (ambiguous, orphaned, or publisher object not found; engine-switch
    /// S5.2b). Such a subscriber's dispatch is unknown, yet it is no call edge,
    /// so `unknown` does not count it.
    pub unbound_subscriptions: usize,
    /// The workspace files (by `rel_posix`, sorted) whose parse in this build
    /// declared no object: the source of the `No object declaration found in
    /// <rel>` index diagnostic (#160 §4.2.4), so the diagnostics never parse a
    /// second time. GRM-03: each says whether its parse FAILED (a syntax error
    /// left no object readable, so its code is missing: a warning, not the info
    /// row).
    pub files_without_object: Vec<FileWithoutObject>,
}

/// One workspace object (kind and merge key) declared more than once outside
/// every `#if` arm (see [`definite_duplicate_objects`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateObject {
    pub kind: al_syntax::ir::ObjectKind,
    /// The merge's own key ([`crate::program::node::ObjKey::from_source`]):
    /// the number, or the folded name for an object with none.
    pub key: crate::program::node::ObjKey,
    /// The name as the first declaration writes it (logical, unescaped).
    pub name: String,
    /// Every declaration, in (file, start byte) order.
    pub decls: Vec<DuplicateDecl>,
}

/// One declaration of a [`DuplicateObject`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateDecl {
    /// The declaring file, by `rel_posix`.
    pub file: String,
    /// The object declaration's first line, 1-based.
    pub line: u32,
    /// The object declaration's byte range in the file.
    pub span: std::ops::Range<usize>,
    /// The name this declaration writes (logical, unescaped). ENG-268: the
    /// refusal and the LSP rows name each declaration by file and name.
    pub name: String,
    /// Declared in an `#if` arm (`ObjectDecl::conditional`): always `false`
    /// here, since only declarations outside every arm are counted; kept for
    /// ENG-268, which reads the same rows.
    pub conditional: bool,
    /// The declaring file had a syntax error the parser recovered from
    /// (`ParseStatus::Recovered`, the parse's own record): the recovery can
    /// produce a false second declaration.
    pub parse_recovered: bool,
}

impl DuplicateObject {
    /// The declaring files, in order (a file twice when it declares the
    /// object twice).
    #[must_use]
    pub fn files(&self) -> Vec<&str> {
        self.decls.iter().map(|d| d.file.as_str()).collect()
    }

    /// The object as a person names it: `Codeunit 50100`, or
    /// `Interface "IFoo"` for a kind keyed by name.
    #[must_use]
    pub fn what(&self) -> String {
        match &self.key {
            ObjKey::Id(n) => format!("{:?} {n}", self.kind),
            ObjKey::Name(_) => format!("{:?} \"{}\"", self.kind, self.name),
        }
    }

    /// The alc error this duplicate meets: AL0264 by number, AL0197 by name.
    #[must_use]
    pub fn alc_code(&self) -> &'static str {
        match self.key {
            ObjKey::Id(_) => "AL0264",
            ObjKey::Name(_) => "AL0197",
        }
    }

    /// ENG-268: the refusal paragraph for this duplicate, as the commands
    /// print it (they answer nothing).
    #[must_use]
    pub fn refusal_text(&self) -> String {
        let (facts, fix, namespace) = self.facts();
        format!(
            "{facts}, so al-sem answers nothing about this workspace until one declaration is \
             removed or given another {fix}.{namespace}"
        )
    }

    /// ENG-268: the same facts as the language server's message words them.
    /// The editor labels the duplicate and keeps answering from the merged
    /// program; its engine requests (`al-call-hierarchy/explain`, `prove`, ...)
    /// refuse, and the analyzer host drops its status.
    #[must_use]
    pub fn editor_text(&self) -> String {
        let (facts, fix, namespace) = self.facts();
        format!(
            "{facts}. Until one declaration is removed or given another {fix}, the call \
             hierarchy, code lens and diagnostics about {} merge the declarations, and \
             explain, prove, digest, query and the analyzer status answer nothing for this \
             workspace.{namespace}",
            self.what(),
        )
    }

    /// The shared part: what is declared where and the alc error; then the
    /// word to change (`number` or `name`) and the namespace sentence.
    fn facts(&self) -> (String, &'static str, &'static str) {
        let count = match self.decls.len() {
            2 => "twice".to_string(),
            n => format!("{n} times"),
        };
        let places: Vec<String> = self
            .decls
            .iter()
            .map(|d| {
                let caveat = if d.parse_recovered {
                    " (this file has a syntax error; fix it first)"
                } else {
                    ""
                };
                format!("{}:{} (\"{}\"){caveat}", d.file, d.line, d.name)
            })
            .collect();
        let (fix, namespace) = match self.key {
            ObjKey::Id(_) => ("number", ""),
            ObjKey::Name(_) => (
                "name",
                " A namespace does not make the name unique: alc refuses it across namespaces.",
            ),
        };
        let facts = format!(
            "{} is declared {count} in this app: {}. alc refuses this ({})",
            self.what(),
            and_list(&places),
            self.alc_code(),
        );
        (facts, fix, namespace)
    }
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// One workspace file whose parse declared no object (see
/// [`FreshCoverage::files_without_object`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileWithoutObject {
    pub rel: String,
    /// `ParseStatus::Recovered`: the parser met a syntax error.
    pub parse_failed: bool,
    /// [`al_syntax::ir::Recovery::cut_header`].
    pub cut_header: Option<u32>,
}

impl FreshCoverage {
    /// ENG-163: a dependency package the closure asks for was not loaded: missing,
    /// unreadable, failed to ingest, or a package whose manifest could not be read
    /// (one present only at an older version IS loaded). The same ledger
    /// [`Self::dependency_diagnostics`] words.
    #[must_use]
    pub fn a_package_not_loaded(&self) -> bool {
        !self.unidentified_packages.is_empty()
            || self
                .ledger
                .iter()
                .any(|e| e.found.as_ref().is_none_or(|f| f.ingest_error.is_some()))
    }

    /// One `dependencies`-stage warning per problem in the program build's dependency
    /// ledger (engine-switch S5.2b, spec G14), in ledger (guid) order, then one per
    /// package whose manifest could not be read. Missing and older dependencies do not
    /// degrade the preflight on their own (a call into one is already an unknown
    /// edge); an unreadable one does, there. It lives next to the ledger it reads, so
    /// the model builders can keep it on the model without calling up into the gate
    /// (#91).
    pub fn dependency_diagnostics(&self) -> Vec<crate::engine::l5::registry::Diagnostic> {
        let warn = |message: String| crate::engine::l5::registry::Diagnostic {
            severity: "warning".to_string(),
            stage: "dependencies".to_string(),
            message,
        };
        let mut out = Vec::new();
        for e in &self.ledger {
            let what = match e.implied_by {
                Some(field) => format!(
                    "dependency \"{}\" ({}), implied by \"{}\"'s `{field}` version {}",
                    e.name, e.guid, e.declared_by, e.declared_version
                ),
                None => format!(
                    "dependency \"{}\" ({}), declared by \"{}\" at version {}",
                    e.name, e.guid, e.declared_by, e.declared_version
                ),
            };
            match (&e.found, &e.unreadable) {
                (None, Some(err)) => out.push(warn(format!("{what}, could not be read: {err}"))),
                (None, None) => out.push(warn(format!("{what}, is missing"))),
                (Some(f), _) => {
                    if let Some(err) = &f.ingest_error {
                        out.push(warn(format!("{what}, could not be read: {err}")));
                    }
                    if e.below_declared_version() {
                        out.push(warn(format!(
                            "{what}, is present only at version {}",
                            f.version
                        )));
                    }
                }
            }
        }
        out.extend(
            self.unidentified_packages
                .iter()
                .map(|p| warn(format!("dependency package could not be read: {p}"))),
        );
        out
    }
}

/// One dependency in the primary app's reachable declared closure: what an app
/// asked for, and what the snapshot holds for it (engine-switch S5.2, G14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerEntry {
    /// Lowercase app guid.
    pub guid: String,
    /// The name the declaration gives.
    pub name: String,
    /// The app that declared it: the first in breadth-first order from the primary, or, when the
    /// loaded version satisfies that one, the first whose minimum it does not satisfy.
    pub declared_by: String,
    /// The declared minimum version (an AL dependency version is a minimum).
    pub declared_version: String,
    /// A Microsoft Application/Platform-tier app. For the primary app these
    /// come from app.json's `application`/`platform` fields, added by
    /// `dependencies::append_implicit_ms_tier_deps` (ENG-491: each only from
    /// its first release, so "Business Foundation" is not implied before BC 24).
    pub ms_tier: bool,
    /// ENG-241: the field that implies this dependency (`"application"`, `"platform"`) when no
    /// `dependencies[]` entry declares it ([`crate::dependencies::AppDependency::implied_by`]).
    pub implied_by: Option<&'static str>,
    /// The app found in the snapshot, `None` when it is missing.
    pub found: Option<LedgerApp>,
    /// Not found because its package is on disk but could not be read (the
    /// loader's error). `None` when found, or when no package was there.
    pub unreadable: Option<String>,
}

/// What the snapshot holds for a [`LedgerEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerApp {
    pub version: String,
    /// The trust tier of its source (`SymbolOnly` when it has none).
    pub tier: crate::snapshot::TrustTier,
    /// Objects its `SymbolReference.json` declares (`None`: no ABI parsed).
    pub abi_objects: Option<usize>,
    /// Its `SymbolReference.json` could not be read or parsed
    /// (`ProgramGraph::abi_ingest_errors`); the app then looks empty.
    pub ingest_error: Option<String>,
}

impl LedgerEntry {
    /// The found version is below the declared minimum.
    pub fn below_declared_version(&self) -> bool {
        let parse = |v: &str| -> Vec<u64> {
            v.split('.')
                .map(|p| p.trim().parse().unwrap_or(0))
                .collect()
        };
        self.found
            .as_ref()
            .is_some_and(|f| parse(&f.version) < parse(&self.declared_version))
    }
}

/// Symbol-only dep app names in the primary app's reachable declared-dependency
/// closure. BFS over `AppUnit.declared_deps` GUIDs starting at the workspace app;
/// the snapshot may contain UNRELATED cached packages (`load_all_apps` loads every
/// `.app` in ancestor `.alpackages` without app.json filtering), so an unscoped
/// scan would report noise — and under `--require-dependencies` flip exit 4 on it.
///
/// A symbol-only dep whose ABI surface declares zero objects is EXEMPT (see
/// [`FreshCoverage::opaque_apps`]'s doc for the full rationale) — checked
/// directly against `AppUnit::abi`'s parsed object list, the ABI/SymbolReference
/// layer itself, rather than the assembled `ProgramGraph`'s downstream node
/// population (which could apply unrelated filtering/collapsing and would
/// answer a different question than "does this app's ABI declare anything at
/// all").
fn opaque_dependency_closure(snap: &AppSetSnapshot) -> Vec<String> {
    use std::collections::{HashMap, HashSet, VecDeque};
    let by_guid: HashMap<String, &AppUnit> = snap
        .apps
        .iter()
        .map(|u| (u.id.guid.to_ascii_lowercase(), u))
        .collect();
    let primary_guid = snap.workspace_app.guid.to_ascii_lowercase();
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<&AppUnit> = VecDeque::new();
    if let Some(primary) = by_guid.get(&primary_guid) {
        seen.insert(primary_guid.clone());
        queue.push_back(primary);
    }
    let mut opaque: Vec<(String, String)> = Vec::new(); // (name, guid) for stable sort
    while let Some(unit) = queue.pop_front() {
        for dep in &unit.declared_deps {
            let guid = dep.app_id.to_ascii_lowercase();
            if !seen.insert(guid.clone()) {
                continue;
            }
            if let Some(u) = by_guid.get(&guid) {
                let has_abi_objects = u.abi.as_ref().is_some_and(|abi| !abi.objects.is_empty());
                if u.source.is_none() && has_abi_objects {
                    opaque.push((u.id.name.clone(), u.id.guid.clone()));
                }
                queue.push_back(u);
            }
            // A declared dep ABSENT from the snapshot is a real gap, but
            // reporting it is an explicit spec follow-up (OUTSTANDING.md) —
            // not silently widened here.
        }
    }
    opaque.sort();
    opaque.dedup();
    opaque.into_iter().map(|(name, _)| name).collect()
}

/// The preflight's program build: the context (`Summary` dependency
/// profile) and its one resolve. [`build_program_with_coverage`] reduces it
/// with [`reduce_fresh_coverage`] and keeps it for the B3 adapter.
pub fn fresh_program_from_snapshot(
    snap: AppSetSnapshot,
) -> Result<(ProgramContext, ProgramReport), ProgramBuildError> {
    // Reads no dependency body; it DOES read edge details, which a later step
    // will declare in the profile (spec §4).
    fresh_program_from_snapshot_with(
        snap,
        BuildProfile {
            dependency_bodies: DependencyBodies::Summary,
        },
    )
}

/// [`fresh_program_from_snapshot`] under a stated profile: `FULL` for a reader of
/// dependency bodies (the cross-app model, engine-switch S7.3).
///
/// A command entry: it refuses a definite duplicate object (ENG-268).
pub fn fresh_program_from_snapshot_with(
    snap: AppSetSnapshot,
    profile: BuildProfile,
) -> Result<(ProgramContext, ProgramReport), ProgramBuildError> {
    let ctx = build_context_from_snapshot(snap, profile, OnDuplicate::Refuse)?;
    let report = {
        let _s = pt::span("preflight", "preflight.resolve_full");
        // The command builders: no command reads the ABI-integrity check
        // (`ResolvedProgram::from_parts` asserts it was not computed).
        resolve_full_program_with(&ctx, AbiIntegrity::Skip)
    };
    Ok((ctx, report))
}

/// The one program build the detectors' call resolution starts from: snapshot,
/// context + report, and the preflight status reduced from them. `alsem
/// analyze` and the r4/r4f test helper both use it so the two cannot drift.
///
/// There is no verdict cache: the caller needs the context and report, which a
/// cached verdict cannot give (the B3 removal of the preflight cache, see
/// CHANGELOG).
pub fn build_program_with_coverage(
    inputs: &Arc<WorkspaceInputs>,
) -> Result<(ProgramContext, ProgramReport, FreshCoverage), ProgramBuildError> {
    build_program_with_coverage_profiled(
        inputs,
        BuildProfile {
            dependency_bodies: DependencyBodies::Summary,
        },
    )
}

/// [`build_program_with_coverage`] under a stated profile (engine-switch S7.3: the
/// cross-app model reads dependency bodies, so it builds `FULL`).
pub fn build_program_with_coverage_profiled(
    inputs: &Arc<WorkspaceInputs>,
    profile: BuildProfile,
) -> Result<(ProgramContext, ProgramReport, FreshCoverage), ProgramBuildError> {
    pt::counter_delta("build.program", 1);
    let (snap, load) = {
        let _s = pt::span("preflight", "preflight.snapshot_build");
        (SnapshotBuilder {
            workspace_root: inputs.workspace.clone(),
            local_providers: vec![],
        })
        .build_with_inputs(inputs, DependencySource::default(), &DepCache::default())
        .map_err(|e| format!("snapshot build failed: {e:#}"))?
    };
    // #160 §4.1.5: the probe's `program.parsed_ir` is the growth from here to
    // `2.parse` (the command path had no mark between the snapshot and the parse).
    crate::census_hook::mark("1.snapshot");
    let (ctx, report) = fresh_program_from_snapshot_with(snap, profile)?;
    let fc = reduce_fresh_coverage(&ctx, &report, &load.unreadable, &inputs.workspace);
    Ok((ctx, report, fc))
}

/// Which dependency apps a cross-app build loaded, and how: one row per required
/// dependency (`appId`, `name`, `publisher`, `version`, `source`), plus one
/// `source: "missing"` row per declared dependency the ledger did not find, sorted
/// by name then appId. `reason` (ENG-1068) says why an app is not loaded when that is
/// more than "not found". The ONE producer of `alsem graph`'s `meta.apps` and of the
/// `dependencies.apps` statement in `alsem digest` / `alsem query` (#66) and
/// `alsem events` / `alsem policy check` (#70), so they cannot describe the same
/// build differently.
#[must_use]
pub fn loaded_apps(ctx: &ProgramContext, coverage: &FreshCoverage) -> Vec<serde_json::Value> {
    let snap = ctx.snapshot();
    let mut apps: Vec<serde_json::Value> = snap
        .apps
        .iter()
        .filter(|u| ctx.is_required_dependency(&u.id))
        .map(|u| {
            let mut row = serde_json::json!({
                "appId": u.id.guid.to_ascii_lowercase(),
                "name": u.id.name,
                "publisher": u.id.publisher,
                "version": u.id.version,
                "source": source_label(u.source.as_ref().map(|s| s.tier)),
            });
            let empty = |l: &LedgerEntry| {
                l.guid.eq_ignore_ascii_case(&u.id.guid)
                    && l.found.as_ref().is_some_and(|f| f.ingest_error.is_some())
            };
            if coverage.ledger.iter().any(empty) {
                row["reason"] = "its symbols could not be read".into();
            }
            row
        })
        .collect();
    for missing in coverage.ledger.iter().filter(|l| l.found.is_none()) {
        let mut row = serde_json::json!({
            "appId": missing.guid,
            "name": missing.name,
            "version": missing.declared_version,
            "source": "missing",
        });
        // Which app a package with an unreadable manifest is, nobody knows.
        let unknown = coverage.unidentified_packages.len();
        if missing.unreadable.is_some() {
            row["reason"] = "could not be read".into();
        } else if unknown > 0 {
            let s = if unknown == 1 { "" } else { "s" };
            row["reason"] = format!("not found, but {unknown} package{s} could not be read").into();
        }
        apps.push(row);
    }
    apps.sort_by(|a, b| {
        (a["name"].as_str(), a["appId"].as_str()).cmp(&(b["name"].as_str(), b["appId"].as_str()))
    });
    apps
}

fn source_label(tier: Option<crate::snapshot::TrustTier>) -> &'static str {
    use crate::snapshot::TrustTier;
    match tier {
        None | Some(TrustTier::SymbolOnly) => "symbolOnly",
        Some(TrustTier::Workspace) => "workspace",
        Some(TrustTier::EmbeddedSource) => "embedded",
        Some(TrustTier::LocalSourceVerified) => "localVerified",
        Some(TrustTier::LocalSourceApproximate) => "localApproximate",
    }
}

/// How `alsem digest` / `alsem query` (#66) and `alsem events` / `alsem policy
/// check` (#70) loaded dependencies: `crossApp` (the default, the same model
/// `alsem analyze` builds) with the apps it loaded, or `singleApp`
/// (`--single-app`) with none. Rendered as the output's `dependencies` object.
#[derive(Debug, Clone, Default)]
pub struct LoadedDependencies {
    pub cross_app: bool,
    /// [`loaded_apps`] rows; empty in single-app mode.
    pub apps: Vec<serde_json::Value>,
}

impl LoadedDependencies {
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": if self.cross_app { "crossApp" } else { "singleApp" },
            "apps": self.apps,
        })
    }

    /// One human line naming the loaded apps, or `None` when none were loaded (so
    /// human output for a workspace with no dependency does not change).
    #[must_use]
    pub fn human_line(&self) -> Option<String> {
        if self.apps.is_empty() {
            return None;
        }
        let names: Vec<String> = self
            .apps
            .iter()
            .map(|a| {
                format!(
                    "{} ({})",
                    a["name"].as_str().unwrap_or(""),
                    a["source"].as_str().unwrap_or("")
                )
            })
            .collect();
        Some(format!("dependencies: {}", names.join(", ")))
    }

    /// W2-7 (2g, design §3.8 rule 5): `text` (a HUMAN output) with every
    /// `dep:<app guid>:<path>` location printed `dep:<app name>:<path>`, the
    /// name followed by ` (<first 8 of the guid>)` when two loaded apps share
    /// it, and `%20` in the location's path printed as a space. JSON keeps the
    /// guid (the `aldump --dump-dependency-source` citation contract).
    #[must_use]
    pub fn readable_locations(&self, text: String) -> String {
        readable_locations(&self.apps, text)
    }

    /// `text` with [`Self::human_line`] as its first line, when there is one.
    #[must_use]
    pub fn prefix_human(&self, text: String) -> String {
        match self.human_line() {
            Some(line) => format!("{line}\n{text}"),
            None => text,
        }
    }
}

/// [`LoadedDependencies::readable_locations`] over the loaded apps' rows
/// (`appId`, `name`).
#[must_use]
pub fn readable_locations(apps: &[serde_json::Value], text: String) -> String {
    {
        let mut by_guid: std::collections::HashMap<String, &str> = Default::default();
        let mut uses: std::collections::HashMap<&str, usize> = Default::default();
        for a in apps {
            if let (Some(g), Some(n)) = (a["appId"].as_str(), a["name"].as_str()) {
                by_guid.insert(g.to_ascii_lowercase(), n);
                *uses.entry(n).or_default() += 1;
            }
        }
        if by_guid.is_empty() || !text.contains("dep:") {
            return text;
        }
        let is_guid = |s: &str| {
            s.len() == 36
                && s.char_indices().all(|(i, c)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        c == '-'
                    } else {
                        c.is_ascii_hexdigit()
                    }
                })
        };
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(at) = rest.find("dep:") {
            out.push_str(&rest[..at]);
            let after = &rest[at + 4..];
            let guid = after.get(..36).filter(|g| is_guid(g));
            let name = guid
                .filter(|_| after.as_bytes().get(36) == Some(&b':'))
                .and_then(|g| by_guid.get(&g.to_ascii_lowercase()).map(|n| (g, *n)));
            let Some((g, n)) = name else {
                out.push_str("dep:");
                rest = after;
                continue;
            };
            out.push_str("dep:");
            out.push_str(n);
            if uses.get(n).copied().unwrap_or(0) > 1 {
                out.push_str(&format!(" ({})", &g[..8]));
            }
            out.push(':');
            // The location's path: up to the first character that ends a
            // location in the human outputs.
            let path = &after[37..];
            let end = path
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | ',' | ';'))
                .unwrap_or(path.len());
            out.push_str(&path[..end].replace("%20", " "));
            rest = &path[end..];
        }
        out.push_str(rest);
        out
    }
}

/// ENG-256: the definite duplicate objects among `units` (the workspace's
/// parsed units): each object kind and merge key
/// ([`crate::program::node::ObjKey::from_source`]: the number, or the folded
/// name for an object with none) declared more than once outside every `#if`
/// arm, in (kind, key) order, each with every declaration's file, line, span
/// and arm flag. Only declarations with `ObjectDecl::conditional == false` are
/// counted: two in arms may be alternatives (`#if X … #else …`), which alc
/// compiles, and every collision that involves an arm is ENG-268's.
///
/// The one counting rule. It needs no program context, so ENG-268, its next
/// user, calls it unchanged at the build's refusal point and in the LSP's
/// rung 2, before a context exists, and turns these rows into a refusal.
#[must_use]
pub fn definite_duplicate_objects<'a>(
    units: impl IntoIterator<Item = &'a ParsedUnit>,
) -> Vec<DuplicateObject> {
    use crate::program::node::ObjKey;
    type Found<'o> = (&'o al_syntax::ir::ObjectDecl, DuplicateDecl);
    let mut by_key: std::collections::BTreeMap<
        (al_syntax::ir::ObjectKind, ObjKey),
        Vec<Found<'a>>,
    > = std::collections::BTreeMap::new();
    for f in units.into_iter().flat_map(|u| &u.files) {
        for o in f.file.objects.iter().filter(|o| !o.conditional) {
            let key = ObjKey::from_source(o);
            // A declaration with neither number nor name (a header the
            // parser lost) identifies nothing to collide with.
            if key.raw_text().is_empty() {
                continue;
            }
            let decl = DuplicateDecl {
                file: f.virtual_path.clone(),
                line: o.origin.start.row + 1,
                span: o.origin.byte(),
                // Named below, for the duplicates alone.
                name: String::new(),
                conditional: o.conditional,
                parse_recovered: f.file.parse_status == al_syntax::ir::ParseStatus::Recovered,
            };
            by_key.entry((o.kind, key)).or_default().push((o, decl));
        }
    }
    by_key
        .into_iter()
        .filter(|(_, found)| found.len() > 1)
        .map(|((kind, key), mut found)| {
            found.sort_by(|a, b| (&a.1.file, a.1.span.start).cmp(&(&b.1.file, b.1.span.start)));
            DuplicateObject {
                kind,
                key,
                name: crate::program::body::ir_walk::ir_object_name(found[0].0),
                decls: found
                    .into_iter()
                    .map(|(o, mut d)| {
                        d.name = crate::program::body::ir_walk::ir_object_name(o);
                        d
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Reduce a [`fresh_program_from_snapshot`] result to the preflight status.
/// `unreadable` is the dependency loader's list of packages it could not read
/// (`DependencyLoadReport::unreadable`); `workspace_root` keys the encrypted
/// ones.
pub fn reduce_fresh_coverage(
    ctx: &ProgramContext,
    report: &ProgramReport,
    unreadable: &[crate::dependencies::UnreadableDependency],
    workspace_root: &Path,
) -> FreshCoverage {
    let opaque_apps = {
        let _s = pt::span("preflight", "preflight.opaque_closure");
        opaque_dependency_closure(&ctx.snap)
    };
    let ledger = {
        let _s = pt::span("preflight", "preflight.ledger");
        dependency_ledger(&ctx.snap, &ctx.graph, unreadable)
    };
    let mut unidentified_packages: Vec<String> = unreadable
        .iter()
        .filter(|u| u.guid.is_none())
        .map(|u| format!("{}: {}", u.path.display(), u.error))
        .collect();
    unidentified_packages.sort();
    let mut encrypted_packages: Vec<String> = unreadable
        .iter()
        .filter(|u| u.encrypted)
        .map(|u| {
            super::semantic_golden::package_key(workspace_root, &u.path)
                .unwrap_or_else(|| u.path.display().to_string())
        })
        .collect();
    encrypted_packages.sort();
    let unbound_subscriptions = {
        use crate::program::resolve::index::{SubscriberIndex, SubscriptionOutcome};
        SubscriberIndex::build(&ctx.graph)
            .subscriptions()
            .iter()
            .filter(|s| {
                s.subscriber.object.app == ctx.primary_app_ref
                    && !matches!(s.outcome, SubscriptionOutcome::Bound(_))
            })
            .count()
    };
    let mut files_without_object: Vec<FileWithoutObject> = ctx
        .parsed()
        .iter()
        .filter(|u| u.app == ctx.snap.workspace_app)
        .flat_map(|u| &u.files)
        .filter(|f| f.file.objects.is_empty())
        .map(|f| FileWithoutObject {
            rel: f.virtual_path.clone(),
            parse_failed: f.file.parse_status == al_syntax::ir::ParseStatus::Recovered,
            cut_header: f.file.recovery.and_then(|r| r.cut_header),
        })
        .collect();
    files_without_object.sort_by(|a, b| a.rel.cmp(&b.rel));
    FreshCoverage {
        files_without_object,
        unbound_subscriptions,
        unknown: report.primary_histogram.unknown,
        coverage_holds: coverage_holds(&report.coverage),
        recovered_files: report.recovered_files.len(),
        opaque_apps,
        ledger,
        unidentified_packages,
        encrypted_packages,
    }
}

/// The primary app's reachable declared dependencies, as declared and as found
/// (engine-switch S5.2, G14): the same breadth-first walk as
/// [`opaque_dependency_closure`], keeping every declaration, including one whose
/// app is missing from the snapshot. A missing app's own dependencies are unknown,
/// so the walk does not continue through it.
pub(crate) fn dependency_ledger(
    snap: &AppSetSnapshot,
    graph: &ProgramGraph,
    unreadable: &[crate::dependencies::UnreadableDependency],
) -> Vec<LedgerEntry> {
    let unreadable_by_guid: HashMap<String, &str> = unreadable
        .iter()
        .filter_map(|u| Some((u.guid.as_ref()?.to_ascii_lowercase(), u.error.as_str())))
        .collect();
    use std::collections::{HashMap, VecDeque};
    let by_guid: HashMap<String, &AppUnit> = snap
        .apps
        .iter()
        .map(|u| (u.id.guid.to_ascii_lowercase(), u))
        .collect();
    let errors: HashMap<String, &str> = graph
        .abi_ingest_errors
        .iter()
        .map(|e| {
            (
                graph.apps.resolve(e.app).guid.to_ascii_lowercase(),
                e.message.as_str(),
            )
        })
        .collect();
    let ms_tier: HashSet<String> = crate::dependencies::MS_APPLICATION_TIER
        .iter()
        .map(|(g, _, _)| g)
        .chain(crate::dependencies::MS_PLATFORM_TIER.iter().map(|(g, _)| g))
        .map(|g| g.to_ascii_lowercase())
        .collect();
    let primary_guid = snap.workspace_app.guid.to_ascii_lowercase();
    let mut entries: HashMap<String, LedgerEntry> = HashMap::new();
    let mut queue: VecDeque<&AppUnit> = VecDeque::new();
    if let Some(primary) = by_guid.get(&primary_guid) {
        queue.push_back(primary);
    }
    while let Some(unit) = queue.pop_front() {
        for dep in &unit.declared_deps {
            let guid = dep.app_id.to_ascii_lowercase();
            if guid == primary_guid {
                continue;
            }
            if let Some(e) = entries.get_mut(&guid) {
                // ENG-584: a later app may be the only one that needs a newer version than the
                // loaded one; the warning then names that app and its version.
                if !e.below_declared_version()
                    && e.found.as_ref().is_some_and(|f| {
                        crate::dependencies::version_below(&f.version, &dep.version)
                    })
                {
                    e.name = dep.name.clone();
                    e.declared_by = unit.id.name.clone();
                    e.declared_version = dep.version.clone();
                    e.implied_by = dep.implied_by;
                }
                continue;
            }
            let found = by_guid.get(&guid).map(|u| {
                queue.push_back(u);
                LedgerApp {
                    version: u.id.version.clone(),
                    tier: u
                        .source
                        .as_ref()
                        .map_or(crate::snapshot::TrustTier::SymbolOnly, |s| s.tier),
                    abi_objects: u.abi.as_ref().map(|a| a.objects.len()),
                    ingest_error: errors.get(&guid).map(|m| m.to_string()),
                }
            });
            entries.insert(
                guid.clone(),
                LedgerEntry {
                    unreadable: if found.is_none() {
                        unreadable_by_guid.get(&guid).map(|m| m.to_string())
                    } else {
                        None
                    },
                    ms_tier: ms_tier.contains(&guid),
                    guid,
                    name: dep.name.clone(),
                    declared_by: unit.id.name.clone(),
                    declared_version: dep.version.clone(),
                    implied_by: dep.implied_by,
                    found,
                },
            );
        }
    }
    let mut ledger: Vec<LedgerEntry> = entries.into_values().collect();
    ledger.sort_by(|a, b| a.guid.cmp(&b.guid));
    ledger
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Increment histogram counters for one edge, mirroring [`Histogram::of_edges`].
fn count_into_histogram(h: &mut Histogram, e: &Edge) {
    use crate::program::resolve::edge::ObligationOutcome;

    h.total += 1;
    match classify_obligation(e) {
        ObligationOutcome::Resolved => {
            // Classify by best evidence (Source=0, Catalog=1, Abi/Opaque=2).
            let mut best: Option<u8> = None;
            for r in &e.routes {
                if r.evidence.kind() == EvidenceKind::Unknown
                    || r.target == RouteTarget::Unresolved
                    || !r.fires_by_default()
                {
                    continue;
                }
                let score: u8 = match r.evidence {
                    Evidence::Source => 0,
                    Evidence::Catalog => 1,
                    Evidence::Abi | Evidence::Opaque => 2,
                    Evidence::Unknown(_) => continue,
                };
                best = Some(best.map_or(score, |b: u8| b.min(score)));
            }
            match best {
                Some(0) => h.resolved_source += 1,
                Some(1) => h.resolved_catalog += 1,
                Some(_) => h.resolved_abi_external += 1,
                None => {
                    unreachable!("Resolved edge must have >=1 default-firing non-Unknown route")
                }
            }
        }
        ObligationOutcome::ConditionalResolved => h.conditional_resolved += 1,
        ObligationOutcome::HonestDynamic => h.honest_dynamic += 1,
        ObligationOutcome::HonestEmpty => h.honest_empty += 1,
        ObligationOutcome::Unknown => h.unknown += 1,
        ObligationOutcome::AmbiguousResolved => h.ambiguous_resolved += 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::node::ObjKey;
    use crate::program::resolve::edge::{Condition, SourcePos};
    use crate::snapshot::parse_snapshot;

    /// One workspace unit of `files` (path, source), as the build parses it.
    fn dup_unit(files: &[(&str, &str)]) -> ParsedUnit {
        let app = crate::snapshot::AppId {
            guid: String::new(),
            name: "Ws".into(),
            publisher: "T".into(),
            version: "1.0.0.0".into(),
        };
        ParsedUnit {
            app: app.clone(),
            files: files
                .iter()
                .map(|(path, src)| ParsedFile {
                    virtual_path: (*path).to_string(),
                    file: Arc::new(al_syntax::parse(src)),
                    provenance: crate::snapshot::Provenance {
                        app: app.clone(),
                        tier: crate::snapshot::TrustTier::Workspace,
                        content_hash: String::new(),
                    },
                    text: (*src).into(),
                })
                .collect(),
        }
    }

    /// ENG-256: `definite_duplicate_objects` returns, per duplicate, its kind,
    /// the merge's key and every declaration's file, 1-based line, byte span,
    /// arm flag and whether the file's parse recovered from a syntax error
    /// (ENG-268 places its LSP ranges from them). A number key (codeunit
    /// 50100) and a name key (two `interface "IFoo"`, AL0197) are both found;
    /// declarations in an `#if` arm are not counted. `src/C.al` has a syntax
    /// error inside its interface (recovered).
    ///
    /// DISCRIMINATION P10 (2026-12-01): break: name keys are skipped (only
    /// `ObjKey::Id` counted): fails (no `Interface` row), as does the CLI's
    /// `a_duplicate_interface_name_is_named_too`; reverted, both pass.
    #[test]
    fn definite_duplicates_carry_kind_key_and_each_declaration() {
        type Decl = (String, u32, usize, bool, bool);
        let a = "codeunit 50100 \"A\" { }\ninterface \"IFoo\" { }\n";
        let b = "\ncodeunit 50100 \"B\" { }\n#if X\ninterface \"IFoo\" { }\n#endif\n";
        let c = "interface \"ifoo\"\n{\n    procedure Q(;\n}\n";
        let unit = dup_unit(&[("src/A.al", a), ("src/B.al", b), ("src/C.al", c)]);
        let got = definite_duplicate_objects([&unit]);
        let rows: Vec<(String, ObjKey, String, Vec<Decl>)> = got
            .iter()
            .map(|d| {
                (
                    format!("{:?}", d.kind),
                    d.key.clone(),
                    d.name.clone(),
                    d.decls
                        .iter()
                        .map(|x| {
                            (
                                x.file.clone(),
                                x.line,
                                x.span.start,
                                x.conditional,
                                x.parse_recovered,
                            )
                        })
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "Codeunit".to_string(),
                    ObjKey::Id(50100),
                    "A".to_string(),
                    vec![
                        ("src/A.al".to_string(), 1, 0, false, false),
                        ("src/B.al".to_string(), 2, 1, false, false)
                    ]
                ),
                (
                    "Interface".to_string(),
                    ObjKey::Name("ifoo".into()),
                    "IFoo".to_string(),
                    vec![
                        ("src/A.al".to_string(), 2, 23, false, false),
                        ("src/C.al".to_string(), 1, 0, false, true)
                    ]
                ),
            ]
        );
        let first = &got[0].decls[0];
        assert_eq!(&a[first.span.clone()], "codeunit 50100 \"A\" { }");
        // ENG-268: each declaration carries the name it writes.
        let names = |d: &DuplicateObject| -> Vec<String> {
            d.decls.iter().map(|x| x.name.clone()).collect()
        };
        assert_eq!(names(&got[0]), ["A", "B"]);
        assert_eq!(names(&got[1]), ["IFoo", "ifoo"]);
    }

    /// ENG-268: the refusal text names every declaration by `file:line` and
    /// name, says "twice" or "N times", gives the alc code and the fix, adds
    /// the namespace sentence for a kind keyed by name, and flags a file with
    /// a recovered parse. Message shape only (no discrimination proof: wording).
    #[test]
    fn refusal_text_names_every_declaration() {
        let decl = |file: &str, line: u32, name: &str, recovered: bool| DuplicateDecl {
            file: file.into(),
            line,
            span: 0..1,
            name: name.into(),
            conditional: false,
            parse_recovered: recovered,
        };
        let by_number = DuplicateObject {
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(50100),
            name: "A".into(),
            decls: vec![
                decl("src/A.Codeunit.al", 1, "A", false),
                decl("src/C.Codeunit.al", 1, "C", false),
            ],
        };
        assert_eq!(
            by_number.refusal_text(),
            "Codeunit 50100 is declared twice in this app: src/A.Codeunit.al:1 (\"A\") and \
             src/C.Codeunit.al:1 (\"C\"). alc refuses this (AL0264), so al-sem answers nothing \
             about this workspace until one declaration is removed or given another number."
        );
        // The editor keeps answering under the label: same facts, no "answers nothing".
        assert_eq!(
            by_number.editor_text(),
            "Codeunit 50100 is declared twice in this app: src/A.Codeunit.al:1 (\"A\") and \
             src/C.Codeunit.al:1 (\"C\"). alc refuses this (AL0264). Until one declaration is \
             removed or given another number, the call hierarchy, code lens and diagnostics \
             about Codeunit 50100 merge the declarations, and explain, prove, digest, query and \
             the analyzer status answer nothing for this workspace."
        );
        let by_name = DuplicateObject {
            kind: ObjectKind::Interface,
            key: ObjKey::Name("ifoo".into()),
            name: "IFoo".into(),
            decls: vec![
                decl("A.al", 1, "IFoo", false),
                decl("A.al", 5, "IFoo", false),
                decl("B.al", 2, "ifoo", true),
            ],
        };
        let text = by_name.refusal_text();
        assert!(text.starts_with(
            "Interface \"IFoo\" is declared 3 times in this app: A.al:1 (\"IFoo\"), \
             A.al:5 (\"IFoo\") and B.al:2 (\"ifoo\") (this file has a syntax error; fix it first)."
        ));
        assert!(text.contains("(AL0197)"), "{text}");
        assert!(text.contains("given another name."), "{text}");
        assert!(
            text.ends_with(
                "A namespace does not make the name unique: alc refuses it across namespaces."
            ),
            "{text}"
        );
        let both = Refusal::DuplicateObjects(vec![by_number.clone(), by_name.clone()]);
        assert_eq!(
            both.to_string(),
            format!("{}\n\n{}", by_number.refusal_text(), by_name.refusal_text())
        );
        assert_eq!(
            ProgramBuildError::Refused(both.clone()).to_string(),
            both.to_string(),
            "a refusal prints with no prefix"
        );
    }

    /// ENG-268 T7: the workspace's own `.app` (same GUID) in `.alpackages`,
    /// declaring the workspace's codeunit, is no duplicate: the snapshot
    /// drops it by GUID, and alc builds that layout. Asserted, not refused.
    #[test]
    fn the_workspaces_own_app_in_alpackages_is_no_duplicate() {
        use crate::engine::deps::app_package_zip::test_apps;
        const GUID: &str = "26800000-0000-4000-8000-0000000000a7";
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join(".alpackages")).unwrap();
        std::fs::write(
            root.join("app.json"),
            format!(r#"{{"id":"{GUID}","name":"Own","publisher":"P","version":"1.0.0.0"}}"#),
        )
        .unwrap();
        std::fs::write(
            root.join("src/A.Codeunit.al"),
            "codeunit 50100 \"A\"\n{\n    procedure DoIt()\n    begin\n    end;\n}\n",
        )
        .unwrap();
        let manifest = test_apps::manifest_xml(GUID, "Own");
        let symbols =
            r#"{"Codeunits":[{"Id":50100,"Name":"A","Methods":[{"Name":"DoIt","Id":1}]}]}"#;
        let app = test_apps::build_app(&[
            ("NavxManifest.xml", manifest.as_bytes()),
            ("SymbolReference.json", symbols.as_bytes()),
        ]);
        std::fs::write(root.join(".alpackages/P_Own_0.9.0.0.app"), app).unwrap();
        let ctx = build_context_res(root).expect("not refused");
        assert!(ctx.duplicate_objects().is_empty());
    }

    /// ENG-268 G2: duplicates are a workspace-only fact. A source dependency
    /// declaring the workspace's `codeunit 50100` again, with its body kept
    /// (`FULL`), is not refused. The precondition shows the dependency unit
    /// would be a duplicate if the check were fed it.
    #[test]
    fn a_dependency_redeclaring_a_workspace_object_is_no_duplicate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let dep = "26800000-0000-4000-8000-0000000000d1";
        write(
            "d1/app.json",
            &format!(r#"{{"id":"{dep}","name":"D1","publisher":"P","version":"1.0.0.0"}}"#),
        );
        write(
            "d1/src/X.Codeunit.al",
            "codeunit 50100 \"X\"\n{\n    procedure P()\n    begin\n    end;\n}\n",
        );
        write(
            "ws/app.json",
            &format!(
                r#"{{"id":"26800000-0000-4000-8000-0000000000a8","name":"Ws","publisher":"P","version":"1.0.0.0","dependencies":[{{"id":"{dep}","name":"D1","publisher":"P","version":"1.0.0.0"}}]}}"#
            ),
        );
        write("ws/al-sem.dependencies.json", r#"{"sources":["../d1"]}"#);
        write(
            "ws/src/A.Codeunit.al",
            "codeunit 50100 \"A\"\n{\n    procedure DoIt()\n    begin\n    end;\n}\n",
        );
        let ctx = build_context_res(&root.join("ws")).expect("not refused");
        let deps = ctx
            .dep_bodies()
            .expect("precondition: FULL keeps the dependency bodies");
        assert_eq!(
            definite_duplicate_objects(ctx.parsed().iter().chain(deps)).len(),
            1,
            "precondition: the dependency declares the workspace's codeunit again"
        );
        assert!(ctx.duplicate_objects().is_empty());
    }

    fn call_site(caller: &str, line: u32) -> ObligationId {
        ObligationId::CallSite {
            caller: rid(caller),
            span: CanonicalSpan {
                unit: "F.al".into(),
                start: SourcePos { line, col: 0 },
                end: SourcePos { line, col: 1 },
            },
            callee_fp: u64::from(line),
        }
    }

    fn edge_for(id: &ObligationId) -> ClassifiedEdge {
        let (caller, span, fp) = match id {
            ObligationId::CallSite {
                caller,
                span,
                callee_fp,
            }
            | ObligationId::TableEvent {
                caller,
                span,
                callee_fp,
            }
            | ObligationId::Background {
                caller,
                span,
                callee_fp,
            }
            | ObligationId::PlatformEvent {
                caller,
                span,
                callee_fp,
            }
            | ObligationId::TestHandler {
                caller,
                span,
                callee_fp,
            } => (caller.clone(), span.clone(), *callee_fp),
            ObligationId::Publisher(_) => unreachable!("a call-site fixture"),
        };
        let kind = match id {
            ObligationId::CallSite { .. } => ObligationKind::CallSite,
            ObligationId::TableEvent { .. } => ObligationKind::TableEvent,
            ObligationId::Background { .. } => ObligationKind::Background,
            ObligationId::PlatformEvent { .. } => ObligationKind::PlatformEvent,
            ObligationId::TestHandler { .. } => ObligationKind::TestHandler,
            ObligationId::Publisher(_) => unreachable!("a call-site fixture"),
        };
        ClassifiedEdge::new(
            kind,
            Edge {
                from: caller.clone(),
                site: SiteId {
                    caller,
                    span,
                    callee_fingerprint: fp,
                },
                kind: EdgeKind::Call,
                shape: DispatchShape::Exact,
                completeness: SetCompleteness::Complete,
                routes: Vec::new(),
            },
            None,
        )
    }

    fn facts_named(field: &str) -> SiteFacts {
        let mut f = SiteFacts::default();
        f.rare_mut().validate_field = Some(field.into());
        f
    }

    /// ENG-87: an edge's obligation id is derived from its own site (or, for a publisher, its
    /// routine), and `has_obligation` (which the dependency site facts' lookup uses) answers
    /// for exactly that id: not for the same parts under another kind, nor for an id that
    /// differs in caller, span or callee fingerprint alone.
    #[test]
    fn an_edge_has_exactly_its_derived_obligation() {
        let id = call_site("A", 3);
        let e = edge_for(&id);
        assert_eq!(e.obligation_id(), id);
        assert!(e.has_obligation(&id));
        let ObligationId::CallSite {
            caller,
            span,
            callee_fp,
        } = id.clone()
        else {
            unreachable!()
        };
        let other_unit = CanonicalSpan {
            unit: "G.al".into(),
            ..span.clone()
        };
        let others = [
            ObligationId::Background {
                caller: caller.clone(),
                span: span.clone(),
                callee_fp,
            },
            ObligationId::TableEvent {
                caller: caller.clone(),
                span: span.clone(),
                callee_fp,
            },
            ObligationId::CallSite {
                caller: caller.clone(),
                span: span.clone(),
                callee_fp: callee_fp + 1,
            },
            ObligationId::CallSite {
                caller: rid("B"),
                span: span.clone(),
                callee_fp,
            },
            ObligationId::CallSite {
                caller: caller.clone(),
                span: other_unit,
                callee_fp,
            },
            // sol: the start or the end alone (a predicate comparing the unit only passes the
            // case above).
            ObligationId::CallSite {
                caller: caller.clone(),
                span: CanonicalSpan {
                    start: SourcePos {
                        col: span.start.col + 1,
                        ..span.start
                    },
                    ..span.clone()
                },
                callee_fp,
            },
            ObligationId::CallSite {
                caller: caller.clone(),
                span: CanonicalSpan {
                    end: SourcePos {
                        line: span.end.line + 1,
                        ..span.end
                    },
                    ..span.clone()
                },
                callee_fp,
            },
            ObligationId::Publisher(caller.clone()),
        ];
        for other in &others {
            assert!(!e.has_obligation(other), "{other:?}");
            assert_ne!(e.obligation_id(), *other);
        }
        // Fable: an edge whose `from` differs from its site's caller, so a site id read from
        // `from`, or a publisher id read from the site, cannot pass.
        let mut split = e.clone();
        split.edge.from = rid("P");
        assert_eq!(
            split.obligation_id(),
            id,
            "a site id is the site's, not `from`'s"
        );
        assert!(split.has_obligation(&id));
        assert!(!split.has_obligation(&ObligationId::CallSite {
            caller: rid("P"),
            span: span.clone(),
            callee_fp,
        }));
        let p = ClassifiedEdge::new(ObligationKind::Publisher, split.edge.clone(), None);
        assert_eq!(p.obligation_id(), ObligationId::Publisher(rid("P")));
        assert!(p.has_obligation(&ObligationId::Publisher(rid("P"))));
        assert!(
            !p.has_obligation(&ObligationId::Publisher(caller)),
            "a publisher id is `from`'s, not the site's caller"
        );
        assert!(
            !p.has_obligation(&id),
            "a publisher edge is not its site's call"
        );
    }

    /// sol: an edge's `Debug` (the session's program dump prints edges with it) is the
    /// pre-ENG-87 derived form, the derived id in its old `obligation_id` field.
    #[test]
    fn an_edges_debug_keeps_the_obligation_id_field() {
        let id = call_site("A", 3);
        let e = edge_for(&id);
        assert_eq!(
            format!("{e:?}"),
            format!(
                "ClassifiedEdge {{ obligation_id: {id:?}, edge: {:?}, site: None }}",
                e.edge
            )
        );
    }

    /// ENG-92: the dependency facts keyed through their edges answer exactly what the
    /// map they were built from answered: a key with an edge, a key with none (kept
    /// whole), a key absent from both, and a `TableEvent` sibling's own id (a miss, as
    /// in the map, whose keys are all call sites).
    #[test]
    fn dep_site_facts_answer_as_the_map() {
        let (a, b, c, d) = (
            call_site("p", 1),
            call_site("p", 2),
            call_site("q", 3),
            call_site("r", 4),
        );
        let sibling = match &a {
            ObligationId::CallSite {
                caller,
                span,
                callee_fp,
            } => ObligationId::TableEvent {
                caller: caller.clone(),
                span: span.clone(),
                callee_fp: *callee_fp,
            },
            _ => unreachable!(),
        };
        let edges: Vec<ClassifiedEdge> = [&a, &b, &c, &sibling].into_iter().map(edge_for).collect();
        let mut map = SiteFactsByObligation::default();
        map.insert(a.clone(), facts_named("a"));
        map.insert(c.clone(), facts_named("c"));
        map.insert(d.clone(), facts_named("d"));
        let dep = DepSiteFacts::new(Arc::new(edges), map.clone());
        for k in [&a, &b, &c, &d, &sibling, &call_site("z", 9)] {
            assert_eq!(dep.get(k), map.get(k), "{k:?}");
            assert_eq!(dep.contains_key(k), map.contains_key(k));
        }
        assert_eq!(dep.len(), map.len());
        assert_eq!(dep.spilled(), 1, "`d` has no edge");
        let mut got: Vec<_> = dep.iter().map(|(k, f)| (k.into_owned(), f)).collect();
        let mut want: Vec<_> = map.iter().map(|(k, f)| (k.clone(), f)).collect();
        got.sort_by(|x, y| x.0.cmp(&y.0));
        want.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(got, want);
    }

    /// ENG-92: an entry points at an edge by index, so facts read through a rebuilt edge
    /// vector (a refresh that kept the old indices) must show it: the key check against the
    /// edge turns a stale index into a miss, which the session's cold-oracle comparison sees
    /// (dropping the check fails this test). Entries are found by the key's hash, so even a
    /// stale vector never answers another site's facts. Built over the new vector, every key
    /// answers again. (Production re-points the facts with `with_edges`; the edges-copy paths
    /// are guarded by the `keyed_through` debug assertion in `ResolvedProgram`.)
    #[test]
    fn a_stale_edge_vector_never_answers_with_another_sites_facts() {
        let keys: Vec<ObligationId> = (1..=6).map(|l| call_site("p", l)).collect();
        let edges: Vec<ClassifiedEdge> = keys.iter().map(edge_for).collect();
        let mut map = SiteFactsByObligation::default();
        for (i, k) in keys.iter().enumerate() {
            map.insert(k.clone(), facts_named(&format!("f{i}")));
        }
        // The rebuilt vector: one new site first, so every old index is off by one.
        let new_site = call_site("n", 0);
        let mut rebuilt = vec![edge_for(&new_site)];
        rebuilt.extend(edges.iter().cloned());
        let mut stale = DepSiteFacts::new(Arc::new(edges), map.clone());
        stale.edges = Arc::new(rebuilt.clone());
        let mut misses = 0;
        for k in &keys {
            match stale.get(k) {
                Some(f) => assert_eq!(Some(f), map.get(k), "{k:?} answered another site's facts"),
                None => misses += 1,
            }
        }
        assert!(misses > 0, "a stale vector must show as misses");
        let fresh = DepSiteFacts::new(Arc::new(rebuilt), map.clone());
        for k in &keys {
            assert_eq!(fresh.get(k), map.get(k));
        }
    }

    /// ENG-92 (Fable r1): keys whose hashes collide. With every key hashing alike, the first
    /// key with an edge takes the hash and the rest are kept whole; each answers its own
    /// facts, and an absent key with the same hash answers nothing. The key check in `get`
    /// is what tells them apart (dropping it answers the first key's facts for the others).
    #[test]
    fn colliding_hashes_answer_each_key_its_own_facts() {
        let keys: Vec<ObligationId> = (1..=3).map(|l| call_site("p", l)).collect();
        let edges: Vec<ClassifiedEdge> = keys.iter().map(edge_for).collect();
        let mut map = SiteFactsByObligation::default();
        for (i, k) in keys.iter().enumerate() {
            map.insert(k.clone(), facts_named(&format!("f{i}")));
        }
        let dep = DepSiteFacts::new_with_hash(Arc::new(edges), map.clone(), |_| 7);
        assert_eq!(dep.index.by_hash.len(), 1);
        assert_eq!(dep.spilled(), 2);
        for k in &keys {
            assert_eq!(dep.get(k), map.get(k), "{k:?}");
        }
        assert_eq!(dep.get(&call_site("absent", 9)), None);
        let mut got: Vec<_> = dep.iter().map(|(k, f)| (k.into_owned(), f)).collect();
        let mut want: Vec<_> = map.iter().map(|(k, f)| (k.clone(), f)).collect();
        got.sort_by(|x, y| x.0.cmp(&y.0));
        want.sort_by(|x, y| x.0.cmp(&y.0));
        assert_eq!(got, want);
    }

    /// ENG-91: the hot record stays small; the rare facts are boxed.
    #[test]
    fn site_facts_hot_record_is_small() {
        assert!(
            std::mem::size_of::<SiteFacts>() <= 72,
            "SiteFacts is {} bytes",
            std::mem::size_of::<SiteFacts>()
        );
    }

    /// ENG-91: a site whose box holds only empty facts is the site without a box: equal,
    /// printed the same, and `compact` drops the box. A set rare fact is seen through
    /// `rare()`, makes the sites differ, and prints in its pre-split place.
    #[test]
    fn an_empty_rare_box_is_no_box_and_debug_keeps_the_old_shape() {
        let plain = SiteFacts::default();
        let mut boxed = SiteFacts::default();
        boxed.rare_mut();
        assert!(boxed.has_rare() && !plain.has_rare());
        assert_eq!(boxed, plain);
        assert_eq!(format!("{boxed:?}"), format!("{plain:?}"));
        boxed.compact();
        assert!(!boxed.has_rare());

        let mut set = SiteFacts::default();
        set.rare_mut().validate_field = Some("no.".into());
        // Only a rare fact differs: equality must look inside the box.
        assert_ne!(set, plain);
        set.request_page_may_cancel = true;
        assert_ne!(set, plain);
        assert_eq!(set.rare().validate_field.as_deref(), Some("no."));
        set.compact();
        assert!(set.has_rare(), "a set rare fact keeps its box");
        let shown = format!("{set:?}");
        let names = [
            "interface:",
            "interface_closed_over:",
            "interface_unmapped_enums:",
            "interface_holder:",
            "argument_codeunits:",
            "receiver:",
            "run_target:",
            "build_context:",
            "run_trigger_excluded:",
            "unqualified_record_op:",
            "open:",
            "table_event_raise:",
            "dataset_run:",
            "starts_object:",
            "validate_field: Some(\"no.\")",
            "request_page_may_cancel: true",
            "bare_scope_complete:",
            "start_method:",
            "field_ref_validate:",
            "call_result_record:",
            "page_save:",
            "record_op_field_named:",
            "record_op_field_every_build:",
            "inherited_protected:",
            "record_table_unresolved:",
        ];
        let at: Vec<usize> = names
            .iter()
            .map(|n| shown.find(n).unwrap_or_else(|| panic!("{n} in {shown}")))
            .collect();
        assert!(
            at.windows(2).all(|w| w[0] < w[1]),
            "old field order: {shown}"
        );
        assert!(shown.starts_with("SiteFacts {"), "{shown}");
    }

    /// W2-7 (T-W2-12): a dependency location prints its app's name; two loaded
    /// apps with one name are told apart by the first 8 of the guid; `%20`
    /// prints as a space; an unknown guid and a non-location are left alone.
    /// The apps are stated by assignment (no fixture loads two apps of one
    /// name).
    ///
    /// Discrimination (2026-11-04): dropping the duplicate-name suffix fails
    /// at the twin apps' line; restored, passes.
    #[test]
    fn readable_locations_name_the_app_and_tell_twins_apart() {
        let apps = vec![
            serde_json::json!({"appId": "437DBF0E-84FF-417A-965D-ED2BB9650972", "name": "Base Application"}),
            serde_json::json!({"appId": "aaaaaaaa-0000-0000-0000-000000000001", "name": "Twin"}),
            serde_json::json!({"appId": "bbbbbbbb-0000-0000-0000-000000000002", "name": "Twin"}),
        ];
        let text = "at dep:437dbf0e-84ff-417a-965d-ed2bb9650972:src/Sales/My%20File.al:12 in X\n\
                    (Insert at dep:aaaaaaaa-0000-0000-0000-000000000001:src/A.al:3); \
                    dep:bbbbbbbb-0000-0000-0000-000000000002:src/B.al:4\n\
                    dep:cccccccc-0000-0000-0000-000000000003:src/C.al:5 and dep:notaguid:x\n";
        assert_eq!(
            readable_locations(&apps, text.to_string()),
            "at dep:Base Application:src/Sales/My File.al:12 in X\n\
             (Insert at dep:Twin (aaaaaaaa):src/A.al:3); dep:Twin (bbbbbbbb):src/B.al:4\n\
             dep:cccccccc-0000-0000-0000-000000000003:src/C.al:5 and dep:notaguid:x\n"
        );
    }

    fn rid(name: &str) -> RoutineNodeId {
        RoutineNodeId {
            object: ObjectNodeId {
                app: AppRef(0),
                kind: ObjectKind::Codeunit,
                key: ObjKey::Id(1),
            },
            name_lc: name.into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        }
    }

    fn ambiguous_route(name: &str) -> Route {
        Route {
            target: RouteTarget::Routine(rid(name)),
            evidence: Evidence::Source,
            conditions: vec![Condition::AmbiguousDispatch],
            witness: Witness::SourceSpan {
                file: "f.al".into(),
                span: (0, 1),
            },
            receiver_tier: None,
        }
    }

    fn edge_with(shape: DispatchShape, completeness: SetCompleteness, routes: Vec<Route>) -> Edge {
        let caller = rid("c");
        Edge {
            from: caller.clone(),
            site: SiteId {
                caller,
                span: CanonicalSpan {
                    unit: "u".into(),
                    start: SourcePos { line: 1, col: 1 },
                    end: SourcePos { line: 1, col: 2 },
                },
                callee_fingerprint: 1,
            },
            kind: EdgeKind::Call,
            shape,
            completeness,
            routes,
        }
    }

    /// `completeness_for_shape(AmbiguousOverload) == Complete` (Task 3): the
    /// candidate set is a snapshot-enumerated CLOSED set, unlike
    /// Polymorphic's open-world `Partial { ReverseDependentImplementers }`.
    #[test]
    fn completeness_for_ambiguous_overload_shape_is_complete() {
        assert_eq!(
            completeness_for_shape(DispatchShape::AmbiguousOverload),
            SetCompleteness::Complete
        );
    }

    /// `count_into_histogram` is a DOCUMENTED duplicate of
    /// `Histogram::of_edges` (full.rs's own module doc calls this out) — Task
    /// 3 requires BOTH copies stay in lockstep. Pins the `ambiguous_resolved`
    /// arm here independently of `edge.rs`'s own `Histogram::of_edges` test.
    #[test]
    fn count_into_histogram_counts_ambiguous_resolved_like_of_edges() {
        let edges = vec![
            edge_with(
                DispatchShape::AmbiguousOverload,
                SetCompleteness::Complete,
                vec![ambiguous_route("overload_a"), ambiguous_route("overload_b")],
            ),
            edge_with(
                DispatchShape::Exact,
                SetCompleteness::Complete,
                vec![Route {
                    target: RouteTarget::Routine(rid("helper")),
                    evidence: Evidence::Source,
                    conditions: vec![],
                    witness: Witness::SourceSpan {
                        file: "f.al".into(),
                        span: (0, 1),
                    },
                    receiver_tier: None,
                }],
            ),
        ];

        // The `count_into_histogram`-driven path (what `resolve_full_program`
        // actually calls).
        let mut h = Histogram::default();
        for e in &edges {
            count_into_histogram(&mut h, e);
        }
        assert_eq!(h.ambiguous_resolved, 1);
        assert_eq!(h.resolved_source, 1);
        assert_eq!(h.unknown, 0);
        assert_eq!(h.total, 2);

        // The two copies must agree exactly (the "documented duplicate" contract).
        let h2 = Histogram::of_edges(&edges);
        assert_eq!(
            h, h2,
            "count_into_histogram must mirror Histogram::of_edges"
        );
    }

    // -----------------------------------------------------------------------
    // Task 3 (preprocessor foundations plan): the `recovered_files`
    // diagnostic, wired end to end through `resolve_full_program` — no
    // CDO_WS needed, a bare on-disk temp workspace suffices (mirrors
    // `snapshot::tests::write_minimal_app_json`'s pattern).
    // -----------------------------------------------------------------------

    fn write_minimal_workspace(dir: &std::path::Path) {
        let app_json = r#"{
    "id": "22222222-0000-0000-0000-000000000002",
    "name": "Task3 Recovered Probe",
    "publisher": "probe",
    "version": "1.0.0.0"
}"#;
        std::fs::write(dir.join("app.json"), app_json).expect("write app.json");
    }

    #[test]
    fn resolve_full_program_reports_recovered_file_with_its_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("Clean.al"),
            "codeunit 50000 T { procedure Foo() begin end; }",
        )
        .expect("write Clean.al");
        // An unbalanced #if forces tree-sitter error recovery.
        std::fs::write(
            dir.path().join("Broken.al"),
            "codeunit 50001 T { procedure Foo() begin\n#if NEVER_CLOSED\nBar();\nend; }",
        )
        .expect("write Broken.al");

        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        assert_eq!(
            report.recovered_files,
            vec!["Task3 Recovered Probe::Broken.al".to_string()],
            "only Broken.al must be reported, with its path — got {:?}",
            report.recovered_files
        );
    }

    /// S9.0c (found by the compiler oracle): a zero-argument call may drop its
    /// `()`, also inside an expression. A bare `M` or `X.M` read as a value is a
    /// call when it reaches a routine; a variable, a field or a shadowing local
    /// of the same name is not.
    #[test]
    fn parenless_call_in_an_expression_is_a_call_site() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "table 50001 R
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
}
             codeunit 50002 D
{
    procedure Flag(): Boolean
    begin
        exit(true);
    end;
}
             codeunit 50000 C
{
    procedure IsOn(): Boolean
    begin
        exit(true);
    end;

             procedure Caller()
    var
        Other: Codeunit D;
        T: Record R;
        B: Boolean;
    begin
             if IsOn then;
             if not Other.Flag then;
             B := IsOn;
             if T.Code = '' then;
             if B then;
             exit;
    end;

             procedure Shadowed()
    var
        IsOn: Boolean;
    begin
             if IsOn then;
    end;
}
",
        )
        .expect("write C.al");

        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let calls = |caller: &str| -> Vec<(u32, String)> {
            let mut v: Vec<(u32, String)> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == caller && ce.edge.kind == EdgeKind::Call)
                .flat_map(|ce| {
                    ce.edge.routes.iter().map(move |r| match &r.target {
                        RouteTarget::Routine(id) => {
                            (ce.edge.site.span.start.line, id.name_lc.to_string())
                        }
                        other => (ce.edge.site.span.start.line, format!("{other:?}")),
                    })
                })
                .collect();
            v.sort();
            v
        };
        // Lines are 0-based: `if IsOn then;` is line 27.
        assert_eq!(
            calls("caller"),
            vec![
                (27, "ison".to_string()),
                (28, "flag".to_string()),
                (29, "ison".to_string()),
            ],
            "IsOn / Other.Flag read as values are calls; the field T.Code and the variable B are not"
        );
        assert_eq!(
            calls("shadowed"),
            vec![],
            "a local named IsOn shadows the procedure"
        );
    }

    /// ENG-1046: a bare name where a record method names a field is that field (alc 18.0.41:
    /// AL0166 refuses anything else), never the procedure of the name beside it. Every other
    /// position is a value, so the procedure is called there.
    #[test]
    fn a_field_position_of_a_record_method_calls_no_procedure() {
        let field_positions = [
            "Validate(Code, 'A')",
            "SetRange(Code)",
            "SetRange(\"Code\", 'A')",
            "SetFilter(Code, 'A')",
            "GetFilter(Code)",
            "GetRangeMin(Code)",
            "GetRangeMax(Code)",
            "CopyFilter(Code, O.Loc)",
            "SetCurrentKey(Loc, Code)",
            "SetLoadFields(Loc, Code)",
            "AddLoadFields(Code)",
            "CalcFields(Loc, Code)",
            "SetAutoCalcFields(Code)",
            "TestField(Code)",
            "FieldError(Code)",
            "ModifyAll(Code, 'A', true)",
            "FieldNo(Code)",
            "FieldCaption(Code)",
            "FieldName(Code)",
            "FieldActive(Code)",
            "LoadFields(Loc, Code)",
            "AreFieldsLoaded(Code)",
            "SetAscending(Code, false)",
            "GetAscending(Code)",
            "Relation(Code)",
        ];
        let on = |receiver: &str| -> String {
            field_positions
                .iter()
                .map(|m| format!("{receiver}{m};\n"))
                .collect()
        };
        let code = "procedure Code(): Boolean begin exit(true); end;";
        let vars = "var X: Record Bin; A: array[2] of Record Bin; Own: Record Own; Gone: Record Gone; \
                    Bad: Record Bad; BadExt: Record BadExt; Two: Record Two; \
                    R: RecordRef; O: Record Bin;";
        let bodies = [
            // The field, or a member the compiler wants there: no call.
            ("fields", on("X."), 0),
            ("fields_of_element", on("A[1]."), 0),
            // A frame, and a page below, whose own table has no such field.
            ("in_with", "with Own do X.SetRange(Code);".into(), 0),
            ("call_result", "GetBin().SetRange(Code);".into(), 0),
            // A value: the procedure.
            (
                "second",
                "X.SetFilter(Code, Code); X.Validate(Code, Code);".into(),
                2,
            ),
            ("no_field_method", "X.Get(Code);".into(), 1),
            (
                "in_an_expression",
                "X.SetRange(Loc, Code = true);".into(),
                1,
            ),
            // A RecordRef takes numbers, and "Own" has procedures of its own with these names.
            (
                "recordref",
                "R.SetLoadFields(Code); this.GR.AddLoadFields(Code);".into(),
                2,
            ),
            (
                "table_procedure",
                "Own.SetFilter(Code); Own.SetRange(Code); Own.FieldNo(Code);".into(),
                3,
            ),
            // Public in one build, local in the other.
            (
                "table_procedure_by_build",
                "Own.SetLoadFields(Code); Own.FieldName(Code);".into(),
                2,
            ),
            // Two procedures of the table's scope may take the call, neither is chosen.
            ("overloads", "Two.GetFilter(Code);".into(), 1),
            ("receiver_not_known", "Missing.SetRange(Code);".into(), 1),
            // A table not loaded may have such a procedure too.
            (
                "table_not_loaded",
                "Gone.SetFilter(Code); Gone.FieldNo(Code);".into(),
                2,
            ),
            // So may one whose file, or whose extension's file, has errors, and one that an
            // extension of a table not known may extend.
            (
                "parse_error",
                "Bad.FieldNo(Code); BadExt.FieldNo(Code);".into(),
                2,
            ),
            ("unplaced_extension", "X.CalcSums(Code);".into(), 1),
        ];
        let procedures: String = bodies
            .iter()
            .map(|(name, body, _)| format!("procedure {name}() {vars} begin {body} end;\n"))
            .collect();
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            format!(
                "table 50000 Bin {{ fields {{ field(1; Loc; Code[20]) {{ }} field(2; Code; Code[20]) \
                 {{ trigger OnValidate() begin end; }} }} trigger OnModify() begin end; }}\n\
                 table 50001 Own {{ fields {{ field(1; Loc; Code[20]) {{ }} }} procedure SetFilter(B: Boolean) begin end; \
                 procedure SetRange(B: Boolean) begin end; procedure FieldNo(B: Boolean): Integer begin end; }}\n\
                 codeunit 50002 C {{ {code} procedure GetBin(): Record Bin begin end; {procedures} var GR: RecordRef; }}\n\
                 page 50005 Q {{ SourceTable = Own; {code}\n\
                 procedure page_other() var O: Record Bin; begin O.SetRange(Code); end; }}\n\
                 table 50010 Two {{ fields {{ field(1; Loc; Code[20]) {{ }} }} \
                 procedure GetFilter(B: Boolean): Text begin end; }}\n\
                 tableextension 50011 TwoE extends Two {{ procedure GetFilter(D: Date): Text begin end; }}\n\
                 table 50006 BadExt {{ fields {{ field(1; Code; Code[20]) {{ }} }} }}\n\
                 codeunit 50004 S {{ {code} procedure SetRange(B: Boolean) begin end;\n\
                 procedure own_set_range() begin SetRange(Code); end; }}\n",
            ),
        )
        .expect("write C.al");
        for (name, text) in [
            (
                "OwnE.al",
                "tableextension 50003 OwnE extends Own {\n#if A\n\
                 local procedure SetLoadFields(B: Boolean) begin end;\n\
                 local procedure FieldName(B: Boolean): Text begin end;\n#else\n\
                 procedure SetLoadFields(B: Boolean) begin end;\n\
                 procedure FieldName(B: Boolean): Text begin end;\n#endif\n}",
            ),
            (
                "Bad.al",
                "table 50007 Bad { fields { field(1; Code; Code[20]) { } } procedure (: begin end; }",
            ),
            (
                "BadExt.al",
                "tableextension 50008 E extends BadExt { procedure (: begin end; }",
            ),
            (
                "Unplaced.al",
                "#if A\ntableextension 50009 U extends Bin { procedure CalcSums(B: Boolean) begin end; }\n\
                 #else\ntableextension 50009 U extends Own { procedure CalcSums(B: Boolean) begin end; }\n#endif\n",
            ),
        ] {
            std::fs::write(dir.path().join(name), text).expect(name);
        }
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let to_code = |caller: &str| {
            report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == caller)
                .flat_map(|ce| ce.edge.routes.iter())
                .filter(|r| matches!(&r.target, RouteTarget::Routine(id) if id.name_lc == "code"))
                .count()
        };
        let want = bodies
            .iter()
            .map(|(n, _, calls)| (*n, *calls))
            .chain([("page_other", 0), ("own_set_range", 1)]);
        for (caller, calls) in want {
            assert_eq!(to_code(caller), calls, "{caller}");
        }
    }

    /// ENG-382: a workspace whose listed calls sit inside `with L do`, so each is undecided:
    /// the platform call or a procedure of `L`'s table. `Amb` calls its own two `Message`
    /// overloads with a `Variant` (two user routes: undecided too).
    /// ENG-639: the bare-name marks rely on a depth-2 `with L do with L do` staying Unsure (a
    /// single `with` on "J T", which lacks the name, binds the outer scope: `BareMessageDecided`,
    /// alc 18.0.41 probe p3); a card that decides nested withs must move them. The runs
    /// (`Codeunit.Run`, `Report.Run`) stay single: with-binding never touches ObjectRun.
    const ENG382_SRC: &str = r#"table 50800 "J T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50801 X
{
    trigger OnRun()
    begin
    end;
}
codeunit 50804 Other
{
    procedure Run(p: Integer)
    begin
    end;
}
codeunit 50802 Amb
{
    procedure Message(p: Integer)
    begin
    end;

    procedure Message(p: Text)
    begin
    end;

    procedure CallAmb(V: Variant)
    begin
        Message(V);
    end;
}
codeunit 50803 C
{
    procedure MemberRun()
    var
        L: Record "J T";
    begin
        with L do Codeunit.Run(Codeunit::X);
    end;

    procedure BareMessage()
    var
        L: Record "J T";
    begin
        with L do with L do Message('x');
    end;

    procedure BareMessageDecided()
    var
        L: Record "J T";
    begin
        with L do Message('x');
    end;

    procedure BareCommit()
    var
        L: Record "J T";
    begin
        with L do with L do Commit();
    end;

    procedure Parenless()
    var
        L: Record "J T";
    begin
        with L do with L do if GuiAllowed then BareMessage();
    end;

    procedure DynamicRun(Id: Integer)
    var
        L: Record "J T";
    begin
        with L do Codeunit.Run(Id);
    end;

    procedure Start()
    var
        L: Record "J T";
    begin
        with L do with L do TaskScheduler.CreateTask(Codeunit::X, 0);
    end;

    procedure ReportRun()
    var
        L: Record "J T";
    begin
        with L do Report.Run(Report::RX);
    end;

    procedure EmptyRun()
    var
        L: Record "J T";
    begin
        with L do Codeunit.Run(Codeunit::Y);
    end;
}
codeunit 50806 Y
{
}
report 50805 RX
{
    dataset
    {
        dataitem(D; "J T") { }
    }
}
"#;

    fn eng382_workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(dir.path().join("J.al"), ENG382_SRC).expect("write J.al");
        dir
    }

    /// ENG-382 (design §3.1): every undecided input (a keyword run, a bare listed call, a bare
    /// `Commit`, a parens-less `GuiAllowed`, a run of a run-time id, a background start, an
    /// ambiguous pair of user overloads) is ONE call edge: shape `Exact`, a single
    /// `Unresolved(BindingUndecided)` route, no `Builtin` and no run route, counted `unknown`
    /// in the histogram. Its site facts hold no platform reading; the platform reading and the
    /// user routes are candidates; its open bounds are the NAME and, for a run or start, the
    /// run of that object KIND. No commit flag, no background edge; the parens-less read is
    /// kept as a call.
    #[test]
    fn an_undecided_site_is_one_unresolved_call_with_candidates() {
        let dir = eng382_workspace();
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let edge_of = |caller: &str, callee_text: &str| -> &ClassifiedEdge {
            let fp = callee_fp(callee_text);
            let found: Vec<&ClassifiedEdge> = report
                .edges
                .iter()
                .filter(|ce| {
                    ce.obligation == ObligationKind::CallSite
                        && ce.edge.from.name_lc == caller
                        && ce.edge.site.callee_fingerprint == fp
                })
                .collect();
            assert_eq!(found.len(), 1, "{caller} -> {callee_text}: one call edge");
            found[0]
        };
        let name = |n: &str, arity: usize| OpenBound::Name {
            name_lc: n.into(),
            arity,
        };
        let run_cu = OpenBound::Run {
            kind: Some(ObjectKind::Codeunit),
        };
        type Pred = Box<dyn Fn(&CandidateTarget) -> bool>;
        let is_builtin = |id: &str| -> Pred {
            let id = id.to_string();
            Box::new(
                move |t: &CandidateTarget| matches!(t, CandidateTarget::Route(RouteTarget::Builtin(b)) if b.0 == id),
            )
        };
        let is_routine = |n: &str| -> Pred {
            let n = n.to_string();
            Box::new(
                move |t: &CandidateTarget| matches!(t, CandidateTarget::Route(RouteTarget::Routine(r)) if r.name_lc == n.as_str()),
            )
        };
        type Case<'a> = (
            &'a str,
            &'a str,
            Vec<OpenBound>,
            Vec<(CandidateLabel, Pred)>,
        );
        let cases: Vec<Case> = vec![
            (
                "memberrun",
                "Codeunit.Run",
                vec![name("run", 1), run_cu.clone()],
                vec![(CandidateLabel::PlatformBinding, is_routine("onrun"))],
            ),
            (
                "baremessage",
                "Message",
                vec![name("message", 1)],
                vec![(CandidateLabel::PlatformBinding, is_builtin("message"))],
            ),
            (
                "barecommit",
                "Commit",
                vec![name("commit", 0)],
                vec![(CandidateLabel::PlatformBinding, is_builtin("commit"))],
            ),
            (
                "parenless",
                "GuiAllowed",
                vec![name("guiallowed", 0)],
                vec![],
            ),
            (
                "dynamicrun",
                "Codeunit.Run",
                vec![name("run", 1), run_cu.clone()],
                vec![],
            ),
            (
                "start",
                "TaskScheduler.CreateTask",
                vec![name("createtask", 2), run_cu.clone()],
                vec![
                    (
                        CandidateLabel::PlatformBinding,
                        is_builtin("TaskScheduler::createtask"),
                    ),
                    (CandidateLabel::PlatformBinding, is_routine("onrun")),
                ],
            ),
            (
                "callamb",
                "Message",
                vec![name("message", 1)],
                vec![(CandidateLabel::UserRoute, is_routine("message"))],
            ),
            (
                "emptyrun",
                "Codeunit.Run",
                vec![name("run", 1), run_cu.clone()],
                vec![],
            ),
            (
                "reportrun",
                "Report.Run",
                vec![
                    name("run", 1),
                    OpenBound::Run {
                        kind: Some(ObjectKind::Report),
                    },
                ],
                vec![],
            ),
        ];
        for (caller, callee, open, want) in &cases {
            let ce = edge_of(caller, callee);
            let e = &ce.edge;
            assert_eq!(e.kind, EdgeKind::Call, "{caller}: a call");
            assert_eq!(e.shape, DispatchShape::Exact, "{caller}: shape");
            assert_eq!(
                e.routes,
                vec![unknown_route(UnknownReason::BindingUndecided)],
                "{caller}: one unresolved route"
            );
            assert_eq!(
                Histogram::of_edges([e]).unknown,
                1,
                "{caller}: counted unknown"
            );
            assert_ne!(
                ce.site.as_ref().map(|s| s.commit),
                Some(true),
                "{caller}: no commit"
            );
            let facts = report
                .site_facts
                .get(&ce.obligation_id())
                .unwrap_or_else(|| panic!("{caller}: site facts"));
            // Review L: each platform field against its stated empty value (the decided twin
            // below shows the inputs fill them).
            assert_eq!(
                facts.starts_object,
                crate::program::resolve::dataset::ObjectStart::No,
                "{caller}: starts no object"
            );
            assert!(!facts.request_page_may_cancel, "{caller}: request page");
            let rare = facts.rare();
            assert_eq!(rare.run_target, None, "{caller}: run target");
            assert!(
                rare.run_trigger_excluded.is_empty(),
                "{caller}: run triggers"
            );
            assert_eq!(rare.dataset_run, None, "{caller}: dataset run");
            assert_eq!(rare.validate_field, None, "{caller}: validate");
            assert_eq!(
                rare.field_ref_validate, None,
                "{caller}: field-ref validate"
            );
            assert_eq!(rare.start_method, None, "{caller}: start");
            // ENG-1222: an own procedure of that name stands beside them.
            let (own, rest): (Vec<_>, Vec<_>) =
                (facts.rare().open.iter().cloned()).partition(|b| matches!(b, OpenBound::Own(_)));
            assert_eq!(&rest, open, "{caller}: open bounds");
            let want_own = if *caller == "callamb" { 2 } else { 0 };
            assert_eq!(own.len(), want_own, "{caller}: own procedures {own:?}");
            for (label, pred) in want {
                assert!(
                    facts
                        .rare()
                        .candidates
                        .iter()
                        .any(|c| c.label == *label && pred(&c.target)),
                    "{caller}: a {} candidate in {:?}",
                    label.as_str(),
                    facts.rare().candidates
                );
            }
            assert!(
                !report
                    .edges
                    .iter()
                    .any(|x| x.obligation == ObligationKind::Background
                        && x.edge.from.name_lc == *caller),
                "{caller}: no background start"
            );
        }
        // The two user overloads are both candidates.
        let amb = report
            .site_facts
            .get(&edge_of("callamb", "Message").obligation_id())
            .expect("facts");
        assert_eq!(
            amb.rare()
                .candidates
                .iter()
                .filter(|c| c.label == CandidateLabel::UserRoute)
                .count(),
            2,
            "{:?}",
            amb.rare().candidates
        );
        // The parens-less read is kept as a call.
        let parenless: usize = report
            .parenless_calls
            .values()
            .map(|b| b.parenless.len())
            .sum();
        assert_eq!(parenless, 1, "the parens-less GuiAllowed is a call");
        // ENG-639: a single `with` on a table without `Message` is decided: the platform's
        // (alc 18.0.41 probe p3 compiles it; "J T" declares no Message).
        let decided_msg = &edge_of("baremessagedecided", "Message").edge;
        assert!(
            !decided_msg.routes.is_empty()
                && decided_msg
                    .routes
                    .iter()
                    .all(|r| matches!(&r.target, RouteTarget::Builtin(b) if b.0 == "message")),
            "the single-with Message is the platform's: {:?}",
            decided_msg.routes
        );

        // Review L, the precondition: decided (no `with`), the same calls fill the fields the
        // undecided form must leave empty.
        let twin = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(twin.path());
        std::fs::write(
            twin.path().join("J.al"),
            ENG382_SRC.replace("with L do ", ""),
        )
        .expect("write J.al");
        let decided = resolve_full_program(twin.path()).expect("resolve_full_program");
        let facts_of = |caller: &str, callee_text: &str| -> &SiteFacts {
            let fp = callee_fp(callee_text);
            let ce = decided
                .edges
                .iter()
                .find(|ce| {
                    ce.obligation == ObligationKind::CallSite
                        && ce.edge.from.name_lc == caller
                        && ce.edge.site.callee_fingerprint == fp
                })
                .unwrap_or_else(|| panic!("decided {caller}: an edge"));
            decided
                .site_facts
                .get(&ce.obligation_id())
                .unwrap_or_else(|| panic!("decided {caller}: site facts"))
        };
        // A run target is kept only for an object with no entry trigger (`Y`).
        let run = facts_of("emptyrun", "Codeunit.Run");
        assert!(
            run.rare().run_target.is_some(),
            "decided run: a run target: {run:?}"
        );
        let rep = facts_of("reportrun", "Report.Run");
        assert!(
            rep.rare().dataset_run.is_some()
                && rep.rare().start_method.is_some()
                && rep.starts_object != crate::program::resolve::dataset::ObjectStart::No,
            "decided report run: a dataset run, a start method, an object start: {rep:?}"
        );
    }

    /// ENG-382 (design §3.1, sol r6 P3): the sited graph of `with L do Codeunit.Run(Codeunit::X)`
    /// has no edge from the caller to X (its object or its `OnRun`): the run is only a
    /// candidate. The caller reaches X only through the open `h:run:codeunit` hub, beside the
    /// open `h:name:run/1` hub (kept by pruning because `Other.Run(p)` is a workspace
    /// procedure of that name and arity; an empty name hub is pruned).
    #[test]
    fn an_undecided_run_reaches_its_object_only_through_the_run_hub() {
        let dir = eng382_workspace();
        let inputs = crate::program::inputs::WorkspaceInputs::read(
            dir.path(),
            &crate::engine::resident::session::REVISION_READ,
        );
        let p = crate::program::resolved::ResolvedProgram::build(
            &inputs,
            crate::program::resolved::ProgramScope::CrossApp,
        )
        .expect("the fixture builds");
        let export = crate::program::impact_graph::export_from_program(&p).expect("exported");
        let node = |id: &str| export.nodes.iter().find(|n| n.id == id);
        let caller = export
            .nodes
            .iter()
            .find(|n| n.member_name.as_deref() == Some("MemberRun"))
            .expect("the caller's node");
        let out: Vec<(String, &str)> = export
            .edges
            .iter()
            .filter(|e| e.caller == caller.id)
            .map(|e| (e.callee.clone(), e.confidence))
            .collect();
        assert!(
            !out.iter().any(|(callee, _)| {
                node(callee).is_some_and(|n| n.object_name.as_deref() == Some("X"))
            }),
            "no edge to X: {out:?}"
        );
        for hub in ["h:run:codeunit", "h:name:run/1"] {
            assert!(
                out.iter()
                    .any(|(c, conf)| c == hub && conf.eq_ignore_ascii_case("open")),
                "an open edge to {hub}: {out:?}"
            );
        }
    }

    /// ENG-382 step 3 (design §3.1's list): each undecided input of the fixture reaches the
    /// model as ONE to-less `CallEdge`, `Unknown(BindingUndecided)` (none `Builtin`, none to
    /// X's `OnRun`, none `Ambiguous`, none `Dynamic`); the combined graph gives it the
    /// `binding-undecided` uncertainty keyed by its site (never `unresolved-call`, so no
    /// routine's coverage reasons hold `unresolved-call`); the snapshot ledger lists the site
    /// as an unresolved item.
    #[test]
    fn an_undecided_site_is_unknown_code_in_the_model() {
        use crate::engine::l4::combined_graph::BINDING_UNDECIDED;
        use crate::program::model::{
            calls::UnknownReason as M, taxonomy::DispatchKind, taxonomy::Resolution,
        };
        let dir = eng382_workspace();
        let inputs = crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default());
        let m = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
            &inputs,
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("the fixture builds");
        let graph = crate::engine::l4::combined_graph::build_combined_graph(
            &m.workspace,
            &m.calls,
            &m.events.graph,
        );
        let snap = crate::engine::l5::snapshot::compose_snapshot(&m);
        for caller in [
            "MemberRun",
            "BareMessage",
            "BareCommit",
            "Parenless",
            "DynamicRun",
            "Start",
            "CallAmb",
        ] {
            let r = m
                .workspace
                .routines
                .iter()
                .find(|r| r.name == caller)
                .unwrap_or_else(|| panic!("{caller}: a routine"));
            let undecided: Vec<_> = m
                .calls
                .kept_edges()
                .iter()
                .filter(|e| {
                    e.from == r.id && e.resolution == Resolution::Unknown(M::BindingUndecided)
                })
                .collect();
            assert_eq!(undecided.len(), 1, "{caller}: one undecided edge");
            let e = undecided[0];
            assert_eq!(e.one(), None, "{caller}: to-less");
            assert_ne!(
                e.dispatch_kind,
                DispatchKind::Dynamic,
                "{caller}: not dynamic"
            );
            let site: Vec<_> = m
                .calls
                .kept_edges()
                .iter()
                .filter(|x| x.callsite_id == e.callsite_id)
                .collect();
            assert_eq!(
                site.len(),
                1,
                "{caller}: the site has no other edge: {site:?}"
            );
            let kinds: Vec<&str> = graph
                .primary
                .uncertainty_edges
                .iter()
                .filter(|u| u.uncertainty.callsite_id.as_deref() == Some(e.callsite_id.as_str()))
                .map(|u| u.uncertainty.kind.as_str())
                .collect();
            assert_eq!(kinds, vec![BINDING_UNDECIDED], "{caller}: its uncertainty");
            let row = snap
                .callsite_resolutions
                .iter()
                .find(|row| row.callsite_id == e.callsite_id)
                .unwrap_or_else(|| panic!("{caller}: a ledger row"));
            assert!(
                crate::engine::l5::unresolved_cone::is_listed(row),
                "{caller}: an unresolved item: {}",
                row.status
            );
            assert_eq!(row.open_world, None, "{caller}: no world waives it");
            let cov = snap
                .coverage
                .iter()
                .find(|c| c.subject == r.stable_routine_id)
                .unwrap_or_else(|| panic!("{caller}: a coverage record"));
            let reasons: Vec<&str> = cov.reasons.iter().map(|s| &**s).collect();
            // ENG-595: `Parenless` also calls `BareMessage()` inside `with L do`. A `with`'s
            // variable takes a bare name before the codeunit does (alc 18.0.41), and the call site
            // does not carry L, so that call is undecided too: an unresolved call of its own.
            let other_unresolved = caller == "Parenless";
            assert!(
                reasons.contains(&BINDING_UNDECIDED)
                    && reasons.contains(&"unresolved-call") == other_unresolved,
                "{caller}: coverage reasons {reasons:?}"
            );
        }
    }

    /// An object GLOBAL shadows a same-named procedure too: on a page whose source table
    /// declares `IsOn()`, a bare parens-less `IsOn` is the page's `IsOn: Boolean` global,
    /// never a call to the table's procedure (ENG-84 pins the object-level shadow set, now
    /// built once per object; the page with no such global still calls it).
    #[test]
    fn object_global_shadows_a_parenless_call() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("P.al"),
            "table 50001 R
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
    procedure IsOn(): Boolean
    begin
        exit(true);
    end;
}
page 50002 Shadowing
{
    SourceTable = R;
    var
        IsOn: Boolean;
    procedure Caller()
    begin
        if IsOn then;
    end;
}
page 50003 Plain
{
    SourceTable = R;
    procedure Other()
    begin
        if IsOn then;
    end;
}
",
        )
        .expect("write P.al");

        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let calls = |caller: &str| -> Vec<String> {
            let mut v: Vec<String> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == caller && ce.edge.kind == EdgeKind::Call)
                .flat_map(|ce| ce.edge.routes.iter().map(|r| format!("{:?}", r.target)))
                .collect();
            v.sort();
            v
        };
        assert_eq!(
            calls("other").len(),
            1,
            "without the global, the bare IsOn calls the table's procedure: {:?}",
            calls("other")
        );
        assert_eq!(
            calls("caller"),
            Vec::<String>::new(),
            "the page global IsOn shadows the table procedure"
        );
    }

    /// The other half of the object-level shadow set: a page extension sees its base page's
    /// `protected var IsOn` as its own, so a bare parens-less `IsOn` there is that variable,
    /// not the source table's `IsOn()` (Fable, ENG-84; the extension of a page without the
    /// variable still calls it).
    #[test]
    fn base_protected_var_shadows_a_parenless_call_in_an_extension() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("P.al"),
            "table 50001 R
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
    procedure IsOn(): Boolean
    begin
        exit(true);
    end;
}
page 50002 Base
{
    SourceTable = R;
    protected var
        IsOn: Boolean;
}
page 50003 Plain
{
    SourceTable = R;
}
pageextension 50010 BaseExt extends Base
{
    procedure Caller()
    begin
        if IsOn then;
    end;
}
pageextension 50011 PlainExt extends Plain
{
    procedure Other()
    begin
        if IsOn then;
    end;
}
",
        )
        .expect("write P.al");

        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let calls = |caller: &str| -> Vec<String> {
            let mut v: Vec<String> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == caller && ce.edge.kind == EdgeKind::Call)
                .flat_map(|ce| ce.edge.routes.iter().map(|r| format!("{:?}", r.target)))
                .collect();
            v.sort();
            v
        };
        assert_eq!(
            calls("other").len(),
            1,
            "without the protected var, the bare IsOn calls the table's procedure: {:?}",
            calls("other")
        );
        assert_eq!(
            calls("caller"),
            Vec::<String>::new(),
            "the base page's protected var IsOn shadows the table procedure"
        );
    }

    /// An event declared in a table or page extension is published on the base
    /// object: a subscriber names the base, and the extension's publisher gets
    /// the event-flow edge to it. Found on CDO: three Base Application
    /// subscribers of events in its own `tableextension "Error Message
    /// Extension"`, `pageextension "Error Messages Extension"` and `pageextension
    /// "Reten. Pol. Setup Lines Ext."` were orphaned.
    #[test]
    fn extension_event_reaches_subscriber_that_names_the_base() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("E.al"),
            "table 50000 \"Error Message\"
{
    fields
    {
        field(1; ID; Integer) { }
    }
}
page 50000 \"Error Messages\"
{
    SourceTable = \"Error Message\";
}
tableextension 50001 \"Error Message Ext\" extends \"Error Message\"
{
    procedure DrillDown()
    var
        IsHandled: Boolean;
    begin
        OnDrillDownSource(Rec, IsHandled);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnDrillDownSource(ErrorMessage: Record \"Error Message\"; var IsHandled: Boolean)
    begin
    end;
}
pageextension 50002 \"Error Messages Ext\" extends \"Error Messages\"
{
    [IntegrationEvent(false, false)]
    local procedure OnOpenRelatedRecord(var IsHandled: Boolean)
    begin
    end;
}
codeunit 50003 \"Check Dimensions\"
{
    [EventSubscriber(ObjectType::Table, Database::\"Error Message\", 'OnDrillDownSource', '', false, false)]
    local procedure OnErrorMessageDrillDown(ErrorMessage: Record \"Error Message\"; var IsHandled: Boolean)
    begin
    end;

    [EventSubscriber(ObjectType::Page, Page::\"Error Messages\", 'OnOpenRelatedRecord', '', false, false)]
    local procedure OnOpenRelatedRecord(var IsHandled: Boolean)
    begin
    end;
}
",
        )
        .expect("write E.al");

        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut flows: Vec<(String, String, String)> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.kind == EdgeKind::EventFlow)
            .flat_map(|ce| {
                ce.edge.routes.iter().filter_map(move |r| match &r.target {
                    RouteTarget::Routine(id) => Some((
                        format!("{:?}", ce.edge.from.object.kind),
                        ce.edge.from.name_lc.to_string(),
                        id.name_lc.to_string(),
                    )),
                    _ => None,
                })
            })
            .collect();
        flows.sort();
        assert_eq!(
            flows,
            vec![
                (
                    "PageExtension".to_string(),
                    "onopenrelatedrecord".to_string(),
                    "onopenrelatedrecord".to_string()
                ),
                (
                    "TableExtension".to_string(),
                    "ondrilldownsource".to_string(),
                    "onerrormessagedrilldown".to_string()
                ),
            ],
            "each extension event reaches the subscriber that names its base"
        );
    }

    /// S9.0c (found by the compiler oracle): a call inside a ternary, an `in` list
    /// or an `is`/`as` operand is a call site. The lowerer used to make those
    /// containers an opaque `Unknown`, so the calls had no edge.
    #[test]
    fn calls_inside_ternary_list_and_typeop_are_call_sites() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50000 C
{
             procedure F(): Boolean
    begin
    end;
             procedure A(): Integer
    begin
    end;
             procedure B(): Integer
    begin
    end;
             procedure G(): Codeunit C
    begin
    end;
             procedure Caller()
    var
        X: Integer;
        O: Codeunit C;
    begin
             X := F() ? A() : B();
             if X in [A(), B()] then;
             if G() is C then;
             O := G() as C;
    end;
}
",
        )
        .expect("write C.al");

        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut calls: Vec<(u32, String)> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "caller" && ce.edge.kind == EdgeKind::Call)
            .flat_map(|ce| {
                ce.edge.routes.iter().map(move |r| match &r.target {
                    RouteTarget::Routine(id) => {
                        (ce.edge.site.span.start.line, id.name_lc.to_string())
                    }
                    other => (ce.edge.site.span.start.line, format!("{other:?}")),
                })
            })
            .collect();
        calls.sort();
        let want: Vec<(u32, String)> = [
            (19, "a"),
            (19, "b"),
            (19, "f"),
            (20, "a"),
            (20, "b"),
            (21, "g"),
            (22, "g"),
        ]
        .into_iter()
        .map(|(l, n)| (l, n.to_string()))
        .collect();
        assert_eq!(calls, want);
    }

    /// S9.0e: a member call on a `DotNet` receiver is a .NET interop leaf, a
    /// catalog route `DotNet::<alias>::<member>`, not an unknown (`catalogMiss`,
    /// common in CDO's dependency bodies).
    #[test]
    fn dotnet_member_call_is_a_catalog_leaf() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50000 C
{
    procedure P()
    var
        Enc: DotNet \"Encoding\";
        B: DotNet Array;
    begin
        B := Enc.GetBytes('a');
    end;
}
",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let routes: Vec<(String, EvidenceKind)> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .flat_map(|ce| ce.edge.routes.iter())
            .map(|r| (format!("{:?}", r.target), r.evidence.kind()))
            .collect();
        assert_eq!(
            routes,
            vec![(
                "Builtin(BuiltinId(\"DotNet::encoding::getbytes\"))".to_string(),
                EvidenceKind::Catalog
            )]
        );
    }

    /// S9.0e: inside a report dataitem trigger, a bare call falls back to the
    /// dataitem table's procedures (`if not IsInventoriableItem() then` in Base
    /// Application's Get Demand To Reserve; reportRecExcluded before). A report
    /// procedure has no implicit Rec, so the same call there stays unresolved.
    #[test]
    fn report_dataitem_trigger_bare_call_reaches_the_dataitem_table() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "table 50001 T\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n\n\
             procedure IsSpecial(): Boolean\n    begin\n    end;\n}\n\
             report 50003 R\n{\n    dataset\n    {\n        dataitem(D; T)\n        {\n\
             trigger OnAfterGetRecord()\n            begin\n                if IsSpecial() then;\n            end;\n        }\n    }\n\n\
             procedure Helper()\n    begin\n        if IsSpecial() then;\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let routes = |caller: &str| -> Vec<String> {
            report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == caller)
                .flat_map(|ce| ce.edge.routes.iter())
                .map(|r| match &r.target {
                    RouteTarget::Routine(id) => id.name_lc.to_string(),
                    _ => format!("{:?}", r.evidence),
                })
                .collect()
        };
        assert_eq!(routes("onaftergetrecord"), vec!["isspecial"]);
        assert_eq!(routes("helper"), vec!["Unknown(ReportRecExcluded)"]);
    }

    /// S9.0e: inside a report dataitem trigger, a bare field receiver is the
    /// dataitem record's field (`"Item Ledger Entry Type".AsInteger()` in Base
    /// Application's Item Register - Value). A report procedure of the same name
    /// shadows it (parens-optional call), so that case declines.
    #[test]
    fn report_dataitem_bare_field_receiver_types_by_the_dataitem_table() {
        let src = |shadow: &str| {
            format!(
                "enum 50002 S
{{
    value(0; A) {{ }}
}}
                 table 50001 T
{{
    fields
    {{
        field(1; \"My Status\"; Enum S) {{ }}
    }}
}}
                 report 50003 R
{{
    dataset
    {{
        dataitem(D; T)
        {{
                 trigger OnAfterGetRecord()
            var
                I: Integer;
            begin
                 I := \"My Status\".AsInteger();
            end;
        }}
    }}
{shadow}}}
"
            )
        };
        let routes = |text: String| -> Vec<EvidenceKind> {
            let dir = tempfile::tempdir().expect("tempdir");
            write_minimal_workspace(dir.path());
            std::fs::write(dir.path().join("C.al"), text).expect("write C.al");
            let report = resolve_full_program(dir.path()).expect("resolve_full_program");
            report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == "onaftergetrecord")
                .flat_map(|ce| ce.edge.routes.iter().map(|r| r.evidence.kind()))
                .collect()
        };
        assert_eq!(routes(src("")), vec![EvidenceKind::Catalog]);
        assert_eq!(
            routes(src("    procedure \"My Status\"(): Integer
    begin
    end;
")),
            vec![EvidenceKind::Unknown],
            "a same-named report procedure shadows the field"
        );
    }

    /// S9.0e: an XmlPort `tableelement(Name; Table)` name is a record variable
    /// across the XmlPort (untrackedReceiver before), and on it, as on a report
    /// dataitem name, `Modify(true)` is a record op that fires the table trigger.
    #[test]
    fn xmlport_table_element_and_report_dataitem_are_record_variables() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "table 50001 T
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
             trigger OnModify()
    begin
    end;
}
             xmlport 50002 X
{
    schema
    {
        textelement(Root)
        {
             tableelement(Elem; T)
            {
                trigger OnAfterGetRecord()
                begin
             Elem.Modify(true);
                    Elem.FieldCaption(Code);
                end;
            }
        }
    }
}
             report 50003 R
{
    dataset
    {
        dataitem(Di; T)
        {
             trigger OnPreDataItem()
            begin
                Di.Modify(true);
            end;
        }
    }
}
",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut got: Vec<(String, EdgeKind, String)> = report
            .edges
            .iter()
            .filter(|ce| {
                matches!(
                    ce.edge.from.name_lc.as_str(),
                    "onaftergetrecord" | "onpredataitem"
                )
            })
            .flat_map(|ce| {
                ce.edge.routes.iter().map(move |r| {
                    let to = match &r.target {
                        RouteTarget::Routine(id) => id.name_lc.to_string(),
                        _ => format!("{:?}", r.evidence.kind()),
                    };
                    (ce.edge.from.name_lc.to_string(), ce.edge.kind, to)
                })
            })
            .collect();
        got.sort_by(|a, b| (&a.0, &a.2).cmp(&(&b.0, &b.2)));
        assert!(
            got.iter().all(|(_, _, to)| to != "Unknown"),
            "no unknown route: {got:?}"
        );
        let triggers: Vec<&str> = got
            .iter()
            .filter(|(_, k, _)| *k == EdgeKind::ImplicitTrigger)
            .map(|(from, _, to)| {
                assert_eq!(to, "onmodify");
                from.as_str()
            })
            .collect();
        assert_eq!(
            triggers,
            vec!["onaftergetrecord", "onpredataitem"],
            "{got:?}"
        );
    }

    /// S9.0e: XmlPort calls (untrackedReceiver / memberNotFound before):
    /// `currXMLport.Skip()` is an XmlPort instance builtin; `XmlPort.Run`/`Export`
    /// with a static id and a variable's `Import()` run the XmlPort's own
    /// `OnPreXmlPort`.
    #[test]
    fn xmlport_calls_resolve() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "xmlport 50002 X
{
    schema
    {
        textelement(Root)
        {
             trigger OnBeforePassVariable()
            begin
                currXMLport.Skip();
            end;
        }
    }
             trigger OnPreXmlPort()
    begin
    end;
}
             codeunit 50000 C
{
    procedure P()
    var
        V: XmlPort X;
        OutS: OutStream;
    begin
             XmlPort.Run(XmlPort::X);
        Xmlport.Export(Xmlport::X, OutS);
        V.Import();
    end;
}
",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut got: Vec<(String, String)> = report
            .edges
            .iter()
            .filter(|ce| matches!(ce.edge.from.name_lc.as_str(), "p" | "onbeforepassvariable"))
            .flat_map(|ce| {
                ce.edge.routes.iter().map(move |r| {
                    let to = match &r.target {
                        RouteTarget::Routine(id) => id.name_lc.to_string(),
                        RouteTarget::Builtin(b) => b.0.clone(),
                        _ => format!("{:?}", r.evidence.kind()),
                    };
                    (ce.edge.from.name_lc.to_string(), to)
                })
            })
            .collect();
        got.sort();
        // Each run reaches the XMLport's whole run: its `OnPreXmlPort` and the
        // element trigger `OnBeforePassVariable` (`resolver::run_triggers`).
        let want: Vec<(String, String)> = [
            ("onbeforepassvariable", "XmlPortInstance::skip"),
            ("p", "onbeforepassvariable"),
            ("p", "onbeforepassvariable"),
            ("p", "onbeforepassvariable"),
            ("p", "onprexmlport"),
            ("p", "onprexmlport"),
            ("p", "onprexmlport"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert_eq!(got, want);
    }

    /// S9.0e: `X[i].M()` on a declared `array[..] of T` types the receiver as `T`
    /// (untrackedReceiver before; seen in CDO's dependency bodies).
    #[test]
    fn array_element_receiver_types_by_the_element_type() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50002 D
{
    procedure Flag()
    begin
    end;
}
             codeunit 50000 C
{
    var
        G: array[2, 3] of Codeunit D;
             procedure P()
    var
        M: array[2] of Codeunit D;
        T: array[2] of Text[30];
    begin
             M[1].Flag();
        G[1, 2].Flag();
        T[1].ToUpper();
    end;
}
",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut got: Vec<String> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .flat_map(|ce| ce.edge.routes.iter())
            .map(|r| match &r.target {
                RouteTarget::Routine(id) => id.name_lc.to_string(),
                RouteTarget::Builtin(b) => b.0.clone(),
                _ => format!("{:?}", r.evidence.kind()),
            })
            .collect();
        got.sort();
        assert_eq!(got, vec!["Text::toupper", "flag", "flag"]);
    }

    /// ENG-492: a bare platform Record method in a table, a table extension, a page or page
    /// extension over a source table in the closure, or a report data item trigger binds
    /// to the implicit Rec (`Record::<name>`), the id `Rec.<name>` gets; the global catalog
    /// gave a kindless id the Record readers never see. A table procedure of the name still
    /// takes the call; a codeunit and a page with no `SourceTable` have no implicit Rec.
    /// Master's kindless id stays where the bind is not certain (sol r1): arguments the platform
    /// method cannot take (`F`: `GetFilters()` takes none, so `GetFilters(42)` is no platform
    /// call). The collision control (`G`, sol r1 P3): over a table declaring
    /// `GetFilters(N: Integer)`, bare `GetFilters(42)` finds the table procedure first and
    /// reads `BuiltinPrecedenceCollision` (`Unknown`), as on master; a bind before the table
    /// search would read `Record::getfilters`. `GetFilters()` there binds the platform method.
    /// A source table out of the closure (`O`: its procedures were not searched) leaves the
    /// call undecided (ENG-595 reviews r1 6b). In a report extension's `modify(<DataItem>)`
    /// trigger `Modify()` is a record operation on the base dataitem's record (ENG-655), so it
    /// is no call edge.
    #[test]
    fn a_bare_record_method_binds_to_the_implicit_rec() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "table 50001 T
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
    procedure P()
    begin
        ReadIsolation(IsolationLevel::ReadCommitted);
        Rec.ReadIsolation(IsolationLevel::ReadCommitted);
        Consistent(true);
        Rec.Consistent(true);
        Mine();
    end;

    procedure Mine()
    begin
    end;
}
tableextension 50003 TX extends T
{
    procedure X()
    begin
        ReadIsolation();
    end;
}
page 50002 Pg
{
    SourceTable = T;
    trigger OnOpenPage()
    begin
        ReadIsolation(IsolationLevel::ReadCommitted);
    end;
}
codeunit 50004 Cu
{
    procedure C()
    begin
        ReadIsolation();
    end;
}
pageextension 50005 PX extends Pg
{
    procedure Y()
    begin
        Consistent(true);
    end;
}
page 50006 Out
{
    SourceTable = \"Not In Closure\";
    procedure O()
    begin
        Consistent(true);
    end;
}
page 50007 NoSrc
{
    procedure N()
    begin
        ReadIsolation();
    end;
}
report 50008 R
{
    dataset
    {
        dataitem(D; T)
        {
            trigger OnAfterGetRecord()
            begin
                Consistent(true);
            end;
        }
    }
}
reportextension 50009 RX extends R
{
    dataset
    {
        modify(D)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Consistent(true);
                Modify();
            end;
        }
    }
}
table 50010 GF
{
    fields
    {
        field(1; Id; Integer) { }
    }
    procedure GetFilters(N: Integer): Text
    begin
    end;
}
page 50011 OverGF
{
    SourceTable = GF;
    procedure G()
    begin
        GetFilters(42);
        GetFilters();
    end;
}
page 50012 Fit
{
    SourceTable = T;
    procedure F()
    begin
        GetFilters(42);
    end;
}
",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut got: Vec<(String, u32, String)> = report
            .edges
            .iter()
            .flat_map(|ce| {
                ce.edge.routes.iter().map(move |r| {
                    let to = match &r.target {
                        RouteTarget::Routine(id) => id.name_lc.to_string(),
                        RouteTarget::Builtin(b) => b.0.clone(),
                        _ => format!("{:?}", r.evidence.kind()),
                    };
                    (
                        ce.edge.from.name_lc.to_string(),
                        ce.edge.site.span.start.line,
                        to,
                    )
                })
            })
            .collect();
        got.sort();
        let got: Vec<(&str, &str)> = got
            .iter()
            .map(|(f, _, t)| (f.as_str(), t.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("c", "readisolation"),
                ("f", "getfilters"),
                ("g", "Unknown"),
                ("g", "Record::getfilters"),
                ("n", "readisolation"),
                // ENG-595 (reviews r1 6b, option A): a source table out of the closure may
                // declare `Consistent`, so the call is undecided, no longer the kindless catalog
                // id. Twin: `cli_eng595_places` 50612 `CallsLen`.
                ("o", "Unknown"),
                ("onafteraftergetrecord", "Record::consistent"),
                ("onaftergetrecord", "Record::consistent"),
                ("onopenpage", "Record::readisolation"),
                ("p", "Record::readisolation"),
                ("p", "Record::readisolation"),
                ("p", "Record::consistent"),
                ("p", "Record::consistent"),
                ("p", "mine"),
                ("x", "Record::readisolation"),
                ("y", "Record::consistent"),
            ],
        );
    }

    /// ENG-492 (sol r1 P2): an app whose declared dependency is not loaded may get a table
    /// extension from it with a procedure of the name, so a bare Record method there keeps
    /// master's kindless id (`build::wire_dependency_topology` marks the app). The control
    /// is the same source with the dependency left out of app.json.
    #[test]
    fn a_bare_record_method_keeps_the_catalog_id_when_a_dependency_is_not_loaded() {
        let route = |app_json: &str| -> Vec<String> {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::write(dir.path().join("app.json"), app_json).expect("write app.json");
            std::fs::write(
                dir.path().join("C.al"),
                "table 50001 T
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
}
page 50002 Pg
{
    SourceTable = T;
    trigger OnOpenPage()
    begin
        ReadIsolation();
    end;
}
",
            )
            .expect("write C.al");
            let report = resolve_full_program(dir.path()).expect("resolve_full_program");
            report
                .edges
                .iter()
                .flat_map(|ce| ce.edge.routes.iter())
                .map(|r| match &r.target {
                    RouteTarget::Builtin(b) => b.0.clone(),
                    other => format!("{other:?}"),
                })
                .collect()
        };
        let base = r#""id": "22222222-0000-0000-0000-000000000002", "name": "E492 Open", "publisher": "probe", "version": "1.0.0.0""#;
        assert_eq!(
            route(&format!("{{{base}}}")),
            vec!["Record::readisolation"],
            "control: every dependency loaded"
        );
        assert_eq!(
            route(&format!(
                r#"{{{base}, "dependencies": [{{"id": "49200000-0000-4000-8000-000000000001", "name": "E492 Missing", "publisher": "probe", "version": "1.0.0.0"}}]}}"#
            )),
            vec!["readisolation"],
            "a declared dependency the snapshot does not hold"
        );
    }

    /// ENG-492 sol r2: a loaded dependency below the declared MinVersion keeps its edge but
    /// leaves the closure incomplete (the required version may extend the table), so bare
    /// `ReadIsolation()` keeps the kindless id. Versions compare as four numbers. Production
    /// wiring: a source dependency (`al-sem.dependencies.json`) and the workspace's app.json.
    #[test]
    fn a_bare_record_method_keeps_the_catalog_id_below_a_dependency_min_version() {
        let route = |have: &str, min: &str| -> Vec<String> {
            let dir = tempfile::tempdir().expect("tempdir");
            let root = dir.path();
            let write = |rel: &str, text: &str| {
                let p = root.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            };
            let dep = "49200000-0000-4000-8000-0000000000d2";
            write(
                "d/app.json",
                &format!(r#"{{"id":"{dep}","name":"D","publisher":"P","version":"{have}"}}"#),
            );
            write(
                "d/src/X.Codeunit.al",
                "codeunit 50100 \"X\"\n{\n    procedure P()\n    begin\n    end;\n}\n",
            );
            write(
                "ws/app.json",
                &format!(
                    r#"{{"id":"49200000-0000-4000-8000-0000000000a2","name":"Ws","publisher":"P","version":"1.0.0.0","dependencies":[{{"id":"{dep}","name":"D","publisher":"P","version":"{min}"}}]}}"#
                ),
            );
            write("ws/al-sem.dependencies.json", r#"{"sources":["../d"]}"#);
            write(
                "ws/C.al",
                "table 50001 T
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
}
page 50002 Pg
{
    SourceTable = T;
    trigger OnOpenPage()
    begin
        ReadIsolation();
    end;
}
",
            );
            let report = resolve_full_program(&root.join("ws")).expect("resolve_full_program");
            report
                .edges
                .iter()
                .flat_map(|ce| ce.edge.routes.iter())
                .map(|r| match &r.target {
                    RouteTarget::Builtin(b) => b.0.clone(),
                    other => format!("{other:?}"),
                })
                .collect()
        };
        let bound = vec!["Record::readisolation".to_string()];
        let kindless = vec!["readisolation".to_string()];
        assert_eq!(route("1.0.0.0", "2.0.0.0"), kindless, "below MinVersion");
        assert_eq!(route("2.0.0.0", "2.0.0.0"), bound, "equal");
        assert_eq!(route("3.0.0.0", "2.0.0.0"), bound, "higher");
        assert_eq!(route("9.0.0.0", "10.0.0.0"), kindless, "9.0 below 10.0");
        assert_eq!(route("10.0.0.0", "9.0.0.0"), bound, "10.0 above 9.0");
        assert_eq!(route("1.0.0.0", ""), bound, "empty MinVersion");
        assert_eq!(route("1.0.0.0", "0.0.0.0"), bound, "0.0.0.0 MinVersion");
    }

    /// S9.0e: an extension reads its base object's `protected var` globals
    /// (untrackedReceiver before; e.g. Base Application's
    /// `AsmRequisitionLine.TableExt.al` on `Requisition Line`'s `Item`). A plain
    /// `var` of the base stays invisible.
    #[test]
    fn extension_reads_the_base_objects_protected_vars() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50002 Mgt
{
    procedure Calc()
    begin
    end;
}
             table 50001 T
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
             var
        Hidden: Codeunit Mgt;

    protected var
        Other: Record T;
        M: Codeunit Mgt;
}
             tableextension 50003 TX extends T
{
    procedure P()
    begin
             Other.Get('x');
        M.Calc();
        Hidden.Calc();
    end;
}
",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut got: Vec<(u32, String)> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .flat_map(|ce| {
                ce.edge.routes.iter().map(move |r| {
                    let to = match &r.target {
                        RouteTarget::Routine(id) => id.name_lc.to_string(),
                        RouteTarget::Builtin(b) => b.0.clone(),
                        _ => format!("{:?}", r.evidence.kind()),
                    };
                    (ce.edge.site.span.start.line, to)
                })
            })
            .collect();
        got.sort();
        let to: Vec<&str> = got.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(to, vec!["Record::get", "calc", "Unknown"], "{got:?}");
    }

    /// S9.0e: a nested bare name in a receiver chain reaches the implicit-`Rec`
    /// field step: in a table, `"Account Type"::Customer.AsInteger()` types
    /// `"Account Type"` as the enum field (no Enum object has that name), so the
    /// literal is an enum value (compoundReceiver before).
    #[test]
    fn enum_field_literal_receiver_types_through_the_implicit_rec() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "enum 50001 \"Gen. Account Kind\"\n{\n    value(0; Customer) { }\n}\n\
             table 50002 T\n{\n    fields\n    {\n        field(1; \"Account Type\"; Enum \"Gen. Account Kind\") { }\n    }\n\n\
             procedure P(): Integer\n    begin\n        exit(\"Account Type\"::Customer.AsInteger());\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let got: Vec<String> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .flat_map(|ce| ce.edge.routes.iter())
            .map(|r| match &r.target {
                RouteTarget::Builtin(b) => b.0.clone(),
                _ => format!("{:?}", r.evidence.kind()),
            })
            .collect();
        assert_eq!(got, vec!["Enum::asinteger"]);
    }

    /// S9.0e compound receivers: `this.Func().M()` types by `Func`'s return; any
    /// member of a .NET value is a .NET leaf; `"Type"::Value.AsInteger()` is an
    /// enum value when `"Type"` is a unique Enum (compoundReceiver before).
    #[test]
    fn compound_this_dotnet_and_enum_literal_receivers() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "enum 50001 \"My Kind\"
{
    value(0; A) { }
    value(1; \"Big B\") { }
}
             codeunit 50002 Svc
{
    procedure Ping()
    begin
    end;
}
             codeunit 50000 C
{
    procedure Service(): Codeunit Svc
    begin
    end;

             procedure P()
    var
        Enc: DotNet Encoding;
        I: Integer;
    begin
             this.Service().Ping();
        Enc.UTF8.GetBytes('a');
        I := \"My Kind\"::\"Big B\".AsInteger();
    end;
}
",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let mut got: Vec<(u32, String)> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .flat_map(|ce| {
                ce.edge.routes.iter().map(move |r| {
                    let to = match &r.target {
                        RouteTarget::Routine(id) => id.name_lc.to_string(),
                        RouteTarget::Builtin(b) => b.0.clone(),
                        _ => format!("{:?}", r.evidence.kind()),
                    };
                    (ce.edge.site.span.start.line, to)
                })
            })
            .collect();
        got.sort();
        let to: Vec<&str> = got.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(
            to,
            vec!["ping", "service", "DotNet::*::getbytes", "Enum::asinteger"],
            "{got:?}"
        );
    }

    /// S9.0e chain sources: a built-in function result (`Format(..)`), record
    /// platform methods and system fields, `RecordId.GetRecord()`,
    /// `FieldRef.Record()`, `TextBuilder.ToText()` and Text methods
    /// (compoundReceiver before).
    #[test]
    fn builtin_and_record_chain_receivers_resolve() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "table 50001 T\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n}\n\
             codeunit 50000 C\n{\n    procedure P()\n    var\n        R: Record T;\n        FR: FieldRef;\n        EI: ErrorInfo;\n        TB: TextBuilder;\n        X: Text;\n        I: Integer;\n    begin\n\
             X := Format(I).Trim();\n\
             X := R.Count().ToText();\n\
             X := R.SystemCreatedAt.ToText();\n\
             I := R.RecordId.GetRecord().Number();\n\
             I := FR.Record().Number();\n\
             I := EI.RecordId.GetRecord().Number();\n\
             X := TB.ToText().TrimEnd('|').ToLower();\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let unknown: Vec<String> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| r.evidence.kind() == EvidenceKind::Unknown)
            })
            .map(|ce| format!("line {}", ce.edge.site.span.start.line))
            .collect();
        assert_eq!(unknown, Vec::<String>::new());
        let ids: std::collections::BTreeSet<String> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .flat_map(|ce| ce.edge.routes.iter())
            .filter_map(|r| match &r.target {
                RouteTarget::Builtin(b) => Some(b.0.clone()),
                _ => None,
            })
            .collect();
        for want in [
            "Text::trim",
            "Scalar::totext",
            "DateTime::totext",
            "RecordRef::number",
            "Text::trimend",
            "Text::tolower",
        ] {
            assert!(ids.contains(want), "{want} missing from {ids:?}");
        }
    }

    /// S9.0e: a `List`/`Dictionary` element is typed from the collection's
    /// declared type text — a declared var, `this.Global`, `Text.Split`, a
    /// nested `Get`, and `Keys()`.
    #[test]
    fn collection_element_receivers_resolve() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50000 C\n{\n    var\n        G: Dictionary of [Integer, Text];\n\n    procedure P()\n    var\n        D: Dictionary of [Text, Dictionary of [Text, Text]];\n        L: List of [Text];\n        X: Text;\n        B: Boolean;\n    begin\n\
             X := L.Get(1).ToLower();\n\
             X := X.Split(',').Get(2).TrimEnd(']');\n\
             X := D.Get('a').Get('b').ToUpper();\n\
             B := this.G.Get(1).StartsWith('x');\n\
             X := D.Keys().Get(1).Trim();\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let unknown: Vec<String> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| r.evidence.kind() == EvidenceKind::Unknown)
            })
            .map(|ce| format!("line {}", ce.edge.site.span.start.line))
            .collect();
        assert_eq!(unknown, Vec::<String>::new());
        let ids: std::collections::BTreeSet<String> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .flat_map(|ce| ce.edge.routes.iter())
            .filter_map(|r| match &r.target {
                RouteTarget::Builtin(b) => Some(b.0.clone()),
                _ => None,
            })
            .collect();
        for want in [
            "Text::tolower",
            "Text::trimend",
            "Text::toupper",
            "Text::startswith",
            "Text::trim",
        ] {
            assert!(ids.contains(want), "{want} missing from {ids:?}");
        }
    }

    /// S9.0e: a `this.Global.Method()` argument types by the method's return,
    /// so it picks an overload (`Wk.F(this.H.GetInt())`).
    #[test]
    fn this_global_call_result_argument_picks_an_overload() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50001 W\n{\n    procedure F(I: Integer)\n    begin\n    end;\n\n    procedure F(T: Text)\n    begin\n    end;\n}\n\
             codeunit 50002 G\n{\n    procedure GetInt(): Integer\n    begin\n    end;\n}\n\
             codeunit 50000 C\n{\n    var\n        H: Codeunit G;\n        Wk: Codeunit W;\n\n    procedure P()\n    begin\n        Wk.F(this.H.GetInt());\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let f_targets: Vec<(DispatchShape, usize)> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| matches!(&r.target, RouteTarget::Routine(rid) if rid.name_lc == "f"))
            })
            .map(|ce| (ce.edge.shape, ce.edge.routes.len()))
            .collect();
        assert_eq!(f_targets, vec![(DispatchShape::Exact, 1)]);
    }

    /// S9.0d (compiler-oracle triage): a run reaches the entry triggers the
    /// SOURCE declares, the base object's and each page extension's, and none
    /// is invented for an object that declares none (a workspace
    /// `ConfirmationDialog` page with no triggers used to get an Opaque
    /// `onopenpage` boundary).
    #[test]
    fn object_runs_reach_the_declared_entry_triggers_only() {
        use crate::program::resolve::edge::{ObligationOutcome, classify_obligation};
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        let src = "page 50000 NoTriggers\n{\n    PageType = ConfirmationDialog;\n}\n\
             page 50001 WithOpen\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\n\
             pageextension 50002 WithOpenExt extends WithOpen\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\n\
             codeunit 50003 NoOnRun\n{\n    procedure X()\n    begin\n    end;\n}\n\
             codeunit 50000 C\n{\n    procedure P()\n    var\n        WP: Page NoTriggers;\n    begin\n        \
             Page.RunModal(Page::NoTriggers); // static\n        \
             WP.RunModal(); // typed\n        \
             Page.Run(Page::WithOpen); // ext\n        \
             Codeunit.Run(Codeunit::NoOnRun); // cu\n    end;\n}\n";
        std::fs::write(dir.path().join("C.al"), src).expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let at = |tag: &str| -> (Vec<ObligationOutcome>, Vec<String>) {
            let line = src.lines().position(|l| l.contains(tag)).expect("tag") as u32;
            let edges: Vec<_> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == "p" && ce.edge.site.span.start.line == line)
                .collect();
            let targets = edges
                .iter()
                .flat_map(|ce| ce.edge.routes.iter())
                .map(|r| match &r.target {
                    RouteTarget::Routine(rid) => format!("{:?}:{}", rid.object.key, rid.name_lc),
                    other => format!("{other:?}"),
                })
                .collect();
            (
                edges
                    .iter()
                    .map(|ce| classify_obligation(&ce.edge))
                    .collect(),
                targets,
            )
        };
        let empty = (vec![ObligationOutcome::HonestEmpty], Vec::<String>::new());
        assert_eq!(at("// static"), empty);
        assert_eq!(at("// typed"), empty);
        assert_eq!(at("// cu"), empty);
        let (outcomes, mut targets) = at("// ext");
        targets.sort();
        assert_eq!(outcomes, vec![ObligationOutcome::Resolved]);
        assert_eq!(
            targets,
            vec![
                "Id(50001):onopenpage".to_string(),
                "Id(50002):onopenpage".to_string()
            ]
        );
    }

    /// S9.0e: an overload that exists only under a `#if` arm is a candidate
    /// only for a call in a build where that arm compiles. `Foo` is two
    /// object-level arms whose parameters the argument typer cannot tell apart
    /// (Base App `OnBeforeUpdateColumnCaptions`: `array[15] of Text[80]` vs
    /// `of Text`). A call inside `#if not CLEAN27` / `#else` binds its own arm
    /// (`P`); so does a call in a split caller's arm (`R`, seen in
    /// a dependency); a call with no build context stays ambiguous (`Q`).
    #[test]
    fn overload_candidates_are_narrowed_to_the_call_sites_build() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        let src = "codeunit 50000 C\n{\n\
#if not CLEAN27\n    procedure Foo(var A: array[15] of Text[80])\n    begin\n        Mark80();\n    end;\n\
#else\n    procedure Foo(var A: array[15] of Text)\n    begin\n        MarkText();\n    end;\n\
#endif\n\n    procedure Mark80()\n    begin\n    end;\n\n    procedure MarkText()\n    begin\n    end;\n\n\
    procedure P()\n    var\n        C80: array[15] of Text[80];\n        C: array[15] of Text;\n    begin\n\
#if not CLEAN27\n        Foo(C80); // p80\n#else\n        Foo(C); // ptext\n#endif\n    end;\n\n\
    procedure Q()\n    var\n        C80: array[15] of Text[80];\n    begin\n        Foo(C80); // q\n    end;\n\n\
#if not CLEAN27\n    procedure R(var X: array[15] of Text[80])\n#else\n    procedure R(var X: array[15] of Text)\n#endif\n\
    begin\n        Foo(X); // r\n    end;\n}\n";
        std::fs::write(dir.path().join("C.al"), src).expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let line_of = |tag: &str| src.lines().position(|l| l.contains(tag)).expect("tag") as u32;
        let foo_targets = |from: &str, line: u32| -> Vec<Vec<RoutineNodeId>> {
            report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == from && ce.edge.site.span.start.line == line)
                .map(|ce| {
                    ce.edge
                        .routes
                        .iter()
                        .filter_map(|r| match &r.target {
                            RouteTarget::Routine(rid) if rid.name_lc == "foo" => Some(rid.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .collect()
        };
        let arm_calling = |marker: &str| -> RoutineNodeId {
            report
                .edges
                .iter()
                .find(|ce| {
                    ce.edge.routes.iter().any(
                        |r| matches!(&r.target, RouteTarget::Routine(rid) if rid.name_lc == marker),
                    )
                })
                .expect("marker call")
                .edge
                .from
                .clone()
        };
        let (foo80, footext) = (arm_calling("mark80"), arm_calling("marktext"));
        assert_ne!(foo80, footext);
        assert_eq!(
            foo_targets("p", line_of("// p80")),
            vec![vec![foo80.clone()]]
        );
        assert_eq!(
            foo_targets("p", line_of("// ptext")),
            vec![vec![footext.clone()]]
        );
        let q = foo_targets("q", line_of("// q"));
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].len(), 2, "no build context: both arms stay candidates");
        let mut r: Vec<Vec<RoutineNodeId>> = foo_targets("r", line_of("// r"));
        r.sort();
        let mut expected = vec![vec![foo80], vec![footext]];
        expected.sort();
        assert_eq!(
            r, expected,
            "each arm of R binds the Foo arm of its own build"
        );
    }

    /// S9.0e: the same declaration in two `#if` arms collapses to one routine
    /// node, which exists in either arm's build, so it keeps only the symbols
    /// both arms decide alike (none here). Keeping the first arm's `X` would let
    /// the build narrowing drop it from a call in the `#else` build and bind the
    /// other overload.
    #[test]
    fn a_collapsed_same_signature_arm_pair_exists_in_both_builds() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        let src = "codeunit 50000 C\n{\n\
#if X\n    local procedure Foo(A: Integer)\n    begin\n    end;\n\
#else\n    procedure Foo(A: Integer)\n    begin\n    end;\n#endif\n\n\
    procedure Foo(T: Text)\n    begin\n    end;\n\n\
    procedure P()\n    begin\n#if not X\n        Foo(Untyped); // call\n#endif\n    end;\n}\n";
        std::fs::write(dir.path().join("C.al"), src).expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let line = src
            .lines()
            .position(|l| l.contains("// call"))
            .expect("tag") as u32;
        let targets: Vec<usize> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p" && ce.edge.site.span.start.line == line)
            .map(|ce| ce.edge.routes.len())
            .collect();
        assert_eq!(targets, vec![2], "both overloads stay candidates");
    }

    /// S9.0e, alc-probed: an XmlPort `textattribute` with `TextType = BigText`
    /// is a `BigText` variable of the xmlport, so `X.AddText(..)` reaches
    /// `BigText.AddText` (Base App `ImportExportWorkflow`).
    #[test]
    fn xmlport_text_node_receivers_resolve() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "xmlport 50000 X\n{\n    schema\n    {\n        textelement(Root)\n        {\n            textattribute(Big)\n            {\n                TextType = BigText;\n\n                trigger OnBeforePassVariable()\n                begin\n                    Big.AddText('a');\n                end;\n            }\n        }\n    }\n\n    procedure P()\n    begin\n        Root := Root.ToUpper();\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let unresolved: Vec<_> = report
            .edges
            .iter()
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| matches!(r.target, RouteTarget::Unresolved))
            })
            .map(|ce| ce.edge.site.span.start.line)
            .collect();
        assert_eq!(unresolved, Vec::<u32>::new());
        assert!(
            report.edges.len() >= 2,
            "both member calls are edges: {}",
            report.edges.len()
        );
    }

    /// S9.0e, alc-probed: a plain query column has its source field's type, so
    /// `QV.EntryType.AsInteger()` reaches the enum's `AsInteger` (Base App
    /// `ReconcileCustandVendAccs`). A `Method` column's type is not modelled.
    #[test]
    fn query_column_receivers_type_as_their_source_field() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "enum 50000 E\n{\n    value(0; A) { }\n}\n\
             table 50000 T\n{\n    fields\n    {\n        field(1; \"Entry Type\"; Enum E) { }\n        field(2; Amt; Decimal) { }\n    }\n}\n\
             query 50000 Q\n{\n    elements\n    {\n        dataitem(D; T)\n        {\n            column(EntryType; \"Entry Type\") { }\n            column(SumAmt; Amt) { Method = Sum; }\n        }\n    }\n}\n\
             codeunit 50000 C\n{\n    procedure P()\n    var\n        QV: Query Q;\n        I: Integer;\n        S: Text;\n    begin\n        I := QV.EntryType.AsInteger();\n        S := QV.SumAmt.ToText();\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let outcome = |line: u32| -> Vec<bool> {
            report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == "p" && ce.edge.site.span.start.line == line)
                .map(|ce| {
                    ce.edge
                        .routes
                        .iter()
                        .any(|r| matches!(r.target, RouteTarget::Unresolved))
                })
                .collect()
        };
        let line_of = |needle: &str| {
            std::fs::read_to_string(dir.path().join("C.al"))
                .expect("read C.al")
                .lines()
                .position(|l| l.contains(needle))
                .expect("line") as u32
        };
        assert_eq!(outcome(line_of("EntryType.AsInteger")), vec![false]);
        assert_eq!(outcome(line_of("SumAmt.ToText")), vec![true]);
    }

    /// S9.0e: a procedure header split across `#if`/`#else` is one routine per
    /// arm, so the call written for each arm's signature binds that arm's routine
    /// (Base App `MfgCalculateBOMTree.CalcRoutingLineCosts`, 6 vs 5 parameters).
    /// The `#else` arm's body drops the `#if not CLEAN27` block that uses the
    /// parameter only the first arm declares (`sender` there).
    #[test]
    fn split_header_arms_each_bind_their_own_call() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50000 C\n{\n    procedure P()\n    begin\n#if not CLEAN27\n        Callee(1, this);\n#else\n        Callee(1);\n#endif\n    end;\n\n\
             procedure Hook()\n    begin\n    end;\n\n\
             #if not CLEAN27\n    local procedure Callee(A: Integer; var sender: Codeunit C)\n#else\n    local procedure Callee(A: Integer)\n#endif\n    begin\n#if not CLEAN27\n        sender.Hook();\n#endif\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let unresolved: Vec<_> = report
            .edges
            .iter()
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| matches!(r.target, RouteTarget::Unresolved))
            })
            .map(|ce| (ce.edge.from.name_lc.clone(), ce.edge.from.params_count))
            .collect();
        assert_eq!(unresolved, vec![]);
        let hook_callers: Vec<_> = report
            .edges
            .iter()
            .filter(|ce| {
                ce.edge.routes.iter().any(
                    |r| matches!(&r.target, RouteTarget::Routine(rid) if rid.name_lc == "hook"),
                )
            })
            .map(|ce| ce.edge.from.params_count)
            .collect();
        assert_eq!(hook_callers, vec![2]);
        let mut targets: Vec<(DispatchShape, Vec<usize>)> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .map(|ce| {
                let arities = ce
                    .edge
                    .routes
                    .iter()
                    .filter_map(|r| match &r.target {
                        RouteTarget::Routine(rid) if rid.name_lc == "callee" => {
                            Some(rid.params_count)
                        }
                        _ => None,
                    })
                    .collect();
                (ce.edge.shape, arities)
            })
            .collect();
        targets.sort_by_key(|(_, a)| a.clone());
        assert_eq!(
            targets,
            vec![
                (DispatchShape::Exact, vec![1]),
                (DispatchShape::Exact, vec![2])
            ]
        );
    }

    /// S9.0e, alc-probed: a bare `CreateTask()` has no global form (AL0118 in
    /// a codeunit), so in a report dataitem trigger the dataitem table's own
    /// `CreateTask` binds; and a page with no `SourceTable` binds a bare
    /// `Caption(..)` to the page itself.
    #[test]
    fn grounded_bare_calls_bind_the_table_or_the_page() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "table 50000 T\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n\n    procedure CreateTask()\n    begin\n    end;\n}\n\
             report 50000 R\n{\n    dataset\n    {\n        dataitem(H; T)\n        {\n            trigger OnAfterGetRecord()\n            begin\n                CreateTask();\n            end;\n        }\n    }\n}\n\
             page 50000 P\n{\n    trigger OnOpenPage()\n    begin\n        Caption('x');\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let targets: Vec<String> = report
            .edges
            .iter()
            .filter(|ce| {
                matches!(
                    ce.edge.from.name_lc.as_str(),
                    "onaftergetrecord" | "onopenpage"
                )
            })
            .flat_map(|ce| ce.edge.routes.iter())
            .map(|r| match &r.target {
                RouteTarget::Routine(rid) => format!("routine {}", rid.name_lc),
                RouteTarget::Builtin(b) => format!("builtin {}", b.0),
                other => format!("{other:?}"),
            })
            .collect();
        let page_caption = crate::program::resolve::member_catalog::member_builtin_id(
            crate::program::resolve::member_catalog::MemberCatalogKind::Framework(
                &crate::program::resolve::receiver::FrameworkKind::PageInstance,
            ),
            "caption",
        )
        .expect("caption is a PageInstance member");
        assert!(
            targets.contains(&"routine createtask".to_string()),
            "{targets:?}"
        );
        assert!(
            targets.contains(&format!("builtin {}", page_caption.0)),
            "{targets:?}"
        );
    }

    /// S9.0e: a namespace-qualified enum type name types as the enum type,
    /// with or without `Enum::`; a name that is no enum stays Unknown.
    #[test]
    fn namespace_qualified_enum_type_receivers_resolve() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("E.al"),
            "namespace Microsoft.Foo;\n\nenum 50000 \"X Type\"\n{\n    value(0; A) { }\n}\n",
        )
        .expect("write E.al");
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50000 C\n{\n    procedure P()\n    var\n        E: Enum Microsoft.Foo.\"X Type\";\n    begin\n\
             E := Microsoft.Foo.\"X Type\".FromInteger(0);\n\
             E := Enum::Microsoft.Foo.\"X Type\".FromInteger(0);\n\
             E := Microsoft.Foo.\"No Such\".FromInteger(0);\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let in_p = || report.edges.iter().filter(|ce| ce.edge.from.name_lc == "p");
        let first = in_p()
            .map(|ce| ce.edge.site.span.start.line)
            .min()
            .expect("edges in P");
        let unknown: Vec<u32> = in_p()
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| r.evidence.kind() == EvidenceKind::Unknown)
            })
            .map(|ce| ce.edge.site.span.start.line)
            .collect();
        assert_eq!(unknown, vec![first + 2]);
    }

    /// S9.0e: an unpicked overload set types its chain when every candidate
    /// returns the same type (`Regex.Replace(..).Split(..)`); different return
    /// types decline.
    #[test]
    fn same_return_overloads_type_their_chain() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50001 R\n{\n    procedure Same(T: Text): Text\n    begin\n    end;\n\n    procedure Same(I: Integer): Text\n    begin\n    end;\n\n    procedure Mixed(T: Text): Text\n    begin\n    end;\n\n    procedure Mixed(I: Integer): Integer\n    begin\n    end;\n}\n\
             codeunit 50000 C\n{\n    procedure P()\n    var\n        Reg: Codeunit R;\n        V: Variant;\n        X: Text;\n    begin\n\
             X := Reg.Same(V).ToLower();\n\
             X := Reg.Mixed(V).ToLower();\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let in_p = || report.edges.iter().filter(|ce| ce.edge.from.name_lc == "p");
        let first = in_p()
            .map(|ce| ce.edge.site.span.start.line)
            .min()
            .expect("edges in P");
        let unknown: Vec<u32> = in_p()
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| r.evidence.kind() == EvidenceKind::Unknown)
            })
            .map(|ce| ce.edge.site.span.start.line)
            .collect();
        // Only the `Mixed(..).ToLower()` line declines.
        assert_eq!(unknown, vec![first + 1]);
    }

    /// S9.0e: an operator result types its receiver — a comparison is a
    /// Boolean, arithmetic on numbers is a number, `Date - Date` an Integer.
    /// A Text `+` and `Date + Integer` decline.
    #[test]
    fn operator_result_receivers_resolve() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50000 C\n{\n    procedure P()\n    var\n        A: Integer;\n        B: Decimal;\n        D1: Date;\n        D2: Date;\n        X: Text;\n    begin\n\
             X := (A / B).ToText();\n\
             X := (-B).ToText();\n\
             X := (D1 - D2).ToText();\n\
             X := (A < B).ToText();\n\
             X := (X + X).ToLower();\n\
             X := (D1 + A).ToText();\n    end;\n}\n",
        )
        .expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let unknown: Vec<u32> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .filter(|ce| {
                ce.edge
                    .routes
                    .iter()
                    .any(|r| r.evidence.kind() == EvidenceKind::Unknown)
            })
            .map(|ce| ce.edge.site.span.start.line)
            .collect();
        // Lines are 0-based: the two declining sites are the last two.
        let first = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "p")
            .map(|ce| ce.edge.site.span.start.line)
            .min()
            .expect("edges in P");
        assert_eq!(unknown, vec![first + 4, first + 5]);
    }

    /// #63: every open call site records what it may reach (`SiteFacts::open`),
    /// one case per row of the export spec's §4.5 bound table, and a closed site
    /// records nothing. The edge alone cannot tell a record operation on an
    /// unresolved table from one on a resolved table without triggers (both are
    /// an empty open `Multicast`); the fact can.
    #[test]
    fn open_call_sites_record_their_bounds() {
        use crate::program::resolve::edge::OpenBound as B;
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        let src = "table 50001 T\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n    }\n    trigger OnInsert()\n    begin\n    end;\n}\n\
             table 50002 NoTrig\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n    }\n}\n\
             codeunit 50003 C\n{\n    procedure P(V: Variant; RR: RecordRef; FR: FieldRef)\n    var\n        T: Record T;\n        N: Record NoTrig;\n        U: Record \"No Such Table\";\n        CuId: Integer;\n    begin\n        \
             U.Insert(true); // unresolved-table\n        \
             N.Insert(true); // no-triggers\n        \
             T.Insert(true); // resolved\n        \
             V.Insert(true); // variant-insert\n        \
             V.Run(); // variant-run\n        \
             V.Foo(1); // variant-name\n        \
             RR.Insert(true); // recordref\n        \
             RR.Modify(); // recordref-no-trigger\n        \
             RR.Delete(false); // recordref-false\n        \
             RR.Rename(1); // recordref-rename\n        \
             U.Modify(); // unresolved-no-trigger\n        \
             V.Modify(); // variant-no-trigger\n        \
             FR.Validate(1); // fieldref\n        \
             Codeunit.Run(50000); // int-run\n        \
             Codeunit.Run(CuId); // var-run\n        \
             Report.SaveAsPdf(Report::\"X\", 'f'); // report-saveas\n        \
             Missing(); // missing-bare\n    end;\n}\n";
        std::fs::write(dir.path().join("C.al"), src).expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let at = |tag: &str| -> Vec<B> {
            let line = src.lines().position(|l| l.contains(tag)).expect("tag") as u32;
            let mut out: Vec<B> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == "p" && ce.edge.site.span.start.line == line)
                .flat_map(|ce| {
                    report
                        .site_facts
                        .get(&ce.obligation_id())
                        .map(|f| f.rare().open.clone())
                        .unwrap_or_default()
                })
                .collect();
            out.sort();
            out
        };
        let name = |n: &str, arity: usize| B::Name {
            name_lc: n.to_string(),
            arity,
        };
        assert_eq!(at("// unresolved-table"), vec![B::Record { op: "insert" }]);
        assert_eq!(at("// no-triggers"), vec![], "a resolved table is closed");
        assert_eq!(at("// resolved"), vec![]);
        assert_eq!(
            at("// variant-insert"),
            vec![name("insert", 1), B::Record { op: "insert" }]
        );
        assert_eq!(
            at("// variant-run"),
            vec![name("run", 0), B::Run { kind: None }]
        );
        assert_eq!(at("// variant-name"), vec![name("foo", 1)]);
        assert_eq!(at("// recordref"), vec![B::Record { op: "insert" }]);
        // Round-3 c02: a RunTrigger left out or `false` runs no trigger of
        // whatever table, only the platform table events; `Rename` takes no
        // RunTrigger and always runs its trigger. Discrimination
        // (2026-11-07): `OpenBound::record` ignoring the rule fails at
        // `recordref-no-trigger`; the unresolved-table arm pushing `Record`
        // unconditionally fails there too (a RecordRef parameter is that arm).
        assert_eq!(
            at("// recordref-no-trigger"),
            vec![B::RecordEvents { op: "modify" }]
        );
        assert_eq!(
            at("// recordref-false"),
            vec![B::RecordEvents { op: "delete" }]
        );
        assert_eq!(at("// recordref-rename"), vec![B::Record { op: "rename" }]);
        assert_eq!(
            at("// unresolved-no-trigger"),
            vec![B::RecordEvents { op: "modify" }]
        );
        assert_eq!(
            at("// variant-no-trigger"),
            vec![name("modify", 0), B::RecordEvents { op: "modify" }]
        );
        assert_eq!(at("// fieldref"), vec![B::Record { op: "validate" }]);
        assert_eq!(
            at("// int-run"),
            vec![B::Run {
                kind: Some(ObjectKind::Codeunit)
            }],
            "a bare integer is not a static run target"
        );
        assert_eq!(
            at("// var-run"),
            vec![B::Run {
                kind: Some(ObjectKind::Codeunit)
            }]
        );
        assert_eq!(
            at("// report-saveas"),
            vec![B::Run {
                kind: Some(ObjectKind::Report)
            }]
        );
        assert_eq!(at("// missing-bare"), vec![name("missing", 0)]);
    }

    /// F3: a static background start keeps its catalog `Call` edge and gets a
    /// `BackgroundStart` edge (its own `Background` obligation) to each literal
    /// codeunit's `OnRun`: `Codeunit::"X"`, `Codeunit::X` or a number; the
    /// failure codeunit's route carries `OnTaskFailure`, a failure codeunit
    /// of `0` is none. A dynamic codeunit gets no such edge and keeps the
    /// open `Run{codeunit}` bound (the bare `StartSession` too, which had
    /// none); a literal site drops it. A procedure named `StartSession` is
    /// no start.
    ///
    /// DISCRIMINATION (2026-11-05): removing the `facts.open.retain` in
    /// `resolve_file_obligations` fails "a literal start is closed"
    /// (`session-number`); removing the `facts.open.push` fails the
    /// `dynamic-task` bound; not marking the failure route in
    /// `background_routes` fails the `task-and-failure` targets; dropping
    /// `OnTaskFailure` from `Route::fires_by_default` fails the
    /// `ConditionalResolved` assertion.
    #[test]
    fn background_starts_get_an_edge_to_each_literal_codeunit() {
        use crate::program::resolve::edge::OpenBound as B;
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        let src = "codeunit 50001 Bg\n{\n    trigger OnRun()\n    begin\n    end;\n}\n\
             codeunit 50002 \"Bg Two\"\n{\n    trigger OnRun()\n    begin\n    end;\n}\n\
             codeunit 50003 Fail\n{\n    trigger OnRun()\n    begin\n    end;\n}\n\
             codeunit 50004 Own\n{\n    procedure StartSession(var S: Integer; Id: Integer)\n    begin\n    end;\n\
             procedure Mine()\n    var\n        S: Integer;\n    begin\n        \
             StartSession(S, Codeunit::Bg); // own-procedure\n    end;\n}\n\
             codeunit 50005 C\n{\n    procedure P()\n    var\n        S: Integer;\n        Id: Integer;\n    begin\n        \
             StartSession(S, Codeunit::Bg); // bare-literal\n        \
             Session.StartSession(S, 50002); // session-number\n        \
             TaskScheduler.CreateTask(Codeunit::\"Bg Two\", Codeunit::Fail); // task-and-failure\n        \
             TaskScheduler.CreateTask(Codeunit::Bg, 0); // task-no-failure\n        \
             TaskScheduler.CreateTask(Id, Codeunit::Fail); // dynamic-task\n        \
             StartSession(S, Id); // bare-dynamic\n    end;\n}\n\
             page 50006 Pg\n{\n    trigger OnOpenPage()\n    var\n        T: Integer;\n    begin\n        \
             CurrPage.EnqueueBackgroundTask(T, Codeunit::Bg); // page-task\n    end;\n}\n";
        std::fs::write(dir.path().join("C.al"), src).expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        assert!(coverage_holds(&report.coverage), "{:?}", report.coverage);
        let line = |tag: &str| src.lines().position(|l| l.contains(tag)).expect("tag") as u32;
        let at = |tag: &str| -> Vec<&ClassifiedEdge> {
            let l = line(tag);
            report
                .edges
                .iter()
                .filter(|ce| ce.edge.site.span.start.line == l)
                .collect()
        };
        // Per tag: the background edge's targets (object number, conditions).
        let started = |tag: &str| -> Option<Vec<(String, Vec<Condition>)>> {
            let bg: Vec<&ClassifiedEdge> = at(tag)
                .into_iter()
                .filter(|ce| ce.edge.kind == EdgeKind::BackgroundStart)
                .collect();
            assert!(bg.len() <= 1, "{tag}: one background edge per site");
            let ce = bg.first()?;
            assert!(ce.obligation_kind() == ObligationKind::Background, "{tag}");
            assert!(ce.site.is_none(), "{tag}: the model never pairs it");
            Some(
                ce.edge
                    .routes
                    .iter()
                    .map(|r| match &r.target {
                        RouteTarget::Routine(rid) => (
                            format!("{:?}::{}", rid.object.key, rid.name_lc),
                            r.conditions.clone(),
                        ),
                        other => (format!("{other:?}"), r.conditions.clone()),
                    })
                    .collect(),
            )
        };
        let open = |tag: &str| -> Vec<B> {
            at(tag)
                .iter()
                .filter(|ce| ce.edge.kind == EdgeKind::Call)
                .flat_map(|ce| {
                    report
                        .site_facts
                        .get(&ce.obligation_id())
                        .map(|f| f.rare().open.clone())
                        .unwrap_or_default()
                })
                .collect()
        };
        let any_codeunit = || {
            vec![B::Run {
                kind: Some(ObjectKind::Codeunit),
            }]
        };
        let run = |n: i64| (format!("{:?}::onrun", ObjKey::Id(n)), vec![]);
        // Every start keeps its catalog call.
        for tag in [
            "// bare-literal",
            "// session-number",
            "// task-and-failure",
            "// task-no-failure",
            "// dynamic-task",
            "// bare-dynamic",
            "// page-task",
        ] {
            assert!(
                at(tag).iter().any(|ce| ce.edge.kind == EdgeKind::Call
                    && ce
                        .edge
                        .routes
                        .iter()
                        .all(|r| matches!(r.target, RouteTarget::Builtin(_)))),
                "{tag}: the catalog call stays"
            );
        }
        assert_eq!(started("// bare-literal"), Some(vec![run(50001)]));
        assert_eq!(started("// session-number"), Some(vec![run(50002)]));
        assert_eq!(
            started("// task-and-failure"),
            Some(vec![
                run(50002),
                (
                    format!("{:?}::onrun", ObjKey::Id(50003)),
                    vec![Condition::OnTaskFailure]
                )
            ])
        );
        assert_eq!(started("// task-no-failure"), Some(vec![run(50001)]));
        assert_eq!(
            started("// dynamic-task"),
            Some(vec![(
                format!("{:?}::onrun", ObjKey::Id(50003)),
                vec![Condition::OnTaskFailure]
            )])
        );
        assert_eq!(started("// bare-dynamic"), None);
        assert_eq!(started("// page-task"), Some(vec![run(50001)]));
        assert_eq!(started("// own-procedure"), None, "a procedure is no start");
        // Literal starts are closed; a dynamic codeunit keeps "any codeunit".
        for tag in [
            "// bare-literal",
            "// session-number",
            "// task-and-failure",
            "// task-no-failure",
            "// page-task",
        ] {
            assert_eq!(open(tag), vec![], "{tag}: a literal start is closed");
        }
        assert_eq!(open("// dynamic-task"), any_codeunit());
        assert_eq!(
            open("// bare-dynamic"),
            any_codeunit(),
            "the bare StartSession's dynamic codeunit is open"
        );
        // A task whose failure codeunit alone is literal is conditional.
        let dynamic_task = at("// dynamic-task")
            .into_iter()
            .find(|ce| ce.edge.kind == EdgeKind::BackgroundStart)
            .expect("background edge");
        assert_eq!(
            classify_obligation(&dynamic_task.edge),
            crate::program::resolve::edge::ObligationOutcome::ConditionalResolved
        );
    }

    /// A positive integer literal names its object as `Codeunit::50001` does:
    /// `Codeunit.Run(50001)` (with or without a record), `Page.Run`/`RunModal`,
    /// `Report.Run`/`RunModal`, `XmlPort.Run`/`Import`/`Export` run the object
    /// with that id. The transpiled bodies of symbol packages write every run
    /// this way. An id no object declares is `ObjectNotInGraph` (unknown, with
    /// its reason, as `Codeunit::59999` is); `0`, a variable and an expression
    /// stay dynamic, and `Page.Run(0, Rec)` still opens the table's lookup page.
    ///
    /// DISCRIMINATION (2026-11-05): returning `None` for an integer literal in
    /// `extract::static_database_reference_target` (the old behaviour) fails
    /// every literal tag (`codeunit-int` becomes `DynamicOpen`); letting
    /// `positive_object_id` accept `0` fails `page-zero-lookup` (`Page.Run(0,
    /// R)` becomes a run of a missing page 0 instead of the lookup page).
    #[test]
    fn an_integer_object_id_runs_the_object_with_that_id() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        let src = "codeunit 50001 Cu\n{\n    trigger OnRun()\n    begin\n    end;\n}\n\
             table 50002 Tb\n{\n    LookupPageId = 50003;\n    fields\n    {\n        field(1; K; Integer) { }\n    }\n}\n\
             page 50003 Pg\n{\n    SourceTable = Tb;\n    trigger OnOpenPage()\n    begin\n    end;\n}\n\
             report 50004 Rp\n{\n    trigger OnPreReport()\n    begin\n    end;\n}\n\
             xmlport 50005 Xp\n{\n    trigger OnPreXmlPort()\n    begin\n    end;\n}\n\
             codeunit 50006 C\n{\n    procedure P()\n    var\n        R: Record Tb;\n        Id: Integer;\n        InS: InStream;\n        OutS: OutStream;\n    begin\n        \
             Codeunit.Run(50001); // codeunit-int\n        \
             Codeunit.Run(50001, R); // codeunit-int-rec\n        \
             Codeunit.Run(Codeunit::Cu); // codeunit-name\n        \
             Codeunit.Run(59999); // codeunit-missing\n        \
             Codeunit.Run(Codeunit::59999); // codeunit-missing-ref\n        \
             Codeunit.Run(0); // codeunit-zero\n        \
             Codeunit.Run(Id); // codeunit-var\n        \
             Codeunit.Run(Id + 1); // codeunit-expr\n        \
             Page.Run(50003); // page-int\n        \
             Page.RunModal(50003, R); // page-runmodal-int\n        \
             Page.Run(0, R); // page-zero-lookup\n        \
             Report.Run(50004); // report-int\n        \
             Report.RunModal(50004, false); // report-runmodal-int\n        \
             XmlPort.Run(50005); // xmlport-int\n        \
             XmlPort.Import(50005, InS); // xmlport-import-int\n        \
             XmlPort.Export(50005, OutS); // xmlport-export-int\n    end;\n}\n";
        std::fs::write(dir.path().join("C.al"), src).expect("write C.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        assert!(coverage_holds(&report.coverage), "{:?}", report.coverage);
        // Per tag: the run edge's shape and its routes (object id :: trigger, or
        // the evidence kind and unknown reason of a route with no routine).
        let run = |tag: &str| -> (DispatchShape, Vec<String>) {
            let l = src.lines().position(|l| l.contains(tag)).expect("tag") as u32;
            let runs: Vec<&ClassifiedEdge> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.site.span.start.line == l && ce.edge.kind == EdgeKind::Run)
                .collect();
            assert_eq!(runs.len(), 1, "{tag}: one run edge");
            let mut routes: Vec<String> = runs[0]
                .edge
                .routes
                .iter()
                .map(|r| match &r.target {
                    RouteTarget::Routine(rid) => format!("{:?}::{}", rid.object.key, rid.name_lc),
                    other => format!("{other:?} {:?}", r.evidence.kind()),
                })
                .collect();
            routes.sort();
            (runs[0].edge.shape, routes)
        };
        let id = |n: i64, t: &str| format!("{:?}::{t}", ObjKey::Id(n));
        // A codeunit by number reaches exactly what its name reaches.
        assert_eq!(run("// codeunit-int"), run("// codeunit-name"));
        for tag in ["// codeunit-int", "// codeunit-int-rec"] {
            assert_eq!(
                run(tag),
                (DispatchShape::Exact, vec![id(50001, "onrun")]),
                "{tag}"
            );
        }
        for (tag, n, trigger) in [
            ("// page-int", 50003, "onopenpage"),
            ("// page-runmodal-int", 50003, "onopenpage"),
            ("// page-zero-lookup", 50003, "onopenpage"),
            ("// report-int", 50004, "onprereport"),
            ("// report-runmodal-int", 50004, "onprereport"),
            ("// xmlport-int", 50005, "onprexmlport"),
            ("// xmlport-import-int", 50005, "onprexmlport"),
            ("// xmlport-export-int", 50005, "onprexmlport"),
        ] {
            let (shape, routes) = run(tag);
            assert_ne!(shape, DispatchShape::DynamicOpen, "{tag}");
            assert_eq!(routes, vec![id(n, trigger)], "{tag}");
        }
        // A missing id is unresolved with the run's reason, the same as a
        // missing `Codeunit::59999`.
        assert_eq!(run("// codeunit-missing"), run("// codeunit-missing-ref"));
        let missing = report
            .edges
            .iter()
            .find(|ce| {
                ce.edge.kind == EdgeKind::Run
                    && ce.edge.site.span.start.line
                        == src
                            .lines()
                            .position(|l| l.contains("// codeunit-missing"))
                            .expect("tag") as u32
            })
            .expect("missing run");
        assert_eq!(missing.edge.shape, DispatchShape::Exact);
        assert_eq!(
            missing
                .edge
                .routes
                .iter()
                .map(|r| &r.evidence)
                .collect::<Vec<_>>(),
            vec![&Evidence::Unknown(UnknownReason::ObjectNotInGraph)]
        );
        for tag in ["// codeunit-zero", "// codeunit-var", "// codeunit-expr"] {
            assert_eq!(run(tag).0, DispatchShape::DynamicOpen, "{tag}");
        }
    }

    /// #63 (export spec §15): a `Call` never reaches a trigger — AL code cannot
    /// call one. The call-graph export relies on it: it reads a `Call` route to a
    /// trigger as a typed-variable run (`dispatch_entry_trigger`) and turns it
    /// into a `Run` edge to the object. A field trigger and a procedure that
    /// share a name must therefore leave the call to the procedure alone.
    #[test]
    fn a_call_never_resolves_to_a_same_named_trigger() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        let src = "table 50010 TT\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20])\n        {\n            trigger OnValidate()\n            begin\n            end;\n        }\n    }\n\
             procedure OnValidate()\n    begin\n    end;\n\
             procedure Caller()\n    begin\n        OnValidate(); // call\n    end;\n}\n";
        std::fs::write(dir.path().join("T.al"), src).expect("write T.al");
        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        let line = src
            .lines()
            .position(|l| l.contains("// call"))
            .expect("tag") as u32;
        let targets: Vec<&RouteTarget> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc == "caller" && ce.edge.site.span.start.line == line)
            .flat_map(|ce| ce.edge.routes.iter().map(|r| &r.target))
            .collect();
        assert_eq!(targets.len(), 1, "one route: {targets:?}");
        match targets[0] {
            RouteTarget::Routine(rid) => {
                assert_eq!(rid.name_lc.as_str(), "onvalidate");
                assert_eq!(
                    rid.enclosing_member_lc, None,
                    "the procedure, not the field trigger"
                );
            }
            other => panic!("expected the procedure, got {other:?}"),
        }
    }

    #[test]
    fn resolve_full_program_recovered_files_empty_when_workspace_is_clean() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("Clean.al"),
            "codeunit 50000 T { procedure Foo() begin end; }",
        )
        .expect("write Clean.al");

        let report = resolve_full_program(dir.path()).expect("resolve_full_program");
        assert!(
            report.recovered_files.is_empty(),
            "a whole-clean workspace must report zero recovered files; got {:?}",
            report.recovered_files
        );
    }

    // -----------------------------------------------------------------------
    // T3 (LSP-migration arc) Task 3: real (CDO-scale) stage-split wall-clock
    // measurement, feeding the arc's rung-1/rung-2 incremental-updater
    // budgets (`docs/superpowers/plans/2026-07-12-t3-lsp-migration.md`).
    //
    // Lives HERE — a `#[cfg(test)]` unit test inside `full.rs` itself, not
    // under `tests/` — on purpose: `resolve_full_program_from_parts` is a
    // private fn, invisible to any external-crate integration test (every
    // `tests/*.rs` file compiles as its own crate). A child module of `full`
    // sees private items of its ancestor for free, so this needs ZERO
    // visibility widening. `benches/engine_stages.rs` (also an external
    // crate) instead benches only the PUBLIC stages plus `resolve_full_
    // program`'s total and derives the same "resolve inner loop" number by
    // subtraction — see that bench file's module doc.
    // -----------------------------------------------------------------------

    /// Prints the program-engine's real per-stage wall-clock split — snapshot
    /// / parse / build(graph) / `ResolveIndex::build` / `DeclSurface::build` /
    /// resolve (inner loop, DERIVED by subtraction) — median of 3 runs, on
    /// the real CDO workspace.
    ///
    /// `build_program_graph` calls `parse_snapshot` INTERNALLY (to extract
    /// object/routine nodes) and `resolve_full_program_from_parts` is called
    /// AFTER a second, standalone `parse_snapshot` (mirroring `build_context`,
    /// which this test intentionally does NOT call so each stage boundary
    /// stays separately timed) — so two derived numbers are computed rather
    /// than measured directly: `build(graph) only` = `build_program_graph`
    /// total minus `parse`, and `resolve inner loop only` =
    /// `resolve_full_program_from_parts` total minus the standalone
    /// `ResolveIndex::build`/`DeclSurface::build` times (that function rebuilds
    /// both internally; timing them standalone first gives the subtrahend).
    ///
    /// Run: `CDO_WS=<path> cargo test --release stage_split -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn stage_split_wall_clock_on_cdo() {
        let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
            eprintln!("stage_split_wall_clock_on_cdo: CDO_WS unset or missing, skipping");
            return;
        };

        const RUNS: usize = 3;

        fn median(mut xs: Vec<std::time::Duration>) -> std::time::Duration {
            xs.sort();
            xs[xs.len() / 2]
        }

        let mut snapshot_times = Vec::with_capacity(RUNS);
        let mut parse_times = Vec::with_capacity(RUNS);
        let mut ws_only_parse_times = Vec::with_capacity(RUNS);
        let mut build_graph_total_times = Vec::with_capacity(RUNS);
        let mut resolve_index_times = Vec::with_capacity(RUNS);
        let mut body_map_times = Vec::with_capacity(RUNS);
        let mut resolve_from_parts_total_times = Vec::with_capacity(RUNS);

        for run in 0..RUNS {
            let t0 = std::time::Instant::now();
            let snap = (SnapshotBuilder {
                workspace_root: ws.clone(),
                local_providers: vec![],
            })
            .build()
            .expect("CDO snapshot build");
            snapshot_times.push(t0.elapsed());

            let cache = crate::program::abi_ingest::AbiCache::new();
            let t1 = std::time::Instant::now();
            // Fully-qualified (not top-level imported): this ignored
            // benchmark is the ONLY caller left using the parse-internally
            // wrapper directly — everything else (production
            // `build_context`, T3 Task 5) uses `build_program_graph_from_parsed`
            // to avoid a top-level import that the plain (non-test) build
            // would otherwise flag unused.
            let graph = crate::program::build::build_program_graph(&snap, &cache);
            build_graph_total_times.push(t1.elapsed());

            let t2 = std::time::Instant::now();
            let parsed = parse_snapshot(&snap);
            parse_times.push(t2.elapsed());

            // Workspace-only parse (excludes all dependency apps' source) —
            // isolates "dep-parse" for the rung-2 budget (a workspace-file
            // save never needs to re-parse unchanged dependency source; see
            // this test's results-doc consumer for the rung-2 definition).
            let ws_only_snap = AppSetSnapshot {
                apps: vec![snap.apps[0].clone()],
                workspace_app: snap.workspace_app.clone(),
                world: snap.world.clone(),
            };
            let t2b = std::time::Instant::now();
            let _ws_only_parsed = parse_snapshot(&ws_only_snap);
            ws_only_parse_times.push(t2b.elapsed());

            let t3 = std::time::Instant::now();
            let index = ResolveIndex::build(&graph);
            resolve_index_times.push(t3.elapsed());
            drop(index);

            let t4 = std::time::Instant::now();
            let surface = DeclSurface::build(&graph, &parsed);
            body_map_times.push(t4.elapsed());
            drop(surface);

            let primary_app_ref = graph
                .apps
                .find(&snap.workspace_app)
                .expect("workspace app must be present in the graph");
            let ws_file_set: HashSet<String> = snap
                .apps
                .first()
                .and_then(|u| u.source.as_ref())
                .map(|s| s.files.iter().map(|f| f.virtual_path.clone()).collect())
                .unwrap_or_default();

            let t5 = std::time::Instant::now();
            // The surface is built inside the timed window, so the total
            // still includes the DeclSurface build, as the label says.
            let (edges, coverage, _audit, _ifaces, _parenless, _kept) =
                resolve_full_program_from_parts(
                    &graph,
                    &parsed,
                    &DeclSurface::build(&graph, &parsed),
                    primary_app_ref,
                    &ws_file_set,
                    &crate::program::site_key::FileTable::build(&graph, &parsed, &[]),
                    None,
                    false,
                );
            resolve_from_parts_total_times.push(t5.elapsed());

            assert!(
                coverage_holds(&coverage),
                "run {run}: coverage contract must hold on CDO"
            );
            assert!(!edges.is_empty(), "run {run}: CDO must produce edges");
        }

        let snapshot_med = median(snapshot_times);
        let parse_med = median(parse_times);
        let ws_only_parse_med = median(ws_only_parse_times);
        let build_graph_total_med = median(build_graph_total_times);
        let resolve_index_med = median(resolve_index_times);
        let body_map_med = median(body_map_times);
        let resolve_from_parts_total_med = median(resolve_from_parts_total_times);

        let build_graph_only = build_graph_total_med.saturating_sub(parse_med);
        let dep_parse_only = parse_med.saturating_sub(ws_only_parse_med);
        let index_plus_body_map = resolve_index_med + body_map_med;
        let resolve_inner_loop = resolve_from_parts_total_med
            .saturating_sub(resolve_index_med)
            .saturating_sub(body_map_med);
        // rung-2 = everything minus snapshot minus dep-parse (a workspace
        // save doesn't need to reload .alpackages or re-parse unchanged dep
        // source) — see the T3 plan's Task 3 brief.
        let rung2_budget =
            ws_only_parse_med + build_graph_only + index_plus_body_map + resolve_inner_loop;

        if index_plus_body_map > std::time::Duration::from_millis(30) {
            eprintln!(
                "\n*** RED FLAG: ResolveIndex::build + DeclSurface::build = {index_plus_body_map:?} \
                 > 30ms on CDO scale — Task 9's documented contingency applies (transient \
                 rebuild breaks the rung-1 100ms budget). ***\n"
            );
        }

        eprintln!("=== stage_split_wall_clock_on_cdo (median of {RUNS} runs, CDO_WS={ws:?}) ===");
        eprintln!("snapshot                                          : {snapshot_med:?}");
        eprintln!("parse (parse_snapshot, standalone, ws+deps)       : {parse_med:?}");
        eprintln!("  -> parse, workspace-only [derived input]        : {ws_only_parse_med:?}");
        eprintln!("  -> dep-parse only [derived]                     : {dep_parse_only:?}");
        eprintln!("build_program_graph (TOTAL, incl. internal parse) : {build_graph_total_med:?}");
        eprintln!("  -> build(graph) only [derived]                  : {build_graph_only:?}");
        eprintln!("ResolveIndex::build                               : {resolve_index_med:?}");
        eprintln!("DeclSurface::build                                    : {body_map_med:?}");
        eprintln!(
            "  -> ResolveIndex + DeclSurface combined               : {index_plus_body_map:?}"
        );
        eprintln!(
            "resolve_full_program_from_parts (TOTAL, incl. index+DeclSurface rebuild): {resolve_from_parts_total_med:?}"
        );
        eprintln!("  -> resolve inner loop only [derived]             : {resolve_inner_loop:?}");
        eprintln!(
            "  -> RUNG-2 BUDGET (ws-parse + build(graph) + index+DeclSurface + resolve): {rung2_budget:?}"
        );
    }

    // -----------------------------------------------------------------------
    // T3 (LSP-migration arc) Task 6: `resolve_file_obligations` — the
    // per-file resolve entry point extracted VERBATIM from this function's
    // own Phase-1 `for pf in &unit.files` loop body. This test IS the
    // acceptance bar the task brief demands: per-file output must equal the
    // full run's Phase-1 edges filtered to that file, AND concatenating
    // every file's output in file order must equal the full run's Phase-1
    // edge list EXACTLY (order included).
    // -----------------------------------------------------------------------

    #[test]
    fn resolve_file_obligations_matches_full_run_per_file_and_in_concatenation() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("A.al"),
            r#"codeunit 50000 A
{
    procedure Foo()
    begin
        Bar();
        Helper();
    end;

    procedure Helper()
    begin
    end;
}
"#,
        )
        .expect("write A.al");
        std::fs::write(
            dir.path().join("B.al"),
            r#"codeunit 50001 B
{
    procedure Bar()
    begin
    end;

    procedure Baz()
    begin
        Bar();
    end;
}
"#,
        )
        .expect("write B.al");

        let ctx = build_context(dir.path()).expect("build_context");
        let ProgramContext {
            graph,
            parsed,
            primary_app_ref,
            ws_file_set,
            ..
        } = &ctx;
        let primary_app_ref = *primary_app_ref;

        // The full-run baseline (production entry point).
        let (full_edges, coverage, _audit, _ifaces, _parenless, _kept) =
            resolve_full_program_from_parts(
                graph,
                parsed,
                &ctx.decl_surface(),
                primary_app_ref,
                ws_file_set,
                &ctx.files,
                None,
                false,
            );
        assert!(coverage_holds(&coverage), "fixture coverage must hold");

        // Phase-1 (call-site) edges only, in the full run's own order —
        // Phase 2 (Publisher/event-flow) edges are appended after Phase 1
        // and are out of scope for this per-file comparison.
        let phase1_full: Vec<&ClassifiedEdge> = full_edges
            .iter()
            .filter(|ce| ce.obligation_kind() == ObligationKind::CallSite)
            .collect();
        assert!(
            !phase1_full.is_empty(),
            "fixture must produce at least one call-site edge"
        );

        // Rebuild the SAME index/surface/obj_node_map
        // `resolve_full_program_from_parts` builds internally (it is a
        // private inner helper with no other seam to observe from) — this
        // mirrors its own setup exactly.
        let obj_node_map = app_object_map(graph, primary_app_ref);
        let index = ResolveIndex::build(graph);
        let surface = ctx.decl_surface();

        // Walk in the EXACT same order `resolve_full_program_from_parts`
        // does: parsed units (filtered to the primary app) x unit.files
        // (filtered to ws_file_set).
        let mut per_file_concat: Vec<ClassifiedEdge> = Vec::new();
        let mut checked_files = 0usize;
        for unit in parsed {
            let Some(app_ref) = graph.apps.find(&unit.app) else {
                continue;
            };
            if app_ref != primary_app_ref {
                continue;
            }
            for pf in &unit.files {
                if !ws_file_set.contains(&pf.virtual_path) {
                    continue;
                }
                // #160 §5.11: the workspace caller's call, with the file's key.
                let file_ix = ctx
                    .file_ix(primary_app_ref, &pf.virtual_path)
                    .expect("precondition: every parsed workspace file has a FileIx");
                let file_res = resolve_file_obligations(
                    pf,
                    primary_app_ref,
                    graph,
                    &index,
                    &surface,
                    &obj_node_map,
                    Some(file_ix),
                );
                // #160 §5.11: every call-site edge carries the file's stamp.
                for ce in &file_res.edges {
                    assert_eq!(
                        ce.site.map(|s| s.at.file),
                        Some(file_ix),
                        "file {}: a call-site edge's stamp names its file",
                        pf.virtual_path
                    );
                }

                // Per-file assertion: this file's edges equal the full run's
                // Phase-1 edges filtered to this file's virtual_path.
                let expected: Vec<&ClassifiedEdge> = phase1_full
                    .iter()
                    .copied()
                    .filter(|ce| ce.edge.site.span.unit == pf.virtual_path)
                    .collect();
                assert_eq!(
                    file_res.edges.len(),
                    expected.len(),
                    "file {} edge count mismatch",
                    pf.virtual_path
                );
                for (got, want) in file_res.edges.iter().zip(expected.iter()) {
                    assert_eq!(
                        &got.obligation_id(),
                        &want.obligation_id(),
                        "file {}",
                        pf.virtual_path
                    );
                    assert_eq!(&got.edge, &want.edge, "file {}", pf.virtual_path);
                }

                checked_files += 1;
                per_file_concat.extend(file_res.edges);
            }
        }
        assert!(
            checked_files >= 2,
            "fixture must exercise >=2 workspace files"
        );

        // Concatenation-in-file-order equals the full run's Phase-1 edge
        // list EXACTLY (order included).
        assert_eq!(per_file_concat.len(), phase1_full.len());
        for (got, want) in per_file_concat.iter().zip(phase1_full.iter()) {
            assert_eq!(&got.obligation_id(), &want.obligation_id());
            assert_eq!(&got.edge, &want.edge);
        }
    }

    /// #160 T10 (§5.11): the LSP's unstamped path, pinned at the function the LSP
    /// calls (`recompute_file` returns `LspEdge`s, so no stamp is visible
    /// through it). `None` -> every edge `site == None`; `Some(f)` -> every
    /// call-site edge stamped with `f`; the two lists are equal apart from `site`.
    #[test]
    fn resolve_file_obligations_unstamped_and_stamped() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-cross-object-chain");
        let ctx = build_context(&ws).expect("build_context");
        let primary = ctx.primary_app_ref;
        let map = app_object_map(&ctx.graph, primary);
        let index = ResolveIndex::build(&ctx.graph);
        let surface = ctx.decl_surface();
        // A key no table hands out, so a stamp can only come from the argument.
        let f = crate::program::site_key::FileIx(7_777);
        let mut checked = 0;
        for unit in ctx
            .parsed
            .iter()
            .filter(|u| ctx.graph.apps.find(&u.app) == Some(primary))
        {
            for pf in unit
                .files
                .iter()
                .filter(|pf| ctx.ws_file_set.contains(&pf.virtual_path))
            {
                let unstamped =
                    resolve_file_obligations(pf, primary, &ctx.graph, &index, &surface, &map, None);
                let stamped = resolve_file_obligations(
                    pf,
                    primary,
                    &ctx.graph,
                    &index,
                    &surface,
                    &map,
                    Some(f),
                );
                if unstamped.edges.is_empty() {
                    continue;
                }
                assert!(
                    unstamped.edges.iter().all(|ce| ce.site.is_none()),
                    "{}: the unstamped path stamps nothing",
                    pf.virtual_path
                );
                assert_eq!(unstamped.edges.len(), stamped.edges.len());
                for (u, s) in unstamped.edges.iter().zip(&stamped.edges) {
                    assert_eq!(u.obligation_id(), s.obligation_id());
                    assert_eq!(u.edge, s.edge, "equal apart from `site`");
                }
                assert!(
                    stamped.edges.iter().all(|ce| matches!(
                        ce.site,
                        Some(crate::program::site_key::ProgramSite { at, .. }) if at.file == f
                    )),
                    "{}: every call-site edge carries the given file",
                    pf.virtual_path
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 1,
            "fixture precondition: a workspace file with call sites"
        );
    }

    /// #160 T6 (§5.6): the resolver stamps `fires` from the op it parsed, with
    /// the same answer `can_fire_trigger` gives the op name. One op per line.
    #[test]
    fn record_op_site_fires_matches_can_fire_trigger() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_minimal_workspace(dir.path());
        std::fs::write(
            dir.path().join("Tab.al"),
            "table 50100 \"Tab\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Amount; Decimal) { }\n    }\n\n    procedure Q()\n    begin\n        Modify();\n    end;\n}\n",
        )
        .expect("write Tab.al");
        std::fs::write(
            dir.path().join("C.al"),
            "codeunit 50101 \"C\"\n{\n    procedure P()\n    var\n        Rec: Record \"Tab\";\n        T: Record \"Tab\";\n    begin\n        Rec.Insert(true);\n        Rec.SetRange(Code, 'X');\n        Rec.ModifyAll(Amount, 0);\n        T.ModifyAll(Amount, 0, true);\n    end;\n}\n",
        )
        .expect("write C.al");
        let ctx = build_context(dir.path()).expect("build_context");
        let report = resolve_full_program_with(&ctx, AbiIntegrity::Skip);
        // (file, 0-based line) -> the op's label, as hand-stated above.
        let sites = [
            ("C.al", 7, "Rec.Insert", Some(true)),
            ("C.al", 8, "Rec.SetRange", Some(false)),
            ("C.al", 9, "Rec.ModifyAll", Some(true)),
            ("Tab.al", 10, "implicit Rec Modify", Some(true)),
            ("C.al", 10, "T.ModifyAll(Amount, 0, true)", Some(true)),
        ];
        let mut got = Vec::new();
        for (file, line, label, _) in sites {
            let at: Vec<_> = report
                .edges
                .iter()
                .filter(|ce| {
                    ce.obligation_kind() == ObligationKind::CallSite
                        && ce.edge.site.span.unit == file
                        && ce.edge.site.span.start.line == line
                })
                .collect();
            assert_eq!(at.len(), 1, "precondition: one program site for {label}");
            assert_eq!(
                at[0].edge.kind,
                crate::program::resolve::edge::EdgeKind::ImplicitTrigger,
                "precondition: {label} is a record op"
            );
            got.push((label, at[0].site.map(|s| s.fires)));
        }
        let want: Vec<_> = sites.iter().map(|(_, _, l, f)| (*l, *f)).collect();
        assert_eq!(got, want, "fires per record-op site");
    }

    /// `app_object_map` of the primary app holds exactly the primary app's objects, and
    /// resolving a file with it gives the same edges as the whole-graph map
    /// (the only lookups use primary-app ids).
    #[test]
    fn workspace_object_map_is_workspace_only_and_resolves_identically() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-baseapp-closure");
        let ctx = build_context(&ws).expect("build_context");
        let ProgramContext {
            graph,
            parsed,
            primary_app_ref,
            ws_file_set,
            ..
        } = &ctx;
        let primary = *primary_app_ref;

        let ws_map = app_object_map(graph, primary);
        let full_map: HashMap<ObjectNodeId, &ObjectNode> =
            graph.objects.iter().map(|o| (o.id.clone(), o)).collect();
        let ws_count = graph.objects.iter().filter(|o| o.id.app == primary).count();
        assert!(ws_count > 0, "fixture has a workspace object");
        assert!(
            full_map.len() > ws_count,
            "fixture must carry dependency objects so the maps can differ"
        );
        assert_eq!(ws_map.len(), ws_count);
        assert!(ws_map.keys().all(|id| id.app == primary));

        let index = ResolveIndex::build(graph);
        let surface = ctx.decl_surface();
        let mut checked = 0;
        for unit in parsed
            .iter()
            .filter(|u| graph.apps.find(&u.app) == Some(primary))
        {
            for pf in unit
                .files
                .iter()
                .filter(|pf| ws_file_set.contains(&pf.virtual_path))
            {
                let f = ctx.file_ix(primary, &pf.virtual_path);
                let a = resolve_file_obligations(pf, primary, graph, &index, &surface, &ws_map, f);
                let b =
                    resolve_file_obligations(pf, primary, graph, &index, &surface, &full_map, f);
                assert!(!a.edges.is_empty());
                assert_eq!(a.edges.len(), b.edges.len());
                for (x, y) in a.edges.iter().zip(b.edges.iter()) {
                    assert_eq!(x.obligation_id(), y.obligation_id());
                    assert_eq!(x.edge, y.edge);
                }
                checked += 1;
            }
        }
        assert!(checked >= 1);
    }

    // -----------------------------------------------------------------------
    // Task 1: build_context_res — Result-returning context builder
    // -----------------------------------------------------------------------

    #[test]
    fn build_context_res_preserves_error_text_for_missing_workspace() {
        let result = build_context_res(std::path::Path::new("Z:/definitely/not/a/workspace/xyzzy"));
        match result {
            Err(err) => {
                assert!(
                    matches!(&err, ProgramBuildError::Failed(why) if why.contains("snapshot build failed")),
                    "error text must preserve the real snapshot-build failure, got: {err}"
                );
            }
            Ok(_) => panic!("nonexistent workspace must return Err"),
        }
    }

    #[test]
    fn build_context_matches_res_variant_on_success() {
        // Any committed small fixture workspace works; ws-d2 is suitable.
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ws-d2");
        assert!(build_context_res(&ws).is_ok());
        assert!(build_context(&ws).is_some());
    }

    // -----------------------------------------------------------------------
    // Task 2: FreshCoverage + opaque dependency closure, through the
    // production build (`build_program_with_coverage`, what analyze runs)
    // -----------------------------------------------------------------------

    fn fresh_coverage(ws: &Path) -> Result<FreshCoverage, String> {
        let inputs = crate::program::inputs::WorkspaceInputs::read(
            ws,
            &crate::program::inputs::WorkspaceNeeds::default(),
        );
        build_program_with_coverage(&inputs)
            .map(|(_, _, fc)| fc)
            .map_err(String::from)
    }

    #[test]
    fn fresh_coverage_matches_direct_resolve_on_neutral_fixture() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus/ws-e2e");
        let fc = fresh_coverage(&ws).expect("neutral fixture resolves");
        let report = resolve_full_program(&ws).expect("same fixture");
        assert_eq!(fc.unknown, report.primary_histogram.unknown);
        assert_eq!(fc.coverage_holds, coverage_holds(&report.coverage));
        assert_eq!(fc.recovered_files, report.recovered_files.len());
        assert!(fc.opaque_apps.is_empty(), "ws-e2e has no dependencies");
    }

    #[test]
    fn fresh_coverage_reports_symbol_only_dep_in_closure() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-baseapp-closure");
        let fc = fresh_coverage(&ws).expect("fixture resolves");
        // The committed Microsoft Base Application .app is symbol-only (no embedded
        // source) and declared by the fixture's app.json — it must appear by NAME.
        assert!(
            fc.opaque_apps
                .iter()
                .any(|n| n.contains("Base Application")),
            "opaque_apps = {:?}",
            fc.opaque_apps
        );
        // The primary app itself must never be listed.
        assert!(!fc.opaque_apps.iter().any(|n| n.is_empty()));
    }

    /// A symbol-only dep whose `SymbolReference.json` declares ZERO objects
    /// provably hides nothing (no bodies exist to be opaque about) — the
    /// Microsoft "Application" umbrella app's real-world shape (present in
    /// ~every BC 24+ workspace). It must be EXEMPT from `opaque_apps`, unlike
    /// `fresh_coverage_reports_symbol_only_dep_in_closure`'s Base Application
    /// fixture, which declares a real table and stays reported.
    #[test]
    fn fresh_coverage_exempts_empty_abi_symbol_only_dep() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-empty-abi-dep");
        let fc = fresh_coverage(&ws).expect("fixture resolves");
        assert!(
            fc.opaque_apps.is_empty(),
            "an empty-ABI symbol-only dep must not be reported opaque: {:?}",
            fc.opaque_apps
        );
    }

    #[test]
    fn fresh_coverage_err_on_missing_workspace() {
        assert!(fresh_coverage(std::path::Path::new("Z:/no/such/ws")).is_err());
    }

    /// Spec §5 pin: a dependency with EMBEDDED SOURCE must never be reported
    /// opaque — distinguishing "not opaque because source-bearing" from "no
    /// deps at all" (`fresh_coverage_matches_direct_resolve_on_neutral_fixture`
    /// above only proves the latter: ws-e2e has zero declared deps, so its
    /// empty `opaque_apps` is vacuous for THIS claim).
    ///
    /// `tests/r3a4-fixtures/ws`'s sole dependency ("Dep Chain",
    /// `cccccccc-…`) embeds `DepChain.Codeunit.al` directly inside the `.app`
    /// package (see `tests/r3/r3a4_differential.rs`'s fixture doc) and is the
    /// workspace's ONLY declared dependency, so any non-empty `opaque_apps`
    /// would be unambiguously attributable to it — verified directly against
    /// `AppUnit::source` below rather than assumed from the fixture's name.
    ///
    /// The sibling `tests/r3a5-fixtures/ws` fixture (which a prior review pass
    /// suggested) does NOT qualify for this pin: it declares a SECOND,
    /// symbol-only dep ("Symbol Only Util") whose `SymbolReference.json`
    /// carries a real Codeunit object, so it legitimately DOES land in
    /// `opaque_apps` — an `is_empty()` assertion against that fixture would
    /// fail for a reason unrelated to the source-bearing dep this test pins.
    #[test]
    fn fresh_coverage_source_bearing_dep_not_opaque() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r3a4-fixtures/ws");

        // Verify the dep is genuinely source-bearing BEFORE trusting the
        // opaque_apps assertion below — never assume from the fixture name.
        let snap = (SnapshotBuilder {
            workspace_root: ws.clone(),
            local_providers: vec![],
        })
        .build()
        .expect("r3a4 fixture snapshot builds");
        let chain_dep = snap
            .apps
            .iter()
            .find(|u| {
                u.id.guid
                    .eq_ignore_ascii_case("cccccccc-0001-0000-0000-000000000001")
            })
            .expect("Dep Chain app present in snapshot");
        assert!(
            chain_dep.source.is_some(),
            "Dep Chain must be genuinely source-bearing for this pin to be meaningful"
        );
        // Non-vacuity guard: the dep must be IN the primary's declared closure —
        // if a future fixture edit dropped it from app.json while the .app stayed
        // in .alpackages, the BFS would skip it and the empty-opaque assertion
        // below would pass for the wrong reason.
        assert!(
            snap.apps[0].declared_deps.iter().any(|d| d
                .app_id
                .eq_ignore_ascii_case("cccccccc-0001-0000-0000-000000000001")),
            "Dep Chain must be DECLARED by the primary app.json (closure membership)"
        );

        let fc = fresh_coverage(&ws).expect("r3a4 fixture resolves");
        assert!(
            fc.opaque_apps.is_empty(),
            "a source-bearing dep must never be reported opaque: {:?}",
            fc.opaque_apps
        );
    }
}

/// ENG-837: the platform page events a page run raises, as the site's `PlatformEvent` edge.
#[cfg(test)]
mod eng837_tests {
    use super::*;

    /// Page `name` with `body` between its braces.
    fn page(id: u32, name: &str, body: &str) -> String {
        format!("page {id} \"{name}\"\n{{\n    SourceTable = T;\n{body}}}\n")
    }

    fn layout(parts: &str) -> String {
        format!("    layout {{ area(Content) {{ {parts} }} }}\n")
    }

    /// A subscriber to each of `events` of page `page`.
    fn subscribers(id: u32, page: &str, events: &[&str]) -> String {
        let subs: String = events
            .iter()
            .map(|e| {
                format!(
                    "    [EventSubscriber(ObjectType::Page, Page::\"{page}\", '{e}', '', false, false)]\n    \
                     local procedure Sub{e}()\n    begin\n    end;\n"
                )
            })
            .collect();
        format!("codeunit {id} \"Subs {id}\"\n{{\n{subs}}}\n")
    }

    const RUN_EVENTS: [&str; 6] = [
        "OnOpenPageEvent",
        "OnAfterGetRecordEvent",
        "OnAfterGetCurrRecordEvent",
        "OnNewRecordEvent",
        "OnQueryClosePageEvent",
        "OnClosePageEvent",
    ];

    /// The program of a workspace of `sources` and table `T`, whose lookup page is `lookup`.
    fn build(lookup: &str, sources: &[String]) -> (ProgramContext, ProgramReport) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"83783783-0000-4000-8000-000000000837","name":"W837","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        let table = format!(
            "table 50100 T\n{{\n    {lookup}\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
        );
        std::fs::write(dir.path().join("T.al"), table).unwrap();
        for (i, s) in sources.iter().enumerate() {
            std::fs::write(dir.path().join(format!("S{i}.al")), s).unwrap();
        }
        let inputs = WorkspaceInputs::read(dir.path(), &Default::default());
        let (ctx, report, _) = build_program_with_coverage(&inputs).unwrap();
        assert!(report.coverage.missing.is_empty() && report.coverage.extra.is_empty());
        (ctx, report)
    }

    /// The `PlatformEvent` routes of routine `go`: `Page::event` and the conditions, sorted.
    fn events_of_go(lookup: &str, sources: &[String]) -> Vec<(String, Vec<Condition>)> {
        let (ctx, report) = build(lookup, sources);
        let mut out: Vec<_> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.kind == EdgeKind::PlatformEvent && ce.edge.from.name_lc == "go")
            .flat_map(|ce| ce.edge.routes.iter())
            .map(|r| {
                let RouteTarget::Routine(id) = &r.target else {
                    panic!("a routine: {r:?}")
                };
                let page = &ctx.graph.object(&id.object).expect("the page").name;
                (format!("{page}::{}", id.name_lc), r.conditions.clone())
            })
            .collect();
        out.sort();
        out
    }

    fn go(vars: &str, stmt: &str) -> String {
        format!(
            "codeunit 50190 Opener\n{{\n    procedure Go()\n    var\n        Rec: Record T;\n{vars}    begin\n        {stmt}\n    end;\n}}\n"
        )
    }

    fn names(e: &[(String, Vec<Condition>)]) -> Vec<&str> {
        e.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// Every form of a run raises the six events on a page that declares no trigger; an event
    /// whose trigger may not run only may. A user's event (record change, validate, action) is none.
    ///
    /// Discrimination (2026-12-22): the certainty dropped -> `MayRaise` missing; a user event
    /// raised too -> one row more; the form without parentheses not read as a run -> its row is
    /// empty. Each restored, it passes.
    #[test]
    fn every_run_form_raises_the_pages_events() {
        let mut all = RUN_EVENTS.to_vec();
        all.extend([
            "OnInsertRecordEvent",
            "OnModifyRecordEvent",
            "OnDeleteRecordEvent",
            "OnBeforeValidateEvent",
            "OnAfterValidateEvent",
            "OnBeforeActionEvent",
            "OnAfterActionEvent",
        ]);
        let may = vec![Condition::MayRaise];
        let expected: Vec<(String, Vec<Condition>)> = [
            ("X::onaftergetcurrrecordevent", may.clone()),
            ("X::onaftergetrecordevent", may.clone()),
            ("X::onclosepageevent", vec![]),
            ("X::onnewrecordevent", may),
            ("X::onopenpageevent", vec![]),
            ("X::onqueryclosepageevent", vec![]),
        ]
        .map(|(n, c)| (n.to_string(), c))
        .to_vec();
        for (vars, stmt) in [
            ("", "Page.Run(Page::X);"),
            ("", "Page.RunModal(Page::X, Rec);"),
            ("        P: Page X;\n", "P.Run();"),
            ("        P: Page X;\n", "P.RunModal();"),
            ("", "Page.Run(0, Rec);"),
            ("", "Page.RunModal(0, Rec);"),
            // Read as a value, without parentheses: still the run.
            ("        P: Page X;\n", "if P.RunModal = Action::OK then;"),
        ] {
            let got = events_of_go(
                "LookupPageId = X;",
                &[
                    page(50101, "X", ""),
                    subscribers(50110, "X", &all),
                    go(vars, stmt),
                ],
            );
            assert_eq!(got, expected, "{stmt}");
        }
    }

    /// A visible part's page raises its events, declared trigger or not, and so does a part
    /// whose `Visible` is an expression; a `Visible = false` part raises none.
    ///
    /// Discrimination (2026-12-22): the hidden test dropped -> the hidden part raises. Each
    /// restored, it passes.
    #[test]
    fn a_part_raises_its_events_unless_it_is_hidden() {
        let parts = layout(
            "part(A; Shown) { } part(B; Hidden) { Visible = false; } part(C; Expr) { Visible = ShowIt; }",
        );
        let got = events_of_go(
            "",
            &[
                page(
                    50101,
                    "Host",
                    &format!("{parts}    var\n        ShowIt: Boolean;\n"),
                ),
                page(50102, "Shown", ""),
                page(50103, "Hidden", ""),
                page(50104, "Expr", ""),
                subscribers(50110, "Shown", &["OnOpenPageEvent"]),
                subscribers(50111, "Hidden", &["OnOpenPageEvent"]),
                subscribers(50112, "Expr", &["OnOpenPageEvent"]),
                go("", "Page.Run(Page::Host);"),
            ],
        );
        assert_eq!(
            names(&got),
            ["Expr::onopenpageevent", "Shown::onopenpageevent"]
        );
    }

    /// Two lookup pages (a table extension names a second): each raises its events, also when
    /// only the first declares a trigger.
    ///
    /// Discrimination (2026-12-22): no page events raised -> both lookups are empty. Restored,
    /// it passes.
    #[test]
    fn each_lookup_page_raises_its_events() {
        let got = events_of_go(
            "LookupPageId = A;",
            &[
                page(
                    50101,
                    "A",
                    "    trigger OnOpenPage()\n    begin\n    end;\n",
                ),
                page(50102, "B", ""),
                "tableextension 50103 TX extends T\n{\n    LookupPageId = B;\n}\n".to_string(),
                subscribers(50110, "A", &["OnOpenPageEvent"]),
                subscribers(50111, "B", &["OnOpenPageEvent"]),
                go("", "Page.Run(0, Rec);"),
            ],
        );
        assert_eq!(names(&got), ["A::onopenpageevent", "B::onopenpageevent"]);
    }

    /// ENG-869: a run that shows one of two lookup pages, or a part whose `Visible` an extension's
    /// `modify()` writes, only may run that page: its triggers and its events carry the same mark.
    /// One lookup page, and a part no extension touches, are certain.
    ///
    /// Discrimination: the lookup pages walked as plain, their own triggers left unmarked, or the
    /// override not read, each fail a row; so do a page not found left out, and the page that
    /// each lookup page shows marked too.
    #[test]
    fn a_page_that_may_not_be_shown_is_marked() {
        let open = "    trigger OnOpenPage()\n    begin\n    end;\n";
        let marks = |lookup: &str, sources: &[String]| -> Vec<(String, bool)> {
            let (ctx, report) = build(lookup, sources);
            let mut out: Vec<_> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.from.name_lc == "go")
                .flat_map(|ce| ce.edge.routes.iter())
                .chain(
                    report
                        .site_facts
                        .values()
                        .flat_map(|f| &f.rare().part_triggers),
                )
                .filter_map(|r| {
                    let RouteTarget::Routine(id) = &r.target else {
                        return None;
                    };
                    let page = &ctx.graph.object(&id.object).expect("the page").name;
                    let may = r.conditions.contains(&Condition::AmbiguousDispatch);
                    Some((format!("{page}::{}", id.name_lc), may))
                })
                .collect();
            out.sort();
            out
        };
        let row = |n: &str, may: bool| (n.to_string(), may);
        let lookup = |second: &[String]| {
            let mut s = vec![
                page(50101, "A", open),
                page(50102, "B", open),
                subscribers(50110, "A", &["OnOpenPageEvent"]),
                subscribers(50111, "B", &["OnOpenPageEvent"]),
                go("", "Page.Run(0, Rec);"),
            ];
            s.extend_from_slice(second);
            marks("LookupPageId = A;", &s)
        };
        assert_eq!(
            lookup(&[]),
            [
                row("A::onopenpage", false),
                row("A::onopenpageevent", false)
            ]
        );
        assert_eq!(
            lookup(&[
                "tableextension 50103 TX extends T\n{\n    LookupPageId = B;\n}\n".to_string()
            ]),
            [
                row("A::onopenpage", true),
                row("A::onopenpageevent", true),
                row("B::onopenpage", true),
                row("B::onopenpageevent", true)
            ]
        );
        let part = |own: &str, ext: &str| {
            marks(
                "",
                &[
                    page(50101, "Host", &layout(&format!("part(P; Sub) {{ {own} }}"))),
                    page(50102, "Sub", open),
                    subscribers(50110, "Sub", &["OnOpenPageEvent"]),
                    format!(
                        "pageextension 50103 PX extends Host\n{{\n    layout\n    {{\n        modify(P) \
                         {{ {ext} }}\n    }}\n}}\n"
                    ),
                    go("", "Page.Run(Page::Host);"),
                ],
            )
        };
        let both = |may| {
            vec![
                row("Sub::onopenpage", may),
                row("Sub::onopenpageevent", may),
            ]
        };
        assert_eq!(part("", "Caption = 'x';"), both(false));
        assert_eq!(part("Visible = false;", "Caption = 'x';"), []);
        assert_eq!(part("Visible = false;", "Visible = true;"), both(true));
        assert_eq!(part("", "Visible = false;"), both(true));

        // A lookup page that is not found may be the one shown. One that the other shows as a
        // part runs either way: its trigger and its event stay certain.
        let ext = |page: &str| {
            format!("tableextension 50103 TX extends T\n{{\n    LookupPageId = {page};\n}}\n")
        };
        assert_eq!(
            lookup(&[ext("Gone")]),
            [row("A::onopenpage", true), row("A::onopenpageevent", true)]
        );
        let nested = marks(
            "LookupPageId = Host;",
            &[
                page(
                    50101,
                    "Host",
                    &format!("{}{open}", layout("part(P; Sub) { }")),
                ),
                page(50102, "Sub", open),
                subscribers(50110, "Sub", &["OnOpenPageEvent"]),
                ext("Sub"),
                go("", "Page.Run(0, Rec);"),
            ],
        );
        assert_eq!(
            nested,
            [
                row("Host::onopenpage", true),
                row("Sub::onopenpage", false),
                row("Sub::onopenpageevent", false)
            ]
        );
    }

    /// A `Page.Run` the engine cannot bind (inside a `with`) is one unresolved call: it keeps no
    /// part triggers either. The bound run is the control.
    ///
    /// Discrimination (2026-12-22): the clearing dropped -> 1 part trigger. Each restored, it
    /// passes.
    #[test]
    fn an_unbound_run_keeps_no_part_triggers() {
        let part_triggers = |stmt: &str| -> usize {
            let (_, report) = build(
                "",
                &[
                    page(50101, "Host", &layout("part(A; Shown) { }")),
                    page(
                        50102,
                        "Shown",
                        "    trigger OnOpenPage()\n    begin\n    end;\n",
                    ),
                    go("", stmt),
                ],
            );
            report
                .site_facts
                .values()
                .map(|f| f.rare().part_triggers.len())
                .sum()
        };
        assert_eq!(part_triggers("Page.Run(Page::Host);"), 1);
        assert_eq!(part_triggers("with Rec do Page.Run(Page::Host);"), 0);
    }

    /// No run, no event: a page's own `Run` with a parameter, and a `Page.Run` the engine cannot
    /// bind (inside a `with`). The control in the same shape raises it.
    ///
    /// Discrimination (2026-12-22): the events filled for every call shape -> the other call
    /// raises them. Each restored, it passes.
    #[test]
    fn a_call_that_is_not_the_run_raises_nothing() {
        let own = "    procedure Run(N: Integer)\n    begin\n    end;\n";
        let sources = |vars: &str, stmt: &str| {
            vec![
                page(50101, "X", own),
                subscribers(50110, "X", &["OnOpenPageEvent"]),
                go(vars, stmt),
            ]
        };
        let var = "        P: Page X;\n";
        assert_eq!(
            names(&events_of_go("", &sources(var, "P.RunModal();"))),
            ["X::onopenpageevent"]
        );
        assert!(events_of_go("", &sources(var, "P.Run(1);")).is_empty());
        assert_eq!(
            names(&events_of_go("", &sources("", "Page.Run(Page::X);"))),
            ["X::onopenpageevent"]
        );
        assert!(events_of_go("", &sources("", "with Rec do Page.Run(Page::X);")).is_empty());
    }
}

/// ENG-691: the program edges of AL a builtin hands over (a platform event's subscribers, a
/// test's handlers). The platform codeunits are declared in the workspace itself here (the
/// engine resolves them by number from the caller's app wherever they live; the CLI tests in
/// `tests/cli/cli_eng691_handed_over_al.rs` put them in a dependency).
#[cfg(test)]
mod eng691_tests {
    use super::*;

    const PLATFORM: &str = r#"codeunit 2000000004 "UI Helper Triggers"
{
    [BusinessEvent(false)]
    procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal)
    begin
    end;
}

codeunit 2000000007 "Filter Helper Triggers"
{
    [BusinessEvent(false)]
    procedure MakeTextFilter(var TextFilterText: Text)
    begin
    end;

    [BusinessEvent(false)]
    procedure MakeCodeFilter(var TextFilterText: Text)
    begin
    end;
}
"#;

    const SUBSCRIBERS: &str = r#"codeunit 50120 "W Subscribers"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"UI Helper Triggers", 'GetDefaultRoundingPrecision', '', false, false)]
    local procedure OnGetPrecision(var AmountRoundingPrecision: Decimal)
    begin
        AmountRoundingPrecision := 0.01;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Filter Helper Triggers", 'MakeTextFilter', '', false, false)]
    local procedure OnMakeTextFilter(var TextFilterText: Text)
    begin
    end;
}
"#;

    const CALLS: &str = r#"table 50100 "W Log"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; Code) { } }
}

codeunit 50121 "R Calls"
{
    procedure Go(): Decimal
    begin
        exit(Round(1.5));
    end;

    procedure GoPrecision(): Decimal
    begin
        exit(Round(1.5, 0.01));
    end;

    procedure FilterPlain()
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, 'abc*');
    end;

    procedure FilterToken()
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, '%MYTOKEN');
    end;

    procedure FilterUnseen(F: Text)
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, F);
    end;

    procedure FilterParen()
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, ('abc*'));
    end;

    procedure ViewToken()
    var
        L: Record "W Log";
    begin
        L.SetView('WHERE(Name=FILTER(%MYTOKEN))');
    end;

    procedure ViewSpaced()
    var
        L: Record "W Log";
    begin
        L.SetView('WHERE(Name = FILTER (%MYTOKEN))');
    end;

    procedure ViewCodeField()
    var
        L: Record "W Log";
    begin
        L.SetView('WHERE(Code=FILTER(%MYTOKEN))');
    end;

    procedure QueryToken()
    var
        Q: Query "W Log Query";
    begin
        Q.SetFilter(Name, '%MYTOKEN');
    end;
}

query 50150 "W Log Query"
{
    elements
    {
        dataitem(Log; "W Log")
        {
            column(Name; Name) { }
        }
    }
}

codeunit 50130 "H Test"
{
    Subtype = Test;

    [Test]
    [HandlerFunctions('MsgHandler,NotAHandler,Missing')]
    procedure T()
    begin
        Message('hello');
    end;

    [MessageHandler]
    procedure MsgHandler(Msg: Text[1024])
    begin
    end;

    procedure NotAHandler(Msg: Text[1024])
    begin
    end;

    [HandlerFunctions('MsgHandler')]
    procedure NoTest()
    begin
    end;
}
"#;

    fn report(with_subscribers: bool) -> ProgramReport {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"69169169-0000-4000-8000-000000000691","name":"W691","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("Platform.al"), PLATFORM).unwrap();
        std::fs::write(dir.path().join("Calls.al"), CALLS).unwrap();
        if with_subscribers {
            std::fs::write(dir.path().join("Subs.al"), SUBSCRIBERS).unwrap();
        }
        let inputs = WorkspaceInputs::read(dir.path(), &Default::default());
        let (_ctx, report, _) = build_program_with_coverage(&inputs).unwrap();
        assert!(
            report.coverage.missing.is_empty(),
            "{:?}",
            report.coverage.missing
        );
        assert!(
            report.coverage.extra.is_empty(),
            "{:?}",
            report.coverage.extra
        );
        report
    }

    /// Each `kind` edge from routine `caller`: its routes' target names, with `true` for a
    /// route the call only may raise.
    fn routes_from(r: &ProgramReport, kind: EdgeKind, caller: &str) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = r
            .edges
            .iter()
            .filter(|ce| ce.edge.kind == kind && ce.edge.from.name_lc == caller)
            .flat_map(|ce| ce.edge.routes.iter())
            .map(|r| match &r.target {
                RouteTarget::Routine(id) => (
                    id.name_lc.to_string(),
                    r.conditions.contains(&Condition::MayRaise),
                ),
                other => (format!("{other:?}"), false),
            })
            .collect();
        out.sort();
        out
    }

    /// The card's `Round` fixture: `Round(x)` raises `GetDefaultRoundingPrecision` and gets a
    /// second edge to its publisher, under its own obligation, only while an app subscribes;
    /// `Round(x, 0.01)` raises nothing (probe P2).
    ///
    /// Discrimination (2026-12-19): having `ProgramGraph::subscribed_platform_publishers` return
    /// the event's publisher whether or not it is in `platform_event_subscribed` fails it (`no
    /// app subscribes: the call keeps its one catalog edge`); dropping the `arity == 1` check
    /// fails it (`routes_from(.., "goprecision").is_empty()`); restored, it passes.
    #[test]
    fn round_raises_its_event_only_with_one_argument_and_a_subscriber() {
        let r = report(true);
        assert_eq!(
            routes_from(&r, EdgeKind::PlatformEvent, "go"),
            [("getdefaultroundingprecision".to_string(), false)]
        );
        let e = r
            .edges
            .iter()
            .find(|ce| ce.edge.kind == EdgeKind::PlatformEvent)
            .unwrap();
        assert_eq!(e.obligation_kind(), ObligationKind::PlatformEvent);
        assert_eq!(e.edge.shape, DispatchShape::Multicast);
        assert!(routes_from(&r, EdgeKind::PlatformEvent, "goprecision").is_empty());
        let none = report(false);
        assert!(
            none.edges
                .iter()
                .all(|ce| ce.edge.kind != EdgeKind::PlatformEvent),
            "no app subscribes: the call keeps its one catalog edge"
        );
    }

    /// `SetFilter`'s filter events (probe P3): no edge for a literal with no `%` token, an
    /// edge to the field type's `Make*Filter` for a `%` token, and a may-raise edge for a filter
    /// text the site does not show. `MakeCodeFilter` has no subscriber: never a route.
    ///
    /// Discrimination (2026-12-19): making `filter_token` (the token rule `platform_events_raised`
    /// reads) always find a token fails it (`routes_from(.., "filterplain").is_empty()`); reading
    /// `FilterText::Unseen` as unconditional fails it (the `filterunseen` row: `false` for
    /// `true`); dropping the `closed_enum::unparen` in `platform_event_routes`' filter fails it
    /// (`routes_from(.., "filterparen").is_empty()`); restored, it passes.
    #[test]
    fn setfilter_raises_a_filter_event_for_a_token_or_an_unseen_text() {
        let r = report(true);
        assert!(routes_from(&r, EdgeKind::PlatformEvent, "filterplain").is_empty());
        // Review r1 (sol 2): a parenthesized literal is the literal, not an unseen text.
        assert!(routes_from(&r, EdgeKind::PlatformEvent, "filterparen").is_empty());
        assert_eq!(
            routes_from(&r, EdgeKind::PlatformEvent, "filtertoken"),
            [("maketextfilter".to_string(), false)]
        );
        assert_eq!(
            routes_from(&r, EdgeKind::PlatformEvent, "filterunseen"),
            [("maketextfilter".to_string(), true)]
        );
    }

    /// A test runs each handler its `HandlerFunctions` names that carries a handler attribute,
    /// in its own codeunit: `NotAHandler` (no `[MessageHandler]`) and `Missing` (no routine)
    /// bind nothing, and a routine that is no `[Test]` gets no edge.
    ///
    /// Discrimination (2026-12-19): dropping the `is_test_handler_attribute` check in
    /// `bound_test_handlers` fails it (`left: [("msghandler", false), ("notahandler", false)]`);
    /// restored, it passes.
    #[test]
    fn a_test_runs_only_the_handlers_its_attribute_binds() {
        let r = report(false);
        assert_eq!(
            routes_from(&r, EdgeKind::TestHandler, "t"),
            [("msghandler".to_string(), false)]
        );
        let e = r
            .edges
            .iter()
            .find(|ce| ce.edge.kind == EdgeKind::TestHandler)
            .unwrap();
        assert_eq!(e.obligation_kind(), ObligationKind::TestHandler);
        assert!(routes_from(&r, EdgeKind::TestHandler, "notest").is_empty());
    }

    /// Review r2 (Opus P2-2), the P4 raisers through the resolver: `Record.SetView` with
    /// `Name=FILTER(%MYTOKEN)` (a Text field, so `MakeTextFilter`, unconditional; with spaces
    /// too), the same view on the `Code` field (its own `MakeCodeFilter`, which nothing
    /// subscribes to: no route, so the field's NAME picked the event), and `Query.SetFilter`
    /// with a token (the column type is not looked up: `MayRaise`).
    ///
    /// Discrimination (2026-12-19): returning `None` for `FilterField::Named` in
    /// `platform_event_routes`' `field_type` fails it (`viewtoken`: `[("maketextfilter",
    /// true)]`, `MayRaise`); dropping `QueryInstance::setfilter` from `PLATFORM_EVENT_EDGES`
    /// fails it (the `querytoken` row: `left: []`); restored, it passes.
    #[test]
    fn setview_and_query_setfilter_raise_through_the_resolver() {
        let r = report(true);
        for view in ["viewtoken", "viewspaced"] {
            assert_eq!(
                routes_from(&r, EdgeKind::PlatformEvent, view),
                [("maketextfilter".to_string(), false)],
                "{view}"
            );
        }
        assert!(routes_from(&r, EdgeKind::PlatformEvent, "viewcodefield").is_empty());
        assert_eq!(
            routes_from(&r, EdgeKind::PlatformEvent, "querytoken"),
            [("maketextfilter".to_string(), true)]
        );
    }

    /// A workspace of `files` (with `PLATFORM`), its inputs kept alive by the returned dir.
    fn workspace_of(files: &[(&str, &str)]) -> (tempfile::TempDir, Arc<WorkspaceInputs>) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"69169169-0000-4000-8000-000000000692","name":"W692","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("Platform.al"), PLATFORM).unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let inputs = WorkspaceInputs::read(dir.path(), &Default::default());
        (dir, inputs)
    }

    /// The model's call edges of `kind` from each row named `from`, keyed by the row's own
    /// `HandlerFunctions` text: `(handler list, callee names)`.
    fn model_edges_by_row(
        inputs: &Arc<WorkspaceInputs>,
        kind: crate::program::model::taxonomy::DispatchKind,
        from: &str,
    ) -> Vec<(String, Vec<String>)> {
        let model = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
            inputs,
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("model");
        let routines = &model.workspace.routines;
        let mut out: Vec<(String, Vec<String>)> = routines
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == from)
            .map(|(ri, r)| {
                let list = r
                    .attributes_parsed
                    .iter()
                    .filter(|a| a.name.eq_fold_identifier("HandlerFunctions"))
                    .filter_map(|a| crate::program::attributes::string_arg(a, 0))
                    .collect::<Vec<_>>()
                    .join(",");
                let mut to: Vec<String> = model
                    .calls
                    .kept_edges()
                    .iter()
                    .filter(|e| e.dispatch_kind == kind && e.from_ix.get() == ri)
                    .filter_map(|e| e.one())
                    .filter_map(|t| routines.iter().find(|x| x.id == t))
                    .map(|x| x.name.clone())
                    .collect();
                to.sort();
                (list, to)
            })
            .collect();
        out.sort();
        out
    }

    /// Review r1 (sol 1): a test declared in two `#if` arms (one routine id) with different
    /// `HandlerFunctions`: each row runs only the handler ITS attribute names (`H1` writes X,
    /// `H2` writes Y; one handler per id would lose one write or run the other arm's).
    ///
    /// Discrimination (2026-12-19): keeping one `test_handler_edges` edge per test node (last
    /// wins) fails it (`left: [("H1", []), ("H2", ["H2"])]`); dropping the declaration line
    /// filter (`own`) in `Converter::test_handlers` fails it (`left: [("H1", ["H1", "H2"]),
    /// ("H2", ["H1", "H2"])]`); restored, it passes.
    #[test]
    fn each_if_arm_of_a_test_runs_its_own_handlers() {
        const SPLIT: &str = r#"codeunit 50131 "S Test"
{
    Subtype = Test;

#if A
    [Test]
    [HandlerFunctions('H1')]
    procedure T()
    begin
        Message('a');
    end;
#else
    [Test]
    [HandlerFunctions('H2')]
    procedure T()
    begin
        Message('b');
    end;
#endif

    [MessageHandler]
    procedure H1(Msg: Text[1024])
    begin
    end;

    [MessageHandler]
    procedure H2(Msg: Text[1024])
    begin
    end;
}
"#;
        let (_dir, inputs) = workspace_of(&[("Split.al", SPLIT)]);
        let (_ctx, report, _) = build_program_with_coverage(&inputs).unwrap();
        // Precondition: two declarations, one id, two handler edges (one per declaration).
        let handler_edges = report
            .edges
            .iter()
            .filter(|ce| ce.edge.kind == EdgeKind::TestHandler && ce.edge.from.name_lc == "t")
            .count();
        assert_eq!(handler_edges, 2, "precondition: one edge per declaration");
        assert_eq!(
            model_edges_by_row(
                &inputs,
                crate::program::model::taxonomy::DispatchKind::TestHandler,
                "T"
            ),
            [
                ("H1".to_string(), vec!["H1".to_string()]),
                ("H2".to_string(), vec!["H2".to_string()]),
            ]
        );
    }

    /// Review r2 (sol 3): both arms of `T` name `H`; `#if A` holds a `[MessageHandler] H(Msg)`,
    /// `#else` a writing `[ConfirmHandler] H(Q; var Reply)`. Each arm's row runs only its own
    /// `H` (told apart by their parameter counts), and no two model edges share a synthetic site.
    ///
    /// Discrimination (2026-12-19): dropping the declaration-line filter in
    /// `Converter::test_handlers` (so a row takes every edge of the name) fails it (`left: [[1,
    /// 2], [1, 2]]`); dropping the `@<line>` from the synthetic site fails it (`a synthetic site
    /// is shared`: `left: 1, right: 2`); restored, it passes.
    #[test]
    fn each_if_arm_runs_its_own_handler_of_one_name() {
        const SAME: &str = r#"codeunit 50133 "N Test"
{
    Subtype = Test;

#if A
    [Test]
    [HandlerFunctions('H')]
    procedure T()
    begin
        Message('a');
    end;

    [MessageHandler]
    procedure H(Msg: Text[1024])
    begin
    end;
#else
    [Test]
    [HandlerFunctions('H')]
    procedure T()
    begin
        if Confirm('b') then;
    end;

    [ConfirmHandler]
    procedure H(Question: Text[1024]; var Reply: Boolean)
    begin
        Reply := true;
    end;
#endif
}
"#;
        let (_dir, inputs) = workspace_of(&[("Same.al", SAME)]);
        let model = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
            &inputs,
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("model");
        let routines = &model.workspace.routines;
        let handler_edges: Vec<&crate::program::model::calls::CallEdge> = model
            .calls
            .kept_edges()
            .iter()
            .filter(|e| {
                e.dispatch_kind == crate::program::model::taxonomy::DispatchKind::TestHandler
            })
            .collect();
        // Per T row (in line order): the parameter counts of the handlers it runs.
        let mut rows: Vec<(u32, Vec<usize>)> = routines
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == "T")
            .map(|(ri, r)| {
                let mut params: Vec<usize> = handler_edges
                    .iter()
                    .filter(|e| e.from_ix.get() == ri)
                    .filter_map(|e| e.one())
                    .filter_map(|t| routines.iter().find(|x| x.id == t))
                    .map(|x| x.parameters.len())
                    .collect();
                params.sort_unstable();
                (r.declaration_start_line, params)
            })
            .collect();
        rows.sort();
        assert_eq!(
            rows.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(),
            [vec![1], vec![2]],
            "{rows:?}"
        );
        let mut sites: Vec<&str> = handler_edges
            .iter()
            .map(|e| e.callsite_id.as_str())
            .collect();
        let n = sites.len();
        sites.sort_unstable();
        sites.dedup();
        assert_eq!(sites.len(), n, "a synthetic site is shared: {sites:?}");
    }

    /// Review r1 (sol 2): a handler declared only in the other build of the test (`#if A` holds
    /// the test and a `[MessageHandler] BH`, `#else` a `[ConfirmHandler] BH`) is not bound: the
    /// test's edge reaches the one-parameter `BH` of its own build only.
    ///
    /// Discrimination (2026-12-19): dropping the `builds_may_meet` check in
    /// `bound_test_handlers` fails it (`only the handler of the test's own build`: `left: [1,
    /// 2], right: [1]`); restored, it passes.
    #[test]
    fn a_test_binds_no_handler_of_another_build() {
        const BUILDS: &str = r#"codeunit 50132 "B Test"
{
    Subtype = Test;

#if A
    [Test]
    [HandlerFunctions('BH')]
    procedure BT()
    begin
        Message('x');
    end;

    [MessageHandler]
    procedure BH(Msg: Text[1024])
    begin
    end;
#else
    [ConfirmHandler]
    procedure BH(Question: Text[1024]; var Reply: Boolean)
    begin
        Reply := true;
    end;
#endif
}
"#;
        let (_dir, inputs) = workspace_of(&[("Builds.al", BUILDS)]);
        let (_ctx, report, _) = build_program_with_coverage(&inputs).unwrap();
        let params: Vec<usize> = report
            .edges
            .iter()
            .filter(|ce| ce.edge.kind == EdgeKind::TestHandler && ce.edge.from.name_lc == "bt")
            .flat_map(|ce| ce.edge.routes.iter())
            .filter_map(|r| match &r.target {
                RouteTarget::Routine(id) => Some(id.params_count),
                _ => None,
            })
            .collect();
        assert_eq!(params, [1], "only the handler of the test's own build");
    }

    /// Review r1 (sol 4, Opus P3-1): a table's own `SetFilter(Field: Text; Pattern: Text)` that
    /// may take `L.SetFilter(Name, '%MYTOKEN')` beside the platform's: the call is a call site
    /// AND a record operation, and the subscriber gets ONE model edge, conditional (the platform
    /// raises the event only when its reading binds).
    ///
    /// Discrimination (2026-12-19): dropping the `platform_events_flattened` skips in the
    /// record-operation loops of `program_calls::convert` fails it (the count row: `left: 2,
    /// right: 1`); passing `false` for `setfilter_procedure_may_bind` fails it (`left: Resolved,
    /// right: Maybe`); restored, it passes.
    #[test]
    fn a_setfilter_with_two_readings_raises_once_and_conditionally() {
        const TWO: &str = r#"table 50140 "TP Log"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; Code) { } }

    procedure SetFilter(Field: Text; Pattern: Text)
    begin
    end;
}

codeunit 50141 "TP Calls"
{
    procedure Both()
    var
        L: Record "TP Log";
    begin
        L.SetFilter(Name, '%MYTOKEN');
    end;
}
"#;
        let (_dir, inputs) = workspace_of(&[("Two.al", TWO), ("Subs.al", SUBSCRIBERS)]);
        let model = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
            &inputs,
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("model");
        let both = model
            .workspace
            .routines
            .iter()
            .position(|r| r.name == "Both")
            .expect("Both");
        let row = &model.workspace.routines[both];
        assert!(
            row.call_sites
                .iter()
                .any(|c| c.callee_text.eq_ignore_ascii_case("L.SetFilter"))
                && row.record_operations.iter().any(|o| o.op == "SetFilter"),
            "precondition: both readings kept (a call site and a record operation)"
        );
        let raised: Vec<&crate::program::model::calls::CallEdge> = model
            .calls
            .kept_edges()
            .iter()
            .filter(|e| {
                e.dispatch_kind == crate::program::model::taxonomy::DispatchKind::PlatformEvent
                    && e.from_ix.get() == both
            })
            .collect();
        assert_eq!(raised.len(), 1, "{raised:#?}");
        assert_eq!(
            raised[0].resolution,
            crate::program::model::taxonomy::Resolution::Maybe
        );
    }

    /// ENG-828: every page run form carries its parts' triggers as model edges of
    /// the run site, while the run itself keeps naming the page it runs; an
    /// ambiguous part's candidates (two `#if` pages of one name) may not run.
    #[test]
    fn a_page_run_reaches_its_parts_triggers_in_the_model() {
        const PARTS: &str = r#"table 50150 "PT Row"
{
    LookupPageId = "PT L1";
    fields
    {
        field(1; K; Integer) { }
    }
}

page 50152 "PT Host"
{
    layout
    {
        area(Content)
        {
            part(Lines; "PT Part")
            {
            }
            part(Either; "PT Amb")
            {
            }
        }
    }
}

page 50153 "PT Part"
{
    trigger OnOpenPage()
    begin
    end;
}

#if ALT
page 50156 "PT Amb"
{
    trigger OnClosePage()
    begin
    end;
}
#else
page 50157 "PT Amb"
{
    trigger OnClosePage()
    begin
    end;
}
#endif

page 50154 "PT L1"
{
    SourceTable = "PT Row";
    layout
    {
        area(Content)
        {
            part(Lines; "PT Part")
            {
            }
        }
    }
}

codeunit 50155 "PT Calls"
{
    procedure StaticRun()
    begin
        Page.Run(Page::"PT Host");
    end;

    procedure TypedRun()
    var
        P: Page "PT Host";
    begin
        P.RunModal();
    end;

    procedure LookupRun()
    var
        R: Record "PT Row";
    begin
        Page.Run(0, R);
    end;
}
"#;
        let (_dir, inputs) = workspace_of(&[("Parts.al", PARTS)]);
        let model = crate::program::model::program_calls::assemble_and_resolve_workspace_program(
            &inputs,
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("model");
        let routines = &model.workspace.routines;
        let trigger_of = |number: i64, name: &str| -> String {
            routines
                .iter()
                .find(|r| r.object_number == number && r.name.eq_fold_identifier(name))
                .unwrap_or_else(|| panic!("{number}::{name}"))
                .id
                .clone()
        };
        let part_open = trigger_of(50153, "OnOpenPage");
        let amb = [
            trigger_of(50156, "OnClosePage"),
            trigger_of(50157, "OnClosePage"),
        ];
        // Per caller: (edges to the part's OnOpenPage, their `fires`), and the
        // ambiguous candidates' edges with theirs.
        let of = |caller: &str| {
            let ix = routines
                .iter()
                .position(|r| r.name == caller)
                .unwrap_or_else(|| panic!("{caller}"));
            model
                .calls
                .all_edges()
                .expect("a single-app model keeps every edge")
                .iter()
                .filter(|e| e.from_ix.get() == ix)
                .collect::<Vec<_>>()
        };
        use crate::engine::l4::combined_graph::TriggerFires;
        for caller in ["StaticRun", "TypedRun"] {
            let edges = of(caller);
            let to_part: Vec<_> = edges
                .iter()
                .filter(|e| e.one() == Some(part_open.as_str()))
                .collect();
            assert_eq!(to_part.len(), 1, "{caller}: {edges:#?}");
            assert_eq!(to_part[0].fires, None, "{caller}: a plain part runs");
            for a in &amb {
                let e = edges
                    .iter()
                    .find(|e| e.one() == Some(a.as_str()))
                    .unwrap_or_else(|| panic!("{caller} -> {a}: {edges:#?}"));
                assert_eq!(
                    e.fires,
                    Some(TriggerFires::Maybe),
                    "{caller}: a candidate may not"
                );
            }
            // The run itself still names the host (no trigger: the empty-run shape).
            assert!(
                edges
                    .iter()
                    .any(|e| e.one().is_none() && e.external_type_ref.is_some()),
                "{caller}: the host run kept: {edges:#?}"
            );
        }
        let lookup = of("LookupRun");
        assert_eq!(
            lookup
                .iter()
                .filter(|e| e.one() == Some(part_open.as_str()))
                .count(),
            1,
            "the lookup page's part: {lookup:#?}"
        );
    }
}
