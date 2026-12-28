//! Route-level APPLICABILITY predicates for Phase 4 fan-out resolution.
//!
//! A WITNESS proves a route's target EXISTS; it does NOT prove the call SITE
//! dispatches to it.  A fresh-only fan-out route is justified (`fresh_ahead_*`)
//! ONLY when a route-level, SITE-CONTEXTUAL applicability predicate passes;
//! FAIL → `unverified_extra` (a real false edge).
//!
//! Three predicates are provided:
//! - [`interface_route_applicable`] — validates an interface-dispatch fan-out
//!   route against the call site's interface name, called member, and arity.
//! - [`implicit_trigger_route_applicable`] — validates an implicit-trigger
//!   fan-out route (OnInsert / OnModify / OnDelete / OnRename / OnValidate)
//!   against the record-op context.
//! - [`instance_builtin_route_applicable`] — validates that a method name is in
//!   THAT object-kind's instance-builtin catalog (kind-uniform, no per-site state).
//!
//! Clean-room: this module does NOT import from L3 logic.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::ObjectKind;

use crate::program::node::{ObjectNodeId, RoutineNodeId};
use crate::program::resolve::member_catalog::{MemberCatalogKind, member_builtin};
use crate::program::resolve::reads::{GraphReads, IndexReads};
use crate::program::resolve::receiver::FrameworkKind;

// ---------------------------------------------------------------------------
// Types for RecordOpCtx
// ---------------------------------------------------------------------------

/// Lowercased field name used as the field identity for a `Validate` trigger.
///
/// When the call site is `Rec.Validate(FieldName)`, the field name is lowercased
/// and stored here, its `""` read as `"`. The trigger's
/// `RoutineNodeId.enclosing_member_lc` keeps the `""`: match them with
/// [`is_member_named`] (ENG-604).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldRef(pub String);

/// The specific record-database operation kind at a call site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordOpKind {
    Insert,
    Modify,
    Delete,
    Rename,
    Validate,
}

/// Whether the record operation's run-trigger argument is `true`, `false`, or
/// conditionally guarded at the call site.
///
/// `False` suppresses all trigger edges unconditionally.
/// `True` fires triggers unconditionally.
/// `Guarded` fires triggers conditionally; the route is emitted with a
/// `RunTriggerGuarded` condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunTrigger {
    True,
    False,
    Guarded,
}

/// Site-contextual description of a record-operation implicit-trigger dispatch.
///
/// This struct captures the CALL-SITE context needed by
/// [`implicit_trigger_route_applicable`] to validate that a proposed fan-out
/// route to a trigger really does fire for this particular operation and field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOpCtx {
    /// The database operation kind (Insert / Modify / Delete / Rename / Validate).
    pub kind: RecordOpKind,
    /// The table node on which the operation is being called.
    pub table: ObjectNodeId,
    /// For `Validate`: the specific field being validated (lowercased name).
    /// `None` for Insert / Modify / Delete / Rename.
    pub field: Option<FieldRef>,
    /// Whether the run-trigger flag is statically true, false, or guarded.
    pub run_trigger: RunTrigger,
}

// ---------------------------------------------------------------------------
// Predicate: interface_route_applicable
// ---------------------------------------------------------------------------

/// Returns `true` iff a fresh fan-out route to `target` is applicable for a
/// call site that dispatches via the interface reference `r`, bound
/// `binding` from the receiver's declaring scope (ENG-152), calling member
/// `called_member_lc` with arity `called_arity`.
///
/// # Conditions (all must hold)
/// 1. `target.name_lc == called_member_lc` — the route targets the right method.
/// 2. `target.params_count == called_arity` — arity matches the call site.
/// 3. The target's OBJECT implements one of the interfaces `binding` names, or
///    one derived from it (`IndexReads::implementers_for`, by identity).
/// 4. The match is UNAMBIGUOUS: exactly one routine in the target object has
///    `(name_lc == called_member_lc, params_count == called_arity)`.  Multiple
///    → `false` (caller emits Unresolved rather than a false-confident route).
///
/// AL has no explicit method-level interface wiring; the contract is an implicit
/// public-signature match.  Same-name-same-arity type-disambiguation is deferred
/// to Phase 1B.3 → those punt to `false` here.
pub fn interface_route_applicable(
    binding: &crate::program::graph::InterfaceBinding,
    r: &crate::program::node_extract::InterfaceRef,
    called_member_lc: &str,
    called_arity: usize,
    target: &RoutineNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    // 1+2. Name + arity must match the call site.
    if target.name_lc != called_member_lc {
        return false;
    }
    if target.params_count != called_arity {
        return false;
    }

    // 3. Target's object must implement the interface: itself, or through an
    //    interface derived from it (ENG-142), by identity (ENG-152).
    if graph.object_first(&target.object).is_none()
        || !index.implementers_for(binding, r).contains(&target.object)
    {
        return false;
    }

    // 4. Unambiguous: exactly one routine in this object matches (name, arity).
    let matching_arity = index
        .routines_in_object(graph, &target.object, called_member_lc)
        .filter(|r| r.params_count == called_arity)
        .count();
    matching_arity == 1
}

// ---------------------------------------------------------------------------
// Site rule: which implicit-trigger routes a record-operation site can fire
// ---------------------------------------------------------------------------

/// The site rules of one record operation's implicit-trigger dispatch, read from
/// its arguments (engine-switch S3.4: the resolver applies them, so the fan-out
/// it emits is what can fire; the B3 adapter used to filter after the fact).
///
/// - `run_trigger`: the RunTrigger argument of `Insert` / `Modify` / `Delete` /
///   `DeleteAll` (argument 0) and `ModifyAll` (argument 2). A boolean literal is
///   `Some(b)`; a MISSING argument is `Some(false)`: measured on BC 28 (Cronus28,
///   2026-10-07), `Insert()`, `Modify()`, `Delete()`, `ModifyAll(F, V)` and
///   `DeleteAll()` run no table trigger, and `ModifyAll(F, V, true)` /
///   `DeleteAll(true)` run it once per row. Any other expression is `None`
///   (may fire). `Rename` and `Validate` take no RunTrigger and always fire.
///   The body pipeline's `run_trigger` field stays literal-only: d29 reads it
///   for the platform's database events, which are a different question.
/// - `validate_field`: `Validate`'s first argument's source text, quotes
///   stripped, doubled quotes collapsed, folded (`implicit_edges`'
///   `normalize_field_name`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerSiteRule {
    pub is_validate: bool,
    pub run_trigger: Option<bool>,
    pub validate_field: Option<String>,
}

impl TriggerSiteRule {
    /// Read the rule for the operation `op_lc` (folded) from its arguments.
    #[must_use]
    pub fn of(
        op_lc: &str,
        args: &[al_syntax::ir::ExprId],
        file: &al_syntax::ir::AlFile,
        text: &str,
    ) -> Self {
        use al_syntax::ir::{ExprKind, Literal};
        let slot = match op_lc {
            "insert" | "modify" | "delete" | "deleteall" => Some(0),
            "modifyall" => Some(2),
            _ => None,
        };
        let run_trigger = slot.and_then(|i| match args.get(i) {
            None => Some(false),
            Some(&a) => match &file.ir.expr(a).kind {
                ExprKind::Literal(Literal::Bool(b)) => Some(*b),
                _ => None,
            },
        });
        let is_validate = op_lc == "validate";
        let validate_field = if is_validate {
            args.first()
                .and_then(|&a| text.get(file.ir.expr(a).origin.byte()))
                .map(|raw| {
                    crate::program::body::node_util::strip_quotes(raw)
                        .replace("\"\"", "\"")
                        .fold_identifier()
                })
        } else {
            None
        };
        TriggerSiteRule {
            is_validate,
            run_trigger,
            validate_field,
        }
    }

    /// Can this site fire the trigger routine `target`? `RunTrigger = false`
    /// (a literal, or the argument left out) fires nothing; a `Validate` fires only its own
    /// field's `OnValidate`.
    #[must_use]
    pub fn admits(&self, target: &RoutineNodeId) -> bool {
        self.run_trigger != Some(false)
            && (!self.is_validate
                || self
                    .validate_field
                    .as_deref()
                    .is_some_and(|f| is_member_named(target.enclosing_member_lc.as_deref(), f)))
    }
}

/// ENG-604: whether a trigger's member (`RoutineNodeId::enclosing_member_lc`, which
/// keeps a quoted name's `""` as the IR does) is the field `field_lc` (folded, its
/// `""` already read as `"`, as a `Validate` argument and a subscriber's element
/// give it). AL's own name for `"Qty ""A"""` is `Qty "A"` (alc: an element
/// `'Qty ""A""'` is AL0295, field not found).
#[must_use]
pub(crate) fn is_member_named(member_lc: Option<&str>, field_lc: &str) -> bool {
    member_lc.is_some_and(|m| crate::program::body::scope::unescape_al_identifier(m) == field_lc)
}

// ---------------------------------------------------------------------------
// Predicate: implicit_trigger_route_applicable
// ---------------------------------------------------------------------------

/// Returns `true` iff a fresh fan-out route to `target` is applicable for the
/// record-operation implicit-trigger dispatch described by `ctx`.
///
/// # Rules
/// - `ctx.run_trigger == False` → ALWAYS `false` (no trigger fires for
///   `Insert(false)`, `Modify(false)`, etc.).
/// - The target's `name_lc` must match the correct trigger name for `ctx.kind`:
///   - `Insert`   → `oninsert`   (object-level trigger; `enclosing_member_lc` is `None`)
///   - `Modify`   → `onmodify`   (same)
///   - `Delete`   → `ondelete`   (same)
///   - `Rename`   → `onrename`   (same)
///   - `Validate` → `onvalidate` AND `target.enclosing_member_lc` must equal
///     `ctx.field` (the SPECIFIC field being validated — a route to a different
///     field's `OnValidate` is NOT applicable).
/// - The target's object must be `ctx.table` (the base table) OR a
///   `TableExtension` of it (resolved via `index.extensions_of`).
pub fn implicit_trigger_route_applicable(
    ctx: &RecordOpCtx,
    target: &RoutineNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    // run_trigger == False → never fires any trigger.
    if ctx.run_trigger == RunTrigger::False {
        return false;
    }

    // Trigger name + field specificity check.
    // ENG-15: `On<Op>`, and a table extension's `OnBefore<Op>`/`OnAfter<Op>`.
    let family = crate::program::resolve::edge::trigger_family(&target.name_lc);
    let trigger_name_ok = match &ctx.kind {
        RecordOpKind::Insert => family == Some("insert") && target.enclosing_member_lc.is_none(),
        RecordOpKind::Modify => family == Some("modify") && target.enclosing_member_lc.is_none(),
        RecordOpKind::Delete => family == Some("delete") && target.enclosing_member_lc.is_none(),
        RecordOpKind::Rename => family == Some("rename") && target.enclosing_member_lc.is_none(),
        RecordOpKind::Validate => {
            if family != Some("validate") {
                return false;
            }
            // Must target the SPECIFIC field's OnValidate.
            match (&ctx.field, &target.enclosing_member_lc) {
                (Some(FieldRef(field_lc)), Some(enc_lc)) => {
                    is_member_named(Some(enc_lc.as_str()), field_lc)
                }
                // ctx has no field (shouldn't happen for Validate) or target
                // has no enclosing_member (an object-level trigger, not a field one).
                _ => false,
            }
        }
    };
    if !trigger_name_ok {
        return false;
    }

    // Object identity: target must be on ctx.table or a TableExtension of it.
    target_is_on_table_or_extension(&target.object, &ctx.table, graph, index)
}

/// `target_object == table_id`, or `target_object` is a `TableExtension` of it.
///
/// The extension index is keyed by the folded RAW `extends_target`, so the table
/// is looked up by its node's (raw) name, whatever its key arm: a name key holds
/// the LOGICAL name (#250), which differs when the name holds `""`.
///
/// [`implicit_trigger_route_applicable`] uses it for the object-identity half, and
/// `semantic_golden`'s route-applicability contract uses it alone for `Validate`
/// routes (its recovered site context has no field, so the field-matching check
/// would always fail).
pub(crate) fn target_is_on_table_or_extension(
    target_object: &ObjectNodeId,
    table_id: &ObjectNodeId,
    graph: &dyn GraphReads,
    index: &dyn IndexReads,
) -> bool {
    if target_object == table_id {
        return true;
    }
    let Some(table) = graph.object(table_id) else {
        return false;
    };
    let table_name_lc = table.name.fold_identifier();
    !table_name_lc.is_empty()
        && index
            .extensions_of(ObjectKind::TableExtension, &table_name_lc)
            .each()
            .any(|(e, _)| e == target_object)
}

// ---------------------------------------------------------------------------
// Predicate: instance_builtin_route_applicable
// ---------------------------------------------------------------------------

/// Returns `true` iff `method_lc` (already lowercased) is a known
/// instance-builtin method for the given object `kind`.
///
/// Delegates to the `member_builtin` catalog (Phase 3 clean-room catalog):
/// - `Page`   → `PAGE_INSTANCE` catalog via
///   `MemberCatalogKind::Framework(FrameworkKind::PageInstance)`.
/// - `Report` → `REPORT_INSTANCE` catalog via
///   `MemberCatalogKind::Framework(FrameworkKind::ReportInstance)`.
/// - All other kinds → `false`.
///
/// This predicate is kind-uniform (no per-object-instance data), which covers
/// every catalog member uniformly — `RunModal`/`Run`/`Close`/`SaveAsPdf`-class
/// category methods AND `SetRecord`/`SetTableView`/`GetRecord`/
/// `SetSelectionFilter`-class methods alike (argtype-dispatch-and-page-catalog
/// plan, Task 1: these are real, unconditional platform intrinsics — see
/// `resolver::is_metadata_sensitive_instance_method`'s doc for the
/// provenance). This predicate only checks CATALOG MEMBERSHIP of an already-
/// emitted route's method name (the `semantic_golden` applicability teeth's
/// soundness check) — it does not decide which methods `resolve_member`
/// emits a route for; that decision (the `SaveRecord`-only CurrPage
/// exclusion) lives entirely in `resolver::is_metadata_sensitive_instance_
/// method`, consulted only by the `Object{kind}` catalog-fallback arm.
pub fn instance_builtin_route_applicable(kind: ObjectKind, method_lc: &str) -> bool {
    match kind {
        ObjectKind::Page => member_builtin(
            MemberCatalogKind::Framework(&FrameworkKind::PageInstance),
            method_lc,
        ),
        ObjectKind::Report => member_builtin(
            MemberCatalogKind::Framework(&FrameworkKind::ReportInstance),
            method_lc,
        ),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::program::resolve::index::ResolveIndex;

    use crate::program::graph::{ObjectIndex, ProgramGraph};
    use crate::program::node::{AppRef, AppRegistry, ObjKey, ObjectNodeId, RoutineNodeId};
    use crate::program::node_extract::{AbiParams, Access, ObjectNode, RoutineNode};
    use crate::program::topology::DependencyGraph;
    use crate::snapshot::{AppId, TrustTier};
    use al_syntax::ir::ObjectKind;

    /// ENG-604: a member key as the IR spells it (`qty ""a""`) is the field
    /// `qty "a"`; another field, or no member, is not.
    #[test]
    fn a_member_with_doubled_quotes_is_its_unescaped_field() {
        assert!(is_member_named(Some(r#"qty ""a"""#), r#"qty "a""#));
        assert!(is_member_named(Some("b"), "b"));
        assert!(!is_member_named(Some(r#"qty ""a"""#), "b"));
        assert!(!is_member_named(None, r#"qty "a""#));
    }

    // -------------------------------------------------------------------------
    // Fixture helpers
    // -------------------------------------------------------------------------

    fn make_app() -> (AppRegistry, AppRef) {
        let mut apps = AppRegistry::default();
        let r = apps.intern(&AppId {
            guid: String::new(),
            name: "TestApp".into(),
            publisher: "T".into(),
            version: "1.0.0.0".into(),
        });
        (apps, r)
    }

    fn make_obj(
        app: AppRef,
        kind: ObjectKind,
        name: &str,
        implements: Vec<&str>,
        extends_target: Option<&str>,
    ) -> ObjectNode {
        ObjectNode {
            id: ObjectNodeId {
                app,
                kind,
                key: ObjKey::Name(name.fold_identifier().into()),
            },
            name: name.into(),
            declared_id: None,
            extends_target: extends_target.map(Into::into),
            extends_some_builds: vec![],
            extends_namespace: None,
            implements: implements.into_iter().map(Into::into).collect(),
            interface_bases: vec![],
            tier: TrustTier::Workspace,
            source_table: None,
            table_no: None,
            source_table_temporary: false,
            source_table_unknown: false,
            presence: Box::default(),
            page_controls: vec![],
            fields: vec![],
            dataitems: vec![],
            query_columns: Vec::new(),
            dataset: Default::default(),
            protected_vars: Vec::new(),
            parse_incomplete: false,
            closed_enum: false,
            internal: false,
            symbol_internal: false,
            enum_impls: Vec::new(),
            lookup_pages: Vec::new(),
            obsolete_gone: false,
            page_ui: Default::default(),
        }
    }

    fn make_routine(
        obj_id: &ObjectNodeId,
        name: &str,
        params: usize,
        enclosing: Option<&str>,
    ) -> RoutineNode {
        RoutineNode {
            id: RoutineNodeId {
                object: obj_id.clone(),
                name_lc: name.fold_identifier().into(),
                enclosing_member_lc: enclosing.map(|s| s.fold_identifier().into()),
                params_count: params,
                sig_fp: 0,
                request_page: false,
            },
            name: name.into(),
            is_trigger: enclosing.is_some()
                || matches!(
                    name.fold_identifier().as_str(),
                    "oninsert" | "onmodify" | "ondelete" | "onrename" | "onvalidate"
                ),
            access: Access::Public,
            tier: TrustTier::Workspace,
            event_subscribers: vec![],
            subscriber_instance_manual: false,
            publisher_kind: None,
            include_sender: None,
            publisher_isolated: false,
            abi_routine_kind: None,
            abi_event_kind: None,
            param_sig_key: Default::default(),
            return_type: None,
            return_type_id: None,
            abi_overload_collapsed: false,
            source_overload_aliased: false,
            returns_vary: false,
            preproc_context: Box::default(),
            source_unit: None,
            abi_params: AbiParams::Missing,
            abi_method_id: None,
        }
    }

    fn build_graph(
        apps: AppRegistry,
        objects: Vec<ObjectNode>,
        routines: Vec<RoutineNode>,
    ) -> (ProgramGraph, ResolveIndex) {
        let mut sorted_objects = objects;
        sorted_objects.sort_by(|a, b| a.id.cmp(&b.id));
        let obj_index = ObjectIndex::build(&sorted_objects);
        let graph = ProgramGraph {
            apps,
            topology: DependencyGraph::default(),
            objects: sorted_objects.into(),
            routines: routines
                .iter()
                .map(RoutineNode::clone)
                .collect::<Vec<_>>()
                .into(),
            obj_index,
            ..Default::default()
        };
        let index = ResolveIndex::build(&graph);
        (graph, index)
    }

    // -------------------------------------------------------------------------
    // Interface-route fixture
    // -------------------------------------------------------------------------

    /// Builds a minimal fixture:
    /// - Interface "IFoo"
    /// - Codeunit "FooImpl" implements IFoo, declares `Bar()` (0 params) and
    ///   `Baz(x)` (1 param).
    /// - Codeunit "Other" does NOT implement IFoo.
    fn iface_fixture() -> (ProgramGraph, ResolveIndex, ObjectNodeId, ObjectNodeId) {
        let (apps, app) = make_app();

        let iface_obj = make_obj(app, ObjectKind::Interface, "IFoo", vec![], None);
        let impl_obj = make_obj(app, ObjectKind::Codeunit, "FooImpl", vec!["IFoo"], None);
        let other_obj = make_obj(app, ObjectKind::Codeunit, "Other", vec![], None);

        let iface_id = iface_obj.id.clone();
        let impl_id = impl_obj.id.clone();

        let bar = make_routine(&impl_id, "bar", 0, None);
        let baz = make_routine(&impl_id, "baz", 1, None);

        let objects = vec![iface_obj, impl_obj, other_obj];
        let routines = vec![bar, baz];
        let (graph, index) = build_graph(apps, objects, routines);
        (graph, index, iface_id, impl_id)
    }

    /// [`interface_route_applicable`] for a call through `iface`, a bare name
    /// bound from the target's app (ENG-152), as these single-app fixtures read it.
    fn applicable(
        iface: &str,
        member: &str,
        arity: usize,
        target: &RoutineNodeId,
        graph: &ProgramGraph,
        index: &ResolveIndex,
    ) -> bool {
        let r: crate::program::node_extract::InterfaceRef = iface.into();
        let b = graph.bind_interface(target.object.app, &r);
        interface_route_applicable(&b, &r, member, arity, target, graph, index)
    }

    // -------------------------------------------------------------------------
    // interface_route_applicable — positive
    // -------------------------------------------------------------------------

    #[test]
    fn interface_applicable_happy_path_bar() {
        let (graph, index, _iface_id, impl_id) = iface_fixture();
        let target = RoutineNodeId {
            object: impl_id,
            name_lc: "bar".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            applicable("ifoo", "bar", 0, &target, &graph, &index),
            "FooImpl implements IFoo and has a unique Bar() → applicable"
        );
    }

    /// ENG-142: `IFoo extends IBase`, so FooImpl (which implements IFoo)
    /// implements IBase too, and its `Bar()` is an applicable route for a call
    /// through `IBase` (the semantic audit's check of an interface route).
    /// Mutation (2026-11-19): the `implementers_of` half of check 3 dropped ->
    /// not applicable (red); restored, green.
    #[test]
    fn interface_applicable_through_a_derived_interface() {
        let (apps, app) = make_app();
        let mut iface = make_obj(app, ObjectKind::Interface, "IFoo", vec![], None);
        iface.interface_bases = vec!["IBase".into()];
        let base = make_obj(app, ObjectKind::Interface, "IBase", vec![], None);
        let imp = make_obj(app, ObjectKind::Codeunit, "FooImpl", vec!["IFoo"], None);
        let other = make_obj(app, ObjectKind::Codeunit, "Other", vec![], None);
        let impl_id = imp.id.clone();
        let other_id = other.id.clone();
        let routines = vec![
            make_routine(&impl_id, "bar", 0, None),
            make_routine(&other_id, "bar", 0, None),
        ];
        let (graph, index) = build_graph(apps, vec![iface, base, imp, other], routines);
        let target = |object: &ObjectNodeId| RoutineNodeId {
            object: object.clone(),
            name_lc: "bar".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(applicable(
            "ibase",
            "bar",
            0,
            &target(&impl_id),
            &graph,
            &index
        ));
        assert!(!applicable(
            "ibase",
            "bar",
            0,
            &target(&other_id),
            &graph,
            &index
        ));
    }

    // -------------------------------------------------------------------------
    // interface_route_applicable — negative (the brief's mandatory negatives)
    // -------------------------------------------------------------------------

    /// Critical site-context test (gpt flagged): a UNIQUE Baz() route for a Bar()
    /// call is NOT applicable — the method name does not match the call site.
    #[test]
    fn interface_applicable_baz_route_for_bar_call_is_false() {
        let (graph, index, _iface_id, impl_id) = iface_fixture();
        // A route pointing at Baz (1-param) being considered for a call to Bar(0).
        let target = RoutineNodeId {
            object: impl_id,
            name_lc: "baz".into(),
            enclosing_member_lc: None,
            params_count: 1,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            !applicable("ifoo", "bar", 0, &target, &graph, &index),
            "Baz() route for Bar() call must be false — name mismatch (site-context guard)"
        );
    }

    #[test]
    fn interface_applicable_object_does_not_implement_iface_is_false() {
        let (graph, index, _iface_id, _impl_id) = iface_fixture();
        let other_id = graph
            .objects
            .iter()
            .find(|o| o.name == "Other")
            .unwrap()
            .id
            .clone();
        let target = RoutineNodeId {
            object: other_id,
            name_lc: "bar".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            !applicable("ifoo", "bar", 0, &target, &graph, &index),
            "Object does not implement IFoo → not applicable"
        );
    }

    #[test]
    fn interface_applicable_ambiguous_two_same_name_same_arity_is_false() {
        // Two routines with identical (name_lc, params_count) in the same object.
        let (apps, app) = make_app();
        let impl_obj = make_obj(app, ObjectKind::Codeunit, "FooImpl", vec!["IFoo"], None);
        let impl_id = impl_obj.id.clone();

        let bar1 = make_routine(&impl_id, "bar", 0, None);
        let bar2 = make_routine(&impl_id, "bar", 0, None); // exact duplicate

        let (graph, index) = build_graph(apps, vec![impl_obj], vec![bar1, bar2]);

        let target = RoutineNodeId {
            object: impl_id,
            name_lc: "bar".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            !applicable("ifoo", "bar", 0, &target, &graph, &index),
            "Ambiguous (two Bar() in implementer) → not applicable"
        );
    }

    // -------------------------------------------------------------------------
    // Task 3 (preprocessor foundations plan): the `implements` union-is-sound
    // design decision. A `#if`-conditional `implements` clause (only ever
    // reachable via a whole-object `preproc_split_declaration` header split —
    // see `al_syntax::lower::extract_implements`'s doc) now unions BOTH
    // branches' interface names into `ObjectDecl.implements`/`ObjectNode.
    // implements`, even when they name DIFFERENT (conflicting) interfaces —
    // unlike a singular property (`SourceTable`/`TableNo`), this is
    // INTENTIONALLY NEVER degraded to "no confident value": every consumer of
    // `implements` (this function) only ever asks "MIGHT this object
    // implement `iface`?" for additive may-fire fan-out, never "which ONE
    // interface does it implement?" — so unioning two conditional branches
    // together only WIDENS the implementer set (a sound over-approximation:
    // one branch is always dead at compile time, but nothing here ever
    // fabricates a false SINGLE-target confidence the way a wrongly-picked
    // SourceTable would). This test proves the sound-without-degrade claim:
    // an object unioning `["IThing", "IOther"]` from conflicting `#if`
    // branches is a valid fan-out route target for EITHER interface.
    // -------------------------------------------------------------------------

    #[test]
    fn interface_applicable_conflicting_preproc_union_is_sound_for_both_interfaces() {
        let (apps, app) = make_app();

        let ithing = make_obj(app, ObjectKind::Interface, "IThing", vec![], None);
        let iother = make_obj(app, ObjectKind::Interface, "IOther", vec![], None);
        // Simulates the POST-fix union-read outcome of a `#if COND codeunit 1
        // X implements IThing #else codeunit 1 X implements IOther #endif`
        // split declaration: BOTH conditional interface names land in one
        // `implements` list, never just the first/last branch.
        let impl_obj = make_obj(
            app,
            ObjectKind::Codeunit,
            "SplitImpl",
            vec!["IThing", "IOther"],
            None,
        );
        let impl_id = impl_obj.id.clone();
        let run = make_routine(&impl_id, "run", 0, None);

        let (graph, index) = build_graph(apps, vec![ithing, iother, impl_obj], vec![run]);

        let target = RoutineNodeId {
            object: impl_id,
            name_lc: "run".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            applicable("ithing", "run", 0, &target, &graph, &index),
            "the union must still route-apply for IThing (one of the two \
             conditional branches)"
        );
        assert!(
            applicable("iother", "run", 0, &target, &graph, &index),
            "the union must ALSO still route-apply for IOther (the OTHER \
             conditional branch) — no false narrowing to only the first \
             branch captured"
        );
    }

    // -------------------------------------------------------------------------
    // implicit_trigger_route_applicable fixture
    // -------------------------------------------------------------------------

    /// Builds a trigger fixture:
    /// - Table "Customer" with OnInsert, OnModify, OnValidate(Name), OnValidate(No.)
    /// - TableExtension "CustomerExt" extending "Customer" with OnInsert
    /// - Table "Vendor" (unrelated)
    fn trigger_fixture() -> (ProgramGraph, ResolveIndex, ObjectNodeId, ObjectNodeId) {
        let (apps, app) = make_app();

        let table = make_obj(app, ObjectKind::Table, "Customer", vec![], None);
        let table_ext = make_obj(
            app,
            ObjectKind::TableExtension,
            "CustomerExt",
            vec![],
            Some("Customer"),
        );
        let unrelated = make_obj(app, ObjectKind::Table, "Vendor", vec![], None);

        let table_id = table.id.clone();
        let ext_id = table_ext.id.clone();

        let oninsert = make_routine(&table_id, "oninsert", 0, None);
        let onmodify = make_routine(&table_id, "onmodify", 0, None);
        let onvalidate_name = make_routine(&table_id, "onvalidate", 0, Some("Name"));
        let onvalidate_no = make_routine(&table_id, "onvalidate", 0, Some("No."));
        let ext_oninsert = make_routine(&ext_id, "oninsert", 0, None);

        let objects = vec![table, table_ext, unrelated];
        let routines = vec![
            oninsert,
            onmodify,
            onvalidate_name,
            onvalidate_no,
            ext_oninsert,
        ];
        let (graph, index) = build_graph(apps, objects, routines);
        (graph, index, table_id, ext_id)
    }

    // -------------------------------------------------------------------------
    // implicit_trigger_route_applicable — positive
    // -------------------------------------------------------------------------

    #[test]
    fn trigger_applicable_insert_base_table_true() {
        let (graph, index, table_id, _ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Insert,
            table: table_id.clone(),
            field: None,
            run_trigger: RunTrigger::True,
        };
        let target = RoutineNodeId {
            object: table_id,
            name_lc: "oninsert".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(implicit_trigger_route_applicable(
            &ctx, &target, &graph, &index
        ));
    }

    /// ENG-15: a table extension's `OnBefore<Op>`/`OnAfter<Op>` is an
    /// applicable route of its operation, as the fan-out now emits it; another
    /// family's is not.
    /// Break (2026-11-13): the old `name_lc == "oninsert"` check -> `false`
    /// for `onafterinsert`. Fails; restored, it passes.
    #[test]
    fn trigger_applicable_extension_before_and_after_triggers() {
        let (graph, index, table_id, ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Insert,
            table: table_id,
            field: None,
            run_trigger: RunTrigger::True,
        };
        let target = |name: &str| RoutineNodeId {
            object: ext_id.clone(),
            name_lc: name.into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(implicit_trigger_route_applicable(
            &ctx,
            &target("onafterinsert"),
            &graph,
            &index
        ));
        assert!(implicit_trigger_route_applicable(
            &ctx,
            &target("onbeforeinsert"),
            &graph,
            &index
        ));
        assert!(!implicit_trigger_route_applicable(
            &ctx,
            &target("onaftermodify"),
            &graph,
            &index
        ));
    }

    #[test]
    fn trigger_applicable_insert_table_extension_true() {
        let (graph, index, table_id, ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Insert,
            table: table_id,
            field: None,
            run_trigger: RunTrigger::True,
        };
        let target = RoutineNodeId {
            object: ext_id,
            name_lc: "oninsert".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            implicit_trigger_route_applicable(&ctx, &target, &graph, &index),
            "TableExtension of Customer also fires OnInsert"
        );
    }

    /// T3 (#250). A numberless table `T""""1` (logical `T""1`) is keyed by its
    /// folded LOGICAL name; its node name and the extension's `extends_target`
    /// stay raw. The tested trigger belongs to the EXTENSION, so the
    /// `target.object == ctx.table` shortcut cannot pass it: only the
    /// table-extension index lookup, by the node's name, can.
    ///
    /// Discrimination (2026-10-23): returning the key text in a `Name` arm fails
    /// it; restored, it passes.
    #[test]
    fn trigger_applicable_insert_extension_of_numberless_escaped_table_true() {
        let (apps, app) = make_app();
        let mut table = make_obj(app, ObjectKind::Table, "T\"\"\"\"1", vec![], None);
        table.id.key = ObjKey::Name("t\"\"1".into());
        let ext = make_obj(
            app,
            ObjectKind::TableExtension,
            "TExt",
            vec![],
            Some("T\"\"\"\"1"),
        );
        let table_id = table.id.clone();
        let ext_id = ext.id.clone();
        let ext_oninsert = make_routine(&ext_id, "oninsert", 0, None);
        let (graph, index) = build_graph(apps, vec![table, ext], vec![ext_oninsert]);
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Insert,
            table: table_id,
            field: None,
            run_trigger: RunTrigger::True,
        };
        let target = RoutineNodeId {
            object: ext_id,
            name_lc: "oninsert".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            implicit_trigger_route_applicable(&ctx, &target, &graph, &index),
            "the extension of the numberless table `T\"\"1` fires OnInsert"
        );
    }

    #[test]
    fn trigger_applicable_validate_correct_field_no_true() {
        let (graph, index, table_id, _ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Validate,
            table: table_id.clone(),
            field: Some(FieldRef("no.".into())),
            run_trigger: RunTrigger::True,
        };
        let target = RoutineNodeId {
            object: table_id,
            name_lc: "onvalidate".into(),
            enclosing_member_lc: Some("no.".into()),
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(implicit_trigger_route_applicable(
            &ctx, &target, &graph, &index
        ));
    }

    /// ENG-604: the field `Qty "A"` (a `FieldRef` reads `""` as `"`) fires the
    /// `OnValidate` of the field declared `"Qty ""A"""` (its member keeps `""`).
    ///
    /// DISCRIMINATION (2026-12-16): the `Validate` arm comparing with `==`
    /// (not `is_member_named`) fails it.
    #[test]
    fn trigger_applicable_validate_field_with_doubled_quotes_true() {
        let (graph, index, table_id, _ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Validate,
            table: table_id.clone(),
            field: Some(FieldRef(r#"qty "a""#.into())),
            run_trigger: RunTrigger::True,
        };
        let target = RoutineNodeId {
            object: table_id,
            name_lc: "onvalidate".into(),
            enclosing_member_lc: Some(r#"qty ""a"""#.into()),
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(implicit_trigger_route_applicable(
            &ctx, &target, &graph, &index
        ));
    }

    // -------------------------------------------------------------------------
    // implicit_trigger_route_applicable — negative (brief's mandatory negatives)
    // -------------------------------------------------------------------------

    /// `Insert(false)` must never fire triggers regardless of the trigger target.
    #[test]
    fn trigger_applicable_insert_false_always_false() {
        let (graph, index, table_id, _ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Insert,
            table: table_id.clone(),
            field: None,
            run_trigger: RunTrigger::False, // <— the critical flag
        };
        let target = RoutineNodeId {
            object: table_id,
            name_lc: "oninsert".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            !implicit_trigger_route_applicable(&ctx, &target, &graph, &index),
            "Insert(false) must never emit a trigger edge"
        );
    }

    /// Wrong trigger name: OnModify target for an Insert context.
    #[test]
    fn trigger_applicable_wrong_trigger_name_onmodify_for_insert_is_false() {
        let (graph, index, table_id, _ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Insert,
            table: table_id.clone(),
            field: None,
            run_trigger: RunTrigger::True,
        };
        let target = RoutineNodeId {
            object: table_id,
            name_lc: "onmodify".into(), // <— wrong trigger
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            !implicit_trigger_route_applicable(&ctx, &target, &graph, &index),
            "OnModify target for Insert context must be false"
        );
    }

    /// Validate with the WRONG field: ctx.field is "No." but target is Name's OnValidate.
    #[test]
    fn trigger_applicable_validate_wrong_field_name_for_no_is_false() {
        let (graph, index, table_id, _ext_id) = trigger_fixture();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Validate,
            table: table_id.clone(),
            field: Some(FieldRef("no.".into())),
            run_trigger: RunTrigger::True,
        };
        // Target is the Name field's OnValidate, but ctx says No. is being validated.
        let target = RoutineNodeId {
            object: table_id,
            name_lc: "onvalidate".into(),
            enclosing_member_lc: Some("name".into()), // <— different field
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            !implicit_trigger_route_applicable(&ctx, &target, &graph, &index),
            "Validate(No.) must NOT fire Name's OnValidate"
        );
    }

    /// Trigger on an unrelated table (Vendor) must not fire for Customer Insert.
    #[test]
    fn trigger_applicable_unrelated_table_is_false() {
        let (graph, index, table_id, _ext_id) = trigger_fixture();
        let vendor_id = graph
            .objects
            .iter()
            .find(|o| o.name == "Vendor")
            .unwrap()
            .id
            .clone();
        let ctx = RecordOpCtx {
            kind: RecordOpKind::Insert,
            table: table_id, // Customer
            field: None,
            run_trigger: RunTrigger::True,
        };
        let target = RoutineNodeId {
            object: vendor_id, // Vendor — unrelated
            name_lc: "oninsert".into(),
            enclosing_member_lc: None,
            params_count: 0,
            sig_fp: 0,
            request_page: false,
        };
        assert!(
            !implicit_trigger_route_applicable(&ctx, &target, &graph, &index),
            "Vendor's OnInsert must not fire for Customer.Insert"
        );
    }

    // -------------------------------------------------------------------------
    // instance_builtin_route_applicable (brief's mandatory negatives + positive)
    // -------------------------------------------------------------------------

    #[test]
    fn instance_builtin_page_runmodal_is_true() {
        assert!(
            instance_builtin_route_applicable(ObjectKind::Page, "runmodal"),
            "(Page, runmodal) must be in PAGE_INSTANCE catalog"
        );
    }

    #[test]
    fn instance_builtin_page_unknown_method_is_false() {
        assert!(
            !instance_builtin_route_applicable(ObjectKind::Page, "notamethod"),
            "(Page, notamethod) must NOT be in the catalog"
        );
    }

    /// Critical: `RunModal` on Codeunit is NOT an instance-builtin (kind mismatch).
    #[test]
    fn instance_builtin_codeunit_runmodal_is_false() {
        assert!(
            !instance_builtin_route_applicable(ObjectKind::Codeunit, "runmodal"),
            "(Codeunit, runmodal) must be false — Codeunit has no PAGE_INSTANCE catalog"
        );
    }
}

#[cfg(test)]
mod trigger_site_rule_tests {
    use crate::program::resolve::edge::{EdgeKind, RouteTarget};

    /// S3.4 + S9.0c, pinned at the resolver's USE (a full program build, not the
    /// rule function alone): a table with `OnInsert`/`OnModify`/`OnDelete` and two
    /// fields with `OnValidate`. Each case is one procedure's single record op and
    /// the triggers its edge may carry. Measured on BC 28 (Cronus28, 2026-10-07):
    /// a write without the RunTrigger argument runs no trigger, and
    /// `ModifyAll(.., true)` / `DeleteAll(true)` run it per row.
    ///
    /// Discrimination (2026-10-07): mapping a missing argument back to `None`
    /// fails `insert`, `modify`, `delete`, `deleteall` and `modifyall` (they
    /// fire again); dropping `modifyall`/`deleteall` from
    /// `resolve_implicit_trigger` fails `modifyall-true` and `deleteall-true`;
    /// restored, all pass.
    #[test]
    fn implicit_trigger_edges_carry_only_what_the_site_can_fire() {
        let root = std::env::temp_dir().join(format!("s34-trig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("app.json"),
            r#"{"id":"11111111-0000-0000-0000-0000000003b4","name":"H","publisher":"P","version":"1.0.0.0","dependencies":[]}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("src/T.Table.al"),
            "table 50100 T\n{\n    fields\n    {\n        field(1; A; Code[20]) { trigger OnValidate() begin end; }\n        field(2; B; Code[20]) { trigger OnValidate() begin end; }\n    }\n    trigger OnInsert()\n    begin\n    end;\n    trigger OnModify()\n    begin\n    end;\n    trigger OnDelete()\n    begin\n    end;\n}\n",
        )
        .unwrap();
        let cases: &[(&str, &str, &[&str])] = &[
            ("insert", "R.Insert()", &[]),
            ("insertfalse", "R.Insert(false)", &[]),
            ("inserttrue", "R.Insert(true)", &[":oninsert"]),
            ("modify", "R.Modify()", &[]),
            ("modifyfalse", "R.Modify(false)", &[]),
            ("modifytrue", "R.Modify(true)", &[":onmodify"]),
            ("modifyvar", "R.Modify(X)", &[":onmodify"]),
            ("delete", "R.Delete()", &[]),
            ("deletetrue", "R.Delete(true)", &[":ondelete"]),
            ("modifyall", "R.ModifyAll(A, '')", &[]),
            ("modifyalltrue", "R.ModifyAll(A, '', true)", &[":onmodify"]),
            ("deleteall", "R.DeleteAll()", &[]),
            ("deletealltrue", "R.DeleteAll(true)", &[":ondelete"]),
            ("val", "R.Validate(A)", &["a:onvalidate"]),
        ];
        let body: String = cases
            .iter()
            .map(|(name, stmt, _)| {
                format!("    procedure {name}(X: Boolean)\n    var\n        R: Record T;\n    begin\n        {stmt};\n    end;\n\n")
            })
            .collect();
        std::fs::write(
            root.join("src/C.Codeunit.al"),
            format!("codeunit 50101 C\n{{\n{body}}}\n"),
        )
        .unwrap();
        let inputs = crate::program::inputs::WorkspaceInputs::read(&root, &Default::default());
        let (_ctx, report, _) =
            crate::program::resolve::full::build_program_with_coverage(&inputs).unwrap();
        std::fs::remove_dir_all(&root).ok();
        let routes_of = |caller: &str| -> Vec<String> {
            report
                .edges
                .iter()
                .filter(|ce| {
                    ce.edge.kind == EdgeKind::ImplicitTrigger && ce.edge.from.name_lc == caller
                })
                .flat_map(|e| e.edge.routes.iter())
                .map(|r| match &r.target {
                    RouteTarget::Routine(id) => format!(
                        "{}:{}",
                        id.enclosing_member_lc.clone().unwrap_or_default(),
                        id.name_lc
                    ),
                    other => format!("{other:?}"),
                })
                .collect()
        };
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(name, _, want)| {
                let got = routes_of(name);
                (got != *want).then(|| format!("{name}: {got:?} (want {want:?})"))
            })
            .collect();
        assert!(wrong.is_empty(), "cases {wrong:?}");
    }

    /// F1 (spec `2026-11-06-db-event-subscribers.md`): a record op's
    /// `TableEvent` edge routes to its table's synthetic platform publishers
    /// of the events the op raises, whatever its RunTrigger and on a temporary
    /// record too; only events a loaded subscriber names have a publisher, and
    /// a table nothing subscribes to gets no edge. Each case hand-states its
    /// subscribers and its statement.
    ///
    /// DISCRIMINATION (2026-11-06): returning no route from
    /// `resolve_table_events` fails every non-empty case; clearing the routes
    /// when `rule.run_trigger == Some(false)` fails `modifyfalse`, `temp`,
    /// `insert` (no argument reads as `false`), `deletefalse` and `modifyall`.
    #[test]
    fn table_event_edges_reach_the_platform_publishers_whatever_the_run_trigger() {
        let root = std::env::temp_dir().join(format!("f1-table-event-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("app.json"),
            r#"{"id":"11111111-0000-0000-0000-0000000000f1","name":"F","publisher":"P","version":"1.0.0.0","dependencies":[]}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("src/T.Table.al"),
            "table 50100 T\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n    trigger OnModify()\n    begin\n    end;\n}\ntable 50102 Quiet\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n}\n",
        )
        .unwrap();
        let subscriber = |event: &str, element: &str| {
            format!(
                "    [EventSubscriber(ObjectType::Table, Database::T, '{event}', '{element}', false, false)]\n    local procedure S{event}()\n    begin\n    end;\n\n"
            )
        };
        let subs: String = [
            subscriber("OnBeforeModifyEvent", ""),
            subscriber("OnAfterModifyEvent", ""),
            subscriber("OnAfterInsertEvent", ""),
            subscriber("OnAfterDeleteEvent", ""),
            subscriber("OnAfterRenameEvent", ""),
            subscriber("OnAfterValidateEvent", "A"),
        ]
        .concat();
        std::fs::write(
            root.join("src/S.Codeunit.al"),
            format!("codeunit 50103 S\n{{\n{subs}}}\n"),
        )
        .unwrap();
        let cases: &[(&str, &str, &str, &[&str])] = &[
            (
                "modifyfalse",
                "R: Record T;",
                "R.Modify(false)",
                &["onaftermodifyevent", "onbeforemodifyevent"],
            ),
            (
                "modifytrue",
                "R: Record T;",
                "R.Modify(true)",
                &["onaftermodifyevent", "onbeforemodifyevent"],
            ),
            (
                "temp",
                "R: Record T temporary;",
                "R.Modify(false)",
                &["onaftermodifyevent", "onbeforemodifyevent"],
            ),
            (
                "insert",
                "R: Record T;",
                "R.Insert()",
                &["onafterinsertevent"],
            ),
            (
                "deletefalse",
                "R: Record T;",
                "R.Delete(false)",
                &["onafterdeleteevent"],
            ),
            (
                "rename",
                "R: Record T;",
                "R.Rename('X')",
                &["onafterrenameevent"],
            ),
            (
                "validate",
                "R: Record T;",
                "R.Validate(A, 'X')",
                &["onaftervalidateevent"],
            ),
            (
                "modifyall",
                "R: Record T;",
                "R.ModifyAll(A, '')",
                &["onaftermodifyevent", "onbeforemodifyevent"],
            ),
            ("quiet", "Q: Record Quiet;", "Q.Modify(true)", &[]),
            ("get", "R: Record T;", "R.Get('X')", &[]),
        ];
        let body: String = cases
            .iter()
            .map(|(name, var, stmt, _)| {
                format!("    procedure {name}()\n    var\n        {var}\n    begin\n        {stmt};\n    end;\n\n")
            })
            .collect();
        std::fs::write(
            root.join("src/C.Codeunit.al"),
            format!("codeunit 50101 C\n{{\n{body}}}\n"),
        )
        .unwrap();
        let inputs = crate::program::inputs::WorkspaceInputs::read(&root, &Default::default());
        let (_ctx, report, _) =
            crate::program::resolve::full::build_program_with_coverage(&inputs).unwrap();
        std::fs::remove_dir_all(&root).ok();
        let routes_of = |caller: &str| -> Vec<String> {
            let mut out: Vec<String> = report
                .edges
                .iter()
                .filter(|ce| ce.edge.kind == EdgeKind::TableEvent && ce.edge.from.name_lc == caller)
                .flat_map(|e| e.edge.routes.iter())
                .map(|r| match &r.target {
                    RouteTarget::Routine(id) => {
                        assert_eq!(id.object.kind, al_syntax::ir::ObjectKind::Table);
                        id.name_lc.to_string()
                    }
                    other => format!("{other:?}"),
                })
                .collect();
            out.sort();
            out
        };
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(name, _, _, want)| {
                let got = routes_of(name);
                (got != *want).then(|| format!("{name}: {got:?} (want {want:?})"))
            })
            .collect();
        assert!(wrong.is_empty(), "cases {wrong:?}");
    }
}
