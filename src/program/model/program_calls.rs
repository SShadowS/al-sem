//! B3 Phase A: the production call resolution of `alsem analyze`'s detectors.
//! [`attach_program_calls`] converts the program engine's call-site edges into
//! the model's `ResolvedCalls` and returns the model with them; it started
//! (Task 1) as a read-only join census ([`adapter_census_for_workspace`]).
//!
//! The conversion needs every model call site paired with exactly one program
//! edge. This module does the pairing and counts what does not pair, by
//! reason.
//!
//! # Join keys (#160 steps 10 + 11a)
//!
//! - **Site**: [`crate::program::site_key::SiteIx`] = `(FileIx, expression
//!   index)`. The program side is `ClassifiedEdge::site`, stamped by the
//!   resolver; the model side is `(ModelRoutine::file, ModelRoutine::site_exprs)`,
//!   recorded by the body walk. Both name the same IR expression. The file
//!   table is keyed by app and path, so two apps' `src/Main.al` never meet.
//!   Every accepted pair's two spans (0-based rows, BYTE columns) are compared
//!   by a debug assertion.
//! - **Callee check**: `callee_fp(PCallSite.callee_text)` must equal the
//!   program site's `callee_fingerprint`.
//! - **Caller check**: the model routine's node (`RowNodes::node_of`) must be
//!   the program edge's caller (#160 step 11b §4.2): the key already paired one
//!   expression, and an expression belongs to exactly one declaration.
//! - **Callee routine** (J2): `RowNodes::j2_row`, recorded at assembly.
//! - Only the program sites of callers the model holds are read
//!   ([`join_reads`]: a primary routine, or one in the demand the model was
//!   built from).
//!
//! # Reasons
//!
//! Per L3 call site: `matched`, or unmatched as `no_program_site` (no program
//! edge at that key), `shape_mismatch` (the program sees a record op or
//! `Commit` there), `callee_fp_mismatch`, `caller_mismatch`.
//!
//! Per program call-site edge that no L3 call site took:
//! - a record op (`EdgeKind::ImplicitTrigger`) whose operation can fire a
//!   table trigger (the resolver's `fires` stamp, `can_fire_trigger`):
//!   `implicit_trigger_matched` when an `ModelRecordOperation` sits at the same
//!   key, else `implicit_trigger_unmatched`;
//! - any other record op, or a `Commit`: `operation_site` (no L3 call
//!   analogue; L3 keeps these as operation sites, code map A6);
//! - a call or run with an L3 operation site at the same key:
//!   `op_shape_mismatch` (L3 says record op, the program says call; until
//!   engine-switch S3.5 the bare implicit-`Rec` op).
//!   No L3 call site is involved, but the adapter takes implicit-trigger
//!   edges from the program, so these would get none;
//! - otherwise `program_only_site`.
//!
//! Per L3 operation site (not `error-call`, which is also a call site) with no
//! program edge at its key: `l3_op_no_program_site_trigger` for a
//! trigger-capable record op (insert/modify/delete/validate/rename), else
//! `l3_op_no_program_site_other`. `l3_record_operations` and
//! `l3_operation_sites` are the L3 totals.
//!
//! `operation_site` and the two implicit-trigger reasons are expected; they
//! are not call-site join misses.
//!
//! # The adapter (B3 Phase A, Task 3)
//!
//! `resolved_calls_from_program` builds L3's `ResolvedCalls` from the
//! program engine's edges, so detectors can run on the program engine's
//! resolution without changing. Stage 1: resolution only. It follows code
//! map B7 row by row:
//!
//! - **Dispatch kind** comes from the L2 callee shape (`Bare` → `Direct`,
//!   `Member` → `Method`, `ObjectRun` → the run kind), never from L3's
//!   resolver. Exceptions that keep L3's shape: an interface edge is
//!   `Interface`, a builtin is `Builtin`, a dynamic edge is `Dynamic`, and
//!   `CuVar.Run()` landing on a codeunit's `OnRun` is `CodeunitRun`.
//! - **Workspace callee**: `to` = the routine `RowNodes::j2_row` records for
//!   the target node (J2), `Resolved`; bindings upgraded with
//!   that routine's parameters, as `upgrade_bindings` does.
//! - **Dependency callee** (a routine or ABI symbol outside the workspace
//!   app), `ObjectNotInGraph`, an ABI-collapsed overload, or a member decline
//!   (absent, arity, visibility, ambiguity) on a receiver outside the
//!   workspace: to-less `ExternalTarget` (`Opaque` for a run),
//!   `external_type_ref` from the program object node (or, with no node,
//!   from the L2 receiver type / run target; `None` for an opaque run into a
//!   workspace object). Bindings: stage 2 (`upgrade_dependency_bindings`,
//!   Task 6) upgrades an exact dependency callee's bindings with its
//!   `var`-ness from `DeclSurface` (source dependency) or
//!   `AbiParams::Complete` (symbol-only); `Missing`/`CollapsedUntrusted`,
//!   every other dependency shape, and stage 1 leave them
//!   `"unresolved-callee"`. A dependency
//!   callee never gets a `to`: L3's combined graph holds workspace routines
//!   only. For an OBJECT receiver L3 says `ExternalTarget` too; for a RECORD
//!   receiver (a dependency table procedure) L3 says
//!   `Unknown(RecordTableProcedure)` ("unresolved-call"), so the uncertainty
//!   kind and the confidence cap change. Counted apart
//!   (`adapter_external_record_receiver` / `_object_receiver` / `_other`).
//! - **Interface**: one `Interface`+`Maybe` edge per workspace implementer,
//!   sorted by `to`, `dispatch_meta` on the first (built from L3's symbol
//!   table: the program edge has no interface name); none → one
//!   `Unknown(InterfaceNoImpl)` edge. Dependency routes are dropped and
//!   counted; a workspace implementer with no L3 routine sends the whole site
//!   to the L3 fallback.
//! - **Ambiguous overload**: to-less `Ambiguous`, `candidates` = workspace L3
//!   ids. **Dynamic**: to-less `Dynamic`. **Other unknowns**: [`map_unknown`].
//! - **Implicit triggers**, keyed by `ModelRecordOperation.id`: one edge per
//!   workspace trigger route. The program's fan-out lists every trigger of
//!   the name on the table and its extensions, without the site rules, so
//!   the adapter applies them (`RunTrigger = false` fires nothing; a
//!   `Validate` fires only its field's `OnValidate`). Since engine-switch S9.1
//!   nothing compares them with L3's own trigger logic any more.
//!
//! **No fallback to L3** (engine-switch S3.1, S3.5; controller rulings 1-2
//! as they stood before). An L3 call site the program engine gave no usable
//! edge gets one `Unknown(NoProgramSite)` edge. A trigger-capable record op
//! with no matched program `ImplicitTrigger` edge gets no edge, and is counted
//! in `adapter_l3_trigger_ops`. Since S3.5 the program engine classifies
//! bare implicit-receiver ops as record ops too, so both counts should be 0.
//!
//! **Order** is the legacy resolver's: call sites in routine order, then the
//! trigger edges in routine/op order (`edge_order_is_call_sites_then_triggers`).

use std::collections::{BTreeMap, HashMap, HashSet};

use al_syntax::IdentifierFoldExt;
use serde::Serialize;

use super::calls::{
    BackgroundStart, BindingState, CallEdge, CallTarget, DispatchMeta, ExternalTypeRef, OpenChoice,
    ResolvedCalls, StartedCodeunit, UnknownReason as ModelReason, UpgradedBinding,
    initial_binding_state, mark_bindings_ambiguous, object_run_dispatch_kind, upgrade_bindings,
    upgrade_bindings_with,
};
use super::ix::RoutineIx;
use super::taxonomy::{DispatchKind, Resolution};
use super::workspace::{
    AssemblyNeeds, ModelEntities, ModelRecordOperation, ModelRoutine, NamesVary,
};
use crate::program::body::features::{LoopCondition, PCallSite, PCallee};
use crate::program::graph::{InterfaceBinding, ProgramGraph};
use crate::program::node::{AppRef, ObjKey, ObjectNodeId, RoutineNodeId};
use crate::program::node_extract::{AbiParams, ObjectNode};
use crate::program::resolve::decl_surface::DeclSurface;
use crate::program::resolve::edge::{
    CanonicalSpan, Condition, DispatchShape, EdgeKind, Evidence, Route, RouteTarget,
    SetCompleteness, UnknownReason as PReason, callee_fp,
};
use crate::program::resolve::full::{
    ClassifiedEdge, ObligationKind, ProgramContext, ProgramReport, can_fire_trigger,
};
use crate::program::resolved::{EdgeView, ProgramMeta, ProgramScope, ResolvedProgram};
use crate::snapshot::TrustTier;
use al_syntax::ir::ObjectKind;

/// Exact site key: `(unit, start line, start col, end line, end col)`.
type SiteKey = (String, u32, u32, u32, u32);

/// One site that did not pair, with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnmatchedSite {
    pub reason: &'static str,
    pub unit: String,
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
    /// The callee text (model side); empty on the program side (the key join
    /// reads no source text, #160 §4.3 step 5).
    pub text: String,
}

/// Matched and unmatched site counts by reason (see the module doc).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SiteCensus {
    /// L3 call sites (`ModelRoutine::call_sites`) over the workspace.
    pub l3_call_sites: usize,
    /// Program call-site edges the join reads (`ObligationId::CallSite`): the
    /// primary app's, and in a cross-app model those of the dependency callers
    /// the model holds (`join_reads`).
    pub program_sites: usize,
    pub matched: usize,
    pub no_program_site: usize,
    pub program_only_site: usize,
    pub callee_fp_mismatch: usize,
    pub caller_mismatch: usize,
    /// An L3 call site where the program sees a record op or `Commit`.
    pub shape_mismatch: usize,
    /// An L3 operation site where the program sees a call or run.
    pub op_shape_mismatch: usize,
    pub operation_site: usize,
    pub implicit_trigger_matched: usize,
    pub implicit_trigger_unmatched: usize,
    /// Program edges sharing a site key with an earlier one (only the first
    /// joins). The name (from the former span join) is kept for the census's
    /// continuity.
    pub duplicate_program_span: usize,
    /// Model sites sharing a site key with an earlier site of the same category
    /// (call site, record op, operation site); a record op and its own
    /// operation site share one key by design and are not counted. Each is
    /// still classified (so two call sites can count `matched` against one
    /// program edge). The name is kept for the census's continuity.
    pub duplicate_l3_span: usize,
    /// L3 record operations (`ModelRoutine::record_operations`).
    pub l3_record_operations: usize,
    /// L3 operation sites other than `error-call` (record ops, locks, commits).
    /// `error-call` sites are also call sites and are counted there.
    pub l3_operation_sites: usize,
    /// L3 trigger-capable record ops (Insert/Modify/Delete/Validate/Rename)
    /// with no program edge at their key.
    pub l3_op_no_program_site_trigger: usize,
    /// Any other L3 operation site (non-trigger record op, lock, commit) with
    /// no program edge at its key.
    pub l3_op_no_program_site_other: usize,
    /// Adapter counts (the adapter's conversion); always 0 from the join's
    /// census alone.
    ///
    /// L3 call sites whose edges came from the program engine.
    pub adapter_program_sites: usize,
    /// L3 call sites the program engine gave no usable edge for: every
    /// unmatched site plus `adapter_callee_outside_l3`. Since engine-switch
    /// S3.1 each gets one `Unknown(NoProgramSite)` edge (it used to fall back to
    /// L3's own resolver). The name is kept for the census's continuity.
    pub adapter_l3_fallback_sites: usize,
    /// Matched call sites whose workspace callee has no L3 routine (no
    /// `RowNodes::j2_row` entry); counted in `adapter_l3_fallback_sites`.
    pub adapter_callee_outside_l3: usize,
    /// L3 record ops whose trigger edges came from the program engine.
    pub adapter_program_trigger_ops: usize,
    /// Trigger-capable L3 record ops (Insert/Modify/Delete/Validate/Rename)
    /// with no matched program `ImplicitTrigger` edge. They get no edge. Until
    /// engine-switch S3.5 they kept L3's own trigger logic (controller ruling
    /// 1); the name is kept for the census's continuity.
    pub adapter_l3_trigger_ops: usize,
    /// Routes the adapter loses: a trigger or ambiguous-overload route that
    /// names no routine (unresolved), or a workspace routine with no L3
    /// routine. Dependency routes are kept since engine-switch S3.2
    /// (interface), S3.6 (trigger, ambiguous overload); see the counters below.
    pub adapter_routes_dropped: usize,
    /// Trigger routes into a dependency table (S3.6): recorded in
    /// `ResolvedCalls::external_targets` under the operation's id, no edge.
    pub adapter_trigger_dependency_routes: usize,
    /// ENG-691: platform-event subscribers outside the model (a dependency's, in a model
    /// without its body): no edge, not a loss.
    pub adapter_platform_event_dependency_routes: usize,
    /// Ambiguous-overload candidates in a dependency (S3.6): recorded in
    /// `ResolvedCalls::external_targets` under the call site's id. The edge
    /// keeps the workspace candidates only, or becomes an external call when
    /// every candidate is in a dependency.
    pub adapter_ambiguous_dependency_candidates: usize,
    /// Dependency implementer objects an interface site reaches (S3.2): one
    /// to-less `ExternalTarget` edge each.
    pub adapter_interface_dependency_impls: usize,
    /// Program trigger routes the model's own record operation says cannot fire
    /// (`RunTrigger = false`, or another field's `OnValidate`). Since engine-switch
    /// S3.4 the program resolver applies these rules itself, so this is an
    /// agreement check (expected 0) and nothing is filtered here.
    pub adapter_trigger_routes_filtered: usize,
    /// Call/run edges with more than one route outside an interface or
    /// ambiguous shape. Since engine-switch S3.6 they convert as an ambiguous
    /// candidate set (every route); they used to keep the first route only.
    /// ENG-708: a two-reading edge is counted apart ([`Self::adapter_two_reading_sites`]).
    pub adapter_multi_route_sites: usize,
    /// ENG-708: two-reading edges (ENG-707's `mark_two_readings`: a procedure beside the platform
    /// method, or ENG-659's pairs, every route not firing by default). They convert as an
    /// ambiguous candidate set by design, so they are no loss.
    pub adapter_two_reading_sites: usize,
    /// ENG-708: the platform method's route of a two-reading edge, which the model has no
    /// candidate for (only routines are): the reading stays on the program edge (the call graph,
    /// `alsem graph`, graphify); not a loss.
    pub adapter_two_reading_platform_routes: usize,
    /// Call/run edges with no route at all.
    pub adapter_empty_route_sites: usize,
    /// `ExternalTarget` call edges by the L2 receiver type. A record
    /// receiver's (a dependency table procedure) is `RecordTableProcedure`
    /// ("unresolved-call") in L3, so these change the confidence cap; an
    /// object receiver's is `ExternalTarget` in L3 too. `other`: bare calls
    /// and receivers of any other type.
    pub adapter_external_record_receiver: usize,
    pub adapter_external_object_receiver: usize,
    pub adapter_external_other: usize,
    /// Member declines (absent, arity, visibility, ambiguity) on a receiver
    /// outside the workspace, mapped to `ExternalTarget`/`Opaque` rather
    /// than `MemberNotFound`/`Ambiguous`.
    pub adapter_external_member_decline: usize,
    /// Runs (`Page.Run(Page::X)`, `PageVar.Run()`) of a WORKSPACE object with
    /// no entry trigger: `Opaque` with no external type.
    pub adapter_workspace_run_no_entry: usize,
    /// Stage 2 (`upgrade_dependency_bindings`): call sites into a dependency
    /// routine where at least one binding actually changed (from
    /// `"unresolved-callee"` to `"resolved"`), by where the callee's
    /// `var`-ness came from: a source dependency's declaration
    /// (`DeclSurface`), or a symbol-only routine's `AbiParams::Complete`. A
    /// site whose record arguments all sit past the callee's parameters
    /// (e.g. `Page.Run(Page::X, Rec)` into an `OnOpenPage()`) is not counted.
    pub adapter_dep_bindings_source: usize,
    pub adapter_dep_bindings_symbol: usize,
    /// Call sites into a dependency routine whose parameters are
    /// `AbiParams::Missing` / `CollapsedUntrusted`, with an
    /// `"unresolved-callee"` binding within the routine's arity: left
    /// unchanged, because the var-ness is not trusted.
    pub adapter_dep_bindings_missing: usize,
    pub adapter_dep_bindings_collapsed: usize,
    /// Call sites whose dependency route names no routine at all (the
    /// placeholder ABI key of a run into a dependency object with no entry
    /// trigger) and that have an `"unresolved-callee"` binding: unchanged.
    pub adapter_dep_bindings_no_routine: usize,
    /// Every site counted under a reason other than `matched`,
    /// `operation_site` and `implicit_trigger_matched`, sorted.
    pub unmatched: Vec<UnmatchedSite>,
}

impl SiteCensus {
    /// The non-zero counters that mean a site or route the program engine
    /// resolved did not reach the converted calls whole (engine-switch S3.6,
    /// the site and route accounting gate). Empty when nothing was lost: every
    /// site joined, nothing fell back, no route was cut or dropped.
    /// Dependency routes kept as `external_targets` are not losses.
    pub fn losses(&self) -> Vec<(&'static str, usize)> {
        [
            ("no_program_site", self.no_program_site),
            ("program_only_site", self.program_only_site),
            ("callee_fp_mismatch", self.callee_fp_mismatch),
            ("caller_mismatch", self.caller_mismatch),
            ("shape_mismatch", self.shape_mismatch),
            ("op_shape_mismatch", self.op_shape_mismatch),
            (
                "implicit_trigger_unmatched",
                self.implicit_trigger_unmatched,
            ),
            ("duplicate_program_span", self.duplicate_program_span),
            ("duplicate_l3_span", self.duplicate_l3_span),
            (
                "l3_op_no_program_site_trigger",
                self.l3_op_no_program_site_trigger,
            ),
            (
                "l3_op_no_program_site_other",
                self.l3_op_no_program_site_other,
            ),
            ("adapter_l3_fallback_sites", self.adapter_l3_fallback_sites),
            ("adapter_callee_outside_l3", self.adapter_callee_outside_l3),
            ("adapter_l3_trigger_ops", self.adapter_l3_trigger_ops),
            ("adapter_routes_dropped", self.adapter_routes_dropped),
            (
                "adapter_trigger_routes_filtered",
                self.adapter_trigger_routes_filtered,
            ),
            ("adapter_multi_route_sites", self.adapter_multi_route_sites),
            ("adapter_empty_route_sites", self.adapter_empty_route_sites),
        ]
        .into_iter()
        .filter(|&(_, n)| n > 0)
        .collect()
    }
}

/// The separator of a dataset operation's id: `<call site id>/dataset<n>`
/// (B6, `Converter::dataset_operations`).
const DATASET_OP: &str = "/dataset";

/// ENG-06: the open edge of record operation `op` whose table is not known
/// (`SiteFacts::record_table_unresolved`, an undecided `FieldRef.Validate`):
/// a to-less `ImplicitTrigger` edge, `Unknown(RecordTableUnresolved)`, keyed by
/// the operation. It names no trigger; the combined graph reads it as the
/// `record-table-unresolved` uncertainty, so no answer through it is a `no`.
/// `site` is where coverage lists it: the operation's own id (`…/opN`), or for
/// a `FieldRef.Validate` its call site (`…/csN`), so the stable-id projection
/// (`coverage::stable_site`) maps its routine prefix.
fn open_record_edge(
    ix: RoutineIx,
    r: &ModelRoutine,
    op: &ModelRecordOperation,
    site: &str,
) -> CallEdge {
    let mut e = CallEdge::base(ix, &r.id, site, &op.id);
    e.dispatch_kind = DispatchKind::ImplicitTrigger;
    e.resolution =
        Resolution::Unknown(crate::program::model::calls::UnknownReason::RecordTableUnresolved);
    e
}

/// ENG-482: mark each `Truncate` whose table has a loaded `OnBeforeDeleteEvent` /
/// `OnAfterDeleteEvent` subscriber ([`ModelRecordOperation::delete_events_subscribed`]).
/// "Loaded subscriber" as `Delete`'s table events read it: a platform publisher of the
/// event on the table in the program graph (`build::inject_platform_event_publishers`).
/// Measured on BC 28.4 (ENG-479 probe r1): BC refuses such a `Truncate` with an error.
fn mark_delete_events_subscribed(ws: &mut ModelEntities, graph: &ProgramGraph) {
    use crate::program::resolve::event::PublisherKind;
    let subscribed: HashSet<String> = graph
        .routines
        .iter()
        .filter(|r| {
            r.publisher_kind == Some(PublisherKind::Platform)
                && r.id.object.kind == al_syntax::ir::ObjectKind::Table
                && matches!(
                    r.id.name_lc.as_str(),
                    "onbeforedeleteevent" | "onafterdeleteevent"
                )
        })
        .filter_map(|r| match &r.id.object.key {
            crate::program::node::ObjKey::Id(n) => Some(crate::engine::ids::encode_table_id(
                &graph.apps.resolve(r.id.object.app).guid,
                *n,
            )),
            crate::program::node::ObjKey::Name(_) => None,
        })
        .collect();
    // Written for every operation, even with no subscriber: never a stale `true`.
    for r in &mut ws.routines {
        for op in &mut r.record_operations {
            op.delete_events_subscribed = op.op == "Truncate"
                && op
                    .table_id
                    .as_deref()
                    .is_some_and(|t| subscribed.contains(t));
        }
    }
}

/// ENG-464 (sol review10): the Tenant Media insert a `Media` / `MediaSet` import at
/// call site `cs` performs (`member_catalog::builtin_imports_media`), anchored at the
/// site (id `{call site}/media`). Measured on BC 28.4 (`tests/bc-probes/eng232-p1`,
/// RESULTS.tsv Wtx08, Run12): the import opens a write transaction, so a checked
/// `Codeunit.Run` after it fails. The row is the system table's, whatever the record
/// (as the Record Link writes, ENG-479), so it is known not temporary.
fn media_import_operation(cs: &PCallSite) -> ModelRecordOperation {
    ModelRecordOperation {
        id: format!(
            "{}{}",
            cs.id,
            crate::program::model::workspace::MEDIA_IMPORT_OP_SUFFIX
        ),
        op: "Insert".to_string(),
        record_variable_name: match &cs.callee {
            PCallee::Member { receiver, .. } => receiver.clone(),
            _ => String::new(),
        },
        record_variable_id: None,
        table_id: Some(crate::engine::ids::encode_table_id(
            crate::program::model::platform_natives::SYSTEM_APP,
            crate::record_ops::TENANT_MEDIA_TABLE_NUMBER,
        )),
        temp_state: crate::program::model::workspace::OpTemp::new(Some(
            crate::program::body::scope::ts_known(false),
        )),
        field_arguments: None,
        source_anchor: cs.source_anchor.clone(),
        loop_stack: cs.loop_stack.clone(),
        field_argument_infos: None,
        in_until_condition: cs.in_until(),
        // No "ok" Boolean of its own to discard: the import returns a Guid (`ImportStream`) or
        // nothing (`ImportFile`) and writes a fresh media id, so it never fails as an `Insert`
        // on an existing key. A bare import statement is no G20 implicit error.
        in_statement_position: false,
        run_trigger: None,
        modify_all_field: None,
        transfer_fields_source: None,
        receiver_is_record_ref: false,
        flow_field_reads: Vec::new(),
        dataset_reason: Some(format!(
            "{} imports into table \"Tenant Media\"",
            cs.callee_text
        )),
        delete_events_subscribed: false,
        declared_temporary: None,
    }
}

/// The call site whose object run performs the dataset operation `op_id`;
/// `None` for any other record operation.
#[must_use]
pub(crate) fn dataset_op_callsite(op_id: &str) -> Option<&str> {
    let (site, n) = op_id.rsplit_once(DATASET_OP)?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(site)
}

/// The span of a model anchor, its unit spelled as the model spells it (the
/// `ws:` prefix dropped): an unmatched site's location, and the model side of
/// the span debug assertion.
fn model_key(a: &crate::program::body::features::PAnchor) -> SiteKey {
    let unit = a
        .source_unit_id
        .strip_prefix("ws:")
        .unwrap_or(&a.source_unit_id);
    (
        unit.to_string(),
        a.start_line,
        a.start_column,
        a.end_line,
        a.end_column,
    )
}

/// The span of a program site, its unit the virtual path (spelled as a model
/// unit by the caller, [`model_unit`]).
fn program_key(s: &crate::program::resolve::edge::CanonicalSpan) -> SiteKey {
    (
        s.unit.to_string(),
        s.start.line,
        s.start.col,
        s.end.line,
        s.end.col,
    )
}

/// The model's source-unit spelling of program file `path` in `app` (engine-switch
/// S7.3): a primary-app file is its virtual path (the `ws:` prefix dropped, as the
/// span keys drop it); a dependency file is `dep:<guid>:<path>`, as the cross-app
/// model spells it.
pub(crate) fn model_unit(graph: &ProgramGraph, primary: AppRef, app: AppRef, path: &str) -> String {
    if app == primary {
        path.to_string()
    } else {
        format!("dep:{}:{path}", graph.apps.resolve(app).guid)
    }
}

/// The apps whose routines the model holds: the primary app, and in a cross-app
/// model (S7.2) every dependency.
pub(crate) fn model_apps(
    graph: &ProgramGraph,
    primary: AppRef,
    ws: &ModelEntities,
) -> HashSet<AppRef> {
    let guids: HashSet<String> = ws
        .routines
        .iter()
        .map(|r| r.app_guid.to_ascii_lowercase())
        .collect();
    let mut apps: HashSet<AppRef> = graph
        .objects
        .iter()
        .map(|o| o.id.app)
        .filter(|a| guids.contains(&graph.apps.resolve(*a).guid.to_ascii_lowercase()))
        .collect();
    apps.insert(primary);
    apps
}

/// #160 §4.5 (10A-2): whether the join reads the program sites of caller `from`
/// (of a model app): a primary routine, a routine in the demand the model was
/// built from, or any routine when it was built without demand. The predicate
/// `demanded_population` applies to the same node ids.
pub(crate) fn caller_held(
    from: &RoutineNodeId,
    primary: AppRef,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> bool {
    from.object.app == primary || demand.is_none_or(|d| d.contains(from))
}

/// The program call-site edges the join reads (§4.3 step 1, §4.5): a caller of
/// a model app (`apps`, [`model_apps`]) that [`caller_held`] admits, in
/// `view.all_edges()` order.
pub(crate) fn join_reads<'a>(
    view: EdgeView<'a>,
    apps: &HashSet<AppRef>,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> impl Iterator<Item = &'a ClassifiedEdge> {
    let primary = view.primary_app_ref;
    view.all_edges().filter(move |ce| {
        ce.obligation_kind() == ObligationKind::CallSite
            && apps.contains(&ce.edge.from.object.app)
            && caller_held(&ce.edge.from, primary, demand)
    })
}

/// The census plus the pairs it found, for the adapter.
struct Join<'a> {
    census: SiteCensus,
    /// Matched L3 call sites: `(routine index, call-site index)` → edge.
    calls: HashMap<(usize, usize), &'a ClassifiedEdge>,
    /// L3 record ops with a program `ImplicitTrigger` edge at their key
    /// (the census's `implicit_trigger_matched`): `(routine index, op
    /// index)` → edge.
    ops: HashMap<(usize, usize), &'a ClassifiedEdge>,
    /// ENG-691: L3 record ops whose program `ImplicitTrigger` edge does not fire (`SetFilter`):
    /// kept apart from [`Self::ops`] (which carries trigger semantics) so only a platform event
    /// the op raises is flattened from it.
    quiet_ops: HashMap<(usize, usize), &'a ClassifiedEdge>,
}

/// The production join (#160 step 10): [`key_join`] over the rows and their
/// `RowNodes`, under the demand the model was built from (`None`: built without
/// demand).
fn join<'a>(
    view: EdgeView<'a>,
    ctx: &ProgramContext,
    rows: &crate::program::model::workspace::ModelRows,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> Join<'a> {
    key_join(view, ctx, &rows.workspace, &rows.row_nodes, demand)
}

/// The adapter, stage 1: L3's `ResolvedCalls` built from the program
/// engine's call-site edges (code map B7; see the module doc), plus the
/// census with its `adapter_*` counts. `view` must come from
/// `resolve_full_program_with(ctx)` (`ProgramReport::edge_view`, or a
/// `ProgramBody::edge_view` of the same build); `rows` is the model of the same
/// workspace, assembled without demand. Nothing here mutates `rows`.
///
/// `upgrade_dependency_bindings` (stage 2): upgrade the bindings of a call
/// into a dependency routine with that routine's parameter `var`-ness, as
/// for a workspace callee. Production passes `true`; tests pass `false` to see
/// stage 1 alone. Demand-blind: correct only on rows assembled without demand
/// (single-app); the cross-app attach passes its demand to [`adapter`].
#[must_use]
pub(crate) fn resolved_calls_from_program(
    view: EdgeView<'_>,
    ctx: &ProgramContext,
    rows: &crate::program::model::workspace::ModelRows,
    upgrade_dependency_bindings: bool,
) -> (ResolvedCalls, SiteCensus) {
    let (calls, census, _) = adapter(view, ctx, rows, upgrade_dependency_bindings, None, None);
    (calls, census)
}

/// #160 steps 10 + 11a (§4.3, §4.5, §4.7, §4.8): [`resolved_calls_from_program`]
/// under the demand the model was built from (`None`: built without demand).
#[must_use]
#[cfg(test)]
pub(crate) fn resolved_calls_from_rows(
    view: EdgeView<'_>,
    ctx: &ProgramContext,
    rows: &crate::program::model::workspace::ModelRows,
    upgrade_dependency_bindings: bool,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> (ResolvedCalls, SiteCensus) {
    let (calls, census, _) = adapter(view, ctx, rows, upgrade_dependency_bindings, None, demand);
    (calls, census)
}

/// The join's census alone (no conversion, no `adapter_*` counts), under
/// `demand` (see [`resolved_calls_from_rows`]).
#[must_use]
#[cfg(test)]
pub(crate) fn site_census_rows(
    view: EdgeView<'_>,
    ctx: &ProgramContext,
    rows: &crate::program::model::workspace::ModelRows,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> SiteCensus {
    join(view, ctx, rows, demand).census
}

/// The rows that an expression of their own page or report surely calls, with the triggers, and what the
/// other expressions call, that may run before it (ENG-1283).
fn surely_shown(
    graph: &ProgramGraph,
    rows: &crate::program::model::workspace::ModelRows,
    callers: &crate::program::expression_calls::ExpressionCallers,
) -> BTreeMap<String, super::calls::Shown> {
    use crate::program::resolve::event::is_platform_page_event;
    use crate::program::resolve::reads::GraphReads;
    let of_node = || {
        let routines = rows.workspace.routines.iter();
        routines.zip(rows.row_nodes.node_of.iter().map(Option::as_ref))
    };
    let mut ids: Option<HashMap<&RoutineNodeId, Vec<&str>>> = None;
    let mut far = None;
    let mut out = BTreeMap::new();
    for (r, call) in of_node().filter_map(|(r, n)| Some((r, callers.sure_call(n?)?))) {
        let ids = ids.get_or_insert_with(|| {
            let mut ids: HashMap<&RoutineNodeId, Vec<&str>> = HashMap::new();
            for (r, n) in of_node() {
                if let Some(n) = n {
                    ids.entry(n).or_default().push(&r.id);
                }
            }
            ids
        });
        let mut shown = super::calls::Shown {
            missing_app: call.missing_app,
            ..Default::default()
        };
        for id in &call.objects {
            (shown.objects).insert(crate::program::model::model_object_id(graph, id));
            // Symbols list no trigger. A call to the base has no target while that isn't known (ENG-1201).
            shown.unread |= (graph.object(id))
                .is_none_or(|o| o.tier == TrustTier::SymbolOnly || o.base_name_is_shared());
            let is_report = matches!(id.kind, ObjectKind::Report | ObjectKind::ReportExtension);
            let may_run_before = crate::program::expression_calls::may_run_before;
            let triggers = GraphReads::routines_of(graph, id)
                .filter(|t| t.is_trigger && may_run_before(is_report, &t.id.name_lc));
            let triggers =
                triggers.flat_map(|t| std::iter::once(&t.id).chain(graph.declarations_of(&t.id)));
            // The order between two fields or columns wasn't measured.
            let expressions = callers.rows_of(id).flat_map(|(called, _)| called);
            for before in triggers.chain(expressions) {
                match ids.get(before) {
                    Some(rows) => shown.before.extend(rows.iter().map(|r| (*r).to_string())),
                    None => shown.unread = true,
                }
            }
        }
        shown.before.remove(&r.id);
        // A subscriber in a dependency is in the model only where the workspace's code leads to it. One to a
        // page's name that two pages have is there without its page.
        let far = far.get_or_insert_with(|| {
            let mut once = HashSet::new();
            let pages = graph
                .objects
                .iter()
                .filter(|o| o.id.kind == ObjectKind::Page);
            let twice: HashSet<String> = (pages.map(|o| o.name.fold_identifier()))
                .filter(|name| !once.insert(name.clone()))
                .collect();
            (graph.routines.iter())
                .flat_map(|s| s.event_subscribers.iter().map(move |e| (s, e)))
                .filter(|(s, e)| {
                    !ids.contains_key(&s.id) || twice.contains(&e.publisher_name.fold_identifier())
                })
                .map(|(_, e)| e)
                .filter(|e| {
                    *e.publisher_object_type == *"page"
                        && is_platform_page_event(&e.event_name)
                        && crate::program::expression_calls::may_run_before(false, &e.event_name)
                })
                .collect::<Vec<_>>()
        });
        shown.unread |= far.iter().any(|e| {
            let pages = call.objects.iter().filter(|o| o.kind == ObjectKind::Page);
            pages.filter_map(|o| graph.object(o)).any(|o| {
                o.name.eq_fold_identifier(&e.publisher_name)
                    || e.publisher_id.is_some() && o.declared_id == e.publisher_id
            })
        });
        out.insert(r.id.clone(), shown);
    }
    out
}

/// The production step that points the detectors at the program engine's
/// calls: run the adapter (dependency bindings upgraded), build the event graph
/// from the program engine's subscriptions (S4.2), drop the program model, and
/// return the model with both. `alsem analyze` and
/// [`assemble_and_resolve_workspace_program`] both use it, so a test cannot
/// drift from the production path.
///
/// The program is the build the rows were assembled from: its body is consumed
/// (dropped here, after the adapter), and its meta is handed back. The meta's
/// `FreshCoverage` puts its dependency-ledger warnings on the model (#91), and its
/// input set gives the model's workspace diagnostics, with
/// `coverage.files_without_object` (#160 §4.2.4).
pub fn attach_program_calls(
    rows: crate::program::model::workspace::ModelRows,
    program: ResolvedProgram,
) -> (crate::program::model::workspace::Model, ProgramMeta) {
    let (model, meta, _census) = attach_program_calls_with(rows, program, None, None, None, None);
    (model, meta)
}

/// `ResolvedCalls::shared_bases` (ENG-1201).
fn shared_bases(
    graph: &crate::program::graph::ProgramGraph,
) -> std::collections::BTreeMap<String, String> {
    (graph.objects.iter())
        .filter(|o| o.base_name_is_shared())
        .map(|o| {
            (
                super::model_object_id(graph, &o.id),
                shared_base_words(graph, o),
            )
        })
        .collect()
}

/// [`super::calls::PlatformSites::enum_is_shared`] (ENG-1303).
fn shared_enums(graph: &ProgramGraph) -> crate::fxhash::FxHashSet<Box<str>> {
    use crate::program::resolve::arg_dispatch::BUILTIN_OPTION_TYPES;
    let mut first: HashMap<String, &ObjectNodeId> = HashMap::new();
    let mut shared = crate::fxhash::FxHashSet::default();
    for o in graph
        .objects
        .iter()
        .filter(|o| o.id.kind == ObjectKind::Enum)
    {
        let name = o.name.fold_identifier();
        let rival = first.get(&name).is_some_and(|id| **id != o.id);
        if rival || BUILTIN_OPTION_TYPES.contains(&name.as_str()) {
            shared.insert(Box::from(name.as_str()));
        }
        first.entry(name).or_insert(&o.id);
    }
    shared
}

/// ENG-1201: `extension`, whose base's name doesn't say one object, with the objects it may extend and
/// the app of each.
pub(crate) fn shared_base_words(
    graph: &crate::program::graph::ProgramGraph,
    extension: &crate::program::node_extract::ObjectNode,
) -> String {
    let words = |o: &crate::program::node_extract::ObjectNode| {
        let kind = crate::program::body::ir_walk::ir_object_type(&o.id.kind).unwrap_or("Object");
        let number = o.declared_id.map_or_else(String::new, |n| format!("{n} "));
        let app = &graph.apps.resolve(o.id.app).name;
        // `kind` is one of our fixed words ("TableExtension"), no identifier: no identifier fold.
        format!("{} {number}\"{}\" ({app})", kind.to_lowercase(), o.name)
    };
    let rivals: Vec<String> = (extension.rivals().iter())
        .filter_map(|id| graph.object(id))
        .map(words)
        .collect();
    // One that the extension's app can't see, or that has the name in some builds only.
    let other = match rivals.len() {
        1 => " or an object of that name that is not loaded",
        _ => "",
    };
    format!(
        "{} may extend {}{other}",
        words(extension),
        rivals.join(" or ")
    )
}

/// [`attach_program_calls`] for a cross-app model (engine-switch S7.3): `abi_rows`
/// joins a symbol-only dependency routine to its model row. Also returns the
/// adapter's census (#160 §5.2: the cross-app loss gate reads it through this,
/// the production path). `demand` (#160 §4.5, 10A-2): the demand the model was
/// built from; the join reads only the program sites of the callers it holds.
/// `kept` is a session's row cache ([`configured_regions`]). `read`: what a build that
/// freed its dependency trees read of them first; `None` reads it here.
fn attach_program_calls_with(
    mut rows: crate::program::model::workspace::ModelRows,
    program: ResolvedProgram,
    abi_rows: Option<&crate::program::model::workspace::AbiRowIds>,
    demand: Option<&crate::program::resolve::demand::Demand>,
    kept: Option<&mut crate::program::model::row_cache::RowCache>,
    read: Option<TreeReads>,
) -> (
    crate::program::model::workspace::Model,
    ProgramMeta,
    SiteCensus,
) {
    use crate::engine::perf_trace as pt;
    let (configured, callers, table_events) = match read {
        Some(r) => (Some(r.configured), Some(r.callers), r.table_events),
        None => (None, None, None),
    };
    let (mut calls, census, dataset_ops) = {
        let _s = pt::span("b3", "b3.adapter");
        let body = program.body();
        let routines = demand.map(|d| &d.routines);
        adapter(body.edge_view(), &body.ctx, &rows, true, abi_rows, routines)
    };
    // ENG-1186, ENG-1201: also while they do.
    let varying: HashMap<&ObjectNodeId, NamesVary> = (program.body().ctx.graph().objects.iter())
        .filter(|o| o.base_varies())
        .map(|o| match o.base_name_is_shared() {
            true => (&o.id, NamesVary::BaseName),
            false => (&o.id, NamesVary::Base),
        })
        .collect();
    if !varying.is_empty() {
        let nodes = &rows.row_nodes.node_of;
        for (r, n) in rows.workspace.routines.iter_mut().zip(nodes) {
            let base = n.as_ref().and_then(|n| varying.get(&n.object).copied());
            r.names_vary = base.or(r.names_vary);
        }
    }
    calls.shared_bases = std::sync::Arc::new(shared_bases(program.body().ctx.graph()));
    let shared_enums = shared_enums(program.body().ctx.graph());
    // ENG-1091: while the rows still know their nodes, as below.
    let callers_left_out: HashSet<String> = demand.map_or_else(HashSet::new, |d| {
        let rows = rows.workspace.routines.iter().zip(&rows.row_nodes.node_of);
        rows.filter(|(_, n)| n.as_ref().is_some_and(|n| d.callers_left_out.contains(n)))
            .map(|(r, _)| r.id.clone())
            .collect()
    });
    // ENG-762: the configured-dispatch regions, and the rows that stand for a matched routine
    // (`row_nodes` ends below).
    let (regions, catalog) =
        configured.unwrap_or_else(|| configured_regions(&program.body().ctx, kept));
    let configured_rows: Vec<(usize, RoutineNodeId)> = rows
        .row_nodes
        .node_of
        .iter()
        .enumerate()
        .filter_map(|(ri, n)| Some((ri, n.as_ref().filter(|n| regions.contains_key(*n))?.clone())))
        .collect();
    // ENG-312: while the rows still know their nodes.
    let callers = callers.unwrap_or_else(|| program.body().ctx.expression_callers());
    calls.expression_called = {
        let ctx = &program.body().ctx;
        let nodes = &rows.row_nodes.node_of;
        let called = rows.workspace.routines.iter().zip(nodes).filter(|(_, n)| {
            n.as_ref()
                .and_then(|n| crate::program::resolve::reads::GraphReads::routine(ctx.graph(), n))
                .is_some_and(|n| callers.may_call(n))
        });
        std::sync::Arc::new(called.map(|(r, _)| r.id.clone()).collect())
    };
    calls.surely_shown =
        std::sync::Arc::new(surely_shown(program.body().ctx.graph(), &rows, &callers));
    let snap = program.body().ctx.snapshot();
    let graph = program.body().ctx.graph();
    let all_loaded = || {
        let app = graph.apps.find(&snap.workspace_app);
        app.is_some_and(|a| graph.topology.closure_complete(a))
    };
    calls.dependencies_left_out = (program.meta().scope() == ProgramScope::Workspace
        || !all_loaded())
        && snap
            .apps
            .iter()
            .any(|u| u.id == snap.workspace_app && !u.declared_deps.is_empty());
    calls.needed_app_loaded =
        (graph.apps.find(&snap.workspace_app)).is_some_and(|a| graph.topology.closure(a).len() > 1);
    // Engine-switch S4.2: the detector event graph, from the same program build;
    // each row's node is `row_nodes.node_of` (#160 step 11b §4.2).
    let mut events = {
        let _s = pt::span("b3", "b3.events");
        crate::program::model::events::program_event_graph(
            &program.body().ctx,
            &rows.workspace,
            &rows.row_nodes,
            rows.table_events,
            table_events,
        )
    };
    events.graph.expression_runs = callers.runs();
    if crate::engine::census::enabled() {
        crate::census_hook::mark("census.program");
        program.census();
        // #160 §4.13, §4.10: the build-local `RowNodes`, and the collision census.
        rows.row_nodes
            .census()
            .emit("program.row_nodes", crate::engine::census::Kind::Shallow);
        crate::program::model::workspace::collision_census(&rows.workspace, &rows.row_nodes).emit();
        census_site_exprs(&rows.workspace)
            .emit("model.site_exprs", crate::engine::census::Kind::Exact);
    }
    // #160 §4.13: `RowNodes` and the rows' site keys are build-local (assembly ->
    // attach): only the join and the census read them, so they end here.
    drop(rows.row_nodes);
    for r in &mut rows.workspace.routines {
        r.file = None;
        r.site_exprs = crate::program::site_key::SiteExprs::default();
    }
    // B6: the platform's dataset operations join their call site's row, after
    // the operations written in code (no site key: the site keys end above).
    // ENG-12: they join after the FlowField pass, which then reads them (a
    // call result's `CalcFields`, a shadowed `this.G.FindFirst()`).
    let mut appended: HashMap<usize, usize> = HashMap::new();
    for (ri, ops) in dataset_ops.ops {
        let r = &mut rows.workspace.routines[ri];
        appended.entry(ri).or_insert(r.record_operations.len());
        r.record_operations.extend(ops);
    }
    for (ri, loop_id, op_id) in dataset_ops.while_ops {
        let loops = &mut rows.workspace.routines[ri].loops;
        if let Some(l) = loops.iter_mut().find(|l| l.id == loop_id) {
            l.condition_ops.push(op_id);
        }
    }
    // ENG-482: after the append, so a call result's `Truncate` is marked too.
    mark_delete_events_subscribed(&mut rows.workspace, program.body().ctx.graph());
    // ENG-218: each app's visibility; kept on the model for ENG-163's
    // declared references (sol r12).
    let table_scope = std::sync::Arc::new(crate::program::model::symbol_table::TableScope::of(
        program.body().ctx.graph(),
    ));
    crate::program::model::flow_fields::attach_appended_flow_field_reads(
        &mut rows.workspace,
        &appended,
        // ENG-218: the table names they read bind as the record types did.
        &table_scope,
    );
    for (ri, ci) in dataset_ops.may_fail_sites {
        rows.workspace.routines[ri].call_sites[ci].start_may_fail = true;
    }
    for (ri, ci) in dataset_ops.write_txn_query_sites {
        rows.workspace.routines[ri].call_sites[ci].write_txn_query = true;
    }
    for (ri, ci) in dataset_ops.unmodelled_write_txn_sites {
        rows.workspace.routines[ri].call_sites[ci].unmodelled_write_txn = true;
    }
    for (ri, ci) in dataset_ops.unmodelled_table_write_sites {
        rows.workspace.routines[ri].call_sites[ci]
            .rare
            .get_or_insert_with(Default::default)
            .unmodelled_table_write = true;
    }
    super::call_raises::mark(
        &mut rows.workspace,
        &dataset_ops.raise_sites,
        calls
            .all_edges()
            .expect("the adapter keeps every caller's edges"),
        &calls.expression_called,
    );
    super::call_raises::mark_runs(
        &mut rows.workspace,
        calls
            .all_edges()
            .expect("the adapter keeps every caller's edges"),
        &callers.divides(program.body().ctx.graph()),
    );
    for (ri, ci, mark) in dataset_ops.consistent_sites {
        rows.workspace.routines[ri].call_sites[ci]
            .rare
            .get_or_insert_with(Default::default)
            .consistent = Some(mark);
    }
    for (ri, ci, kind) in dataset_ops.own_run_sites {
        rows.workspace.routines[ri].call_sites[ci]
            .rare
            .get_or_insert_with(Default::default)
            .own_run = Some(kind);
    }
    for (ri, ci) in dataset_ops.checked_run_sites {
        rows.workspace.routines[ri].call_sites[ci].checked_run = true;
    }
    for (ri, ci) in dataset_ops.try_call_sites {
        rows.workspace.routines[ri].call_sites[ci].try_call = true;
    }
    for (ri, ci) in dataset_ops.own_procedure_sites {
        rows.workspace.routines[ri].call_sites[ci].runs_own_procedure = true;
    }
    // The pages that block a user's record operation, from the graph (the
    // sited graph's page lifecycle reads the same function).
    let page_ui_blocked = {
        let graph = program.body().ctx.graph();
        crate::program::page_ui::page_ui_blocks(graph, !events.graph.lost_code.files.is_empty())
            .into_iter()
            .map(|(id, b)| (crate::program::model::model_object_id(graph, &id), b))
            .collect()
    };
    // ENG-163: the apps that turn implicit `with` off, for an in-place fill of
    // the declared references (`Model::declared`).
    let no_implicit_with_apps = std::sync::Arc::new(
        program
            .body()
            .ctx
            .snapshot()
            .apps
            .iter()
            .filter(|u| u.compilation.no_implicit_with)
            .map(|u| u.id.guid.to_ascii_lowercase())
            .collect::<std::collections::HashSet<String>>(),
    );
    let friended_apps =
        crate::program::build::apps_granting_internals(program.body().ctx.snapshot());
    // ENG-762: after the dataset operations joined their rows, so theirs are keyed too.
    calls.configured = std::sync::Arc::new(configured_sites_of(
        &rows.workspace,
        &regions,
        configured_rows,
        catalog,
    ));
    let (meta, body) = program.into_parts();
    body.release();
    let mut workspace_diagnostics =
        crate::engine::gate::workspace_diagnostics::compute_workspace_diagnostics(
            &meta.inputs,
            Some(&meta.coverage.files_without_object),
        );
    // ENG-1237: silence about such an object is not "nothing found".
    workspace_diagnostics.extend(
        (events.graph.lost_code.cut_headers(None).iter())
            .map(|at| crate::engine::gate::workspace_diagnostics::cut_header(at)),
    );
    // #160 §4.1.4: everything retained from here on is post-attach.
    pt::mark_phase_start("post_attach");
    let mut resolved = crate::program::model::workspace::Model {
        workspace: rows.workspace,
        root_classifications: rows.root_classifications,
        primary_app: rows.primary_app,
        infra_diagnostics: rows.infra_diagnostics,
        roots_config_gaps: rows.roots_config_gaps,
        workspace_diagnostics,
        dependency_diagnostics: meta.coverage.dependency_diagnostics(),
        dependency_package_not_loaded: meta.coverage.a_package_not_loaded(),
        friended_apps,
        declared: std::sync::OnceLock::new(),
        no_implicit_with_apps,
        table_scope: Some(table_scope),
        calls: std::sync::Arc::new(calls),
        events: std::sync::Arc::new(events),
        page_ui_blocked,
    };
    // ENG-163: a view that declared them holds the declared references in
    // `Model::declared`, never on the rows.
    if rows.declared_refs {
        resolved.take_declared_rows();
    }
    // The three whole-model final passes, each its own span (context-server
    // design r4 §12 stage 1: they gate stage 4's per-revision cost).
    // Intent evidence §4.2: rules built at assembly settle here.
    {
        let _s = pt::span("attach", "attach.settle_rules");
        crate::program::model::workspace::settle_rules(&mut resolved);
    }
    {
        let _s = pt::span("attach", "attach.copied_params");
        open_handovers_to_copies(&mut resolved);
    }
    // ENG-1303: after the sites are made anew just above.
    std::sync::Arc::get_mut(&mut std::sync::Arc::make_mut(&mut resolved.calls).platform_sites)
        .expect("nobody else holds the sites yet")
        .set_shared_enums(shared_enums);
    // A `local` event raised only with temporary records makes its subscribers'
    // same-named `var` parameters temporary (engine-switch S8).
    {
        let _s = pt::span("attach", "attach.event_param_temps");
        crate::program::model::event_param_temp::prove_event_param_temps(
            &mut resolved,
            &callers_left_out,
        );
    }
    {
        let _s = pt::span("attach", "attach.temporary_table_events");
        drop_events_of_temporary_params(&mut resolved, &callers_left_out);
    }
    // The last writer: after every pass that appends or derives an operation's temp state
    // (ENG-30, sol r8).
    crate::program::model::workspace::clear_opaque_operation_temps(&mut resolved.workspace);
    if crate::engine::census::enabled() {
        crate::census_hook::mark("census.model");
        census_model(&resolved);
    }
    // Every final model, in every debug build (each test, and the `alsem` the CLI tests run):
    // a routine opaque to names binds nothing and knows no operation's temp state (ENG-30).
    // `cdo` builds have no debug assertions;
    // `eng14_cdo_untrusted_census` checks CDO.
    #[cfg(debug_assertions)]
    {
        let (_, bad) = crate::program::model::workspace::opaque_binding_violations(&resolved);
        assert!(bad.is_empty(), "opaque routines with bindings: {bad:?}");
    }
    (resolved, meta, census)
}

/// ENG-1227: a record that isn't surely a stored one goes to a parameter that some `#if` build takes as a
/// copy ([`CopiedInSomeBuilds`]): what the callee does to the database then depends on the build. So that
/// one handover loses its certain target, in the forms every reader knows: a call becomes one whose
/// overload the build chooses, a table event's edge the same, beside an operation that is open. An event is
/// opened at the call that raises it. What the callee surely does beside its writes on that record is lost
/// for this one call.
///
/// [`CopiedInSomeBuilds`]: crate::program::model::workspace::CopiedInSomeBuilds
fn open_handovers_to_copies(resolved: &mut crate::program::model::workspace::Model) {
    use super::calls::{OpenChoice, PlatformSites};
    use crate::program::body::features::PTempState;
    let stored = |t: Option<&PTempState>| t.and_then(PTempState::known_value) == Some(false);
    // Per routine its copied parameters, and whether even a stored record handed to it leaves it open.
    let mut copies: HashMap<&str, Vec<(u32, bool)>> = HashMap::new();
    let routines = &resolved.workspace.routines;
    for r in routines {
        for p in r.parameters.iter().filter(|p| p.copied.is_set()) {
            copies.entry(&r.id).or_default().push((p.index, false));
        }
    }
    if copies.is_empty() {
        return;
    }
    let rows = super::projection::RowsOfId::build(routines);
    let mut raised: Vec<(&str, (u32, bool))> = Vec::new();
    let graph = &resolved.events.graph;
    for ev in &graph.events {
        let Some(publisher) = ev.publisher_routine_id.as_deref() else {
            continue;
        };
        for e in graph.edges.iter().filter(|e| e.event_id == ev.id) {
            for &(i, _) in copies
                .get(e.subscriber_routine_id.as_str())
                .into_iter()
                .flatten()
            {
                for (&p, &s) in rows.rows(publisher).iter().flat_map(|p| {
                    rows.rows(&e.subscriber_routine_id)
                        .iter()
                        .map(move |s| (p, s))
                }) {
                    let (p, s) = (&routines[p.get()], &routines[s.get()]);
                    let Some(pp) =
                        crate::engine::l4::summary_runner::event_publisher_param(p, s, i)
                    else {
                        continue;
                    };
                    let state = (p.record_variables.iter())
                        .find(|v| v.is_parameter && v.parameter_index == Some(pp.index))
                        .map(|v| &v.temp_state);
                    if !stored(state) {
                        let callers_own = state.is_some_and(|t| t.kind == "parameter-dependent");
                        raised.push((publisher, (pp.index, !callers_own)));
                    }
                }
            }
        }
    }
    for (publisher, param) in raised {
        copies.entry(publisher).or_default().push(param);
    }
    let edges = (resolved.calls.all_edges()).expect("before the cross-app cut");
    let mut opened: Vec<(usize, String)> = Vec::new();
    for (ix, e) in edges.iter().enumerate() {
        let to = match &e.target {
            CallTarget::One(to) => to,
            // Open already.
            CallTarget::OneOf { .. } | CallTarget::NotKnown => continue,
        };
        let Some(params) = copies.get(to.as_str()) else {
            continue;
        };
        let r = &routines[e.from_ix.get()];
        let open = match e.dispatch_kind {
            DispatchKind::TableEvent => {
                let op = r.record_operations.iter().find(|o| o.id == e.operation_id);
                !stored(op.and_then(|o| o.temp_state.get(r)))
            }
            // The platform's own events and a test's handlers: no record of `r` is handed over.
            DispatchKind::PlatformEvent | DispatchKind::TestHandler => false,
            _ => {
                let site = r.call_sites.iter().find(|c| c.id == e.callsite_id);
                let state = |i| site.and_then(|c| c.source_temp_state_for(i));
                (params.iter()).any(|&(i, always)| always || !stored(state(i)))
            }
        };
        if open {
            opened.push((ix, to.clone()));
        }
    }
    if opened.is_empty() {
        return;
    }
    // An operation that is open for a reason of its own stays so whatever its subscribers do.
    let own_open: HashSet<(usize, &str)> = (edges.iter())
        .filter(|e| {
            use crate::program::model::calls::UnknownReason::RecordTableUnresolved;
            e.resolution == Resolution::Unknown(RecordTableUnresolved)
        })
        .map(|e| (e.from_ix.get(), e.operation_id.as_str()))
        .collect();
    let mut pairs = Vec::new();
    let mut open_operations = Vec::new();
    let mut subscribers: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut seen: HashSet<(usize, &str)> = HashSet::new();
    for (ix, to) in &opened {
        let e = &edges[*ix];
        pairs.push((e.from.clone(), to.clone()));
        if e.dispatch_kind != DispatchKind::TableEvent
            || own_open.contains(&(e.from_ix.get(), &e.operation_id))
        {
            continue;
        }
        let of_op = subscribers.entry(e.operation_id.clone()).or_default();
        of_op.push(to.clone());
        if seen.insert((e.from_ix.get(), &e.operation_id)) {
            let r = &routines[e.from_ix.get()];
            let op = r.record_operations.iter().find(|o| o.id == e.operation_id);
            open_operations.extend(op.map(|op| open_record_edge(e.from_ix, r, op, &op.id)));
        }
    }
    let calls = std::sync::Arc::make_mut(&mut resolved.calls);
    let mut kept = Vec::with_capacity(calls.kept_edges().len());
    let mut opened = opened.into_iter().peekable();
    for (ix, mut e) in std::mem::take(calls.edges_mut()).into_iter().enumerate() {
        let Some((_, to)) = opened.next_if(|(at, _)| *at == ix) else {
            kept.push(e);
            continue;
        };
        e.target = CallTarget::OneOf {
            ids: vec![to],
            why: OpenChoice::OverloadByBuild,
        };
        // It names who may run. That unread code may run there, its operation's own open edge says.
        if e.dispatch_kind == DispatchKind::TableEvent {
            kept.push(e);
            continue;
        }
        e.resolution = Resolution::Ambiguous;
        // As `Converter::interface` makes an implementer the build chooses.
        if e.dispatch_kind == DispatchKind::Interface {
            e.dispatch_kind = DispatchKind::Method;
        }
        for b in (calls.upgraded_bindings.get_mut(&e.callsite_id))
            .into_iter()
            .flatten()
            .filter(|b| b.binding_resolution != "non-record-arg")
        {
            b.binding_resolution = "ambiguous".to_string();
        }
        kept.push(e);
    }
    kept.extend(open_operations);
    let sites = PlatformSites::of(&kept).with_opened(pairs, subscribers, &kept);
    calls.platform_sites = std::sync::Arc::new(sites);
    *calls.edges_mut() = kept;
}

/// ENG-1092: a subscriber that starts with `if Rec.IsTemporary() then exit` runs nothing for an operation
/// on a `local` procedure's `var` parameter that every caller hands a temporary record: that edge goes, as
/// [`Adapter::table_event_edges`] makes none for an operation it knows is temporary. The keyword
/// `temporary` alone proves nothing, so any doubt about a caller keeps the edge.
fn drop_events_of_temporary_params(
    resolved: &mut crate::program::model::workspace::Model,
    callers_left_out: &HashSet<String>,
) {
    use crate::program::table_event_guard::{EntryExits, Leaves};
    let dead: HashSet<(usize, String, String)> = {
        let routines = &resolved.workspace.routines;
        let rows = super::projection::RowsOfId::build(routines);
        // The parameter an edge's operation works on, when that decides whether the subscriber runs.
        let asked: Vec<_> = resolved
            .calls
            .all_edges()
            .expect("before the cross-app cut")
            .iter()
            .filter(|e| e.dispatch_kind == DispatchKind::TableEvent)
            .filter_map(|e| {
                let r = &routines[e.from_ix.get()];
                if r.kind != "procedure" || r.widest_access() != Some("local") {
                    return None;
                }
                let to = match &e.target {
                    CallTarget::One(to) => to.as_str(),
                    // A table event's edge names its one subscriber.
                    CallTarget::OneOf { .. } | CallTarget::NotKnown => return None,
                };
                let mut ops = r.record_operations.iter();
                let state = ops.find(|o| o.id == e.operation_id)?.temp_state.get(r)?;
                let i = (state.kind == "parameter-dependent").then_some(state.parameter_index?)?;
                let subscribers = rows.rows(to);
                let exits = subscribers.iter().all(|s| {
                    let exits = routines[s.get()].table_event_exits;
                    match exits.leaves_for(EntryExits::TEMPORARY_REC) {
                        Leaves::Surely => true,
                        // The edge stays, marked by `RaiseContext::undecided`.
                        Leaves::Maybe | Leaves::No => false,
                    }
                });
                (exits && !subscribers.is_empty()).then_some((e, (r.id.as_str(), i), to))
            })
            .collect();
        if asked.is_empty() {
            return;
        }
        let temporary = crate::engine::l5::pending_writes::always_handed_temporary(
            resolved,
            &asked.iter().map(|&(_, p, _)| p).collect(),
            callers_left_out,
        );
        asked
            .into_iter()
            .filter(|(_, p, _)| temporary.contains(p))
            .map(|(e, _, to)| (e.from_ix.get(), e.operation_id.clone(), to.to_string()))
            .collect()
    };
    if dead.is_empty() {
        return;
    }
    let calls = std::sync::Arc::make_mut(&mut resolved.calls);
    calls.temporary_operations =
        std::sync::Arc::new(dead.iter().map(|(_, op, _)| op.clone()).collect());
    calls.drop_edges(|e| {
        e.dispatch_kind == DispatchKind::TableEvent
            && match &e.target {
                CallTarget::One(to) => {
                    dead.contains(&(e.from_ix.get(), e.operation_id.clone(), to.clone()))
                }
                // A table event's edge names its one subscriber.
                CallTarget::OneOf { .. } | CallTarget::NotKnown => false,
            }
    });
}

/// ENG-762: the configured-dispatch regions (the impact graph's catalog) of this build. The
/// workspace's unit is read in every build, so an edit of a dispatcher there counts at once.
/// The dependencies' regions are a function of their packages: a session's row cache, which a
/// package change drops, keeps them from the build that parsed the trees, because a later
/// `--low-mem` revision holds none. An `OnDemand` build with nothing kept parses them; a
/// `Summary` build (single-app) has the workspace alone.
fn configured_regions(
    ctx: &ProgramContext,
    kept: Option<&mut crate::program::model::row_cache::RowCache>,
) -> crate::program::impact_graph::configured_dispatch::Extracted {
    use crate::program::impact_graph::configured_dispatch::{CATALOG, Status, extract};
    let of = |units: &[crate::snapshot::ParsedUnit]| {
        extract(CATALOG, ctx.graph(), &units.iter().collect::<Vec<_>>())
    };
    let dependencies = || {
        if ctx.profile().dependency_bodies == crate::program::profile::DependencyBodies::OnDemand {
            ctx.ensure_dep_bodies();
        }
        of(ctx.dep_bodies().unwrap_or(&[]))
    };
    let (mut regions, mut catalog) = of(ctx.parsed());
    let (dep_regions, dep_catalog) = match kept {
        Some(cache) => cache.configured.get_or_insert_with(dependencies).clone(),
        None => dependencies(),
    };
    regions.extend(dep_regions);
    // An entry's app is one unit, the workspace's or a dependency's.
    for (status, dep) in catalog.entries.iter_mut().zip(dep_catalog.entries) {
        if *status == Status::NotLoaded {
            *status = dep;
        }
    }
    (regions, catalog)
}

/// What the attach reads of the dependency trees, read before the model's rows are made: a
/// one-shot build frees each tree once it has the file's rows
/// ([`ProgramContext::take_dep_bodies`]). A reader of the trees that runs after the rows
/// belongs here.
struct TreeReads {
    configured: crate::program::impact_graph::configured_dispatch::Extracted,
    callers: crate::program::expression_calls::ExpressionCallers,
    table_events: Option<crate::program::model::table_events::TableEventInventory>,
}

impl TreeReads {
    fn of(ctx: &ProgramContext, table_events: bool) -> Self {
        TreeReads {
            configured: configured_regions(ctx, None),
            callers: ctx.expression_callers(),
            table_events: table_events.then(|| {
                let index = crate::program::resolve::index::SubscriberIndex::build(ctx.graph());
                crate::program::model::table_events::build(ctx, &index)
            }),
        }
    }
}

/// ENG-762: the configured sites of `rows` (row index, its node, which `regions` holds), by
/// `configured_dispatch::configured_sites`, the decider the impact graph labels with, from where
/// each site starts. Each is keyed by its id: a call site (and the call's own operation), a
/// record or `FieldRef` operation, any other operation (`Commit`, `Error`, ...).
fn configured_sites_of(
    ws: &ModelEntities,
    regions: &HashMap<RoutineNodeId, crate::program::impact_graph::configured_dispatch::Region>,
    rows: Vec<(usize, RoutineNodeId)>,
    catalog: crate::program::impact_graph::configured_dispatch::CatalogReport,
) -> super::calls::ConfiguredSites {
    use crate::program::impact_graph::configured_dispatch::{SiteKey, configured_sites};
    let mut out = super::calls::ConfiguredSites {
        catalog,
        ..Default::default()
    };
    for (ri, node) in rows {
        let r = &ws.routines[ri];
        if let Some(region) = regions.get(&node) {
            out.regions.insert(r.id.clone(), region.clone());
        }
        let calls = r.call_sites.iter().flat_map(|cs| {
            let at = cs.source_anchor.start();
            [
                (SiteKey::Call(cs.id.clone()), at),
                (SiteKey::Operation(cs.operation_id.clone()), at),
            ]
        });
        let ops = r
            .effect_operations()
            .map(|op| (SiteKey::Operation(op.id.clone()), op.source_anchor.start()));
        let others = r
            .operation_sites
            .iter()
            .map(|o| (SiteKey::Operation(o.id.clone()), o.source_anchor.start()));
        let keyed = configured_sites(
            regions,
            calls
                .chain(ops)
                .chain(others)
                .map(|(k, at)| (node.clone(), k, at)),
        );
        for ((_, k), (entry, arm)) in keyed {
            out.sites
                .entry(r.id.clone())
                .or_default()
                .insert(k, (entry, arm.label.as_str().into()));
        }
    }
    out
}

/// #160 §4.1.5: the `model` bucket, shallow: the rows' buffers, the calls and
/// the event graph (each behind its own `Arc`).
fn census_model(m: &crate::program::model::workspace::Model) {
    use crate::engine::census::Kind;
    let mut t = census_model_rows(m);
    let c = census_calls(&m.calls);
    t.bytes += c.bytes;
    t.allocs += c.allocs;
    t.emit("model", Kind::Shallow);
}

/// #160 §4.13: the rows' `file` and site keys (inline in the rows' buffer, which
/// `model` charges, plus the key vectors' heap), read at the attach before the
/// key vectors are freed.
fn census_site_exprs(ws: &ModelEntities) -> crate::engine::census::Tally {
    let mut k = crate::engine::census::Tally {
        bytes: ws.routines.len()
            * (std::mem::size_of::<Option<crate::program::site_key::FileIx>>()
                + std::mem::size_of::<crate::program::site_key::SiteExprs>()),
        allocs: 0,
    };
    for r in &ws.routines {
        let e = &r.site_exprs;
        k.buf::<u32>(e.calls.len())
            .buf::<u32>(e.record_ops.len())
            .buf::<u32>(e.op_sites.len());
    }
    k
}

/// The `model` bucket without its calls: the rows' buffers and the events
/// (shallow). The cross-app base keeps these when it replaces the calls, so it
/// charges them as `base.resolved.rows` (final panel F2-1).
pub(crate) fn census_model_rows(
    m: &crate::program::model::workspace::Model,
) -> crate::engine::census::Tally {
    use crate::engine::census::{Tally, event_graph};
    use crate::program::model::workspace as w;
    let mut t = Tally::default();
    t.buf::<w::ModelObject>(m.workspace.objects.len())
        .buf::<w::ModelTable>(m.workspace.tables.len())
        .buf::<w::ModelRoutine>(m.workspace.routines.len())
        .buf::<crate::engine::root_classification::RootClassification>(m.root_classifications.len())
        .buf::<crate::engine::root_classification::InfraDiagnostic>(m.infra_diagnostics.len())
        .buf::<crate::engine::root_classification::RootsConfigGap>(m.roots_config_gaps.len())
        .buf::<crate::engine::l5::registry::Diagnostic>(m.workspace_diagnostics.len())
        .buf::<crate::engine::l5::registry::Diagnostic>(m.dependency_diagnostics.len())
        .arc::<crate::program::model::events::ProgramEvents>();
    let eg = event_graph(&m.events.graph);
    t.bytes += eg.bytes;
    t.allocs += eg.allocs;
    t
}

/// One `ResolvedCalls` behind its `Arc` (shallow): the edges, the upgraded
/// bindings, the diagnostics and the external targets.
pub(crate) fn census_calls(c: &ResolvedCalls) -> crate::engine::census::Tally {
    let mut t = crate::engine::census::Tally::default();
    t.arc::<ResolvedCalls>()
        .buf::<crate::program::model::calls::CallEdge>(c.kept_edges().len())
        .buf::<(String, Vec<crate::program::model::calls::UpgradedBinding>)>(
            c.upgraded_bindings.len(),
        )
        .strs(c.upgraded_bindings.keys())
        .bufs(c.upgraded_bindings.values())
        .buf::<crate::engine::l5::registry::Diagnostic>(c.diagnostics.len())
        .buf::<crate::program::model::calls::ExternalTargetRef>(c.external_targets.len());
    t
}

/// [`assemble_and_resolve_workspace_program`] with the default model-instance id
/// and `roots.config.json` read: the model the detectors see in `alsem analyze`.
/// `None` if the build fails. For tests that pin detector output (r4/r4f
/// goldens). Until engine-switch S9.3 it built L3's disk model and attached the
/// program calls to it; no golden moved when it switched. It builds what a
/// default `analyze` builds (`registry::default_assembly_needs`: no rules).
#[must_use]
pub fn assemble_and_resolve_workspace_with_program_calls(
    workspace: &std::path::Path,
) -> Option<crate::program::model::workspace::Model> {
    assemble_and_resolve_workspace_program(
        &crate::program::inputs::WorkspaceInputs::read(workspace, &Default::default()),
        false,
        crate::engine::l5::registry::default_assembly_needs(),
    )
}

/// The program-backed model every consumer moves onto in engine-switch S6: the
/// model projected from one program build (as `alsem analyze` builds it,
/// `gate::run::build_analysis_model`), with the program engine's calls and event
/// graph attached. `None` when the program build or the model assembly fails.
/// Every workspace input comes from `inputs`, the command's one read (#160).
/// `needs` states what the assembly builds beyond the base rows.
#[must_use]
pub fn assemble_and_resolve_workspace_program(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
    needs: AssemblyNeeds,
) -> Option<crate::program::model::workspace::Model> {
    let program = ResolvedProgram::build(inputs, ProgramScope::Workspace).ok()?;
    let rows = crate::program::model::workspace::assemble_and_resolve_workspace_from_program(
        inputs,
        skip_roots_config,
        &program.body().ctx,
        &program.body().parenless_calls,
        needs,
    )?;
    Some(attach_program_calls(rows, program).0)
}

/// [`assemble_and_resolve_workspace_program`] over inline `(relative path, source)`
/// files (engine-switch S9.2), for tests that state their AL in code. The files
/// and an `app.json` with id `app_guid` are written to a temporary directory and
/// built exactly as on disk, so the model is the production one: unit ids are
/// `ws:<relative path>` (as the L3 inline builder spells them), `primary_app` is
/// that `app.json`, and no `roots.config.json` is read.
///
/// # Panics
/// On an absolute or `..` path, a name not ending in `.al`, an I/O failure, or a
/// failed build: test input.
#[must_use]
pub fn assemble_and_resolve_inline_program(
    files: &[(String, String)],
    app_guid: &str,
) -> crate::program::model::workspace::Model {
    // What a default `analyze` builds: no rules.
    assemble_and_resolve_inline_program_with(
        files,
        app_guid,
        crate::engine::l5::registry::default_assembly_needs(),
    )
}

/// [`assemble_and_resolve_inline_program`] with stated `needs` (a test that
/// runs a detector reading the rules, `registry::assembly_needs`).
///
/// # Panics
/// As [`assemble_and_resolve_inline_program`].
#[must_use]
pub fn assemble_and_resolve_inline_program_with(
    files: &[(String, String)],
    app_guid: &str,
    needs: AssemblyNeeds,
) -> crate::program::model::workspace::Model {
    let dir = write_inline_workspace(files, app_guid);
    assemble_and_resolve_workspace_program(
        &crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default()),
        true,
        needs,
    )
    .unwrap_or_else(|| panic!("program build failed for inline workspace {app_guid}"))
}

/// #160 step 11b T2 (spec §5.2): [`assemble_and_resolve_inline_program_default`]
/// with the rows of every collision group in REVERSED order, before `RowNodes`
/// and the attach
/// ([`crate::program::model::workspace::assemble_and_resolve_workspace_from_program_reversed_groups`]).
/// The source is the same; only the row order differs. Test entry.
#[doc(hidden)]
#[must_use]
pub fn assemble_and_resolve_inline_program_reversed_groups(
    files: &[(String, String)],
    app_guid: &str,
) -> crate::program::model::workspace::Model {
    let dir = write_inline_workspace(files, app_guid);
    let inputs = crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default());
    let program = ResolvedProgram::build(&inputs, ProgramScope::Workspace)
        .unwrap_or_else(|_| panic!("program build failed for inline workspace {app_guid}"));
    let rows =
        crate::program::model::workspace::assemble_and_resolve_workspace_from_program_reversed_groups(
            &inputs,
                true,
            &program.body().ctx,
            &program.body().parenless_calls,
            crate::engine::l5::registry::default_assembly_needs(),
        )
        .unwrap_or_else(|| panic!("model assembly failed for inline workspace {app_guid}"));
    attach_program_calls(rows, program).0
}

/// [`assemble_and_resolve_inline_program_default`] with the #160 step 11b
/// collided-id contract stated BY ASSIGNMENT: before `RowNodes` and the attach,
/// every row of a collision group has its site ids renumbered from 0
/// ([`crate::program::model::workspace::share_collided_site_ids`]), so the rows
/// of one id share `{id}/op0`, `{id}/cs0`, … as two declarations numbered on
/// their own would. Production gives each `#if` arm its own ids (engine limits
/// B2); this is how a test states a collision of site ids. `reversed` also
/// reverses each group's rows (as
/// [`assemble_and_resolve_inline_program_reversed_groups`]). Test entry.
///
/// A group whose later rows mint no site renumbers nothing; a test that needs
/// shared sites asserts them on the rows it reads.
///
/// # Panics
/// On a failed build.
#[doc(hidden)]
#[must_use]
pub fn assemble_and_resolve_inline_program_shared_site_ids(
    files: &[(String, String)],
    app_guid: &str,
    reversed: bool,
) -> crate::program::model::workspace::Model {
    let dir = write_inline_workspace(files, app_guid);
    assemble_and_resolve_workspace_program_shared_site_ids(
        &crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default()),
        true,
        reversed,
    )
}

/// The single-app model of `inputs` with the #160 step 11b shared site ids
/// stated by assignment, as
/// [`assemble_and_resolve_inline_program_shared_site_ids`] states them. Test
/// entry.
///
/// # Panics
/// On a failed build.
#[doc(hidden)]
#[must_use]
pub fn assemble_and_resolve_workspace_program_shared_site_ids(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
    reversed: bool,
) -> crate::program::model::workspace::Model {
    use crate::program::model::workspace::{
        assemble_and_resolve_workspace_from_program_edited, share_collided_site_ids,
    };
    let program = ResolvedProgram::build(inputs, ProgramScope::Workspace)
        .unwrap_or_else(|_| panic!("program build failed for the workspace"));
    let rows = assemble_and_resolve_workspace_from_program_edited(
        inputs,
        skip_roots_config,
        &program.body().ctx,
        &program.body().parenless_calls,
        crate::engine::l5::registry::default_assembly_needs(),
        |ws, node_of| {
            share_collided_site_ids(&mut ws.routines);
            if reversed {
                let mut by_id: std::collections::HashMap<String, Vec<usize>> =
                    std::collections::HashMap::new();
                for (ri, r) in ws.routines.iter().enumerate() {
                    by_id.entry(r.id.clone()).or_default().push(ri);
                }
                for rows in by_id.values().filter(|rows| rows.len() > 1) {
                    let (mut i, mut j) = (0, rows.len() - 1);
                    while i < j {
                        ws.routines.swap(rows[i], rows[j]);
                        node_of.swap(rows[i], rows[j]);
                        i += 1;
                        j -= 1;
                    }
                }
            }
        },
    )
    .unwrap_or_else(|| panic!("model assembly failed for the workspace"));
    attach_program_calls(rows, program).0
}

/// The inline files and an `app.json` with id `app_guid`, written to a fresh
/// temporary directory (see [`assemble_and_resolve_inline_program`]).
fn write_inline_workspace(files: &[(String, String)], app_guid: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp workspace");
    let app = serde_json::json!({
        "id": app_guid,
        "name": "Inline",
        "publisher": "Inline",
        "version": "1.0.0.0",
    });
    std::fs::write(dir.path().join("app.json"), app.to_string()).expect("write app.json");
    for (name, source) in files {
        let rel = std::path::Path::new(name);
        assert!(
            rel.components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            "inline file name must be a plain relative path: {name}"
        );
        // The workspace discovery reads `.al` files only; any other name would be
        // silently absent from the model.
        assert!(
            rel.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("al")),
            "inline file name must end in .al (the program engine reads no other file): {name}"
        );
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(&path, source).unwrap_or_else(|e| panic!("write {name}: {e}"));
    }
    dir
}

/// [`assemble_and_resolve_inline_program`] with the default model-instance id.
#[must_use]
pub fn assemble_and_resolve_inline_program_default(
    files: &[(String, String)],
    app_guid: &str,
) -> crate::program::model::workspace::Model {
    assemble_and_resolve_inline_program(files, app_guid)
}

/// The CROSS-APP detector model and what the cross-app base reads besides it.
pub struct CrossAppProgram {
    /// The model, with calls and events attached for every body in it.
    pub resolved: crate::program::model::workspace::Model,
    /// The workspace's declared dependencies: app.json's, plus the implicit
    /// Microsoft tier the snapshot adds (d17's MinVersion side).
    pub declared_dependencies: Vec<crate::program::model::workspace::DeclaredDependencyDecl>,
    /// Every dependency app in the snapshot, `.app` path order (d17's resolved
    /// versions; the R3a-4 artifacts).
    pub dependency_apps: Vec<crate::program::model::workspace::DependencyApp>,
    /// The build's dependency coverage and ledger.
    pub coverage: crate::program::resolve::full::FreshCoverage,
    /// `internalsVisibleTo`, lower-case guids: exposing app -> its friend apps
    /// (engine-switch S8.5, d13).
    pub friends: std::collections::HashMap<String, std::collections::BTreeSet<String>>,
    /// Which dependency apps the build loaded, and how
    /// ([`crate::program::resolve::full::loaded_apps`], `alsem graph`'s `meta.apps`).
    pub loaded_apps: Vec<serde_json::Value>,
}

/// Why a cross-app build gave no model (#160 spec §4.4.5), so `alsem analyze`
/// classifies the failure without a second build. The coverage is boxed so the
/// `Err` stays small (`clippy::result_large_err`).
#[derive(Debug)]
pub enum CrossAppFailure {
    /// The program build's own `Err`: a failure, or a refusal (ENG-268).
    Build(crate::program::resolve::full::ProgramBuildError),
    /// Build `Ok`, assembly `None`: the build's coverage.
    Assembly {
        fresh: Box<crate::program::resolve::full::FreshCoverage>,
    },
    /// Build and assembly `Ok`, `primary_app` `None`.
    NoPrimaryApp {
        fresh: Box<crate::program::resolve::full::FreshCoverage>,
    },
}

/// The CROSS-APP detector model (engine-switch S7.3): the workspace and every
/// dependency in the snapshot (`assemble_and_resolve_cross_app_from_program`), from
/// one `FULL` program build, with the program engine's calls attached for EVERY
/// body in it — the workspace's, and each dependency's resolved from its own app
/// (`ProgramContext::resolve_dependency_bodies`) — and its event graph over all of
/// them. `Err` when the program build or the model assembly fails. `needs`
/// states what the assembly builds beyond the base rows.
pub fn assemble_and_resolve_cross_app_program(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
    needs: AssemblyNeeds,
) -> Result<CrossAppProgram, CrossAppFailure> {
    cross_app_program_from(
        ResolvedProgram::build(inputs, ProgramScope::CrossApp),
        inputs,
        skip_roots_config,
        needs,
    )
}

/// [`assemble_and_resolve_cross_app_program`] over a program built (or failed)
/// already: the batch view builder builds it first and lends it to `alsem
/// graph` before the model is assembled from it (#277 D9).
pub(crate) fn cross_app_program_from(
    program: Result<ResolvedProgram, crate::program::resolve::full::ProgramBuildError>,
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
    needs: AssemblyNeeds,
) -> Result<CrossAppProgram, CrossAppFailure> {
    cross_app_program_census(program, inputs, skip_roots_config, needs, None).map(|(p, _)| p)
}

/// [`cross_app_program_from`] for a workspace session (context-server design
/// §6.8): the model assembly takes every file's raw rows from `cache` when
/// their inputs are unchanged (`row_cache`), and keeps what it projected.
/// Every step after the rows is the cold pipeline's.
pub(crate) fn cross_app_program_from_cached(
    program: Result<ResolvedProgram, crate::program::resolve::full::ProgramBuildError>,
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
    needs: AssemblyNeeds,
    cache: &mut crate::program::model::row_cache::RowCache,
) -> Result<CrossAppProgram, CrossAppFailure> {
    cross_app_program_census(program, inputs, skip_roots_config, needs, Some(cache)).map(|(p, _)| p)
}

/// The cross-app build up to the attach: the program, the demand the model was
/// built from, and the rows (#160: one helper shared by the production entry and
/// the test entries, so they cannot drift).
pub(crate) struct CrossAppAssembled {
    pub(crate) program: ResolvedProgram,
    pub(crate) demand: crate::program::resolve::demand::Demand,
    pub(crate) rows: crate::program::model::workspace::ModelRows,
    pub(crate) abi_rows: crate::program::model::workspace::AbiRowIds,
    /// What was read of the dependency trees before they were freed.
    read: Option<TreeReads>,
}

/// The cross-app rows before the attach, for the test entries that inspect
/// them and the trees. They build the base rows only ([`AssemblyNeeds::BASE`]);
/// the production entry goes through [`cross_app_assemble_from`] with its view's
/// needs.
pub(crate) fn cross_app_assemble(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
) -> Result<CrossAppAssembled, CrossAppFailure> {
    cross_app_assemble_from(
        ResolvedProgram::build(inputs, ProgramScope::CrossApp),
        inputs,
        skip_roots_config,
        AssemblyNeeds::BASE,
        None,
        true,
    )
}

/// [`cross_app_assemble`] over `program`, the build's own result; a session
/// passes its row cache. Without `keep_trees`, what the attach reads of the dependency
/// trees is read first, and they are freed as the rows are made.
fn cross_app_assemble_from(
    program: Result<ResolvedProgram, crate::program::resolve::full::ProgramBuildError>,
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
    needs: AssemblyNeeds,
    cache: Option<&mut crate::program::model::row_cache::RowCache>,
    keep_trees: bool,
) -> Result<CrossAppAssembled, CrossAppFailure> {
    use crate::engine::perf_trace as pt;
    let mut program = program.map_err(CrossAppFailure::Build)?;
    let read = (!keep_trees).then(|| TreeReads::of(&program.body().ctx, needs.table_events));
    let trees = match read {
        Some(_) => program.ctx_mut().take_dep_bodies(),
        None => None,
    };
    let body = program.body();
    let ctx = &body.ctx;
    // S8.2: only what the workspace can reach, and the code around the dependency
    // events it subscribes to (`program::resolve::demand`).
    let demand = {
        let _s = pt::span("crossapp", "crossapp.demand");
        crate::program::resolve::demand::cross_app_demand(
            ctx.primary_app_ref,
            ctx.graph(),
            body.edge_view(),
        )
    };
    let assembled = {
        let _s = pt::span("crossapp", "crossapp.model_assembly");
        crate::program::model::workspace::assemble_and_resolve_cross_app_from_program_cached(
            inputs,
            skip_roots_config,
            ctx,
            Some(&demand.routines),
            &body.parenless_calls,
            needs,
            cache,
            trees,
        )
    };
    let Some((rows, abi_rows)) = assembled else {
        // The `body()` borrow has ended: the coverage moves out (#91).
        return Err(CrossAppFailure::Assembly {
            fresh: Box::new(program.into_parts().0.coverage),
        });
    };
    Ok(CrossAppAssembled {
        program,
        demand,
        rows,
        abi_rows,
        read,
    })
}

/// #160 §5.10 (A8): the cross-app assembly's rows with their `RowNodes`, BEFORE
/// the attach (`RowNodes` is build-local; production never keeps it). `None` when
/// the build or the assembly fails. Test entry.
#[doc(hidden)]
#[must_use]
pub fn cross_app_rows_before_attach(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
) -> Option<crate::program::model::workspace::ModelRows> {
    cross_app_assemble(inputs, true).ok().map(|a| a.rows)
}

/// #160 step 11b (spec §5.5, A8's second case, R1-18): the cross-app event
/// graph after `edit` has changed the assembled rows (their `RowNodes`
/// included), built by the production `program_event_graph` over the program the
/// assembly kept. `None` when the build or the assembly fails. Test entry.
#[doc(hidden)]
#[must_use]
pub fn cross_app_event_graph_after(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    edit: impl FnOnce(&mut crate::program::model::workspace::ModelRows),
) -> Option<crate::program::model::events::EventGraph> {
    let mut a = cross_app_assemble(inputs, true).ok()?;
    edit(&mut a.rows);
    let body = a.program.body();
    Some(
        crate::program::model::events::program_event_graph(
            &body.ctx,
            &a.rows.workspace,
            &a.rows.row_nodes,
            false,
            None,
        )
        .graph,
    )
}

/// [`assemble_and_resolve_cross_app_program`] plus the adapter's census, from
/// the same attach (#160 §5.2).
fn cross_app_program_census(
    program: Result<ResolvedProgram, crate::program::resolve::full::ProgramBuildError>,
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
    skip_roots_config: bool,
    needs: AssemblyNeeds,
    mut cache: Option<&mut crate::program::model::row_cache::RowCache>,
) -> Result<(CrossAppProgram, SiteCensus), CrossAppFailure> {
    use crate::engine::perf_trace as pt;
    // A session (it has a row cache) keeps its trees for the next revision.
    let keep_trees = cache.is_some();
    let CrossAppAssembled {
        program,
        demand,
        rows,
        abi_rows,
        read,
    } = cross_app_assemble_from(
        program,
        inputs,
        skip_roots_config,
        needs,
        cache.as_deref_mut(),
        keep_trees,
    )?;
    let body = program.body();
    let ctx = &body.ctx;
    let mut friends: std::collections::HashMap<String, std::collections::BTreeSet<String>> =
        std::collections::HashMap::new();
    let snap = ctx.snapshot();
    // The loaded apps each entry names by id, name and publisher, as alc and
    // `graph.friends` read it (`loaded_friend`; Fable r17: no id-only match).
    for u in &snap.apps {
        for f in &u.internals_visible_to {
            if let Some(i) = crate::program::build::loaded_friend(snap, f) {
                friends
                    .entry(u.id.guid.to_ascii_lowercase())
                    .or_default()
                    .insert(snap.apps[i].id.guid.to_ascii_lowercase());
            }
        }
    }
    let declared_dependencies = snap
        .apps
        .iter()
        .find(|u| u.id == snap.workspace_app)
        .map(|u| {
            let decl = |guid: &str, name: &str, version: &str| {
                crate::program::model::workspace::DeclaredDependencyDecl {
                    app_guid: guid.to_string(),
                    name: name.to_string(),
                    min_version: if version.is_empty() {
                        "0.0.0.0".to_string()
                    } else {
                        version.to_string()
                    },
                }
            };
            // d17 (the only reader) keeps master's input: every application-tier row
            // `application` implied before ENG-491, in master's order, though the
            // resolver and the missing-package warning now imply a row only from the
            // release that ships it (ENG-491 orchestrator decision: d17's finding for a
            // BC 23 workspace calling Business Foundation stays as on master).
            let mut out = Vec::new();
            let mut tier_done = false;
            for d in u.declared_deps.iter().filter(|d| !d.app_id.is_empty()) {
                if d.implied_by == Some("application") {
                    if !tier_done {
                        tier_done = true;
                        for &(guid, name, _) in crate::dependencies::MS_APPLICATION_TIER {
                            if !guid.eq_ignore_ascii_case(&u.id.guid) {
                                out.push(decl(guid, name, &d.version));
                            }
                        }
                    }
                    continue;
                }
                out.push(decl(&d.app_id, &d.name, &d.version));
            }
            out
        })
        .unwrap_or_default();
    let mut deps: Vec<&crate::snapshot::AppUnit> = snap
        .apps
        .iter()
        .filter(|u| ctx.is_required_dependency(&u.id))
        .collect();
    deps.sort_by(|a, b| a.app_path.cmp(&b.app_path));
    let dependency_apps = deps
        .into_iter()
        .map(|u| crate::program::model::workspace::DependencyApp {
            guid: u.id.guid.clone(),
            publisher: u.id.publisher.clone(),
            name: u.id.name.clone(),
            version: u.id.version.clone(),
            has_source: u.source.is_some(),
        })
        .collect();
    let loaded_apps = program.loaded_apps();
    let (resolved, meta, census) = {
        let _s = pt::span("crossapp", "crossapp.attach_program_calls");
        attach_program_calls_with(rows, program, Some(&abi_rows), Some(&demand), cache, read)
    };
    Ok((
        CrossAppProgram {
            resolved,
            declared_dependencies,
            dependency_apps,
            coverage: meta.coverage,
            friends,
            loaded_apps,
        },
        census,
    ))
}

/// The cross-app adapter census for `workspace` (#160 §5.2, T2): the production
/// cross-app build and attach ([`assemble_and_resolve_cross_app_program`]'s own
/// code), with the census it discards kept.
pub fn adapter_census_for_workspace_cross_app(
    workspace: &std::path::Path,
) -> Result<SiteCensus, String> {
    let inputs = crate::program::inputs::WorkspaceInputs::read(workspace, &Default::default());
    cross_app_program_census(
        ResolvedProgram::build(&inputs, ProgramScope::CrossApp),
        &inputs,
        false,
        AssemblyNeeds::BASE,
        None,
    )
    .map(|(_, c)| c)
    .map_err(|e| format!("cross-app build of {}: {e:?}", workspace.display()))
}

/// The edge for a call site the program engine gave no usable edge for: one
/// to-less `Unknown(NoProgramSite)` edge, bindings in their initial state (a
/// record argument stays `"unresolved-callee"`). Engine-switch S3.1 — this used to
/// be the legacy resolver's answer.
fn no_program_edge(
    ix: RoutineIx,
    r: &ModelRoutine,
    cs: &PCallSite,
) -> (Vec<CallEdge>, Vec<UpgradedBinding>) {
    let mut e = CallEdge::base(ix, &r.id, &cs.id, &cs.operation_id);
    e.resolution = Resolution::Unknown(ModelReason::NoProgramSite);
    (vec![e], initial_binding_state(cs).bindings)
}

/// The adapter: the model's calls from the program engine's edges, and the
/// census of how each site was produced.
fn adapter(
    view: EdgeView<'_>,
    ctx: &ProgramContext,
    rows: &crate::program::model::workspace::ModelRows,
    upgrade_dependency_bindings: bool,
    abi_rows: Option<&crate::program::model::workspace::AbiRowIds>,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> (ResolvedCalls, SiteCensus, DatasetOps) {
    use crate::engine::perf_trace as pt;
    let j = {
        let _s = pt::span("b3", "b3.adapter.join");
        join(view, ctx, rows, demand)
    };
    convert(
        j,
        view,
        ctx,
        &rows.workspace,
        &rows.row_nodes,
        upgrade_dependency_bindings,
        abi_rows,
    )
}

/// #160 step 10 (§4.3): the key join. Pairs model sites and program sites by
/// [`crate::program::site_key::SiteIx`], reading the program sites of the callers [`caller_held`] admits
/// (§4.5), checking the caller by node equality (`RowNodes::node_of`, 11b
/// §4.2), and classifying the program sites no
/// call site took by the resolver's `fires` (§4.4), with no source text. Same
/// buckets and rules as the span join it replaced. Every accepted pair's two
/// spans are compared by a debug assertion (§4.3 step 4).
fn key_join<'a>(
    view: EdgeView<'a>,
    ctx: &ProgramContext,
    ws: &ModelEntities,
    row_nodes: &crate::program::model::workspace::RowNodes,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> Join<'a> {
    use crate::program::site_key::SiteIx;
    use std::collections::hash_map::Entry;
    let mut c = SiteCensus::default();
    let graph = ctx.graph();
    let primary = view.primary_app_ref;
    let apps = model_apps(graph, primary, ws);
    // A commit is an operation site on the model side (#155: `Database.Commit()`
    // as well as `Commit()`), so the resolver's own verdict decides, not the
    // callee's text.
    let is_operation = |ce: &ClassifiedEdge| {
        ce.edge.kind == EdgeKind::ImplicitTrigger
            || (ce.edge.kind == EdgeKind::Call && ce.site.is_some_and(|s| s.commit))
    };
    let mut misses: Vec<UnmatchedSite> = Vec::new();
    let mut unmatched = |reason: &'static str, k: SiteKey, text: &str| {
        misses.push(UnmatchedSite {
            reason,
            unit: k.0,
            start_line: k.1,
            start_col: k.2,
            end_line: k.3,
            end_col: k.4,
            text: text.to_string(),
        });
    };
    // The model unit's spelling of a program site's span (§4.3 step 5: no text).
    let program_span = |ce: &ClassifiedEdge| {
        let (path, sl, sc, el, ec) = program_key(&ce.edge.site.span);
        let unit = model_unit(graph, primary, ce.edge.from.object.app, &path);
        (unit, sl, sc, el, ec)
    };

    // 1. Program side: one pass, first edge per key wins.
    let mut program: HashMap<SiteIx, &'a ClassifiedEdge> = HashMap::new();
    // A held call-site edge with no key (none in production: every resolution
    // the model reads was given its file) can pair with nothing.
    let mut unkeyed: Vec<&'a ClassifiedEdge> = Vec::new();
    for ce in join_reads(view, &apps, demand) {
        c.program_sites += 1;
        match ce.site {
            Some(s) => match program.entry(s.at) {
                Entry::Vacant(v) => {
                    v.insert(ce);
                }
                Entry::Occupied(_) => c.duplicate_program_span += 1,
            },
            None => unkeyed.push(ce),
        }
    }

    // 2. Model side: per row, `(row.file, expression index)`; duplicates per
    // category (a record op and its own operation site share one key by design).
    let mut consumed: HashSet<SiteIx> = HashSet::new();
    let mut model_ops: HashSet<SiteIx> = HashSet::new();
    let mut model_record_ops: HashMap<SiteIx, Vec<(usize, usize)>> = HashMap::new();
    let (mut seen_calls, mut seen_record_ops, mut seen_op_sites) =
        (HashSet::new(), HashSet::new(), HashSet::new());
    let (mut matched_calls, mut matched_ops) = (HashMap::new(), HashMap::new());
    let mut quiet_ops = HashMap::new();
    let (mut matched, mut no_site, mut shape, mut fp, mut caller) = (0, 0, 0, 0, 0);
    for (ri, r) in ws.routines.iter().enumerate() {
        let has_sites = !(r.call_sites.is_empty()
            && r.record_operations.is_empty()
            && r.operation_sites.is_empty());
        // A dependency source row of an app the graph does not know has no file
        // (`append_dependency_rows`): its sites count unpaired, as before the key
        // join. Any other row with sites always has one.
        debug_assert!(
            r.file.is_some() || !has_sites || r.source_anchor.source_unit_id.starts_with("dep:"),
            "row {} has sites but no file: they cannot pair",
            r.id
        );
        let key = |e: &u32| r.file.map(|file| SiteIx { file, expr: *e });
        for (op, e) in r.operation_sites.iter().zip(&r.site_exprs.op_sites) {
            if op.kind == "error-call" {
                continue;
            }
            c.l3_operation_sites += 1;
            let k = key(e);
            if let Some(k) = k
                && !seen_op_sites.insert(k)
            {
                c.duplicate_l3_span += 1;
            }
            // Record ops are handled with their op name below; only `commit`
            // is left here.
            if op.kind == "commit" && k.is_none_or(|k| !program.contains_key(&k)) {
                c.l3_op_no_program_site_other += 1;
                unmatched(
                    "l3_op_no_program_site_other",
                    model_key(&op.source_anchor),
                    "Commit",
                );
            }
            model_ops.extend(k);
        }
        for (oi, (op, e)) in r
            .record_operations
            .iter()
            .zip(&r.site_exprs.record_ops)
            .enumerate()
        {
            c.l3_record_operations += 1;
            let k = key(e);
            if let Some(k) = k
                && !seen_record_ops.insert(k)
            {
                c.duplicate_l3_span += 1;
            }
            if k.is_none_or(|k| !program.contains_key(&k)) {
                let reason = if can_fire_trigger(&op.op.fold_identifier()) {
                    c.l3_op_no_program_site_trigger += 1;
                    "l3_op_no_program_site_trigger"
                } else {
                    c.l3_op_no_program_site_other += 1;
                    "l3_op_no_program_site_other"
                };
                unmatched(reason, model_key(&op.source_anchor), &op.op);
            }
            if let Some(k) = k {
                model_record_ops.entry(k).or_default().push((ri, oi));
            }
        }
        for (ci, (cs, e)) in r.call_sites.iter().zip(&r.site_exprs.calls).enumerate() {
            c.l3_call_sites += 1;
            let k = key(e);
            if let Some(k) = k
                && !seen_calls.insert(k)
            {
                c.duplicate_l3_span += 1;
            }
            let Some((k, ce)) = k.and_then(|k| program.get(&k).map(|ce| (k, *ce))) else {
                no_site += 1;
                unmatched(
                    "no_program_site",
                    model_key(&cs.source_anchor),
                    &cs.callee_text,
                );
                continue;
            };
            // ENG-173: a record operation's call a table procedure may take is a call site of the
            // walk at the operation's key; where the platform may run too, the operation pairs
            // with the same edge (its triggers), so the call does not consume it.
            let table_procedure = ce.edge.kind == EdgeKind::ImplicitTrigger
                && view
                    .site_facts
                    .get(&ce.obligation_id())
                    .is_some_and(|f| f.rare().table_procedure.is_some());
            if !table_procedure {
                consumed.insert(k);
            }
            // A paired row always has a node (#160 step 11b §4.2, R1-20): only a
            // dependency row of an app the graph does not know has none, and no
            // program site keys to its file, so the key join cannot pair it.
            debug_assert!(
                row_nodes.node_of[ri].is_some(),
                "call site {} is paired, but its row has no node",
                cs.id
            );
            if is_operation(ce) && !table_procedure {
                shape += 1;
                unmatched(
                    "shape_mismatch",
                    model_key(&cs.source_anchor),
                    &cs.callee_text,
                );
            } else if callee_fp(&cs.callee_text) != ce.edge.site.callee_fingerprint {
                fp += 1;
                unmatched(
                    "callee_fp_mismatch",
                    model_key(&cs.source_anchor),
                    &cs.callee_text,
                );
            } else if row_nodes.node_of[ri].as_ref() != Some(&ce.edge.from) {
                caller += 1;
                unmatched(
                    "caller_mismatch",
                    model_key(&cs.source_anchor),
                    &cs.callee_text,
                );
            } else {
                // §4.3 step 4: an accepted pair anchors one span on both sides.
                debug_assert_eq!(
                    model_key(&cs.source_anchor),
                    program_span(ce),
                    "call site {} paired by key at a different span",
                    cs.id
                );
                matched += 1;
                matched_calls.insert((ri, ci), ce);
            }
        }
    }

    // 3. The program sites no call site took (J4's buckets, by `fires`).
    let (mut op_site, mut it_matched, mut it_unmatched, mut prog_only, mut op_shape) =
        (0, 0, 0, 0, 0);
    for (k, ce) in program.iter().filter(|(k, _)| !consumed.contains(*k)) {
        if ce.edge.kind == EdgeKind::ImplicitTrigger {
            if !ce.site.is_some_and(|s| s.fires) {
                op_site += 1;
                // ENG-691: a quiet op (`SetFilter`) may still raise a platform event.
                for &(ri, oi) in model_record_ops.get(k).into_iter().flatten() {
                    quiet_ops.insert((ri, oi), *ce);
                }
            } else if let Some(at) = model_record_ops.get(k) {
                it_matched += 1;
                for &(ri, oi) in at {
                    debug_assert_eq!(
                        model_key(&ws.routines[ri].record_operations[oi].source_anchor),
                        program_span(ce),
                        "record op {} paired by key at a different span",
                        ws.routines[ri].record_operations[oi].id
                    );
                    matched_ops.insert((ri, oi), *ce);
                }
            } else {
                it_unmatched += 1;
                unmatched("implicit_trigger_unmatched", program_span(ce), "");
            }
        } else if is_operation(ce) {
            op_site += 1;
        } else if model_ops.contains(k) {
            op_shape += 1;
            unmatched("op_shape_mismatch", program_span(ce), "");
        } else {
            prog_only += 1;
            unmatched("program_only_site", program_span(ce), "");
        }
    }
    for ce in unkeyed {
        prog_only += 1;
        unmatched("program_only_site", program_span(ce), "");
    }

    c.matched = matched;
    c.no_program_site = no_site;
    c.shape_mismatch = shape;
    c.op_shape_mismatch = op_shape;
    c.callee_fp_mismatch = fp;
    c.caller_mismatch = caller;
    c.operation_site = op_site;
    c.implicit_trigger_matched = it_matched;
    c.implicit_trigger_unmatched = it_unmatched;
    c.program_only_site = prog_only;
    debug_assert_eq!(
        c.l3_call_sites,
        c.matched + c.no_program_site + c.shape_mismatch + c.callee_fp_mismatch + c.caller_mismatch,
        "every model call site lands in exactly one bucket"
    );
    debug_assert_eq!(
        c.program_sites,
        c.duplicate_program_span
            + consumed.len()
            + c.operation_site
            + c.implicit_trigger_matched
            + c.implicit_trigger_unmatched
            + c.program_only_site
            + c.op_shape_mismatch,
        "every program site lands in exactly one bucket"
    );
    c.unmatched = misses;
    // The full span, so two sites sharing a start (`A().B()`) never fall back to
    // the program map's iteration order.
    c.unmatched.sort_by(|a, b| {
        (
            &a.unit,
            a.start_line,
            a.start_col,
            a.reason,
            a.end_line,
            a.end_col,
        )
            .cmp(&(
                &b.unit,
                b.start_line,
                b.start_col,
                b.reason,
                b.end_line,
                b.end_col,
            ))
    });
    Join {
        census: c,
        calls: matched_calls,
        ops: matched_ops,
        quiet_ops,
    }
}

/// The adapter's conversion: the model's `ResolvedCalls` from the join's
/// accepted pairs (call sites in routine order, then the trigger edges of the
/// matched record ops), with the join's census plus the `adapter_*` counts.
/// Callee rows are read from `row_nodes.j2_row` (J2, recorded at assembly).
fn convert<'a>(
    j: Join<'a>,
    view: EdgeView<'a>,
    ctx: &ProgramContext,
    ws: &'a ModelEntities,
    row_nodes: &'a crate::program::model::workspace::RowNodes,
    upgrade_dependency_bindings: bool,
    abi_rows: Option<&crate::program::model::workspace::AbiRowIds>,
) -> (ResolvedCalls, SiteCensus, DatasetOps) {
    use crate::engine::perf_trace as pt;
    let mut c = j.census;
    let surface = ctx.decl_surface();
    let graph = ctx.graph();
    let objects = graph
        .objects
        .iter()
        .map(|o| (object_key(&o.id), o))
        .collect();
    let primary_objects = graph
        .objects
        .iter()
        .filter(|o| o.id.app == view.primary_app_ref)
        .map(|o| (o.id.kind, o.name.fold_identifier()))
        .collect();
    let empty_abi_rows = crate::program::model::workspace::AbiRowIds::new();
    let conv = Converter {
        primary: view.primary_app_ref,
        model_apps: model_apps(graph, view.primary_app_ref, ws),
        abi_rows: abi_rows.unwrap_or(&empty_abi_rows),
        routine_pick: super::projection::last_per_id_borrowed(
            &super::projection::RowsOfId::build(&ws.routines),
            ws.routines.iter().map(Some).collect(),
        ),
        upgrade_dependency_bindings,
        graph,
        interfaces: crate::program::resolve::interfaces::InterfaceImplementers::build(graph),
        surface: &surface,
        rows: &ws.routines,
        j2_row: &row_nodes.j2_row,
        objects,
        primary_objects,
        site_facts: view.site_facts,
        registry: ctx.registry(),
        targets: std::cell::RefCell::new(Vec::new()),
        table_event_exits: {
            // Per node, what its rows exit on first thing: two `#if` arms are two
            // rows of one node, and the dispatch is dead only if neither arm runs
            // past its guard. What only one exits on, the node may.
            let mut m: HashMap<RoutineNodeId, crate::program::table_event_guard::EntryExits> =
                HashMap::new();
            for (ri, r) in ws.routines.iter().enumerate() {
                if let Some(Some(n)) = row_nodes.node_of.get(ri) {
                    m.entry(n.clone())
                        .and_modify(|x| *x = x.in_both(r.table_event_exits))
                        .or_insert(r.table_event_exits);
                }
            }
            m.retain(|_, e| !e.is_empty());
            m
        },
        open_families: std::cell::OnceCell::new(),
    };

    // The conversion loop to the end of the adapter.
    let _s_convert = pt::span("b3", "b3.adapter.convert");
    let mut edges: Vec<CallEdge> = Vec::new();
    // Per site, in row order; one list per call-site id after the projection
    // (#160 step 11b §4.6, R5: the LAST owning row per call-site id).
    let mut bindings_per_site: Vec<(String, Vec<UpgradedBinding>)> = Vec::new();
    // The adapter emits no resolver diagnostics (the legacy resolver's
    // double-upgrade warning had no program-engine analogue to fire).
    let diagnostics = Vec::new();
    // F3: each static background start's own edge, by its site (the key its
    // catalog call shares), to name the codeunits it starts.
    let background_edges: HashMap<_, &ClassifiedEdge> = view
        .all_edges()
        .filter_map(|ce| match ce.obligation_kind() {
            ObligationKind::Background => Some((ce.obligation_site()?, ce)),
            _ => None,
        })
        .collect();
    // F1: each record op's table-event edge, by its site (the key its
    // `ImplicitTrigger` edge shares), and each publisher's event flow.
    let table_event_edges: HashMap<_, &ClassifiedEdge> = view
        .all_edges()
        .filter_map(|ce| match ce.obligation_kind() {
            ObligationKind::TableEvent => Some((ce.obligation_site()?, ce)),
            _ => None,
        })
        .collect();
    // ENG-691: each builtin call's platform-event edge, by its site (the key its catalog call
    // shares), and each test's handler edge, by its test.
    let mut platform_event_edges: HashMap<_, &ClassifiedEdge> = HashMap::new();
    let mut test_handler_edges: HashMap<&RoutineNodeId, Vec<&ClassifiedEdge>> = HashMap::new();
    // The platform-event edges the call-site loop flattened (the record-operation loop skips
    // them).
    let mut platform_events_flattened: HashSet<(&RoutineNodeId, &CanonicalSpan, u64)> =
        HashSet::new();
    for ce in view.all_edges() {
        match ce.obligation_kind() {
            ObligationKind::PlatformEvent => {
                if let Some(k) = ce.obligation_site() {
                    platform_event_edges.insert(k, ce);
                }
            }
            // Every declaration of a test (`#if` arms share a node) keeps its own edge
            // (review r1 1): each row takes the ones its own `HandlerFunctions` names.
            ObligationKind::TestHandler => {
                test_handler_edges
                    .entry(&ce.edge.from)
                    .or_default()
                    .push(ce);
            }
            _ => {}
        }
    }
    // B6: a dataset insert or modify raises table events too.
    let dataset_events = view.site_facts.iter().any(|(_, f)| {
        let f = f.rare();
        f.dataset_run
            .as_ref()
            .is_some_and(|r| r.effects.iter().any(|e| !e.table_events.is_empty()))
            || matches!(
                &f.field_ref_validate,
                Some(crate::program::resolve::full::FieldRefValidate::Decided { table_events, .. })
                    if !table_events.is_empty()
            )
            // ENG-12: a call-result record operation's.
            || f.call_result_record
                .as_ref()
                .is_some_and(|cr| !cr.table_events.is_empty())
            || (f.page_save.as_ref()).is_some_and(|s| !s.table_events.is_empty())
    });
    let event_flow: HashMap<&RoutineNodeId, &ClassifiedEdge> =
        if table_event_edges.is_empty() && platform_event_edges.is_empty() && !dataset_events {
            HashMap::new()
        } else {
            view.all_edges()
                .filter_map(|ce| match ce.obligation_kind() {
                    ObligationKind::Publisher => Some((&ce.edge.from, ce)),
                    _ => None,
                })
                .collect()
        };
    let mut background_starts: HashMap<String, BackgroundStart> = HashMap::new();
    let mut dataset_ops = DatasetOps::default();
    // ENG-10: the routines some `#if` arm declares `[TryFunction]` (a possible
    // try call refuses the write; catching needs every arm, `traps`).
    let try_functions: std::collections::HashSet<&str> = ws
        .routines
        .iter()
        .filter(|r| crate::program::attributes::has_attribute(&r.attributes_parsed, "TryFunction"))
        .map(|r| r.id.as_str())
        .collect();
    let mut dataset_edges: Vec<CallEdge> = Vec::new();
    // ENG-06 (`ResolvedCalls::loaded_only_tables`).
    let mut loaded_only_tables: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    // ENG-26: the tables whose rows are all temporary (`TableType =
    // Temporary`), for the operations appended below.
    let temporary_tables: std::collections::HashSet<&str> = ws
        .tables
        .iter()
        .filter(|t| t.is_temporary)
        .map(|t| t.id.as_str())
        .collect();
    // Call sites in routine order, then the implicit-trigger edges in
    // routine/op order (the legacy resolver's order), then the dataset
    // operations' trigger and table-event edges (B6).
    for (ri, r) in ws.routines.iter().enumerate() {
        let ix = RoutineIx::of(ri);
        // ENG-691: the handlers a test runs (its row's node's edge).
        if let Some(Some(node)) = row_nodes.node_of.get(ri)
            && let Some(th) = test_handler_edges.get(node)
        {
            edges.extend(conv.test_handlers(ix, r, th, &mut c));
        }
        for (ci, cs) in r.call_sites.iter().enumerate() {
            let program_edge = j.calls.get(&(ri, ci));
            if let Some(start) =
                program_edge.and_then(|ce| conv.background_start(cs, ce, &background_edges))
            {
                background_starts.insert(cs.id.clone(), start);
            }
            let converted = program_edge.and_then(|ce| {
                let out = conv.call(ix, r, cs, ce, &mut c);
                if out.is_none() {
                    c.adapter_callee_outside_l3 += 1;
                }
                out
            });
            let (site_edges, bindings) = match converted {
                Some(x) => {
                    c.adapter_program_sites += 1;
                    x
                }
                None => {
                    // S3.1: no legacy fallback. The program engine gave nothing
                    // usable here, and that is reported as such.
                    c.adapter_l3_fallback_sites += 1;
                    no_program_edge(ix, r, cs)
                }
            };
            // ENG-09: a checked `Codeunit.Run` commits at its end. The keyword
            // form by its shape (a run-time id included); the variable form
            // when the resolver decided the call starts the codeunit (not a
            // procedure named `Run`), whether or not its `OnRun` is a row here
            // (none declared, or a symbol-only dependency).
            let own_run = program_edge
                .and_then(|ce| conv.site_facts.get(&ce.obligation_id()))
                // Not a call the object's own procedure of the name takes.
                .filter(|f| f.starts_object != crate::program::resolve::dataset::ObjectStart::No)
                .and_then(|f| f.rare().own_run);
            if let Some(kind) = own_run {
                dataset_ops.own_run_sites.push((ri, ci, kind));
            }
            let starts_codeunit = program_edge
                .and_then(|ce| conv.site_facts.get(&ce.obligation_id()))
                .is_some_and(|f| {
                    f.starts_object == crate::program::resolve::dataset::ObjectStart::Yes
                        && f.receiver.as_ref().is_some_and(|r| {
                            matches!(
                                r.ty,
                                crate::program::resolve::full::ReceiverFactType::Object {
                                    kind: ObjectKind::Codeunit,
                                    ..
                                }
                            )
                        })
                });
            if crate::engine::l5::traps::is_checked_run(cs, None)
                || (starts_codeunit
                    && (crate::engine::l5::traps::checked_run(
                        cs,
                        crate::engine::l5::traps::TrapCallee::Object { codeunit: true },
                    ) || (own_run.is_some() && !cs.in_statement_position)))
            {
                dataset_ops.checked_run_sites.push((ri, ci));
            }
            // ENG-266 (sol r3 P1-3): a call on a page or report the resolver bound
            // to the object's own procedure (`Page.RunModal(1, 2)` taken by the
            // page's `procedure RunModal(a, b)`) starts nothing: no window.
            if program_edge.is_some_and(|ce| {
                !ce.edge.routes.is_empty()
                    && ce.edge.routes.iter().all(|r| {
                        matches!(
                            r.target,
                            RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }
                        )
                    })
                    && conv.site_facts.get(&ce.obligation_id()).is_some_and(|f| {
                        f.starts_object != crate::program::resolve::dataset::ObjectStart::Yes
                            && f.receiver.as_ref().is_some_and(|r| {
                                matches!(
                                    r.ty,
                                    crate::program::resolve::full::ReceiverFactType::Object {
                                        kind: ObjectKind::Page | ObjectKind::Report,
                                        ..
                                    }
                                )
                            })
                    })
            }) {
                dataset_ops.own_procedure_sites.push((ri, ci));
            }
            // ENG-22: the platform's `IsInWriteTransaction()` (bare or
            // `Database.`), as the resolver decided it (a procedure of that
            // name is no such call). ENG-706: not one reading of two (an own procedure of the
            // name may bind instead), or the guard it stands for would clear a commit it
            // may not guard.
            if program_edge.is_some_and(|ce| {
                ce.edge.routes.iter().any(|r| {
                    r.fires_by_default()
                        && matches!(&r.target, RouteTarget::Builtin(b)
                        if b.0 == "isinwritetransaction" || b.0 == "Database::isinwritetransaction")
                })
            }) {
                dataset_ops.write_txn_query_sites.push((ri, ci));
            }
            // ENG-464 (sol review10): a Media / MediaSet import, as the
            // resolver bound it, inserts into the Tenant Media table. ENG-707: not one reading of
            // two (a route that does not fire by default): the other may bind instead.
            if program_edge.is_some_and(|ce| {
                ce.edge.routes.iter().any(|r| {
                    r.fires_by_default()
                        && matches!(&r.target, RouteTarget::Builtin(b)
                        if crate::program::resolve::member_catalog::builtin_imports_media(b))
                })
            }) {
                dataset_ops.ops.push((ri, vec![media_import_operation(cs)]));
            }
            // ENG-464: a builtin that may open a write transaction no fact
            // stands for (unknown code in dependency code).
            if program_edge.is_some_and(|ce| {
                ce.edge.routes.iter().any(|r| {
                    matches!(&r.target, RouteTarget::Builtin(b)
                        if crate::program::resolve::member_catalog::builtin_may_open_unmodelled_write_txn(b, &cs.argument_infos))
                })
            }) {
                dataset_ops.unmodelled_write_txn_sites.push((ri, ci));
            }
            // ENG-679: a builtin that may write a table no operation fact stands for.
            if program_edge.is_some_and(|ce| {
                ce.edge.routes.iter().any(|r| {
                    matches!(&r.target, RouteTarget::Builtin(b)
                        if crate::program::resolve::member_catalog::builtin_may_write_unmodelled_table(b))
                })
            }) {
                dataset_ops.unmodelled_table_write_sites.push((ri, ci));
            }
            // ENG-345: a builtin that raises an error by what it is given or finds.
            if let Some(class) = program_edge.and_then(|ce| {
                ce.edge.routes.iter().find_map(|r| match &r.target {
                    RouteTarget::Builtin(b) if r.fires_by_default() => {
                        super::call_raises::class_to_mark(b, cs)
                    }
                    _ => None,
                })
            }) {
                dataset_ops.raise_sites.push((ri, ci, class));
            }
            // ENG-480: the platform's `Record.Consistent`, as the resolver bound it. ENG-707: not
            // one reading of two (a table's own `Consistent` may bind instead): the site then reads
            // as a non-literal argument does, neither marked nor cleared.
            if let Some(mark) = program_edge.and_then(|ce| {
                ce.edge.routes.iter().find_map(|r| match &r.target {
                    RouteTarget::Builtin(b) if r.fires_by_default() => {
                        b.0.strip_prefix("Record::").and_then(|m| {
                            crate::record_ops::record_consistent_site(m, &cs.argument_infos)
                        })
                    }
                    _ => None,
                })
            }) {
                dataset_ops.consistent_sites.push((ri, ci, mark));
            }
            // ENG-10 (measured on BC 28 on premises): any use of a try
            // function's value makes the call a try call for the write
            // refusal; only a call statement is ordinary.
            if !cs.in_statement_position
                && site_edges.iter().any(|e| match &e.target {
                    CallTarget::One(t) => try_functions.contains(t.as_str()),
                    // It may be a try call, and the refusal counts either way.
                    CallTarget::OneOf { ids, .. } => {
                        ids.iter().any(|t| try_functions.contains(t.as_str()))
                    }
                    CallTarget::NotKnown => false,
                })
            {
                dataset_ops.try_call_sites.push((ri, ci));
            }
            edges.extend(site_edges);
            // ENG-691: the subscribers of the platform events the builtin raises.
            if let Some((k, pe)) = program_edge
                .filter(|ce| ce.obligation_kind() == ObligationKind::CallSite)
                .and_then(|ce| {
                    let k = ce.obligation_site()?;
                    Some((k, *platform_event_edges.get(&k)?))
                })
            {
                // A table's `SetFilter` overload with both readings kept is a call site AND a
                // record operation (`ir_walk`): flattened once, here (review r1 4).
                platform_events_flattened.insert(k);
                edges.extend(conv.platform_events(
                    ix,
                    r,
                    (cs.id.as_str(), cs.operation_id.as_str()),
                    pe,
                    &event_flow,
                    &mut c,
                ));
            }
            bindings_per_site.push((cs.id.clone(), bindings));
            // B6: the platform's own operations on the run object's dataset.
            if let Some(run) = program_edge
                .and_then(|ce| conv.site_facts.get(&ce.obligation_id()))
                .and_then(|f| f.rare().dataset_run.as_ref())
            {
                let (ops, op_edges) = conv.dataset_operations(ix, r, cs, run, &event_flow, &mut c);
                dataset_edges.extend(op_edges);
                if !ops.is_empty() {
                    dataset_ops.ops.push((ri, ops));
                }
                if conv.graph.object(&run.object).is_some_and(|o| {
                    use crate::program::resolve::dataset::{direction_refused, import_export};
                    import_export(run.mode, o).0 || direction_refused(run.mode, o)
                }) {
                    dataset_ops.may_fail_sites.push((ri, ci));
                }
            }
            // ENG-06 (B9): a `FieldRef.Validate(…)` validates a field.
            if let Some(frv) = program_edge
                .and_then(|ce| conv.site_facts.get(&ce.obligation_id()))
                .and_then(|f| f.rare().field_ref_validate.as_ref())
            {
                let (op, op_edges) =
                    conv.field_ref_validate_operation(ix, r, cs, frv, &event_flow, &mut c);
                // Undecided with nothing loaded to run: a `no` here holds only
                // within the loaded apps.
                if matches!(
                    frv,
                    crate::program::resolve::full::FieldRefValidate::Undecided(..)
                ) && op_edges.is_empty()
                {
                    loaded_only_tables.insert(r.stable_routine_id.clone());
                }
                dataset_edges.extend(op_edges);
                dataset_ops.ops.push((ri, vec![op]));
            }
            // ENG-1126: a page that saves its own row.
            if let Some(save) = program_edge
                .and_then(|ce| conv.site_facts.get(&ce.obligation_id()))
                .and_then(|f| f.rare().page_save.as_ref())
                && save.undecided
            {
                // Not even a write is sure to be possible here, so there is no operation.
                let mut e = CallEdge::base(ix, &r.id, &cs.id, &cs.id);
                e.dispatch_kind = DispatchKind::ImplicitTrigger;
                e.resolution = Resolution::Unknown(
                    crate::program::model::calls::UnknownReason::PageSaveUndecided,
                );
                e.unknown_method_name.clone_from(&save.changed_by);
                dataset_edges.push(e);
            } else if let Some(save) = program_edge
                .and_then(|ce| conv.site_facts.get(&ce.obligation_id()))
                .and_then(|f| f.rare().page_save.as_ref())
            {
                let (op, op_edges) = conv.page_save_operation(ix, r, cs, save, &event_flow, &mut c);
                dataset_edges.extend(op_edges);
                dataset_ops.ops.push((ri, vec![op]));
            }
            // ENG-12: a record operation on a function's returned record.
            if let Some(cr) = program_edge
                .and_then(|ce| conv.site_facts.get(&ce.obligation_id()))
                .and_then(|f| f.rare().call_result_record.as_ref())
            {
                let (mut op, op_edges) =
                    conv.call_result_operation(ix, r, cs, cr, &event_flow, &mut c);
                // ENG-26 (review): `record_types`' table-level rule for an
                // appended operation, which that pass never sees: a table
                // whose `TableType = Temporary` holds only temporary rows.
                if op
                    .table_id
                    .as_deref()
                    .is_some_and(|t| temporary_tables.contains(t))
                {
                    op.temp_state
                        .set(Some(crate::program::body::scope::ts_known(true)));
                }
                // ENG-479: a link-family operation writes Record Link; after the
                // receiver's own temporary state is known (`CopyLinks` onto a
                // temporary record writes nothing).
                crate::program::model::record_types::record_link_operation(&mut op);
                if cs.loop_condition() == Some(LoopCondition::While)
                    && let Some(l) = cs.loop_stack.last()
                {
                    dataset_ops.while_ops.push((ri, l.clone(), op.id.clone()));
                }
                dataset_edges.extend(op_edges);
                dataset_ops.ops.push((ri, vec![op]));
            }
        }
    }
    for (ri, r) in ws.routines.iter().enumerate() {
        for (oi, op) in r.record_operations.iter().enumerate() {
            // ENG-691: a quiet record operation (it fires no trigger, so the join keeps it out of
            // `ops`) that raises a platform event: `Rec.SetFilter` with a `%` token. Keyed by the
            // operation's id, where its guards are recorded.
            if let Some(pe) = j
                .quiet_ops
                .get(&(ri, oi))
                .filter(|ce| ce.obligation_kind() == ObligationKind::CallSite)
                .and_then(|ce| ce.obligation_site())
                .filter(|k| !platform_events_flattened.contains(k))
                .and_then(|k| platform_event_edges.get(&k))
            {
                edges.extend(conv.platform_events(
                    RoutineIx::of(ri),
                    r,
                    (op.id.as_str(), op.id.as_str()),
                    pe,
                    &event_flow,
                    &mut c,
                ));
            }
            if let Some(ce) = j.ops.get(&(ri, oi)) {
                c.adapter_program_trigger_ops += 1;
                // ENG-06: a trigger-capable op on a table that did not resolve.
                if let Some(f) = conv.site_facts.get(&ce.obligation_id()).map(|f| f.rare())
                    && let Some(how) = f.record_table_unresolved
                {
                    if conv.unknown_table_may_run(how, &f.open) {
                        edges.push(open_record_edge(RoutineIx::of(ri), r, op, &op.id));
                    } else if how == crate::program::resolve::full::UnresolvedTable::AnyTable
                        && f.open.iter().any(|b| {
                            matches!(b, crate::program::resolve::edge::OpenBound::Record { .. })
                        })
                    {
                        // A trigger-firing op on any table that no loaded table
                        // answers: a `no` here holds only within the loaded
                        // apps' triggers. (An op that fires no trigger rests on
                        // the table events only, which prove already states.)
                        loaded_only_tables.insert(r.stable_routine_id.clone());
                    }
                }
                edges.extend(conv.triggers(RoutineIx::of(ri), r, op, ce, &mut c));
                edges.extend(conv.table_events(
                    RoutineIx::of(ri),
                    r,
                    op,
                    ce,
                    &table_event_edges,
                    &event_flow,
                    &mut c,
                ));
                // ENG-691: a record operation that raises a platform event (`Rec.SetFilter`
                // with a `%` token, `Filter Helper Triggers.Make*Filter`): keyed by the
                // operation's id, where its guards are recorded, as its table events are.
                if ce.obligation_kind() == ObligationKind::CallSite
                    && let Some(pe) = ce
                        .obligation_site()
                        .filter(|k| !platform_events_flattened.contains(k))
                        .and_then(|k| platform_event_edges.get(&k))
                {
                    edges.extend(conv.platform_events(
                        RoutineIx::of(ri),
                        r,
                        (op.id.as_str(), op.id.as_str()),
                        pe,
                        &event_flow,
                        &mut c,
                    ));
                }
            } else if matches!(
                op.op.as_str(),
                "Insert" | "Modify" | "Delete" | "Validate" | "Rename"
            ) {
                // S3.5: no legacy fallback.
                c.adapter_l3_trigger_ops += 1;
            }
        }
    }
    edges.extend(dataset_edges);
    let upgraded_bindings = super::projection::last_per_key_pairs(bindings_per_site);
    // ENG-137: over every edge, before any cross-app split.
    let platform_sites = std::sync::Arc::new(super::calls::PlatformSites::of(&edges));
    // ENG-835: every caller's edges; a cross-app model is cut later (`cross_app_base_of`).
    let mut calls = ResolvedCalls::new(edges, super::calls::Coverage::Complete);
    calls.upgraded_bindings = upgraded_bindings;
    calls.diagnostics = diagnostics;
    calls.external_targets = conv.targets.into_inner();
    calls.background_starts = std::sync::Arc::new(background_starts);
    calls.loaded_only_tables = std::sync::Arc::new(loaded_only_tables);
    calls.platform_sites = platform_sites;
    // ENG-312, ENG-762: `expression_called` and `configured` stay empty here; they are set
    // at attach.
    (calls, c, dataset_ops)
}

/// What the resolution adds to the rows, for [`attach_program_calls`].
#[derive(Default)]
struct DatasetOps {
    /// B6: per row index, the platform's dataset operations of its call
    /// sites ([`Converter::dataset_operations`]), appended to the row's
    /// `record_operations`.
    ops: Vec<(usize, Vec<ModelRecordOperation>)>,
    /// ENG-784: (row, loop id, operation id) of the call-result operations in a `while`'s
    /// condition (`PLoop::condition_ops`).
    while_ops: Vec<(usize, String, String)>,
    /// ENG-08: the (row, call site) indexes whose XmlPort start may fail
    /// (`PCallSite::start_may_fail`).
    may_fail_sites: Vec<(usize, usize)>,
    /// ENG-09: the (row, call site) indexes of checked `Codeunit.Run`s
    /// (`PCallSite::checked_run`).
    checked_run_sites: Vec<(usize, usize)>,
    /// ENG-1059: the sites that run the object they stand in, with its kind
    /// (`PCallSiteRare::own_run`).
    own_run_sites: Vec<(usize, usize, ObjectKind)>,
    /// ENG-22: the sites that call the platform's `IsInWriteTransaction()`
    /// (`PCallSite::write_txn_query`).
    write_txn_query_sites: Vec<(usize, usize)>,
    /// ENG-464: the sites whose builtin may open a write transaction the engine
    /// does not model (`PCallSite::unmodelled_write_txn`).
    unmodelled_write_txn_sites: Vec<(usize, usize)>,
    /// ENG-679: the sites whose builtin may write a table no operation fact stands for
    /// (`PCallSiteRare::unmodelled_table_write`).
    unmodelled_table_write_sites: Vec<(usize, usize)>,
    /// ENG-345: the platform calls that raise an error, or may ([`super::call_raises::mark`]).
    raise_sites: Vec<(
        usize,
        usize,
        crate::program::resolve::raise_class::RaiseClass,
    )>,
    /// ENG-480: the `Record.Consistent` sites, each a mark or a clear
    /// (`PCallSite::consistent`).
    consistent_sites: Vec<(usize, usize, crate::record_ops::ConsistentSite)>,
    /// ENG-10: the sites that may start a `[TryFunction]` with the value used
    /// (`PCallSite::try_call`).
    try_call_sites: Vec<(usize, usize)>,
    /// ENG-266: the sites on a page or report bound to its own procedure
    /// (`PCallSite::runs_own_procedure`).
    own_procedure_sites: Vec<(usize, usize)>,
}

/// Where a route's target lives relative to the model (engine-switch S7.3).
enum Target<'a> {
    /// A routine the model holds: an edge to it.
    Model(&'a ModelRoutine),
    /// A primary-app routine the model lacks: the site fails (S3.1).
    MissingFromModel,
    /// Anything else: a dependency target, a builtin, an unresolved route.
    Outside,
}

/// Object lookup key shared by a graph `ObjectNodeId` and an
/// `AbiRoutineKey` (which spells the kind as lowercase `Debug` text).
type ObjectKey = (AppRef, String, ObjKey);

fn object_key(id: &ObjectNodeId) -> ObjectKey {
    (
        id.app,
        format!("{:?}", id.kind).to_ascii_lowercase(),
        id.key.clone(),
    )
}

struct Converter<'a> {
    primary: AppRef,
    /// The apps whose routines the model holds (S7.3): the primary app, or every
    /// app in a cross-app model.
    model_apps: HashSet<AppRef>,
    /// The cross-app model's symbol-only rows by program id (S7.3); empty otherwise.
    abi_rows: &'a crate::program::model::workspace::AbiRowIds,
    /// The row a symbol-only routine's string id stands for: the projection's
    /// class P pick (#160 step 11b §4.6, R6: the LAST row of the id).
    routine_pick: HashMap<&'a str, &'a ModelRoutine>,
    upgrade_dependency_bindings: bool,
    graph: &'a ProgramGraph,
    /// Interface implementers by identity (ENG-152), the resolver's candidate
    /// query over the same graph, for the interface sites' dispatch meta.
    interfaces: crate::program::resolve::interfaces::InterfaceImplementers,
    surface: &'a DeclSurface,
    /// The model's rows, indexed by `RoutineIx`.
    rows: &'a [ModelRoutine],
    /// J2's answer recorded at assembly (#160 §4.7): node -> the first
    /// non-symbol-only row at the node's declaration anchor whose `node_of` is
    /// that node (node-filtered since #160 step 11b §4.2).
    j2_row: &'a HashMap<RoutineNodeId, u32>,
    objects: HashMap<ObjectKey, &'a ObjectNode>,
    /// The primary app's objects by `(kind, folded name)` (S6.0): "is this
    /// receiver object ours?".
    primary_objects: std::collections::HashSet<(al_syntax::ir::ObjectKind, String)>,
    /// `ProgramReport::site_facts`: interfaces (S3.2) and receivers (S6.0).
    site_facts: crate::program::resolved::SiteFactsRef<'a>,
    /// The dependency target registry (S3.3): body state per dependency routine.
    registry: crate::program::registry::DependencyRegistry<'a>,
    /// The dependency targets reached so far, in edge order (S3.3). Pushed only
    /// once an edge is final, so a site that then fails leaves none behind.
    targets: std::cell::RefCell<Vec<crate::program::model::calls::ExternalTargetRef>>,
    /// Per node with a table-event guard: what every one of its rows exits on
    /// first thing (`ModelRoutine::table_event_exits`, intersected over the
    /// node's rows). Absent: nothing.
    table_event_exits: HashMap<RoutineNodeId, crate::program::table_event_guard::EntryExits>,
    /// ENG-06: what an operation on a table not known could run in the loaded
    /// program ([`OpenFamilies`]), built on first need.
    open_families: std::cell::OnceCell<OpenFamilies>,
}

/// ENG-06: the record-operation families (`insert`, `modify`, `delete`,
/// `rename`, `validate`) that some LOADED code can run for: a table trigger
/// of the family (`triggers`), and a readable subscriber to a table's
/// `OnBefore/OnAfter<Op>Event` (`events`). An operation on a table not known
/// may run any table's; when no loaded table has one, it runs none in the
/// world every answer states (the loaded apps; an unreadable subscriber is
/// B2's own gap), so it needs no open edge.
#[derive(Default)]
struct OpenFamilies {
    triggers: std::collections::HashSet<&'static str>,
    events: std::collections::HashSet<&'static str>,
    /// A loaded table (or table extension) whose code is not loaded (from
    /// symbols only): its triggers are unseen, so an operation that may hold
    /// any table may run code (owner answer q-20261111T044238-cead8f76:
    /// missing data is never absence). Subscribers in a symbol-only app are
    /// read from its symbols like any loaded subscriber (`events` above); an
    /// unreadable one is B2's own gap.
    opaque_table: bool,
}

impl OpenFamilies {
    fn of(graph: &ProgramGraph) -> Self {
        use al_syntax::IdentifierFoldExt;
        let family = |stem: &str| crate::program::resolve::edge::record_trigger_op(stem);
        let mut out = OpenFamilies {
            opaque_table: graph.objects.iter().any(|o| {
                matches!(
                    o.id.kind,
                    al_syntax::ir::ObjectKind::Table | al_syntax::ir::ObjectKind::TableExtension
                ) && o.tier == crate::snapshot::TrustTier::SymbolOnly
            }),
            ..OpenFamilies::default()
        };
        for r in graph.routines.iter() {
            if r.is_trigger
                && matches!(
                    r.id.object.kind,
                    al_syntax::ir::ObjectKind::Table | al_syntax::ir::ObjectKind::TableExtension
                )
                // `On<Op>`, and a table extension's `OnBefore<Op>`/`OnAfter<Op>`
                // (`OnBeforeValidate` on a field, `OnAfterInsert`, …).
                && let Some(f) = crate::program::resolve::edge::trigger_family(&r.id.name_lc)
            {
                out.triggers.insert(f);
            }
            for s in &r.event_subscribers {
                if s.is_unreadable() || !s.publisher_object_type.eq_fold_identifier("table") {
                    continue;
                }
                let event = s.event_name.fold_identifier();
                if let Some(f) = event
                    .strip_prefix("onbefore")
                    .or_else(|| event.strip_prefix("onafter"))
                    .and_then(|e| e.strip_suffix("event"))
                    .and_then(family)
                {
                    out.events.insert(f);
                }
            }
        }
        out
    }

    /// Whether an operation whose table did not resolve (`how`), bounded by
    /// `open` (`OpenBound::Record`: its triggers and table events;
    /// `OpenBound::RecordEvents`: its table events only), may run code. A table
    /// not loaded has triggers the engine cannot see, so a trigger-firing
    /// operation on it always may; so may any operation that may hold any table
    /// while a loaded table's code is not loaded (symbols only); any other
    /// trigger or event is loaded code.
    fn may_run(
        &self,
        how: crate::program::resolve::full::UnresolvedTable,
        open: &[crate::program::resolve::edge::OpenBound],
    ) -> bool {
        use crate::program::resolve::edge::OpenBound;
        use crate::program::resolve::full::UnresolvedTable;
        open.iter().any(|b| match b {
            OpenBound::Record { .. }
                if matches!(
                    how,
                    UnresolvedTable::NotLoaded | UnresolvedTable::CodeNotLoaded
                ) =>
            {
                true
            }
            // Any table, and one whose code is not loaded may run anything.
            OpenBound::Record { .. } | OpenBound::RecordEvents { .. }
                if how == UnresolvedTable::AnyTable && self.opaque_table =>
            {
                true
            }
            OpenBound::Record { op } => self.triggers.contains(op) || self.events.contains(op),
            OpenBound::RecordEvents { op } => self.events.contains(op),
            _ => false,
        })
    }
}

impl<'a> Converter<'a> {
    /// The model routine for a program source routine: a primary-app routine, or
    /// a dependency routine of a cross-app model (S7.3). J2's answer (the first
    /// non-symbol-only row at the node's declaration anchor whose `node_of` is
    /// the node; #160 step 11b §4.2), recorded at assembly (#160 §4.7).
    fn l3_routine(&self, id: &RoutineNodeId) -> Option<&'a ModelRoutine> {
        if !self.model_apps.contains(&id.object.app) {
            return None;
        }
        self.j2_row.get(id).map(|&ri| &self.rows[ri as usize])
    }

    /// Where a route's target lives relative to the model (S7.3).
    fn target(&self, route: &Route) -> Target<'a> {
        match &route.target {
            RouteTarget::Routine(id) => match self.l3_routine(id) {
                Some(r) => Target::Model(r),
                // A primary routine must be in the model: the site is an honest
                // unknown (S3.1).
                None if id.object.app == self.primary => Target::MissingFromModel,
                None => Target::Outside,
            },
            // A run into a workspace object with no entry trigger.
            RouteTarget::AbiSymbol { key } if key.app == self.primary => Target::Outside,
            RouteTarget::AbiSymbol { .. } => Self::route_routine_id(route)
                .and_then(|id| self.abi_rows.get(&id))
                .and_then(|row| self.routine_pick.get(row.as_str()).copied())
                .map_or(Target::Outside, Target::Model),
            RouteTarget::Builtin(_) | RouteTarget::Unresolved => Target::Outside,
        }
    }

    /// F3: what the background start at `cs` starts, when its program call
    /// `ce` resolved to a starter's catalog id (`background::starter_of_builtin`,
    /// so a procedure named `StartSession` is none); `None` for any other call.
    /// A literal codeunit is named by the object the start's own edge
    /// (`ObligationId::Background`, same site) reaches, which the resolver
    /// found from the caller's app as `Codeunit.Run` finds it. A literal the
    /// edge reaches no routine of (an id no object declares, a codeunit
    /// without `OnRun`) keeps its spelling: `Codeunit 50100`.
    fn background_start(
        &self,
        cs: &PCallSite,
        ce: &ClassifiedEdge,
        background_edges: &HashMap<(&RoutineNodeId, &CanonicalSpan, u64), &ClassifiedEdge>,
    ) -> Option<BackgroundStart> {
        use crate::program::resolve::background::{self as bg, StartTarget};
        let starter = ce.edge.routes.iter().find_map(|r| match &r.target {
            // ENG-659 (review r1): not one reading of two (a route that does not fire by default).
            // No output reaches this today (review r2): the model's start names a codeunit only at
            // a body-fact `BACKGROUND_TASK` row (`CurrPage.`/bare spelling), and neither pairs a
            // procedure with the platform starter yet (`CurrPage.` binds the platform; bare calls
            // are ENG-706, which must pin it).
            RouteTarget::Builtin(b) if r.fires_by_default() => bg::starter_of_builtin(b),
            _ => None,
        })?;
        if ce.obligation_kind() != ObligationKind::CallSite {
            return None;
        }
        let (caller, span, callee_fp) = ce.obligation_site()?;
        // The objects the start's edge reaches (an object is the same whether
        // its route is the failure codeunit's or not).
        let reached: Vec<&ObjectNode> = background_edges
            .get(&(caller, span, callee_fp))
            .into_iter()
            .flat_map(|e| e.edge.routes.iter())
            .filter_map(|r| {
                let key = match &r.target {
                    RouteTarget::Routine(rid) => object_key(&rid.object),
                    RouteTarget::AbiSymbol { key } => (
                        key.app,
                        key.object_type.clone(),
                        ObjKey::Id(key.object_number),
                    ),
                    _ => return None,
                };
                self.objects.get(&key).copied()
            })
            .collect();
        let arg = |idx: usize, failure: bool| -> Option<StartedCodeunit> {
            match bg::start_target_of_info(cs.argument_infos.get(idx), failure) {
                StartTarget::None => None,
                StartTarget::Dynamic => Some(StartedCodeunit::RunTime),
                StartTarget::Literal {
                    target_ref,
                    is_name,
                } => {
                    let declared = reached.iter().find(|o| {
                        if is_name {
                            o.name.fold_identifier() == target_ref.fold_identifier()
                        } else {
                            matches!(&o.id.key, ObjKey::Id(n) if n.to_string() == target_ref)
                        }
                    });
                    // Of a codeunit that isn't known, the namespace is part of its spelling (ENG-1302).
                    let written = (cs.argument_infos.get(idx))
                        .and_then(|a| a.text.split_once("::"))
                        .map(|(_, name)| name.trim())
                        .filter(|name| {
                            crate::program::body::features::namespaced_key(name).is_some()
                        });
                    let name = declared.map_or_else(
                        || written.map_or(target_ref.clone(), str::to_string),
                        |o| o.name.to_string(),
                    );
                    Some(StartedCodeunit::Literal(format!("Codeunit {name}")))
                }
            }
        };
        Some(BackgroundStart {
            codeunit: arg(starter.codeunit_arg, false).unwrap_or(StartedCodeunit::RunTime),
            on_failure: starter.failure_arg.and_then(|f| arg(f, true)),
        })
    }

    fn type_ref(&self, key: &ObjectKey) -> Option<ExternalTypeRef> {
        self.objects.get(key).map(|o| ExternalTypeRef {
            kind: format!("{:?}", o.id.kind),
            name: o.name.to_string(),
        })
    }

    /// The member call's receiver as the program resolver typed it (S6.0; it
    /// used to come from L3's receiver inference).
    fn receiver(
        &self,
        ce: &ClassifiedEdge,
    ) -> Option<&'a crate::program::resolve::full::ReceiverFact> {
        self.site_facts
            .get(&ce.obligation_id())
            .and_then(|f| f.receiver.as_ref())
    }

    /// The type a call into an object absent from the graph names: the
    /// object-typed receiver, or the `Kind::Name` of an object run.
    fn named_type_ref(&self, cs: &PCallSite, ce: &ClassifiedEdge) -> Option<ExternalTypeRef> {
        use crate::program::resolve::full::ReceiverFactType;
        match &cs.callee {
            PCallee::ObjectRun {
                object_kind,
                target_ref: Some(t),
                ..
            } => Some(ExternalTypeRef {
                kind: object_kind.clone(),
                name: t.clone(),
            }),
            PCallee::Member { .. } => match &self.receiver(ce)?.ty {
                ReceiverFactType::Object { kind, name } => Some(ExternalTypeRef {
                    kind: format!("{kind:?}"),
                    name: name.clone(),
                }),
                _ => None,
            },
            _ => None,
        }
    }

    /// One matched call site → its edges and bindings (B7). `None` when a
    /// workspace callee has no L3 routine: the caller falls back to L3.
    fn call(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        cs: &PCallSite,
        ce: &ClassifiedEdge,
        c: &mut SiteCensus,
    ) -> Option<(Vec<CallEdge>, Vec<UpgradedBinding>)> {
        // ENG-173: where the platform operation may run instead (both can take the call; alc's
        // ranking is not modelled), the call to the table's procedure may not run: `Maybe`, never
        // `Resolved` (sol r2: `Find('-')` runs the platform on BC over a user `Find(Text)`).
        let both = ce.edge.kind == EdgeKind::ImplicitTrigger
            && self
                .site_facts
                .get(&ce.obligation_id())
                .is_some_and(|f| f.rare().table_procedure.is_some());
        let (mut edges, bindings) = self.call_edges(ix, r, cs, ce, c)?;
        if both {
            for e in &mut edges {
                if e.resolution == Resolution::Resolved {
                    e.resolution = Resolution::Maybe;
                }
            }
        }
        Some((edges, bindings))
    }

    fn call_edges(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        cs: &PCallSite,
        ce: &ClassifiedEdge,
        c: &mut SiteCensus,
    ) -> Option<(Vec<CallEdge>, Vec<UpgradedBinding>)> {
        // ENG-173: the walk's call site of a record operation a table procedure may take pairs
        // with the operation's own edge (its triggers); the call reaches the procedure's routes
        // (`RareSiteFacts::table_procedure`), as an ordinary method call.
        let as_call;
        let own = (self.site_facts.get(&ce.obligation_id()))
            .filter(|_| ce.edge.kind == EdgeKind::ImplicitTrigger)
            .and_then(|f| f.rare().table_procedure.as_ref());
        let ce = match own {
            Some(own) => {
                let mut x = ce.clone();
                x.edge.kind = EdgeKind::Call;
                x.edge.shape = own.shape;
                x.edge.completeness = SetCompleteness::Complete;
                x.edge.routes = own.routes.clone();
                as_call = x;
                &as_call
            }
            None => ce,
        };
        let edge = &ce.edge;
        let mut state = initial_binding_state(cs);
        let is_run = edge.kind == EdgeKind::Run;
        // Dispatch kind from the L2 callee shape (ruling 4). A `Page.RunModal(..)`
        // style member call the program engine sees as a run takes the run kind
        // its receiver keyword names.
        let mut e = CallEdge::base(ix, &r.id, &cs.id, &cs.operation_id);
        e.dispatch_kind = match &cs.callee {
            // ENG-1059: a bare `Run()` that runs its own object, as `this.Run()`.
            PCallee::Bare { .. }
                if self
                    .site_facts
                    .get(&ce.obligation_id())
                    .is_some_and(|f| f.rare().own_run.is_some()) =>
            {
                DispatchKind::Method
            }
            PCallee::Bare { .. } => DispatchKind::Direct,
            PCallee::Member { receiver, .. }
                if is_run
                    && matches!(
                        receiver.fold_identifier().as_str(),
                        "codeunit" | "page" | "report"
                    ) =>
            {
                object_run_dispatch_kind(match receiver.fold_identifier().as_str() {
                    "page" => "Page",
                    "report" => "Report",
                    _ => "Codeunit",
                })
            }
            PCallee::Member { .. } => DispatchKind::Method,
            PCallee::ObjectRun { object_kind, .. } => object_run_dispatch_kind(object_kind),
            PCallee::Unknown => DispatchKind::Unresolved,
        };
        // B4: the resolver's one rule for a call that starts an object.
        e.starts_object = self
            .site_facts
            .get(&ce.obligation_id())
            .map_or_else(Default::default, |f| f.starts_object);
        let external = if is_run {
            Resolution::Opaque
        } else {
            Resolution::ExternalTarget
        };
        // S9.0d: the one `Multicast` a call site gets is an object run
        // (`resolver::dispatch_entry_trigger`): it reaches EVERY entry trigger,
        // the base object's and each extension's, so each route is its own
        // edge. An empty one is a run of an object whose source declares no
        // entry trigger: L3's run shape, `Opaque`, with no callee to name.
        if edge.shape == DispatchShape::Multicast {
            // ENG-828: a page run also runs its parts' triggers (a site fact,
            // `RareSiteFacts::part_triggers`), each an edge of this site too.
            let parts: &[crate::program::resolve::edge::Route] = self
                .site_facts
                .get(&ce.obligation_id())
                .map_or(&[], |f| f.rare().part_triggers.as_slice());
            let mut part_edges = Vec::with_capacity(parts.len());
            for route in parts {
                let mut one = e.clone();
                self.route_into(&mut one, route, cs, ce, external, is_run, &mut state, c)?;
                part_edges.push(one);
            }
            if edge.routes.is_empty() {
                // The L3 shape of a run that reaches no entry trigger, as it
                // was when the resolver still invented an Opaque trigger route
                // for one: into our own app, the run kind with no external
                // type; into a dependency, an external callee of that object.
                let target = self
                    .site_facts
                    .get(&ce.obligation_id())
                    .and_then(|f| f.rare().run_target.as_ref());
                // A run of an object whose SOURCE is loaded and declares no
                // trigger the run reaches (`resolver::run_triggers`) runs no
                // AL code: the platform shows the page or runs the object,
                // nothing is unknown. Was `Opaque`, which `prove` blocks on.
                let source_loaded = target.and_then(|t| self.graph.object(t)).is_some_and(|o| {
                    o.tier != crate::snapshot::TrustTier::SymbolOnly && !o.parse_incomplete
                });
                match target {
                    // The edge keeps naming the object it runs.
                    Some(t) if source_loaded => {
                        if t.app == self.primary {
                            c.adapter_workspace_run_no_entry += 1;
                            e.dispatch_kind = object_run_dispatch_kind(match t.kind {
                                // A table: `Page.Run(0, Rec)` of a table with
                                // no lookup page (`resolve::full`).
                                ObjectKind::Page | ObjectKind::Table => "Page",
                                ObjectKind::Report => "Report",
                                _ => "Codeunit",
                            });
                        }
                        e.resolution = Resolution::Builtin;
                        e.external_type_ref = self.type_ref(&object_key(t));
                    }
                    Some(t) if t.app != self.primary => {
                        e.resolution = external;
                        e.external_type_ref = self.type_ref(&object_key(t));
                    }
                    _ => {
                        c.adapter_workspace_run_no_entry += 1;
                        e.dispatch_kind = object_run_dispatch_kind(match target.map(|t| t.kind) {
                            Some(ObjectKind::Page) => "Page",
                            Some(ObjectKind::Report) => "Report",
                            _ => "Codeunit",
                        });
                        e.resolution = Resolution::Opaque;
                    }
                }
                let mut edges = vec![e];
                edges.extend(part_edges);
                return Some((edges, state.bindings));
            }
            let mut edges = Vec::with_capacity(edge.routes.len() + part_edges.len());
            for route in &edge.routes {
                let mut one = e.clone();
                self.route_into(&mut one, route, cs, ce, external, is_run, &mut state, c)?;
                edges.push(one);
            }
            edges.extend(part_edges);
            return Some((edges, state.bindings));
        }
        // A direct call to a split subscriber: one edge per declaration
        // (`split_decls`), each a possible build.
        if edge.shape == DispatchShape::Exact
            && edge.routes.len() > 1
            && self.routes_are_declarations_of_one_routine(&edge.routes)
        {
            let mut edges = Vec::with_capacity(edge.routes.len());
            for route in &edge.routes {
                let mut one = e.clone();
                self.route_into(&mut one, route, cs, ce, external, is_run, &mut state, c)?;
                edges.push(one);
            }
            return Some((edges, state.bindings));
        }
        // S3.6: no route is cut. A call edge with several routes outside an
        // interface or a run (the split above; ENG-173/707/659's two-reading
        // edges; a table's own overload set the record rule makes `Exact`)
        // converts as the closed candidate set it is, never as its first route.
        // ENG-708: a two-reading edge converts so by design; counted apart from losses. Keyed on
        // the shapes `mark_two_readings` makes, so no other conditional multi-route edge leaves
        // `losses()`: every route `SomeBuilds` (ENG-651/659, the build decides) with at most one
        // platform route, or every route `AmbiguousDispatch` with exactly one platform route
        // (ENG-173/707, the argument types decide). A table's own overload set also carries
        // `AmbiguousDispatch` and can reach here as an Exact edge with no platform route (review
        // r1, Opus P2): it stays a loss.
        let platform_routes = edge
            .routes
            .iter()
            .filter(|r| matches!(r.target, RouteTarget::Builtin(_)))
            .count();
        let all_have = |c: Condition| edge.routes.iter().all(|r| r.conditions.contains(&c));
        let two_reading = edge.shape == DispatchShape::Exact
            && edge.routes.len() > 1
            && ((all_have(Condition::SomeBuilds) && platform_routes <= 1)
                || (all_have(Condition::AmbiguousDispatch) && platform_routes == 1));
        let shape = match edge.shape {
            DispatchShape::Exact if edge.routes.len() > 1 => {
                if two_reading {
                    c.adapter_two_reading_sites += 1;
                } else {
                    c.adapter_multi_route_sites += 1;
                }
                DispatchShape::AmbiguousOverload
            }
            s => s,
        };
        match shape {
            DispatchShape::Polymorphic => {
                let edges = self.interface(ix, r, cs, ce, &mut state, c)?;
                return Some((edges, state.bindings));
            }
            // ENG-1243: where the build chooses, each candidate may be the one, as here.
            DispatchShape::AmbiguousOverload | DispatchShape::OverloadByBuild => {
                let mut ids = Vec::new();
                let mut dep_ref = None;
                let mut dep_routes = Vec::new();
                for route in &edge.routes {
                    match self.target(route) {
                        Target::Model(m) => ids.push(m.id.clone()),
                        Target::MissingFromModel => return None,
                        Target::Outside => {
                            dep_ref = dep_ref.or_else(|| self.dependency_ref(route));
                            dep_routes.push(route);
                        }
                    }
                }
                ids.sort();
                // The site converts (no `?` below): keep each dependency
                // candidate's identity (S3.6).
                for route in dep_routes {
                    if self.record_target(&cs.id, route) {
                        c.adapter_ambiguous_dependency_candidates += 1;
                    } else if (two_reading || shape == DispatchShape::OverloadByBuild)
                        && matches!(route.target, RouteTarget::Builtin(_))
                    {
                        c.adapter_two_reading_platform_routes += 1;
                    } else {
                        c.adapter_routes_dropped += 1;
                    }
                }
                if ids.is_empty()
                    && let Some(type_ref) = dep_ref
                {
                    // Every candidate is in a dependency: a dependency callee.
                    e.resolution = external;
                    e.external_type_ref = type_ref;
                } else {
                    e.resolution = Resolution::Ambiguous;
                    let why = if shape == DispatchShape::OverloadByBuild {
                        OpenChoice::OverloadByBuild
                    } else {
                        OpenChoice::Other
                    };
                    e.target = CallTarget::OneOf { ids, why };
                }
            }
            DispatchShape::DynamicOpen => {
                e.dispatch_kind = DispatchKind::Dynamic;
                e.resolution = Resolution::Unknown(if is_run {
                    ModelReason::DynamicObjectRunTarget
                } else {
                    ModelReason::DynamicReceiver
                });
            }
            DispatchShape::Exact | DispatchShape::Multicast => match edge.routes.first() {
                None => {
                    c.adapter_empty_route_sites += 1;
                    e.resolution = Resolution::Unknown(ModelReason::CalleeUnknown);
                }
                Some(route) => {
                    self.route_into(&mut e, route, cs, ce, external, is_run, &mut state, c)?
                }
            },
        }
        if e.resolution == Resolution::Ambiguous {
            mark_bindings_ambiguous(&mut state);
        }
        if e.resolution == Resolution::ExternalTarget {
            // L3 gives a record receiver's dependency callee
            // `Unknown(RecordTableProcedure)` ("unresolved-call"); an
            // object receiver's is already `ExternalTarget`. Count both.
            use crate::program::resolve::full::ReceiverFactType;
            match self.receiver(ce).map(|f| &f.ty) {
                Some(ReceiverFactType::Record { .. }) => c.adapter_external_record_receiver += 1,
                Some(ReceiverFactType::Object { .. }) => c.adapter_external_object_receiver += 1,
                _ => c.adapter_external_other += 1,
            }
        }
        Some((vec![e], state.bindings))
    }

    /// Whether every route is a declaration of one split routine.
    fn routes_are_declarations_of_one_routine(
        &self,
        routes: &[crate::program::resolve::edge::Route],
    ) -> bool {
        let declarations = &self.graph.workspace_rows.declarations;
        let base = |r: &crate::program::resolve::edge::Route| match &r.target {
            RouteTarget::Routine(id) => declarations.base_of(id).map(|(b, _)| b.clone()),
            _ => None,
        };
        let Some(first) = routes.first().and_then(base) else {
            return false;
        };
        routes.iter().all(|r| base(r).as_ref() == Some(&first))
    }

    /// One route of a call site into `e`: its callee, resolution and kind.
    /// `None` when a workspace callee has no L3 routine (the caller falls back
    /// to L3).
    #[allow(clippy::too_many_arguments)]
    fn route_into(
        &self,
        e: &mut CallEdge,
        route: &crate::program::resolve::edge::Route,
        cs: &PCallSite,
        ce: &ClassifiedEdge,
        external: Resolution,
        is_run: bool,
        state: &mut BindingState,
        c: &mut SiteCensus,
    ) -> Option<()> {
        match (self.target(route), &route.target) {
            (Target::MissingFromModel, _) => return None,
            (Target::Model(callee), _) => {
                let id = Self::route_routine_id(route)?;
                let _ = upgrade_bindings(state, callee, &cs.id);
                e.target = CallTarget::One(callee.id.clone());
                e.resolution = Resolution::Resolved;
                // B6 round 2: a run reaches a per-record trigger (a report's
                // `OnAfterGetRecord`, …) that may not run at all. A call site
                // reaches a trigger only through a run.
                if callee.kind == "trigger"
                    && (crate::program::resolve::resolver::run_trigger_may_not_run(
                        id.object.kind,
                        id.name_lc.as_str(),
                        crate::program::resolve::resolver::TriggerLevel::of_routine(&id),
                    ) || self.request_page_cancel_skips(ce, &id)
                        // ENG-828: a page reached through an ambiguous part may be another.
                        || route
                            .conditions
                            .contains(&crate::program::resolve::edge::Condition::AmbiguousDispatch))
                {
                    e.fires = Some(crate::engine::l4::combined_graph::TriggerFires::Maybe);
                }
                if let PCallee::Member { method, .. } | PCallee::Bare { name: method } = &cs.callee
                {
                    if method.fold_identifier() == "run"
                        && id.object.kind == al_syntax::ir::ObjectKind::Codeunit
                        && id.name_lc == "onrun"
                    {
                        // `CuVar.Run()` lands on OnRun: L3's codeunit-run shape.
                        e.dispatch_kind = DispatchKind::CodeunitRun;
                    } else if e.dispatch_kind == DispatchKind::Method {
                        e.receiver_type = self.receiver(ce).and_then(|f| f.type_text.clone());
                    }
                }
            }
            (Target::Outside, RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }) => {
                e.resolution = external;
                e.external_type_ref = self.dependency_ref(route).flatten();
                self.record_target(&cs.id, route);
                if self.upgrade_dependency_bindings {
                    self.upgrade_dependency(state, route, &cs.id, c);
                }
            }
            (Target::Outside, RouteTarget::Builtin(_)) => {
                e.dispatch_kind = DispatchKind::Builtin;
                e.resolution = Resolution::Builtin;
            }
            (Target::Outside, RouteTarget::Unresolved) => {
                let reason = match route.evidence {
                    Evidence::Unknown(reason) => reason,
                    _ => PReason::IndexIntegrationGap,
                };
                let member_decline =
                    member_reason(reason) && self.receiver_outside_workspace(ce, route);
                if member_decline {
                    c.adapter_external_member_decline += 1;
                }
                // A run's entry trigger is "ambiguous" only when it is
                // ABI-collapse-marked: a dependency object.
                if reason == PReason::ObjectNotInGraph
                    || reason == PReason::AbiCollapsedOverload
                    || (is_run && reason == PReason::OverloadAmbiguous)
                    || member_decline
                {
                    e.resolution = external;
                    e.external_type_ref = self.named_type_ref(cs, ce);
                } else {
                    e.resolution = map_unknown(reason);
                    // L3 spells an unresolved bare call `Unresolved`.
                    if matches!(cs.callee, PCallee::Bare { .. })
                        && matches!(e.resolution, Resolution::Unknown(_))
                    {
                        e.dispatch_kind = DispatchKind::Unresolved;
                    }
                }
            }
        }
        Some(())
    }

    /// Stage 2: upgrade a dependency callee's bindings with its parameter
    /// `var`-ness (code map A4), as `upgrade_bindings` does for a workspace
    /// callee. A source dependency's comes from its declaration
    /// (`DeclSurface`); a symbol-only routine's from `AbiParams::Complete`
    /// only. `Missing` and `CollapsedUntrusted` leave the bindings
    /// `"unresolved-callee"`, as does a route with no routine behind it
    /// (the placeholder key of a run into an object with no entry trigger).
    /// Counted per source kind only when a binding actually changed (or, for
    /// the untrusted kinds, would have: an `"unresolved-callee"` binding sits
    /// within the callee's arity).
    fn upgrade_dependency(
        &self,
        state: &mut BindingState,
        route: &Route,
        callsite_id: &str,
        c: &mut SiteCensus,
    ) {
        let Some(id) = Self::route_routine_id(route) else {
            return;
        };
        let node = self
            .graph
            .routines
            .binary_search_by(|probe| probe.id.cmp(&id))
            .ok()
            .map(|i| &self.graph.routines[i]);
        let (by_ref, counter): (Vec<bool>, &mut usize) = match (self.surface.get(&id), node) {
            (Some(meta), _) => (
                meta.params.iter().map(|p| p.by_ref).collect(),
                &mut c.adapter_dep_bindings_source,
            ),
            (None, Some(n)) => match &n.abi_params {
                AbiParams::Complete(ps) => (
                    ps.iter().map(|p| p.is_var).collect(),
                    &mut c.adapter_dep_bindings_symbol,
                ),
                // No trusted var-ness: change nothing. Count a site the
                // upgrade would have touched: an `"unresolved-callee"`
                // binding within the callee's arity (`UNKNOWN_ARITY`, a
                // real `Missing` routine's, covers every position).
                AbiParams::CollapsedUntrusted => {
                    if has_unresolved_below(state, id.params_count) {
                        c.adapter_dep_bindings_collapsed += 1;
                    }
                    return;
                }
                AbiParams::Missing => {
                    if has_unresolved_below(state, id.params_count) {
                        c.adapter_dep_bindings_missing += 1;
                    }
                    return;
                }
            },
            // No routine behind the route: the placeholder key of a run
            // into a dependency object with no entry trigger.
            (None, None) => {
                if has_unresolved_below(state, usize::MAX) {
                    c.adapter_dep_bindings_no_routine += 1;
                }
                return;
            }
        };
        let before = state.bindings.clone();
        let _ = upgrade_bindings_with(state, |i| by_ref.get(i).copied(), callsite_id);
        if state.bindings != before {
            *counter += 1;
        }
    }

    /// For a route into a dependency (a routine outside the workspace app,
    /// or an ABI symbol): `Some(type ref of its object)`; an ABI symbol in
    /// the workspace app (a run into an object with no entry trigger) is
    /// `Some(None)`. `None` for any other route.
    fn dependency_ref(&self, route: &Route) -> Option<Option<ExternalTypeRef>> {
        match &route.target {
            RouteTarget::Routine(id) if id.object.app != self.primary => {
                Some(self.type_ref(&object_key(&id.object)))
            }
            // A workspace object with no entry trigger (an opaque run into
            // our own app): no external type to name.
            RouteTarget::AbiSymbol { key } if key.app == self.primary => Some(None),
            RouteTarget::AbiSymbol { key } => {
                Some(self.type_ref(&(key.app, key.object_type.clone(), key.object_node_key())))
            }
            _ => None,
        }
    }

    /// True when a member-lookup decline happened on an object outside the
    /// workspace: the route's receiver tier says so, or the resolver's receiver
    /// fact (S6.0) names an object the primary app does not declare, or a table
    /// that is unresolved or not the primary app's. Such a callee is a
    /// dependency callee.
    fn receiver_outside_workspace(&self, ce: &ClassifiedEdge, route: &Route) -> bool {
        use crate::program::resolve::full::ReceiverFactType;
        if let Some(tier) = route.receiver_tier {
            return tier != TrustTier::Workspace;
        }
        match self.receiver(ce).map(|f| &f.ty) {
            Some(ReceiverFactType::Object { kind, name }) => !self
                .primary_objects
                .contains(&(*kind, name.fold_identifier())),
            Some(ReceiverFactType::Record { table }) => {
                table.as_ref().is_none_or(|t| t.app != self.primary)
            }
            _ => false,
        }
    }

    /// The program routine a dependency route names: its own id for a source
    /// routine, rebuilt from the ABI key (as `abi_ingest` builds an ABI routine's
    /// id) for a symbol-only one. `None` for any other route.
    fn route_routine_id(route: &Route) -> Option<RoutineNodeId> {
        match &route.target {
            RouteTarget::Routine(id) => Some(id.clone()),
            RouteTarget::AbiSymbol { key } => Some(RoutineNodeId {
                object: route.target_object()?,
                name_lc: key.routine_name_lc.as_str().into(),
                // ABI routines are object-level (`abi_ingest`).
                enclosing_member_lc: None,
                params_count: key.params_count,
                sig_fp: key.param_type_fp,
                request_page: false,
            }),
            _ => None,
        }
    }

    /// Record that site `site_id` (a call site, or a record operation) reaches
    /// the dependency routine `route` names (S3.3, S3.6), with that routine's
    /// body state from the registry. `false` when the route names no routine.
    fn record_target(&self, site_id: &str, route: &Route) -> bool {
        let Some(id) = Self::route_routine_id(route) else {
            return false;
        };
        let target = crate::program::model::model_routine_key(self.graph, &id);
        let body = self.registry.target(&id).map(|t| t.body);
        self.targets
            .borrow_mut()
            .push(crate::program::model::calls::ExternalTargetRef {
                callsite_id: site_id.to_string(),
                target,
                body,
            });
        true
    }

    /// The model's object id for a program object.
    fn model_object_id(&self, id: &ObjectNodeId) -> String {
        crate::program::model::model_object_id(self.graph, id)
    }

    /// An interface (Polymorphic) edge, converted from the PROGRAM engine alone
    /// (engine-switch S3.2; it used to read L3's receiver inference and symbol
    /// table):
    /// - one `Interface`+`Maybe` edge per workspace implementer, sorted by `to`;
    /// - one to-less `Interface`+`ExternalTarget` edge per DEPENDENCY implementer
    ///   object (its body is not in the model), sorted, with its
    ///   `external_type_ref` — these routes used to be dropped;
    /// - ENG-1243: one `Ambiguous` edge with the overloads of which the build
    ///   chooses (`Condition::SomeBuilds`) as its candidates;
    /// - with no implementer reached, one to-less `Unknown(InterfaceNoImpl)` edge.
    ///
    /// `dispatch_meta` (on the first edge) names the interface the program
    /// resolver dispatched over (`ProgramReport::interface_sites`), counts every
    /// codeunit implementing it in the whole program, lists the ones no route
    /// reached as `"not-found"`, and lists the implementing enums. Bindings:
    /// ambiguous.
    fn interface(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        cs: &PCallSite,
        ce: &ClassifiedEdge,
        state: &mut BindingState,
        c: &mut SiteCensus,
    ) -> Option<Vec<CallEdge>> {
        mark_bindings_ambiguous(state);
        let mut callees: Vec<&ModelRoutine> = Vec::new();
        let mut by_build: Vec<&ModelRoutine> = Vec::new();
        let mut dependency: Vec<ObjectNodeId> = Vec::new();
        for route in &ce.edge.routes {
            match (self.target(route), &route.target) {
                (Target::Model(m), _) if route.conditions.contains(&Condition::SomeBuilds) => {
                    by_build.push(m)
                }
                (Target::Model(m), _) => callees.push(m),
                // A workspace implementer with no model routine: the whole site
                // is an honest unknown (S3.1).
                (Target::MissingFromModel, _) => return None,
                (Target::Outside, _) => {
                    // An implementer the resolver could not resolve (`None`): it is
                    // listed in `unresolved_impls` below (no route reached its object).
                    if let Some(object) = route.target_object() {
                        dependency.push(object);
                    }
                }
            }
        }
        callees.sort_by(|a, b| a.id.cmp(&b.id));
        callees.dedup_by(|a, b| a.id == b.id);
        by_build.sort_by(|a, b| a.id.cmp(&b.id));
        by_build.dedup_by(|a, b| a.id == b.id);
        dependency.sort();
        dependency.dedup();
        // The site converts (no `?` below): record each dependency route's
        // routine (S3.3).
        for route in &ce.edge.routes {
            if !matches!(self.target(route), Target::Model(_)) {
                self.record_target(&cs.id, route);
            }
        }
        c.adapter_interface_dependency_impls += dependency.len();

        let facts = self.site_facts.get(&ce.obligation_id()).map(|f| f.rare());
        let name_lc = facts.and_then(|f| f.interface.clone()).unwrap_or_default();
        // ENG-152: the interfaces the receiver bound to at the site, as the
        // resolver dispatched (the same candidate query: `self.interfaces`).
        let (iref, binding) = facts
            .and_then(|f| f.interface_binding.clone())
            .unwrap_or_else(|| (name_lc.as_str().into(), InterfaceBinding::Unbound));
        let bound: Vec<&ObjectNode> = binding
            .ids()
            .iter()
            .filter_map(|id| self.graph.object(id))
            .collect();
        let interface_name = bound
            .iter()
            .min_by_key(|o| o.id.app != self.primary)
            .map_or_else(|| name_lc.clone(), |o| o.name.to_string());
        // G29: every interface the receiver may name is the cataloged one. An
        // `Unseen` binding may name an interface no loaded app declares (review,
        // sol), so it never qualifies.
        let publisher_scoped = !bound.is_empty()
            && !matches!(binding, InterfaceBinding::Unseen(_))
            && bound.iter().all(|o| {
                let guid = &self.graph.apps.resolve(o.id.app).guid;
                let n = o.name.fold_identifier();
                crate::program::model::calls::PUBLISHER_SCOPED_INTERFACES
                    .iter()
                    .any(|(g, c)| guid.eq_ignore_ascii_case(g) && *c == n)
            });
        let by_id = |ids: Vec<ObjectNodeId>| -> Vec<&ObjectNode> {
            let mut v: Vec<&ObjectNode> =
                ids.iter().filter_map(|id| self.graph.object(id)).collect();
            v.sort_by(|a, b| a.id.cmp(&b.id));
            v
        };
        // ENG-142 (review, Fable): the implementers of every interface derived
        // from these implement them too, as the edge's routes count them.
        let impls = by_id(self.interfaces.for_binding(false, &binding, &iref));
        // Every enum and enum extension implementing them (open ones too: the
        // closed-enum bucket is not the inventory), each reference bound from
        // its own app.
        let enum_implementers: Vec<&ObjectNode> = {
            let mut v: Vec<&ObjectNode> = self
                .graph
                .objects
                .iter()
                .filter(|o| matches!(o.id.kind, ObjectKind::Enum | ObjectKind::EnumExtension))
                .filter(|o| {
                    o.implements
                        .iter()
                        .any(|r| match self.graph.bind_interface(o.id.app, r) {
                            // By name alone, as the unbound bucket (review, sol).
                            InterfaceBinding::Unbound => {
                                binding.may_be_unloaded()
                                    && crate::program::graph::interface_name_key(&r.name)
                                        == crate::program::graph::interface_name_key(&iref.name)
                            }
                            b => b.ids().iter().any(|k| {
                                binding
                                    .ids()
                                    .iter()
                                    .any(|base| self.interfaces.is_or_derives(k, base))
                            }),
                        })
                })
                .collect();
            v.sort_by(|a, b| a.id.cmp(&b.id));
            v
        };
        let reached = |o: &ObjectNode| {
            let object_id = self.model_object_id(&o.id);
            let mut in_model = callees.iter().chain(&by_build);
            in_model.any(|t| t.object_id == object_id) || dependency.contains(&o.id)
        };
        // G24: also a closed enum mapping a value to a codeunit outside the
        // program: that value dispatches to code no route reaches.
        // G30: a site closed over the codeunits an object global can hold
        // dropped its routes to every other implementer on purpose: those are
        // not unreached.
        let holder_closed = facts.is_some_and(|f| {
            !f.interface_closed_over.is_empty()
                && f.interface_closed_over
                    .iter()
                    .all(|o| o.kind == ObjectKind::Codeunit)
        });
        let unresolved_impls: Vec<(String, String)> = impls
            .iter()
            .filter(|o| !holder_closed && !reached(o))
            .map(|o| (self.model_object_id(&o.id), "not-found".to_string()))
            .chain(facts.into_iter().flat_map(|f| {
                f.interface_unmapped_enums.iter().map(|e| {
                    (
                        self.model_object_id(e),
                        "enum-implementation-not-found".to_string(),
                    )
                })
            }))
            .collect();
        // #264 (spec §5): closed only when every candidate is in the model, the
        // rule `test_coverage` applies, so every MODEL reader (combined graph,
        // snapshot, prove/digest, test coverage) agrees. The resolver's edge can
        // still be `Complete` when it is not: a route to a symbol-only or
        // out-of-model implementer is a closed candidate set (the program
        // graph's view, read by graphify's `open_world_reason`), but its body is
        // outside the model, so the model keeps the site open.
        let mut closed_over: Vec<String> = match facts {
            Some(f) if dependency.is_empty() && unresolved_impls.is_empty() => f
                .interface_closed_over
                .iter()
                .map(|o| self.model_object_id(o))
                .collect(),
            _ => Vec::new(),
        };
        closed_over.sort();
        let meta = DispatchMeta {
            interface_name,
            total_impls: impls.len(),
            unresolved_impls,
            enum_implementers: enum_implementers
                .iter()
                .map(|o| self.model_object_id(&o.id))
                .collect(),
            closed_over,
            publisher_scoped,
        };
        let base = || {
            let mut e = CallEdge::base(ix, &r.id, &cs.id, &cs.operation_id);
            e.dispatch_kind = DispatchKind::Interface;
            e
        };
        if callees.is_empty() && dependency.is_empty() && by_build.is_empty() {
            let mut e = base();
            e.resolution = Resolution::Unknown(ModelReason::InterfaceNoImpl);
            e.dispatch_meta = Some(meta);
            return Some(vec![e]);
        }
        let mut out: Vec<CallEdge> = callees
            .iter()
            .map(|t| {
                let mut e = base();
                e.target = CallTarget::One(t.id.clone());
                e.resolution = Resolution::Maybe;
                e
            })
            .collect();
        out.extend(dependency.iter().map(|o| {
            let mut e = base();
            e.resolution = Resolution::ExternalTarget;
            e.external_type_ref = self.type_ref(&object_key(o));
            e
        }));
        if !by_build.is_empty() {
            let mut e = base();
            e.dispatch_kind = DispatchKind::Method;
            e.resolution = Resolution::Ambiguous;
            e.target = CallTarget::OneOf {
                ids: by_build.iter().map(|t| t.id.clone()).collect(),
                why: OpenChoice::OverloadByBuild,
            };
            out.push(e);
        }
        out[0].dispatch_meta = Some(meta);
        Some(out)
    }

    /// A matched record op's program `ImplicitTrigger` edge → one edge per
    /// workspace trigger route, sorted by `to`. The program fan-out does not
    /// apply the site rules L3 and `implicit_trigger_route_applicable` apply,
    /// so they are applied here: an explicit `RunTrigger = false` fires
    /// nothing, and a `Validate` fires only its own field's `OnValidate`.
    /// `Validate` and `Rename` → `Resolved`, every other op → `Maybe`
    /// (`implicit_edges::trigger_mapping`).
    fn triggers(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        op: &ModelRecordOperation,
        ce: &ClassifiedEdge,
        c: &mut SiteCensus,
    ) -> Vec<CallEdge> {
        self.trigger_edges(ix, r, op, &ce.edge.routes, c)
    }

    /// B6 (engine limits L20): the record operations the platform performs
    /// when call site `cs` runs a report, XmlPort or query (`run`, the
    /// resolver's [`crate::program::resolve::dataset::DatasetRun`]), each
    /// anchored at the call site with its reason, plus the trigger and
    /// table-event edges each insert or modify reaches. An operation on an item
    /// whose table does not resolve, or of an object whose dataset is not known,
    /// has no table: every answer reads it as "table not resolved", never "no".
    #[allow(clippy::too_many_arguments)]
    fn dataset_operations(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        cs: &PCallSite,
        run: &crate::program::resolve::dataset::DatasetRun,
        event_flow: &HashMap<&RoutineNodeId, &ClassifiedEdge>,
        c: &mut SiteCensus,
    ) -> (Vec<ModelRecordOperation>, Vec<CallEdge>) {
        use crate::program::body::features::PTempState;
        let object_text = |id: &ObjectNodeId| match self.graph.object(id) {
            Some(o) => format!(
                "{} \"{}\"",
                crate::program::body::ir_walk::ir_object_type(&id.kind).unwrap_or("Object"),
                o.name
            ),
            None => format!("{:?}", id.kind),
        };
        let run_text = object_text(&run.object);
        let (mut ops, mut edges) = (Vec::new(), Vec::new());
        for (n, e) in run.effects.iter().enumerate() {
            let owner = self.graph.object(&e.owner);
            let item = e.item.and_then(|i| owner.map(|o| &o.dataset.items[i]));
            let table_name = e
                .table
                .as_ref()
                .and_then(|t| self.graph.object(t))
                .map(|t| format!("\"{}\"", t.name));
            let verb = match e.op {
                "Insert" => "imports into",
                "Modify" => "updates",
                "Get" => "looks up",
                _ => "reads",
            };
            let reason = match (item, &table_name) {
                (Some(it), Some(t)) => {
                    let what = match it.kind {
                        crate::program::node_extract::DatasetItemKind::XmlPortTableElement => {
                            "tableelement"
                        }
                        _ => "dataitem",
                    };
                    let from = if e.owner == run.object {
                        String::new()
                    } else {
                        format!(" of {}", object_text(&e.owner))
                    };
                    let property = e.property.map(|p| format!(", {p}")).unwrap_or_default();
                    format!(
                        "{run_text} {verb} table {t} ({what} {}{from}{property})",
                        it.name
                    )
                }
                (Some(it), None) => match owner.filter(|o| o.base_name_is_shared()) {
                    Some(o) => format!(
                        "{run_text} may run the dataitem {}: {}",
                        it.name,
                        shared_base_words(self.graph, o)
                    ),
                    None => format!(
                        "{run_text} {verb} the table of {}, which does not resolve",
                        it.name
                    ),
                },
                (None, _) => {
                    let why = match owner {
                        Some(o) if !o.dataset.known => "the symbol data has no dataitems",
                        _ => "its file did not parse cleanly",
                    };
                    let whose = if e.owner == run.object {
                        String::new()
                    } else {
                        format!(" ({})", object_text(&e.owner))
                    };
                    format!(
                        "{run_text} {verb} tables its dataset names, and its dataset{whose} is \
                         not known ({why})"
                    )
                }
            };
            let table_id = e.table.as_ref().and_then(|t| match &t.key {
                crate::program::node::ObjKey::Id(number) => {
                    Some(crate::engine::ids::encode_table_id(
                        &self.graph.apps.resolve(t.app).guid,
                        *number,
                    ))
                }
                crate::program::node::ObjKey::Name(_) => None,
            });
            let temp_state = match e.temporary {
                Some(v) => PTempState {
                    kind: "known".into(),
                    value: Some(v),
                    parameter_index: None,
                },
                None => PTempState {
                    kind: "unknown".into(),
                    value: None,
                    parameter_index: None,
                },
            };
            let op = ModelRecordOperation {
                // Read back by [`dataset_op_callsite`].
                id: format!("{}{DATASET_OP}{n}", cs.id),
                op: e.op.to_string(),
                // Names the item, never a variable of the routine: no code
                // declares it (a quote and a dot keep it from matching one).
                record_variable_name: match item {
                    Some(it) => format!("{}.{}", object_text(&e.owner), it.name),
                    None => run_text.clone(),
                },
                record_variable_id: None,
                table_id,
                temp_state: crate::program::model::workspace::OpTemp::new(Some(temp_state)),
                field_arguments: None,
                source_anchor: cs.source_anchor.clone(),
                loop_stack: cs.loop_stack.clone(),
                field_argument_infos: None,
                in_until_condition: cs.in_until(),
                in_statement_position: false,
                run_trigger: None,
                modify_all_field: None,
                transfer_fields_source: None,
                receiver_is_record_ref: false,
                // A report column bound to a FlowField calculates it, but the
                // dataset columns are not read yet (engine limits L19, left 1).
                flow_field_reads: Vec::new(),
                dataset_reason: Some(reason),
                delete_events_subscribed: false,
                declared_temporary: None,
            };
            edges.extend(self.trigger_edges(ix, r, &op, &e.triggers, c));
            edges.extend(self.table_event_edges(
                ix,
                r,
                &op,
                &e.table_events,
                crate::program::table_event_guard::RaiseContext::default(),
                event_flow,
                c,
            ));
            // ENG-15/16: a table whose code is not loaded has unseen triggers.
            if e.code_not_loaded {
                edges.push(open_record_edge(ix, r, &op, &op.id));
            }
            ops.push(op);
        }
        (ops, edges)
    }

    /// ENG-06 (engine limits B9): the `Validate` record operation a
    /// `FieldRef.Validate(…)` call site `cs` performs, anchored at the site, with
    /// its edges. A decided FieldRef (`frv`) names its table and field: the
    /// field's `OnValidate` triggers and the table's validate-event subscribers
    /// of that field, as for `Rec.Validate(Field, …)`. An undecided one has no
    /// table and one open edge ([`open_record_edge`]): any table's field may be
    /// validated, so every answer through it is `unknown`, never `no`.
    fn field_ref_validate_operation(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        cs: &PCallSite,
        frv: &crate::program::resolve::full::FieldRefValidate,
        event_flow: &HashMap<&RoutineNodeId, &ClassifiedEdge>,
        c: &mut SiteCensus,
    ) -> (ModelRecordOperation, Vec<CallEdge>) {
        use crate::program::body::features::PTempState;
        use crate::program::resolve::full::FieldRefValidate;
        let receiver = match &cs.callee {
            PCallee::Member { receiver, .. } => receiver.clone(),
            _ => String::new(),
        };
        let (table_id, field) = match frv {
            FieldRefValidate::Decided { table, field, .. } => (
                match &table.key {
                    crate::program::node::ObjKey::Id(number) => {
                        Some(crate::engine::ids::encode_table_id(
                            &self.graph.apps.resolve(table.app).guid,
                            *number,
                        ))
                    }
                    crate::program::node::ObjKey::Name(_) => None,
                },
                Some(field.clone()),
            ),
            FieldRefValidate::Undecided(..) => (None, None),
        };
        let op = ModelRecordOperation {
            // A FieldRef operation's id (`{call site}/fieldref`, as B5's): its
            // context, order and `asserterror` state are its call site's
            // (`ModelRoutine::effect_operation_site`).
            id: format!(
                "{}{}",
                cs.id,
                crate::program::model::workspace::FIELD_REF_OP_SUFFIX
            ),
            op: "Validate".to_string(),
            record_variable_name: receiver,
            record_variable_id: None,
            table_id,
            temp_state: crate::program::model::workspace::OpTemp::new(Some(PTempState {
                kind: "unknown".into(),
                value: None,
                parameter_index: None,
            })),
            field_arguments: field.map(|f| vec![f]),
            source_anchor: cs.source_anchor.clone(),
            loop_stack: cs.loop_stack.clone(),
            field_argument_infos: None,
            in_until_condition: cs.in_until(),
            in_statement_position: false,
            run_trigger: None,
            modify_all_field: None,
            transfer_fields_source: None,
            receiver_is_record_ref: true,
            flow_field_reads: Vec::new(),
            dataset_reason: None,
            delete_events_subscribed: false,
            declared_temporary: None,
        };
        let edges = match frv {
            FieldRefValidate::Decided {
                triggers,
                table_events,
                code_not_loaded,
                ..
            } => {
                let mut edges = self.trigger_edges(ix, r, &op, triggers, c);
                edges.extend(self.table_event_edges(
                    ix,
                    r,
                    &op,
                    table_events,
                    crate::program::table_event_guard::RaiseContext::default(),
                    event_flow,
                    c,
                ));
                // ENG-15/16: a table whose code is not loaded has unseen
                // triggers.
                if *code_not_loaded {
                    edges.push(open_record_edge(ix, r, &op, &cs.id));
                }
                edges
            }
            FieldRefValidate::Undecided(_, how) => {
                let validate =
                    [crate::program::resolve::edge::OpenBound::Record { op: "validate" }];
                if self.unknown_table_may_run(*how, &validate) {
                    vec![open_record_edge(ix, r, &op, &cs.id)]
                } else {
                    Vec::new()
                }
            }
        };
        (op, edges)
    }

    /// ENG-12: the record operation a call site `cs` performs on a function's
    /// returned record of a known table (`GetRef().Modify(true)`), anchored at
    /// the site (id `{call site}/callresult`), with its trigger and table-event
    /// edges, as [`Self::field_ref_validate_operation`] builds a FieldRef's.
    fn call_result_operation(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        cs: &PCallSite,
        cr: &crate::program::resolve::full::CallResultRecord,
        event_flow: &HashMap<&RoutineNodeId, &ClassifiedEdge>,
        c: &mut SiteCensus,
    ) -> (ModelRecordOperation, Vec<CallEdge>) {
        use crate::program::body::features::PTempState;
        let receiver = match &cs.callee {
            PCallee::Member { receiver, .. } => receiver.clone(),
            _ => String::new(),
        };
        let table_id = cr.table.as_ref().and_then(|t| self.table_id(t));
        let op = ModelRecordOperation {
            id: format!(
                "{}{}",
                cs.id,
                crate::program::model::workspace::CALL_RESULT_OP_SUFFIX
            ),
            op: cr.op.to_string(),
            record_variable_name: receiver,
            record_variable_id: None,
            table_id,
            // ENG-26: a protected var's declaration says whether it is
            // temporary; a call's result does not.
            temp_state: crate::program::model::workspace::OpTemp::new(Some(match cr.temporary {
                Some(t) => crate::program::body::scope::ts_known(t),
                None => PTempState {
                    kind: "unknown".into(),
                    value: None,
                    parameter_index: None,
                },
            })),
            // `Validate(Field, …)`: its field, as written; `CalcFields(F1, …)`:
            // every field (their FlowField reads are attached after the op
            // joins, `flow_fields::attach_appended_flow_field_reads`).
            field_arguments: match cr.op {
                "Validate" => cs.argument_texts.first().cloned().map(|f| vec![f]),
                "CalcFields" => Some(cs.argument_texts.clone()),
                // ENG-26 (review): a filter's field, so a FlowField filter
                // reads its source table (`flow_fields` reads the first).
                "SetRange" | "SetFilter" => cs.argument_texts.first().cloned().map(|f| vec![f]),
                _ => None,
            },
            source_anchor: cs.source_anchor.clone(),
            loop_stack: cs.loop_stack.clone(),
            field_argument_infos: None,
            in_until_condition: cs.in_until(),
            in_statement_position: cs.in_statement_position,
            run_trigger: None,
            // `ModifyAll(Field, …)`: the field it writes, as written.
            modify_all_field: (cr.op == "ModifyAll")
                .then(|| cs.argument_texts.first().cloned())
                .flatten(),
            transfer_fields_source: None,
            receiver_is_record_ref: false,
            flow_field_reads: Vec::new(),
            dataset_reason: None,
            delete_events_subscribed: false,
            declared_temporary: None,
        };
        let mut edges = self.trigger_edges(ix, r, &op, &cr.triggers, c);
        edges.extend(self.table_event_edges(
            ix,
            r,
            &op,
            &cr.table_events,
            crate::program::table_event_guard::RaiseContext::default(),
            event_flow,
            c,
        ));
        // ENG-15/16: a table whose code is not loaded has unseen triggers.
        if cr.code_not_loaded {
            edges.push(open_record_edge(ix, r, &op, &op.id));
        }
        (op, edges)
    }

    /// ENG-1126: the `Modify` of the page's own row that a saving call `cs` performs (id
    /// `{call site}/pagesave`), with the triggers and events it may run.
    fn page_save_operation(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        cs: &PCallSite,
        save: &crate::program::resolve::page_save::PageSave,
        event_flow: &HashMap<&RoutineNodeId, &ClassifiedEdge>,
        c: &mut SiteCensus,
    ) -> (ModelRecordOperation, Vec<CallEdge>) {
        let rec = r.record_variables.iter().find(|v| v.is_implicit_rec);
        let op = ModelRecordOperation {
            id: format!(
                "{}{}",
                cs.id,
                crate::program::model::workspace::PAGE_SAVE_OP_SUFFIX
            ),
            op: "Modify".to_string(),
            record_variable_name: rec.map_or_else(|| "Rec".to_string(), |v| v.name.clone()),
            table_id: save.table.as_ref().and_then(|t| self.table_id(t)),
            // A page with `SourceTableTemporary` holds temporary rows.
            temp_state: crate::program::model::workspace::OpTemp::new(
                rec.map(|v| v.temp_state.clone()),
            ),
            dataset_reason: Some(format!("{} saves the page's row", cs.callee_text)),
            ..media_import_operation(cs)
        };
        let mut edges = self.trigger_edges(ix, r, &op, &save.triggers, c);
        edges.extend(self.table_event_edges(
            ix,
            r,
            &op,
            &save.table_events,
            crate::program::table_event_guard::RaiseContext::default(),
            event_flow,
            c,
        ));
        if save.code_not_loaded {
            edges.push(open_record_edge(ix, r, &op, &op.id));
        }
        (op, edges)
    }

    /// The model's id of `table`; `None` for one known by name only.
    fn table_id(&self, table: &crate::program::node::ObjectNodeId) -> Option<String> {
        match &table.key {
            crate::program::node::ObjKey::Id(number) => Some(crate::engine::ids::encode_table_id(
                &self.graph.apps.resolve(table.app).guid,
                *number,
            )),
            crate::program::node::ObjKey::Name(_) => None,
        }
    }

    /// ENG-21 (merged into ENG-19): whether the run at `ce` may stop before
    /// trigger `id` because its request page may be cancelled
    /// (`SiteFacts::request_page_may_cancel`): a report's (or report
    /// extension's) own `OnPreReport`/`OnPostReport`.
    fn request_page_cancel_skips(&self, ce: &ClassifiedEdge, id: &RoutineNodeId) -> bool {
        matches!(
            id.object.kind,
            al_syntax::ir::ObjectKind::Report | al_syntax::ir::ObjectKind::ReportExtension
        ) && id.enclosing_member_lc.is_none()
            && matches!(id.name_lc.as_str(), "onprereport" | "onpostreport")
            && self
                .site_facts
                .get(&ce.obligation_id())
                .is_some_and(|f| f.request_page_may_cancel)
    }

    /// ENG-06: whether an operation whose table did not resolve (`how`),
    /// bounded by `open`, may run code ([`OpenFamilies::may_run`]).
    fn unknown_table_may_run(
        &self,
        how: crate::program::resolve::full::UnresolvedTable,
        open: &[crate::program::resolve::edge::OpenBound],
    ) -> bool {
        self.open_families
            .get_or_init(|| OpenFamilies::of(self.graph))
            .may_run(how, open)
    }

    /// [`Self::triggers`] over the trigger `routes` of `op`: the program
    /// edge's, or a dataset operation's (B6, [`Self::dataset_operations`]).
    fn trigger_edges(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        op: &ModelRecordOperation,
        routes: &[Route],
        c: &mut SiteCensus,
    ) -> Vec<CallEdge> {
        let is_validate = op.op.fold_identifier() == "validate";
        let field_lc = if is_validate {
            // The validated field: its first argument, quotes stripped, doubled
            // quotes collapsed, folded (the same normalisation as
            // `TriggerSiteRule`'s `validate_field`).
            op.field_arguments
                .as_ref()
                .and_then(|fa| fa.first())
                .map(|f| {
                    crate::program::body::node_util::strip_quotes(f)
                        .replace("\"\"", "\"")
                        .fold_identifier()
                })
        } else {
            None
        };
        let mut tos: Vec<String> = Vec::new();
        for route in routes {
            // S3.6: a trigger outside the model (a dependency table's, in a
            // single-app model) keeps its identity and body state, but gets no
            // edge, and L3 never had an edge for it either. Whether such a
            // trigger should make the routine uncertain is a detector decision
            // (S8). In a cross-app model (S7.3) a dependency's trigger is a model
            // routine and gets its edge.
            let in_dependency = match (self.target(route), &route.target) {
                (Target::Model(_) | Target::MissingFromModel, _) => false,
                (Target::Outside, RouteTarget::Routine(_) | RouteTarget::AbiSymbol { .. }) => true,
                (Target::Outside, _) => false,
            };
            if in_dependency && self.record_target(&op.id, route) {
                c.adapter_trigger_dependency_routes += 1;
                continue;
            }
            let RouteTarget::Routine(id) = &route.target else {
                c.adapter_routes_dropped += 1;
                continue;
            };
            // S3.4: the program resolver applies the site rules
            // (`TriggerSiteRule`); this only cross-checks that it agrees with the
            // model's own record operation (expected 0), and filters nothing.
            let applies = op.run_trigger != Some(false)
                && (!is_validate
                    || field_lc.as_deref().is_some_and(|f| {
                        crate::program::resolve::applicability::is_member_named(
                            id.enclosing_member_lc.as_deref(),
                            f,
                        )
                    }));
            if !applies {
                c.adapter_trigger_routes_filtered += 1;
            }
            match self.l3_routine(id) {
                Some(t) => tos.push(t.id.clone()),
                None => c.adapter_routes_dropped += 1,
            }
        }
        tos.sort();
        tos.dedup();
        // Whether the trigger runs every time the op does: decided ONCE, here,
        // from the op and its literal RunTrigger (#96 D1); the typed graph
        // copies it. `resolution` below is L4's older, coarser rule and stays
        // as it is, so L4 does not move.
        let fires = crate::engine::l4::combined_graph::trigger_fires(&op.op, op.run_trigger);
        tos.into_iter()
            .map(|to| {
                let mut e = CallEdge::base(ix, &r.id, &op.id, &op.id);
                e.target = CallTarget::One(to);
                e.dispatch_kind = DispatchKind::ImplicitTrigger;
                e.fires = Some(fires);
                // Same rule as `implicit_edges::trigger_mapping`: Validate and
                // Rename always fire their trigger (Rename takes no RunTrigger).
                e.resolution = if is_validate || op.op.fold_identifier() == "rename" {
                    Resolution::Resolved
                } else {
                    Resolution::Maybe
                };
                e
            })
            .collect()
    }
}

impl Converter<'_> {
    /// F1 (spec `2026-11-06-db-event-subscribers.md`): a matched record op's
    /// program `TableEvent` edge (the table's platform-event publishers, found
    /// by the op's `ImplicitTrigger` obligation) → one `TableEvent` edge per
    /// model subscriber of each publisher, read off the publisher's `EventFlow`
    /// edge, sorted by `(event, to)`. A `Validate` reaches only the subscribers
    /// of its own field (the publisher collapses the fields; the subscriber's
    /// `[EventSubscriber]` element names one), and with no field argument read,
    /// none. The events fire whatever the RunTrigger and for a temporary
    /// record too; but a subscriber whose first statements exit on
    /// `Rec.IsTemporary()` or `not RunTrigger`
    /// ([`ModelRoutine::table_event_exits`]) gets no edge from a site that
    /// proves that situation (`table_event_guard::RaiseContext`, from the site
    /// facts and the op's known temp state), and a `conditional` edge from a
    /// site that does not decide it (the subscription may be skipped).
    /// A subscriber outside the model (a dependency's, in a single-app model)
    /// keeps its identity in `external_targets` and gets no edge, as a
    /// dependency trigger does (S3.6).
    #[allow(clippy::too_many_arguments)]
    fn table_events(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        op: &ModelRecordOperation,
        ce: &ClassifiedEdge,
        table_event_edges: &HashMap<(&RoutineNodeId, &CanonicalSpan, u64), &ClassifiedEdge>,
        event_flow: &HashMap<&RoutineNodeId, &ClassifiedEdge>,
        c: &mut SiteCensus,
    ) -> Vec<CallEdge> {
        if ce.obligation_kind() != ObligationKind::CallSite {
            return Vec::new();
        }
        let Some((caller, span, callee_fp)) = ce.obligation_site() else {
            return Vec::new();
        };
        let Some(te) = table_event_edges.get(&(caller, span, callee_fp)) else {
            return Vec::new();
        };
        // What the site proves about the dispatch (`table_event_guard`): the
        // program resolver's declared-temporary / RunTrigger reading.
        let raise = self
            .site_facts
            .get(&ce.obligation_id())
            .and_then(|f| f.rare().table_event_raise)
            .unwrap_or_default();
        self.table_event_edges(ix, r, op, &te.edge.routes, raise, event_flow, c)
    }

    /// [`Self::table_events`] over the platform-event `publishers` op raises
    /// and what its site proves (`raise`): the program edge's, or a dataset
    /// operation's (B6, [`Self::dataset_operations`]).
    #[allow(clippy::too_many_arguments)]
    fn table_event_edges(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        op: &ModelRecordOperation,
        publishers: &[Route],
        mut raise: crate::program::table_event_guard::RaiseContext,
        event_flow: &HashMap<&RoutineNodeId, &ClassifiedEdge>,
        c: &mut SiteCensus,
    ) -> Vec<CallEdge> {
        let op_lc = op.op.fold_identifier();
        let field_lc = (op_lc == "validate").then(|| {
            op.field_arguments
                .as_ref()
                .and_then(|fa| fa.first())
                .map(|f| {
                    crate::program::body::node_util::strip_quotes(f)
                        .replace("\"\"", "\"")
                        .fold_identifier()
                })
        });
        // Plus the model's own temp state of the op (a `TableType = Temporary`
        // table, an entry guard, a RecordRef opened temporary, …). ENG-30 (sol r9): in a
        // routine opaque to names, neither the op's temp state (`OpTemp::get`) nor the
        // resolver's by-name `record_temporary` proves anything.
        if r.names_opaque {
            raise.record_temporary = false;
        }
        let known_temp = op
            .temp_state
            .get(r)
            .and_then(crate::program::body::features::PTempState::known_value);
        raise.record_temporary |= crate::program::body::features::known_temp_suppresses(known_temp);
        let record_not_temporary = known_temp == Some(false);
        // ModifyAll/DeleteAll raise once per row, and the row set may be empty. A page's save
        // raises only if the row changed (ENG-1126).
        let fires = if matches!(op_lc.as_str(), "modifyall" | "deleteall")
            || op
                .id
                .ends_with(crate::program::model::workspace::PAGE_SAVE_OP_SUFFIX)
        {
            crate::engine::l4::combined_graph::TriggerFires::Maybe
        } else {
            crate::engine::l4::combined_graph::TriggerFires::Always
        };
        let mut out = Vec::new();
        for publisher in publishers {
            let RouteTarget::Routine(pid) = &publisher.target else {
                continue;
            };
            let Some(flow) = event_flow.get(pid) else {
                continue;
            };
            let mut event_id = crate::program::model::events::encode_event_id(
                &self.model_object_id(&pid.object),
                pid.name_lc.as_str(),
            );
            if let Some(field) = &field_lc {
                let Some(field) = field else {
                    // A `Validate` whose field was not read reaches no field.
                    c.adapter_routes_dropped += flow.edge.routes.len();
                    continue;
                };
                event_id = format!("{event_id}/{field}");
            }
            for route in &flow.edge.routes {
                let RouteTarget::Routine(sid) = &route.target else {
                    c.adapter_routes_dropped += 1;
                    continue;
                };
                if let Some(Some(field)) = &field_lc
                    && !self.subscribes_to_element(sid, pid.name_lc.as_str(), field)
                {
                    continue;
                }
                // What the subscriber exits on first thing, in every row of
                // its node (`#if` arms).
                use crate::program::table_event_guard::Leaves;
                let exits = self.table_event_exits.get(sid).copied().unwrap_or_default();
                match self.target(route) {
                    Target::Model(t) => match raise.kills(exits) {
                        // A subscriber whose first statements exit on what this
                        // site proves (its record temporary, RunTrigger false)
                        // runs nothing from here: no edge.
                        Leaves::Surely => {}
                        // One that may exit keeps its edge, marked so.
                        Leaves::Maybe | Leaves::No => out.push((
                            event_id.clone(),
                            t.id.clone(),
                            !route.conditions.is_empty(),
                            raise.undecided(exits, record_not_temporary),
                            route.conditions.contains(&Condition::ManualBinding),
                        )),
                    },
                    Target::MissingFromModel => c.adapter_routes_dropped += 1,
                    Target::Outside => {
                        if self.record_target(&op.id, route) {
                            c.adapter_trigger_dependency_routes += 1;
                        } else {
                            c.adapter_routes_dropped += 1;
                        }
                    }
                }
            }
        }
        out.sort();
        // Two readings that differ only in the binding are one edge, not bound by hand (`false` sorts first).
        out.dedup_by(|a, b| (&a.0, &a.1, a.2, a.3) == (&b.0, &b.1, b.2, b.3));
        out.into_iter()
            .map(|(event_id, to, conditional, may_exit, by_hand)| {
                let meta = crate::program::model::calls::TableEventMeta {
                    event_id,
                    conditional,
                    by_hand,
                    may_exit,
                };
                let mut e = CallEdge::base(ix, &r.id, &op.id, &op.id);
                e.target = CallTarget::One(to);
                e.dispatch_kind = DispatchKind::TableEvent;
                e.fires = Some(fires);
                e.resolution = if meta.may_not_run()
                    || fires != crate::engine::l4::combined_graph::TriggerFires::Always
                {
                    Resolution::Maybe
                } else {
                    Resolution::Resolved
                };
                e.table_event = Some(meta);
                e
            })
            .collect()
    }

    /// ENG-691: the model edges of a raising call's platform-event edge `pe`, flattened as
    /// [`Self::table_event_edges`] flattens a record operation's: one per model subscriber of
    /// each publisher `pe` routes to (that publisher's event flow), keyed by the call's own ids
    /// `(site, operation)`: a builtin call's `(cs.id, cs.operation_id)`, a record operation's
    /// (`Rec.SetFilter`, no call site) `(op.id, op.id)`; [`DispatchKind::PlatformEvent`], the
    /// event in [`TableEventMeta`]. Conditional
    /// (`Maybe`) when the call only may raise the event (`Condition::MayRaise`) or the
    /// subscription may be skipped (a route condition). A subscriber outside the model is
    /// counted, not edged (S3.6).
    fn platform_events(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        (site, operation): (&str, &str),
        pe: &ClassifiedEdge,
        event_flow: &HashMap<&RoutineNodeId, &ClassifiedEdge>,
        c: &mut SiteCensus,
    ) -> Vec<CallEdge> {
        use crate::engine::l4::combined_graph::TriggerFires;
        let mut out: Vec<(String, String, bool, bool)> = Vec::new();
        for publisher in &pe.edge.routes {
            let RouteTarget::Routine(pid) = &publisher.target else {
                continue;
            };
            let Some(flow) = event_flow.get(pid) else {
                continue;
            };
            let event_id = crate::program::model::events::encode_event_id(
                &self.model_object_id(&pid.object),
                pid.name_lc.as_str(),
            );
            for route in &flow.edge.routes {
                match self.target(route) {
                    Target::Model(t) => out.push((
                        t.id.clone(),
                        event_id.clone(),
                        !publisher.conditions.is_empty() || !route.conditions.is_empty(),
                        route.conditions.contains(&Condition::ManualBinding),
                    )),
                    // A workspace subscriber the model lacks: a loss.
                    Target::MissingFromModel => c.adapter_routes_dropped += 1,
                    // A dependency subscriber outside this model (a single-app model holds no
                    // dependency body): no edge, as before ENG-691, and no loss.
                    Target::Outside => c.adapter_platform_event_dependency_routes += 1,
                }
            }
        }
        // One edge per (subscriber, event); an unconditional reading wins (`false` sorts first).
        out.sort();
        out.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
        out.into_iter()
            .map(|(to, event_id, conditional, by_hand)| {
                // Keyed by the call's own ids: its site (where its guards are recorded,
                // `param_guard`) and its operation. A reader that binds a call site's arguments
                // to its callees skips this kind: the subscriber takes none of them.
                let mut e = CallEdge::base(ix, &r.id, site, operation);
                e.target = CallTarget::One(to);
                e.dispatch_kind = DispatchKind::PlatformEvent;
                e.fires = Some(if conditional {
                    TriggerFires::Maybe
                } else {
                    TriggerFires::Always
                });
                e.resolution = if conditional {
                    Resolution::Maybe
                } else {
                    Resolution::Resolved
                };
                e.table_event = Some(crate::program::model::calls::TableEventMeta {
                    event_id,
                    conditional,
                    by_hand,
                    may_exit: crate::program::table_event_guard::EntryExits::NONE,
                });
                e
            })
            .collect()
    }

    /// ENG-691: the model edges of test `r`'s handler edge `th`: one per bound handler in the
    /// model, keyed by a synthetic site `<test id>#handler#<handler name>@<row's first line>` (no call site runs
    /// it: the test runner does), [`DispatchKind::TestHandler`], `Resolved` (the runner fails a
    /// test whose named handler never ran, BC 28.4 probe P1).
    ///
    /// Review r1 (1) and r2 (1): the declarations of one test in `#if` arms share a node, and
    /// each has its own edge (`th`, every edge of the node), with the routes the binder gave
    /// THAT declaration (its own build's handlers, `member_catalog::bound_test_handlers`). Row
    /// `r` takes only the edge of its own declaration: the one whose site (the
    /// `HandlerFunctions` argument) lies in `r`'s declaration lines (its first attribute to its
    /// end; both arms of one object are in one file). The synthetic site carries the row's
    /// first line, so two rows of one id never share a site id (the snapshot's PD index keys
    /// edges by it).
    fn test_handlers(
        &self,
        ix: RoutineIx,
        r: &ModelRoutine,
        th: &[&ClassifiedEdge],
        c: &mut SiteCensus,
    ) -> Vec<CallEdge> {
        // `source_anchor` may count lines from 1 and `declaration_start_line` from 0: the end
        // bound tolerates either (the next arm starts after an `#else` line).
        let (first, last) = (
            r.declaration_start_line,
            r.source_anchor.end_line.saturating_add(1),
        );
        let own = th.iter().filter(|e| {
            let line = e.edge.site.span.start.line;
            first <= line && line <= last
        });
        let mut out: Vec<CallEdge> = Vec::new();
        for route in own.flat_map(|e| e.edge.routes.iter()) {
            match self.target(route) {
                Target::Model(t) => {
                    let site = format!(
                        "{}#handler#{}@{}",
                        r.id,
                        t.name.fold_identifier(),
                        r.declaration_start_line
                    );
                    let target = CallTarget::One(t.id.clone());
                    if (out.iter()).any(|e| e.callsite_id == site && e.target == target) {
                        continue;
                    }
                    let mut e = CallEdge::base(ix, &r.id, &site, &site);
                    e.target = target;
                    e.dispatch_kind = DispatchKind::TestHandler;
                    e.resolution = Resolution::Resolved;
                    out.push(e);
                }
                Target::MissingFromModel | Target::Outside => c.adapter_routes_dropped += 1,
            }
        }
        out
    }

    /// Whether subscriber `sid` subscribes to platform event `event_lc` for
    /// element (field) `field_lc`: one of its `[EventSubscriber]` attributes
    /// names that event and that element (both folded).
    fn subscribes_to_element(&self, sid: &RoutineNodeId, event_lc: &str, field_lc: &str) -> bool {
        self.graph.routines.run_by(|x| x.id.cmp(sid)).any(|n| {
            n.event_subscribers.iter().any(|a| {
                a.event_name.as_ref() == event_lc
                    && a.element.as_deref().is_some_and(|e| e == field_lc)
            })
        })
    }
}

/// True when an `"unresolved-callee"` binding sits at a position below
/// `arity` (the bindings are positional, as `upgrade_bindings` reads them).
fn has_unresolved_below(state: &BindingState, arity: usize) -> bool {
    state
        .bindings
        .iter()
        .enumerate()
        .any(|(i, b)| i < arity && b.binding_resolution == "unresolved-callee")
}

/// The member-lookup declines: a receiver object was found but the member
/// was not (absent, wrong arity, not visible, or ambiguous).
fn member_reason(reason: PReason) -> bool {
    use PReason as P;
    matches!(
        reason,
        P::MemberNotFound
            | P::ArityMismatch
            | P::ProtectedNotVisible
            | P::LocalNotVisible
            | P::InternalNotVisible
            | P::OverloadAmbiguous
            | P::BuildUnsure
    )
}

/// A program `UnknownReason` (other than the dependency-callee ones) → the
/// nearest L3 resolution. Ambiguity and absent/invisible members map to
/// L3's `Ambiguous` and `MemberNotFound` (they decide the uncertainty kind);
/// every other reason is `Unknown(_)`, whose L3 reason is diagnostic only.
fn map_unknown(reason: PReason) -> Resolution {
    use PReason as P;
    match reason {
        P::OverloadAmbiguous | P::BuildUnsure => Resolution::Ambiguous,
        P::ArityMismatch
        | P::MemberNotFound
        | P::ProtectedNotVisible
        | P::LocalNotVisible
        | P::InternalNotVisible => Resolution::MemberNotFound,
        P::CompoundReceiver => Resolution::Unknown(ModelReason::CompoundReceiver),
        P::UntrackedReceiver | P::ReceiverOutOfClosure => {
            Resolution::Unknown(ModelReason::UntrackedReceiver)
        }
        P::CatalogMiss => Resolution::Unknown(ModelReason::FrameworkMethodNotInCatalog),
        P::BuiltinPrecedenceCollision
        | P::WithScopeGuard
        | P::CodeunitTableNoExcluded
        | P::ReportRecExcluded => Resolution::Unknown(ModelReason::BareUnresolved),
        P::UnclassifiedCallee
        | P::IndexIntegrationGap
        | P::ObjectNotInGraph
        | P::AbiCollapsedOverload => Resolution::Unknown(ModelReason::CalleeUnknown),
        P::BindingUndecided => Resolution::Unknown(ModelReason::BindingUndecided),
    }
}

/// Build both models for `workspace` and run the adapter; return its census
/// (the join's counts plus the `adapter_*` counts). The program
/// context uses the `Summary` dependency profile, as analyze's build does:
/// the resolver resolves workspace files only, so dependency bodies are not
/// read. Both models are resident together, as they are in `analyze` while
/// the adapter runs (analyze then drops them before the detector context).
pub fn adapter_census_for_workspace(workspace: &std::path::Path) -> Result<SiteCensus, String> {
    let (ctx, report, l3) = build_models(workspace)?;
    Ok(resolved_calls_from_program(report.edge_view(), &ctx, &l3, true).1)
}

pub(crate) fn build_models(
    workspace: &std::path::Path,
) -> Result<
    (
        ProgramContext,
        ProgramReport,
        crate::program::model::workspace::ModelRows,
    ),
    String,
> {
    build_models_with(&crate::program::inputs::WorkspaceInputs::read(
        workspace,
        &Default::default(),
    ))
}

/// [`build_models`] over one already-read `WorkspaceInputs`: the snapshot and the
/// model's file selection read the same set, so the workspace is read once.
pub(crate) fn build_models_with(
    inputs: &std::sync::Arc<crate::program::inputs::WorkspaceInputs>,
) -> Result<
    (
        ProgramContext,
        ProgramReport,
        crate::program::model::workspace::ModelRows,
    ),
    String,
> {
    use crate::program::resolve::full::fresh_program_from_snapshot;
    let workspace = inputs.workspace.as_path();
    let (snap, _load) = crate::snapshot::SnapshotBuilder {
        workspace_root: workspace.to_path_buf(),
        local_providers: vec![],
    }
    .build_with_inputs(
        inputs,
        crate::snapshot::DependencySource::default(),
        &crate::program::dep_cache::DepCache::default(),
    )
    .map_err(|e| format!("snapshot build failed: {e:#}"))?;
    let (ctx, report) = fresh_program_from_snapshot(snap)?;
    // The production model (`assemble_and_resolve_workspace_program`), built from
    // the same program parse and resolution.
    let l3 = crate::program::model::workspace::assemble_and_resolve_workspace_from_program(
        inputs,
        false,
        &ctx,
        &report.parenless_calls,
        AssemblyNeeds::BASE,
    )
    .ok_or_else(|| {
        format!(
            "L3 model: fail-closed/empty layout at {}",
            workspace.display()
        )
    })?;
    Ok((ctx, report, l3))
}

// ---------------------------------------------------------------------------
// #160 steps 10 + 11a: test-only helpers.
// ---------------------------------------------------------------------------

/// `u32::MAX - e` for every expression index (#160 §5.3): an index no
/// expression has, keeping distinct indices distinct and a record op's key equal
/// to its own operation site's.
#[cfg(test)]
pub(crate) fn unkey(exprs: &mut [u32]) {
    assert!(
        exprs.iter().all(|&e| e < u32::MAX / 2),
        "precondition: every expression index is below u32::MAX / 2"
    );
    for e in exprs {
        *e = u32::MAX - *e;
    }
}

/// The call pairs the PRODUCTION join accepts over `rows`: `(row, call site)`
/// -> program edge.
#[cfg(test)]
pub(crate) fn accepted_call_pairs<'a>(
    view: EdgeView<'a>,
    ctx: &ProgramContext,
    rows: &crate::program::model::workspace::ModelRows,
    demand: Option<&HashSet<RoutineNodeId>>,
) -> HashMap<(usize, usize), &'a ClassifiedEdge> {
    join(view, ctx, rows, demand).calls
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Final panel r1 (F2-7): the `model` census charges the workspace
    /// diagnostics buffer (#160 §4.2.4). Two models that differ only in it.
    #[test]
    fn census_model_rows_counts_the_workspace_diagnostics() {
        use crate::engine::l5::registry::Diagnostic;
        use crate::program::model::workspace::{Model, ModelEntities};
        let model = |n: usize| Model {
            workspace: ModelEntities {
                objects: vec![],
                tables: vec![],
                routines: vec![],
            },
            root_classifications: vec![],
            primary_app: None,
            infra_diagnostics: vec![],
            roots_config_gaps: vec![],
            workspace_diagnostics: vec![
                Diagnostic {
                    severity: "info".to_string(),
                    stage: "discover".to_string(),
                    message: "m".to_string(),
                };
                n
            ],
            dependency_diagnostics: vec![],
            dependency_package_not_loaded: false,
            friended_apps: Default::default(),
            declared: Default::default(),
            no_implicit_with_apps: Default::default(),
            table_scope: None,
            calls: std::sync::Arc::new(ResolvedCalls::new(
                Vec::new(),
                crate::program::model::calls::Coverage::Complete,
            )),
            events: Default::default(),
            page_ui_blocked: Default::default(),
        };
        let (none, three) = (census_model_rows(&model(0)), census_model_rows(&model(3)));
        assert_eq!(
            three.bytes - none.bytes,
            3 * std::mem::size_of::<Diagnostic>()
        );
    }

    /// #96: every record op the program resolver emits an `ImplicitTrigger` edge
    /// for passes the adapter's gate, the bulk `ModifyAll`/`DeleteAll` included
    /// (the resolver's `fires` stamp reads the same function, #160 §4.4).
    #[test]
    fn can_fire_trigger_admits_the_resolver_ops() {
        for op in [
            "insert",
            "modify",
            "delete",
            "modifyall",
            "deleteall",
            "validate",
            "rename",
        ] {
            assert!(can_fire_trigger(op), "{op}");
        }
        for op in ["get", "findset", "calcfields", "testfield"] {
            assert!(!can_fire_trigger(op), "{op}");
        }
    }

    const APP_JSON: &str = r#"{"id":"b3b3b3b3-0000-0000-0000-000000000001","name":"B3 Census","publisher":"T","version":"1.0.0.0"}"#;

    /// Where `model_text` puts `dependency_diagnostics`.
    const DEPENDENCY_DIAGNOSTICS_AT: usize = 3;

    /// Everything a consumer reads from a model, as `Debug` text, minus
    /// `primary_app` (its name/publisher/version come from `app.json`, which the
    /// inline builder writes itself; the guid is compared). ENG-593: a broken
    /// file's path starts with that name, so it is compared without it.
    fn model_text(m: &crate::program::model::workspace::Model) -> Vec<String> {
        let mut events = format!("{:?}", m.events);
        for f in &m.events.graph.lost_code.files {
            let bare = f.path.split_once("::").expect("<app>::<path>").1;
            events = events.replace(&f.path, bare);
        }
        let mut out = vec![
            format!("{:?}", m.primary_app.as_ref().map(|a| &a.app_guid)),
            format!("{:?}", m.root_classifications),
            format!("{:?}", m.infra_diagnostics),
            format!("{:?}", m.dependency_diagnostics),
            events,
        ];
        out.extend(m.workspace.objects.iter().map(|o| format!("{o:?}")));
        out.extend(m.workspace.tables.iter().map(|t| format!("{t:?}")));
        out.extend(m.workspace.routines.iter().map(|r| format!("{r:?}")));
        out.extend(m.calls.kept_edges().iter().map(|e| format!("{e:?}")));
        out
    }

    /// S9.2: the inline builder is the disk builder. Every single-app r0-corpus
    /// fixture (one root `app.json`, no `.alpackages`), passed inline with its
    /// relative paths, gives the same model as the fixture built from disk.
    #[test]
    fn the_inline_program_model_is_the_disk_model() {
        let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
        let mut compared = 0;
        let mut warned = 0;
        for entry in std::fs::read_dir(&corpus).unwrap() {
            let ws = entry.unwrap().path();
            let Ok(app) = std::fs::read_to_string(ws.join("app.json")) else {
                continue;
            };
            let mut files = Vec::new();
            let mut single_app = !ws.join(".alpackages").exists();
            for f in walkdir::WalkDir::new(&ws).sort_by_file_name() {
                let f = f.unwrap();
                let rel = f.path().strip_prefix(&ws).unwrap();
                if f.file_name() == "app.json" && rel != std::path::Path::new("app.json") {
                    single_app = false;
                }
                if f.path().extension().is_some_and(|e| e == "al") {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    files.push((rel, std::fs::read_to_string(f.path()).unwrap()));
                }
            }
            if !single_app || files.is_empty() {
                continue;
            }
            let manifest: serde_json::Value = serde_json::from_str(&app).unwrap();
            let guid = manifest["id"].as_str().unwrap();
            // A fixture that declares dependencies, or a platform/application
            // (implicit Microsoft ones), and ships no packages must get warnings.
            let declares = manifest["dependencies"]
                .as_array()
                .is_some_and(|d| !d.is_empty())
                || manifest.get("platform").is_some()
                || manifest.get("application").is_some();
            let must_warn = declares && !ws.join(".alpackages").exists();
            let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
            // The inline builder's needs: what a default `analyze` builds.
            let mut disk = assemble_and_resolve_workspace_program(
                &inputs,
                true,
                crate::engine::l5::registry::default_assembly_needs(),
            )
            .expect("disk");
            let inline = assemble_and_resolve_inline_program(&files, guid);
            // The same ledger in the table-event inventory: the workspace app misses a
            // dependency exactly when it must warn (ENG-758), and has its manifest's name and version
            // (ENG-201). Compared as the inline model has it.
            let events = std::sync::Arc::make_mut(&mut disk.events);
            let inline_app = &inline.events.table_events.as_ref().expect("inventory").apps[0];
            for a in &mut events.table_events.as_mut().expect("inventory").apps {
                if a.guid.eq_ignore_ascii_case(guid) {
                    assert_eq!(a.dependency_missing, must_warn, "{}", ws.display());
                    assert_eq!(manifest["name"], a.name.as_str(), "{}", ws.display());
                    assert_eq!(manifest["version"], a.version.as_str(), "{}", ws.display());
                    a.name.clone_from(&inline_app.name);
                    a.version.clone_from(&inline_app.version);
                }
                a.dependency_missing = false;
            }
            let mut disk_text = model_text(&disk);
            let inline_text = model_text(&inline);
            // The inline builder writes an app.json with no dependencies, so it
            // has no dependency ledger to warn about. A fixture that declares
            // dependencies (or a platform/application, which add implicit ones)
            // gets "is missing" warnings on disk, as none has a package here.
            // Check that, then compare the field as the inline model has it.
            assert_eq!(inline.dependency_diagnostics, [], "{}", ws.display());
            let disk_deps = &disk.dependency_diagnostics;
            assert!(
                disk_deps.iter().all(|d| d.severity == "warning"
                    && d.stage == "dependencies"
                    && d.message.ends_with("is missing")),
                "{}: {disk_deps:?}",
                ws.display()
            );
            assert!(
                !must_warn || !disk_deps.is_empty(),
                "{}: declares dependencies with no packages, so the disk model must warn",
                ws.display()
            );
            warned += usize::from(must_warn);
            disk_text[DEPENDENCY_DIAGNOSTICS_AT] = inline_text[DEPENDENCY_DIAGNOSTICS_AT].clone();
            assert_eq!(inline_text, disk_text, "{}", ws.display());
            compared += 1;
        }
        assert!(compared >= 20, "only {compared} fixtures compared");
        // The dependency-warning check above must actually bite somewhere.
        assert!(
            warned >= 1,
            "no compared fixture declares a dependency without packages"
        );
    }

    /// The inputs inline tests pass: an app id that is no hex GUID, files at the
    /// root and in a folder. Units are spelled `ws:<path>`, calls resolve.
    #[test]
    fn inline_program_builder_takes_test_shaped_input() {
        let files = [
            (
                "A.Codeunit.al".to_string(),
                "codeunit 50100 A\n{\n    procedure P()\n    var\n        B: Codeunit B;\n    begin\n        B.Q();\n    end;\n}\n".to_string(),
            ),
            (
                "src/B.Codeunit.al".to_string(),
                "codeunit 50101 B\n{\n    procedure Q()\n    begin\n    end;\n}\n".to_string(),
            ),
        ];
        let m = assemble_and_resolve_inline_program_default(
            &files,
            "11111111-0000-0000-0000-0000000g1abc",
        );
        let units: Vec<&str> = m
            .workspace
            .routines
            .iter()
            .map(|r| r.source_anchor.source_unit_id.as_str())
            .collect();
        assert_eq!(units, ["ws:A.Codeunit.al", "ws:src/B.Codeunit.al"]);
        assert!(
            m.workspace
                .routines
                .iter()
                .all(|r| r.app_guid == "11111111-0000-0000-0000-0000000g1abc")
        );
        let calls = m.calls.kept_edges();
        assert!(calls.iter().any(|e| e.one().is_some()), "{calls:?}");
    }

    /// Write `files` (relative path, bytes) under a fresh workspace with a root
    /// `app.json`, then run the census.
    fn census(files: &[(&str, &[u8])]) -> SiteCensus {
        census_with(files, |_| {})
    }

    /// Code review CR4: `build_models` reads the workspace once. A file removed
    /// after the read is still in the snapshot AND the model's selection (both
    /// read the set); a second disk read for the snapshot would lack it and the
    /// model would fail closed (`ProgramFiles::Missing`).
    #[test]
    fn build_models_reads_the_workspace_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.json"), APP_JSON).unwrap();
        std::fs::write(dir.path().join("A.al"), "codeunit 50100 A { }").unwrap();
        std::fs::write(dir.path().join("B.al"), "codeunit 50101 B { }").unwrap();
        let inputs = crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default());
        std::fs::remove_file(dir.path().join("B.al")).unwrap();
        let built = build_models_with(&inputs);
        assert!(built.is_ok(), "{:?}", built.err());
    }

    /// [`census`], with `mutate` applied to the L3 model before the census:
    /// the way a test states a mismatch precondition by assignment.
    fn census_with(files: &[(&str, &[u8])], mutate: impl FnOnce(&mut ModelEntities)) -> SiteCensus {
        census_rows_with(files, |rows, _| mutate(&mut rows.workspace))
    }

    /// [`census_with`] whose `mutate` reaches the whole rows (`RowNodes`
    /// included) and sees the built context; the census reads the rows with
    /// their `RowNodes` (#160 §4.8), as production does.
    fn census_rows_with(
        files: &[(&str, &[u8])],
        mutate: impl FnOnce(&mut crate::program::model::workspace::ModelRows, &ProgramContext),
    ) -> SiteCensus {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.json"), APP_JSON).unwrap();
        for (rel, bytes) in files {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        let (ctx, report, mut l3) = build_models(dir.path()).unwrap();
        mutate(&mut l3, &ctx);
        site_census_rows(report.edge_view(), &ctx, &l3, None)
    }

    const TWO_CALLS: &str = "codeunit 50100 \"M\"\n{\n    procedure Foo()\n    begin\n    end;\n\n    procedure Bar()\n    begin\n    end;\n\n    procedure Caller()\n    begin\n        Foo();\n        Bar();\n    end;\n}\n";

    fn routine<'a>(
        ws: &'a mut ModelEntities,
        name: &str,
    ) -> &'a mut super::super::workspace::ModelRoutine {
        ws.routines.iter_mut().find(|r| r.name == name).unwrap()
    }

    /// Precondition by assignment: the L3 site at `Foo()`'s span claims
    /// callee text `Baz`, so the span pairs but the callee fingerprint does
    /// not.
    #[test]
    fn callee_text_disagreement_is_callee_fp_mismatch() {
        let c = census_with(&[("src/m.al", TWO_CALLS.as_bytes())], |ws| {
            let cs = &mut routine(ws, "Caller").call_sites[0];
            assert_eq!(cs.callee_text, "Foo");
            cs.callee_text = "Baz".to_string();
        });
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 2,
                program_sites: 2,
                matched: 1,
                callee_fp_mismatch: 1,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// #160 step 11b T4 (spec §4.2, §5.5; restated with the code it pins, I2's
    /// exception): precondition by assignment, the model caller's declaration
    /// anchor is moved one column. The key decides the site and the node decides
    /// the caller, so a moved anchor ALONE no longer fails the caller check: both
    /// sites pair (until 11b the anchor check made them `caller_mismatch`).
    #[test]
    fn caller_anchor_disagreement_alone_is_matched() {
        let c = census_with(&[("src/m.al", TWO_CALLS.as_bytes())], |ws| {
            routine(ws, "Caller").source_anchor.start_column += 1;
        });
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 2,
                program_sites: 2,
                matched: 2,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// Precondition by assignment: the model's `Insert` and `SetRange` record
    /// ops and the `Commit` get keys no expression has (#160 §5.3: each
    /// expression index `e` of `P`'s 2 record ops and 3 operation sites becomes
    /// `u32::MAX - e`; it used to move their anchors, which no longer unpairs
    /// them), so no program edge sits at their keys. Insert is trigger-capable;
    /// SetRange and Commit are not. The program's record ops then find no model
    /// record op.
    #[test]
    fn l3_ops_with_no_program_site_are_counted_by_trigger_capability() {
        let cu = "codeunit 50101 \"C\"\n{\n    procedure P()\n    var\n        R: Record \"T\";\n    begin\n        R.SetRange(Code, 'X');\n        R.Insert(true);\n        Commit();\n    end;\n}\n";
        let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n    trigger OnInsert()\n    begin\n    end;\n}\n";
        let c = census_with(
            &[("src/t.al", table.as_bytes()), ("src/c.al", cu.as_bytes())],
            |ws| {
                let r = routine(ws, "P");
                assert_eq!(r.record_operations.len(), 2);
                assert_eq!(r.operation_sites.len(), 3);
                unkey(&mut r.site_exprs.record_ops);
                unkey(&mut r.site_exprs.op_sites);
            },
        );
        assert_eq!(
            counts(&c),
            SiteCensus {
                program_sites: 3,
                operation_site: 2,
                implicit_trigger_unmatched: 1,
                l3_record_operations: 2,
                l3_operation_sites: 3,
                l3_op_no_program_site_trigger: 1,
                l3_op_no_program_site_other: 2,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// #160 step 11b T4 (spec §4.2, §5.5; replaces 11a's
    /// `caller_check_reads_captured_decl_anchor`): the caller check is node
    /// equality, `row_nodes.node_of[ri] == edge.from`. Hand-stated: `Caller`'s
    /// row is given ANOTHER node (`Foo`'s) in `node_of` by assignment; its anchor
    /// and its site keys are untouched. Both its sites are `caller_mismatch`.
    #[test]
    fn caller_check_reads_node_of() {
        let c = census_rows_with(&[("src/m.al", TWO_CALLS.as_bytes())], |rows, ctx| {
            let ri = rows
                .workspace
                .routines
                .iter()
                .position(|r| r.name == "Caller")
                .expect("precondition: a row for Caller");
            let node_named = |name_lc: &str| {
                ctx.graph()
                    .routines
                    .iter()
                    .find(|n| n.id.object.app == ctx.primary_app_ref && &*n.id.name_lc == name_lc)
                    .unwrap_or_else(|| panic!("precondition: a program node for {name_lc}"))
                    .id
                    .clone()
            };
            assert_eq!(
                rows.row_nodes.node_of[ri].as_ref(),
                Some(&node_named("caller")),
                "precondition: the row's node is Caller's"
            );
            rows.row_nodes.node_of[ri] = Some(node_named("foo"));
        });
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 2,
                program_sites: 2,
                caller_mismatch: 2,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// Precondition by assignment: a second model call site is a clone of the
    /// first, its span AND its key (#160 §5.3: the clone also copies its
    /// `site_exprs` entry). Both are classified (both `matched` against the one
    /// program edge) and the duplicate is counted.
    #[test]
    fn duplicate_l3_span_is_counted() {
        let c = census_with(&[("src/m.al", TWO_CALLS.as_bytes())], |ws| {
            let r = routine(ws, "Caller");
            r.call_sites[1] = r.call_sites[0].clone();
            let first = *r
                .site_exprs
                .calls
                .first()
                .expect("precondition: the walk keyed Caller's call sites");
            r.site_exprs.calls[1] = first;
        });
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 2,
                program_sites: 2,
                matched: 2,
                program_only_site: 1,
                duplicate_l3_span: 1,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    fn counts(c: &SiteCensus) -> SiteCensus {
        SiteCensus {
            unmatched: Vec::new(),
            ..c.clone()
        }
    }

    /// Non-ASCII text BEFORE a call on the same line: `Message('æøå');` puts
    /// 3 two-byte chars ahead of the second call, so a char- or UTF-16-column
    /// side would key it 3 columns off and it would not pair.
    #[test]
    fn non_ascii_before_call_on_same_line_pairs_by_byte_column() {
        let src = "codeunit 50100 \"Ærø CU\"\n{\n    procedure \"Kø Proc\"()\n    begin\n    end;\n\n    procedure Caller()\n    begin\n        Message('æøå'); \"Kø Proc\"(); Message('ü'); \"Kø Proc\"();\n    end;\n}\n";
        let c = census(&[("src/a.al", src.as_bytes())]);
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 4,
                program_sites: 4,
                matched: 4,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// Two nested same-callee calls on one line have different spans and pair
    /// one to one, with no positional tie-break.
    #[test]
    fn nested_same_callee_calls_on_one_line_pair_exactly() {
        let src = "codeunit 50100 \"N\"\n{\n    procedure F(I: Integer): Integer\n    begin\n        exit(I);\n    end;\n\n    procedure Caller()\n    begin\n        F(F(1)); F(F(F(2)));\n    end;\n}\n";
        let c = census(&[("src/a.al", src.as_bytes())]);
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 5,
                program_sites: 5,
                matched: 5,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// `Rec.Insert(true)` is an implicit-trigger record op on both sides;
    /// `SetRange` and `Commit` are operation sites with no L3 call analogue.
    #[test]
    fn implicit_trigger_and_operation_sites() {
        let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n    trigger OnInsert()\n    begin\n    end;\n}\n";
        let cu = "codeunit 50101 \"C\"\n{\n    procedure P()\n    var\n        R: Record \"T\";\n    begin\n        R.SetRange(Code, 'X');\n        R.Insert(true);\n        Commit();\n        Message('m');\n    end;\n}\n";
        let c = census(&[("src/t.al", table.as_bytes()), ("src/c.al", cu.as_bytes())]);
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 1,
                program_sites: 4,
                matched: 1,
                operation_site: 2,
                implicit_trigger_matched: 1,
                l3_record_operations: 2,
                l3_operation_sites: 3,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// A UTF-8 BOM file. Both engines read source through the shared decoder
    /// (`crate::source_text`), which drops the BOM, so line-0 columns agree
    /// and the call on line 0 pairs like the one on a later line. (Before the
    /// shared decoder, the program engine kept the BOM and the line-0 call
    /// was unpaired on both sides — code map headline 4b.)
    #[test]
    fn bom_file_pairs_line_zero_calls() {
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend_from_slice(b"codeunit 50100 \"B\" { trigger OnRun() begin Message('a'); end;\n    procedure Q()\n    begin\n        Message('b');\n    end;\n}\n");
        let c = census(&[("src/b.al", &bytes)]);
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 2,
                program_sites: 2,
                matched: 2,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// A Windows-1252 byte (0xE6, "Kære") in a comment BEFORE a call on the
    /// same line. Both engines decode it to U+FFFD through the shared decoder,
    /// so the byte columns after it agree and the call pairs.
    #[test]
    fn non_utf8_byte_before_call_pairs() {
        let bytes = b"codeunit 50100 \"W\"\n{\n    procedure P()\n    begin\n        /* K\xE6re */ Message('a');\n    end;\n}\n";
        let c = census(&[("src/w.al", bytes)]);
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 1,
                program_sites: 1,
                matched: 1,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// ENG-256: a nested `app.json` folder's files are the root app's (alc
    /// compiles them into it), in the model as in the program: its sites match.
    #[test]
    fn nested_app_json_folder_is_the_root_apps() {
        let a = "codeunit 50100 \"A\"\n{\n    procedure P()\n    begin\n        Message('a');\n    end;\n}\n";
        let b = "codeunit 50101 \"Bn\"\n{\n    procedure P()\n    begin\n        Message('b');\n    end;\n}\n";
        let nested_app = r#"{"id":"b3b3b3b3-0000-0000-0000-000000000002","name":"Nested","publisher":"T","version":"1.0.0.0"}"#;
        let c = census(&[
            ("src/a.al", a.as_bytes()),
            ("sub/app.json", nested_app.as_bytes()),
            ("sub/b.al", b.as_bytes()),
        ]);
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 2,
                program_sites: 2,
                matched: 2,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// A bare implicit-`Rec` record op in a table: both engines make it a
    /// record op (S3.5; before, the program engine made it a bare call, an
    /// `op_shape_mismatch` site).
    #[test]
    fn bare_implicit_rec_op_is_a_record_op_in_both_engines() {
        let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n    trigger OnModify()\n    begin\n    end;\n\n    procedure P()\n    begin\n        Modify();\n    end;\n}\n";
        let c = census(&[("src/t.al", table.as_bytes())]);
        assert_eq!(
            counts(&c),
            SiteCensus {
                program_sites: 1,
                implicit_trigger_matched: 1,
                l3_record_operations: 1,
                l3_operation_sites: 1,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    // -----------------------------------------------------------------------
    // #160 steps 10 + 11a (spec 2026-10-22): T4, T5, T9, T1, T7, T7a-c, T8.
    // -----------------------------------------------------------------------

    /// A workspace of `files` (relative path, text) with [`APP_JSON`], built as
    /// the single-app census builds it.
    fn single_app(
        files: &[(&str, &str)],
    ) -> (
        tempfile::TempDir,
        ProgramContext,
        ProgramReport,
        crate::program::model::workspace::ModelRows,
    ) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.json"), APP_JSON).unwrap();
        for (rel, text) in files {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let (ctx, report, rows) = build_models(dir.path()).unwrap();
        (dir, ctx, report, rows)
    }

    /// T4 (#160 §5.4): a copy of one program call-site edge (same site, same
    /// key) is a duplicate program key, counted and named as a loss, and the
    /// FIRST edge at the key is the one the join keeps. Hand-stated: the copy
    /// differs from the original only in its callee fingerprint, so keeping the
    /// copy would turn the site into a `callee_fp_mismatch`.
    #[test]
    fn duplicate_program_key_is_counted() {
        let (_dir, ctx, mut report, rows) = single_app(&[("src/m.al", TWO_CALLS)]);
        let primary = report.primary_app_ref;
        let i = report
            .edges
            .iter()
            .position(|ce| {
                ce.obligation_kind() == ObligationKind::CallSite
                    && ce.edge.from.object.app == primary
            })
            .unwrap();
        let mut copy = ClassifiedEdge::new(
            report.edges[i].obligation_kind(),
            report.edges[i].edge.clone(),
            report.edges[i].site,
        );
        copy.edge.site.callee_fingerprint = callee_fp("NotTheCallee");
        assert_ne!(
            copy.edge.site.callee_fingerprint, report.edges[i].edge.site.callee_fingerprint,
            "precondition: the copy is told apart by its callee fingerprint"
        );
        report.edges.push(copy);
        let c = site_census_rows(report.edge_view(), &ctx, &rows, None);
        assert_eq!(c.duplicate_program_span, 1, "{c:#?}");
        assert!(
            c.losses().contains(&("duplicate_program_span", 1)),
            "{:?}",
            c.losses()
        );
        assert_eq!(
            (c.matched, c.callee_fp_mismatch),
            (2, 0),
            "the first edge at a key wins: {c:#?}"
        );
    }

    /// T4 (#160 §5.4): duplicates are counted per category. Two call sites of
    /// one row given one key by assignment are one duplicate; a record op and
    /// its own operation site at one key (the walk's normal shape) are none.
    #[test]
    fn duplicate_model_key_per_category() {
        let two_keys = census_with(&[("src/m.al", TWO_CALLS.as_bytes())], |ws| {
            let r = routine(ws, "Caller");
            let first = *r
                .site_exprs
                .calls
                .first()
                .expect("precondition: the walk keyed Caller's call sites");
            r.site_exprs.calls[1] = first;
        });
        assert_eq!(
            two_keys.duplicate_l3_span, 1,
            "two call sites at one key are one duplicate: {two_keys:#?}"
        );
        let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n    trigger OnInsert()\n    begin\n    end;\n}\n";
        let cu = "codeunit 50101 \"C\"\n{\n    procedure P()\n    var\n        R: Record \"T\";\n    begin\n        R.Insert(true);\n    end;\n}\n";
        let shared = census_with(
            &[("src/t.al", table.as_bytes()), ("src/c.al", cu.as_bytes())],
            |ws| {
                let r = routine(ws, "P");
                assert_eq!(
                    r.site_exprs.record_ops, r.site_exprs.op_sites,
                    "precondition: the record op and its own operation site share one key"
                );
            },
        );
        assert_eq!(shared.duplicate_l3_span, 0, "{shared:#?}");
    }

    /// T5 (#160 §5.5): a call site whose key is right and whose anchor is moved
    /// one column pairs by key, and the span debug assertion on the accepted
    /// pair panics.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "paired by key at a different span")]
    fn span_assertion_fires_on_a_key_pair_whose_spans_differ() {
        let _ = census_with(&[("src/m.al", TWO_CALLS.as_bytes())], |ws| {
            routine(ws, "Caller").call_sites[0]
                .source_anchor
                .start_column += 1;
        });
    }

    /// FP-02: two program-only sites sharing a start (`GetC().Work()`: the
    /// outer call and the receiver call begin at one column) are listed in
    /// span order, whatever the program map's iteration order. Precondition by
    /// assignment: `Caller`'s call sites get keys no expression has (§5.3), so
    /// both program edges are `program_only_site`.
    #[test]
    fn unmatched_sites_sharing_a_start_are_in_span_order() {
        let cu = "codeunit 50101 \"C\"\n{\n    procedure GetC(): Codeunit \"C\"\n    begin\n    end;\n\n    procedure Work()\n    begin\n    end;\n\n    procedure Caller()\n    begin\n        GetC().Work();\n    end;\n}\n";
        let c = census_with(&[("src/c.al", cu.as_bytes())], |ws| {
            let r = routine(ws, "Caller");
            assert_eq!(r.call_sites.len(), 2, "precondition: two call sites");
            unkey(&mut r.site_exprs.calls);
        });
        let only: Vec<(u32, u32, u32, u32)> = c
            .unmatched
            .iter()
            .filter(|u| u.reason == "program_only_site")
            .map(|u| (u.start_line, u.start_col, u.end_line, u.end_col))
            .collect();
        assert_eq!(only.len(), 2, "{c:#?}");
        assert_eq!(
            (only[0].0, only[0].1),
            (only[1].0, only[1].1),
            "precondition: the two sites share a start: {only:?}"
        );
        assert!(
            (only[0].2, only[0].3) < (only[1].2, only[1].3),
            "program-only sites sharing a start are in span order: {only:?}"
        );
    }

    /// FP-03: a dependency source row of an app the graph does not know has no
    /// file (`append_dependency_rows` projects it with `file = None`) and keeps
    /// its call sites. They count unpaired, as before the key join, and nothing
    /// panics. Hand-stated: `Caller`'s row is given no file and a dependency
    /// unit.
    #[test]
    fn a_dependency_row_with_no_file_counts_its_sites_unpaired() {
        let c = census_with(&[("src/m.al", TWO_CALLS.as_bytes())], |ws| {
            let r = routine(ws, "Caller");
            assert!(r.file.is_some(), "precondition: the row had a file");
            r.file = None;
            r.source_anchor.source_unit_id =
                "dep:dddddddd-0000-0000-0000-000000000099:src/m.al".into();
        });
        assert_eq!(
            counts(&c),
            SiteCensus {
                l3_call_sites: 2,
                program_sites: 2,
                no_program_site: 2,
                program_only_site: 2,
                ..Default::default()
            },
            "{c:#?}"
        );
    }

    /// The rows named `name`, by position (`RoutineIx`).
    fn rows_named(rows: &crate::program::model::workspace::ModelRows, name: &str) -> Vec<usize> {
        rows.workspace
            .routines
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == name)
            .map(|(ri, _)| ri)
            .collect()
    }

    /// The distinct workspace program nodes named `name_lc`, graph order.
    fn nodes_named(ctx: &ProgramContext, name_lc: &str) -> Vec<RoutineNodeId> {
        let mut out: Vec<RoutineNodeId> = Vec::new();
        for n in &ctx.graph().routines {
            if n.id.object.app == ctx.primary_app_ref
                && &*n.id.name_lc == name_lc
                && !out.contains(&n.id)
            {
                out.push(n.id.clone());
            }
        }
        out
    }

    /// T7a (#160 §5.10; the `GetPurchaseHeaderPageID` shape): one procedure
    /// declared in `#if A` / `#else` arms at two lines, same signature. One node,
    /// two rows at two anchors; J2 = the second arm's row (the surface keeps the
    /// last declaration), unchanged by 11b. Restated by 11b T3 (spec §5.4): the
    /// first arm's site is now `matched` (the caller check is node equality, and
    /// both arms' rows are the one node), no longer `caller_mismatch`.
    #[test]
    fn j2_row_two_anchors_one_node_is_the_last_arm() {
        let src = "codeunit 50100 \"S\"\n{\n#if A\n    procedure P()\n    begin\n        Message('a');\n    end;\n#else\n    procedure P()\n    begin\n        Message('b');\n    end;\n#endif\n\n    procedure Caller()\n    begin\n        P();\n    end;\n}\n";
        let (_dir, ctx, report, rows) = single_app(&[("src/s.al", src)]);
        let p = rows_named(&rows, "P");
        assert_eq!(p.len(), 2, "precondition: two rows");
        let nodes = nodes_named(&ctx, "p");
        assert_eq!(nodes.len(), 1, "precondition: one node");
        let line = |ri: usize| rows.workspace.routines[ri].source_anchor.start_line;
        assert_eq!(
            (line(p[0]), line(p[1])),
            (3, 8),
            "precondition: two anchors"
        );
        let c = site_census_rows(report.edge_view(), &ctx, &rows, None);
        let mismatched: Vec<(u32, &str)> = c
            .unmatched
            .iter()
            .map(|u| (u.start_line, u.reason))
            .collect();
        assert_eq!(
            mismatched,
            Vec::<(u32, &str)>::new(),
            "the first arm's site is matched, not caller_mismatch"
        );
        assert_eq!(
            (c.caller_mismatch, c.matched),
            (0, 3),
            "every site pairs (both arms' Message, and Caller's P): {c:#?}"
        );
        assert_eq!(
            rows.row_nodes.j2_row.get(&nodes[0]).copied(),
            Some(u32::try_from(p[1]).unwrap()),
            "j2_row = the second arm's row"
        );
    }

    /// T7b's source: a split header whose `#if` arms differ in a parameter type.
    const ONE_ANCHOR_TWO_NODES: &str = "codeunit 50100 \"S\"\n{\n#if A\n    procedure P(X: Integer)\n#else\n    procedure P(X: Text)\n#endif\n    begin\n        Message('p');\n    end;\n\n    procedure Caller()\n    begin\n        P(1);\n        P('x');\n    end;\n}\n";

    /// T7b restated by 11b T3 (#160 11b spec §4.2, §5.4; the
    /// `AcquireTokenFromCache` shape): a split header whose arms differ in a
    /// parameter type. Two nodes, two rows at one anchor; J2 is node-filtered, so
    /// each node maps to its OWN row (until 11b both mapped to the first row, the
    /// cross-node alias).
    #[test]
    fn j2_row_one_anchor_two_nodes_is_each_nodes_own_row() {
        let (_dir, ctx, _report, rows) = single_app(&[("src/s.al", ONE_ANCHOR_TWO_NODES)]);
        let p = rows_named(&rows, "P");
        assert_eq!(p.len(), 2, "precondition: two rows");
        let nodes = nodes_named(&ctx, "p");
        assert_eq!(nodes.len(), 2, "precondition: two nodes");
        assert_ne!(
            nodes[0].sig_fp, nodes[1].sig_fp,
            "precondition: two signatures"
        );
        let anchor = |ri: usize| {
            let a = &rows.workspace.routines[ri].source_anchor;
            (a.start_line, a.start_column)
        };
        assert_eq!(anchor(p[0]), anchor(p[1]), "precondition: one anchor");
        let own: std::collections::HashSet<_> = p
            .iter()
            .map(|&ri| rows.row_nodes.node_of[ri].clone())
            .collect();
        assert_eq!(own.len(), 2, "precondition: the two rows are two nodes");
        for &ri in &p {
            let n = rows.row_nodes.node_of[ri]
                .clone()
                .expect("precondition: each row has a node");
            assert!(nodes.contains(&n), "precondition: a P node");
            assert_eq!(
                rows.row_nodes.j2_row.get(&n).copied(),
                Some(u32::try_from(ri).unwrap()),
                "j2_row of {n:?} = that node's own row {ri}"
            );
        }
    }

    /// T7c (#160 §5.10; the `GetSalesHeaderPageID` twins): a split header whose
    /// arms differ only in an attribute. One node, two rows at one anchor; J2 =
    /// the first row.
    #[test]
    fn j2_row_one_anchor_one_node_is_the_first_row() {
        let src = "codeunit 50100 \"S\"\n{\n#if A\n    [Obsolete('x', '27.0')]\n    procedure P()\n#else\n    procedure P()\n#endif\n    begin\n        Message('p');\n    end;\n\n    procedure Caller()\n    begin\n        P();\n    end;\n}\n";
        let (_dir, ctx, _report, rows) = single_app(&[("src/s.al", src)]);
        let p = rows_named(&rows, "P");
        assert_eq!(p.len(), 2, "precondition: two rows");
        let nodes = nodes_named(&ctx, "p");
        assert_eq!(nodes.len(), 1, "precondition: one node");
        let anchor = |ri: usize| {
            let a = &rows.workspace.routines[ri].source_anchor;
            (a.start_line, a.start_column)
        };
        assert_eq!(anchor(p[0]), anchor(p[1]), "precondition: one anchor");
        assert_eq!(
            rows.row_nodes.j2_row.get(&nodes[0]).copied(),
            Some(u32::try_from(p[0]).unwrap()),
            "j2_row = the first row"
        );
    }

    /// T9 (#160 §5.9, P8): `ws-cross-object-chain`, cross-app, has one collision
    /// group: two symbol-only `OnRun` rows of codeunit 60105 sharing one id.
    #[test]
    fn collision_census_counts_groups() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-cross-object-chain");
        let a = cross_app_assemble(
            &crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default()),
            false,
        )
        .expect("cross-app build");
        let rows = &a.rows.workspace.routines;
        let mut by_id: HashMap<&str, Vec<&ModelRoutine>> = HashMap::new();
        for r in rows {
            by_id.entry(r.id.as_str()).or_default().push(r);
        }
        let groups: Vec<&Vec<&ModelRoutine>> = by_id.values().filter(|g| g.len() > 1).collect();
        assert_eq!(groups.len(), 1, "precondition: one shared id");
        assert!(
            groups[0]
                .iter()
                .all(|r| r.name == "OnRun" && r.source_anchor.source_unit_id.is_empty()),
            "precondition: two symbol-only OnRun rows: {:?}",
            groups[0]
                .iter()
                .map(|r| (&r.name, &r.source_anchor.source_unit_id))
                .collect::<Vec<_>>()
        );
        let c = crate::program::model::workspace::collision_census(
            &a.rows.workspace,
            &a.rows.row_nodes,
        );
        assert_eq!(
            (c.collision_groups, c.collision_rows, c.rows_symbol_only),
            (1, 2, 2),
            "one group of two symbol-only rows: {c:?}"
        );
        assert_eq!(
            (c.routine_rows, c.distinct_ids),
            (rows.len(), by_id.len()),
            "{c:?}"
        );
    }
}

// The adapter tests: a child module, for private access.
#[cfg(test)]
#[path = "program_calls_adapter_tests.rs"]
mod adapter_tests;

// ENG-762: the configured sites against the impact graph's labels.
#[cfg(test)]
#[path = "configured_sites_tests.rs"]
pub(crate) mod configured_sites_tests;

#[cfg(test)]
#[path = "temporary_table_event_tests.rs"]
mod temporary_table_event_tests;

#[cfg(test)]
mod no_fallback_tests {
    use super::*;

    /// S3.2, the SOURCE-bearing dependency arm (`RouteTarget::Routine` into
    /// another app; the symbol-only arm is pinned by
    /// `interface_with_workspace_and_dependency_implementers`). Hand-stated: the
    /// dependency `.app` ships source for interface `IDep` and its only
    /// implementer `DepImpl`; the workspace calls `X.Go` on an `IDep`. The site is
    /// one to-less `Interface`+`ExternalTarget` edge naming `DepImpl` — it used
    /// to be `InterfaceNoImpl` (the route was dropped).
    #[test]
    fn interface_into_a_source_bearing_dependency_keeps_its_implementer() {
        use crate::engine::deps::app_package_zip::test_apps;
        let root = std::env::temp_dir().join(format!("s32-src-dep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join(".alpackages")).unwrap();
        let dep = "dddddddd-0003-0000-0000-0000000003b2";
        std::fs::write(
            root.join("app.json"),
            format!(
                r#"{{"id":"11111111-0000-0000-0000-0000000003b2","name":"Host","publisher":"P","version":"1.0.0.0","dependencies":[{{"id":"{dep}","name":"Dep","publisher":"Microsoft","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            root.join("src/W.Codeunit.al"),
            "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        X: Interface IDep;\n    begin\n        X.Go();\n    end;\n}\n",
        )
        .unwrap();
        let manifest = test_apps::manifest_xml(dep, "Dep");
        let symbols = br#"{"Interfaces":[{"Name":"IDep","Methods":[{"Name":"Go","Parameters":[]}]}],"Codeunits":[{"Id":60001,"Name":"DepImpl","ImplementedInterfaces":["IDep"],"Methods":[{"Name":"Go","Parameters":[]}]}]}"#;
        std::fs::write(
            root.join(".alpackages/dep.app"),
            test_apps::build_app(&[
                ("NavxManifest.xml", manifest.as_bytes()),
                ("SymbolReference.json", symbols),
                (
                    "src/IDep.Interface.al",
                    b"interface IDep\n{\n    procedure Go();\n}\n",
                ),
                (
                    "src/DepImpl.Codeunit.al",
                    b"codeunit 60001 DepImpl implements IDep\n{\n    procedure Go()\n    begin\n    end;\n}\n",
                ),
            ]),
        )
        .unwrap();

        let (ctx, report, l3) = build_models(&root).unwrap();
        let (calls, census) = resolved_calls_from_program(report.edge_view(), &ctx, &l3, true);
        std::fs::remove_dir_all(&root).ok();
        let caller = l3
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Caller")
            .unwrap();
        let cs = &caller.call_sites[0];
        let got: Vec<_> = calls
            .kept_edges()
            .iter()
            .filter(|e| e.callsite_id == cs.id)
            .collect();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].dispatch_kind, DispatchKind::Interface);
        assert_eq!(got[0].one(), None);
        assert_eq!(got[0].resolution, Resolution::ExternalTarget);
        assert_eq!(
            got[0].external_type_ref,
            Some(ExternalTypeRef {
                kind: "Codeunit".to_string(),
                name: "DepImpl".to_string()
            })
        );
        assert_eq!(census.adapter_interface_dependency_impls, 1);
        // S3.3: the dependency routine is named, and its body is NOT analysed
        // (so no detector may read its empty facts as "no effects").
        assert_eq!(
            calls.external_targets.len(),
            1,
            "{:?}",
            calls.external_targets
        );
        let t = &calls.external_targets[0];
        assert_eq!(t.callsite_id, cs.id);
        assert!(t.target.ends_with("/Codeunit/60001::go/0"), "{}", t.target);
        assert_eq!(
            t.body,
            Some(crate::program::registry::BodyState::NotAnalyzed)
        );
    }

    /// S3.1: a call site the program engine gives no edge for is an honest
    /// `Unknown(NoProgramSite)` — never the legacy resolver's answer. Hand-stated:
    /// one model call site is given a key no program edge has (#160 §5.3:
    /// `u32::MAX - e`; it used to move the site's span). That site would
    /// otherwise resolve (it is an ordinary workspace call).
    #[test]
    fn a_site_without_a_program_edge_is_unknown_not_legacy_resolved() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/r0-corpus/ws-cross-object-chain");
        let (ctx, report, mut l3) = build_models(&ws).unwrap();
        let (ri, ci) = l3
            .workspace
            .routines
            .iter()
            .enumerate()
            .find_map(|(ri, r)| (!r.call_sites.is_empty()).then_some((ri, 0)))
            .unwrap();
        let cs_id = l3.workspace.routines[ri].call_sites[ci].id.clone();
        let before = resolved_calls_from_rows(report.edge_view(), &ctx, &l3, true, None).0;
        let resolved_before: Vec<_> = before
            .kept_edges()
            .iter()
            .filter(|e| e.callsite_id == cs_id)
            .collect();
        assert!(
            resolved_before.iter().any(|e| e.one().is_some()),
            "precondition: the site resolves while its program edge is found: {resolved_before:?}"
        );

        let e = l3.workspace.routines[ri]
            .site_exprs
            .calls
            .get_mut(ci)
            .expect("precondition: the walk keyed the call site");
        unkey(std::slice::from_mut(e));
        let (calls, census) = resolved_calls_from_rows(report.edge_view(), &ctx, &l3, true, None);
        let site: Vec<_> = calls
            .kept_edges()
            .iter()
            .filter(|e| e.callsite_id == cs_id)
            .collect();
        assert_eq!(site.len(), 1, "{site:?}");
        assert_eq!(site[0].one(), None);
        assert_eq!(
            site[0].resolution,
            Resolution::Unknown(ModelReason::NoProgramSite)
        );
        assert_eq!(census.adapter_l3_fallback_sites, 1);
    }
}
