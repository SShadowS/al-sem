//! The definition-surface fingerprint (T3 Task 7): a blake3 hash of every
//! piece of ONE file's data that ANOTHER file's call-graph resolution can
//! consult — per the field-list audit,
//! `docs/superpowers/specs/2026-07-12-t3-def-surface-audit.md` §4. The
//! incremental updater (Task 9) compares a file's OLD vs. NEW surface after a
//! re-parse: UNCHANGED means only that file's own edges need re-resolving
//! (rung 1); CHANGED means every file must be re-resolved (rung 2, the safe
//! fallback).
//!
//! A FALSE NEGATIVE here (a real surface change hashing to the SAME value) is
//! a silent stale-resolution bug, so per that audit's own guidance: when in
//! doubt, INCLUDE a field — a false POSITIVE only costs an extra rung-2
//! rebuild, never a soundness violation.
//!
//! Object/routine extraction is NOT re-walked here — it reuses
//! [`crate::program::extract_nodes`], the SAME extractor
//! `crate::program::build` calls to build the real `ProgramGraph`, so this
//! fingerprint's notion of "the surface" can never drift from the graph's own.
//!
//! # Canonical encoding
//!
//! Every string and list is length-prefixed (a `u64` LE count/byte-length,
//! written into the [`blake3::Hasher`] before the payload) so no field's
//! content can be mistaken for an adjacent field's framing (the "Plan-1A
//! content_hash" lesson — never `format!`-glue values into one string before
//! hashing). Every enum/bool is a single tagged byte; every `Option<T>` is a
//! 0/1 tag byte followed by `T`'s encoding when `Some`.
//!
//! # Field order (fixed; matches the audit's §4 list — see below for one item
//! this module's implementation found missing from that list, since folded
//! back into it)
//!
//! For each object, in `ObjectNodeId` order (sorted by `(kind, key)` — a
//! single file's placeholder `AppRef` is constant, so this is effectively
//! `(kind, key)`):
//!
//! 1. `kind` + `key` (the object's [`crate::program::ObjectNodeId`] identity — audit §4 item 1)
//! 2. `name`, lowercased — **found missing from the audit's item list while
//!    implementing this module; the audit doc's §4 item 2.1 now records it
//!    too, see below**
//! 3. `declared_id`
//! 4. `extends_target` + `extends_some_builds` + `namespaces` (which object of the name it is)
//! 5. `implements` (document order, as extracted)
//! 6. `source_table` + `source_table_temporary`
//! 7. `table_no`
//! 8. `page_controls` (document order)
//! 9. `fields` (document order)
//! 10. `dataitems` (document order), as part of `dataset`
//! 11. `parse_incomplete` (file-level parse-health flag)
//! 22. `name`, RAW-cased (see "LSP-surface additions" below — added
//!     alongside item 2's lowercased form, not instead of it)
//! 24. `interface_bases` (ENG-142: an `extends` edit changes which
//!     implementers a call through a base reaches, in every file)
//! 25. `conditional`, the object's `#if`-arm bit (ENG-268: wrapping a copy in
//!     `#if` or unwrapping it makes or ends a definite duplicate, whose label
//!     rung 2 recomputes; rung 1 forwards it unchanged)
//! 26. per routine (after item 23), its `preproc_context` (ENG-651: a call in another file
//!     binds a table procedure only in the builds that declare it)
//! 27. last, whether the file sets symbols itself (`#define`/`#undef`; ENG-651: calls in
//!     other files then stop comparing builds with its routines)
//! 28. per object (after item 25), its `presence`, the whole-object `#if` its copies share
//!     (ENG-652: the resolver's build checks read a call target's conditions less it, so
//!     `#if X` to `#if Y` around an object, even one with no routines, takes rung 2)
//! 29. per object (after item 28), what its expressions outside routines may call
//!     (ENG-312: another file's "never called" hint reads it): the names, and the object's
//!     own facts that decide what each may mean. No position: an edit above them stays
//!     rung 1.
//! 30. per object, last (ENG-1344), a digest of items 5, 8 to 10, 14 and 24 and of every
//!     fact of the object and its routines that no other item holds, such as
//!     `ObsoleteState = Removed`, by which another file's name means another table.
//!     `write_other_facts` lists them all, so a new field cannot be forgotten.
//! 31. last of all (ENG-1344), whether an object of the file is not read because `#if` cuts
//!     its header (other files' "never called" hints read it).
//!
//! Then, for each routine of that object, in `RoutineNodeId` order (sorted by
//! `(name_lc, enclosing_member_lc, params_count, sig_fp)` — audit §4 item 3's
//! "SET of RoutineNodeIds" realized as this per-object sort key):
//!
//! 12. `name_lc`, `enclosing_member_lc`, `params_count`, `sig_fp` (the
//!     routine's [`crate::program::RoutineNodeId`] identity)
//! 13. `access`
//! 14. `event_subscribers` (source order)
//! 15. `subscriber_instance_manual`
//! 16. `publisher_kind`
//! 17. `include_sender`
//! 18. `return_type`
//! 19. `param_sig_key`
//! 20. per-parameter `(ty, by_ref)`, declaration order — read from
//!     `RoutineDecl.params` directly (SOURCE tier only), mirroring the
//!     audit's §3.2 finding that this is the one place the live resolver
//!     itself reads through to `RoutineDecl` rather than `RoutineNode`
//! 21. `parse_incomplete` (routine-level parse-health flag)
//! 23. `is_trigger` (see "LSP-surface additions" below)
//!
//! # Object `name`: a gap found here, now closed in the audit doc too
//!
//! The audit's own §2.2 read-table lists `ObjectNode::name` as a field
//! `graph.resolve_object`'s underlying index consults
//! (`src/program/graph.rs`'s `ObjectIndex::build` keys its by-name lookup on
//! `obj.name.fold_identifier()` for EVERY object, numbered or not) — but
//! §4's derived per-object field list, as first drafted, omitted it (item 1's
//! identity key only covers `declared_id`-or-name-key, which for a NUMBERED
//! object is `ObjKey::Id`, never the display name). Renaming a numbered
//! object (`codeunit 50100 "A"` -> `codeunit 50100 "B"`) therefore changes
//! what `Codeunit "B".Foo()` call sites elsewhere resolve to, without moving
//! item 1's identity key at all — a real false-negative risk. Found while
//! implementing this module (not proposed speculatively), independently
//! reviewed and CONFIRMED, and folded into the audit doc's own §4 item 2.1
//! (see that doc's §6.5) in the same review pass — so this is no longer a
//! deviation from §4, just the paper trail for how item 2.1 got there.
//!
//! # Excluded, per the audit's §4 "Explicitly EXCLUDED" list
//!
//! `decl.origin`/`decl.name_origin` (any span/position — body-extent-only,
//! never resolution-outcome-relevant), `tier` (structurally invariant per
//! file), every ABI-only `RoutineNode` field (always absent for a source
//! file) and the names of an enum's values (verified NOT a real resolver
//! read — audit §2.3; which codeunits a closed enum's values name is in item 30).
//! `write_other_facts` lists every other field left out, with the reason. Also
//! excluded, not from the audit but by the same
//! reasoning: a parameter's declared NAME (only its `ty`/`by_ref` feed
//! arg-type dispatch).
//!
//! # LSP-surface additions (items 22/23) — a t3 whole-branch review finding,
//! dated 2026-07-13, NOT a correction to the audit's own reasoning
//!
//! The audit (and its §6.2 correction) is still correct on its own terms:
//! `RoutineNode::is_trigger` has zero RESOLUTION-path reads, and item 2's
//! lowercased `name` is sufficient for `graph.resolve_object`'s by-name
//! lookup. Both remain true. What the audit's scope never considered is a
//! SECOND class of reader that exists on this SAME `ProgramGraph`/
//! `ObjectNode`/`RoutineNode` data — the LSP SURFACE's DISPLAY code, added
//! by later T3 tasks after this audit was written:
//! `src/lsp/handlers.rs`'s `symbol_kind_for` reads `RoutineNode::is_trigger`
//! to classify a `CallHierarchyItem`'s `SymbolKind` (FUNCTION vs. EVENT), and
//! `object_name_for` reads the graph's RAW-cased `ObjectNode::name` for a
//! `CallHierarchyItem`'s `detail` text. Since rung 1 NEVER rebuilds `graph`
//! (it reuses `cur.graph` unchanged — see `src/lsp/updater.rs`'s module
//! doc), a change invisible to the fingerprint but visible to one of these
//! DISPLAY reads would leave a stale icon/detail string served until an
//! UNRELATED rung-2/3 happened to refresh the graph. Both fields are added
//! to the fingerprint for this reason — display-staleness prevention, not
//! resolution-soundness — which is why they're NEW items (22/23) appended
//! after the audit's original list, not edits to items 1/2's own reasoning.
//! Cost: an extra rung-2 rebuild on a procedure<->trigger flip or a
//! case-only object rename — both rare edits — is more than paid for by
//! closing this display-correctness gap.

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::ObjectKind;
use blake3::Hasher;

use crate::program::node_extract::{ObjectNamespaces, ObjectRef};
use crate::program::resolve::decl_surface::{RoutineMeta, params_vary};
use crate::program::resolve::event::PublisherKind;
use crate::program::session::classify::{Classify, ProjectionHasher};
use crate::program::{
    Access, AppRef, ObjKey, ObjectNode, ObjectNodeId, RoutineNode, RoutineNodeId, extract_nodes,
};
use crate::snapshot::ParsedFile;

/// A blake3 hash of one file's definition surface — see the module doc for
/// exactly what it covers and the canonical field order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DefSurface(pub [u8; 32]);

/// One routine: its node, and what the resolver reads of its declaration beside it.
struct RoutineEntry {
    node: RoutineNode,
    meta: RoutineMeta,
}

/// Compute the definition-surface fingerprint of one parsed file.
///
/// See the module doc for the exact field list and order. Nothing here
/// consults a `ProgramGraph`/`ResolveIndex`/`DeclSurface` — the fingerprint is
/// computed from `pf`'s own freshly re-parsed IR only, so comparing an old
/// vs. new fingerprint never needs a rebuild of anything beyond the one file
/// being re-parsed.
#[must_use]
pub fn def_surface_fingerprint(pf: &ParsedFile) -> DefSurface {
    let mut object_nodes: Vec<ObjectNode> = Vec::new();
    let mut routine_nodes: Vec<RoutineNode> = Vec::new();
    extract_nodes(
        AppRef(0), // placeholder — a single file's own AppRef is never hashed (see item 1's kind+key)
        &pf.file,
        pf.provenance.tier,
        &mut object_nodes,
        &mut routine_nodes,
    );

    // `extract_nodes` walks `file.objects` then each object's `.routines` in
    // strict, UNFILTERED nested order — one `ObjectNode` pushed per object,
    // one `RoutineNode` pushed per routine, never skipped (its body has no
    // `continue`/filter anywhere in that nested loop). So re-walking the SAME
    // nested structure here, popping one entry off each flat Vec per step,
    // correlates positionally with zero risk of mismatch — this is how the
    // raw `RoutineDecl.params`/`parse_incomplete` data (which `RoutineNode`
    // doesn't carry) gets recovered without a second, independent extractor.
    let mut object_iter = object_nodes.into_iter();
    let mut routine_iter = routine_nodes.into_iter();

    let mut objects: Vec<(ObjectNode, Vec<RoutineEntry>, &al_syntax::ir::ObjectDecl)> =
        Vec::with_capacity(pf.file.objects.len());
    for obj_ir in &pf.file.objects {
        let object = object_iter
            .next()
            .expect("extract_nodes pushes exactly one ObjectNode per object, unconditionally");
        let mut routines = Vec::with_capacity(obj_ir.routines.len());
        for r_ir in &obj_ir.routines {
            let node = routine_iter.next().expect(
                "extract_nodes pushes exactly one RoutineNode per routine, unconditionally",
            );
            let mut meta = RoutineMeta::from_decl(r_ir, "");
            meta.params_vary = params_vary(&pf.file, r_ir);
            routines.push(RoutineEntry { node, meta });
        }
        objects.push((object, routines, obj_ir));
    }

    // Stable, deterministic order (independent of source declaration order —
    // see the audit's §4 "e.g. sorted by ObjectNodeId" suggestion).
    objects.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    for (_, routines, _) in &mut objects {
        routines.sort_by(|a, b| a.node.id.cmp(&b.node.id));
    }

    let mut h = Hasher::new();
    write_list(&mut h, &objects, |h, (obj, routines, ir)| {
        write_object_identity(h, &obj.id); // 1
        write_str(h, &obj.name.fold_identifier()); // 2 (see module doc's "object name" section)
        write_opt_i64(h, obj.declared_id); // 3
        write_opt_str(h, &obj.extends_target); // 4
        write_list(h, &obj.extends_some_builds, |h, b| write_str(h, b)); // 4 (cont'd)
        write_bool(h, obj.namespaces.is_some()); // 4 (cont'd)
        if let Some(ObjectNamespaces {
            own,
            with_the_file,
            extends,
            other_names,
            seen_in_some_builds,
            rivals: _, // set by the build of the graph, from the other objects
        }) = obj.namespaces.as_deref()
        {
            write_opt_str(h, own);
            write_opt_str(h, with_the_file);
            write_opt_str(h, extends);
            write_list(h, other_names, |h, o| write_str(h, o));
            write_bool(h, *seen_in_some_builds);
        }
        write_opt_object_ref(h, &obj.source_table); // 6
        write_bool(h, obj.source_table_temporary); // 6 (cont'd)
        write_opt_object_ref(h, &obj.table_no); // 7
        write_bool(h, obj.parse_incomplete); // 11
        write_str(h, &obj.name); // 22 (LSP-surface addition — see module doc)
        write_bool(h, ir.conditional); // 25 (ENG-268: an `#if`-arm wrap or unwrap takes rung 2)
        write_list(h, &obj.presence, |h, (s, v)| {
            // 28 (ENG-652)
            write_str(h, s);
            write_bool(h, *v);
        });
        write_expression_calls(h, ir); // 29 (ENG-312)

        write_list(h, routines, |h, entry| {
            write_routine_identity(h, &entry.node.id); // 12
            write_tag(h, access_tag(entry.node.access)); // 13
            write_bool(h, entry.node.subscriber_instance_manual); // 15
            write_opt_publisher_kind(h, &entry.node.publisher_kind); // 16
            write_opt_bool(h, entry.node.include_sender); // 17
            write_opt_str(h, &entry.node.return_type); // 18
            write_str(h, &entry.node.param_sig_key); // 19
            write_list(h, &entry.meta.params, |h, p| {
                // 20
                write_opt_str(h, &p.ty);
                write_bool(h, p.by_ref);
            });
            write_bool(h, entry.meta.parse_incomplete); // 21
            write_bool(h, entry.node.is_trigger); // 23 (LSP-surface addition — see module doc)
            write_list(h, &entry.node.preproc_context, |h, (s, v)| {
                // 26 (ENG-651)
                write_str(h, s);
                write_bool(h, *v);
            });
        });
        write_other_facts(h, obj, routines); // 5, 8 to 10, 14, 24 and 30
    });
    // 27 (ENG-651): whether the file sets symbols itself.
    write_bool(&mut h, crate::program::build::sets_own_symbols(&pf.text));
    // 31 (ENG-1344): whether an object of the file is not read, since `#if` cuts its header.
    write_bool(
        &mut h,
        (pf.file.recovery).is_some_and(|r| r.cut_header.is_some()),
    );

    DefSurface(*h.finalize().as_bytes())
}

/// Item 30: the facts of an object and its routines that the other items do not hold. No `..`
/// here: a new field of a node does not compile until it is hashed, or stands under "Left out"
/// with the reason.
fn write_other_facts(h: &mut Hasher, obj: &ObjectNode, routines: &[RoutineEntry]) {
    let mut other = ProjectionHasher::with_domain(b"al-sem-def-surface");
    let p = &mut other;
    let ObjectNode {
        // In items 1 to 4, 6, 7, 11, 22 and 28.
        id: _,
        name: _,
        declared_id: _,
        extends_target: _,
        extends_some_builds: _,
        namespaces: _,
        source_table: _,
        source_table_temporary: _,
        table_no: _,
        parse_incomplete: _,
        presence: _,
        // Left out: one value for the whole file.
        tier: _,
        // Left out: always `false` from source.
        symbol_internal: _,
        // Left out: only `alsem`'s own answers read it, over a graph of their own. It holds
        // calls in code, so a body edit would take rung 2.
        page_ui: _,
        implements,
        interface_bases,
        source_table_unknown,
        page_controls,
        fields,
        // Left out: `dataset` holds each name and table (the lowerer reads both by one rule).
        dataitems: _,
        query_columns,
        dataset,
        protected_vars,
        closed_enum,
        internal,
        enum_impls,
        lookup_pages,
        obsolete_gone,
    } = obj;
    implements.classify(p); // 5
    interface_bases.classify(p); // 24
    source_table_unknown.classify(p);
    page_controls.classify(p); // 8
    fields.classify(p); // 9
    query_columns.classify(p);
    dataset.classify(p); // 10
    protected_vars.classify(p);
    closed_enum.classify(p);
    internal.classify(p);
    enum_impls.classify(p);
    lookup_pages.classify(p);
    obsolete_gone.classify(p);
    for RoutineEntry { node, meta } in routines {
        let RoutineNode {
            // In items 12, 13, 15 to 19, 23 and 26.
            id: _,
            access: _,
            subscriber_instance_manual: _,
            publisher_kind: _,
            include_sender: _,
            return_type: _,
            param_sig_key: _,
            is_trigger: _,
            preproc_context: _,
            // Left out: one value for the whole file.
            tier: _,
            // Left out: only `alsem`'s own answers read it.
            publisher_isolated: _,
            // Left out: never set from source.
            abi_routine_kind: _,
            abi_event_kind: _,
            abi_overload_collapsed: _,
            abi_params: _,
            abi_method_id: _,
            return_type_id: _,
            // Left out: the build of the graph sets them, from the copies hashed here.
            source_overload_aliased: _,
            returns_vary: _,
            source_unit: _,
            name,
            event_subscribers,
        } = node;
        name.classify(p);
        event_subscribers.classify(p); // 14
        let RoutineMeta {
            // In items 12 (the member's name folded), 20 and 21, and `name` above.
            name: _,
            enclosing_member: _,
            params: _,
            parse_incomplete: _,
            // Left out: positions, and the file itself.
            origin: _,
            name_origin: _,
            virtual_path: _,
            method_id,
            try_function,
            params_vary,
        } = meta;
        method_id.classify(p);
        try_function.classify(p);
        params_vary.classify(p);
    }
    h.update(&other.finish_bytes());
}

/// Item 29: every fact of the file [`crate::program::expression_calls`] reads that the
/// items above do not hold.
fn write_expression_calls(h: &mut Hasher, o: &al_syntax::ir::ObjectDecl) {
    write_list(h, &o.declared_calls, |h, c| {
        write_str(h, &c.name.fold_identifier());
        write_opt_str(h, &c.receiver.as_deref().map(|r| r.fold_identifier()));
        write_opt_i64(h, c.args.map(i64::from));
        let at = c.origin.byte().start;
        write_bool(h, o.request_pages.iter().any(|p| p.byte().contains(&at)));
        write_bool(h, c.in_code());
        write_bool(h, c.in_body());
    });
    // An extension of this page marks more when its table is in only some builds, so
    // this counts even for a page with no expression of its own.
    write_bool(h, o.source_table_in_some_builds);
    write_bool(h, o.expression_divides);
    if o.declared_calls.is_empty() {
        return;
    }
    let receivers: std::collections::HashSet<String> = o
        .declared_calls
        .iter()
        .filter_map(|c| c.receiver.as_deref())
        .map(|r| crate::program::resolve::receiver::unquote_identifier(r).fold_identifier())
        .collect();
    let variables: Vec<_> = o
        .globals
        .iter()
        .filter(|v| receivers.contains(&v.name.fold_identifier()))
        .collect();
    write_list(h, &variables, |h, v| {
        write_str(h, &v.name.fold_identifier());
        write_opt_str(h, &v.ty);
    });
    let tables: Vec<&str> = o
        .properties
        .iter()
        .filter(|p| p.name == "sourcetable")
        .map(|p| p.value.as_str())
        .chain(o.request_page_tables.iter().map(String::as_str))
        .collect();
    write_list(h, &tables, |h, t| write_str(h, t));
}

// ---------------------------------------------------------------------------
// Canonical encoding primitives
// ---------------------------------------------------------------------------

fn write_tag(h: &mut Hasher, tag: u8) {
    h.update(&[tag]);
}

fn write_bool(h: &mut Hasher, b: bool) {
    write_tag(h, u8::from(b));
}

fn write_u64(h: &mut Hasher, v: u64) {
    h.update(&v.to_le_bytes());
}

fn write_i64(h: &mut Hasher, v: i64) {
    h.update(&v.to_le_bytes());
}

fn write_str(h: &mut Hasher, s: &str) {
    write_u64(h, s.len() as u64);
    h.update(s.as_bytes());
}

fn write_opt_str(h: &mut Hasher, s: &Option<impl AsRef<str>>) {
    match s {
        Some(v) => {
            write_tag(h, 1);
            write_str(h, v.as_ref());
        }
        None => write_tag(h, 0),
    }
}

fn write_opt_i64(h: &mut Hasher, v: Option<i64>) {
    match v {
        Some(n) => {
            write_tag(h, 1);
            write_i64(h, n);
        }
        None => write_tag(h, 0),
    }
}

fn write_opt_bool(h: &mut Hasher, v: Option<bool>) {
    match v {
        Some(b) => {
            write_tag(h, 1);
            write_bool(h, b);
        }
        None => write_tag(h, 0),
    }
}

/// Length-prefix (`u64` LE count) then hash each item via `f`.
fn write_list<T>(h: &mut Hasher, items: &[T], mut f: impl FnMut(&mut Hasher, &T)) {
    write_u64(h, items.len() as u64);
    for item in items {
        f(h, item);
    }
}

fn write_obj_key(h: &mut Hasher, key: &ObjKey) {
    match key {
        ObjKey::Id(n) => {
            write_tag(h, 0);
            write_i64(h, *n);
        }
        ObjKey::Name(s) => {
            write_tag(h, 1);
            write_str(h, s);
        }
    }
}

fn object_kind_tag(k: ObjectKind) -> u8 {
    match k {
        ObjectKind::Codeunit => 0,
        ObjectKind::Table => 1,
        ObjectKind::TableExtension => 2,
        ObjectKind::Page => 3,
        ObjectKind::PageExtension => 4,
        ObjectKind::Report => 5,
        ObjectKind::ReportExtension => 6,
        ObjectKind::Query => 7,
        ObjectKind::XmlPort => 8,
        ObjectKind::Enum => 9,
        ObjectKind::EnumExtension => 10,
        ObjectKind::Interface => 11,
        ObjectKind::ControlAddIn => 12,
        ObjectKind::Entitlement => 13,
        ObjectKind::PermissionSet => 14,
        ObjectKind::PermissionSetExtension => 15,
        ObjectKind::Profile => 16,
        ObjectKind::Other => 17,
    }
}

fn write_object_identity(h: &mut Hasher, id: &ObjectNodeId) {
    write_tag(h, object_kind_tag(id.kind));
    write_obj_key(h, &id.key);
}

fn write_routine_identity(h: &mut Hasher, id: &RoutineNodeId) {
    write_str(h, &id.name_lc);
    write_opt_str(h, &id.enclosing_member_lc);
    write_u64(h, id.params_count as u64);
    write_u64(h, id.sig_fp);
    // ENG-20: moving a trigger into or out of a request page changes its id.
    write_tag(h, u8::from(id.request_page));
}

fn write_object_ref(h: &mut Hasher, r: &ObjectRef) {
    match r {
        ObjectRef::Id(n) => {
            write_tag(h, 0);
            write_i64(h, *n);
        }
        ObjectRef::Name {
            raw,
            normalized_lc,
            namespace,
        } => {
            write_tag(h, 1);
            write_str(h, raw);
            write_str(h, normalized_lc);
            write_opt_str(h, namespace);
        }
    }
}

fn write_opt_object_ref(h: &mut Hasher, r: &Option<ObjectRef>) {
    match r {
        Some(v) => {
            write_tag(h, 1);
            write_object_ref(h, v);
        }
        None => write_tag(h, 0),
    }
}

fn access_tag(a: Access) -> u8 {
    match a {
        Access::Public => 0,
        Access::Local => 1,
        Access::Internal => 2,
        Access::Protected => 3,
        Access::Varies(narrowest) => 4 + access_tag(narrowest.into()),
    }
}

fn publisher_kind_tag(k: PublisherKind) -> u8 {
    match k {
        PublisherKind::Integration => 0,
        PublisherKind::Business => 1,
        PublisherKind::Internal => 2,
        PublisherKind::Platform => 3,
    }
}

fn write_opt_publisher_kind(h: &mut Hasher, k: &Option<PublisherKind>) {
    match k {
        Some(v) => {
            write_tag(h, 1);
            write_tag(h, publisher_kind_tag(*v));
        }
        None => write_tag(h, 0),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{AppId, Provenance, TrustTier};

    fn parsed_file(src: &str) -> ParsedFile {
        ParsedFile {
            virtual_path: "Test.al".to_string(),
            file: std::sync::Arc::new(al_syntax::parse(src)),
            provenance: Provenance {
                app: AppId {
                    guid: String::new(),
                    name: "Test".to_string(),
                    publisher: "P".to_string(),
                    version: "1.0.0.0".to_string(),
                },
                tier: TrustTier::Workspace,
                content_hash: String::new(),
            },
            text: src.into(),
        }
    }

    fn fp(src: &str) -> DefSurface {
        def_surface_fingerprint(&parsed_file(src))
    }

    /// T11 (ENG-268, G7): wrapping a codeunit in `#if` (or unwrapping it)
    /// changes its arm bit and, since ENG-652, the build context the arm gives
    /// it (the object's `presence`, each routine's `preproc_context`), and the
    /// surface must move with it, so the save takes rung 2 and the duplicate
    /// label is recomputed. Precondition, stated first: every node
    /// `extract_nodes` gives for the two texts is equal but for those (the
    /// comment lines keep every byte offset; a codeunit has no field entries
    /// that move with the arm). Break: drop items 25, 26 and 28 together -> the
    /// two fingerprints are equal and this fails (each alone sees the wrap).
    #[test]
    fn wrapping_an_object_in_an_if_arm_changes_fingerprint() {
        let plain =
            "// XY\ncodeunit 50100 C\n{\n    procedure P()\n    begin\n    end;\n}\n// end\n";
        let armed =
            "#if X\ncodeunit 50100 C\n{\n    procedure P()\n    begin\n    end;\n}\n#endif\n";
        assert_eq!(plain.len(), armed.len(), "precondition: same byte offsets");
        let nodes = |src: &str| {
            let pf = parsed_file(src);
            let (mut objects, mut routines) = (Vec::new(), Vec::new());
            extract_nodes(
                AppRef(0),
                &pf.file,
                pf.provenance.tier,
                &mut objects,
                &mut routines,
            );
            let arms: Vec<bool> = pf.file.objects.iter().map(|o| o.conditional).collect();
            (objects, routines, arms)
        };
        let (plain_objects, plain_routines, plain_arms) = nodes(plain);
        let (mut armed_objects, mut armed_routines, armed_arms) = nodes(armed);
        let x: Box<[(String, bool)]> = Box::new([("X".to_string(), true)]);
        assert_eq!(armed_objects[0].presence, x, "precondition");
        assert_eq!(&*armed_routines[0].preproc_context, &*x, "precondition");
        armed_objects[0].presence = Box::new([]);
        armed_routines[0].preproc_context = Box::new([]);
        assert_eq!(
            plain_objects, armed_objects,
            "precondition: equal object nodes but for the arm's context"
        );
        assert_eq!(
            plain_routines, armed_routines,
            "precondition: equal routine nodes but for the arm's context"
        );
        assert_eq!(plain_arms, [false], "precondition");
        assert_eq!(armed_arms, [true], "precondition");
        assert_ne!(fp(plain), fp(armed));
    }

    /// ENG-651 (Opus r2): a routine's `#if` condition and a file's own `#define` decide which
    /// table procedure a call in ANOTHER file binds, so either edit must take rung 2.
    /// Break: drop item 26 -> the first `assert_ne` fails; drop item 27 -> the second.
    #[test]
    fn a_routine_guard_or_a_file_define_changes_fingerprint() {
        // Same lines, only the guard differs: nothing but item 26 can tell the two apart.
        let guarded = "table 50100 T\n{\n    fields { field(1; K; Integer) { } }\n#if FEATURE\n    procedure Insert()\n    begin\n    end;\n#endif\n}\n";
        let other = guarded.replace("#if FEATURE", "#if not FEATURE");
        assert_ne!(fp(&other), fp(guarded));
        assert_ne!(fp(guarded), fp(&format!("#define FEATURE\n{guarded}")));
    }

    /// ENG-652: re-guarding a whole object (`#if X` to `#if Y`) changes only its `presence`,
    /// which the resolver's build checks read for calls in OTHER files, so it takes rung 2.
    /// A table with no routines: no item 26 to see it, and its arm bit stays set.
    /// Break: drop item 28 -> the two fingerprints are equal and this fails.
    #[test]
    fn re_guarding_a_whole_object_changes_fingerprint() {
        let x = "#if X\ntable 50100 T\n{\n    fields { field(1; K; Integer) { } }\n}\n#endif\n";
        let y = x.replace("#if X", "#if Y");
        assert_eq!(x.len(), y.len(), "precondition: same byte offsets");
        assert_ne!(fp(x), fp(&y));
    }

    /// ENG-1285: the namespace line inside the `#if` that holds the whole file, by which an extension in
    /// ANOTHER file may have one base, takes rung 2.
    /// Break: without `with_the_file` the two fingerprints are equal.
    #[test]
    fn the_namespace_of_a_wrapped_file_changes_fingerprint() {
        let a = "#if X\nnamespace A;\ntable 50100 T { }\n#endif\n";
        assert_ne!(fp(a), fp(&a.replace("namespace A;", "namespace B;")));
    }

    /// ENG-1178: the access word of one `#if` arm alone, which calls in OTHER files read, takes
    /// rung 2. The words are padded, so no byte offset moves.
    #[test]
    fn the_access_word_of_one_arm_changes_fingerprint() {
        let src = |w: &str| {
            format!(
                "codeunit 50100 C\n{{\n#if OLD\n    {w:<9}\n#endif\n    procedure P() begin end;\n}}\n"
            )
        };
        let all = ["", "local", "internal", "protected"].map(|w| fp(&src(w)));
        for (i, a) in all.iter().enumerate() {
            assert!(!all[i + 1..].contains(a), "{i}");
        }
        // The same word in every build: the `#if` lines are comments of the same length.
        for (w, one_arm) in ["local", "internal", "protected"].iter().zip(&all[1..]) {
            let every = src(w)
                .replace("#if OLD", "// .OLD")
                .replace("#endif", "// end");
            assert_ne!(&fp(&every), one_arm, "{w}");
        }
    }

    /// ENG-1344: each fact of items 30 and 31, changed alone, takes rung 2.
    /// Break: any one of its lines out fails its row, and no other.
    #[test]
    fn each_other_fact_changes_fingerprint() {
        let table = |inner: &str| format!("table 50100 T\n{{\n{inner}\n}}\n");
        let field = |rest: &str| table(&format!("fields {{ {rest} }}"));
        let code = |inner: &str| format!("codeunit 50100 C\n{{\n{inner}\n}}\n");
        let kind = |head: &str, to: &str| {
            format!(
                "enum 50100 E implements I\n{{\n{head}\nvalue(0; A) {{ Implementation = I = {to}; }}\n}}\n"
            )
        };
        let rows: Vec<(&str, String, String)> = vec![
            (
                "obsolete_gone",
                table("ObsoleteState = Pending;"),
                table("ObsoleteState = Removed;"),
            ),
            (
                "internal",
                table("Access = Public;"),
                table("Access = Internal;"),
            ),
            (
                "lookup_pages",
                table("LookupPageId = P;"),
                table("LookupPageId = Q;"),
            ),
            (
                "protected_vars",
                code("protected var X: Integer;"),
                code("protected var Y: Integer;"),
            ),
            (
                "source_table_unknown",
                "page 50100 P { }".into(),
                "page 50100 P\n{\n#if X\nSourceTable = A;\n#else\nSourceTable = B;\n#endif\n}\n"
                    .into(),
            ),
            (
                "query_columns",
                "query 50100 Q { elements { dataitem(D; T) { column(A; F) { } } } }".into(),
                "query 50100 Q { elements { dataitem(D; T) { column(B; F) { } } } }".into(),
            ),
            (
                "dataset",
                "report 50100 R { UseRequestPage = true; }".into(),
                "report 50100 R { UseRequestPage = false; }".into(),
            ),
            (
                "closed_enum",
                "enum 50100 E implements I { Extensible = true; }".into(),
                "enum 50100 E implements I { Extensible = false; }".into(),
            ),
            (
                "cut header",
                "// Nothing here.\n".into(),
                "codeunit 50100\n#if X\nA\n#else\nB\n#endif\n{\n}\n".into(),
            ),
            ("enum_impls", kind("", "P"), kind("", "Q")),
            (
                "fields: number",
                field("field(1; K; Integer) { } field(2; F; Integer) { }"),
                field("field(1; K; Integer) { } field(3; F; Integer) { }"),
            ),
            (
                "fields: access",
                field("field(1; K; Integer) { Access = Public; }"),
                field("field(1; K; Integer) { Access = Internal; }"),
            ),
            (
                "fields: conditional",
                table(
                    "fields { field(1; K; Integer) { }\nfield(2; F; Integer) { }\n } keys { key(PK; K) { } }",
                ),
                table(
                    "fields { field(1; K; Integer) { }\n#if X\nfield(2; F; Integer) { }\n#endif\n } keys { key(PK; K) { } }",
                ),
            ),
            (
                "fields: key_or_flow",
                field("field(1; K; Integer) { } field(2; F; Integer) { }"),
                field("field(1; K; Integer) { } field(2; F; Integer) { FieldClass = FlowField; }"),
            ),
            (
                "fields: plain_validate",
                field("field(1; K; Integer) { trigger OnValidate() begin end; }"),
                field("field(1; K; Integer) { trigger OnValidate() begin Modify(); end; }"),
            ),
            (
                "event_subscribers: builds",
                code(
                    "[EventSubscriber(ObjectType::Codeunit, Codeunit::P, 'E', '', false, false)]\nlocal procedure H() begin end;",
                ),
                code(
                    "#if X\n[EventSubscriber(ObjectType::Codeunit, Codeunit::P, 'E', '', false, false)]\n#endif\nlocal procedure H() begin end;",
                ),
            ),
            (
                "routine name",
                code("procedure Go() begin end;"),
                code("procedure GO() begin end;"),
            ),
            (
                "method_id",
                code("[MethodId(1)]\nprocedure Go() begin end;"),
                code("[MethodId(2)]\nprocedure Go() begin end;"),
            ),
            (
                "try_function",
                code("procedure Go() begin end;"),
                code("[TryFunction]\nprocedure Go() begin end;"),
            ),
            (
                "params_vary",
                code("procedure Go(\nA: Integer) begin end;"),
                code("procedure Go(\n#if X\nA: Integer\n#else\nA: Integer\n#endif\n) begin end;"),
            ),
        ];
        let same: Vec<&str> = (rows.iter())
            .filter(|(_, a, b)| fp(a) == fp(b))
            .map(|(what, ..)| *what)
            .collect();
        assert!(same.is_empty(), "no rung 2 for {same:?}");
    }

    /// ENG-1344, the other side: an edit inside a body, also of a page's `CurrPage.Editable` or of an
    /// `OnValidate` that stays as simple as it was, and one that only moves the lines, stay rung 1.
    /// Break: `page_ui` in `write_other_facts` fails the first row.
    #[test]
    fn a_body_edit_or_a_move_does_not_change_fingerprint() {
        let page = |body: &str| {
            format!(
                "page 50100 P\n{{\nSourceTable = T;\nlayout {{ area(Content) {{ field(F; Rec.K) {{ }} }} }}\ntrigger OnOpenPage() begin {body} end;\n}}\n"
            )
        };
        let table = |body: &str| {
            format!(
                "table 50100 T\n{{\nfields {{ field(1; K; Integer) {{ }} field(2; F; Integer) {{ trigger OnValidate() begin {body} end; }} }}\nkeys {{ key(PK; K) {{ }} }}\n}}\n"
            )
        };
        let report = "report 50100 R { dataset { dataitem(D; T) { column(A; F) { } trigger OnAfterGetRecord() begin end; } } }";
        let rows = [
            ("editable", page(""), page("CurrPage.Editable(false);")),
            ("page body", page(""), page("Message('x');")),
            ("validate body", table(""), table("if F = 1 then exit;")),
            (
                "report body",
                report.to_string(),
                report.replace("begin end;", "begin CurrReport.Skip(); end;"),
            ),
            (
                "moved page",
                page(""),
                format!("\n// A line.\n\n{}", page("")),
            ),
            ("moved table", table(""), format!("\n\n{}", table(""))),
        ];
        let moved: Vec<&str> = (rows.iter())
            .filter(|(_, a, b)| a == b || fp(a) != fp(b))
            .map(|(what, ..)| *what)
            .collect();
        assert!(moved.is_empty(), "rung 2 for {moved:?}");
    }

    // ── determinism (Step 3) ─────────────────────────────────────────────

    #[test]
    fn same_source_parsed_twice_fingerprints_identically() {
        let src = r#"
codeunit 50100 "Sales Helper"
{
    procedure Post()
    begin
    end;
}
"#;
        assert_eq!(fp(src), fp(src));
    }

    /// ENG-20 (Fable): moving `OnAfterGetRecord` from a dataitem NAMED `RequestPage` into
    /// the request page changes the routine's id (its `request_page` flag) and nothing a
    /// member-text identity reads, so the surface must move: else the updater takes the
    /// body-only path and keeps the old node id.
    #[test]
    fn a_trigger_moved_into_the_request_page_changes_fingerprint() {
        let in_dataitem = r#"
report 50963 "RP Collide"
{
    dataset
    {
        dataitem(RequestPage; Integer)
        {
            trigger OnAfterGetRecord() begin end;
        }
    }
    requestpage
    {
    }
}
"#;
        let in_request_page = r#"
report 50963 "RP Collide"
{
    dataset
    {
        dataitem(RequestPage; Integer)
        {
        }
    }
    requestpage
    {
        trigger OnAfterGetRecord() begin end;
    }
}
"#;
        assert_ne!(fp(in_dataitem), fp(in_request_page));
    }

    // ── item 1: the SET of ObjectNodeIds (add/remove/re-id) ──────────────

    #[test]
    fn object_added_changes_fingerprint() {
        let base = r#"
codeunit 50100 "Sales Helper"
{
    procedure Post()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 "Sales Helper"
{
    procedure Post()
    begin
    end;
}
codeunit 50101 "Other Helper"
{
}
"#;
        assert_ne!(fp(base), fp(variant), "an object added must move item 1");
    }

    #[test]
    fn declared_id_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 "Sales Helper"
{
    procedure Post()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50101 "Sales Helper"
{
    procedure Post()
    begin
    end;
}
"#;
        assert_ne!(
            fp(base),
            fp(variant),
            "a changed declared_id changes both the ObjKey (item 1) and item 2's declared_id"
        );
    }

    // ── addition beyond §4's literal text: object `name` ─────────────────

    #[test]
    fn object_renamed_with_same_numeric_id_changes_fingerprint() {
        let base = r#"
codeunit 50100 "Sales Helper"
{
    procedure Post()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 "Renamed Helper"
{
    procedure Post()
    begin
    end;
}
"#;
        assert_ne!(
            fp(base),
            fp(variant),
            "renaming a numbered object must move the fingerprint: graph.rs's \
             ObjectIndex::build keys graph.resolve_object's by-name lookup on \
             obj.name for EVERY object kind, numeric id or not — see the \
             module doc's 'one addition' section"
        );
    }

    // ── item 2.2: extends_target ──────────────────────────────────────────

    #[test]
    fn extends_target_changed_changes_fingerprint() {
        let base = r#"
tableextension 50100 "Sales Ext" extends Customer
{
}
"#;
        let variant = r#"
tableextension 50100 "Sales Ext" extends Vendor
{
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 2.3: implements ──────────────────────────────────────────────

    #[test]
    fn implements_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 "Impl" implements IFoo
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 "Impl" implements IBar
{
    procedure Foo()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    /// ENG-142 (review, Fable): an edit to an interface's `extends` list alone
    /// is a definition change. Mutation (2026-11-19): item 24 dropped -> equal
    /// fingerprints (red); restored, green.
    #[test]
    fn interface_extends_changed_changes_fingerprint() {
        let base = "interface IBaz extends IBar\n{\n    procedure Baz();\n}\n";
        let variant = "interface IBaz extends IQux\n{\n    procedure Baz();\n}\n";
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 2.6: source_table + source_table_temporary ──────────────────

    #[test]
    fn source_table_changed_changes_fingerprint() {
        let base = r#"
page 50100 "Card"
{
    SourceTable = Customer;
    layout { area(Content) { } }
}
"#;
        let variant = r#"
page 50100 "Card"
{
    SourceTable = Vendor;
    layout { area(Content) { } }
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    /// ENG-312: an extension of a page marks more when its table is in only some builds,
    /// so wrapping `SourceTable` in `#if` must take rung 2 even with no expression here.
    #[test]
    fn source_table_in_some_builds_changes_fingerprint() {
        let base = "page 50100 \"Card\"\n{\n    SourceTable = Customer;\n    layout { area(Content) { } }\n}\n";
        let variant = "page 50100 \"Card\"\n{\n#if X\n    SourceTable = Customer;\n#endif\n    layout { area(Content) { } }\n}\n";
        let bit = |s: &str| al_syntax::parse(s).objects[0].source_table_in_some_builds;
        assert!(!bit(base) && bit(variant), "precondition: the bit moves");
        assert_ne!(fp(base), fp(variant));
    }

    /// ENG-1226: the same names, but one page divides by a value outside its routines.
    #[test]
    fn a_division_outside_the_routines_changes_fingerprint() {
        let page = |op: &str| {
            format!(
                "page 50100 \"Card\"\n{{\n    layout {{ area(Content) {{ field(F; 7 {op} Pack) {{ }} }} }}\n    var Pack: Integer;\n}}\n"
            )
        };
        assert_ne!(fp(&page("*")), fp(&page("/")));
    }

    #[test]
    fn source_table_temporary_flip_changes_fingerprint() {
        let base = r#"
page 50100 "Card"
{
    SourceTable = Customer;
    layout { area(Content) { } }
}
"#;
        let variant = r#"
page 50100 "Card"
{
    SourceTable = Customer, Temporary;
    layout { area(Content) { } }
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 2.7: table_no ────────────────────────────────────────────────

    #[test]
    fn table_no_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 "Item Helper"
{
    TableNo = Item;
}
"#;
        let variant = r#"
codeunit 50100 "Item Helper"
{
    TableNo = Customer;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 2.8: page_controls ───────────────────────────────────────────

    #[test]
    fn page_controls_changed_changes_fingerprint() {
        let base = r#"
page 50100 "Card"
{
    SourceTable = Customer;
    layout { area(Content) { } }
}
"#;
        let variant = r#"
page 50100 "Card"
{
    SourceTable = Customer;
    layout { area(Content) { part(Lines; "Sales Line Subform") { } } }
}
"#;
        assert_ne!(fp(base), fp(variant));
        // ENG-1302: the same name in a namespace is another page.
        let elsewhere = variant.replace("; \"Sales", "; Mill.\"Sales");
        assert_ne!(fp(variant), fp(&elsewhere));
    }

    // ── item 2.9: fields (added + type changed) ───────────────────────────

    #[test]
    fn table_field_added_changes_fingerprint() {
        let base = r#"
table 50100 "Plain Table"
{
    fields { field(1; "No."; Code[20]) { } }
}
"#;
        let variant = r#"
table 50100 "Plain Table"
{
    fields {
        field(1; "No."; Code[20]) { }
        field(2; Description; Text[50]) { }
    }
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    #[test]
    fn table_field_type_changed_changes_fingerprint() {
        let base = r#"
table 50100 "Plain Table"
{
    fields { field(1; "No."; Code[20]) { } }
}
"#;
        let variant = r#"
table 50100 "Plain Table"
{
    fields { field(1; "No."; Code[10]) { } }
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 2.10: dataitems ──────────────────────────────────────────────

    #[test]
    fn report_dataitem_source_table_changed_changes_fingerprint() {
        let base = r#"
report 50100 T
{
    dataset
    {
        dataitem(Cust; Customer)
        {
        }
    }
}
"#;
        let variant = r#"
report 50100 T
{
    dataset
    {
        dataitem(Cust; Vendor)
        {
        }
    }
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 2.11: parse_incomplete (file-level) ──────────────────────────

    #[test]
    fn recovered_parse_status_changes_fingerprint() {
        let clean = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;
}
"#;
        let broken = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
#if NEVER_CLOSED
        Bar();
    end;
}
"#;
        assert_ne!(fp(clean), fp(broken));
    }

    // ── item 3: the SET of RoutineNodeIds (add/remove/rename/re-arity) ───

    #[test]
    fn routine_added_changes_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;

    procedure Bar()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    #[test]
    fn routine_renamed_changes_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Renamed()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    #[test]
    fn routine_arity_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo(X: Integer)
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    #[test]
    fn routine_param_type_changed_same_arity_changes_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo(X: Integer)
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo(X: Text)
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 20: per-parameter by_ref ("var-ness flipped") ────────────────

    #[test]
    fn param_by_ref_flip_changes_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo(X: Record Customer)
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo(var X: Record Customer)
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 13: access/visibility ─────────────────────────────────────────

    #[test]
    fn access_modifier_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    local procedure Foo()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 18: return_type ───────────────────────────────────────────────

    #[test]
    fn return_type_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo(): Boolean
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo(): Integer
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 14: event_subscribers ─────────────────────────────────────────

    #[test]
    fn event_subscriber_attribute_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 Sub
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnAfterX', '', false, false)]
    local procedure OnAfterX()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 Sub
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Pub", 'OnAfterY', '', false, false)]
    local procedure OnAfterX()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 15: subscriber_instance_manual ────────────────────────────────

    #[test]
    fn event_subscriber_instance_manual_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 Sub
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 Sub
{
    EventSubscriberInstance = Manual;

    procedure Foo()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 16: publisher_kind ─────────────────────────────────────────────

    #[test]
    fn publisher_kind_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 Pub
{
    [IntegrationEvent(false, false)]
    procedure OnAfterX()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 Pub
{
    [BusinessEvent(false)]
    procedure OnAfterX()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── item 17: include_sender ──────────────────────────────────────────────

    #[test]
    fn include_sender_changed_changes_fingerprint() {
        let base = r#"
codeunit 50100 Pub
{
    [IntegrationEvent(false, false)]
    procedure OnAfterX()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 Pub
{
    [IntegrationEvent(true, false)]
    procedure OnAfterX()
    begin
    end;
}
"#;
        assert_ne!(fp(base), fp(variant));
    }

    // ── exclusion tests: fields §4 says must NOT move the fingerprint ──────

    #[test]
    fn body_only_statement_added_does_not_change_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
        Message('hello');
    end;
}
"#;
        assert_eq!(
            fp(base),
            fp(variant),
            "a body-only statement edit must be rung-1 safe (equal fingerprint)"
        );
    }

    #[test]
    fn local_variable_added_does_not_change_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo()
    var
        MyInt: Integer;
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo()
    var
        MyInt: Integer;
        MyText: Text;
    begin
    end;
}
"#;
        assert_eq!(
            fp(base),
            fp(variant),
            "a routine's LOCAL variables are never resolution-relevant to another file"
        );
    }

    #[test]
    fn comment_and_whitespace_only_change_does_not_change_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    // a new comment, and extra blank lines below


    procedure Foo()
    begin
    end;
}
"#;
        assert_eq!(
            fp(base),
            fp(variant),
            "span/position data is explicitly excluded (audit §3.4/§4) — a \
             pure whitespace/comment shift must never move the fingerprint"
        );
    }

    #[test]
    fn enum_value_added_does_not_change_fingerprint() {
        let base = r#"
enum 50100 "Probe Kind"
{
    Extensible = true;
    value(0; Open) { }
}
"#;
        let variant = r#"
enum 50100 "Probe Kind"
{
    Extensible = true;
    value(0; Open) { }
    value(1; Closed) { }
}
"#;
        assert_eq!(
            fp(base),
            fp(variant),
            "enum VALUES are not a real resolver read (audit §2.3) — only the \
             enum TYPE's own identity (an ordinary ObjectNode) is fingerprinted"
        );
    }

    #[test]
    fn param_name_only_change_does_not_change_fingerprint() {
        let base = r#"
codeunit 50100 T
{
    procedure Foo(X: Integer)
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo(Y: Integer)
    begin
    end;
}
"#;
        assert_eq!(
            fp(base),
            fp(variant),
            "a parameter's NAME is never part of arg-type dispatch — item 20 \
             hashes only (ty, by_ref) per parameter, never the declared name"
        );
    }

    // ── review fix-wave: isolation tests (deletion-probe verified) ────────
    //
    // The Task 7 review deleted item 20's `write_list` call (raw per-
    // parameter `ty`/`by_ref`) and item 21's `write_bool` call (routine-level
    // `parse_incomplete`) and found ALL 30 prior tests stayed green — every
    // existing param-type-change fixture also happened to move `sig_fp`
    // (item 12) and/or `param_sig_key` (item 19), and no prior fixture
    // isolated a routine's OWN `parse_incomplete` from the file-level one
    // (item 11). The three tests below are deliberately constructed so that
    // ONLY the targeted item differs between base/variant — each was run
    // against a temporarily-neutered `def_surface_fingerprint` (the relevant
    // write call commented out) and confirmed to FAIL before being restored;
    // see the fix-wave section of `task-7-report.md` for the probe output.

    #[test]
    fn param_type_case_only_change_moves_fingerprint_via_raw_param_text() {
        // `sig_fp` (item 12, via `source_param_sig_fp`/`normalize_type_text`)
        // and `param_sig_key` (item 19, `trim().to_ascii_lowercase()`) both
        // fold case away, so a CASE-ONLY change to a parameter's declared
        // type text is invisible to both. Only item 20's raw `(ty, by_ref)`
        // read — straight from `RoutineDecl.params`, never normalized — can
        // catch it. Varying only the subtype identifier's case (`Customer`
        // vs `CUSTOMER`), never the `Record` keyword itself, keeps this a
        // pure case difference with zero parsing-ambiguity risk.
        let base = r#"
codeunit 50100 T
{
    procedure Foo(X: Record Customer)
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Foo(X: Record CUSTOMER)
    begin
    end;
}
"#;
        assert_ne!(
            fp(base),
            fp(variant),
            "a case-only param type-text change must move the fingerprint \
             even though sig_fp/param_sig_key both normalize case away — \
             only item 20's raw (ty, by_ref) read catches this"
        );
    }

    #[test]
    fn routine_level_parse_incomplete_isolated_from_file_level() {
        // `Broken` carries a PERMANENT local body error (a dangling `+`
        // operator with no right operand — a genuine grammar error tree-
        // sitter recovers from locally, unlike an unbalanced `#if`, which
        // was probed and found to swallow the enclosing routine's own
        // recognition entirely, not just flag it). `Broken` is IDENTICAL,
        // byte-for-byte, in both base and variant, so the file-level
        // parse_incomplete (item 11, driven by the file root's `has_error`)
        // stays `true` in BOTH versions via `Broken` alone — held constant.
        // `Target` is clean in base and gets the SAME local-error shape in
        // variant: its header (name/params/return type) is unaffected (the
        // error is confined to its own body), so only `Target`'s own
        // routine-level parse_incomplete (item 21) flips.
        let base = r#"
codeunit 50100 T
{
    procedure Target()
    begin
    end;

    procedure Broken()
    begin
        X := 1 +;
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    procedure Target()
    begin
        X := 1 +;
    end;

    procedure Broken()
    begin
        X := 1 +;
    end;
}
"#;
        assert_ne!(
            fp(base),
            fp(variant),
            "Target's OWN parse_incomplete flipping must move the \
             fingerprint even though the file-level parse_incomplete (item \
             11, via Broken's unchanged permanent error) stays true in both \
             — only item 21's routine-level read catches this"
        );
    }

    #[test]
    fn id_less_object_renamed_changes_fingerprint_via_obj_key_name_arm() {
        // An Interface object has no numeric id (`ObjectDecl.id == None`),
        // so its `ObjectNodeId::key` is `ObjKey::Name(name_lc)` — exercising
        // `write_obj_key`'s `Name` branch (the numbered-object tests above
        // only ever exercise the `Id` branch).
        let base = r#"
interface "My Interface"
{
    procedure Foo();
}
"#;
        let variant = r#"
interface "Renamed Interface"
{
    procedure Foo();
}
"#;
        assert_ne!(
            fp(base),
            fp(variant),
            "renaming an id-less object changes its ObjKey::Name identity \
             (item 1) directly"
        );
    }

    // ── t3 whole-branch review: LSP-surface display-relevant additions ────
    // (items 22/23 — see the module doc's "LSP-surface additions" section)

    #[test]
    fn is_trigger_flip_changes_fingerprint() {
        // Same name, same arity — `RoutineNodeId` (name_lc/enclosing_member_lc/
        // params_count/sig_fp) is IDENTICAL between `procedure OnRun()` and
        // `trigger OnRun()`, and no OTHER existing fingerprint field moves
        // either (access/event_subscribers/publisher_kind/include_sender/
        // return_type/param_sig_key/params/parse_incomplete are all
        // unaffected by a bare kind flip) — so before this fix, flipping a
        // routine between Procedure and Trigger was INVISIBLE to the
        // fingerprint, leaving `src/lsp/handlers.rs`'s `symbol_kind_for`
        // (which reads `RoutineNode::is_trigger` for the CallHierarchyItem's
        // icon/kind) serving a STALE classification across rung 1 (which
        // never rebuilds `graph`) until an unrelated rung-2/3 happened to
        // refresh it.
        let base = r#"
codeunit 50100 T
{
    procedure OnRun()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 T
{
    trigger OnRun()
    begin
    end;
}
"#;
        assert_ne!(
            fp(base),
            fp(variant),
            "a procedure<->trigger kind flip (same name/arity) must move the \
             fingerprint — symbol_kind_for's is_trigger read would otherwise \
             go stale across rung 1"
        );
    }

    #[test]
    fn object_renamed_case_only_changes_fingerprint() {
        // Item 2's existing `name.to_ascii_lowercase()` write folds case
        // away entirely, so a CASE-ONLY rename of a NUMBERED object (its
        // `ObjKey::Id` identity — item 1 — never moves either) was
        // previously invisible to the fingerprint, leaving
        // `src/lsp/handlers.rs`'s `object_name_for` (which reads the graph's
        // RAW-cased `ObjectNode::name` for a CallHierarchyItem's `detail`
        // text) serving a stale display name across rung 1.
        let base = r#"
codeunit 50100 "Sales Helper"
{
    procedure Post()
    begin
    end;
}
"#;
        let variant = r#"
codeunit 50100 "SALES HELPER"
{
    procedure Post()
    begin
    end;
}
"#;
        assert_ne!(
            fp(base),
            fp(variant),
            "a case-only object rename (same numeric id, same lowercased \
             name) must move the fingerprint — object_name_for's raw-cased \
             read would otherwise go stale across rung 1"
        );
    }
}
