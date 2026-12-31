//! Builds a `ProgramGraph` from an `AppSetSnapshot`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use al_syntax::ir::ObjectKind;

use crate::program::abi_ingest::AbiCache;
use crate::program::dep_cache::{DepCache, DepKey, DepNodes};
use crate::program::dep_summary::{BuildParse, DepUnitSummary, summarize_file};
use crate::program::graph::{AbiIngestError, ObjectIndex, ProgramGraph};
use crate::program::node::{AppRef, AppRegistry, ObjectNodeId, RoutineNodeId};
use crate::program::node_extract::{
    AbiParams, Access, ObjectNamespaces, ObjectNode, QueryColumnNode, RoutineNode, extract_nodes,
};
use crate::program::node_set::NodeSet;
use crate::program::profile::BuildProfile;
use crate::program::resolve::decl_surface::{DepMeta, RoutineMeta};
use crate::program::resolve::event::{
    PublisherKind, is_platform_page_event, is_platform_table_event, platform_event_display_name,
};
use crate::program::str_pool::{ShareStrings, SharedStr, StrPool};
use crate::program::topology::DependencyGraph;
use crate::snapshot::{AppSetSnapshot, ParsedUnit, TrustTier, parse_snapshot};

/// Immutable-between-dep-changes layer: everything derived from every
/// NON-primary (dependency) app in the snapshot — object/routine nodes,
/// dependency topology, and friend-app wiring. A future incremental LSP
/// updater's "rung 2" (rebuild only the workspace layer, over an UNCHANGED
/// dep layer — see [`assemble_program_graph`]) reuses one `DepLayer` across
/// many workspace edits without re-parsing or re-extracting a single
/// dependency file (parsing them is the cost this primitive exists to stop
/// paying on every keystroke).
///
/// Built by [`build_dep_layer`]; merged with a freshly-extracted primary
/// [`ParsedUnit`] by [`assemble_program_graph`].
pub struct DepLayer {
    /// ALL apps interned (primary included) — `AppRegistry::intern` order
    /// mirrors `snap.apps` order exactly (Step 1 below), so the `AppRef`
    /// `assemble_program_graph` later resolves the primary app to is
    /// IDENTICAL to what a monolithic build would have assigned it.
    pub apps: AppRegistry,
    /// Real dependency-topology wiring for EVERY app (including the
    /// primary's own outbound edges) — pure manifest data
    /// (`AppUnit::declared_deps`), unaffected by which workspace SOURCE
    /// files changed.
    pub topology: DependencyGraph,
    /// `internalsVisibleTo` friend-app wiring for EVERY app — same
    /// manifest-data stability as `topology`. See
    /// [`ProgramGraph::friends`]'s doc for the field's semantics.
    pub friends: HashMap<AppRef, BTreeSet<AppRef>>,
    /// Object nodes from every NON-primary app (parsed source + ABI-ingested
    /// SymbolOnly deps), already sorted + deduped exactly as the original
    /// monolithic Step 4 — scoped to just this population. Every assembled
    /// `ProgramGraph` shares it as its `NodeSet`'s shared part
    /// (`assemble_program_graph`); it is never cloned.
    pub dep_objects: Arc<Vec<ObjectNode>>,
    /// Routine nodes, same population/ordering/dedup contract as
    /// `dep_objects`.
    pub dep_routines: Arc<Vec<RoutineNode>>,
    /// Per-app dependency-ABI ingest diagnostics — see
    /// [`ProgramGraph::abi_ingest_errors`]'s doc. Always non-primary-scoped:
    /// Step 2b below only ever ingests SymbolOnly (source-less) apps, and
    /// the primary/workspace app is always source-bearing.
    pub abi_ingest_errors: Vec<AbiIngestError>,
    /// The [`DepCache`] entry the three fields above came from. Held so the
    /// entry stays live (the cache keeps only a `Weak`) exactly as long as a
    /// snapshot still uses this layer.
    pub dep_nodes: Arc<DepNodes>,
}

/// Build the [`DepLayer`] from every app in `snap` OTHER than
/// `snap.workspace_app` — the primary/workspace app's own nodes are instead
/// extracted fresh, per call, by [`assemble_program_graph`] (that's the
/// whole point: a workspace-file edit never needs to redo this function's
/// work).
///
/// `parsed` must be the FULL parsed snapshot (`parse_snapshot(snap)`,
/// covering every source-bearing app, workspace included) — this function
/// itself filters out the workspace unit's contribution. `build_program_graph`
/// below wires this for a single one-shot build; a future incremental caller
/// instead reuses one `(parsed dep units, DepLayer)` pair across many
/// `assemble_program_graph` calls, re-parsing only the workspace app.
pub fn build_dep_layer(
    snap: &AppSetSnapshot,
    abi_cache: &AbiCache,
    parsed: &[ParsedUnit],
) -> DepLayer {
    // `LIGHT`: a `Parsed` input keeps no bodies, so its key must not claim
    // them (see `build_dep_layer_cached`'s assert).
    build_dep_layer_cached(
        snap,
        abi_cache,
        DepInput::Parsed(parsed),
        BuildProfile::LIGHT,
        &DepCache::default(),
    )
}

/// Where the dependency layer's per-file summaries come from.
pub(crate) enum DepInput<'a> {
    /// Already-parsed units (every source-bearing unit; the workspace's is
    /// skipped): each dependency file is summarized from its tree. The layer
    /// keeps no bodies. For [`build_dep_layer`] and its callers.
    Parsed(&'a [ParsedUnit]),
    /// A profiled build parse ([`crate::program::dep_summary::parse_for_build`]): its summaries are
    /// consumed, and its dependency bodies (if any) kept in the tier.
    Built(BuildParse),
}

/// [`build_dep_layer`], taking the dependency nodes from `dep_cache` when
/// another root already built the same dependency set (see [`DepKey`]).
/// `input` is read only on a miss, so a caller that already holds the live
/// entry may pass a parse without dependencies.
///
/// A `DepInput::Parsed` input builds a tier without bodies, so it must never
/// be keyed with a `Keep` profile: on a shared cache that tier would be
/// published as a `Keep` entry, and the next `FULL` hit would find no bodies
/// and panic in `ProgramContext::all_units`.
pub(crate) fn build_dep_layer_cached(
    snap: &AppSetSnapshot,
    abi_cache: &AbiCache,
    input: DepInput<'_>,
    profile: BuildProfile,
    dep_cache: &DepCache,
) -> DepLayer {
    debug_assert!(
        !(matches!(input, DepInput::Parsed(_))
            && profile.dependency_bodies == crate::program::profile::DependencyBodies::Keep),
        "a Parsed input keeps no dependency bodies; keying it Keep would publish a body-less Keep tier"
    );
    // Only a `Keep` tier holds trees: an `OnDemand` build hands its parse's
    // trees to its own context first, and its tier shares the `Summary` key.
    assert!(
        !(matches!(&input, DepInput::Built(p) if p.dep_bodies.is_some())
            && profile.dependency_bodies != crate::program::profile::DependencyBodies::Keep),
        "only a Keep tier keeps dependency trees; take them out of the parse first"
    );
    // ── Step 1: intern all app identities (primary included, for AppRef stability) ──
    let mut apps = AppRegistry::default();
    let app_refs: Vec<AppRef> = snap.apps.iter().map(|u| apps.intern(&u.id)).collect();

    let dep_nodes = dep_cache.get_or_build(DepKey::of(snap, profile), || {
        build_dep_nodes(snap, abi_cache, input, &mut apps)
    });

    // ── Step 3 / 3b: wire topology + friends for the WHOLE app set ───────────
    // Both are pure manifest data (declared_deps / internalsVisibleTo), so
    // they belong on the immutable dep layer even though the wiring loops
    // below also touch the primary app's OWN outbound edges/grants.
    let mut topology = wire_dependency_topology(snap, &app_refs);
    // ENG-595: an app whose symbols did not parse is not loaded, as `FreshCoverage::
    // a_package_not_loaded` reads its ledger: an app that sees it cannot know its members.
    for e in &dep_nodes.abi_ingest_errors {
        topology.add_missing_dependency(e.app);
    }
    let friends = wire_friend_authorizations(snap, &app_refs);

    DepLayer {
        apps,
        topology,
        friends,
        dep_objects: Arc::clone(&dep_nodes.objects),
        dep_routines: Arc::clone(&dep_nodes.routines),
        abi_ingest_errors: dep_nodes.abi_ingest_errors.clone(),
        dep_nodes,
    }
}

/// Steps 2, 2b and 4 of [`build_dep_layer_cached`]: the root-independent
/// dependency nodes. `apps` must already hold every app of `snap` (Step 1).
fn build_dep_nodes(
    snap: &AppSetSnapshot,
    abi_cache: &AbiCache,
    input: DepInput<'_>,
    apps: &mut AppRegistry,
) -> DepNodes {
    // ── Step 2: the NON-primary per-file summaries ───────────────────────────
    let (summaries, bodies) = match input {
        DepInput::Parsed(parsed) => {
            // Extraction off trees parsed already: a wall-clock span here (the
            // build-time parse counts it as `deps.extract_cpu_ns`).
            let _s = crate::engine::perf_trace::span("deps", "deps.extract");
            let summaries = parsed
                .iter()
                // primary — extracted fresh per call by `assemble_program_graph`.
                .filter(|unit| unit.app != snap.workspace_app)
                .map(|unit| {
                    // `intern` is idempotent — the `AppRef` assigned in step 1.
                    let app_ref = apps.intern(&unit.app);
                    DepUnitSummary {
                        app: unit.app.clone(),
                        files: unit
                            .files
                            .iter()
                            .map(|pf| {
                                summarize_file(
                                    app_ref,
                                    pf.provenance.tier,
                                    &pf.virtual_path,
                                    &pf.file,
                                )
                            })
                            .collect(),
                    }
                })
                .collect();
            (summaries, None)
        }
        DepInput::Built(parse) => (parse.dep_summaries, parse.dep_bodies.map(Arc::new)),
    };

    // Each summary is consumed: its nodes move into the layer, its
    // `RoutineMeta` into `dep_meta` (in parse order, so a true same-key
    // collision keeps the last one, as `DeclSurface::build` does), and its
    // recovered flag into `recovered`. Nothing summary-shaped survives.
    //
    // Equal strings become one allocation as they arrive (engine-switch
    // S10.2), so every later clone of a tier value shares it. `dep_meta`'s
    // entries are kept in parse order and become a column beside the sorted
    // rows below (S10.3), keeping the map's last-wins rule.
    //
    // Count first, then reserve once (issue #84): growing the lists by
    // doubling, file by file in step 2 and app by app in step 2b, gave the
    // routine buffer up to twice its content in pre-dedup capacity, and each
    // doubling realloc held the old and new blocks live at once. That excess
    // was transient: the step 4 dedup already trimmed the slack before the
    // layer was kept, so the reservation removes the reallocs and their
    // old+new overlap, not a lasting cost. The totals
    // are the source summaries' lengths (already in memory) plus the
    // SymbolOnly ABIs' node counts. Counting loads each ABI through
    // `abi_cache`, which keeps it, so step 2b's ingest hits the cache and
    // loads nothing again.
    let (abi_object_total, abi_routine_total) = snap
        .apps
        .iter()
        .filter(|unit| unit.source.is_none())
        .map(|unit| crate::program::abi_ingest::abi_node_counts(unit, abi_cache))
        .fold((0, 0), |(o, r), (uo, ur)| (o + uo, r + ur));
    let source_files = || summaries.iter().flat_map(|unit| &unit.files);
    // Step 2c's nodes, built here so the reservation counts them: the control
    // add-ins a dependency with source declares only in its symbols (see
    // `source_app_symbol_control_addins`).
    let in_source: std::collections::HashSet<&ObjectNodeId> = source_files()
        .flat_map(|f| f.objects.iter().map(|o| &o.id))
        .collect();
    let symbol_addins: Vec<(Vec<ObjectNode>, Vec<RoutineNode>)> = snap
        .apps
        .iter()
        .filter(|unit| unit.source.is_some() && unit.id != snap.workspace_app)
        .map(|unit| {
            crate::program::abi_ingest::source_app_symbol_control_addins(
                unit,
                apps.intern(&unit.id),
                abi_cache,
                |id| in_source.contains(id),
            )
        })
        .collect();
    let (addin_object_total, addin_routine_total) = symbol_addins
        .iter()
        .fold((0, 0), |(o, r), (uo, ur)| (o + uo.len(), r + ur.len()));
    let object_total = abi_object_total
        + addin_object_total
        + source_files().map(|f| f.objects.len()).sum::<usize>();
    let routine_total = abi_routine_total
        + addin_routine_total
        + source_files().map(|f| f.routines.len()).sum::<usize>();
    let meta_total = source_files().map(|f| f.routine_meta.len()).sum();
    let mut pool = StrPool::default();
    let mut objects: Vec<ObjectNode> = Vec::with_capacity(object_total);
    let mut routines: Vec<RoutineNode> = Vec::with_capacity(routine_total);
    let mut dep_meta: Vec<(RoutineNodeId, RoutineMeta)> = Vec::with_capacity(meta_total);
    let mut recovered: Vec<crate::snapshot::parse::RecoveredFile> = Vec::new();
    // Issue #103: every dependency file is its own source unit, numbered
    // across all apps (one app read twice is two units). The step 4 dedup
    // unions the event facts of every stamped copy (`EventFacts::of_arms`).
    let mut source_unit = 1u32..;
    // Per routine (push order) its source unit (`""`: not a source
    // routine), and per `dep_meta` entry the routine it belongs to
    // (`split_declarations`, engine limits B2 follow-up 3).
    let mut unit_of: Vec<String> = Vec::new();
    let mut meta_routine: Vec<Option<usize>> = Vec::new();
    // The summaries' consumption into the layer (context-server design r4
    // §6.7: the work a declaration pack would remove, with `deps.extract`).
    let consume_span = crate::engine::perf_trace::span("deps", "deps.layer_consume");
    for unit in summaries {
        let method_ids = symbol_method_ids(snap, &unit.app, apps, abi_cache);
        for mut file in unit.files {
            let file_unit = source_unit.next().and_then(std::num::NonZeroU32::new);
            let meta: HashMap<&RoutineNodeId, &RoutineMeta> =
                file.routine_meta.iter().map(|(id, m)| (id, m)).collect();
            for r in &mut file.routines {
                r.source_unit = file_unit;
                r.abi_method_id = source_method_id(&method_ids, r, meta.get(&r.id).copied());
            }
            file.objects.share_strings(&mut pool);
            file.routines.share_strings(&mut pool);
            objects.extend(file.objects);
            // Each routine's source unit, and (when the file's metadata is one entry per routine, in the same order) the
            // routine each metadata entry belongs to (`split_declarations`).
            let unit_id = crate::program::split_decls::unit_id(&unit.app.guid, &file.virtual_path);
            unit_of.resize(routines.len(), String::new());
            if file.routine_meta.len() == file.routines.len() {
                meta_routine.extend((0..file.routines.len()).map(|k| Some(routines.len() + k)));
            } else {
                meta_routine.extend(std::iter::repeat_n(None, file.routine_meta.len()));
            }
            unit_of.extend(std::iter::repeat_n(unit_id, file.routines.len()));
            routines.extend(file.routines);
            dep_meta.extend(file.routine_meta.into_iter().map(|(mut id, mut meta)| {
                id.share_strings(&mut pool);
                meta.share_strings(&mut pool);
                (id, meta)
            }));
            if let Some(r) = file.recovery {
                recovered.push(crate::snapshot::parse::RecoveredFile::new(
                    &unit.app.name,
                    &file.virtual_path,
                    r,
                ));
            }
        }
    }
    drop(consume_span);
    recovered.sort();

    // ── Step 2b: ingest SymbolOnly dep ABI nodes ─────────────────────────────
    // Fills the rest of the capacity reserved before step 2.
    let mut abi_ingest_errors: Vec<AbiIngestError> = Vec::new();
    for unit in &snap.apps {
        if unit.source.is_some() {
            continue;
        }
        let app_ref = apps.intern(&unit.id);
        let result = crate::program::abi_ingest::ingest_abi(unit, app_ref, abi_cache);
        if let Some(message) = result.error {
            // H-3: a read/parse failure on this dep's SymbolReference.json —
            // previously silently swallowed into an indistinguishable-from-
            // genuinely-empty ABI. Ingestion still proceeds (fields default
            // empty), but the failure is now observable.
            abi_ingest_errors.push(AbiIngestError {
                app: app_ref,
                message,
            });
        }
        let (mut abi_objects, mut abi_routines) = (result.objects, result.routines);
        abi_objects.share_strings(&mut pool);
        abi_routines.share_strings(&mut pool);
        objects.extend(abi_objects);
        routines.extend(abi_routines);
    }

    // ── Step 2c: a source dependency's symbol-only control add-ins ───────────
    for (mut addin_objects, mut addin_routines) in symbol_addins {
        addin_objects.share_strings(&mut pool);
        addin_routines.share_strings(&mut pool);
        objects.extend(addin_objects);
        routines.extend(addin_routines);
    }

    // The count-first contract: steps 2, 2b and 2c filled exactly the counted
    // totals, and no list grew past its single reservation. `dep_meta` is
    // reserved exactly too: step 2 extends it with `meta_total` entries.
    debug_assert_eq!(
        (objects.len(), routines.len(), dep_meta.len()),
        (object_total, routine_total, meta_total),
        "steps 2 and 2b must add exactly the counted (objects, routines, meta) totals"
    );
    debug_assert_eq!(
        (objects.capacity(), routines.capacity(), dep_meta.capacity()),
        (object_total, routine_total, meta_total),
        "(objects, routines, meta) must hold exactly the one reservation made before step 2"
    );

    // ── Step 4: sort for determinism, then dedup this (non-primary) population ──
    // Same non-primary app can appear as both a workspace-multi-app source
    // AND an embedded dep (e.g. sibling apps in a multi-app workspace whose
    // compiled .app also lands in .alpackages). extract_nodes would process
    // the source twice, producing duplicate ObjectNode/RoutineNode entries
    // with identical ids. Dedup after sort keeps the first occurrence
    // (arbitrary but stable) — see `dedup_routines_preserving_genuine_overloads`'s
    // doc for why routines need content-aware, not blanket, dedup.
    // Engine limits B2 (wave 2 final review, follow-up 3): one node per
    // declaration of a subscriber whose declarations subscribe differently,
    // its metadata entry renamed with it.
    unit_of.resize(routines.len(), String::new());
    let declarations = split_declarations(&mut routines, &unit_of);
    if !declarations.is_empty() {
        for (entry, ri) in dep_meta.iter_mut().zip(&meta_routine) {
            if let Some(ri) = ri
                && declarations.base_of(&routines[*ri].id).is_some()
            {
                entry.0 = routines[*ri].id.clone();
            }
        }
    }
    objects.sort_by(|a, b| a.id.cmp(&b.id));
    dedup_objects(&mut objects);
    routines.sort_by(|a, b| a.id.cmp(&b.id));
    dedup_routines_preserving_genuine_overloads(&mut routines);
    let routines = Arc::new(routines);

    DepNodes {
        declarations,
        objects: Arc::new(objects),
        dep_meta: Arc::new(DepMeta::build(Arc::clone(&routines), dep_meta)),
        routines,
        abi_ingest_errors,
        recovered,
        bodies,
        lsp: Default::default(),
        lsp_events: Default::default(),
        expression_calls: Default::default(),
    }
}

/// The method ids dependency `app`'s symbols declare
/// (`abi_ingest::symbol_method_ids`), for that app's source routines: the
/// runtime's id a compiled caller invokes them by, which a signature cannot
/// always give (a `Dictionary of [Text, Text]` parameter). Empty when the app
/// has no symbols.
type SymbolMethodIds = HashMap<
    (ObjectNodeId, crate::program::node::SharedStr, usize),
    Vec<crate::program::abi_ingest::SymbolOverload>,
>;

fn symbol_method_ids(
    snap: &AppSetSnapshot,
    app: &crate::snapshot::identity::AppId,
    apps: &mut AppRegistry,
    abi_cache: &AbiCache,
) -> SymbolMethodIds {
    let Some(unit) = snap.apps.iter().find(|u| &u.id == app) else {
        return HashMap::new();
    };
    crate::program::abi_ingest::symbol_method_ids(unit, apps.intern(app), abi_cache)
}

/// Source routine `r`'s method id in its app's symbols (`meta`: its declared
/// parameters). A trigger or member routine has none there.
fn source_method_id(
    ids: &SymbolMethodIds,
    r: &RoutineNode,
    meta: Option<&RoutineMeta>,
) -> Option<i32> {
    if r.is_trigger || r.id.enclosing_member_lc.is_some() {
        return None;
    }
    let overloads = ids.get(&(r.id.object.clone(), r.id.name_lc.clone(), r.id.params_count))?;
    let params: Vec<(bool, Option<&str>)> = meta?
        .params
        .iter()
        .map(|p| (p.by_ref, p.ty.as_deref()))
        .collect();
    crate::program::abi_ingest::symbol_method_id_of(overloads, &params)
}

/// Merge a [`DepLayer`] with a freshly-extracted PRIMARY (workspace)
/// [`ParsedUnit`] into a full [`ProgramGraph`] — the assembly half of the
/// layered split.
///
/// Sorts + dedups only the WORKSPACE nodes (catches any workspace-internal
/// duplicate, e.g. a `#if`/`#else` union-read producing two
/// textually-identical `RoutineDecl`s for the same procedure — see
/// `dedup_routines_preserving_genuine_overloads`'s doc), then layers them
/// over the dep layer's already-sorted-and-deduped part as a `NodeSet`
/// (shared, not copied). No cross-part dedup is needed:
/// `ObjectNodeId`/`RoutineNodeId` are namespaced by `AppRef`, and the
/// primary app's `AppRef` is disjoint from every dependency's, so a
/// dep-layer entry can never collide with a workspace one.
pub fn assemble_program_graph(
    dep: &DepLayer,
    ws_unit: &ParsedUnit,
    snap: &AppSetSnapshot,
) -> ProgramGraph {
    let ws_app_ref = dep
        .apps
        .find(&snap.workspace_app)
        .expect("workspace app must already be interned by build_dep_layer's Step 1");

    // Workspace nodes only; the dependency part is shared, not copied.
    let mut objects: Vec<ObjectNode> = Vec::new();
    let mut routines: Vec<RoutineNode> = Vec::new();
    let mut workspace_rows = crate::program::physical::PhysicalIndex::default();

    use crate::engine::perf_trace as pt;
    let extract_span = pt::span("graph", "graph.extract");
    // Each routine's source unit (`split_decls::unit_id`).
    let mut units: Vec<String> = Vec::new();
    let mut own_symbol_objects = HashSet::new();
    for (unit, pf) in (1u32..).zip(&ws_unit.files) {
        let (o0, r0) = (objects.len(), routines.len());
        extract_nodes(
            ws_app_ref,
            &pf.file,
            pf.provenance.tier,
            &mut objects,
            &mut routines,
        );
        if sets_own_symbols(&pf.text) {
            own_symbol_objects.extend(objects[o0..].iter().map(|o| o.id.clone()));
        }
        // Issue #103: the dedup unions the event facts of stamped copies only.
        for r in &mut routines[r0..] {
            r.source_unit = std::num::NonZeroU32::new(unit);
        }
        units.extend(std::iter::repeat_n(
            crate::program::split_decls::unit_of_parsed(pf),
            routines.len() - r0,
        ));
        // Before the sort + dedup below: one row per occurrence (S2b.3).
        workspace_rows.record_file(&pf.virtual_path, &pf.file, &objects[o0..], &routines[r0..]);
    }
    // Engine limits B2 (wave 2 final review, follow-up 3): a subscriber whose
    // declarations subscribe differently is one node per declaration; the
    // rows (one per occurrence, in push order) name those nodes.
    let mut declarations = split_declarations(&mut routines, &units);
    for (row, r) in workspace_rows.routines.iter_mut().zip(&routines) {
        row.node = r.id.clone();
    }
    declarations.extend(&dep.dep_nodes.declarations);
    workspace_rows.declarations = declarations;

    objects.sort_by(|a, b| a.id.cmp(&b.id));
    dedup_objects(&mut objects);
    routines.sort_by(|a, b| a.id.cmp(&b.id));
    dedup_routines_preserving_genuine_overloads(&mut routines);
    drop(extract_span);

    let index_span = pt::span("graph", "graph.layer_index");
    let mut dep_objects = Arc::clone(&dep.dep_objects);
    let dep_before_bases =
        mark_shared_bases(&dep.topology, &dep.friends, &mut dep_objects, &mut objects);
    let objects = NodeSet::layered(dep_objects, objects);
    let routines = NodeSet::layered(Arc::clone(&dep.dep_routines), routines);
    let obj_index = ObjectIndex::build(&objects);
    drop(index_span);

    let mut graph = ProgramGraph {
        apps: dep.apps.clone(),
        topology: dep.topology.clone(),
        dep_before_bases,
        objects,
        routines,
        obj_index,
        friends: dep.friends.clone(),
        closed_internal_interfaces: HashSet::new(),
        workspace_friendless: snap
            .apps
            .iter()
            .find(|u| u.id == snap.workspace_app)
            .is_some_and(|u| u.internals_visible_to.is_empty()),
        lookup_pages: HashMap::new(),
        no_implicit_with_apps: snap
            .apps
            .iter()
            .filter(|u| u.compilation.no_implicit_with)
            .filter_map(|u| dep.apps.find(&u.id))
            .collect(),
        compiled_symbols: snap
            .apps
            .iter()
            .filter(|u| u.compilation.preproc_symbols_compiled)
            .filter_map(|u| Some((dep.apps.find(&u.id)?, u.compilation.preproc_symbols.clone())))
            .collect(),
        own_symbol_objects,
        // Filled below, once every app's subscribers are in.
        platform_event_subscribed: HashSet::new(),
        abi_ingest_errors: dep.abi_ingest_errors.clone(),
        workspace_rows,
    };
    {
        let _s = pt::span("graph", "graph.lookup_and_internal");
        graph.lookup_pages = source_lookup_pages(&graph);
        graph.closed_internal_interfaces = closed_internal_interfaces(&graph, snap);
    }

    // ── Inject synthetic platform-event publishers ───────────────────────────
    // Binds subscribers to the table's implicit DB-trigger / validate events,
    // which have no publisher routine in source (see below). Must run AFTER
    // the full dep+workspace merge: a subscriber in one app can target a
    // publisher object living in another.
    {
        let _s = pt::span("graph", "graph.platform_publishers");
        inject_platform_event_publishers(&mut graph);
        graph.platform_event_subscribed = platform_event_subscriptions(&graph);
    }

    graph
}

/// A loaded table, page or report that has the name of some extension's base, or its number
/// ([`mark_shared_bases`]).
struct Named {
    id: ObjectNodeId,
    name: SharedStr,
    /// `None`: not known.
    namespace: Option<SharedStr>,
    /// [`ObjectNamespaces::with_the_file`].
    with_the_file: Option<SharedStr>,
    /// Every build declares it `ObsoleteState = Moved` or `Removed`.
    gone: bool,
    /// `Access = Internal`.
    internal: bool,
    /// Its `Access` and `ObsoleteState` are read, and are the same in every build.
    known: bool,
    /// It stands in every build.
    always: bool,
    /// Another build gives it another name.
    renamed: bool,
}

/// ENG-1201: marks each extension whose base's name doesn't say one object
/// ([`ObjectNode::base_name_is_shared`]). This is the one place that decides it, and no reader takes a
/// link between such an extension and a base for certain.
///
/// The name says one object only when one loaded object has it. Namespaces, `using` lines, and what the
/// extension's app sees choose none of several. The one exception is [`surely_live`]. A package that
/// isn't loaded changes nothing: the one object of the name is then taken for the base, as before.
///
/// Returns [`ProgramGraph::dep_before_bases`].
fn mark_shared_bases(
    topology: &DependencyGraph,
    friends: &HashMap<AppRef, BTreeSet<AppRef>>,
    dep: &mut Arc<Vec<ObjectNode>>,
    own: &mut [ObjectNode],
) -> Option<(Arc<Vec<ObjectNode>>, u64)> {
    use al_syntax::IdentifierFoldExt;
    let bases_of = |o: &ObjectNode| -> Vec<(ObjectKind, String)> {
        match (o.id.kind, o.id.kind.extension_base_kind()) {
            (
                ObjectKind::TableExtension
                | ObjectKind::PageExtension
                | ObjectKind::ReportExtension,
                Some(kind),
            ) => o.bases().map(|b| (kind, b.fold_identifier())).collect(),
            _ => Vec::new(),
        }
    };
    let mut named: HashMap<(ObjectKind, String), Vec<Named>> = (dep.iter().chain(&*own))
        .flat_map(bases_of)
        .map(|base| (base, Vec::new()))
        .collect();
    // ENG-1343: a base written in digits may be the object of that number.
    let number_of = |o: &ObjectNode| match bases_of(o).as_slice() {
        [(kind, base)] => Some((*kind, base.parse::<i64>().ok()?)),
        _ => None,
    };
    let mut numbered: HashMap<(ObjectKind, i64), Vec<Named>> = (dep.iter().chain(&*own))
        .filter_map(number_of)
        .map(|base| (base, Vec::new()))
        .collect();
    for o in dep.iter().chain(&*own) {
        if !matches!(
            o.id.kind,
            ObjectKind::Table | ObjectKind::Page | ObjectKind::Report
        ) {
            continue;
        }
        let facts = o.namespaces.as_deref();
        let varies = facts.is_some_and(|n| n.seen_in_some_builds);
        let row = || Named {
            id: o.id.clone(),
            name: o.name.clone(),
            // A file with errors may have lost its `namespace` line.
            namespace: facts
                .map_or(Some("".into()), |n| n.own.clone())
                .filter(|_| !o.parse_incomplete),
            with_the_file: facts
                .and_then(|n| n.with_the_file.clone())
                .filter(|_| !o.parse_incomplete),
            gone: o.obsolete_gone && !varies,
            internal: (o.internal || o.symbol_internal) && !varies,
            // A symbol file's `ObsoleteState` is not read.
            known: !varies && o.tier != TrustTier::SymbolOnly,
            always: o.presence.is_empty(),
            renamed: facts.is_some_and(|n| !n.other_names.is_empty()),
        };
        for name in o.names() {
            if let Some(list) = named.get_mut(&(o.id.kind, name.fold_identifier())) {
                list.push(row());
            }
        }
        let by_number = o.declared_id.map(|n| (o.id.kind, n));
        if let Some(list) = by_number.and_then(|n| numbered.get_mut(&n)) {
            list.push(row());
        }
    }
    let one_object = |app: AppRef, all: &[Named]| match all {
        [] => true,
        [one] => {
            let may_name = one.id.app == app
                || !one.internal
                || (friends.get(&one.id.app)).is_some_and(|f| f.contains(&app));
            !one.renamed && may_name
        }
        _ => surely_live(topology.direct_of(app), app, all),
    };
    // The objects that `o` may extend, when the name doesn't say which; else none.
    let rivals = |o: &ObjectNode| -> Vec<&Named> {
        let bases = bases_of(o);
        let lists = || bases.iter().filter_map(|b| named.get(b));
        // `#if` copies that write one base in two ways, which mean two objects in any case: a name in
        // two namespaces, or digits that are a number in one copy and a name in the other.
        let two_objects = o.extends_target.is_none() && bases.len() == 1;
        if !two_objects && lists().all(|all| one_object(o.id.app, all)) {
            return Vec::new();
        }
        let by_number = number_of(o).and_then(|n| numbered.get(&n));
        let mut seen = HashSet::new();
        (lists().chain(by_number).flatten())
            .filter(|n| seen.insert(&n.id))
            .collect()
    };
    let mark = |o: &mut ObjectNode| {
        let rivals = rivals(o);
        if rivals.is_empty() {
            return;
        }
        o.extends_some_builds.extend(o.extends_target.take());
        // A reader finds the extension by a base's own name, which may be another build's here.
        for r in &rivals {
            let known = &mut o.extends_some_builds;
            if !known.iter().any(|b| b.eq_fold_identifier(&r.name)) {
                known.push(r.name.clone());
            }
        }
        let facts = o
            .namespaces
            .get_or_insert_with(|| Box::new(ObjectNamespaces::global()));
        facts.rivals = rivals.iter().map(|r| r.id.clone()).collect();
    };
    own.iter_mut().for_each(mark);
    // The dependencies' nodes are shared with other graphs: copied only when one of them changes.
    let mut changes = std::hash::DefaultHasher::new();
    let mut changed = false;
    for (i, o) in dep.iter().enumerate() {
        for r in rivals(o) {
            changed = true;
            std::hash::Hash::hash(&(i, &r.id, &*r.name), &mut changes);
        }
    }
    if !changed {
        return None;
    }
    let before = Arc::clone(dep);
    Arc::make_mut(dep).iter_mut().for_each(mark);
    Some((before, std::hash::Hasher::finish(&changes)))
}

/// Whether, of several objects of one name, the only live one is surely the base of an extension in
/// `app`: every other one is gone (`ObsoleteState = Moved` or `Removed`) and stood in its namespace, and
/// `app` surely sees the live one. Microsoft moved tables such as "No. Series" from Base Application to
/// Business Foundation this way. `direct`: the dependencies `app` declares; what one of them passes on
/// is not counted.
fn surely_live(direct: &[AppRef], app: AppRef, all: &[Named]) -> bool {
    use al_syntax::IdentifierFoldExt;
    let mut live = all.iter().filter(|n| !n.gone);
    let (Some(one), None) = (live.next(), live.next()) else {
        return false;
    };
    let near = one.id.app == app || (direct.contains(&one.id.app) && !one.internal);
    // A build without the gone object has the live one alone.
    let same_place = |n: &Named| {
        let stood = n.namespace.as_ref().or(n.with_the_file.as_ref());
        (stood.zip(one.namespace.as_ref())).is_some_and(|(a, b)| a.eq_fold_identifier(b))
    };
    near && one.known && one.always && all.iter().all(|n| !n.renamed && same_place(n))
}

/// ENG-691: the publisher routines of the events [`crate::program::resolve::member_catalog::
/// PLATFORM_EVENT_EDGES`] raises that some loaded app subscribes to: a subscriber's publisher
/// object resolved from its own app (fail-closed, as [`inject_platform_event_publishers`] and
/// the subscription wiring resolve it), a codeunit the table names, and the publisher routines
/// of the event's name there. The exact binding (arity, builds, skip flags) is the event flow's
/// (`resolver::emit_event_flow_edges`); this only gates the builtin's edge, so a call to an
/// event no app subscribes to keeps its one catalog edge (and every histogram its count).
pub(crate) fn platform_event_subscriptions(graph: &ProgramGraph) -> HashSet<RoutineNodeId> {
    use crate::program::resolve::member_catalog::{PLATFORM_EVENT_EDGES, is_platform_edge_event};
    let mut out = HashSet::new();
    for sub in &graph.routines {
        for args in &sub.event_subscribers {
            if args.publisher_object_type != "codeunit" || !is_platform_edge_event(&args.event_name)
            {
                continue;
            }
            let Some(pub_obj) = crate::program::resolve::index::resolve_subscription_publisher(
                graph,
                sub.id.object.app,
                args,
            ) else {
                continue;
            };
            if !PLATFORM_EVENT_EDGES
                .iter()
                .any(|(_, n, _)| pub_obj.id.key == crate::program::node::ObjKey::Id(*n))
            {
                continue;
            }
            out.extend(
                graph
                    .routines
                    .run_by(|r| {
                        r.id.object
                            .cmp(&pub_obj.id)
                            .then_with(|| r.id.name_lc.cmp(&args.event_name))
                    })
                    .filter(|r| r.publisher_kind.is_some())
                    .map(|r| r.id.clone()),
            );
        }
    }
    out
}

/// As [`build_program_graph`], but takes an ALREADY-parsed snapshot — kills
/// the production double-parse T3 Task 3 measured (`resolve::full::
/// build_context` used to call `build_program_graph` [parses internally]
/// AND run its OWN standalone `parse_snapshot` for the resolver's body-walk).
/// Locates the primary/workspace [`ParsedUnit`] in `parsed` (or synthesizes
/// an empty one if the workspace app genuinely has no source — e.g. a
/// symbol-only "workspace", which never occurs in practice but is handled
/// rather than panicking), builds the dep layer, and assembles.
pub fn build_program_graph_from_parsed(
    snap: &AppSetSnapshot,
    abi_cache: &AbiCache,
    parsed: &[ParsedUnit],
) -> ProgramGraph {
    let dep = build_dep_layer(snap, abi_cache, parsed);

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

    assemble_program_graph(&dep, ws_unit, snap)
}

/// Assemble a `ProgramGraph` from a fully-resolved `AppSetSnapshot` — thin
/// wrapper: parse once, then delegate to the layered split
/// (`build_dep_layer` plus `assemble_program_graph`) via
/// [`build_program_graph_from_parsed`]. Kept as the PUBLIC,
/// source-compatible entry point every existing caller (aldump,
/// `engine/l4`/`l5`/`gate`, tests) already uses unchanged; `resolve::full::
/// build_context` instead inlines `build_dep_layer` + `assemble_program_graph`
/// itself (T3 Task 8) so it can keep the `DepLayer` for reuse (previously,
/// through T3 Task 5, it called `build_program_graph_from_parsed` directly so
/// the whole `ProgramContext` build parsed the snapshot only ONCE — that part
/// is unchanged, only the dep-layer's lifetime is).
pub fn build_program_graph(snap: &AppSetSnapshot, abi_cache: &AbiCache) -> ProgramGraph {
    let parsed = parse_snapshot(snap);
    build_program_graph_from_parsed(snap, abi_cache, &parsed)
}

/// Wire the real dependency topology from each unit's `declared_deps`
/// (GUID-match preferred; name+version fallback; a dep absent from the
/// snapshot gets no edge, and its app's closure is not complete). Shared by
/// [`build_dep_layer`] — pure manifest data, unaffected by which workspace
/// source files changed.
fn wire_dependency_topology(snap: &AppSetSnapshot, app_refs: &[AppRef]) -> DependencyGraph {
    let mut topology = DependencyGraph::default();
    let mut too_old: Vec<(AppRef, AppRef)> = Vec::new();

    for (i, unit) in snap.apps.iter().enumerate() {
        let from_ref = app_refs[i];
        for dep in &unit.declared_deps {
            // Match the dep to a snapshot app: GUID is globally unique and tried
            // first; fall through to name (case-insensitive) + version when no
            // GUID match (e.g. a snapshot unit whose manifest GUID was unavailable).
            //
            // H-2 note (Tier-1 remediation, Task T1.2): `snap.apps` is now
            // GUID-deduped upstream — `dependencies::load_all_apps` collapses
            // every physically-discovered `.app` to at most one survivor per
            // non-empty GUID (the highest available version) BEFORE the
            // snapshot is built (see `SnapshotBuilder::build_with_diagnostics`
            // and `dependencies::dedup_by_guid_keep_highest_version`'s doc).
            // So `.find(...)` below can match at most one candidate per GUID —
            // the prior "first match in a version-lexicographic-sorted list"
            // stale-wins hazard is closed at the source. A surviving version
            // below `dep.version` (the MinVersion this edge requires) keeps the
            // edge (the closure stays as it was), but the app's closure is not
            // complete: the required version may add what the loaded one lacks
            // (ENG-492 sol r2).
            let by_guid = (!dep.app_id.is_empty())
                .then(|| {
                    snap.apps
                        .iter()
                        .zip(app_refs.iter())
                        // GUIDs compare without case: a manifest may spell a dependency's GUID in
                        // another case than the package's own (ENG-491, sol r1 #1).
                        .find(|(u, _)| {
                            !u.id.guid.is_empty() && u.id.guid.eq_ignore_ascii_case(&dep.app_id)
                        })
                })
                .flatten();
            let dep_match = by_guid.or_else(|| {
                snap.apps.iter().zip(app_refs.iter()).find(|(u, _)| {
                    u.id.name.eq_ignore_ascii_case(&dep.name) && u.id.version == dep.version
                })
            });

            if let Some((dep_unit, dep_ref)) = dep_match {
                topology.add_dependency(from_ref, *dep_ref);
                if crate::dependencies::version_below(&dep_unit.id.version, &dep.version) {
                    topology.add_missing_dependency(from_ref);
                    too_old.push((from_ref, *dep_ref));
                }
            } else {
                // Not in the snapshot: no edge (open-world), but the closure is not complete.
                topology.add_missing_dependency(from_ref);
            }
        }
    }

    // ENG-584 (sol r3): a too-old app is not complete itself either. Another app that needs only
    // the loaded version also runs against the newer one. Only a requirement in the workspace's
    // closure counts: a leftover package nothing needs decides no version.
    if let Some(ws) = snap.apps.iter().position(|u| u.id == snap.workspace_app) {
        let needed = topology.closure(app_refs[ws]);
        for (from, dep) in too_old {
            if needed.contains(&from) {
                topology.add_too_old(dep);
            }
        }
    }

    topology
}

/// Wire `internalsVisibleTo` friend-app authorizations. AL: a member declared
/// `internal` is visible within its declaring app AND to any app the
/// declaring app's manifest lists in `<InternalsVisibleTo>` (a "friend" app)
/// — one-directional per the app EXPOSING the internals, never the reverse.
/// The returned map is keyed by the exposing app's `AppRef` so
/// `resolver.rs`'s `Access::Internal` visibility rule can do an O(1)
/// `friends.get(&declaring_app).is_some_and(|f| f.contains(&caller_app))`
/// check alongside the existing same-app check (Task 1.5). Shared by
/// [`build_dep_layer`] — pure manifest data, unaffected by which workspace
/// source files changed.
fn wire_friend_authorizations(
    snap: &AppSetSnapshot,
    app_refs: &[AppRef],
) -> HashMap<AppRef, BTreeSet<AppRef>> {
    let mut friends: HashMap<AppRef, BTreeSet<AppRef>> = HashMap::new();
    for (i, unit) in snap.apps.iter().enumerate() {
        let exposing_ref = app_refs[i];
        for friend in &unit.internals_visible_to {
            if let Some(f) = loaded_friend(snap, friend) {
                friends.entry(exposing_ref).or_default().insert(app_refs[f]);
            }
            // Friends not present in the snapshot are silently skipped (open-world).
        }
    }
    friends
}

/// ENG-753: the apps (lower-case guids) whose `internalsVisibleTo` lets some
/// other app call their `internal` members, loaded or not: the friend is
/// usually absent (an app's Test app), so an entry naming no loaded app
/// grants (open world). An entry with no id names no app, and one whose id
/// is a loaded app grants only with that app's publisher, as alc does
/// ([`loaded_friend`]). An entry naming the app itself grants no other app.
pub(crate) fn apps_granting_internals(snap: &AppSetSnapshot) -> BTreeSet<String> {
    snap.apps
        .iter()
        .filter(|u| {
            u.internals_visible_to.iter().any(|f| {
                !f.app_id.is_empty()
                    && !u.id.guid.eq_ignore_ascii_case(&f.app_id)
                    && (loaded_friend(snap, f).is_some()
                        || !snap
                            .apps
                            .iter()
                            .any(|a| a.id.guid.eq_ignore_ascii_case(&f.app_id)))
            })
        })
        .map(|u| u.id.guid.to_ascii_lowercase())
        .collect()
}

/// The index in `snap.apps` of the loaded app a friend entry names, or `None`
/// when no loaded app matches. alc 18.0.41 grants a friend when the entry's
/// id and publisher match the app, both ignoring case; the name is not read
/// (ENG-163, Fable r17; probe `tools-notes/eng163/r17-friend-probe.sh`: a
/// wrong name still grants, a wrong publisher or id is AL0161). An entry
/// with no id names no app (alc rejects one, AL1040/AL1057).
pub(crate) fn loaded_friend(
    snap: &AppSetSnapshot,
    friend: &crate::app_package::FriendApp,
) -> Option<usize> {
    if friend.app_id.is_empty() {
        return None;
    }
    snap.apps.iter().position(|u| {
        u.id.guid.eq_ignore_ascii_case(&friend.app_id)
            && u.id.publisher.eq_ignore_ascii_case(&friend.publisher)
    })
}

/// ENG-651: whether a file sets symbols itself (`#define`/`#undef`, any case, as the lowerer
/// reads it). A word in a comment counts too; that only makes the answer more careful.
pub(crate) fn sets_own_symbols(text: &str) -> bool {
    text.as_bytes()
        .windows(7)
        .any(|w| w.eq_ignore_ascii_case(b"#define") || w[..6].eq_ignore_ascii_case(b"#undef"))
}

/// [`ProgramGraph::lookup_pages`]: every table with source, in any app, with
/// the `LookupPageId` values it and the loaded table extensions of it declare
/// (`ObjectNode::lookup_pages`). An extension whose base table does not
/// resolve to a table with source adds nothing. A dependency's table counts
/// as the workspace's does: in real code a zero-id `Page.Run` on
/// Base Application's `Service Document Log` (`LookupPageID = "Service
/// Document Log"`) was an unresolved dynamic run.
fn source_lookup_pages(graph: &ProgramGraph) -> HashMap<ObjectNodeId, Vec<String>> {
    let pages =
        |o: &ObjectNode| -> Vec<String> { o.lookup_pages.iter().map(|p| p.to_string()).collect() };
    let mut out: HashMap<ObjectNodeId, Vec<String>> = graph
        .objects
        .iter()
        .filter(|o| o.id.kind == ObjectKind::Table && o.tier != TrustTier::SymbolOnly)
        .map(|o| (o.id.clone(), pages(o)))
        .collect();
    for ext in graph
        .objects
        .iter()
        .filter(|o| o.id.kind == ObjectKind::TableExtension && o.tier != TrustTier::SymbolOnly)
    {
        // ENG-193 (sol r1): a base name several visible apps declare does not
        // resolve to one table; the extension's lookup page may then serve any
        // of them, so it is attached to each (as the impact graph attaches the
        // extension itself). So it is to each base only some builds have (ENG-1186).
        // But not where the base can't be told (ENG-1201): the run then has a page that isn't known
        // (`full::lookup_page_unsure`).
        if ext.base_name_is_shared() {
            continue;
        }
        for base in graph.bases_of(ext) {
            if let Some(found) = out.get_mut(&base.id) {
                found.extend(pages(ext));
            }
        }
    }
    out
}

/// G28: the interfaces declared `Access = Internal` whose every implementer is
/// loaded, in any app with source. Only the declaring app and its
/// `internalsVisibleTo` friends can name an internal interface, so once every
/// friend that app's manifest declares is a loaded app, no app outside the
/// program can implement it. An app with a friend not loaded closes none
/// (open-world). A dependency's interface closes too: one whose
/// friends are all loaded was dispatched open-world.
fn closed_internal_interfaces(
    graph: &ProgramGraph,
    snap: &AppSetSnapshot,
) -> HashSet<ObjectNodeId> {
    let closed_apps: HashSet<AppRef> = snap
        .apps
        .iter()
        .filter(|u| u.source.is_some() || u.id == snap.workspace_app)
        .filter(|u| {
            u.internals_visible_to
                .iter()
                .all(|f| loaded_friend(snap, f).is_some())
        })
        .filter_map(|u| graph.apps.find(&u.id))
        .collect();
    let mut closed: HashSet<ObjectNodeId> = graph
        .objects
        .iter()
        .filter(|o| o.id.kind == ObjectKind::Interface && o.internal)
        .filter(|o| closed_apps.contains(&o.id.app))
        .map(|o| o.id.clone())
        .collect();
    // ENG-142 (review, Fable): a PUBLIC interface may extend an internal one
    // (alc 18.0.41 compiles it, probe /work/.al-sem/probes/eng142-internal), and
    // any app can implement the public one, so an implementer outside the
    // program reaches the base. An interface is closed only while every
    // interface derived from it is closed too.
    let derived: Vec<(&ObjectNodeId, Vec<ObjectNodeId>)> = graph
        .objects
        .iter()
        .filter(|o| o.id.kind == ObjectKind::Interface && !o.interface_bases.is_empty())
        .map(|d| {
            let bases = d
                .interface_bases
                .iter()
                // Every interface the base may name (ENG-152, `bind_interface`:
                // a non-unique name keeps them all; review, Fable: a dropped base
                // stayed closed).
                .flat_map(|b| graph.bind_interface(d.id.app, b).ids().to_vec())
                .collect();
            (&d.id, bases)
        })
        .collect();
    loop {
        let open: Vec<ObjectNodeId> = derived
            .iter()
            .filter(|(d, _)| !closed.contains(*d))
            .flat_map(|(_, bases)| bases.iter())
            .filter(|b| closed.contains(*b))
            .cloned()
            .collect();
        if open.is_empty() {
            break closed;
        }
        for b in &open {
            closed.remove(b);
        }
    }
}

/// Synthetic platform-publisher arity: a generous upper bound so the resolve
/// index's `params_count >= sub_params` candidate filter admits every real
/// subscriber. Platform events top out at ~3 params and are never overloaded,
/// so the exact value only needs to dominate any subscriber's arity.
const PLATFORM_EVENT_PUBLISHER_ARITY: usize = 8;

/// Inject synthetic [`PublisherKind::Platform`] publisher routines for the
/// platform-generated TABLE events (`OnAfter*Event` / `OnBefore*Event` + field
/// validate) that a subscriber targets but which have NO publisher routine in
/// source.
///
/// Without these, a `[EventSubscriber(ObjectType::Table, Database::X,
/// 'OnAfterDeleteEvent', …)]` resolves to no publisher (the resolve index needs
/// a `publisher_kind`-bearing routine), so its integration edge — "this
/// subscriber fires when X is deleted", the charter's data-is-control-flow
/// wiring — is silently lost. On real BC apps this orphans ~27% of subscribers.
///
/// One synthetic per distinct `(table, event_name)`; field-level (`element`)
/// granularity is intentionally collapsed so the index's `(object, name)`
/// candidate model resolves each to exactly one publisher (per-field precision
/// is a later refinement). Events already served by a real publisher routine on
/// the table are skipped — a synthetic never shadows source.
pub(crate) fn inject_platform_event_publishers(graph: &mut ProgramGraph) {
    let mut synth: Vec<RoutineNode> = Vec::new();
    let mut seen: std::collections::HashSet<RoutineNodeId> = std::collections::HashSet::new();

    for sub in &graph.routines {
        for args in &sub.event_subscribers {
            // Recognize the platform TABLE and PAGE events (implicit DB triggers /
            // field validate / page lifecycle / record / action) that have no
            // publisher routine in source. Everything else resolves through the
            // normal `[IntegrationEvent]` publisher path.
            let is_platform = match args.publisher_object_type.as_str() {
                "table" => is_platform_table_event(&args.event_name),
                "page" => is_platform_page_event(&args.event_name),
                _ => false,
            };
            if !is_platform {
                continue;
            }
            // Resolve the publisher object from the subscriber's app (fail-closed),
            // by name or number, as the subscriber wiring does.
            let Some(pub_obj) = crate::program::resolve::index::resolve_subscription_publisher(
                graph,
                sub.id.object.app,
                args,
            ) else {
                continue;
            };
            let synth_id = RoutineNodeId {
                object: pub_obj.id.clone(),
                // The subscriber's own (pooled) text: a clone, not a copy.
                name_lc: args.event_name.clone(),
                enclosing_member_lc: None,
                params_count: PLATFORM_EVENT_PUBLISHER_ARITY,
                sig_fp: 0,
                request_page: false,
            };
            if !seen.insert(synth_id.clone()) {
                continue; // already injected for this (table, event)
            }
            // Never shadow a real source publisher of the same name on the table.
            // `graph.routines` is sorted by `RoutineNodeId`, whose order starts
            // with `(object, name_lc)`: the routines of that pair are one run
            // (two binary searches), not a scan of every routine per subscriber.
            let has_real_publisher = graph
                .routines
                .run_by(|r| {
                    r.id.object
                        .cmp(&pub_obj.id)
                        .then_with(|| r.id.name_lc.cmp(&args.event_name))
                })
                .any(|r| r.publisher_kind.is_some());
            if has_real_publisher {
                continue;
            }
            synth.push(RoutineNode {
                id: synth_id,
                name: platform_event_display_name(&args.event_name).into(),
                is_trigger: false,
                access: Access::Public,
                tier: pub_obj.tier,
                event_subscribers: vec![],
                subscriber_instance_manual: false,
                publisher_kind: Some(PublisherKind::Platform),
                // No real `[IntegrationEvent]` attribute to read (this
                // publisher is synthesized, not parsed) — and platform
                // DB-trigger/lifecycle events never legally prepend a Sender
                // anyway, so `None` correctly yields no `+1` tolerance via
                // `event::subscriber_arity_bound`.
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
                // Synthesized, not ingested from any `SymbolReference.json`
                // — no ABI parameter metadata exists to retain.
                abi_params: AbiParams::Missing,
                abi_method_id: None,
            });
        }
    }

    if synth.is_empty() {
        return;
    }
    graph.routines.extend(synth);
    graph.routines.sort_by(|a, b| a.id.cmp(&b.id));
}

/// Collapse a SORTED `objects` vec's runs of equal id to the first entry
/// (arbitrary but stable). Two whole-object `#if` arms give two entries with
/// one id, so the closed-enum fact (#264) merges: `closed_enum` is the AND of
/// every copy (a closed arm never survives an extensible one) and
/// `enum_impls` their union, cleared when the AND is `false` so it stays
/// empty unless closed. A table's `fields` are unioned too: an arm that
/// declares a field with another type keeps both entries, so
/// `ResolveIndex::field_in_table` declines the name instead of taking the
/// first arm's type (identical copies add nothing). The object-context facts
/// `source_table` (with its temporary marker), `table_no` and `extends_target`
/// are cleared when the copies disagree (#264 N2-1): keeping the first arm's
/// would type the implicit `Rec` of every arm by one build. The bases of copies that extend
/// different ones go to `extends_some_builds` (ENG-1186). A page whose copies
/// disagree on `source_table` has it not known (`source_table_unknown`, ENG-595),
/// as has one whose copy has it not known. ENG-652: the survivor's `presence` is judged
/// over the whole run at once ([`survivor_context`]): pairwise merging cannot tell three
/// copies that cover every build from three that do not.
fn dedup_objects(objects: &mut Vec<ObjectNode>) {
    use crate::program::node_extract::{is_a_number, object_ref_pair_conflicts};
    use al_syntax::IdentifierFoldExt;
    let mut start = 0;
    while start < objects.len() {
        let end = start
            + objects[start..]
                .iter()
                .take_while(|o| o.id == objects[start].id)
                .count();
        if end - start > 1 {
            let copies: Vec<&[(String, bool)]> =
                objects[start..end].iter().map(|o| &*o.presence).collect();
            objects[start].presence = survivor_context(&copies);
        }
        start = end;
    }
    let refs_disagree = |a: &Option<crate::program::node_extract::ObjectRef>,
                         a_temp: bool,
                         b: &Option<crate::program::node_extract::ObjectRef>,
                         b_temp: bool| match (a, b) {
        (None, None) => false,
        (Some(x), Some(y)) => object_ref_pair_conflicts(&(x.clone(), a_temp), &(y.clone(), b_temp)),
        _ => true,
    };
    objects.dedup_by(|dup, kept| {
        if dup.id != kept.id {
            return false;
        }
        if refs_disagree(
            &kept.source_table,
            kept.source_table_temporary,
            &dup.source_table,
            dup.source_table_temporary,
        ) {
            kept.source_table = None;
            kept.source_table_temporary = false;
            // ENG-595 (reviews r1): a page's table is then not known, not absent.
            if kept.id.kind == al_syntax::ir::ObjectKind::Page {
                kept.source_table_unknown = true;
            }
        }
        kept.source_table_unknown |= dup.source_table_unknown;
        if refs_disagree(&kept.table_no, false, &dup.table_no, false) {
            kept.table_no = None;
        }
        let extends_lc = |o: &ObjectNode| o.extends_target.as_ref().map(|t| t.fold_identifier());
        // ENG-1186: the bases themselves are kept, each as one that only some builds have. A name in
        // two namespaces is two objects. With a namespace in one copy only, it is read as one object,
        // but for digits: they are a number there, and a name in the other (ENG-1343).
        let written = |o: &ObjectNode| o.namespaces.as_ref()?.extends.clone();
        let two_bases = match (written(kept), written(dup)) {
            (Some(a), Some(b)) => !a.eq_fold_identifier(&b),
            (None, None) => false,
            _ => kept.extends_target.as_deref().is_some_and(is_a_number),
        };
        if !kept.extends_some_builds.is_empty()
            || !dup.extends_some_builds.is_empty()
            || extends_lc(kept) != extends_lc(dup)
            || two_bases
        {
            let bases = kept.extends_target.take().into_iter();
            let others = std::mem::take(&mut dup.extends_some_builds);
            for base in bases.chain(dup.extends_target.take()).chain(others) {
                let known = &mut kept.extends_some_builds;
                if !known.iter().any(|b| b.eq_fold_identifier(&base)) {
                    known.push(base);
                }
            }
        }
        // ENG-1201: another build's copy may have another name, be internal, or be gone.
        let hidden = |o: &ObjectNode| (o.obsolete_gone, o.internal);
        let varies = hidden(kept) != hidden(dup);
        let other_names: Vec<SharedStr> = (dup.names())
            .filter(|n| !kept.names().any(|k| k.eq_fold_identifier(n)))
            .cloned()
            .collect();
        if varies || !other_names.is_empty() || kept.namespaces != dup.namespaces {
            let global = || Box::new(ObjectNamespaces::global());
            let b = dup.namespaces.take().unwrap_or_else(global);
            let a = kept.namespaces.get_or_insert_with(global);
            a.seen_in_some_builds |= varies || b.seen_in_some_builds;
            a.own = a.own.take().filter(|own| b.own.as_ref() == Some(own));
            a.with_the_file =
                (a.with_the_file.take()).filter(|n| b.with_the_file.as_ref() == Some(n));
            a.extends = a.extends.take().or(b.extends);
            a.other_names.extend(other_names);
        }
        // ENG-625: whole-object copies sit in `#if` arms, so the lowerer marks every field of
        // each one `conditional` (ENG-163); a field one copy lacks is marked already.
        for field in std::mem::take(&mut dup.fields) {
            if !kept.fields.contains(&field) {
                kept.fields.push(field);
            }
        }
        // ENG-142 (review, sol): what any copy implements or extends, since a
        // dispatch through either arm's interface may reach the object. The
        // first copy alone lost the later arms' interfaces (and their edges).
        for name in std::mem::take(&mut dup.implements) {
            if !kept.implements.contains(&name) {
                kept.implements.push(name);
            }
        }
        for name in std::mem::take(&mut dup.interface_bases) {
            if !kept.interface_bases.contains(&name) {
                kept.interface_bases.push(name);
            }
        }
        // ENG-682 (reviews): a column that one copy lacks is `conditional`. The lowerer marks
        // those of `#if` copies; two plain copies may sit in two files.
        let same = |a: &QueryColumnNode, b: &QueryColumnNode| {
            (&a.name_lc, &a.source_table, &a.field_lc) == (&b.name_lc, &b.source_table, &b.field_lc)
        };
        let mut added = std::mem::take(&mut dup.query_columns);
        for column in &mut kept.query_columns {
            let twin = added.iter().position(|c| same(c, column));
            column.conditional |= twin.is_none_or(|i| added.remove(i).conditional);
        }
        kept.query_columns.extend(added.into_iter().map(|mut c| {
            c.conditional = true;
            c
        }));
        // Two files may hold the copies.
        kept.parse_incomplete |= dup.parse_incomplete;
        kept.closed_enum &= dup.closed_enum;
        // ENG-142 (review, sol r2): internal only when every copy is: a copy
        // that is public in some build can be named, and implemented, by any app
        // (G28 reads this to close an interface).
        kept.internal &= dup.internal;
        if kept.closed_enum {
            for entry in std::mem::take(&mut dup.enum_impls) {
                if !kept.enum_impls.contains(&entry) {
                    kept.enum_impls.push(entry);
                }
            }
        } else {
            kept.enum_impls.clear();
        }
        // A page blocks a user's operation only when every copy declares it;
        // every copy's `Editable(…)` setters count.
        kept.page_ui.merge(&dup.page_ui);
        // Engine limits B2 (wave 2 final review): the copies are alternative
        // builds (two `#if` arms, or two files), so the dataset is what any
        // of them may run.
        kept.dataset.merge(std::mem::take(&mut dup.dataset));
        // ENG-493 (sol r2): a protected var whose type differs between the copies, or that one
        // copy lacks, has no type one build can be told by: no type (every reader refuses), as
        // `node_extract` does for two `#if` arms inside one object.
        let mut dup_vars = std::mem::take(&mut dup.protected_vars);
        for (name, ty) in &mut kept.protected_vars {
            match dup_vars.iter().position(|(n, _)| n == name) {
                Some(i) => {
                    let (_, other) = dup_vars.swap_remove(i);
                    if !crate::program::node_extract::same_type_text(ty, &other) {
                        *ty = "".into();
                    }
                }
                None => *ty = "".into(),
            }
        }
        kept.protected_vars
            .extend(dup_vars.into_iter().map(|(name, _)| (name, "".into())));
        true
    });
}

/// The build context of the survivor of collapsed copies `copies` (the same declaration in
/// several `#if` arms): the entries every copy shares, plus, when the copies' other entries
/// do not cover every build (`#if X … #endif #if Y … #endif`, or `#if/#elif` with no
/// `#else`), one opaque entry naming the arms, so the survivor never reads as present in
/// every build while some build has no copy (ENG-80 review r3). Coverage is checked by
/// enumerating the entries' names as independent booleans (a text-named condition is one
/// more boolean), which can only miss a covering set, never invent one: the safe side.
/// ENG-652: also a whole object's presence over its copies (`dedup_objects`). Equal sets of
/// copy contexts give equal opaque entries (the arms are sorted), so a routine every copy
/// declares carries exactly its object's presence.
pub(crate) fn survivor_context(copies: &[&[(String, bool)]]) -> Box<[(String, bool)]> {
    let mut common: Vec<(String, bool)> = copies[0]
        .iter()
        .filter(|e| copies.iter().all(|o| o.contains(e)))
        .cloned()
        .collect();
    let rests: Vec<Vec<&(String, bool)>> = copies
        .iter()
        .map(|o| o.iter().filter(|e| !common.contains(e)).collect())
        .collect();
    if !covers_every_build(&rests) {
        let mut arms: Vec<String> = rests
            .iter()
            .map(|r| {
                r.iter()
                    .map(|(s, v)| format!("{s}={v}"))
                    .collect::<Vec<_>>()
                    .join("&")
            })
            .collect();
        arms.sort();
        arms.dedup();
        common.push((format!("(one of {})", arms.join(" | ")), true));
    }
    common.into_boxed_slice()
}

/// Whether every assignment of the names in `rests` satisfies some rest (a rest with no
/// entry is satisfied by all). More than 16 names: `false` (not proven).
pub(crate) fn covers_every_build(rests: &[Vec<&(String, bool)>]) -> bool {
    if rests.iter().any(Vec::is_empty) {
        return true;
    }
    let mut names: Vec<&str> = rests.iter().flatten().map(|(s, _)| s.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    if names.len() > 16 {
        return false;
    }
    (0u32..1 << names.len()).all(|bits| {
        let value = |s: &str| {
            let i = names.binary_search(&s).expect("a collected name");
            bits & (1 << i) != 0
        };
        rests.iter().any(|r| r.iter().all(|(s, v)| value(s) == *v))
    })
}

/// Collapse a SORTED `routines` vec's runs of equal `RoutineNodeId` down to
/// one canonical entry PER DISTINCT parameter-type signature.
///
/// Two SOURCE routines collide onto the same `RoutineNodeId` whenever they
/// share `(object, name_lc, enclosing_member_lc, params_count)` AND `sig_fp`
/// (see node.rs). Post-Task-2 (sigfp-and-ambiguous-reclassification plan)
/// `sig_fp` is a REAL fingerprint of the parameter-type tuple, so a genuine
/// same-name/same-arity SOURCE overload PAIR (two textually distinct
/// declarations differing only by parameter type) now almost always gets
/// DISTINCT ids and never reaches this run-grouping at all. The id alone
/// still cannot tell a re-parsed DUPLICATE of one routine (e.g. its owning
/// object embedded both as workspace source and as an embedded dep; see the
/// Step 4 comment above) apart from the RARE case where two genuinely
/// different overloads' normalized parameter tuples happen to hash to the
/// same `sig_fp` (a residual fnv1a collision) — this function's
/// `param_sig_key` text-based grouping (below) resolves both cases without
/// relying on `sig_fp` alone.
///
/// Within a run, entries are grouped by [`RoutineNode::param_sig_key`] — the
/// lowercased, `|`-joined parameter-type-text sequence (mirrors
/// `abi_ingest::param_type_fp`'s normalization, computed for source params).
/// Each distinct key collapses to its first occurrence (arbitrary but
/// stable); a run with N distinct keys yields exactly N canonical entries.
///
/// This is correct independent of how many times the enclosing object itself
/// was duplicated: two re-parses of the SAME declaration always share a
/// param signature and collapse together, while two genuinely distinct
/// overloads always differ in param signature and are both preserved — even
/// in the COMPOUND case where an object is both duplicated AND declares a
/// genuine overload pair (beyond-1B.3b Task 2 review fix: the previous
/// dup-factor heuristic under-collapsed that case, e.g. 2 overloads × 2
/// object copies = 4 raw entries kept instead of the canonical 2). Pre-Task-2
/// (source `sig_fp` was always `0`) the two canonical entries for a genuine
/// overload pair always shared one `RoutineNodeId`; post-Task-2 they only
/// still share one when a residual `sig_fp` collision applies (the common
/// case now gets distinct ids straight from sorting — see the doc comment
/// above). Either way `resolve_in_object`'s `>1` arm still returns an honest
/// `Unresolved` rather than guessing when a shared id survives with >1
/// canonical entry; only the CANONICAL COUNT is fixed here, not distinct node
/// identity (deferred overload-dispatch work). Never drops a genuine
/// collision silently for a SOURCE routine.
///
/// **ABI routines are a narrower case (Task 3 review fix; fp fidelity fixed
/// Task 2).** An ABI routine's `param_sig_key` is hardcoded `String::new()`
/// (see that field's doc on [`RoutineNode`]) — every ABI entry in a run
/// shares the SAME empty key, so a run of ≥2 raw ABI entries always
/// collapses to exactly ONE survivor here. Task 2 made
/// `abi_ingest::param_type_fp` (hence `RoutineNodeId::sig_fp`) fold a
/// length-delimited canonical tuple of EVERY parameter's outer kind +
/// Subtype id + raw Subtype name + a degradation tag (previously: only the
/// OUTER keyword, never a `Subtype` — the gap that let two genuinely
/// DIFFERENT ABI overloads differing only by an object-typed parameter's
/// Subtype silently share one `RoutineNodeId`). Post-fix, two entries reach
/// this function's SAME run only when their ENTIRE canonical tuple matched
/// — i.e. they are either a true re-parse duplicate, or a residual
/// fingerprint collision this engine genuinely cannot distinguish further
/// (round-2 addendum: "any residual same-key multi-entry group is
/// collapse-marked so collisions OVER-DECLINE, never select"). Either way,
/// collapsing to ONE survivor and marking it is the correct fail-closed
/// outcome: this function marks that survivor
/// [`RoutineNode::abi_overload_collapsed`] whenever ≥2 raw
/// `TrustTier::SymbolOnly` entries shared a node id, so a downstream
/// type-query (`resolver::routine_node_for_type_query` /
/// `receiver::receiver_from_routine_node`, Task 3's cross-object call-result
/// chain typing) AND plain dispatch (`resolver::resolve_in_object`'s
/// collapse-marker guard, Task 2 round-2) both decline rather than trust a
/// possibly-wrong candidate. `abi_overload_collapsed` is never set for a
/// SOURCE routine: its `param_sig_key` is real parsed param-type content, so
/// a genuine same-id/same-key collapse there is always a true re-parse
/// duplicate of the identical declaration.
///
/// **Source-overload alias marking (sigfp-and-ambiguous-reclassification
/// plan, Task 1; reframed by Task 2).** A run with ≥2 DISTINCT
/// `param_sig_key`s surviving under one `RoutineNodeId` is the source-tier
/// mirror of the ABI case above. Pre-Task-2 (source `sig_fp` was always `0`)
/// this was the GENERAL case for every same-name/same-arity overload pair;
/// post-Task-2 (`sig_fp` is a real parameter-type fingerprint) a genuine
/// overload pair almost always gets distinct ids and never reaches this
/// function at all — a run surviving here with ≥2 distinct keys now means
/// the two overloads' `sig_fp`s themselves collided (a residual fnv1a
/// fingerprint collision `source_param_sig_fp` cannot rule out; see
/// `sig_fp.rs`'s module doc). Neither survivor collapses (both are real, both
/// are kept — this function's whole point), but EVERY survivor in such a run
/// is marked [`RoutineNode::source_overload_aliased`] — a same-id/different-key
/// COLLISION GUARD consumed by
/// `resolver::emit_event_flow_edges`. A TRUE re-parse duplicate (one
/// distinct key in the run) collapses to a single unmarked survivor, same as
/// always. The two marker fields are mutually exclusive by construction:
/// this branch only ever fires for `r.tier != TrustTier::SymbolOnly`, whose
/// `param_sig_key` is never the ABI-only empty-key sentinel this function
/// collapses on.
fn dedup_routines_preserving_genuine_overloads(routines: &mut Vec<RoutineNode>) {
    // Pass 1 decides, per entry, whether it survives and how it is marked
    // (borrowing); pass 2 applies the verdicts in place, so nothing is
    // cloned or copied into a second list.
    #[derive(Clone, Copy)]
    enum Verdict {
        Drop,
        Keep,
        KeepCollapsed,
        KeepAliased,
    }
    let mut verdicts: Vec<Verdict> = Vec::with_capacity(routines.len());
    let mut contexts = Vec::with_capacity(routines.len());
    let mut event_facts: Vec<Option<EventFacts>> = Vec::with_capacity(routines.len());
    let mut i = 0;
    while i < routines.len() {
        let mut j = i + 1;
        while j < routines.len() && routines[j].id == routines[i].id {
            j += 1;
        }
        // The number of DISTINCT param-signature keys in the run is what the
        // source-overload-alias marking below needs: >=2 distinct keys
        // surviving under one id is a genuine aliased overload pair.
        let distinct_key_count = routines[i..j]
            .iter()
            .map(|r| r.param_sig_key.as_str())
            .collect::<std::collections::HashSet<_>>()
            .len();
        // Preserve first-occurrence order for determinism; collapse every
        // later entry in the run that repeats an already-seen param signature.
        let mut seen_sigs: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for (k, r) in routines[i..j].iter().enumerate() {
            if !seen_sigs.insert(r.param_sig_key.as_str()) {
                verdicts.push(Verdict::Drop);
                contexts.push(None);
                event_facts.push(None);
                continue;
            }
            // `r` is the first entry of its key: every same-key copy, in
            // document order, the survivor first. Everything below reads it.
            let copies: Vec<&RoutineNode> = routines[i + k..j]
                .iter()
                .filter(|o| o.param_sig_key == r.param_sig_key)
                .collect();
            // A collapsed duplicate (the same declaration in two `#if` arms)
            // exists under its own build conditions, so the survivor exists
            // under either (`survivor_context`).
            // #264: copies that disagree on the return type (two `#if` arms
            // that differ only there) leave the survivor with NO return type:
            // keeping the first arm's would type every caller by one build.
            let return_disagrees = r.tier != TrustTier::SymbolOnly
                && copies.iter().any(|o| o.return_type != r.return_type);
            let copy_contexts: Vec<&[(String, bool)]> =
                copies.iter().map(|o| &*o.preproc_context).collect();
            // ENG-1178: copies `local` in one arm only: the first arm's access would hide the
            // routine from, or show it to, every build. An ABI run's are different overloads.
            let access = if copies.len() == 1 || r.tier == TrustTier::SymbolOnly {
                r.access
            } else {
                Access::of_arms(&copies.iter().map(|o| o.access).collect::<Vec<_>>())
            };
            let context = survivor_context(&copy_contexts);
            contexts.push(Some((context, return_disagrees, access)));
            // Issue #103: the same declaration in two `#if` arms can subscribe
            // to, or publish, different events; the survivor stands for every
            // arm, so it carries the event facts of all of them. Only for the
            // SOURCE tier: an ABI run under one key groups genuinely different
            // overloads (see `KeepCollapsed`), whose facts must not mix.
            event_facts.push(if r.tier == TrustTier::SymbolOnly {
                None
            } else {
                EventFacts::of_arms(&copies)
            });
            verdicts.push(if r.tier == TrustTier::SymbolOnly && copies.len() >= 2 {
                Verdict::KeepCollapsed
            } else if r.tier != TrustTier::SymbolOnly && distinct_key_count >= 2 {
                Verdict::KeepAliased
            } else {
                Verdict::Keep
            });
        }
        i = j;
    }
    // Pass 2 runs in place (issue #84): a second, rebuilt list would hold a
    // copy of every survivor while the original buffer is still live.
    // `retain_mut` visits each entry exactly once, in order, and keeps the
    // order of the survivors, so the n-th call takes the n-th verdict.
    // `retain_mut` keeps whatever capacity came in, growth slack included;
    // `shrink_to(pre_len)` afterwards trims it to the pre-dedup length,
    // exactly the rebuilt list's `with_capacity(len)`. It does nothing when
    // the list was reserved exactly (the dependency layer), and it trims the
    // doubling slack of the workspace path's `extract_nodes`.
    let pre_len = routines.len();
    assert_eq!(verdicts.len(), routines.len(), "one verdict per routine");
    assert_eq!(contexts.len(), routines.len(), "one context per routine");
    assert_eq!(
        event_facts.len(),
        routines.len(),
        "one event-facts slot per routine"
    );
    let mut decisions = verdicts.into_iter().zip(contexts).zip(event_facts);
    routines.retain_mut(|survivor| {
        let ((verdict, context), facts) = decisions
            .next()
            .expect("retain_mut visits each routine exactly once");
        if let Some((context, return_disagrees, access)) = context {
            survivor.preproc_context = context;
            survivor.access = access;
            if return_disagrees {
                survivor.return_type = None;
                survivor.return_type_id = None;
                survivor.returns_vary = true;
            }
        }
        if let Some(facts) = facts {
            facts.apply(survivor);
        }
        match verdict {
            Verdict::Drop => return false,
            Verdict::Keep => {}
            Verdict::KeepCollapsed => {
                survivor.abi_overload_collapsed = true;
                // Task 2 (roadmap-closure plan): demote the retained ABI
                // parameter list in LOCKSTEP with the collapse marker —
                // the SAME survivor, the SAME "≥2 raw entries
                // fingerprint-collided" condition. `abi_params` on this
                // survivor belongs to only ONE of the ≥2 real
                // declarations (arbitrary raw-JSON-order choice, same as
                // `return_type`/`return_type_id` above) — the structural
                // guard (`AbiParams::CollapsedUntrusted`) makes reading
                // it for arg-type dispatch impossible by type, never
                // merely a convention a future call site could forget.
                survivor.abi_params = AbiParams::CollapsedUntrusted;
            }
            Verdict::KeepAliased => survivor.source_overload_aliased = true,
        }
        true
    });
    routines.shrink_to(pre_len);
}

/// Engine limits B2 (wave 2 final review, follow-up 3): give each declaration
/// of a source subscriber whose declarations subscribe differently a node id
/// of its own (`split_decls`), BEFORE the sort and dedup, so they stay apart.
/// `routines` are in push order (files in build order, then document order),
/// `units` each routine's source unit (`split_decls::unit_id`). A routine is
/// split when it has two or more copies and their `[EventSubscriber]` lists
/// differ as sets; copies that subscribe alike stay one node (and keep the
/// #103 union of their event facts).
fn split_declarations(
    routines: &mut [RoutineNode],
    units: &[String],
) -> crate::program::split_decls::SplitDecls {
    use crate::program::split_decls::{Ordinals, SplitDecls, decl_id};
    debug_assert_eq!(routines.len(), units.len(), "one unit per routine");
    // FxHash, sized up front (TLS-66): at most one entry per routine.
    let mut by_id: crate::fxhash::FxHashMap<&RoutineNodeId, Vec<usize>> =
        crate::fxhash::FxHashMap::with_capacity_and_hasher(routines.len(), Default::default());
    for (i, r) in routines.iter().enumerate() {
        if r.tier != TrustTier::SymbolOnly {
            by_id.entry(&r.id).or_default().push(i);
        }
    }
    let same = |a: &[crate::program::resolve::event::ParsedSubscriberArgs],
                b: &[crate::program::resolve::event::ParsedSubscriberArgs]| {
        a.iter().all(|x| b.contains(x)) && b.iter().all(|x| a.contains(x))
    };
    // A copy with an `[EventSubscriber]` the engine cannot read may subscribe to
    // anything, so it never counts as subscribing differently: only the copies
    // whose subscriptions are all readable are compared.
    let unreadable = |i: usize, routines: &[RoutineNode]| {
        routines[i]
            .event_subscribers
            .iter()
            .any(|s| s.is_unreadable())
    };
    let groups: Vec<Vec<usize>> = by_id
        .into_values()
        .filter(|ixs| {
            let readable: Vec<usize> = ixs
                .iter()
                .copied()
                .filter(|&i| !unreadable(i, routines))
                .collect();
            // An unreadable copy whose readable parts rule out every readable
            // subscription of the routine does subscribe differently.
            let ruled_out = ixs.iter().any(|&i| {
                let own: Vec<_> = routines[i]
                    .event_subscribers
                    .iter()
                    .filter(|s| s.is_unreadable())
                    .collect();
                !own.is_empty()
                    && readable
                        .iter()
                        .flat_map(|&j| routines[j].event_subscribers.iter())
                        .next()
                        .is_some()
                    && !readable
                        .iter()
                        .flat_map(|&j| routines[j].event_subscribers.iter())
                        .any(|r| own.iter().any(|s| s.may_be(r)))
            });
            ixs.len() >= 2
                && ixs
                    .iter()
                    .any(|&i| !routines[i].event_subscribers.is_empty())
                && (ruled_out
                    || readable.iter().any(|&i| {
                        !same(
                            &routines[i].event_subscribers,
                            &routines[readable[0]].event_subscribers,
                        )
                    }))
        })
        .collect();
    // A split that happens for other copies: the unreadable copy stays
    // reachable from each event of its routine's readable copies that its own
    // readable parts allow.
    for group in &groups {
        let union: Vec<_> = group
            .iter()
            .filter(|&&i| !unreadable(i, routines))
            .flat_map(|&i| routines[i].event_subscribers.iter().cloned())
            .collect();
        for &i in group {
            if unreadable(i, routines) {
                for s in &union {
                    let allowed = routines[i]
                        .event_subscribers
                        .iter()
                        .any(|o| o.is_unreadable() && o.may_be(s));
                    if allowed && !routines[i].event_subscribers.contains(s) {
                        routines[i].event_subscribers.push(s.clone());
                    }
                }
            }
        }
    }
    let mut split: Vec<usize> = groups.into_iter().flatten().collect();
    let mut out = SplitDecls::default();
    if split.is_empty() {
        return out;
    }
    split.sort_unstable();
    // Ordinals per (unit, routine), in push (document) order.
    let mut ordinals: HashMap<&str, Ordinals> = HashMap::new();
    let mut decls: std::collections::BTreeMap<RoutineNodeId, Vec<(RoutineNodeId, String, u32)>> =
        std::collections::BTreeMap::new();
    for i in split {
        let base = routines[i].id.clone();
        let unit = units[i].as_str();
        let k = ordinals.entry(unit).or_default().next(&base);
        let id = decl_id(&base, unit, k);
        decls
            .entry(base)
            .or_default()
            .push((id.clone(), unit.to_string(), k));
        routines[i].id = id;
    }
    for (base, d) in decls {
        out.insert(base, d);
    }
    out
}

/// The event facts a same-signature duplicate's survivor takes from ALL its
/// copies (issue #103): the copies are one routine declared in several `#if`
/// arms, and the survivor exists under every arm's build.
struct EventFacts {
    event_subscribers: Vec<crate::program::resolve::event::ParsedSubscriberArgs>,
    publisher_kind: Option<PublisherKind>,
    include_sender: Option<bool>,
    publisher_isolated: bool,
    subscriber_instance_manual: bool,
}

impl EventFacts {
    /// The facts to give the survivor `copies[0]` of a same-key run (`copies`:
    /// every same-key copy in document order, the survivor first), or `None`
    /// to leave it as it is.
    ///
    /// Every stamped copy ([`RoutineNode::source_unit`]) is merged, from any
    /// file. One app can declare a routine twice only where no build compiles
    /// both: two arms of one `#if`, two whole object declarations under `#if`
    /// in one file, or two files (`#if A` in one, `#if not A` in the other).
    /// So the copies are alternative builds, and the survivor stands for each
    /// of them (engine limits B2, wave 2 final review: the per-file rule of
    /// #103 kept the FIRST file's facts, so a subscription only the second
    /// file declared was lost in every build, a wrong "no" for a "may"
    /// question). A copy that is the same app read twice (`Al/` plus
    /// `.dependencies/`) says the same, or, when stale, adds its facts as
    /// possible subscriptions. The union is what the node subscribes to in
    /// SOME build; it does not say which declaration's body a subscription
    /// runs. Declarations that subscribe differently are therefore split into
    /// one node each before the dedup ([`split_declarations`]), else one
    /// declaration's subscription reached another's body (a wrong definite
    /// `yes`), so the copies merged here subscribe alike. A copy
    /// with no source unit (never stamped by a build) is merged with nothing.
    fn of_arms(copies: &[&RoutineNode]) -> Option<Self> {
        let (survivor, rest) = copies.split_first()?;
        survivor.source_unit?;
        let arms: Vec<&RoutineNode> = std::iter::once(*survivor)
            .chain(rest.iter().copied().filter(|c| c.source_unit.is_some()))
            .collect();
        // The common re-parse duplicate: every arm already says the same.
        if arms[1..].iter().all(|o| {
            o.event_subscribers == survivor.event_subscribers
                && o.publisher_kind == survivor.publisher_kind
                && o.include_sender == survivor.include_sender
                && o.publisher_isolated == survivor.publisher_isolated
                && o.subscriber_instance_manual == survivor.subscriber_instance_manual
        }) {
            return None;
        }
        Some(Self::union(&arms))
    }

    /// Merge `arms`, in document order, the survivor first.
    /// - `event_subscribers`: the survivor's own list as it is (so its
    ///   subscription ordinals do not move), then each later arm's entries
    ///   that the merged list does not hold yet (full `ParsedSubscriberArgs`
    ///   equality, skip flags included).
    /// - `publisher_kind`: the first `Some`. Any publisher arm makes the
    ///   routine a publisher.
    /// - `include_sender`: `Some(true)` when ANY publisher arm includes the
    ///   Sender (some build passes it, so a Sender-capturing subscriber is
    ///   valid); `Some(false)` when every publisher arm is known `false`;
    ///   otherwise (no publisher arm, or an unreadable one and none `true`)
    ///   `None`.
    /// - `publisher_isolated`: `true` when ANY arm is isolated (the rule of
    ///   `model::events::parse_isolated`: isolated in any build).
    /// - `subscriber_instance_manual`: `true` when ANY arm's object binds by hand (in that build
    ///   the subscriber may be unbound, or run once per bound instance).
    ///
    /// The merged facts carry no per-arm build condition: like
    /// `preproc_context`, the possible-build over-approximation.
    fn union(arms: &[&RoutineNode]) -> Self {
        let mut event_subscribers = Vec::new();
        for (n, arm) in arms.iter().enumerate() {
            for s in &arm.event_subscribers {
                if n == 0 || !event_subscribers.contains(s) {
                    event_subscribers.push(s.clone());
                }
            }
        }
        let include_sender = crate::program::resolve::event::union_include_sender(
            arms.iter()
                .filter(|c| c.publisher_kind.is_some())
                .map(|c| c.include_sender),
        );
        Self {
            event_subscribers,
            publisher_kind: arms.iter().find_map(|c| c.publisher_kind),
            include_sender,
            publisher_isolated: arms.iter().any(|c| c.publisher_isolated),
            subscriber_instance_manual: arms.iter().any(|c| c.subscriber_instance_manual),
        }
    }

    fn apply(self, survivor: &mut RoutineNode) {
        survivor.event_subscribers = self.event_subscribers;
        survivor.publisher_kind = self.publisher_kind;
        survivor.include_sender = self.include_sender;
        survivor.publisher_isolated = self.publisher_isolated;
        survivor.subscriber_instance_manual = self.subscriber_instance_manual;
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use al_syntax::ir::ObjectKind;

    // -----------------------------------------------------------------------
    // T3 (LSP-migration arc) Task 5: layered dep/workspace graph split.
    // -----------------------------------------------------------------------

    use crate::snapshot::compilation::CompilationContext;
    use crate::snapshot::provider::SourceRoot;
    use crate::snapshot::{AppId, AppUnit, Provenance, World};

    fn layer_split_app_id(name: &str) -> AppId {
        AppId {
            guid: String::new(),
            name: name.to_string(),
            publisher: "Test".into(),
            version: "1.0.0.0".into(),
        }
    }

    fn layer_split_source_unit(id: &AppId, tier: TrustTier, files: Vec<(&str, &str)>) -> AppUnit {
        AppUnit {
            id: id.clone(),
            provenance: Provenance {
                app: id.clone(),
                tier,
                content_hash: String::new(),
            },
            source: Some(SourceRoot {
                files: files
                    .into_iter()
                    .map(|(path, text)| crate::snapshot::embedded::SourceFile {
                        virtual_path: path.to_string(),
                        text: text.into(),
                    })
                    .collect::<Vec<_>>()
                    .into(),
                tier,
                content_hash: String::new(),
                text_digest: None,
            }),
            compilation: CompilationContext::default(),
            declared_deps: vec![],
            internals_visible_to: vec![],
            abi: None,
            app_path: None,
            app_stamp: None,
            app_image: None,
        }
    }

    /// Characterization test (T3 Task 5, Step 1): a hand-built two-app
    /// fixture (a workspace app declaring a dependency on, and granting
    /// `internalsVisibleTo` friendship to, a source-bearing dep app) proves
    /// that manually composing `build_dep_layer` + `assemble_program_graph`
    /// produces the EXACT SAME graph — field by field — as the (now-wrapper)
    /// `build_program_graph` entry point every existing caller already uses.
    #[test]
    fn assemble_program_graph_matches_build_program_graph_field_by_field() {
        let ws_id = layer_split_app_id("Ws");
        // A friend entry names its app by id (alc rejects one without, AL1040).
        let dep_id = AppId {
            guid: "d0d0d0d0-0000-4000-8000-000000000001".into(),
            ..layer_split_app_id("Dep")
        };

        let ws_src = r#"
codeunit 50000 "Ws Cu"
{
    procedure Foo()
    begin
    end;
}
"#;
        let dep_src = r#"
codeunit 60000 "Dep Cu"
{
    procedure Bar()
    begin
    end;
}
"#;

        let mut ws_unit_snap =
            layer_split_source_unit(&ws_id, TrustTier::Workspace, vec![("Ws.al", ws_src)]);
        ws_unit_snap.declared_deps = vec![crate::dependencies::AppDependency {
            app_id: String::new(),
            name: dep_id.name.clone(),
            publisher: dep_id.publisher.clone(),
            version: dep_id.version.clone(),
            implied_by: None,
        }];
        ws_unit_snap.internals_visible_to = vec![crate::app_package::FriendApp {
            app_id: dep_id.guid.clone(),
            name: dep_id.name.clone(),
            publisher: dep_id.publisher.clone(),
        }];

        let dep_unit_snap = layer_split_source_unit(
            &dep_id,
            TrustTier::EmbeddedSource,
            vec![("Dep.al", dep_src)],
        );

        let snap = AppSetSnapshot {
            apps: vec![ws_unit_snap, dep_unit_snap],
            workspace_app: ws_id.clone(),
            world: World::Closed,
        };

        let cache = AbiCache::new();

        // Reference: the (now-wrapper) production entry point.
        let graph_direct = build_program_graph(&snap, &cache);

        // Split path: parse once, build the dep layer, assemble over the
        // workspace unit — exactly what `build_program_graph_from_parsed`
        // does internally, done here by hand to prove the pieces compose.
        let parsed = parse_snapshot(&snap);
        let dep_layer = build_dep_layer(&snap, &cache, &parsed);
        let ws_unit = parsed
            .iter()
            .find(|u| u.app == snap.workspace_app)
            .expect("workspace ParsedUnit must exist (Ws.al has source)");
        let graph_split = assemble_program_graph(&dep_layer, ws_unit, &snap);

        // Objects: same ids, same order.
        let direct_obj_ids: Vec<_> = graph_direct.objects.iter().map(|o| o.id.clone()).collect();
        let split_obj_ids: Vec<_> = graph_split.objects.iter().map(|o| o.id.clone()).collect();
        assert_eq!(
            direct_obj_ids, split_obj_ids,
            "objects must match id-for-id, in order"
        );
        assert!(
            !direct_obj_ids.is_empty(),
            "fixture must produce real objects"
        );

        // Routines: same ids, same order.
        let direct_routine_ids: Vec<_> =
            graph_direct.routines.iter().map(|r| r.id.clone()).collect();
        let split_routine_ids: Vec<_> = graph_split.routines.iter().map(|r| r.id.clone()).collect();
        assert_eq!(
            direct_routine_ids, split_routine_ids,
            "routines must match id-for-id, in order"
        );
        assert!(
            !direct_routine_ids.is_empty(),
            "fixture must produce real routines"
        );

        // obj_index (private field): compared behaviorally via resolve_object.
        let ws_ref = graph_direct.apps.find(&ws_id).expect("ws app interned");
        assert_eq!(
            graph_direct
                .resolve_object(ws_ref, ObjectKind::Codeunit, "Ws Cu")
                .map(|o| o.id.clone()),
            graph_split
                .resolve_object(ws_ref, ObjectKind::Codeunit, "Ws Cu")
                .map(|o| o.id.clone())
        );

        // apps: identical identity-per-AppRef, in the same interning order.
        for i in 0..snap.apps.len() {
            let r = AppRef(i as u32);
            assert_eq!(
                graph_direct.apps.try_resolve(r),
                graph_split.apps.try_resolve(r),
                "AppRef({i}) must resolve to the same identity in both paths"
            );
        }

        // topology: identical dependency closure for every app.
        for i in 0..snap.apps.len() {
            let r = AppRef(i as u32);
            assert_eq!(
                graph_direct.topology.closure(r),
                graph_split.topology.closure(r),
                "AppRef({i})'s dependency closure must match"
            );
        }

        // friends: identical map (order-independent — sort by key first).
        let mut fd: Vec<_> = graph_direct
            .friends
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let mut fs: Vec<_> = graph_split
            .friends
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        fd.sort_by_key(|(k, _)| k.0);
        fs.sort_by_key(|(k, _)| k.0);
        assert_eq!(fd, fs, "friends wiring must match");
        assert!(!fd.is_empty(), "fixture must exercise friends wiring");

        assert_eq!(
            graph_direct.abi_ingest_errors.len(),
            graph_split.abi_ingest_errors.len(),
            "abi_ingest_errors count must match"
        );
    }

    /// Lever A: the assembled graph SHARES the dep layer's node lists (no
    /// copy), and a second assembly shares the very same allocation.
    #[test]
    fn assemble_program_graph_shares_dep_nodes_without_copying() {
        let ws_id = layer_split_app_id("Ws3");
        let dep_id = layer_split_app_id("Dep3");
        let dep_src =
            "codeunit 60100 \"Dep3 Cu\"\n{\n    procedure Baz()\n    begin\n    end;\n}\n";
        let ws_src = "codeunit 50100 \"Ws3 Cu\"\n{\n    procedure One()\n    begin\n    end;\n}\n";
        let snap = AppSetSnapshot {
            apps: vec![
                layer_split_source_unit(&ws_id, TrustTier::Workspace, vec![]),
                layer_split_source_unit(
                    &dep_id,
                    TrustTier::EmbeddedSource,
                    vec![("Dep3.al", dep_src)],
                ),
            ],
            workspace_app: ws_id.clone(),
            world: World::Closed,
        };
        let parsed = parse_snapshot(&snap);
        let dep = build_dep_layer(&snap, &AbiCache::new(), &parsed);
        let ws = ParsedUnit {
            app: ws_id.clone(),
            files: vec![crate::snapshot::ParsedFile {
                virtual_path: "Ws3.al".to_string(),
                file: std::sync::Arc::new(al_syntax::parse(ws_src)),
                provenance: Provenance {
                    app: ws_id.clone(),
                    tier: TrustTier::Workspace,
                    content_hash: String::new(),
                },
                text: ws_src.into(),
            }],
        };
        let g1 = assemble_program_graph(&dep, &ws, &snap);
        let g2 = assemble_program_graph(&dep, &ws, &snap);
        assert!(!dep.dep_objects.is_empty() && !dep.dep_routines.is_empty());
        assert!(std::sync::Arc::ptr_eq(
            g1.objects.shared(),
            &dep.dep_objects
        ));
        assert!(std::sync::Arc::ptr_eq(
            g1.routines.shared(),
            &dep.dep_routines
        ));
        assert!(std::sync::Arc::ptr_eq(
            g1.routines.shared(),
            g2.routines.shared()
        ));
        let ws_ref = dep.apps.find(&ws_id).unwrap();
        assert!(!g1.objects.own().is_empty());
        assert!(g1.objects.own().iter().all(|o| o.id.app == ws_ref));
    }

    /// Rung-2 shape (the reason this split exists): build ONE `DepLayer`,
    /// then assemble TWICE with two DIFFERENT workspace `ParsedUnit`s — the
    /// dep-derived population must stay byte-identical while only the
    /// workspace-derived population changes, proving `assemble_program_graph`
    /// genuinely REUSES the dep layer rather than silently re-deriving it.
    #[test]
    fn assemble_program_graph_reuses_dep_layer_across_two_workspace_edits() {
        let ws_id = layer_split_app_id("Ws2");
        let dep_id = layer_split_app_id("Dep2");

        let dep_src = r#"
codeunit 60100 "Dep2 Cu"
{
    procedure Baz()
    begin
    end;
}
"#;
        let ws_unit_snap = layer_split_source_unit(&ws_id, TrustTier::Workspace, vec![]);
        let dep_unit_snap = layer_split_source_unit(
            &dep_id,
            TrustTier::EmbeddedSource,
            vec![("Dep2.al", dep_src)],
        );

        let snap = AppSetSnapshot {
            apps: vec![ws_unit_snap, dep_unit_snap],
            workspace_app: ws_id.clone(),
            world: World::Closed,
        };

        let cache = AbiCache::new();
        let parsed = parse_snapshot(&snap);
        let dep_layer = build_dep_layer(&snap, &cache, &parsed);
        let ws_ref = dep_layer.apps.find(&ws_id).expect("ws app interned");

        let ws_src_v1 = r#"
codeunit 50100 "Ws2 Cu"
{
    procedure One()
    begin
    end;
}
"#;
        let ws_src_v2 = r#"
codeunit 50100 "Ws2 Cu"
{
    procedure One()
    begin
    end;

    procedure Two()
    begin
    end;
}
"#;

        fn ws_parsed_unit(ws_id: &AppId, src: &str) -> ParsedUnit {
            ParsedUnit {
                app: ws_id.clone(),
                files: vec![crate::snapshot::ParsedFile {
                    virtual_path: "Ws2.al".to_string(),
                    file: std::sync::Arc::new(al_syntax::parse(src)),
                    provenance: Provenance {
                        app: ws_id.clone(),
                        tier: TrustTier::Workspace,
                        content_hash: String::new(),
                    },
                    text: src.into(),
                }],
            }
        }

        let ws_unit_v1 = ws_parsed_unit(&ws_id, ws_src_v1);
        let ws_unit_v2 = ws_parsed_unit(&ws_id, ws_src_v2);

        let graph_v1 = assemble_program_graph(&dep_layer, &ws_unit_v1, &snap);
        let graph_v2 = assemble_program_graph(&dep_layer, &ws_unit_v2, &snap);

        // Dep-derived population is byte-identical across both assemblies.
        let dep_obj_ids = |g: &ProgramGraph| {
            g.objects
                .iter()
                .filter(|o| o.id.app != ws_ref)
                .map(|o| o.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(dep_obj_ids(&graph_v1), dep_obj_ids(&graph_v2));
        assert!(
            !dep_obj_ids(&graph_v1).is_empty(),
            "fixture must produce a real dep object"
        );

        // Workspace-derived population reflects the edit: v2 has an extra routine.
        let ws_routine_names = |g: &ProgramGraph| {
            let mut names: Vec<String> = g
                .routines
                .iter()
                .filter(|r| r.id.object.app == ws_ref)
                .map(|r| r.name.to_string())
                .collect();
            names.sort();
            names
        };
        assert_eq!(ws_routine_names(&graph_v1), vec!["One".to_string()]);
        assert_eq!(
            ws_routine_names(&graph_v2),
            vec!["One".to_string(), "Two".to_string()]
        );
    }

    #[test]
    fn build_program_graph_over_cdo_workspace() {
        let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
            return;
        };

        let snap = crate::snapshot::SnapshotBuilder {
            workspace_root: ws,
            local_providers: vec![],
        }
        .build()
        .expect("snapshot");

        let cache = AbiCache::new();
        let g = build_program_graph(&snap, &cache);

        assert!(!g.objects.is_empty(), "expected objects from CDO workspace");

        // Workspace app should have a non-trivial dependency closure.
        let ws_ref = g
            .apps
            .find_by_name(&snap.workspace_app.name)
            .expect("workspace app must be interned");
        let closure = g.topology.closure(ws_ref);
        assert!(closure.len() > 1, "workspace should have ≥1 dependency");
    }

    /// Pin the post-Task-2 `source_overload_aliased` collision-guard-marked
    /// GROUP count on CDO (sigfp-and-ambiguous-reclassification plan, Task 2,
    /// T1-review fold-in). Pre-Task-2 (source `sig_fp` always `0`), every
    /// genuine same-name/same-arity overload pair was an ALIASED group,
    /// since none had distinct ids.
    /// Post-Task-2, a real overload pair gets a real distinct `sig_fp` and no
    /// longer reaches the guard at all; a NONZERO count here now means a
    /// genuine `sig_fp` NORMALIZATION COLLISION survived — a threshold
    /// alert to investigate, never to silently mask (round-1 addendum,
    /// collision-guard observability). `routines` is sorted by
    /// `RoutineNodeId`, so entries sharing one id are adjacent; a "group" is
    /// one maximal run of adjacent marked entries sharing the SAME id.
    #[test]
    fn source_overload_alias_collision_guard_group_count_pinned_on_cdo() {
        let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
            return;
        };

        let snap = crate::snapshot::SnapshotBuilder {
            workspace_root: ws,
            local_providers: vec![],
        }
        .build()
        .expect("snapshot");

        let cache = AbiCache::new();
        let g = build_program_graph(&snap, &cache);

        fn count_groups(marked: &[&RoutineNode]) -> usize {
            let mut groups = 0usize;
            let mut i = 0;
            while i < marked.len() {
                let mut j = i + 1;
                while j < marked.len() && marked[j].id == marked[i].id {
                    j += 1;
                }
                groups += 1;
                i = j;
            }
            groups
        }

        let primary_app_ref = g
            .apps
            .find_by_name(&snap.workspace_app.name)
            .expect("workspace app must be interned");

        let all_marked: Vec<&RoutineNode> = g
            .routines
            .iter()
            .filter(|r| r.source_overload_aliased)
            .collect();
        let primary_marked: Vec<&RoutineNode> = all_marked
            .iter()
            .copied()
            .filter(|r| r.id.object.app == primary_app_ref)
            .collect();

        let whole_program_groups = count_groups(&all_marked);
        let primary_groups = count_groups(&primary_marked);

        // Measured on CDO_WS 2026-07-03 (Task 2 landing): both `0` — every
        // real overload pair now gets a distinct sig_fp; zero residual
        // normalization collisions. Re-derive (never silently loosen) if
        // this ever moves — see the doc above.
        const EXPECTED_WHOLE_PROGRAM_GROUPS: usize = 0;
        const EXPECTED_PRIMARY_GROUPS: usize = 0;
        assert_eq!(
            whole_program_groups,
            EXPECTED_WHOLE_PROGRAM_GROUPS,
            "whole-program collision-guard-marked group count moved from the \
             pinned CDO baseline — investigate before re-pinning; marked: {:?}",
            all_marked
                .iter()
                .map(|r| (r.name.clone(), r.param_sig_key.clone()))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            primary_groups,
            EXPECTED_PRIMARY_GROUPS,
            "primary-scoped collision-guard-marked group count moved from the \
             pinned CDO baseline — investigate before re-pinning; marked: {:?}",
            primary_marked
                .iter()
                .map(|r| (r.name.clone(), r.param_sig_key.clone()))
                .collect::<Vec<_>>()
        );
    }

    // -----------------------------------------------------------------------
    // Task 3 review fix: `abi_overload_collapsed` marking
    // -----------------------------------------------------------------------

    use crate::program::node::{ObjKey, ObjectNodeId};

    fn dep_obj_id(app: AppRef, number: i64) -> ObjectNodeId {
        ObjectNodeId {
            app,
            kind: ObjectKind::Codeunit,
            key: ObjKey::Id(number),
        }
    }

    /// A minimal ABI-tier (`SymbolOnly`) `RoutineNode` — `param_sig_key`
    /// hardcoded empty exactly as `abi_ingest::ingest_abi` produces it.
    fn abi_routine(
        obj: &ObjectNodeId,
        name_lc: &str,
        params_count: usize,
        sig_fp: u64,
    ) -> RoutineNode {
        RoutineNode {
            id: RoutineNodeId {
                object: obj.clone(),
                name_lc: name_lc.into(),
                enclosing_member_lc: None,
                params_count,
                sig_fp,
                request_page: false,
            },
            name: name_lc.into(),
            is_trigger: false,
            access: Access::Public,
            tier: TrustTier::SymbolOnly,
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

    /// A minimal SOURCE (`Workspace`) `RoutineNode` carrying a real
    /// `param_sig_key` (content, never hardcoded empty for source) AND an
    /// explicit `sig_fp` — since sigfp-and-ambiguous-reclassification plan
    /// Task 2, SOURCE `sig_fp` is a real (non-zero for non-empty params)
    /// fingerprint, so tests that need to construct a SPECIFIC id relationship
    /// (distinct ids for a normal overload pair; a residual same-id
    /// collision) must control it explicitly rather than hardcoding `0`.
    fn source_routine(
        obj: &ObjectNodeId,
        name_lc: &str,
        params_count: usize,
        param_sig_key: &str,
        sig_fp: u64,
    ) -> RoutineNode {
        RoutineNode {
            id: RoutineNodeId {
                object: obj.clone(),
                name_lc: name_lc.into(),
                enclosing_member_lc: None,
                params_count,
                sig_fp,
                request_page: false,
            },
            name: name_lc.into(),
            is_trigger: false,
            access: Access::Public,
            tier: TrustTier::Workspace,
            event_subscribers: vec![],
            subscriber_instance_manual: false,
            publisher_kind: None,
            include_sender: None,
            publisher_isolated: false,
            abi_routine_kind: None,
            abi_event_kind: None,
            param_sig_key: param_sig_key.into(),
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

    /// Two raw ABI entries sharing one `RoutineNodeId` (a genuine `sig_fp`
    /// collision — the degraded-Subtype scenario) collapse to ONE survivor,
    /// marked `abi_overload_collapsed`.
    #[test]
    fn abi_sig_fp_collision_marks_survivor_collapsed() {
        let app = AppRef(0);
        let obj = dep_obj_id(app, 60104);
        let mut routines = vec![
            abi_routine(&obj, "get", 1, 777),
            abi_routine(&obj, "get", 1, 777),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(
            routines.len(),
            1,
            "two raw entries sharing (object, name, arity, sig_fp) must collapse to one node"
        );
        assert!(
            routines[0].abi_overload_collapsed,
            "the survivor of a ≥2-raw-ABI-entry collapse must be flagged \
             abi_overload_collapsed so a chain type-query declines rather \
             than trust its return type"
        );
        assert_eq!(
            routines[0].abi_params,
            AbiParams::CollapsedUntrusted,
            "Task 2 (roadmap-closure plan): abi_params must demote to \
             CollapsedUntrusted in LOCKSTEP with abi_overload_collapsed — \
             the survivor's retained parameter list is exactly as \
             untrustworthy as its return type"
        );
    }

    /// Whole-graph invariant (Task 2 review fix, Finding 2):
    /// `abi_overload_collapsed` and `abi_params == CollapsedUntrusted` must
    /// stay IN LOCKSTEP for EVERY routine that survives a dedup pass mixing
    /// collapsed and non-collapsed, ABI and SOURCE routines across MULTIPLE
    /// objects — not just the single hand-picked case
    /// `abi_sig_fp_collision_marks_survivor_collapsed` exercises in
    /// isolation. `arg_dispatch::candidate_param_infos_abi`'s structural
    /// `AbiParams::Complete`-only guard is only as sound as this invariant
    /// holding for every routine that reaches it.
    #[test]
    fn abi_overload_collapsed_and_abi_params_stay_in_lockstep_whole_graph() {
        let app = AppRef(0);
        let obj_a = dep_obj_id(app, 60200);
        let obj_b = dep_obj_id(app, 60201);
        let mut routines = vec![
            // A genuine ABI sig_fp collision on obj_a -> must collapse AND demote.
            abi_routine(&obj_a, "get", 1, 777),
            abi_routine(&obj_a, "get", 1, 777),
            // A lone ABI routine on obj_a -> never marked.
            abi_routine(&obj_a, "getcontent", 0, 0),
            // Two distinct-sig_fp ABI routines on obj_b -> neither marked.
            abi_routine(&obj_b, "set", 1, 111),
            abi_routine(&obj_b, "set", 1, 222),
            // A SOURCE re-parse duplicate on obj_b -> collapses but is NEVER
            // marked (the guard is ABI-tier-only); abi_params stays Missing.
            source_routine(&obj_b, "name", 0, "", 0),
            source_routine(&obj_b, "name", 0, "", 0),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        for r in &routines {
            if r.abi_overload_collapsed {
                assert_eq!(
                    r.abi_params,
                    AbiParams::CollapsedUntrusted,
                    "routine {:?} is abi_overload_collapsed but abi_params is \
                     {:?}, not CollapsedUntrusted — arg_dispatch::candidate_param_infos_abi \
                     could read a collapsed survivor's parameter list as trustworthy",
                    r.id,
                    r.abi_params
                );
            } else {
                assert_ne!(
                    r.abi_params,
                    AbiParams::CollapsedUntrusted,
                    "routine {:?} is NOT abi_overload_collapsed but abi_params \
                     is CollapsedUntrusted anyway — the two markers must move \
                     together",
                    r.id
                );
            }
        }
    }

    /// A SINGLE ABI routine (no collision at all) must NEVER be marked —
    /// this is the shape of a real chained call on a dependency's
    /// procedure, which must keep resolving after this fix.
    #[test]
    fn abi_single_routine_never_marked_collapsed() {
        let app = AppRef(0);
        let obj = dep_obj_id(app, 60100);
        let mut routines = vec![abi_routine(&obj, "getcontent", 0, 0)];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(routines.len(), 1);
        assert!(
            !routines[0].abi_overload_collapsed,
            "a lone ABI routine with no id collision must never be marked collapsed"
        );
    }

    /// Two DISTINCT `sig_fp`s (a genuinely non-degenerate ABI overload pair,
    /// e.g. differing OUTER param kind) never collide onto one
    /// `RoutineNodeId` in the first place — both survive as separate nodes,
    /// neither marked (there was no collapse to mark).
    #[test]
    fn abi_distinct_sig_fp_both_survive_unmarked() {
        let app = AppRef(0);
        let obj = dep_obj_id(app, 60103);
        let mut routines = vec![
            abi_routine(&obj, "get", 1, 111),
            abi_routine(&obj, "get", 1, 222),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(
            routines.len(),
            2,
            "distinct sig_fp means distinct RoutineNodeId — no collapse at all"
        );
        assert!(routines.iter().all(|r| !r.abi_overload_collapsed));
    }

    /// A genuine SOURCE re-parse duplicate (same declaration, non-empty
    /// matching `param_sig_key`) collapses exactly like before — but is
    /// NEVER marked `abi_overload_collapsed` (only `TrustTier::SymbolOnly`
    /// entries are eligible), since it is content-identical and trustworthy.
    #[test]
    fn source_duplicate_collapses_but_is_never_marked() {
        let app = AppRef(0);
        let obj = dep_obj_id(app, 51200);
        let mut routines = vec![
            source_routine(&obj, "name", 0, "", 0),
            source_routine(&obj, "name", 0, "", 0),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(routines.len(), 1);
        assert!(
            !routines[0].abi_overload_collapsed,
            "a SOURCE routine must never be marked, even when it collapses \
             on an empty param_sig_key (a genuine 0-arg re-parse duplicate)"
        );
    }

    // -----------------------------------------------------------------------
    // sigfp-and-ambiguous-reclassification plan, Task 2: the
    // `source_overload_aliased` marker's REFRAMED post-Task-2 role —
    // a same-id/different-`param_sig_key` COLLISION GUARD (T2 Step-1(d)).
    // -----------------------------------------------------------------------

    /// Normal case: two genuine same-name/same-arity SOURCE overloads with
    /// DISTINCT `sig_fp` (the ordinary Task 2 outcome — real overloads never
    /// share an id in the first place) never even reach the same dedup run —
    /// both survive UNMARKED. Mirrors `abi_distinct_sig_fp_both_survive_
    /// unmarked` for the source tier.
    #[test]
    fn source_distinct_sig_fp_overloads_survive_unmarked() {
        let app = AppRef(0);
        let obj = dep_obj_id(app, 51201);
        let mut routines = vec![
            source_routine(&obj, "resolve", 1, "integer", 111),
            source_routine(&obj, "resolve", 1, "text", 222),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(
            routines.len(),
            2,
            "distinct sig_fp means distinct RoutineNodeId — no shared run at all"
        );
        assert!(
            routines.iter().all(|r| !r.source_overload_aliased),
            "a normal distinct-id overload pair must NOT be marked \
             source_overload_aliased; got {:?}",
            routines
                .iter()
                .map(|r| r.source_overload_aliased)
                .collect::<Vec<_>>()
        );
    }

    /// Residual collision case: two entries whose `param_sig_key` CONTENT
    /// genuinely differs but whose `sig_fp` nonetheless collides (the
    /// normalization-collision scenario `sig_fp::source_param_sig_fp`'s doc
    /// warns is possible for two SPELLINGS of what a compiler would treat as
    /// the SAME type, e.g. differing internal whitespace — reachable in
    /// practice, see `sig_fp::tests::case_and_whitespace_variants_of_same_
    /// type_collide` for the fingerprint-level proof). Both survive (neither
    /// is a true duplicate), but BOTH are marked `source_overload_aliased`
    /// as a fail-closed COLLISION GUARD — the post-Task-2 role this field
    /// exists for.
    #[test]
    fn source_normalization_collision_marks_both_survivors_collision_guard() {
        let app = AppRef(0);
        let obj = dep_obj_id(app, 51202);
        let mut routines = vec![
            source_routine(&obj, "resolve", 1, "record customer", 999),
            source_routine(&obj, "resolve", 1, "record  customer", 999),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(
            routines.len(),
            2,
            "a same-id/different-param_sig_key run is NOT a true duplicate — \
             both entries must survive"
        );
        assert!(
            routines.iter().all(|r| r.source_overload_aliased),
            "every survivor of a same-id/different-param_sig_key collision \
             run must be marked source_overload_aliased (fail-closed); got {:?}",
            routines
                .iter()
                .map(|r| r.source_overload_aliased)
                .collect::<Vec<_>>()
        );
        assert!(
            routines.iter().all(|r| !r.abi_overload_collapsed),
            "the SOURCE collision guard is distinct from the ABI collapse \
             marker — a source routine must never be abi_overload_collapsed"
        );
    }

    // -----------------------------------------------------------------------
    // Task 3 (preprocessor foundations plan): the dedup interplay half of the
    // both-arms union-read pin. `al_syntax::lower` always emits TWO distinct
    // `RoutineDecl`s for a `#if`/`#else`-split procedure (see
    // `al_syntax::lower::tests::preproc_both_arms_distinct_signature_yield_
    // two_routine_decls`); THIS module's `dedup_routines_preserving_genuine_
    // overloads` is what decides whether they survive as two nodes (distinct
    // param types → distinct `sig_fp` → distinct `RoutineNodeId`, never even
    // reach a shared dedup run) or collapse to one (identical param types →
    // identical `sig_fp` → a true re-parse-shaped duplicate).
    // -----------------------------------------------------------------------

    /// Real AL text (not a hand-built fixture) through the FULL
    /// parse → extract_nodes → dedup pipeline: a `#if`/`#else` procedure pair
    /// with DIFFERING parameter types must survive as two distinct, UNMARKED
    /// `RoutineNode`s.
    #[test]
    fn preproc_both_arms_distinct_signature_yield_two_unmarked_source_overloads() {
        let src = r#"
codeunit 50300 "Preproc Overloads"
{
#if SOME_UNDEFINED_SYMBOL
    procedure Bar(X: Integer)
    begin
    end;
#else
    procedure Bar(Y: Text)
    begin
    end;
#endif
}
"#;
        let file = al_syntax::parse(src);
        let mut objects = Vec::new();
        let mut routines = Vec::new();
        extract_nodes(
            AppRef(0),
            &file,
            TrustTier::Workspace,
            &mut objects,
            &mut routines,
        );
        routines.sort_by(|a, b| a.id.cmp(&b.id));
        dedup_routines_preserving_genuine_overloads(&mut routines);

        let bar: Vec<_> = routines.iter().filter(|r| r.id.name_lc == "bar").collect();
        assert_eq!(
            bar.len(),
            2,
            "both #if/#else Bar arms are genuinely different-signature \
             overloads — both must survive; got: {:?}",
            bar.iter().map(|r| &r.param_sig_key).collect::<Vec<_>>()
        );
        assert_ne!(
            bar[0].id.sig_fp, bar[1].id.sig_fp,
            "Integer vs Text params must fingerprint distinctly"
        );
        assert!(
            bar.iter().all(|r| !r.source_overload_aliased),
            "distinct sig_fp means neither shares a dedup run — never marked"
        );
    }

    /// The other half: IDENTICAL parameter types across both `#if`/`#else`
    /// arms is the union-read's honest "same text, duplicated" case — the two
    /// `RoutineDecl`s share one `RoutineNodeId` (same `sig_fp`) and must
    /// collapse to ONE canonical, UNMARKED survivor (a true duplicate, not an
    /// overload — `source_overload_aliased` must never fire for it).
    #[test]
    fn preproc_same_signature_arms_collapse_to_one_unmarked_survivor() {
        let src = r#"
codeunit 50301 "Preproc Dup Sig"
{
#if SOME_UNDEFINED_SYMBOL
    procedure Baz(X: Integer)
    begin
    end;
#else
    procedure Baz(X: Integer)
    begin
    end;
#endif
}
"#;
        let file = al_syntax::parse(src);
        let mut objects = Vec::new();
        let mut routines = Vec::new();
        extract_nodes(
            AppRef(0),
            &file,
            TrustTier::Workspace,
            &mut objects,
            &mut routines,
        );
        routines.sort_by(|a, b| a.id.cmp(&b.id));
        dedup_routines_preserving_genuine_overloads(&mut routines);

        let baz: Vec<_> = routines.iter().filter(|r| r.id.name_lc == "baz").collect();
        assert_eq!(
            baz.len(),
            1,
            "identical-signature #if/#else arms are the SAME procedure \
             textually duplicated by the union-read — must collapse to one \
             canonical entry, not survive as two"
        );
        assert!(
            !baz[0].source_overload_aliased,
            "a true re-parse-shaped duplicate must never be marked \
             source_overload_aliased (that marker is for genuine overload \
             collisions only)"
        );
    }

    /// Review Focus 3: the same non-primary app present TWICE (workspace
    /// multi-app source AND embedded dependency) must reduce, through the
    /// summaries + Step 4's sort/dedup, to exactly `build_dep_layer`'s nodes,
    /// and the summaries' meta must equal the frozen map taken from the trees.
    #[test]
    fn sibling_app_summaries_reduce_to_the_layer_nodes_and_frozen_meta() {
        use crate::program::dep_summary::tests::{
            DEP_FILES, app_id, old_frozen_tier, unit, ws_unit,
        };
        let (ws, dep) = (app_id("Ws"), app_id("Dep"));
        let snap = AppSetSnapshot {
            apps: vec![
                ws_unit(&ws),
                unit(&dep, TrustTier::EmbeddedSource, &DEP_FILES),
                unit(&dep, TrustTier::Workspace, &DEP_FILES),
            ],
            workspace_app: ws.clone(),
            world: World::Closed,
        };
        let cache = AbiCache::new();
        let parsed = parse_snapshot(&snap);
        let layer = build_dep_layer(&snap, &cache, &parsed);

        let units: Vec<DepUnitSummary> = parsed
            .iter()
            .filter(|u| u.app != snap.workspace_app)
            .map(|u| {
                let app = layer.apps.find(&u.app).unwrap();
                DepUnitSummary {
                    app: u.app.clone(),
                    files: u
                        .files
                        .iter()
                        .map(|pf| {
                            summarize_file(app, pf.provenance.tier, &pf.virtual_path, &pf.file)
                        })
                        .collect(),
                }
            })
            .collect();
        assert_eq!(units.len(), 2, "the sibling must really appear twice");

        let mut objects = Vec::new();
        let mut routines = Vec::new();
        let mut dep_meta = HashMap::new();
        for (unit, f) in (1u32..).zip(units.iter().flat_map(|u| &u.files)) {
            objects.extend(f.objects.iter().cloned());
            // Step 2 numbers every file across all apps as its source unit.
            routines.extend(f.routines.iter().cloned().map(|mut r| {
                r.source_unit = std::num::NonZeroU32::new(unit);
                r
            }));
            dep_meta.extend(f.routine_meta.iter().cloned());
        }
        let raw_routines = routines.len();
        objects.sort_by(|a, b| a.id.cmp(&b.id));
        dedup_objects(&mut objects);
        routines.sort_by(|a, b| a.id.cmp(&b.id));
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert!(routines.len() < raw_routines, "dedup must have fired");
        assert_eq!(objects, *layer.dep_objects);
        assert_eq!(routines, *layer.dep_routines);

        let graph = build_program_graph_from_parsed(&snap, &cache, &parsed);
        let primary = graph.apps.find(&ws).unwrap();
        assert_eq!(dep_meta, old_frozen_tier(&graph, &parsed, primary));
    }

    // -----------------------------------------------------------------------
    // Issue #84: in-place dedup (D1) and the count-first step 2b (D2).
    // -----------------------------------------------------------------------

    /// D1: the in-place dedup keeps the same survivors, in the same order,
    /// with the same marks and build context as the drain-and-rebuild it
    /// replaced. The list is hand-built and already sorted: each run of
    /// exact duplicates (`Drop`) sits directly before a collapsed run and
    /// before an aliased run, so a verdict iterator that fails to advance on
    /// every element misaligns every later survivor.
    #[test]
    fn in_place_dedup_keeps_order_marks_and_context_intersection() {
        let obj = dep_obj_id(AppRef(0), 1);
        let ctx = |entries: &[(&str, bool)]| -> Box<[(String, bool)]> {
            entries.iter().map(|(s, b)| (s.to_string(), *b)).collect()
        };
        let with = |mut r: RoutineNode, ret: &str, context: Box<[(String, bool)]>| {
            r.return_type = Some(ret.into());
            r.preproc_context = context;
            r
        };
        let mut abi_b1 = abi_routine(&obj, "b", 1, 20);
        abi_b1.abi_params = AbiParams::Complete(vec![]);
        let mut routines = vec![
            // Run "a": exact source duplicates whose build contexts differ.
            with(
                source_routine(&obj, "a", 1, "Integer", 10),
                "A1",
                ctx(&[("CLEAN", true), ("X", true)]),
            ),
            with(
                source_routine(&obj, "a", 1, "Integer", 10),
                "A2",
                ctx(&[("CLEAN", true)]),
            ),
            // Run "b": two raw SymbolOnly entries sharing one id (collapse).
            with(abi_b1, "B1", ctx(&[])),
            with(abi_routine(&obj, "b", 1, 20), "B2", ctx(&[])),
            // Run "c": exact source duplicates with one context.
            with(
                source_routine(&obj, "c", 1, "Text", 30),
                "C1",
                ctx(&[("Z", true)]),
            ),
            with(
                source_routine(&obj, "c", 1, "Text", 30),
                "C2",
                ctx(&[("Z", true)]),
            ),
            // Run "d": source aliases, one id, two distinct keys.
            with(source_routine(&obj, "d", 1, "Integer", 40), "D1", ctx(&[])),
            with(source_routine(&obj, "d", 1, "Text", 40), "D2", ctx(&[])),
            // Run "e": a plain single.
            with(source_routine(&obj, "e", 0, "", 50), "E", ctx(&[])),
        ];
        assert!(
            routines.is_sorted_by(|a, b| a.id <= b.id),
            "the fixture must already be sorted, as step 4 leaves it"
        );

        let buffer_before = routines.as_ptr();
        dedup_routines_preserving_genuine_overloads(&mut routines);
        assert_eq!(
            routines.as_ptr(),
            buffer_before,
            "the dedup must reuse the buffer (in place), not build a second list"
        );

        let projection: Vec<_> = routines
            .iter()
            .map(|r| {
                (
                    r.id.name_lc.to_string(),
                    r.id.sig_fp,
                    r.param_sig_key.to_string(),
                    r.return_type.as_ref().map(|s| s.to_string()),
                    r.preproc_context.to_vec(),
                    r.abi_overload_collapsed,
                    r.source_overload_aliased,
                    match r.abi_params {
                        AbiParams::Complete(_) => "Complete",
                        AbiParams::Missing => "Missing",
                        AbiParams::CollapsedUntrusted => "CollapsedUntrusted",
                    },
                )
            })
            .collect();
        let s = |v: &str| v.to_string();
        assert_eq!(
            projection,
            vec![
                // #264: the copies' return types differ (A1, A2), so the
                // survivor has none.
                (
                    s("a"),
                    10,
                    s("Integer"),
                    None,
                    vec![(s("CLEAN"), true)],
                    false,
                    false,
                    "Missing"
                ),
                (
                    s("b"),
                    20,
                    s(""),
                    Some(s("B1")),
                    vec![],
                    true,
                    false,
                    "CollapsedUntrusted"
                ),
                (
                    s("c"),
                    30,
                    s("Text"),
                    None,
                    vec![(s("Z"), true)],
                    false,
                    false,
                    "Missing"
                ),
                (
                    s("d"),
                    40,
                    s("Integer"),
                    Some(s("D1")),
                    vec![],
                    false,
                    true,
                    "Missing"
                ),
                (
                    s("d"),
                    40,
                    s("Text"),
                    Some(s("D2")),
                    vec![],
                    false,
                    true,
                    "Missing"
                ),
                (
                    s("e"),
                    50,
                    s(""),
                    Some(s("E")),
                    vec![],
                    false,
                    false,
                    "Missing"
                ),
            ]
        );
    }

    /// A SymbolOnly dependency unit (no source) with an optional `.app` path.
    fn symbol_only_unit(id: &AppId, app_path: Option<&str>) -> AppUnit {
        AppUnit {
            id: id.clone(),
            provenance: Provenance {
                app: id.clone(),
                tier: TrustTier::SymbolOnly,
                content_hash: String::new(),
            },
            source: None,
            compilation: CompilationContext::default(),
            declared_deps: vec![],
            internals_visible_to: vec![],
            abi: None,
            app_path: app_path.map(std::path::PathBuf::from),
            app_stamp: None,
            app_image: None,
        }
    }

    /// D2: the up-front reservation over a source dependency (step 2) and
    /// seeded SymbolOnly units interleaved with unseeded, failing ones
    /// (step 2b). The layer's nodes, the ingest errors (in unit order), the
    /// number of real loads, and both buffers' capacities are all stated
    /// literally. The raw totals (objects 2 + 2 + 1 = 5, routines
    /// 2 + 3 + 2 = 7) are off the doubling path: `ObjectNode` is large
    /// enough that Vec's smallest non-zero capacity is 4, so growth gives
    /// 4 or 8, never 5. The object list's dedup keeps its capacity, so the
    /// object capacity equals 5 only when one reservation before step 2
    /// counted both steps. The routine capacity equals the pre-dedup length
    /// 7 (the dedup's `shrink_to`, see D4), which hides how it was reserved;
    /// the `debug_assert`s at the end of step 2b check that in this test.
    #[test]
    fn dep_nodes_count_first_keeps_contents_errors_and_exact_capacity() {
        let app_id = |name: &str| AppId {
            guid: format!("guid-{name}"),
            ..layer_split_app_id(name)
        };
        let (ws, s1, u1, s2, u2, src) = (
            app_id("Ws"),
            app_id("S1"),
            app_id("U1"),
            app_id("S2"),
            app_id("U2"),
            app_id("Src"),
        );
        let cache = AbiCache::new();
        let seed = |id: &AppId, json: &str| {
            let abi = crate::engine::deps::symbol_reference::parse_symbol_reference(json);
            assert!(abi.error.is_none(), "{:?}", abi.error);
            cache.seed(
                &id.guid,
                &id.name,
                &id.publisher,
                &id.version,
                Arc::new(abi),
            );
        };
        // S1: 3 routines over 2 objects; S2: 2 routines on 1 object.
        seed(
            &s1,
            r#"{"Codeunits":[{"Id":1,"Name":"A","Methods":[{"Name":"P1","Parameters":[]},{"Name":"P2","Parameters":[]}]},{"Id":2,"Name":"B","Methods":[{"Name":"Q","Parameters":[]}]}]}"#,
        );
        seed(
            &s2,
            r#"{"Codeunits":[{"Id":5,"Name":"C","Methods":[{"Name":"R1","Parameters":[]},{"Name":"R2","Parameters":[]}]}]}"#,
        );
        let snap = AppSetSnapshot {
            apps: vec![
                layer_split_source_unit(&ws, TrustTier::Workspace, vec![]),
                symbol_only_unit(&s1, None),
                symbol_only_unit(&u1, Some("Z:/issue84/missing-u1.app")),
                symbol_only_unit(&s2, None),
                symbol_only_unit(&u2, Some("Z:/issue84/missing-u2.app")),
                // A source dependency: its nodes come through step 2.
                layer_split_source_unit(
                    &src,
                    TrustTier::EmbeddedSource,
                    vec![
                        (
                            "Src.Codeunit.al",
                            "codeunit 9 Src\n{\n    procedure X1()\n    begin\n    end;\n\n    procedure X2()\n    begin\n    end;\n}\n",
                        ),
                        // A second, routine-less object puts the object
                        // total at 5, off Vec's growth path (4, 8).
                        ("Src2.Codeunit.al", "codeunit 10 Src2\n{\n}\n"),
                    ],
                ),
            ],
            workspace_app: ws.clone(),
            world: World::Closed,
        };

        let layer = build_dep_layer(&snap, &cache, &parse_snapshot(&snap));

        assert_eq!(
            layer
                .dep_objects
                .iter()
                .map(|o| o.id.clone())
                .collect::<Vec<_>>(),
            vec![
                dep_obj_id(AppRef(1), 1),
                dep_obj_id(AppRef(1), 2),
                dep_obj_id(AppRef(3), 5),
                dep_obj_id(AppRef(5), 9),
                dep_obj_id(AppRef(5), 10),
            ]
        );
        assert_eq!(
            layer
                .dep_routines
                .iter()
                .map(|r| (r.id.object.clone(), r.id.name_lc.to_string()))
                .collect::<Vec<_>>(),
            vec![
                (dep_obj_id(AppRef(1), 1), "p1".to_string()),
                (dep_obj_id(AppRef(1), 1), "p2".to_string()),
                (dep_obj_id(AppRef(1), 2), "q".to_string()),
                (dep_obj_id(AppRef(3), 5), "r1".to_string()),
                (dep_obj_id(AppRef(3), 5), "r2".to_string()),
                (dep_obj_id(AppRef(5), 9), "x1".to_string()),
                (dep_obj_id(AppRef(5), 9), "x2".to_string()),
            ]
        );
        assert_eq!(
            layer
                .abi_ingest_errors
                .iter()
                .map(|e| (e.app, e.message.split(".app:").next().unwrap()))
                .collect::<Vec<_>>(),
            vec![
                (AppRef(2), "failed to read Z:/issue84/missing-u1"),
                (AppRef(4), "failed to read Z:/issue84/missing-u2"),
            ]
        );
        assert_eq!(
            cache.parse_count.load(std::sync::atomic::Ordering::Relaxed),
            2,
            "each unseeded unit is loaded exactly once"
        );
        // Relies on std's current exact `with_capacity` and `shrink_to` (the
        // docs promise only "at least" that capacity).
        assert_eq!(
            layer.dep_objects.capacity(),
            5,
            "one reservation before step 2 covers the source and ABI object totals"
        );
        assert_eq!(
            layer.dep_routines.capacity(),
            7,
            "the routine list ends at its raw (pre-dedup) total, as master's rebuild did"
        );
    }

    /// D4: the in-place dedup trims growth slack to the pre-dedup length,
    /// the capacity master's `with_capacity(len)` rebuild had. The list is
    /// hand-built with twice the room it needs (as `extract_nodes`'s
    /// doubling leaves the workspace list) and carries one exact duplicate,
    /// so the survivors (3) are fewer than the pre-dedup length (4).
    #[test]
    fn in_place_dedup_trims_slack_to_the_pre_dedup_length() {
        let obj = dep_obj_id(AppRef(0), 1);
        let n = 4;
        let mut routines = Vec::with_capacity(2 * n);
        routines.extend([
            source_routine(&obj, "a", 1, "Integer", 10),
            source_routine(&obj, "a", 1, "Integer", 10),
            source_routine(&obj, "b", 0, "", 20),
            source_routine(&obj, "c", 0, "", 30),
        ]);
        assert_eq!(routines.len(), n);
        assert!(routines.capacity() >= 2 * n, "the fixture must carry slack");

        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(routines.len(), 3, "the exact duplicate is dropped");
        assert_eq!(
            routines.capacity(),
            n,
            "the dedup trims to the pre-dedup length, not to the survivors or the slack"
        );
    }

    // -----------------------------------------------------------------------
    // Issue #103: a same-signature `#if` duplicate's survivor carries the
    // event facts of EVERY copy (D1), not only the first arm's.
    // -----------------------------------------------------------------------

    use crate::program::resolve::event::ParsedSubscriberArgs;

    /// Parse `src` as ONE file, extract its nodes, stamp their source unit,
    /// sort and dedup them exactly as the workspace build does, and return
    /// the single survivor named `name_lc`.
    fn dedup_survivor(src: &str, name_lc: &str) -> RoutineNode {
        let file = al_syntax::parse(src);
        let mut objects = Vec::new();
        let mut routines = Vec::new();
        extract_nodes(
            AppRef(0),
            &file,
            TrustTier::Workspace,
            &mut objects,
            &mut routines,
        );
        // One file: one source unit, as `assemble_program_graph` stamps it.
        for r in &mut routines {
            r.source_unit = std::num::NonZeroU32::new(1);
        }
        let raw = routines
            .iter()
            .filter(|r| *r.id.name_lc == *name_lc)
            .count();
        assert!(
            raw >= 2,
            "precondition: the fixture must hold >= 2 copies of {name_lc}, got {raw}"
        );
        routines.sort_by(|a, b| a.id.cmp(&b.id));
        dedup_routines_preserving_genuine_overloads(&mut routines);
        let mut hits: Vec<RoutineNode> = routines
            .into_iter()
            .filter(|r| *r.id.name_lc == *name_lc)
            .collect();
        assert_eq!(hits.len(), 1, "the copies must collapse to one survivor");
        hits.pop().unwrap()
    }

    fn subscribed_events(r: &RoutineNode) -> Vec<String> {
        r.event_subscribers
            .iter()
            .map(|s| s.event_name.to_string())
            .collect()
    }

    /// A subscription to codeunit "Pub"'s `event`, with the given
    /// `SkipOnMissingLicense` flag.
    fn subscription(event: &str, skip_on_missing_license: bool) -> ParsedSubscriberArgs {
        ParsedSubscriberArgs {
            publisher_object_type: "codeunit".into(),
            publisher_name: "pub".into(),
            publisher_id: None,
            event_name: event.into(),
            element: None,
            skip_on_missing_license,
            skip_on_missing_permission: false,
            element_text: None,
            builds: Default::default(),
        }
    }

    /// A1: the issue's reproducer. `H` subscribes `OnA` in one arm and `OnB`
    /// in the other; the survivor carries both, in document order.
    #[test]
    fn if_duplicate_survivor_unions_the_subscriptions_of_both_arms() {
        let h = dedup_survivor(
            r#"
codeunit 50103 "Repro Pub"
{
    [IntegrationEvent(false, false)]
    local procedure OnA()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnB()
    begin
    end;

#if XSYM
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Pub", 'OnA', '', false, false)]
    local procedure H()
    begin
        Commit();
    end;
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Pub", 'OnB', '', false, false)]
    local procedure H()
    begin
        Commit();
    end;
#endif
}
"#,
            "h",
        );
        assert_eq!(subscribed_events(&h), ["ona", "onb"]);
    }

    /// A1b: two arms that subscribe the SAME event give ONE entry.
    #[test]
    fn if_duplicate_survivor_keeps_one_entry_for_a_shared_subscription() {
        let h = dedup_survivor(
            r#"
codeunit 50104 "Repro Same"
{
    [IntegrationEvent(false, false)]
    local procedure OnA()
    begin
    end;

#if XSYM
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Same", 'OnA', '', false, false)]
    local procedure H()
    begin
    end;
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Same", 'OnA', '', false, false)]
    local procedure H()
    begin
        Commit();
    end;
#endif
}
"#,
            "h",
        );
        assert_eq!(subscribed_events(&h), ["ona"]);
    }

    /// A1c: three arms (`#if A … #elif B … #else …`) give the union of all
    /// three, in document order.
    #[test]
    fn if_elif_else_survivor_unions_all_three_arms() {
        let h = dedup_survivor(
            r#"
codeunit 50105 "Repro Three"
{
    [IntegrationEvent(false, false)]
    local procedure OnA()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnB()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnC()
    begin
    end;

#if A
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Three", 'OnA', '', false, false)]
    local procedure H()
    begin
    end;
#elif B
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Three", 'OnB', '', false, false)]
    local procedure H()
    begin
    end;
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Three", 'OnC', '', false, false)]
    local procedure H()
    begin
    end;
#endif
}
"#,
            "h",
        );
        assert_eq!(subscribed_events(&h), ["ona", "onb", "onc"]);
    }

    /// A3: arm 1 is a plain procedure, arm 2 the `[IntegrationEvent]`
    /// publisher (the `ws3` shape). Any publisher arm makes the survivor a
    /// publisher, and its `IncludeSender` comes from the publisher arms only.
    #[test]
    fn if_duplicate_survivor_is_a_publisher_when_any_arm_is() {
        let on_a = dedup_survivor(
            r#"
codeunit 50106 "Repro Pubness"
{
#if XSYM
    local procedure OnA()
    begin
    end;
#else
    [IntegrationEvent(false, false)]
    local procedure OnA()
    begin
    end;
#endif
}
"#,
            "ona",
        );
        assert_eq!(on_a.publisher_kind, Some(PublisherKind::Integration));
        assert_eq!(
            on_a.include_sender,
            Some(false),
            "the plain arm carries no IncludeSender; the publisher arm's value stands"
        );
    }

    /// A3b: publisher arms that disagree on `IncludeSender` give `Some(true)`
    /// (some build passes the Sender); arms that agree keep their value. In
    /// the disagreeing case a Sender-capturing subscriber (publisher arity
    /// 0, subscriber arity 1) binds, and is not an unknown-`IncludeSender`
    /// `+1` subscriber.
    #[test]
    fn if_duplicate_publisher_include_sender_is_true_when_any_arm_is() {
        let src = |first: bool, second: bool| {
            format!(
                r#"
codeunit 50107 "Repro Sender"
{{
#if XSYM
    [IntegrationEvent({first}, false)]
    local procedure OnA()
    begin
    end;
#else
    [IntegrationEvent({second}, false)]
    local procedure OnA()
    begin
    end;
#endif

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Sender", 'OnA', '', false, false)]
    local procedure H(Sender: Codeunit "Repro Sender")
    begin
    end;
}}
"#
            )
        };
        assert_eq!(
            dedup_survivor(&src(true, false), "ona").include_sender,
            Some(true)
        );
        assert_eq!(
            dedup_survivor(&src(false, true), "ona").include_sender,
            Some(true)
        );
        assert_eq!(
            dedup_survivor(&src(true, true), "ona").include_sender,
            Some(true)
        );
        assert_eq!(
            dedup_survivor(&src(false, false), "ona").include_sender,
            Some(false)
        );

        // The disagreeing case, end to end: H(Sender) binds to OnA.
        let ws_id = layer_split_app_id("ReproSender");
        let snap = AppSetSnapshot {
            apps: vec![layer_split_source_unit(
                &ws_id,
                TrustTier::Workspace,
                vec![("Sender.al", &src(false, true))],
            )],
            workspace_app: ws_id.clone(),
            world: World::Closed,
        };
        let g = build_program_graph(&snap, &AbiCache::new());
        let index = crate::program::resolve::index::SubscriberIndex::build(&g);
        let outcomes: Vec<(&str, bool)> = index
            .subscriptions()
            .iter()
            .map(|s| {
                (
                    &*s.subscriber.name_lc,
                    matches!(
                        &s.outcome,
                        crate::program::resolve::index::SubscriptionOutcome::Bound(p)
                            if &*p.name_lc == "ona"
                    ),
                )
            })
            .collect();
        assert_eq!(outcomes, [("h", true)], "H(Sender) binds to OnA");
        assert_eq!(
            crate::program::resolve::index::count_unknown_include_sender_plus1_subscribers(&g),
            0
        );
    }

    /// Stamp `r` as extracted from source unit (file) `unit` (0-based here;
    /// the field is 1-based).
    fn in_unit(mut r: RoutineNode, unit: u32) -> RoutineNode {
        r.source_unit = std::num::NonZeroU32::new(unit + 1);
        r
    }

    /// A4: the survivor's OWN list is kept as it is (its duplicate entry
    /// included, so its ordinals do not move); a later arm only appends
    /// what the merged list does not hold yet. A routine with no duplicate
    /// is unchanged.
    #[test]
    fn dedup_keeps_the_survivors_own_subscriptions_and_single_copies_unchanged() {
        let obj = dep_obj_id(AppRef(0), 51210);
        let mut first = in_unit(source_routine(&obj, "h", 0, "", 0), 0);
        first.event_subscribers = vec![subscription("ona", false), subscription("ona", false)];
        let mut second = in_unit(source_routine(&obj, "h", 0, "", 0), 0);
        second.event_subscribers = vec![subscription("ona", false), subscription("onb", false)];
        let mut single = source_routine(&obj, "k", 0, "", 0);
        single.event_subscribers = vec![subscription("onc", false), subscription("onc", false)];
        single.publisher_kind = Some(PublisherKind::Business);
        single.include_sender = Some(true);
        let mut routines = vec![first, second, single.clone()];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(routines.len(), 2);
        assert_eq!(subscribed_events(&routines[0]), ["ona", "ona", "onb"]);
        assert_eq!(routines[1], single, "a single-copy run is unchanged");
    }

    /// A6: a hand-stated aliased pair — the SAME `RoutineNodeId` (forced
    /// equal `sig_fp`) under two different `param_sig_key`s, as
    /// `Record Customer` vs `Record  Customer` can reach in real AL. They are
    /// two genuine overloads, never merged: each survivor keeps only its own
    /// subscription.
    #[test]
    fn aliased_overloads_never_share_subscriptions() {
        let obj = dep_obj_id(AppRef(0), 51211);
        // One file, so only the key separates them.
        let mut a = in_unit(source_routine(&obj, "h", 1, "record customer", 999), 0);
        a.event_subscribers = vec![subscription("ona", false)];
        let mut b = in_unit(source_routine(&obj, "h", 1, "record  customer", 999), 0);
        b.event_subscribers = vec![subscription("onb", false)];
        assert_eq!(a.id, b.id, "precondition: one id");
        assert_ne!(a.param_sig_key, b.param_sig_key, "precondition: two keys");
        let mut routines = vec![a, b];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(routines.len(), 2);
        assert_eq!(subscribed_events(&routines[0]), ["ona"]);
        assert_eq!(subscribed_events(&routines[1]), ["onb"]);
        assert!(routines.iter().all(|r| r.source_overload_aliased));
    }

    /// A6b: two arms that subscribe the same event with different skip flags
    /// keep both entries on the node; `SubscriberIndex` wires them as one
    /// subscription (#104).
    #[test]
    fn same_event_with_different_skip_flags_keeps_two_entries() {
        let obj = dep_obj_id(AppRef(0), 51212);
        let mut a = in_unit(source_routine(&obj, "h", 0, "", 0), 0);
        a.event_subscribers = vec![subscription("ona", false)];
        let mut b = in_unit(source_routine(&obj, "h", 0, "", 0), 0);
        b.event_subscribers = vec![subscription("ona", true)];
        let mut routines = vec![a, b];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(routines.len(), 1);
        assert_eq!(
            routines[0].event_subscribers,
            [subscription("ona", false), subscription("ona", true)]
        );
    }

    /// A copy of `h` from source unit `unit`, under `#if X` (`Some(true)`),
    /// its `#else` (`Some(false)`) or unconditional (`None`), subscribing
    /// `event`.
    fn h_copy(obj: &ObjectNodeId, unit: u32, x: Option<bool>, event: &str) -> RoutineNode {
        let mut r = in_unit(source_routine(obj, "h", 0, "", 0), unit);
        r.preproc_context = x
            .map(|d| vec![("X".to_string(), d)])
            .unwrap_or_default()
            .into_boxed_slice();
        r.event_subscribers = vec![subscription(event, false)];
        r
    }

    /// The #103 final panel's case b, decided again (engine limits B2, wave 2
    /// final review): file 1 holds only the `#if X` arm, file 2 holds `#else`
    /// and then `#if X` again. One app's copies of one routine are
    /// alternatives wherever they sit, so every copy's subscriptions are
    /// possible (a stale second read adds possible ones; first-wins could
    /// lose the current file's). An unconditional copy in each of two files
    /// is unioned too. Copies with no source unit at all are merged with
    /// nothing.
    #[test]
    fn copies_from_a_second_file_add_their_subscriptions() {
        let obj = dep_obj_id(AppRef(0), 51213);
        let mut routines = vec![
            h_copy(&obj, 0, Some(true), "ona"),
            h_copy(&obj, 1, Some(false), "onstale"),
            h_copy(&obj, 1, Some(true), "onold"),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);
        assert_eq!(routines.len(), 1);
        assert_eq!(subscribed_events(&routines[0]), ["ona", "onstale", "onold"]);

        let mut routines = vec![
            h_copy(&obj, 0, None, "ona"),
            h_copy(&obj, 1, None, "onstale"),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);
        assert_eq!(subscribed_events(&routines[0]), ["ona", "onstale"]);

        // Copies no build stamped have no known file: merged with nothing.
        let unstamped = |x: bool, event: &str| RoutineNode {
            source_unit: None,
            ..h_copy(&obj, 0, Some(x), event)
        };
        let mut routines = vec![unstamped(true, "ona"), unstamped(false, "onb")];
        dedup_routines_preserving_genuine_overloads(&mut routines);
        assert_eq!(subscribed_events(&routines[0]), ["ona"]);
    }

    /// Case d, decided again (engine limits B2, wave 2 final review): two
    /// files that each hold ONE arm, with opposite conditions (`#if X` in
    /// one, `#if not X` in the other), are two builds of one routine, exactly
    /// like the same two arms in one file: unioned. First-wins lost the
    /// second file's subscription in every build.
    #[test]
    fn opposite_arms_in_two_files_are_merged() {
        let obj = dep_obj_id(AppRef(0), 51214);
        let mut routines = vec![
            h_copy(&obj, 0, Some(true), "ona"),
            h_copy(&obj, 1, Some(false), "onb"),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);
        assert_eq!(subscribed_events(&routines[0]), ["ona", "onb"]);

        let mut routines = vec![
            h_copy(&obj, 0, Some(true), "ona"),
            h_copy(&obj, 0, Some(false), "onb"),
        ];
        dedup_routines_preserving_genuine_overloads(&mut routines);
        assert_eq!(subscribed_events(&routines[0]), ["ona", "onb"]);
    }

    /// Case c: an arm whose condition the lowerer cannot decide
    /// (`#if A or B`) is still an arm of the one file: unioned.
    #[test]
    fn undecidable_if_arm_is_unioned() {
        let h = dedup_survivor(
            r#"
codeunit 50108 "Repro Or"
{
    [IntegrationEvent(false, false)]
    local procedure OnA()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnB()
    begin
    end;

#if A or B
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Or", 'OnA', '', false, false)]
    local procedure H()
    begin
    end;
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Or", 'OnB', '', false, false)]
    local procedure H()
    begin
    end;
#endif
}
"#,
            "h",
        );
        assert_eq!(subscribed_events(&h), ["ona", "onb"]);
    }

    /// Case a: ONE file holds two complete declarations of the object under
    /// a top-level `#if X` / `#else`, each with a different subscriber. The
    /// lowerer gives the routines no build condition, but they share the
    /// file, so the survivor carries both subscriptions.
    #[test]
    fn whole_object_if_duplicate_in_one_file_is_unioned() {
        let h = dedup_survivor(
            r#"
codeunit 50109 "Repro Obj Pub"
{
    [IntegrationEvent(false, false)]
    local procedure OnA()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnB()
    begin
    end;
}

#if X
codeunit 50110 "Repro Obj Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Obj Pub", 'OnA', '', false, false)]
    local procedure H()
    begin
    end;
}
#else
codeunit 50110 "Repro Obj Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Repro Obj Pub", 'OnB', '', false, false)]
    local procedure H()
    begin
    end;
}
#endif
"#,
            "h",
        );
        assert_eq!(subscribed_events(&h), ["ona", "onb"]);
    }

    /// A6c: an ABI `KeepCollapsed` run groups genuinely different overloads
    /// under one empty key, so its survivor's event facts are NOT merged:
    /// only the collapse marks change. Both rows are hand-stamped with ONE
    /// source unit (an ABI row has none in a real build), so only the tier
    /// guard keeps them apart.
    #[test]
    fn abi_collapsed_survivor_keeps_its_own_event_facts() {
        let obj = dep_obj_id(AppRef(0), 60210);
        let mut a = in_unit(abi_routine(&obj, "onx", 1, 777), 0);
        a.publisher_kind = Some(PublisherKind::Integration);
        a.include_sender = Some(true);
        let mut b = in_unit(abi_routine(&obj, "onx", 1, 777), 0);
        b.publisher_kind = Some(PublisherKind::Business);
        b.include_sender = Some(false);
        b.event_subscribers = vec![subscription("ona", false)];
        let mut want = a.clone();
        want.abi_overload_collapsed = true;
        want.abi_params = AbiParams::CollapsedUntrusted;
        let mut routines = vec![a, b];
        dedup_routines_preserving_genuine_overloads(&mut routines);

        assert_eq!(routines, [want]);
    }

    /// T16/T33 (#264): two copies of one enum object (two whole-object `#if`
    /// arms), one closed and one extensible, merge to an OPEN object with no
    /// implementations, in either order. Stated precondition: equal ids and
    /// the closure fields by assignment.
    #[test]
    fn dedup_objects_ands_closed_enum_and_clears_impls() {
        use crate::program::node_extract::ObjectRef;
        let mut closed = crate::program::node_extract::test_fixtures::fully_populated_object_node();
        closed.closed_enum = true;
        closed.enum_impls = vec![("i".into(), ObjectRef::Id(50100))];
        let mut open = closed.clone();
        open.closed_enum = false;
        open.enum_impls = Vec::new();
        for pair in [[closed.clone(), open.clone()], [open, closed]] {
            let mut objects = pair.to_vec();
            dedup_objects(&mut objects);
            assert_eq!(objects.len(), 1);
            assert!(!objects[0].closed_enum);
            assert!(
                objects[0].enum_impls.is_empty(),
                "{:?}",
                objects[0].enum_impls
            );
        }
    }

    /// ENG-682 (review): two copies in two files, one of them with a parse error: the object may
    /// have lost members, whichever copy comes first. Break: drop the `parse_incomplete` line.
    #[test]
    fn dedup_objects_is_incomplete_when_any_copy_is() {
        let mut clean = crate::program::node_extract::test_fixtures::fully_populated_object_node();
        clean.parse_incomplete = false;
        let mut damaged = clean.clone();
        damaged.parse_incomplete = true;
        for pair in [[clean.clone(), damaged.clone()], [damaged, clean]] {
            let mut objects = pair.to_vec();
            dedup_objects(&mut objects);
            assert_eq!(objects.len(), 1);
            assert!(objects[0].parse_incomplete);
        }
    }

    /// ENG-682 (review): of two plain copies in two files, a column that only one has is
    /// `conditional`, whichever copy comes first; one that both have stays one plain column, and
    /// a third copy adds no second entry. Break: do not set `conditional`; `is_none_or` to
    /// `is_some_and`.
    #[test]
    fn dedup_objects_marks_a_query_column_one_copy_lacks() {
        use crate::program::node_extract::ObjectRef;
        let copy = |names: &[&str]| {
            let mut o = crate::program::node_extract::test_fixtures::fully_populated_object_node();
            o.query_columns = names
                .iter()
                .map(|n| QueryColumnNode {
                    name_lc: (*n).into(),
                    source_table: ObjectRef::Id(1),
                    field_lc: "f".into(),
                    conditional: false,
                })
                .collect();
            o
        };
        let (short, long) = (copy(&["k"]), copy(&["k", "open"]));
        for copies in [
            vec![short.clone(), long.clone()],
            vec![long.clone(), short.clone()],
            vec![short, long.clone(), long],
        ] {
            let mut objects = copies;
            dedup_objects(&mut objects);
            assert_eq!(objects.len(), 1);
            let got: Vec<(&str, bool)> = objects[0]
                .query_columns
                .iter()
                .map(|c| (c.name_lc.as_ref(), c.conditional))
                .collect();
            assert_eq!(got, [("k", false), ("open", true)]);
        }
    }

    /// Two closed copies keep the union of their implementations.
    #[test]
    fn dedup_objects_unions_impls_of_closed_copies() {
        use crate::program::node_extract::ObjectRef;
        let mut a = crate::program::node_extract::test_fixtures::fully_populated_object_node();
        a.closed_enum = true;
        a.enum_impls = vec![("i".into(), ObjectRef::Id(1))];
        let mut b = a.clone();
        b.enum_impls = vec![
            ("i".into(), ObjectRef::Id(1)),
            ("i".into(), ObjectRef::Id(2)),
        ];
        let mut objects = vec![a, b];
        dedup_objects(&mut objects);
        assert_eq!(objects.len(), 1);
        assert!(objects[0].closed_enum);
        assert_eq!(
            objects[0].enum_impls,
            [
                ("i".into(), ObjectRef::Id(1)),
                ("i".into(), ObjectRef::Id(2))
            ]
        );
    }

    /// ENG-1201: one loaded object of the base's name is the base; of several, none is known to be, but
    /// for the live one of moved ones. The extension's app depends on `near`, which depends on `far`.
    ///
    /// Break, one at a time in `mark_shared_bases` and `surely_live`: each condition; its own row fails.
    #[test]
    fn a_base_name_says_one_object_or_none() {
        use crate::program::dep_summary::tests::{app_id, unit};
        const LIVE: &str = "namespace N;\ntable 50100 T { }\n";
        const GONE: &str = "namespace N;\ntable 50100 T { ObsoleteState = Moved; }\n";
        const INTERNAL: &str = "namespace N;\ntable 50100 T { Access = Internal; }\n";
        const ELSEWHERE: &str = "namespace Other;\ntable 50100 T { }\n";
        const GONE_IN_ONE: &str =
            "namespace N;\ntable 50100 T {\n#if A\nObsoleteState = Moved;\n#endif\n}\n";
        const INTERNAL_IN_ONE: &str =
            "namespace N;\ntable 50100 T {\n#if A\nAccess = Internal;\n#endif\n}\n";
        const INTERNAL_COPY: &str = "namespace N;\n#if A\ntable 50100 T { Access = Internal; }\n\
                                     #else\ntable 50100 T { }\n#endif\n";
        const RENAMED: &str =
            "namespace N;\n#if A\ntable 50100 T\n#else\ntable 50100 U\n#endif\n{ }\n";
        const IN_ONE: &str = "namespace N;\n#if A\ntable 50100 T { }\n#endif\n";
        // The other build's copy of `IN_ONE`'s table, beside the extension.
        const COPY_ELSEWHERE: &str = "namespace X;\nusing N;\ntableextension 50101 E extends T { }\n\
                                      #if A\n#else\ntable 50100 T { }\n#endif\n";
        const PAGE: &str = "namespace N;\npage 50100 T { }\n";
        const NAMESPACES: &str = "namespace X;\nusing N;\n#if A\ntableextension 50101 E extends \
                                  N.T { }\n#else\ntableextension 50101 E extends Other.T { }\n#endif\n";
        let extends = "namespace X;\nusing N;\ntableextension 50101 E extends T { }\n";
        const NUMBER: &str = "tableextension 50101 E extends 50100 { }\n";
        // `LIVE` with an error in a field.
        const CUT: &str = "namespace N;\ntable 50100 T { fields { field(1; ) } }\n";
        const WRAPPED: &str =
            "#if not X\nnamespace N;\ntable 50100 T { ObsoleteState = Moved; }\n#endif\n";
        const WRAPPED_LIVE: &str = "#if not X\nnamespace N;\ntable 50100 T { }\n#endif\n";
        const WRAPPED_LIVE_ELSE: &str = "#if X\nnamespace N;\ntable 50100 T { }\n#endif\n";
        const TWO_FILES: &str = "#if not X\nnamespace N;\ntable 50100 T { ObsoleteState = Moved; }\n#endif\n\
                                 //FILE\n#if X\nnamespace M;\ntable 50100 T { ObsoleteState = Moved; }\n#endif\n";
        const WRAPPED_CUT: &str = "#if not X\nnamespace N;\ntable 50100 T { ObsoleteState = Moved; fields { \
                                   field(1; ) } }\n#endif\n";
        let rebuilt = "transpiled/a.al";
        let (src, symbols) = ("a.al", "symbols.al");
        // (what, near's file, far's, the own app's, the extension, the base is known)
        for (what, near, far, own, e, known) in [
            ("one", (src, LIVE), "", "", extends, true),
            ("one, by its number", (src, LIVE), "", "", NUMBER, true),
            ("one, passed on", (src, ""), LIVE, "", extends, true),
            ("one of two kinds", (src, LIVE), PAGE, "", extends, true),
            ("one internal", (src, INTERNAL), "", "", extends, false),
            // It is the one wherever the extension compiles.
            (
                "one internal in one build",
                (src, INTERNAL_IN_ONE),
                "",
                "",
                extends,
                true,
            ),
            (
                "the own internal one",
                (src, ""),
                "",
                INTERNAL,
                extends,
                true,
            ),
            ("one of two names", (src, RENAMED), "", "", extends, false),
            (
                "one, two namespaces",
                (src, LIVE),
                "",
                "",
                NAMESPACES,
                false,
            ),
            ("two", (src, LIVE), LIVE, "", extends, false),
            ("two, one the own", (src, LIVE), "", LIVE, extends, false),
            ("two namespaces", (src, LIVE), ELSEWHERE, "", extends, false),
            ("moved", (src, LIVE), GONE, "", extends, true),
            ("moved to the own app", (src, GONE), "", LIVE, extends, true),
            ("moved too far", (src, GONE), LIVE, "", extends, false),
            (
                "moved to either of two namespaces",
                (src, GONE),
                "",
                IN_ONE,
                COPY_ELSEWHERE,
                false,
            ),
            (
                "moved, now internal",
                (src, INTERNAL),
                GONE,
                "",
                extends,
                false,
            ),
            (
                "moved elsewhere",
                (src, ELSEWHERE),
                GONE,
                "",
                extends,
                false,
            ),
            (
                "moved in one build",
                (src, LIVE),
                GONE_IN_ONE,
                "",
                extends,
                false,
            ),
            (
                "internal in one build",
                (src, INTERNAL_IN_ONE),
                GONE,
                "",
                extends,
                false,
            ),
            (
                "internal in one copy",
                (src, INTERNAL_COPY),
                GONE,
                "",
                extends,
                false,
            ),
            ("live in one build", (src, IN_ONE), GONE, "", extends, false),
            (
                "live under two names",
                (src, RENAMED),
                GONE,
                "",
                extends,
                false,
            ),
            (
                "live, from symbols",
                (rebuilt, LIVE),
                GONE,
                "",
                extends,
                false,
            ),
            (
                "live, known by symbols alone",
                (symbols, LIVE),
                GONE,
                "",
                extends,
                false,
            ),
            ("live, not read whole", (src, CUT), GONE, "", extends, false),
            // ENG-1285: one `#if` holds the old table's whole file, as Microsoft writes it.
            (
                "moved, in a wrapped file",
                (src, LIVE),
                WRAPPED,
                "",
                extends,
                true,
            ),
            (
                "moved elsewhere, wrapped",
                (src, ELSEWHERE),
                WRAPPED,
                "",
                extends,
                false,
            ),
            (
                "wrapped, not moved",
                (src, LIVE),
                WRAPPED_LIVE,
                "",
                extends,
                false,
            ),
            (
                "the live one wrapped",
                (src, WRAPPED_LIVE),
                GONE,
                "",
                extends,
                false,
            ),
            (
                "both wrapped, one per build",
                (src, WRAPPED_LIVE_ELSE),
                WRAPPED,
                "",
                extends,
                false,
            ),
            (
                "moved, a file per namespace",
                (src, LIVE),
                TWO_FILES,
                "",
                extends,
                false,
            ),
            (
                "moved, wrapped, not read whole",
                (src, LIVE),
                WRAPPED_CUT,
                "",
                extends,
                false,
            ),
            ("both gone", (src, GONE), GONE, "", extends, false),
            (
                "two live, one gone",
                (src, LIVE),
                GONE,
                LIVE,
                extends,
                false,
            ),
        ] {
            let id = |name: &str| AppId {
                guid: format!("guid-{name}"),
                ..app_id(name)
            };
            let on = |name: &str| crate::dependencies::AppDependency {
                app_id: format!("guid-{name}"),
                name: name.into(),
                publisher: "Test".into(),
                version: "1.0.0.0".into(),
                implied_by: None,
            };
            let embedded = TrustTier::EmbeddedSource;
            let mut ws = unit(
                &id("Ws"),
                TrustTier::Workspace,
                &[("own.al", own), ("e.al", e)],
            );
            ws.declared_deps = vec![on("Near")];
            let tier = match near.0 {
                "symbols.al" => TrustTier::SymbolOnly,
                _ => embedded,
            };
            let mut middle = unit(&id("Near"), tier, &[near]);
            middle.declared_deps = vec![on("Far")];
            let far: Vec<(&str, &str)> = ["a.al", "b.al"]
                .into_iter()
                .zip(far.split("//FILE"))
                .collect();
            let snap = AppSetSnapshot {
                apps: vec![ws, middle, unit(&id("Far"), embedded, &far)],
                workspace_app: id("Ws"),
                world: World::Closed,
            };
            let graph =
                build_program_graph_from_parsed(&snap, &AbiCache::new(), &parse_snapshot(&snap));
            let find = |kind| graph.objects.iter().filter(move |o| o.id.kind == kind);
            let e = find(ObjectKind::TableExtension).next().expect("E");
            assert_eq!(!e.base_name_is_shared(), known, "{what}: {e:?}");
            assert_eq!(e.extends_target.is_some(), known, "{what}: {e:?}");
            if !known {
                let tables: HashSet<_> = find(ObjectKind::Table).map(|o| &o.id).collect();
                assert_eq!(e.rivals().iter().collect::<HashSet<_>>(), tables, "{what}");
            }
            // One yes and only sure noes, or not known for each of them, and so is what a `protected`
            // member of the table is to the extension. Break: any arm of `object_extends`, or the arm
            // `NotKnown` of `object_access_visible_from`. No program shows that last one: no routine of
            // such an extension gets a `no`, and `select_overload` stops before it for a procedure.
            use crate::program::node_extract::Access;
            use crate::program::resolve::index::{Extends, ResolveIndex};
            use crate::program::resolve::resolver::{Seen, object_access_visible_from};
            let index = ResolveIndex::build(&graph);
            let mut said: Vec<Extends> = find(ObjectKind::Table)
                .map(|o| {
                    let extends = index.object_extends(&graph, &e.id, &o.id);
                    let access = Some(Access::Protected);
                    let seen = object_access_visible_from(&o.id, access, &e.id, &graph, &index);
                    let right = match extends {
                        Extends::Yes => Seen::Yes,
                        Extends::No => Seen::No,
                        Extends::NotKnown => Seen::NotKnown,
                    };
                    assert_eq!(seen, right, "{what}");
                    extends
                })
                .collect();
            if known {
                let yes = said.iter().position(|s| *s == Extends::Yes);
                let _ = said.remove(yes.expect(what));
            }
            let rest = if known {
                Extends::No
            } else {
                Extends::NotKnown
            };
            assert!(said.iter().all(|s| *s == rest), "{what}: {said:?}");
        }
    }

    /// ENG-1201: a base of digits is the object of that number, never one of that name (alc 18.0.41
    /// refuses `extends "50100"` with AL0806). Break: look the name up first in `object_extends`.
    /// ENG-1343: after a namespace it is the object of that name (alc takes that). Break: drop
    /// `!named` there.
    #[test]
    fn a_base_written_as_a_number_is_the_object_of_that_number() {
        use crate::program::dep_summary::tests::{app_id, unit};
        use crate::program::resolve::index::{Extends, ResolveIndex};
        for (base, right) in [("50100", "Other"), ("Mill.\"50100\"", "50100")] {
            let src = format!(
                "namespace Mill;\ntable 60000 \"50100\" {{ }}\ntable 50100 Other {{ }}\n\
                 table 50102 Third {{ }}\ntableextension 50101 E extends {base} {{ }}\n"
            );
            let snap = AppSetSnapshot {
                apps: vec![unit(&app_id("Ws"), TrustTier::Workspace, &[("a.al", &src)])],
                workspace_app: app_id("Ws"),
                world: World::Closed,
            };
            let graph =
                build_program_graph_from_parsed(&snap, &AbiCache::new(), &parse_snapshot(&snap));
            let index = ResolveIndex::build(&graph);
            let find = |kind| graph.objects.iter().filter(move |o| o.id.kind == kind);
            let e = find(ObjectKind::TableExtension).next().expect("E");
            for t in find(ObjectKind::Table) {
                let extends = index.object_extends(&graph, &e.id, &t.id);
                let expected = if t.name == right {
                    Extends::Yes
                } else {
                    Extends::No
                };
                assert_eq!(extends, expected, "extends {base}: {}", t.name);
            }
        }
    }

    /// ENG-1343: digits are a number in one `#if` arm and, after a namespace, a name in the other: the
    /// extension may extend either table. Breaks: `two_bases` false in `extract_nodes` (one header, two
    /// lines of it), `_ => false` in `dedup_objects` (two whole copies), `dup.extends_some_builds` left
    /// out of its condition (a copy without a base before the header), and `by_number` none in
    /// `mark_shared_bases` (the table of that number is no possible base). Arms that mean one table stay
    /// certain. Break: `is_a_number` always true.
    #[test]
    fn digits_that_are_a_number_in_one_arm_and_a_name_in_the_other_decide_nothing() {
        use crate::program::dep_summary::tests::{app_id, unit};
        use crate::program::resolve::index::{Extends, ResolveIndex};
        let head = |base: &str| format!("tableextension 50101 E extends {base}");
        let in_an_arm = "#if A\nnamespace Mill;\n#endif\n";
        for (namespace, a, b, one) in [
            ("", "50100", "Mill.\"50100\"", None),
            ("", "Mill.\"50100\"", "50100", None),
            ("", "Third", "Mill.Third", Some("Third")),
            ("", "Mill.\"Third\"", "third", Some("Third")),
            ("", "Mill.\"50100\"", "mill.\"50100\"", Some("50100")),
            ("", "50100", "50100", Some("Other")),
            (in_an_arm, "50100", "50100", Some("Other")),
        ] {
            let (a, b) = (head(a), head(b));
            let one_header = format!("{namespace}#if A\n{a}\n#else\n{b}\n#endif\n{{ }}\n");
            let two_copies = format!("{namespace}#if A\n{a} {{ }}\n#else\n{b} {{ }}\n#endif\n");
            let mut programs = vec![("", &one_header), ("", &two_copies)];
            if one.is_none() {
                programs.push(("tableextension 50101 E extends { }\n", &one_header));
            }
            let mut cases: Vec<_> = programs.iter().map(|&(b, arms)| (b, arms, false)).collect();
            cases.push(("", &one_header, true));
            for (broken, arms, in_a_dependency) in cases {
                let tables = "namespace Mill;\ntable 60000 \"50100\" { }\ntable 50100 Other { }\n\
                              table 50102 Third { }\n";
                let files = [("a.al", tables), ("b.al", broken), ("c.al", arms.as_str())];
                let near = AppId {
                    guid: "guid-Near".into(),
                    ..app_id("Near")
                };
                let apps = if in_a_dependency {
                    vec![
                        unit(&app_id("Ws"), TrustTier::Workspace, &[]),
                        unit(&near, TrustTier::EmbeddedSource, &files),
                    ]
                } else {
                    vec![unit(&app_id("Ws"), TrustTier::Workspace, &files)]
                };
                let snap = AppSetSnapshot {
                    apps,
                    workspace_app: app_id("Ws"),
                    world: World::Closed,
                };
                let graph = build_program_graph_from_parsed(
                    &snap,
                    &AbiCache::new(),
                    &parse_snapshot(&snap),
                );
                let index = ResolveIndex::build(&graph);
                let find = |kind| graph.objects.iter().filter(move |o| o.id.kind == kind);
                let e = find(ObjectKind::TableExtension).next().expect("E");
                for t in find(ObjectKind::Table) {
                    let expected = match one {
                        Some(one) if t.name == one => Extends::Yes,
                        None if t.name != "Third" => Extends::NotKnown,
                        _ => Extends::No,
                    };
                    let extends = index.object_extends(&graph, &e.id, &t.id);
                    assert_eq!(extends, expected, "{broken}{arms}{}", t.name);
                    let rivals = e.namespaces.as_ref().map(|n| n.rivals.contains(&t.id));
                    let possible = expected == Extends::NotKnown;
                    assert_eq!(rivals.unwrap_or(false), possible, "{arms}{}", t.name);
                }
            }
        }
    }

    /// ENG-1201: an app that the table's app names as a friend sees its internal table. Break: drop
    /// `friends` in `mark_shared_bases`.
    #[test]
    fn a_friend_extends_the_internal_table() {
        use crate::program::dep_summary::tests::{app_id, unit};
        let named = |name: &str| AppId {
            guid: format!("guid-{name}"),
            ..app_id(name)
        };
        for friend in [true, false] {
            let extends = [("e.al", "tableextension 50101 E extends T { }")];
            let mut ws = unit(&named("Ws"), TrustTier::Workspace, &extends);
            ws.declared_deps = vec![crate::dependencies::AppDependency {
                app_id: "guid-Near".into(),
                name: "Near".into(),
                publisher: "Test".into(),
                version: "1.0.0.0".into(),
                implied_by: None,
            }];
            let table = [("a.al", "table 50100 T { Access = Internal; }")];
            let mut near = unit(&named("Near"), TrustTier::EmbeddedSource, &table);
            if friend {
                near.internals_visible_to = vec![crate::app_package::FriendApp {
                    app_id: "guid-Ws".into(),
                    name: "Ws".into(),
                    publisher: "Test".into(),
                }];
            }
            let snap = AppSetSnapshot {
                apps: vec![ws, near],
                workspace_app: named("Ws"),
                world: World::Closed,
            };
            let graph =
                build_program_graph_from_parsed(&snap, &AbiCache::new(), &parse_snapshot(&snap));
            let mut all = graph.objects.iter();
            let e = all.find(|o| o.id.kind == ObjectKind::TableExtension);
            assert_eq!(e.expect("E").base_name_is_shared(), !friend);
        }
    }

    /// A platform table event gets a synthetic publisher unless the table
    /// already has a REAL publisher of that name (the run of `(table, name)`
    /// in the sorted routine list). Stated literally: `T1` declares an
    /// `[IntegrationEvent]` `OnAfterDeleteEvent` and a non-publisher
    /// procedure `OnAfterModifyEvent`; `T2` declares nothing. Subscribers name
    /// all three events: only `T1`'s real publisher suppresses its synthetic,
    /// a same-named non-publisher does not, and a real publisher on another
    /// table does not.
    #[test]
    fn platform_publisher_is_not_injected_over_a_real_one() {
        let ws_id = layer_split_app_id("Ws");
        let src = r#"
table 50000 "T1"
{
    fields { field(1; "No."; Code[20]) { } }

    [IntegrationEvent(false, false)]
    procedure OnAfterDeleteEvent()
    begin
    end;

    procedure OnAfterModifyEvent()
    begin
    end;
}
table 50001 "T2"
{
    fields { field(1; "No."; Code[20]) { } }
}
codeunit 50002 "Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"T1", 'OnAfterDeleteEvent', '', false, false)]
    local procedure A(var Rec: Record "T1")
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"T1", 'OnAfterModifyEvent', '', false, false)]
    local procedure B(var Rec: Record "T1")
    begin
    end;

    [EventSubscriber(ObjectType::Table, Database::"T2", 'OnAfterDeleteEvent', '', false, false)]
    local procedure C(var Rec: Record "T2")
    begin
    end;
}
"#;
        let snap = AppSetSnapshot {
            apps: vec![layer_split_source_unit(
                &ws_id,
                TrustTier::Workspace,
                vec![("Ws.al", src)],
            )],
            workspace_app: ws_id.clone(),
            world: World::Closed,
        };
        let graph = build_program_graph(&snap, &AbiCache::new());
        let platform = |table: i64, event: &str| {
            graph
                .routines
                .iter()
                .filter(|r| {
                    r.id.object.key == crate::program::node::ObjKey::Id(table)
                        && r.id.name_lc.as_str() == event
                        && r.publisher_kind == Some(PublisherKind::Platform)
                })
                .count()
        };
        assert!(
            graph
                .routines
                .iter()
                .any(|r| r.id.name_lc.as_str() == "onafterdeleteevent"
                    && r.publisher_kind.is_some()
                    && r.publisher_kind != Some(PublisherKind::Platform)),
            "precondition: T1 declares a real publisher"
        );
        assert_eq!(platform(50000, "onafterdeleteevent"), 0, "a real one");
        assert_eq!(platform(50000, "onaftermodifyevent"), 1, "not a publisher");
        assert_eq!(platform(50001, "onafterdeleteevent"), 1, "another table");
    }
}
