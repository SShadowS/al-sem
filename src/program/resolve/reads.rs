//! The resolution reads facade (context-server design §6.6, plan
//! `2026-11-03-context-server-remaining.md` item S).
//!
//! Call-site resolution (`full::resolve_file_obligations` and everything it
//! reaches in `resolver`, `receiver`, `arg_dispatch`, `closed_enum`,
//! `interface_holder` and `applicability`) reads the whole-program state
//! through three traits only: [`GraphReads`] (the graph's nodes, topology and
//! whole-program flags), [`IndexReads`] (the [`ResolveIndex`] accessors) and
//! [`SurfaceReads`] (the [`DeclSurface`]). Those functions take
//! `&dyn GraphReads`, `&dyn IndexReads` and `&dyn SurfaceReads`, never the
//! concrete types, so they cannot name a graph field, an index map or a
//! surface map: every read is a trait method, and every trait method is a
//! semantic query (a key in, an answer out).
//!
//! The concrete [`ProgramGraph`], [`ResolveIndex`] and [`DeclSurface`]
//! implement the traits directly (no recording): workspace resolution, the
//! LSP and every test pass them as they are. A [`Recorder`] implements all
//! three over the same state and logs every query it answers ([`Query`]);
//! dependency-body resolution resolves each file through its own recorder,
//! so the log is the complete list of what that file's resolution read of
//! the whole-program state. A query's answer is a function of the query and
//! the state (`session::dep_record::eval`), so the S rule (`program::session`) can re-ask every
//! logged query against the next revision and keep a file whose answers all
//! stayed the same.
//!
//! **What makes the log complete.** (1) Type level: the resolution functions
//! hold only the trait objects; [`GraphReads::raw`] and [`IndexReads`]'s
//! internals need a [`Token`], which only this module can make. (2) The
//! tripwire (tests only): every raw read of the graph's node sets, the index
//! accessors, the surface and the topology calls [`probe`]. Inside a
//! recording scope ([`scope`]) a probe outside a recorder method counts as a
//! bypass; the tripwire test resolves dependency bodies under recorders and
//! asserts no bypass (and that the facade was read at all).
//!
//! **Reads through returned values.** A query that hands out a node
//! (`&ObjectNode`, `&RoutineNode`, `&RoutineMeta`, a run of routines) is
//! answered, for `session::dep_record::eval`, by the whole node's content, so any field the
//! resolution reads off the returned node afterwards is covered. A query that
//! returns ids is answered by the ids; a read through such an id is a second
//! query and is logged when it happens.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

use al_syntax::ir::ObjectKind;

use crate::program::graph::{InterfaceBinding, ProgramGraph};
use crate::program::node::{AppRef, ObjectNodeId, RoutineNodeId};
use crate::program::node_extract::{FieldNode, InterfaceRef, ObjectNode, ObjectRef, RoutineNode};
use crate::program::node_set::NodeSetIter;
use crate::program::resolve::decl_surface::{DeclSurface, RoutineMeta};
use crate::program::resolve::index::{Extends, Extensions, ObjectRefResolution, ResolveIndex};

/// Bumped whenever a trait method, a [`Query`] variant or `session::dep_record::eval`'s answer
/// changes meaning: a kept log of another version is never trusted.
/// 3 (ENG-142): `implementers_of` also lists the implementers of derived interfaces.
/// 4 (ENG-152): interfaces by identity: `bind_interface`, `implementers_of(id)`,
/// `implementers_for`, `interface_is_or_derives`; `unmapped_enum_implementers` by binding.
/// 5 (ENG-651): `sets_own_symbols` ([`Query::OwnSymbols`]).
/// 6 (ENG-691): `subscribed_platform_publishers` ([`Query::SubscribedPlatformPublishers`]).
/// 7 (ENG-828): `object_ref_candidates` ([`Query::ObjectRefCandidates`]).
/// 8 (ENG-1186): one [`Query::ExtensionsOf`], which says of each extension whether every build has it.
/// 9 (ENG-1201): `object_extends` also answers "not known".
/// 10 (ENG-1302): a reference also asks with its written namespace.
pub const FACADE_VERSION: u32 = 10;

/// A run of routines as resolution reads it: one candidate per routine. The
/// declarations of a split subscriber (`program::split_decls`) are one routine
/// to a name lookup, so only the first of them shows; the resolver routes a
/// call that lands on it to every declaration
/// (`split_decls::expand_call_routes`). Nothing is copied unless the run holds
/// a hidden declaration.
#[derive(Clone)]
pub enum RoutineRun<'g> {
    Whole(NodeSetIter<'g, RoutineNode>),
    Filtered(std::vec::IntoIter<&'g RoutineNode>),
}

impl<'g> RoutineRun<'g> {
    fn of(run: NodeSetIter<'g, RoutineNode>, graph: &ProgramGraph) -> Self {
        let d = &graph.workspace_rows.declarations;
        if d.is_empty() || !run.clone().any(|r| d.is_hidden(&r.id)) {
            return RoutineRun::Whole(run);
        }
        let kept: Vec<&'g RoutineNode> = run.filter(|r| !d.is_hidden(&r.id)).collect();
        RoutineRun::Filtered(kept.into_iter())
    }
}

impl<'g> Iterator for RoutineRun<'g> {
    type Item = &'g RoutineNode;
    fn next(&mut self) -> Option<&'g RoutineNode> {
        match self {
            RoutineRun::Whole(i) => i.next(),
            RoutineRun::Filtered(i) => i.next(),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            RoutineRun::Whole(i) => i.size_hint(),
            RoutineRun::Filtered(i) => i.size_hint(),
        }
    }
}

impl ExactSizeIterator for RoutineRun<'_> {}

/// The capability to read the raw state behind a trait object. Only this
/// module can make one, so resolution code cannot reach the concrete graph
/// through [`GraphReads::raw`].
pub struct Token(());

/// The routine ids of a run of routines (what
/// [`IndexReads::routines_in_object`] yields).
pub type RidIter<'g> = std::iter::Map<RoutineRun<'g>, fn(&'g RoutineNode) -> &'g RoutineNodeId>;

fn rid_of(r: &RoutineNode) -> &RoutineNodeId {
    &r.id
}

/// The graph reads of call-site resolution. See the module doc.
pub trait GraphReads {
    /// The object with this id ([`ProgramGraph::object`]; the binary search's answer).
    fn object(&self, id: &ObjectNodeId) -> Option<&ObjectNode>;
    /// The FIRST object with this id in the merged order (what a scan from
    /// the front finds).
    fn object_first(&self, id: &ObjectNodeId) -> Option<&ObjectNode>;
    /// A routine with this id (`NodeSet::find`, ENG-84: the element a binary search over
    /// the merged order lands on, the same one the old flat `Vec`'s search found).
    fn routine(&self, rid: &RoutineNodeId) -> Option<&RoutineNode>;
    /// Every routine with exactly this id, in merged order.
    fn routines_with_id(&self, rid: &RoutineNodeId) -> NodeSetIter<'_, RoutineNode>;
    /// Every routine of `object`, in merged order, one per routine
    /// ([`RoutineRun`]).
    fn routines_of(&self, object: &ObjectNodeId) -> RoutineRun<'_>;
    /// Every routine of `object` named `name_lc`, in merged order, one per
    /// routine ([`RoutineRun`]).
    fn routines_named(&self, object: &ObjectNodeId, name_lc: &str) -> RoutineRun<'_>;
    /// Every declaration node of the split subscriber that `rid` is one
    /// declaration of (`program::split_decls`), `rid` included; empty for any
    /// other routine.
    fn declarations_of(&self, rid: &RoutineNodeId) -> &[RoutineNodeId];
    /// [`ProgramGraph::resolve_object`].
    fn resolve_object(&self, from: AppRef, kind: ObjectKind, name: &str) -> Option<&ObjectNode>;
    /// [`ProgramGraph::bind_interface`].
    fn bind_interface(&self, from: AppRef, r: &InterfaceRef) -> InterfaceBinding;
    /// [`ProgramGraph::resolve_object_by_number`].
    fn resolve_object_by_number(
        &self,
        from: AppRef,
        kind: ObjectKind,
        number: i64,
    ) -> Option<&ObjectNode>;
    /// `app`'s dependency closure, itself included.
    fn closure(&self, app: AppRef) -> BTreeSet<AppRef>;
    /// [`crate::program::topology::DependencyGraph::closure_complete`].
    fn closure_complete(&self, app: AppRef) -> bool;
    /// [`crate::program::topology::DependencyGraph::app_too_old`].
    fn app_too_old(&self, app: AppRef) -> bool;
    /// Whether `from` declares `on` a dependency itself (its app.json, not transitively;
    /// [`crate::program::topology::DependencyGraph::direct_of`]).
    fn depends_directly(&self, from: AppRef, on: AppRef) -> bool;
    /// Whether `exposing` names `caller` an `internalsVisibleTo` friend.
    fn is_friend(&self, exposing: AppRef, caller: AppRef) -> bool;
    /// [`ProgramGraph::workspace_friendless`].
    fn workspace_friendless(&self) -> bool;
    /// Whether `app` is in [`ProgramGraph::no_implicit_with_apps`].
    fn no_implicit_with(&self, app: AppRef) -> bool;
    /// Whether `id` is in [`ProgramGraph::closed_internal_interfaces`].
    fn is_closed_internal_interface(&self, id: &ObjectNodeId) -> bool;
    /// `id`'s entry in [`ProgramGraph::lookup_pages`].
    fn lookup_pages(&self, id: &ObjectNodeId) -> Option<&[String]>;
    /// Whether `id` is in [`ProgramGraph::own_symbol_objects`].
    fn sets_own_symbols(&self, id: &ObjectNodeId) -> bool;
    /// ENG-691: the publishers in [`ProgramGraph::platform_event_subscribed`] of event
    /// `event_lc` (folded) on codeunit number `codeunit`, sorted. Whatever app asks: the
    /// platform raises the event for every subscriber, whether or not the raising app's closure
    /// sees the platform codeunit (review r1).
    fn subscribed_platform_publishers(&self, codeunit: i64, event_lc: &str) -> Vec<RoutineNodeId>;
    /// The raw graph: only for this module's implementations.
    #[doc(hidden)]
    fn raw(&self, token: Token) -> &ProgramGraph;
}

/// ENG-1302: whether a namespace and name that code of `from` writes surely mean `o`, a loaded object
/// that has them, as far as an app that isn't loaded goes. Where one is missing, only an object of
/// `from` itself does, and only one that every build has under this name and that isn't `Moved`: beside it
/// the compiler refuses a second one of the name in an app it may name (AL0197). It passes over a
/// dependency's `Internal` one, and in a build without ours the name is the other app's. Where none is
/// missing, the loaded objects of the name decide.
pub fn surely_names(from: AppRef, o: &ObjectNode, graph: &dyn GraphReads) -> bool {
    (o.id.app == from && every_build_has_it(o)) || graph.closure_complete(from)
}

/// Whether `o` stands in every build under this name and isn't `Moved` or `Removed`.
pub fn every_build_has_it(o: &ObjectNode) -> bool {
    let more = o.namespaces.as_deref();
    // Copies in `#if` arms that differ in `ObsoleteState` are one node (`seen_in_some_builds`).
    o.presence.is_empty()
        && !o.obsolete_gone
        && more.is_none_or(|n| n.other_names.is_empty() && !n.seen_in_some_builds)
}

/// The [`ResolveIndex`] reads of call-site resolution: its accessors, one for
/// one, each over `graph`. See the module doc.
#[allow(clippy::too_many_arguments)]
pub trait IndexReads {
    fn routines_in_object<'g>(
        &self,
        graph: &'g dyn GraphReads,
        obj: &ObjectNodeId,
        name_lc: &str,
    ) -> RidIter<'g>;
    fn object_by_number(
        &self,
        graph: &dyn GraphReads,
        from: AppRef,
        kind: ObjectKind,
        declared_id: i64,
    ) -> Option<ObjectNodeId>;
    fn resolve_object_ref(
        &self,
        graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution;
    fn object_ref_candidates(
        &self,
        graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> Vec<ObjectNodeId>;
    fn resolve_object_ref_strict(
        &self,
        graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution;
    fn name_is_unique(&self, kind: ObjectKind, name_lc: &str) -> bool;
    fn unique_object(&self, kind: ObjectKind, name_lc: &str) -> Option<&ObjectNodeId>;
    fn extensions_of(&self, extension: ObjectKind, base_name_lc: &str) -> Extensions<'_>;
    fn implementers_of(&self, iface: &ObjectNodeId) -> &[ObjectNodeId];
    fn implementers_for(&self, binding: &InterfaceBinding, r: &InterfaceRef) -> Vec<ObjectNodeId>;
    fn interface_is_or_derives(&self, derived: &ObjectNodeId, base: &ObjectNodeId) -> bool;
    fn unmapped_enum_implementers(
        &self,
        graph: &dyn GraphReads,
        binding: &InterfaceBinding,
        r: &InterfaceRef,
    ) -> Vec<ObjectNodeId>;
    fn field_in_table(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<FieldNode>;
    fn field_with_owner_in_table(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<(FieldNode, ObjectNodeId)>;
    /// [`Self::field_with_owner_in_table`] by the field's number.
    fn field_numbered_in_table(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        number: i64,
    ) -> Option<(FieldNode, ObjectNodeId)>;
    fn table_scope_has_routine(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        name_lc: &str,
    ) -> bool;
    fn table_scope_may_have_field(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool;
    fn table_scope_field_in_every_build(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool;
    fn untargeted_table_extensions_in(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId>;
    fn guid_targeted_table_extensions_in(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId>;
    /// [`ResolveIndex::unplaced_page_report_extensions_in`] (ENG-595).
    fn unplaced_page_report_extensions_in(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId>;
    fn object_extends(
        &self,
        graph: &dyn GraphReads,
        from: &ObjectNodeId,
        target: &ObjectNodeId,
    ) -> Extends;
}

/// The [`DeclSurface`] reads of call-site resolution.
pub trait SurfaceReads {
    fn get(&self, id: &RoutineNodeId) -> Option<&RoutineMeta>;
    fn get_with_path(&self, id: &RoutineNodeId) -> Option<(&RoutineMeta, &str)> {
        self.get(id).map(|m| (m, m.virtual_path.as_str()))
    }
}

// ---------------------------------------------------------------------------
// The plain implementations (no recording)
// ---------------------------------------------------------------------------

impl GraphReads for ProgramGraph {
    fn object(&self, id: &ObjectNodeId) -> Option<&ObjectNode> {
        ProgramGraph::object(self, id)
    }
    fn object_first(&self, id: &ObjectNodeId) -> Option<&ObjectNode> {
        self.objects.run_by(|o| o.id.cmp(id)).next()
    }
    fn routine(&self, rid: &RoutineNodeId) -> Option<&RoutineNode> {
        self.routines.find(rid).map(|i| &self.routines[i])
    }
    fn routines_with_id(&self, rid: &RoutineNodeId) -> NodeSetIter<'_, RoutineNode> {
        self.routines.run_by(|r| r.id.cmp(rid))
    }
    fn routines_of(&self, object: &ObjectNodeId) -> RoutineRun<'_> {
        RoutineRun::of(self.routines.run_by(|r| r.id.object.cmp(object)), self)
    }
    fn routines_named(&self, object: &ObjectNodeId, name_lc: &str) -> RoutineRun<'_> {
        RoutineRun::of(
            self.routines.run_by(|r| {
                r.id.object
                    .cmp(object)
                    .then_with(|| r.id.name_lc.as_str().cmp(name_lc))
            }),
            self,
        )
    }
    fn declarations_of(&self, rid: &RoutineNodeId) -> &[RoutineNodeId] {
        self.workspace_rows.declarations.siblings(rid)
    }
    fn resolve_object(&self, from: AppRef, kind: ObjectKind, name: &str) -> Option<&ObjectNode> {
        ProgramGraph::resolve_object(self, from, kind, name)
    }
    fn bind_interface(&self, from: AppRef, r: &InterfaceRef) -> InterfaceBinding {
        ProgramGraph::bind_interface(self, from, r)
    }
    fn resolve_object_by_number(
        &self,
        from: AppRef,
        kind: ObjectKind,
        number: i64,
    ) -> Option<&ObjectNode> {
        ProgramGraph::resolve_object_by_number(self, from, kind, number)
    }
    fn closure(&self, app: AppRef) -> BTreeSet<AppRef> {
        self.topology.closure(app)
    }
    fn closure_complete(&self, app: AppRef) -> bool {
        self.topology.closure_complete(app)
    }
    fn app_too_old(&self, app: AppRef) -> bool {
        self.topology.app_too_old(app)
    }
    fn depends_directly(&self, from: AppRef, on: AppRef) -> bool {
        self.topology.direct_of(from).contains(&on)
    }
    fn is_friend(&self, exposing: AppRef, caller: AppRef) -> bool {
        self.friends
            .get(&exposing)
            .is_some_and(|f| f.contains(&caller))
    }
    fn workspace_friendless(&self) -> bool {
        self.workspace_friendless
    }
    fn no_implicit_with(&self, app: AppRef) -> bool {
        self.no_implicit_with_apps.contains(&app)
    }
    fn is_closed_internal_interface(&self, id: &ObjectNodeId) -> bool {
        self.closed_internal_interfaces.contains(id)
    }
    fn lookup_pages(&self, id: &ObjectNodeId) -> Option<&[String]> {
        self.lookup_pages.get(id).map(Vec::as_slice)
    }
    fn sets_own_symbols(&self, id: &ObjectNodeId) -> bool {
        self.own_symbol_objects.contains(id)
    }
    fn subscribed_platform_publishers(&self, codeunit: i64, event_lc: &str) -> Vec<RoutineNodeId> {
        let mut out: Vec<RoutineNodeId> = self
            .platform_event_subscribed
            .iter()
            .filter(|r| {
                r.object.kind == ObjectKind::Codeunit
                    && r.object.key == crate::program::node::ObjKey::Id(codeunit)
                    && r.name_lc.as_str() == event_lc
            })
            .cloned()
            .collect();
        out.sort();
        out
    }
    fn raw(&self, _: Token) -> &ProgramGraph {
        self
    }
}

impl IndexReads for ResolveIndex {
    fn routines_in_object<'g>(
        &self,
        graph: &'g dyn GraphReads,
        obj: &ObjectNodeId,
        name_lc: &str,
    ) -> RidIter<'g> {
        graph
            .routines_named(obj, name_lc)
            .map(rid_of as fn(&'g RoutineNode) -> &'g RoutineNodeId)
    }
    fn object_by_number(
        &self,
        graph: &dyn GraphReads,
        from: AppRef,
        kind: ObjectKind,
        declared_id: i64,
    ) -> Option<ObjectNodeId> {
        ResolveIndex::object_by_number(self, graph.raw(Token(())), from, kind, declared_id)
    }
    fn resolve_object_ref(
        &self,
        graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution {
        ResolveIndex::resolve_object_ref(self, graph.raw(Token(())), from, kind, r)
    }
    fn object_ref_candidates(
        &self,
        graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> Vec<ObjectNodeId> {
        ResolveIndex::object_ref_candidates(self, graph.raw(Token(())), from, kind, r)
    }
    fn resolve_object_ref_strict(
        &self,
        graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution {
        ResolveIndex::resolve_object_ref_strict(self, graph.raw(Token(())), from, kind, r)
    }
    fn name_is_unique(&self, kind: ObjectKind, name_lc: &str) -> bool {
        ResolveIndex::name_is_unique(self, kind, name_lc)
    }
    fn unique_object(&self, kind: ObjectKind, name_lc: &str) -> Option<&ObjectNodeId> {
        ResolveIndex::unique_object(self, kind, name_lc)
    }
    fn extensions_of(&self, extension: ObjectKind, base_name_lc: &str) -> Extensions<'_> {
        ResolveIndex::extensions_of(self, extension, base_name_lc)
    }
    fn implementers_of(&self, iface: &ObjectNodeId) -> &[ObjectNodeId] {
        ResolveIndex::implementers_of(self, iface)
    }
    fn implementers_for(&self, binding: &InterfaceBinding, r: &InterfaceRef) -> Vec<ObjectNodeId> {
        ResolveIndex::implementers_for(self, binding, r)
    }
    fn interface_is_or_derives(&self, derived: &ObjectNodeId, base: &ObjectNodeId) -> bool {
        ResolveIndex::interface_is_or_derives(self, derived, base)
    }
    fn unmapped_enum_implementers(
        &self,
        graph: &dyn GraphReads,
        binding: &InterfaceBinding,
        r: &InterfaceRef,
    ) -> Vec<ObjectNodeId> {
        ResolveIndex::unmapped_enum_implementers(self, graph.raw(Token(())), binding, r)
    }
    fn field_in_table(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<FieldNode> {
        ResolveIndex::field_in_table(self, graph.raw(Token(())), from_object, base, field_lc)
    }
    fn field_with_owner_in_table(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        ResolveIndex::field_with_owner_in_table(
            self,
            graph.raw(Token(())),
            from_object,
            base,
            field_lc,
        )
    }
    fn field_numbered_in_table(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        number: i64,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        ResolveIndex::field_numbered_in_table_from(
            self,
            graph.raw(Token(())),
            from_object.id.app,
            base,
            number,
        )
    }
    fn table_scope_has_routine(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        name_lc: &str,
    ) -> bool {
        ResolveIndex::table_scope_has_routine(
            self,
            graph.raw(Token(())),
            from_object,
            base,
            name_lc,
        )
    }
    fn table_scope_may_have_field(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        ResolveIndex::table_scope_may_have_field(
            self,
            graph.raw(Token(())),
            from_object,
            base,
            field_lc,
        )
    }
    fn table_scope_field_in_every_build(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        ResolveIndex::table_scope_field_in_every_build(
            self,
            graph.raw(Token(())),
            from_object,
            base,
            field_lc,
        )
    }
    fn untargeted_table_extensions_in(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId> {
        ResolveIndex::untargeted_table_extensions_in(self, graph.raw(Token(())), from_object)
            .collect()
    }
    fn guid_targeted_table_extensions_in(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId> {
        ResolveIndex::guid_targeted_table_extensions_in(self, graph.raw(Token(())), from_object)
            .collect()
    }
    fn unplaced_page_report_extensions_in(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId> {
        ResolveIndex::unplaced_page_report_extensions_in(self, graph.raw(Token(())), from_object)
            .collect()
    }
    fn object_extends(
        &self,
        graph: &dyn GraphReads,
        from: &ObjectNodeId,
        target: &ObjectNodeId,
    ) -> Extends {
        ResolveIndex::object_extends(self, graph.raw(Token(())), from, target)
    }
}

impl SurfaceReads for DeclSurface {
    fn get(&self, id: &RoutineNodeId) -> Option<&RoutineMeta> {
        DeclSurface::get(self, id)
    }
}

// ---------------------------------------------------------------------------
// Queries and the recorder
// ---------------------------------------------------------------------------

/// An [`ObjectRef`] as a query key (both spellings kept, so `session::dep_record::eval` asks
/// with exactly the reference the resolution asked with).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RefKey {
    Name {
        raw: String,
        normalized_lc: String,
        namespace: Option<String>,
    },
    Id(i64),
}

impl RefKey {
    fn of(r: &ObjectRef) -> Self {
        match r {
            ObjectRef::Name {
                raw,
                normalized_lc,
                namespace,
            } => RefKey::Name {
                raw: raw.clone(),
                normalized_lc: normalized_lc.clone(),
                namespace: namespace.clone(),
            },
            ObjectRef::Id(n) => RefKey::Id(*n),
        }
    }

    /// The reference this key was made from.
    #[must_use]
    pub fn to_ref(&self) -> ObjectRef {
        match self {
            RefKey::Name {
                raw,
                normalized_lc,
                namespace,
            } => ObjectRef::Name {
                raw: raw.clone(),
                normalized_lc: normalized_lc.clone(),
                namespace: namespace.clone(),
            },
            RefKey::Id(n) => ObjectRef::Id(*n),
        }
    }
}

/// One read of the whole-program state, as its key: every trait method of
/// the facade, one variant each. The index accessors that take a
/// `from_object` read only its app (`from_object.id.app`), so that is the
/// key. `session::dep_record::eval` answers a query against a state.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Query {
    Object(ObjectNodeId),
    ObjectFirst(ObjectNodeId),
    Routine(RoutineNodeId),
    RoutinesWithId(RoutineNodeId),
    RoutinesOf(ObjectNodeId),
    RoutinesNamed(ObjectNodeId, String),
    DeclarationsOf(RoutineNodeId),
    ResolveObject(AppRef, ObjectKind, String),
    ResolveObjectByNumber(AppRef, ObjectKind, i64),
    Closure(AppRef),
    ClosureComplete(AppRef),
    AppTooOld(AppRef),
    DependsDirectly(AppRef, AppRef),
    IsFriend(AppRef, AppRef),
    WorkspaceFriendless,
    NoImplicitWith(AppRef),
    ClosedInternalInterface(ObjectNodeId),
    LookupPages(ObjectNodeId),
    OwnSymbols(ObjectNodeId),
    SubscribedPlatformPublishers(i64, String),
    ObjectByNumber(AppRef, ObjectKind, i64),
    ResolveObjectRef(ObjectNodeId, ObjectKind, RefKey),
    ResolveObjectRefStrict(ObjectNodeId, ObjectKind, RefKey),
    // ENG-828: an ambiguous part's candidate pages.
    ObjectRefCandidates(ObjectNodeId, ObjectKind, RefKey),
    NameIsUnique(ObjectKind, String),
    UniqueObject(ObjectKind, String),
    ExtensionsOf(ObjectKind, String),
    // ENG-152: interfaces by identity.
    BindInterface(AppRef, InterfaceRef),
    ImplementersOf(ObjectNodeId),
    ImplementersFor(InterfaceBinding, InterfaceRef),
    InterfaceIsOrDerives(ObjectNodeId, ObjectNodeId),
    UnmappedEnumImplementers(InterfaceBinding, InterfaceRef),
    FieldWithOwnerInTable(AppRef, ObjectNodeId, String),
    FieldNumberedInTable(AppRef, ObjectNodeId, i64),
    TableScopeHasRoutine(AppRef, ObjectNodeId, String),
    TableScopeMayHaveField(AppRef, ObjectNodeId, String),
    TableScopeFieldInEveryBuild(AppRef, ObjectNodeId, String),
    UntargetedTableExtensionsIn(AppRef),
    GuidTargetedTableExtensionsIn(AppRef),
    UnplacedPageReportExtensionsIn(AppRef),
    ObjectExtends(ObjectNodeId, ObjectNodeId),
    SurfaceGet(RoutineNodeId),
}

/// A recording view of one revision's state: answers every facade read
/// exactly as the plain implementations do, and logs it. One per resolved
/// file (it is not `Sync`; each file is resolved on one thread).
pub struct Recorder<'a> {
    graph: &'a ProgramGraph,
    index: &'a ResolveIndex,
    surface: &'a DeclSurface,
    // FxHash (TLS-66): logging these queries was the largest single hashing cost
    // of the CDO model build.
    log: RefCell<crate::fxhash::FxHashSet<Query>>,
}

impl<'a> Recorder<'a> {
    #[must_use]
    pub fn new(graph: &'a ProgramGraph, index: &'a ResolveIndex, surface: &'a DeclSurface) -> Self {
        Recorder {
            graph,
            index,
            surface,
            log: RefCell::default(),
        }
    }

    /// The queries logged so far.
    #[must_use]
    pub fn into_log(self) -> crate::fxhash::FxHashSet<Query> {
        self.log.into_inner()
    }

    fn note(&self, q: Query) -> FacadeGuard {
        self.log.borrow_mut().insert(q);
        FacadeGuard::enter()
    }
}

impl GraphReads for Recorder<'_> {
    fn object(&self, id: &ObjectNodeId) -> Option<&ObjectNode> {
        let _g = self.note(Query::Object(id.clone()));
        GraphReads::object(self.graph, id)
    }
    fn object_first(&self, id: &ObjectNodeId) -> Option<&ObjectNode> {
        let _g = self.note(Query::ObjectFirst(id.clone()));
        GraphReads::object_first(self.graph, id)
    }
    fn routine(&self, rid: &RoutineNodeId) -> Option<&RoutineNode> {
        let _g = self.note(Query::Routine(rid.clone()));
        GraphReads::routine(self.graph, rid)
    }
    fn routines_with_id(&self, rid: &RoutineNodeId) -> NodeSetIter<'_, RoutineNode> {
        let _g = self.note(Query::RoutinesWithId(rid.clone()));
        GraphReads::routines_with_id(self.graph, rid)
    }
    fn routines_of(&self, object: &ObjectNodeId) -> RoutineRun<'_> {
        let _g = self.note(Query::RoutinesOf(object.clone()));
        GraphReads::routines_of(self.graph, object)
    }
    fn routines_named(&self, object: &ObjectNodeId, name_lc: &str) -> RoutineRun<'_> {
        let _g = self.note(Query::RoutinesNamed(object.clone(), name_lc.to_string()));
        GraphReads::routines_named(self.graph, object, name_lc)
    }
    fn declarations_of(&self, rid: &RoutineNodeId) -> &[RoutineNodeId] {
        let out = GraphReads::declarations_of(self.graph, rid);
        // Logged only when `rid` IS split. A routine that later splits has
        // lost its id, which the run or lookup that found it reports.
        if !out.is_empty() {
            let _g = self.note(Query::DeclarationsOf(rid.clone()));
        }
        out
    }
    fn resolve_object(&self, from: AppRef, kind: ObjectKind, name: &str) -> Option<&ObjectNode> {
        let _g = self.note(Query::ResolveObject(from, kind, name.to_string()));
        GraphReads::resolve_object(self.graph, from, kind, name)
    }
    fn bind_interface(&self, from: AppRef, r: &InterfaceRef) -> InterfaceBinding {
        let _g = self.note(Query::BindInterface(from, r.clone()));
        GraphReads::bind_interface(self.graph, from, r)
    }
    fn resolve_object_by_number(
        &self,
        from: AppRef,
        kind: ObjectKind,
        number: i64,
    ) -> Option<&ObjectNode> {
        let _g = self.note(Query::ResolveObjectByNumber(from, kind, number));
        GraphReads::resolve_object_by_number(self.graph, from, kind, number)
    }
    fn closure(&self, app: AppRef) -> BTreeSet<AppRef> {
        let _g = self.note(Query::Closure(app));
        GraphReads::closure(self.graph, app)
    }
    fn closure_complete(&self, app: AppRef) -> bool {
        let _g = self.note(Query::ClosureComplete(app));
        GraphReads::closure_complete(self.graph, app)
    }
    fn app_too_old(&self, app: AppRef) -> bool {
        let _g = self.note(Query::AppTooOld(app));
        GraphReads::app_too_old(self.graph, app)
    }
    fn depends_directly(&self, from: AppRef, on: AppRef) -> bool {
        let _g = self.note(Query::DependsDirectly(from, on));
        GraphReads::depends_directly(self.graph, from, on)
    }
    fn is_friend(&self, exposing: AppRef, caller: AppRef) -> bool {
        let _g = self.note(Query::IsFriend(exposing, caller));
        GraphReads::is_friend(self.graph, exposing, caller)
    }
    fn workspace_friendless(&self) -> bool {
        let _g = self.note(Query::WorkspaceFriendless);
        GraphReads::workspace_friendless(self.graph)
    }
    fn no_implicit_with(&self, app: AppRef) -> bool {
        let _g = self.note(Query::NoImplicitWith(app));
        GraphReads::no_implicit_with(self.graph, app)
    }
    fn is_closed_internal_interface(&self, id: &ObjectNodeId) -> bool {
        let _g = self.note(Query::ClosedInternalInterface(id.clone()));
        GraphReads::is_closed_internal_interface(self.graph, id)
    }
    fn lookup_pages(&self, id: &ObjectNodeId) -> Option<&[String]> {
        let _g = self.note(Query::LookupPages(id.clone()));
        GraphReads::lookup_pages(self.graph, id)
    }
    fn sets_own_symbols(&self, id: &ObjectNodeId) -> bool {
        let _g = self.note(Query::OwnSymbols(id.clone()));
        GraphReads::sets_own_symbols(self.graph, id)
    }
    fn subscribed_platform_publishers(&self, codeunit: i64, event_lc: &str) -> Vec<RoutineNodeId> {
        let _g = self.note(Query::SubscribedPlatformPublishers(
            codeunit,
            event_lc.to_string(),
        ));
        GraphReads::subscribed_platform_publishers(self.graph, codeunit, event_lc)
    }
    fn raw(&self, _: Token) -> &ProgramGraph {
        self.graph
    }
}

impl IndexReads for Recorder<'_> {
    fn routines_in_object<'g>(
        &self,
        graph: &'g dyn GraphReads,
        obj: &ObjectNodeId,
        name_lc: &str,
    ) -> RidIter<'g> {
        // Through `graph`, which logs the run it hands out.
        IndexReads::routines_in_object(self.index, graph, obj, name_lc)
    }
    fn object_by_number(
        &self,
        _graph: &dyn GraphReads,
        from: AppRef,
        kind: ObjectKind,
        declared_id: i64,
    ) -> Option<ObjectNodeId> {
        let _g = self.note(Query::ObjectByNumber(from, kind, declared_id));
        IndexReads::object_by_number(self.index, self.graph, from, kind, declared_id)
    }
    fn resolve_object_ref(
        &self,
        _graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution {
        let _g = self.note(Query::ResolveObjectRef(from.clone(), kind, RefKey::of(r)));
        IndexReads::resolve_object_ref(self.index, self.graph, from, kind, r)
    }
    fn object_ref_candidates(
        &self,
        _graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> Vec<ObjectNodeId> {
        let _g = self.note(Query::ObjectRefCandidates(
            from.clone(),
            kind,
            RefKey::of(r),
        ));
        IndexReads::object_ref_candidates(self.index, self.graph, from, kind, r)
    }
    fn resolve_object_ref_strict(
        &self,
        _graph: &dyn GraphReads,
        from: ObjectNodeId,
        kind: ObjectKind,
        r: &ObjectRef,
    ) -> ObjectRefResolution {
        let _g = self.note(Query::ResolveObjectRefStrict(
            from.clone(),
            kind,
            RefKey::of(r),
        ));
        IndexReads::resolve_object_ref_strict(self.index, self.graph, from, kind, r)
    }
    fn name_is_unique(&self, kind: ObjectKind, name_lc: &str) -> bool {
        let _g = self.note(Query::NameIsUnique(kind, name_lc.to_string()));
        IndexReads::name_is_unique(self.index, kind, name_lc)
    }
    fn unique_object(&self, kind: ObjectKind, name_lc: &str) -> Option<&ObjectNodeId> {
        let _g = self.note(Query::UniqueObject(kind, name_lc.to_string()));
        IndexReads::unique_object(self.index, kind, name_lc)
    }
    fn extensions_of(&self, extension: ObjectKind, base_name_lc: &str) -> Extensions<'_> {
        let _g = self.note(Query::ExtensionsOf(extension, base_name_lc.to_string()));
        IndexReads::extensions_of(self.index, extension, base_name_lc)
    }
    fn implementers_of(&self, iface: &ObjectNodeId) -> &[ObjectNodeId] {
        let _g = self.note(Query::ImplementersOf(iface.clone()));
        IndexReads::implementers_of(self.index, iface)
    }
    fn implementers_for(&self, binding: &InterfaceBinding, r: &InterfaceRef) -> Vec<ObjectNodeId> {
        let _g = self.note(Query::ImplementersFor(binding.clone(), r.clone()));
        IndexReads::implementers_for(self.index, binding, r)
    }
    fn interface_is_or_derives(&self, derived: &ObjectNodeId, base: &ObjectNodeId) -> bool {
        let _g = self.note(Query::InterfaceIsOrDerives(derived.clone(), base.clone()));
        IndexReads::interface_is_or_derives(self.index, derived, base)
    }
    fn unmapped_enum_implementers(
        &self,
        _graph: &dyn GraphReads,
        binding: &InterfaceBinding,
        r: &InterfaceRef,
    ) -> Vec<ObjectNodeId> {
        let _g = self.note(Query::UnmappedEnumImplementers(binding.clone(), r.clone()));
        IndexReads::unmapped_enum_implementers(self.index, self.graph, binding, r)
    }
    fn field_in_table(
        &self,
        graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<FieldNode> {
        IndexReads::field_with_owner_in_table(self, graph, from_object, base, field_lc)
            .map(|(field, _)| field)
    }
    fn field_with_owner_in_table(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        let _g = self.note(Query::FieldWithOwnerInTable(
            from_object.id.app,
            base.clone(),
            field_lc.to_string(),
        ));
        IndexReads::field_with_owner_in_table(self.index, self.graph, from_object, base, field_lc)
    }
    fn field_numbered_in_table(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        number: i64,
    ) -> Option<(FieldNode, ObjectNodeId)> {
        let _g = self.note(Query::FieldNumberedInTable(
            from_object.id.app,
            base.clone(),
            number,
        ));
        IndexReads::field_numbered_in_table(self.index, self.graph, from_object, base, number)
    }
    fn table_scope_has_routine(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        name_lc: &str,
    ) -> bool {
        let _g = self.note(Query::TableScopeHasRoutine(
            from_object.id.app,
            base.clone(),
            name_lc.to_string(),
        ));
        IndexReads::table_scope_has_routine(self.index, self.graph, from_object, base, name_lc)
    }
    fn table_scope_may_have_field(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        let _g = self.note(Query::TableScopeMayHaveField(
            from_object.id.app,
            base.clone(),
            field_lc.to_string(),
        ));
        IndexReads::table_scope_may_have_field(self.index, self.graph, from_object, base, field_lc)
    }
    fn table_scope_field_in_every_build(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
        base: &ObjectNodeId,
        field_lc: &str,
    ) -> bool {
        let _g = self.note(Query::TableScopeFieldInEveryBuild(
            from_object.id.app,
            base.clone(),
            field_lc.to_string(),
        ));
        IndexReads::table_scope_field_in_every_build(
            self.index,
            self.graph,
            from_object,
            base,
            field_lc,
        )
    }
    fn untargeted_table_extensions_in(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId> {
        let _g = self.note(Query::UntargetedTableExtensionsIn(from_object.id.app));
        IndexReads::untargeted_table_extensions_in(self.index, self.graph, from_object)
    }
    fn guid_targeted_table_extensions_in(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId> {
        let _g = self.note(Query::GuidTargetedTableExtensionsIn(from_object.id.app));
        IndexReads::guid_targeted_table_extensions_in(self.index, self.graph, from_object)
    }
    fn unplaced_page_report_extensions_in(
        &self,
        _graph: &dyn GraphReads,
        from_object: &ObjectNode,
    ) -> Vec<&ObjectNodeId> {
        let _g = self.note(Query::UnplacedPageReportExtensionsIn(from_object.id.app));
        IndexReads::unplaced_page_report_extensions_in(self.index, self.graph, from_object)
    }
    fn object_extends(
        &self,
        _graph: &dyn GraphReads,
        from: &ObjectNodeId,
        target: &ObjectNodeId,
    ) -> Extends {
        let _g = self.note(Query::ObjectExtends(from.clone(), target.clone()));
        IndexReads::object_extends(self.index, self.graph, from, target)
    }
}

impl SurfaceReads for Recorder<'_> {
    fn get(&self, id: &RoutineNodeId) -> Option<&RoutineMeta> {
        let _g = self.note(Query::SurfaceGet(id.clone()));
        SurfaceReads::get(self.surface, id)
    }
}

// ---------------------------------------------------------------------------
// The tripwire's counting hook (tests only; free otherwise)
// ---------------------------------------------------------------------------

thread_local! {
    /// Nesting depth of recording scopes on this thread.
    static SCOPE: Cell<u32> = const { Cell::new(0) };
    /// Nesting depth of recorder methods on this thread.
    #[allow(dead_code)]
    static IN_FACADE: Cell<u32> = const { Cell::new(0) };
    /// Raw reads inside a scope, outside a recorder method.
    static BYPASS: Cell<u64> = const { Cell::new(0) };
    /// Raw reads inside a scope, inside a recorder method.
    static FACADE: Cell<u64> = const { Cell::new(0) };
}

/// Marks a raw read of the whole-program state: a node set, an index
/// accessor, the surface, the topology. Counted only under `cfg(test)`, and
/// only inside a [`scope`].
#[inline]
pub(crate) fn probe() {
    #[cfg(test)]
    if SCOPE.with(Cell::get) > 0 {
        if IN_FACADE.with(Cell::get) > 0 {
            FACADE.with(|c| c.set(c.get() + 1));
        } else {
            BYPASS.with(|c| c.set(c.get() + 1));
        }
    }
}

/// Held while a recorder method answers (its raw reads are the facade's own).
pub(crate) struct FacadeGuard(());

impl FacadeGuard {
    #[inline]
    fn enter() -> Self {
        #[cfg(test)]
        IN_FACADE.with(|c| c.set(c.get() + 1));
        FacadeGuard(())
    }
}

impl Drop for FacadeGuard {
    #[inline]
    fn drop(&mut self) {
        #[cfg(test)]
        IN_FACADE.with(|c| c.set(c.get() - 1));
    }
}

/// What the counting hook saw in one scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HookCounts {
    /// Raw reads outside a recorder method: each one a read the log missed.
    pub bypass: u64,
    /// Raw reads made by recorder methods.
    pub facade: u64,
}

/// A recording scope on this thread: every [`probe`] until the scope ends is
/// counted ([`ScopeGuard::finish`]). Always zero outside `cfg(test)`.
pub(crate) struct ScopeGuard {
    start: HookCounts,
}

#[must_use]
pub(crate) fn scope() -> ScopeGuard {
    SCOPE.with(|c| c.set(c.get() + 1));
    ScopeGuard {
        start: HookCounts {
            bypass: BYPASS.with(Cell::get),
            facade: FACADE.with(Cell::get),
        },
    }
}

impl ScopeGuard {
    /// End the scope; the counts it saw.
    pub(crate) fn finish(self) -> HookCounts {
        HookCounts {
            bypass: BYPASS.with(Cell::get) - self.start.bypass,
            facade: FACADE.with(Cell::get) - self.start.facade,
        }
    }
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        SCOPE.with(|c| c.set(c.get() - 1));
    }
}

#[cfg(test)]
#[path = "reads_tests.rs"]
mod tests;
