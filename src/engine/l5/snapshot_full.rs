//! cli-b/b0 — the FULL `CapabilitySnapshot`: the consumed-core (built by
//! `snapshot::compose_snapshot`) PLUS the header + apps / contractFacts /
//! schemaFacts / permissionFacts / inputs / inputsMetadata / workspaceFingerprint
//! derivers that R4-F omitted. Byte-parity port of al-sem `src/snapshot/compose.ts`
//! (the `composeSnapshot` literal — its KEY ORDER is load-bearing for CBOR).
//!
//! ## Why an insertion-ordered tree (`CborValue`)
//!
//! cbor-x encodes objects in INSERTION key order; the `.cbor`/`.cbor.gz` goldens
//! therefore depend on the exact `composeSnapshot` literal order. serde_json's
//! `preserve_order` is OFF for this target, so routing through `serde_json::Value`
//! would alphabetize keys and scramble CBOR. Instead the full snapshot is built as
//! a single insertion-ordered [`CborValue`] tree:
//!   - CBOR        = `cbor::encode(tree)` (insertion order, the literal order).
//!   - raw JSON    = `to_sorted_json(tree)` (recursively SORTED keys — al-sem
//!     `serialize-json.ts` re-sorts, so raw is order-agnostic).
//!   - envelope    = a wrapper tree, serialized sorted with undefined-drop.
//!
//! The existing typed consumed-core derivers (which already emit correct per-fact
//! field order via custom `Serialize`) are folded into the tree through a tiny
//! serde [`Serializer`] that targets `CborValue` and preserves map insertion order
//! (`to_cbor_value`). The header derivers build their `CborValue` directly.

use std::collections::{BTreeSet, HashMap, HashSet};

use indexmap::IndexMap;

use crate::engine::gate::cbor::CborValue;
use crate::engine::ids::{
    PARAMETER_EVENT_ATTRIBUTES, ParamSpec, canonical_param_spec, canonical_routine_signature,
    locale_compare, object_id_app_guid, object_signature_fingerprint, sha256_hex,
};
use crate::engine::l4::capability_cone::{
    R3a5CrossAppBase, build_r3a3_source_base_with_arms, configured_fact_test, routine_to_stable_of,
};
use crate::engine::l4::inherited_facts::FactRef;
use crate::engine::l5::snapshot::{
    SnapshotAnalysisGap, compose_snapshot_from_base, stable_routine_id,
};
use crate::program::impact_graph::configured_dispatch::CONDITION;
use crate::program::model::role::{Role, role_of_stable_id};
use crate::program::model::workspace::{Model, ModelTable};
use crate::program::resolve::semantic_golden::ClosureErrorKind;

mod to_cbor;
pub use to_cbor::to_cbor_value;

mod key_classes;
pub use key_classes::{
    ClosureViolation, Domain, KeyClass, NON_REFERENCE_FIELDS, REFERENCES, SNAPSHOT_KEYS,
    closure_violations, is_classified, is_reference,
};
pub(crate) use key_classes::{close_shard, filter_by_class};

/// The snapshot schema version: THE one constant (the composer, the loader and
/// the shard manifest read it). 4 (#220): `analysisUniverse` and `apps[].role`.
/// 5 (MCP output plan 1a): every `startLine`/`endLine` is 1-based, and the
/// header `lineBase: 1` says so (columns stay 0-based). ENG-935 added a scope
/// frame's optional `armOf` without a new version: no reader of a snapshot
/// uses the frames.
/// 6 (ENG-762): `capabilityFacts` and `permissionFacts` rows that only a configured dispatch
/// reaches carry `condition: "configuredDispatch"`. In a version 5 file such rows are there
/// too, not told apart. ENG-1243: a `callsiteResolutions` row whose `candidates` the build chooses
/// from carries `buildChooses: true`. ENG-1227: `tableEventsByBuild`, only when there is one.
/// ENG-1201: in `schemaFacts` the fields and keys of an extension that may extend several tables carry
/// `mayExtend`, and a key of it that names a field of its table `namesBaseField: true`.
/// ENG-809: the `extra` of an HTTP row carries `possible: true` when it isn't proved that the
/// procedure with the call makes it on every run that no error stops. A file written before has no such mark: there it means "not told", not "sure".
pub const SNAPSHOT_SCHEMA_VERSION: i64 = 6;

/// The oldest schema version the loader (`gate::snapshot_deserialize`) reads.
pub const SNAPSHOT_SCHEMA_OLDEST: i64 = 5;

/// Whether a snapshot of schema `version` marks what only a configured dispatch reaches. A
/// file that does not says nothing about it: that is not "no such row".
pub const fn snapshot_tells_configured(version: i64) -> bool {
    version >= 6
}

/// Options for composing the full cli-b snapshot.
pub struct FullSnapshotOptions<'a> {
    /// The command's one read of the workspace (#160), read with
    /// `fingerprint_rows`: the `inputs[]` rows come from it.
    pub inputs: &'a crate::program::inputs::WorkspaceInputs,
    /// The al-sem version string (`alsemVersion`; e.g. `cli-b-v1`).
    pub driver_version: &'a str,
    /// When true, `generatedAt` is pinned to the Unix epoch for byte-stable output.
    pub deterministic: bool,
    /// True when a `roots.config.json` existed but was ignored via --no-roots-config
    /// (sets `inputsMetadata.rootsConfigIgnored`). Pass false for the cli-b dump.
    pub roots_config_ignored: bool,
    /// #220 (spec §4.3): which model the snapshot describes
    /// (`analysisUniverse`). Since #160 step 9 the cross-app inventory
    /// (`--inventory-only`) passes `SnapshotUniverse::of(target)`; B0 and
    /// `diff` still pass `SingleApp`.
    pub universe: SnapshotUniverse<'a>,
}

/// #220 (spec §4.3): the snapshot's universe (`analysisUniverse`).
pub enum SnapshotUniverse<'a> {
    SingleApp,
    CrossApp(CrossAppUniverse<'a>),
}

/// The cross-app universe. Field private: built only by
/// [`SnapshotUniverse::of`], so `rel`, `dependency_apps` and the model all
/// come from ONE base (O18).
pub struct CrossAppUniverse<'a> {
    base: &'a crate::engine::l4::capability_cone::R3a5CrossAppBase,
}

impl<'a> SnapshotUniverse<'a> {
    /// SingleApp -> SingleApp; CrossApp(base) -> CrossApp { base }.
    #[must_use]
    pub fn of(target: &'a crate::engine::gate::run::AnalysisTarget) -> Self {
        match target {
            crate::engine::gate::run::AnalysisTarget::SingleApp(_) => SnapshotUniverse::SingleApp,
            crate::engine::gate::run::AnalysisTarget::CrossApp(b) => {
                SnapshotUniverse::CrossApp(CrossAppUniverse { base: b.as_ref() })
            }
        }
    }

    /// The `analysisUniverse` value.
    fn as_str(&self) -> &'static str {
        match self {
            SnapshotUniverse::SingleApp => ANALYSIS_UNIVERSES[0],
            SnapshotUniverse::CrossApp(_) => ANALYSIS_UNIVERSES[1],
        }
    }
}

/// The `analysisUniverse` values, single-app then cross-app; the loader
/// refuses any other (#220 D5.2).
pub const ANALYSIS_UNIVERSES: [&str; 2] = ["single-app", "cross-app"];

/// Compose the FULL `CapabilitySnapshot` as an insertion-ordered `CborValue` tree,
/// in the exact `composeSnapshot` literal key order. This is the single source for
/// all four serializers.
/// Compute just the `workspaceFingerprint` string for a workspace, WITHOUT composing
/// a full snapshot tree. Used by the digest pipeline so it doesn't pay for a second
/// `compose_snapshot` (which `compose_full_snapshot` calls internally) just to fish
/// the fingerprint out of a CBOR map (#19).
pub fn workspace_fingerprint_of(
    inputs: &crate::program::inputs::WorkspaceInputs,
    driver_version: &str,
) -> String {
    compute_workspace_fingerprint(snapshot_rows(inputs), driver_version)
}

/// The reproducibility input rows the command's `WorkspaceInputs` hashed when it was
/// read (`derive_inputs`' rows, #160). The command declares the need
/// (`WorkspaceNeeds::fingerprint_rows`); a set read without it is a wiring bug.
fn snapshot_rows(inputs: &crate::program::inputs::WorkspaceInputs) -> &[SnapshotInput] {
    inputs
        .snapshot_inputs
        .as_deref()
        .expect("fingerprint rows were not requested")
}

/// The model-only part of a snapshot `alsem diff`'s preflight, rename pairing
/// and contract passes read (agent-tasks design §10.4, `alsem impact` with a
/// base): the header (`schemaVersion`, `alsemVersion`, `analysisUniverse`,
/// `lineBase`), the primary app row, `identities`, `contractFacts` and
/// `schemaFacts`, each from the SAME deriver [`compose_full_snapshot`] uses.
/// No cone is built, so `capabilityFacts`, `coverage`, `permissionFacts` and
/// `eventDeclarations` are absent: a diff of two of these finds no
/// capability, permission or event finding (the caller states that limit).
#[must_use]
pub fn contract_snapshot(resolved: &Model, universe: &str) -> CborValue {
    let mut m: IndexMap<String, CborValue> = IndexMap::new();
    m.insert(
        "schemaVersion".into(),
        CborValue::Int(SNAPSHOT_SCHEMA_VERSION),
    );
    m.insert(
        "alsemVersion".into(),
        CborValue::Text(crate::engine::gate::version::driver_version()),
    );
    m.insert("analysisUniverse".into(), CborValue::Text(universe.into()));
    m.insert(
        "lineBase".into(),
        CborValue::Int(i64::from(crate::engine::line_base::LINE_BASE)),
    );
    let mut apps = Vec::new();
    if let Some(app) = resolved
        .primary_app
        .as_ref()
        .filter(|_| primary_app_guid(resolved).is_some())
    {
        let mut a: IndexMap<String, CborValue> = IndexMap::new();
        a.insert("appGuid".into(), CborValue::Text(app.app_guid.clone()));
        a.insert("publisher".into(), CborValue::Text(app.publisher.clone()));
        a.insert("name".into(), CborValue::Text(app.name.clone()));
        a.insert("version".into(), CborValue::Text(app.version.clone()));
        a.insert(
            "role".into(),
            CborValue::Text(Role::Primary.as_str().into()),
        );
        apps.push(CborValue::Map(a));
    }
    m.insert("apps".into(), CborValue::Array(apps));
    // Primary rows only, as the other two derivers keep (a cross-app model
    // holds every dependency routine too).
    let mut identities = crate::engine::l5::snapshot::derive_identity_table(resolved);
    let primary = primary_app_guid(resolved);
    let keep: Vec<bool> = identities
        .stable_ids
        .iter()
        .map(|id| role_of_stable_id(primary, id) == Role::Primary)
        .collect();
    let mut k = keep.iter();
    identities
        .stable_ids
        .retain(|_| *k.next().unwrap_or(&false));
    let mut k = keep.iter();
    identities
        .display_names
        .retain(|_| *k.next().unwrap_or(&false));
    m.insert("identities".into(), to_cbor_value(&identities));
    m.insert("contractFacts".into(), derive_contracts(resolved));
    m.insert("schemaFacts".into(), derive_schema(resolved));
    insert_cut_headers(&mut m, resolved);
    CborValue::Map(m)
}

/// The snapshot member of [`insert_cut_headers`].
pub(crate) const CUT_HEADERS: &str = "cutHeaders";

/// ENG-1237: where the primary app has an object that is not read, because `#if` cuts its header:
/// `alsem diff` does not take such an object for removed or added. Only when there is one.
fn insert_cut_headers(m: &mut IndexMap<String, CborValue>, resolved: &Model) {
    let app = resolved
        .primary_app
        .as_ref()
        .map_or("", |a| a.name.as_str());
    let at = resolved.events.graph.lost_code.cut_headers(Some(app));
    if !at.is_empty() {
        let at = at.into_iter().map(CborValue::Text).collect();
        m.insert(CUT_HEADERS.into(), CborValue::Array(at));
    }
}

/// The snapshot member of [`insert_events_by_build`].
pub(crate) const EVENTS_BY_BUILD: &str = "tableEventsByBuild";

/// ENG-1227: `from` and `candidates` of each table event whose subscriber the build decides about. No call
/// site and no edge shows it, and `alsem diff` must not take what the subscriber does for gone. Only when
/// there is one.
fn insert_events_by_build(m: &mut IndexMap<String, CborValue>, resolved: &Model) {
    let sites = &resolved.calls.platform_sites;
    let chosen = sites.chosen();
    let mut events = (chosen.into_iter().zip(sites.chosen_events()))
        .filter(|&(_, &event)| event)
        .map(|(of, _)| of)
        .peekable();
    if events.peek().is_none() {
        return;
    }
    let map = routine_to_stable_of(&resolved.workspace);
    let id = |id: &str| CborValue::Text(stable_routine_id(id, &map));
    let rows = events.map(|(from, ids)| {
        let ids = ids.into_iter().map(id).collect();
        CborValue::Map(IndexMap::from([
            ("from".to_string(), id(from)),
            ("candidates".to_string(), CborValue::Array(ids)),
        ]))
    });
    m.insert(EVENTS_BY_BUILD.into(), CborValue::Array(rows.collect()));
}

pub fn compose_full_snapshot(resolved: &Model, opts: &FullSnapshotOptions) -> CborValue {
    // The consumed-core (identities, capabilityFacts, typedEdges, …, eventDeclarations,
    // rootClassifications, [routineOrderFrames]).
    // One base (cone + producer solve) for the core and the permission facts, with what only
    // a configured dispatch reaches, marked (ENG-762).
    let base = build_r3a3_source_base_with_arms(resolved);
    // The composer's own copy: filtering it leaves every other in-memory
    // snapshot unfiltered (I8).
    // D9 (#160 step 9): a cross-app universe names its source-less apps.
    let source_less = match &opts.universe {
        SnapshotUniverse::CrossApp(u) => Some(crate::engine::l5::snapshot::source_less_apps(
            &u.base.dependency_apps,
        )),
        SnapshotUniverse::SingleApp => None,
    };
    let core = compose_snapshot_from_base(resolved, &base, source_less.as_ref());
    let permission_facts = derive_permissions(resolved, &base);
    drop(base);
    CborValue::Map(assemble_full_snapshot(
        resolved,
        core,
        permission_facts,
        opts,
        SnapshotKeys::All,
    ))
}

/// Which keys [`assemble_full_snapshot`] converts to `CborValue` (#160 step 9
/// D4): all of them (B0, `diff`), or only the five `build_inventory_envelope`
/// reads (`analysisUniverse`, `apps`, `identities`, `coverage`,
/// `rootClassifications`), so the other keys are not built to be thrown away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SnapshotKeys {
    All,
    Inventory,
}

/// The assembly half of [`compose_full_snapshot`] (#160 step 9 D4): from a
/// composed snapshot (`core`, the cut's or a tree) and its permission facts,
/// the contracts, schema, reachable gaps, key classes, apps and the map in its
/// literal key order. `reachable_gaps` and `filter_by_class` read only the
/// model's `routine_to_stable_of`, the map the cut base's own field is built
/// with, so either composition can come in.
pub(crate) fn assemble_full_snapshot(
    resolved: &Model,
    mut core: crate::engine::l5::snapshot::CapabilitySnapshot,
    permission_facts: CborValue,
    opts: &FullSnapshotOptions,
    keys: SnapshotKeys,
) -> IndexMap<String, CborValue> {
    // O18: two revisions of one workspace share routine ids, so only a pointer
    // check proves the model and the universe come from ONE base.
    if let SnapshotUniverse::CrossApp(u) = &opts.universe {
        assert!(
            std::ptr::eq(resolved, &u.base.resolved),
            "compose_full_snapshot: the model is not the cross-app universe's model"
        );
    }
    // Final panel G5: `SingleApp` binds a single-app model, so a cross-app
    // model cannot be written under `"analysisUniverse": "single-app"`. Every
    // row kind with an app guid is checked: objects and tables are serialized
    // as identities whether or not a routine of their app is.
    if let SnapshotUniverse::SingleApp = &opts.universe {
        let ws = &resolved.workspace;
        let primary = |guid: &str| resolved.role_of_app(guid) == Role::Primary;
        assert!(
            ws.routines.iter().all(|r| primary(&r.app_guid))
                && ws.objects.iter().all(|o| primary(&o.app_guid))
                && ws.tables.iter().all(|t| primary(&t.app_guid)),
            "compose_full_snapshot: SingleApp with a model that holds dependency rows"
        );
    }
    // #220 D2/D4: cross-app, gaps by reach, then the key classes on the typed
    // rows, before CBOR (O7). Single-app every row is primary (P3).
    let mut referenced_apps = HashSet::new();
    if let SnapshotUniverse::CrossApp(u) = &opts.universe {
        let routine_to_stable = routine_to_stable_of(&resolved.workspace);
        core.analysis_gaps = reachable_gaps(&core.analysis_gaps, u.base, &routine_to_stable).into();
        // No primary app: every row is primary, nothing to filter.
        if let Some(p) = primary_app_guid(resolved) {
            referenced_apps = filter_by_class(&mut core, &permission_facts, p, &routine_to_stable);
        }
    }
    let apps = project_apps(resolved, &core.identities, &referenced_apps, &opts.universe);
    if keys == SnapshotKeys::Inventory {
        let mut m: IndexMap<String, CborValue> = IndexMap::new();
        m.insert(
            "analysisUniverse".into(),
            CborValue::Text(opts.universe.as_str().into()),
        );
        m.insert("apps".into(), apps);
        m.insert("identities".into(), to_cbor_value(&core.identities));
        m.insert("coverage".into(), to_cbor_value(&core.coverage));
        m.insert(
            "rootClassifications".into(),
            to_cbor_value(&core.root_classifications),
        );
        return m;
    }

    let inputs = snapshot_rows(opts.inputs);
    let workspace_fingerprint = compute_workspace_fingerprint(inputs, opts.driver_version);

    // The three model-derived Inventory keys skip dependency rows by role.
    let contract_facts = derive_contracts(resolved);
    let schema_facts = derive_schema(resolved);

    // Serialize the consumed-core typed parts to ordered CborValues (their custom
    // `Serialize` impls drive the per-fact field order).
    let identities = to_cbor_value(&core.identities);
    let capability_facts = capability_facts_to_cbor(&core.capability_facts);
    let typed_edges = to_cbor_value(&core.typed_edges);
    let operation_index = to_cbor_value(&core.operation_index);
    let callsite_index = to_cbor_value(&core.callsite_index);
    let callsite_resolutions = to_cbor_value(&core.callsite_resolutions);
    let analysis_gaps = to_cbor_value(&core.analysis_gaps);
    let coverage = to_cbor_value(&core.coverage);
    let event_declarations = to_cbor_value(&core.event_declarations);
    let root_classifications = to_cbor_value(&core.root_classifications);

    // Honor `deterministic`: pinned epoch (the golden form) when true, else a live
    // ISO-8601 timestamp via the shared gate helper. al-sem's `composeSnapshot`
    // sets `generatedAt = deterministic ? "1970-01-01T00:00:00Z" : new Date()…`.
    let generated_at = crate::engine::gate::format_json::pinned_or_now_iso8601(opts.deterministic);

    // compose.ts:58-92 LITERAL order.
    let mut m: IndexMap<String, CborValue> = IndexMap::new();
    m.insert(
        "schemaVersion".into(),
        CborValue::Int(SNAPSHOT_SCHEMA_VERSION),
    );
    m.insert(
        "alsemVersion".into(),
        CborValue::Text(opts.driver_version.to_string()),
    );
    m.insert(
        "workspaceFingerprint".into(),
        CborValue::Text(workspace_fingerprint),
    );
    m.insert("generatedAt".into(), CborValue::Text(generated_at));
    m.insert(
        "analysisUniverse".into(),
        CborValue::Text(opts.universe.as_str().into()),
    );
    m.insert(
        "lineBase".into(),
        CborValue::Int(i64::from(crate::engine::line_base::LINE_BASE)),
    );
    m.insert("apps".into(), apps);
    m.insert("identities".into(), identities);
    m.insert("contractFacts".into(), contract_facts);
    m.insert("schemaFacts".into(), schema_facts);
    m.insert("permissionFacts".into(), permission_facts);
    m.insert("rootClassifications".into(), root_classifications);
    m.insert("capabilityFacts".into(), capability_facts);
    m.insert("typedEdges".into(), typed_edges);
    m.insert("operationIndex".into(), operation_index);
    m.insert("callsiteIndex".into(), callsite_index);
    m.insert("callsiteResolutions".into(), callsite_resolutions);
    m.insert("analysisGaps".into(), analysis_gaps);
    m.insert("coverage".into(), coverage);
    m.insert("inputs".into(), to_cbor_inputs(inputs));
    m.insert("eventDeclarations".into(), event_declarations);
    // inputsMetadata + routineOrderFrames are attached AFTER ⇒ LAST (and only when
    // present, mirroring composeSnapshot's conditional `snap.x = …`).
    if opts.roots_config_ignored {
        let mut meta: IndexMap<String, CborValue> = IndexMap::new();
        meta.insert("rootsConfigIgnored".into(), CborValue::Bool(true));
        m.insert("inputsMetadata".into(), CborValue::Map(meta));
    }
    if let Some(frames) = &core.routine_order_frames {
        m.insert("routineOrderFrames".into(), to_cbor_value(frames));
    }
    insert_cut_headers(&mut m, resolved);
    insert_events_by_build(&mut m, resolved);

    m
}

// ===========================================================================
// capabilityFacts → CborValue. Mirrors `snapshot::SnapshotCapabilityFact`'s custom
// `Serialize` (the load-bearing per-fact key order), with ONE CBOR-only addition:
//
// al-sem's inherited facts are built by `retag` = `{...rep, subject, provenance,
// via, witnessCallsiteId: edge.callsite}`. The spread ALWAYS sets the
// `witnessCallsiteId` KEY — to a string when the first-hop edge has a callsite, or
// to `undefined` when it does not (e.g. an event-dispatch edge). `JSON.stringify`
// drops the undefined property (so raw/envelope JSON omit it), but cbor-x KEEPS the
// slot as `0xf7`. So: for `provenance == "inherited"`, `witnessCallsiteId` is ALWAYS
// emitted (Text when Some, Undefined when None); for direct facts it is emitted only
// when Some. The key lands LAST in the tail (the spread appends it).
// ===========================================================================

fn capability_facts_to_cbor(
    facts: &[crate::engine::l5::snapshot::SnapshotCapabilityFact],
) -> CborValue {
    CborValue::Array(facts.iter().map(one_capability_fact_to_cbor).collect())
}

fn one_capability_fact_to_cbor(
    f: &crate::engine::l5::snapshot::SnapshotCapabilityFact,
) -> CborValue {
    let mut m: IndexMap<String, CborValue> = IndexMap::new();
    // HEAD.
    m.insert("subject".into(), CborValue::Text(f.subject().to_string()));
    m.insert("op".into(), CborValue::Text(f.op().to_string()));
    m.insert(
        "resourceKind".into(),
        CborValue::Text(f.resource_kind().to_string()),
    );
    if let Some(rid) = f.resource_id() {
        m.insert("resourceId".into(), CborValue::Text(rid.to_string()));
    }
    if let Some(ras) = f.resource_arg_source() {
        m.insert("resourceArgSource".into(), to_cbor_value(ras));
    }
    m.insert(
        "confidence".into(),
        CborValue::Text(f.confidence().to_string()),
    );
    m.insert(
        "provenance".into(),
        CborValue::Text(f.provenance().to_string()),
    );
    m.insert("via".into(), CborValue::Text(f.via().to_string()));

    let is_inherited = f.provenance() == "inherited";
    let is_event = f.resource_kind() == "event";

    // The witnessCallsiteId slot: present (Text|Undefined) for inherited facts,
    // present-only-when-Some for direct facts.
    let witness_callsite_slot = |m: &mut IndexMap<String, CborValue>| match f.witness_callsite_id()
    {
        Some(wc) => {
            m.insert("witnessCallsiteId".into(), CborValue::Text(wc.to_string()));
        }
        None if is_inherited => {
            m.insert("witnessCallsiteId".into(), CborValue::Undefined);
        }
        None => {}
    };

    if let Some(wo) = f.witness_operation_id() {
        // op-witness family: witnessOperationId, [extra], then witnessCallsiteId.
        m.insert("witnessOperationId".into(), CborValue::Text(wo.to_string()));
        if let Some(extra) = f.extra() {
            m.insert("extra".into(), to_cbor_value(extra));
        }
        witness_callsite_slot(&mut m);
    } else if is_event {
        // event family: extra first (direct has no witness), then witnessCallsiteId.
        if let Some(extra) = f.extra() {
            m.insert("extra".into(), to_cbor_value(extra));
        }
        witness_callsite_slot(&mut m);
    } else {
        // callsite-witness family (http/ui/dispatch): witnessCallsiteId, extra.
        witness_callsite_slot(&mut m);
        if let Some(extra) = f.extra() {
            m.insert("extra".into(), to_cbor_value(extra));
        }
    }
    // Last, present only on a trigger-first inherited fact, as in
    // `SnapshotCapabilityFact`'s JSON `Serialize` (#96 D5).
    if let Some(op) = f.witness_first_hop_operation_id() {
        m.insert(
            "witnessFirstHopOperationId".into(),
            CborValue::Text(op.to_string()),
        );
    }
    // Last, present only on an event-dispatch-first inherited fact (#98 D1).
    if let Some(ev) = f.witness_first_hop_event_id() {
        m.insert(
            "witnessFirstHopEventId".into(),
            CborValue::Text(ev.to_string()),
        );
    }
    // Last, present only on a row only a configured dispatch reaches (ENG-762).
    if f.is_configured() {
        m.insert("condition".into(), CborValue::Text(CONDITION.into()));
    }
    CborValue::Map(m)
}

// ===========================================================================
// raw-JSON serialization (al-sem serialize-json.ts).
// `JSON.stringify(snap, sortedReplacer(), 2) + "\n"` — recursively SORTED keys,
// 2-space indent, trailing newline. Arrays pass through as-is.
// ===========================================================================

/// Serialize a `CborValue` tree as pretty JSON with recursively SORTED object keys
/// (2-space indent), trailing newline. Mirrors al-sem `serialize-json.ts`.
pub fn to_sorted_json(tree: &CborValue) -> String {
    let mut s = String::new();
    // `JSON.stringify` ALWAYS drops undefined-valued properties (raw + envelope
    // alike). `CborValue::Undefined` therefore never appears in JSON output; it is
    // the CBOR-only `f7` slot (e.g. inherited facts' `witnessCallsiteId: undefined`).
    write_sorted_json_inner(tree, 0, true, &mut s);
    s.push('\n');
    s
}

fn write_sorted_json_inner(v: &CborValue, indent: usize, drop_undefined: bool, out: &mut String) {
    match v {
        CborValue::Null | CborValue::Undefined => out.push_str("null"),
        CborValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        CborValue::Int(n) => out.push_str(&n.to_string()),
        CborValue::Float(f) => out.push_str(&json_number(*f)),
        CborValue::Text(s) => out.push_str(&json_string(s)),
        CborValue::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            let pad = "  ".repeat(indent + 1);
            for (i, item) in items.iter().enumerate() {
                out.push_str(&pad);
                write_sorted_json_inner(item, indent + 1, drop_undefined, out);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push(']');
        }
        CborValue::Map(entries) => {
            // Sort keys, optionally dropping undefined values (envelope replacer).
            let mut keys: Vec<&String> = entries
                .iter()
                .filter(|(_, val)| !(drop_undefined && matches!(val, CborValue::Undefined)))
                .map(|(k, _)| k)
                .collect();
            keys.sort();
            if keys.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            let pad = "  ".repeat(indent + 1);
            for (i, k) in keys.iter().enumerate() {
                out.push_str(&pad);
                out.push_str(&json_string(k));
                out.push_str(": ");
                write_sorted_json_inner(&entries[*k], indent + 1, drop_undefined, out);
                if i + 1 < keys.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push('}');
        }
    }
}

/// JSON-encode a string exactly as `JSON.stringify` (escape `"`, `\`, control
/// chars; non-ASCII passed through verbatim — al-sem output is UTF-8).
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render a non-integer number as JS `JSON.stringify` would. The snapshot has no
/// non-integer numeric fields, but render faithfully for completeness.
fn json_number(f: f64) -> String {
    if f == f.trunc() && f.is_finite() {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

// ===========================================================================
// CBOR inputs helper — build the inputs array in the per-input field order
// al-sem `SnapshotInput` declares: kind, path, contentHash.
// ===========================================================================

fn to_cbor_inputs(inputs: &[SnapshotInput]) -> CborValue {
    let arr = inputs
        .iter()
        .map(|i| {
            let mut m: IndexMap<String, CborValue> = IndexMap::new();
            m.insert("kind".into(), CborValue::Text(i.kind.clone()));
            m.insert("path".into(), CborValue::Text(i.path.clone()));
            m.insert(
                "contentHash".into(),
                CborValue::Text(i.content_hash.clone()),
            );
            CborValue::Map(m)
        })
        .collect();
    CborValue::Array(arr)
}

// ===========================================================================
// Gaps, serialized cross-app (#220 D2): every primary gap; a dependency gap
// only when its subject is reachable over the cone.
// ===========================================================================

/// The routines (internal ids) reachable over `rel.cone()` from every primary
/// routine of the model (spec §4.2: the cone, not the cut, F9).
fn reach(x: &R3a5CrossAppBase) -> HashSet<String> {
    let mut adj: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in x.rel().cone() {
        if let Some(to) = &e.to {
            adj.entry(e.from.as_str()).or_default().push(to.as_str());
        }
    }
    let m = &x.resolved;
    let mut stack: Vec<&str> = m
        .workspace
        .routines
        .iter()
        .filter(|r| m.routine_role(r) == Role::Primary)
        .map(|r| r.id.as_str())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    while let Some(id) = stack.pop() {
        if seen.insert(id.to_string()) {
            stack.extend(adj.get(id).into_iter().flatten().copied());
        }
    }
    seen
}

/// Keep a gap when it is primary, or its subject is a reachable routine's
/// stable id, or a bare app guid owning a reachable routine (`object_id`'s
/// first segment, case-insensitive).
fn reachable_gaps(
    gaps: &[SnapshotAnalysisGap],
    x: &R3a5CrossAppBase,
    routine_to_stable: &crate::engine::l4::capability_cone::RoutineIdMap,
) -> Vec<SnapshotAnalysisGap> {
    // No dependency gap (CDO: none, P5): nothing to test against the reach.
    if gaps.iter().all(|g| g.role == Role::Primary.as_str()) {
        return gaps.to_vec();
    }
    // The one case fold of an app guid, on both sides of the match (O13).
    let app_key = |guid: &str| guid.to_ascii_lowercase();
    let reach = reach(x);
    let mut routines: HashSet<String> = HashSet::new();
    let mut apps: HashSet<String> = HashSet::new();
    for r in x.resolved.workspace.routines.iter() {
        if reach.contains(&r.id) {
            routines.insert(stable_routine_id(&r.id, routine_to_stable));
            apps.extend(object_id_app_guid(&r.object_id).map(app_key));
        }
    }
    let kept: Vec<_> = gaps
        .iter()
        .filter(|g| {
            g.role == Role::Primary.as_str()
                || routines.contains(&g.subject)
                || apps.contains(&app_key(&g.subject))
        })
        .cloned()
        .collect();
    // F21's "an opaque boundary is a source-less app" holds by construction
    // since D9: every cross-app gap derivation passes `source_less_apps`.
    kept
}

// ===========================================================================
// apps (compose.ts projectApps). Per-app field order: appGuid, publisher,
// name, version, role (#220). The primary row first; cross-app, then every
// dependency app that owns an `identities` row, sorted by appGuid.
// ===========================================================================

/// The workspace's own app guid, when it has one.
fn primary_app_guid(resolved: &Model) -> Option<&str> {
    resolved
        .primary_app
        .as_ref()
        .map(|a| a.app_guid.as_str())
        .filter(|g| !g.is_empty())
}

/// Step (6) of the key classes (spec §4.4): `referenced_apps` holds the
/// lower-case guids a kept gap references; a guid with no app metadata gets
/// no row (O4N1).
fn project_apps(
    resolved: &Model,
    identities: &crate::engine::l5::snapshot::SnapshotIdentityTable,
    referenced_apps: &HashSet<String>,
    universe: &SnapshotUniverse,
) -> CborValue {
    let row = |guid: &str, publisher: &str, name: &str, version: &str, role: Role| {
        let mut m: IndexMap<String, CborValue> = IndexMap::new();
        m.insert("appGuid".into(), CborValue::Text(guid.to_string()));
        m.insert("publisher".into(), CborValue::Text(publisher.to_string()));
        m.insert("name".into(), CborValue::Text(name.to_string()));
        m.insert("version".into(), CborValue::Text(version.to_string()));
        m.insert("role".into(), CborValue::Text(role.as_str().into()));
        CborValue::Map(m)
    };
    let mut arr: Vec<CborValue> = Vec::new();
    let primary_guid = primary_app_guid(resolved);
    if let Some(app) = resolved
        .primary_app
        .as_ref()
        .filter(|_| primary_guid.is_some())
    {
        arr.push(row(
            &app.app_guid,
            &app.publisher,
            &app.name,
            &app.version,
            Role::Primary,
        ));
    }
    if let SnapshotUniverse::CrossApp(u) = universe {
        // The dependency apps owning an identity, matched case-insensitively (O13).
        let owners: std::collections::HashSet<String> = identities
            .stable_ids
            .iter()
            .filter(|id| role_of_stable_id(primary_guid, id) == Role::Dependency)
            .filter_map(|id| id.split_once(':').map(|(g, _)| g.to_ascii_lowercase()))
            .collect();
        let mut deps: Vec<&crate::program::model::workspace::DependencyApp> = u
            .base
            .dependency_apps
            .iter()
            .filter(|a| {
                let g = a.guid.to_ascii_lowercase();
                owners.contains(&g) || referenced_apps.contains(&g)
            })
            .collect();
        // F22: every dependency row comes from a required app. A referenced
        // gap guid with no metadata is the Closure check's to report (O4N1).
        debug_assert!(
            owners
                .iter()
                .all(|g| deps.iter().any(|a| a.guid.eq_ignore_ascii_case(g))),
            "a serialized identity's app is missing from dependency_apps"
        );
        // al-sem `projectApps`: `.sort((x,y) => x.appGuid.localeCompare(y.appGuid))`.
        deps.sort_by(|a, b| locale_compare(&a.guid, &b.guid));
        arr.extend(
            deps.into_iter()
                .map(|a| row(&a.guid, &a.publisher, &a.name, &a.version, Role::Dependency)),
        );
    }
    CborValue::Array(arr)
}

// ===========================================================================
// contractFacts (derive/contracts.ts). One per object + routine.
// Field order (per the existing SnapshotCapabilityFact precedent): kind, stableId,
// visibility, signatureFingerprint, attributes, [obsoleteState], [obsoleteReason].
// The corpus carries no obsolete state, but emit faithfully when present.
// Sorted by stableId.
// ===========================================================================

fn derive_contracts(resolved: &Model) -> CborValue {
    let ws = &resolved.workspace;
    // (sort_key, CborValue) pairs.
    let mut rows: Vec<(String, CborValue)> = Vec::new();

    // #220 Inventory: primary rows only (single-app every row is primary, P3).
    for obj in ws
        .objects
        .iter()
        .filter(|o| resolved.object_role(o) == Role::Primary)
    {
        let stable_id = crate::engine::ids::to_stable_object_id(&obj.id);
        let mut m: IndexMap<String, CborValue> = IndexMap::new();
        m.insert("kind".into(), CborValue::Text("object".into()));
        m.insert("stableId".into(), CborValue::Text(stable_id.clone()));
        // Objects don't carry accessModifier in the model — default "public".
        m.insert("visibility".into(), CborValue::Text("public".into()));
        m.insert(
            "signatureFingerprint".into(),
            CborValue::Text(object_signature_fingerprint(
                &obj.object_type,
                obj.object_number,
                &obj.name,
            )),
        );
        // Objects carry no attributesParsed in the model — default [].
        m.insert("attributes".into(), CborValue::Array(Vec::new()));
        rows.push((stable_id, CborValue::Map(m)));
    }

    for r in ws
        .routines
        .iter()
        .filter(|r| resolved.routine_role(r) == Role::Primary)
    {
        // ⟨task-4-review.md finding I-1⟩ Read the stable id the assembly already
        // minted — do not re-derive it from parts. A future mint-site change (e.g.
        // the OUTSTANDING.md path-qualified-member wake condition) is not obligated
        // to touch `to_stable_routine_id_from_parts`'s signature, so a recompute
        // here would silently diverge from `r.stable_routine_id` with no test to
        // catch it.
        let stable_id = r.stable_routine_id.clone();
        let mut m: IndexMap<String, CborValue> = IndexMap::new();
        m.insert("kind".into(), CborValue::Text("routine".into()));
        m.insert("stableId".into(), CborValue::Text(stable_id.clone()));
        // ENG-1202: this copy's own word. The `#if` copies of a routine are a fact each under one id, and
        // `alsem diff` reads them all.
        m.insert(
            "visibility".into(),
            CborValue::Text(map_visibility(r.written_access())),
        );
        let params: Vec<ParamSpec> = r
            .parameters
            .iter()
            .map(|p| ParamSpec {
                type_text: p.type_text.clone(),
                is_var: p.is_var,
            })
            .collect();
        let sig_text = canonical_routine_signature(&r.name, &params, r.return_type.as_deref());
        m.insert(
            "signatureFingerprint".into(),
            CborValue::Text(sha256_hex(&sig_text)),
        );
        m.insert(
            "attributes".into(),
            fingerprint_attributes(&r.attributes_parsed),
        );
        // #236: `alsem diff` reads it to tell an appended event parameter from a
        // breaking change. Only on publishers, the one place the rule needs it.
        if r.attributes_parsed.iter().any(|a| {
            PARAMETER_EVENT_ATTRIBUTES
                .iter()
                .any(|e| a.name.eq_ignore_ascii_case(e))
        }) {
            let list = r
                .parameters
                .iter()
                .map(|p| {
                    let spec = ParamSpec {
                        type_text: p.type_text.clone(),
                        is_var: p.is_var,
                    };
                    CborValue::Text(canonical_param_spec(&spec, Some(&p.name)))
                })
                .collect();
            m.insert("parameters".into(), CborValue::Array(list));
        }
        // #156: `alsem diff` reads it — a trigger is not callable from another app.
        m.insert("routineKind".into(), CborValue::Text(r.kind.clone()));
        rows.push((stable_id, CborValue::Map(m)));
    }

    // al-sem `deriveContracts`: `.sort((a,b) => a.stableId.localeCompare(b.stableId))`.
    rows.sort_by(|a, b| locale_compare(&a.0, &b.0));
    CborValue::Array(rows.into_iter().map(|(_, v)| v).collect())
}

fn map_visibility(am: Option<&str>) -> String {
    match am.map(al_syntax::fold_identifier).as_deref() {
        Some("public") => "public",
        Some("internal") => "internal",
        Some("protected") => "protected",
        Some("local") => "local",
        _ => "public",
    }
    .to_string()
}

/// `[{name, argsHash}]` where argsHash = sha256(canonicalJson(args)). Each attribute
/// fingerprint is sorted-key `{name, argsHash}` in the output, but the array order
/// follows declaration order (al-sem maps over `attributesParsed`).
fn fingerprint_attributes(attrs: &[crate::program::attributes::AttributeInfo]) -> CborValue {
    let arr = attrs
        .iter()
        .map(|a| {
            let mut m: IndexMap<String, CborValue> = IndexMap::new();
            m.insert("name".into(), CborValue::Text(a.name.clone()));
            m.insert(
                "argsHash".into(),
                CborValue::Text(sha256_hex(&canonical_attr_args_json(&a.args))),
            );
            CborValue::Map(m)
        })
        .collect();
    CborValue::Array(arr)
}

/// `canonicalJson(a.args ?? [])` — the args array serialized with SORTED keys,
/// `undefined` (None) keys dropped. Mirrors contracts.ts `canonicalJson`. Each
/// `AttributeArg` has keys {kind, text, value?, qualifier?, member?}; sorted that
/// is {kind, member, qualifier, text, value} with absent optionals dropped.
fn canonical_attr_args_json(args: &[crate::program::attributes::AttributeArg]) -> String {
    let parts: Vec<String> = args.iter().map(canonical_one_attr_arg).collect();
    format!("[{}]", parts.join(","))
}

fn canonical_one_attr_arg(a: &crate::program::attributes::AttributeArg) -> String {
    // Build sorted (key, json-value) pairs, dropping None optionals.
    let mut pairs: Vec<(&str, String)> = Vec::new();
    pairs.push(("kind", json_string(&a.kind)));
    pairs.push(("text", json_string(&a.text)));
    if let Some(v) = &a.value {
        pairs.push(("value", json_string(v)));
    }
    if let Some(q) = &a.qualifier {
        pairs.push(("qualifier", json_string(q)));
    }
    if let Some(mem) = &a.member {
        pairs.push(("member", json_string(mem)));
    }
    pairs.sort_by(|x, y| x.0.cmp(y.0));
    let body: Vec<String> = pairs
        .into_iter()
        .map(|(k, v)| format!("{}:{}", json_string(k), v))
        .collect();
    format!("{{{}}}", body.join(","))
}

// ===========================================================================
// schemaFacts (derive/schema.ts). table + field + key facts. Sorted by stableId.
// ===========================================================================

fn derive_schema(resolved: &Model) -> CborValue {
    let ws = &resolved.workspace;
    let mut rows: Vec<(String, CborValue)> = Vec::new();

    // #220 Inventory: primary tables only.
    for tbl in ws
        .tables
        .iter()
        .filter(|t| resolved.role_of_app(&t.app_guid) == Role::Primary)
    {
        let stable_table = crate::engine::ids::to_stable_table_id(&tbl.app_guid, tbl.table_number);
        // table fact: shape {number, name}.
        let table_shape = sha256_hex(&format!(
            "{{{}:{},{}:{}}}",
            json_string("name"),
            json_string(&tbl.name),
            json_string("number"),
            tbl.table_number
        ));
        let mut tm: IndexMap<String, CborValue> = IndexMap::new();
        tm.insert("kind".into(), CborValue::Text("table".into()));
        tm.insert("stableId".into(), CborValue::Text(stable_table.clone()));
        tm.insert("shapeFingerprint".into(), CborValue::Text(table_shape));
        rows.push((stable_table.clone(), CborValue::Map(tm)));
        // ENG-1201: the tables that this extension may extend. None has a row for its fields and keys, so
        // each of the extension's own rows names them. A table of the app may have the same number.
        let own = format!("{}/", tbl.id);
        let may_have = |t: &ModelTable| {
            let mut ids = (t.possible_fields.iter().map(|p| &p.field.id))
                .chain(t.possible_keys.iter().map(|k| &k.id));
            ids.any(|id| id.starts_with(&own))
        };
        let may_extend: BTreeSet<String> = (ws.tables.iter())
            .filter(|t| tbl.is_extension_stub && may_have(t))
            .map(|t| crate::engine::ids::to_stable_table_id(&t.app_guid, t.table_number))
            .collect();
        let may_extend = (!may_extend.is_empty())
            .then(|| CborValue::Array(may_extend.into_iter().map(CborValue::Text).collect()));

        for fld in &tbl.fields {
            let stable_field = format!("{stable_table}#{}", fld.field_number);
            // field shape: {dataType, fieldClass, isBlobLike}. canonicalJson sorts
            // keys → {dataType, fieldClass, isBlobLike} (already alphabetical).
            let field_shape = sha256_hex(&format!(
                "{{{}:{},{}:{},{}:{}}}",
                json_string("dataType"),
                json_string(&fld.data_type),
                json_string("fieldClass"),
                json_string(&fld.field_class),
                json_string("isBlobLike"),
                if fld.is_blob_like { "true" } else { "false" }
            ));
            let mut fm: IndexMap<String, CborValue> = IndexMap::new();
            fm.insert("kind".into(), CborValue::Text("field".into()));
            fm.insert("stableId".into(), CborValue::Text(stable_field.clone()));
            fm.insert("shapeFingerprint".into(), CborValue::Text(field_shape));
            // #156: the display name `alsem diff` shows for field findings.
            fm.insert("name".into(), CborValue::Text(fld.name.clone()));
            if let Some(tables) = &may_extend {
                fm.insert("mayExtend".into(), tables.clone());
            }
            rows.push((stable_field, CborValue::Map(fm)));
        }

        for key in &tbl.keys {
            // KeyId `${tableId}/key/${index}` → `${stableTableId}#K${index}`.
            let key_index = key
                .id
                .rsplit_once("/key/")
                .map(|(_, idx)| idx.to_string())
                .unwrap_or_else(|| key.id.clone());
            let stable_key = format!("{stable_table}#K{key_index}");
            // key shape: {fields: stableFieldIds.sort(), isEnabled:true}. A
            // member that did not resolve enters as `unresolved:<name>`
            // (ENG-217): the key is not the shorter key's shape, and resolving
            // it later is a visible change.
            let mut stable_fields: Vec<String> = key
                .fields
                .iter()
                .zip(&key.members)
                .map(|(fid, member)| match fid {
                    Some(fid) => internal_field_to_stable(fid, &tbl.app_guid),
                    None => format!("unresolved:{member}"),
                })
                .collect();
            stable_fields.sort();
            let fields_json = format!(
                "[{}]",
                stable_fields
                    .iter()
                    .map(|f| json_string(f))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            // canonicalJson({fields, isEnabled}) sorts keys → {fields, isEnabled}.
            let key_shape = sha256_hex(&format!(
                "{{{}:{},{}:true}}",
                json_string("fields"),
                fields_json,
                json_string("isEnabled")
            ));
            let mut km: IndexMap<String, CborValue> = IndexMap::new();
            km.insert("kind".into(), CborValue::Text("key".into()));
            km.insert("stableId".into(), CborValue::Text(stable_key.clone()));
            km.insert("shapeFingerprint".into(), CborValue::Text(key_shape));
            if let Some(tables) = &may_extend {
                km.insert("mayExtend".into(), tables.clone());
                if key.fields.contains(&None) {
                    km.insert("namesBaseField".into(), CborValue::Bool(true));
                }
            }
            rows.push((stable_key, CborValue::Map(km)));
        }
    }

    // al-sem `deriveSchema`: `.sort((a,b) => a.stableId.localeCompare(b.stableId))`.
    rows.sort_by(|a, b| locale_compare(&a.0, &b.0));
    CborValue::Array(rows.into_iter().map(|(_, v)| v).collect())
}

/// Internal field id `${appGuid}/table/${tableNumber}/${fieldNumber}` →
/// stable `${appGuid}:Table:${tableNumber}#${fieldNumber}`.
fn internal_field_to_stable(internal: &str, app_guid: &str) -> String {
    // Format: appGuid/table/N/F. Recover the app, N and F from the id itself:
    // a tableextension's key can name a field of the table it extends, which
    // another app declares (ENG-217, sol r2), and that field's stable id is
    // its own app's, never the raw internal id. `app_guid` is the expected
    // app, kept for the caller's reading.
    let _ = app_guid;
    match internal
        .split_once("/table/")
        .and_then(|(app, rest)| rest.rsplit_once('/').map(|(n, f)| (app, n, f)))
    {
        Some((app, table_n, field_n)) => format!("{app}:Table:{table_n}#{field_n}"),
        None => internal.to_string(),
    }
}

// ===========================================================================
// permissionFacts (derive/permissions.ts). Required-only (declared needs
// permissionSet projection not in the model). Per spec §3.8:
//   read|insert|modify|delete on table T → R|I|M|D on TableData T
//   execute on codeunit|page|report O    → X on O
// Sorted by permKey = "R|subject|target|targetKind|rights".
// Field order (RequiredPermissionFact): kind, subject, target, targetKind, rights,
// derivedFromCapability, coverage, [condition].
// ===========================================================================

/// ENG-762: over a base with its arm part, a permission is required if any path needs it, and
/// a row only a configured dispatch needs says so (`condition`). Code facts come first, so a
/// right the code needs too keeps its code witness and no mark.
fn derive_permissions(
    resolved: &Model,
    base: &crate::engine::l4::capability_cone::R3a3SourceBase,
) -> CborValue {
    let mut rows: Vec<(String, CborValue)> = Vec::new();
    let arms = base.raw.composed_arms();
    // The row, marked when only a configured dispatch needs it.
    let marked = |(key, mut row): (String, CborValue), configured: bool| {
        if let (true, CborValue::Map(m)) = (configured, &mut row) {
            m.insert("condition".into(), CborValue::Text(CONDITION.into()));
        }
        (key, row)
    };

    // #220 Inventory: primary subjects only.
    for r in resolved
        .workspace
        .routines
        .iter()
        .filter(|r| resolved.routine_role(r) == Role::Primary)
    {
        // r.summary present iff the cone ran (base.coverage has the routine).
        let Some(cov) = base.coverage.get(&r.id) else {
            continue;
        };
        // ⟨task-4-review.md finding I-1⟩ Same as `derive_contracts` above: read the
        // already-minted stable id instead of re-deriving it.
        let stable_subject = r.stable_routine_id.clone();

        // coverage = inheritedStatus ?? directStatus ?? "unknown".
        let coverage = {
            let inh = &cov.inherited_status;
            let dir = &cov.direct_status;
            if !inh.is_empty() {
                inh.to_string()
            } else if !dir.is_empty() {
                dir.to_string()
            } else {
                "unknown".to_string()
            }
        };

        // facts = direct ∪ inherited, borrowed (an inherited fact through its
        // accessors: no materialization).
        // Each with whether only a configured dispatch reaches it, those last.
        let mut facts: Vec<(FactRef<'_>, bool)> = Vec::new();
        let in_arm = configured_fact_test(&r.id, &base.calls.configured);
        if let Some(d) = base.direct_full.get(&r.id) {
            facts.extend(
                d.iter()
                    .map(|f| (FactRef::Direct(f), arms.is_some() && in_arm(f))),
            );
        }
        let inherited = [Some(base.raw.code_only()), arms.map(|a| a.arms)];
        for inh in inherited.iter().flatten().filter_map(|p| p.get(&r.id)) {
            facts.extend(inh.iter().map(|f| (FactRef::Inherited(f), f.is_arm())));
        }
        facts.sort_by_key(|(_, configured)| *configured);

        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

        for (f, configured) in facts {
            if f.resource_kind() == "table" && f.resource_id().is_some() {
                let Some(right) = crate::engine::l5::table_rights::table_op_right(f.op()) else {
                    continue;
                };
                // #13: a provably temporary record needs no TableData permission.
                // Skipped BEFORE the `seen` dedup, so a physical access to the
                // same table and right still claims the row (with its own
                // witness). Safe since #33: the cone keys temp and physical facts
                // apart, so a physical access is never hidden behind a temp one.
                // Unknown / parameter-dependent temp state still requires.
                if f.is_known_temp() {
                    continue;
                }
                let stable_table = stable_table_from_internal(f.resource_id().unwrap());
                let key = format!("{stable_subject}|{stable_table}|{right}");
                if !seen.insert(key) {
                    continue;
                }
                let row = make_required_perm(
                    &stable_subject,
                    &stable_table,
                    "TableData",
                    right,
                    f,
                    &coverage,
                );
                rows.push(marked(row, configured));
            } else if f.op() == "execute"
                && f.resource_id().is_some()
                && matches!(f.resource_kind(), "codeunit" | "page" | "report")
            {
                let stable_obj = crate::engine::ids::to_stable_object_id(f.resource_id().unwrap());
                let key = format!("{stable_subject}|{stable_obj}|X");
                if !seen.insert(key) {
                    continue;
                }
                let target_kind = match f.resource_kind() {
                    "codeunit" => "Codeunit",
                    "page" => "Page",
                    _ => "Report",
                };
                let row = make_required_perm(
                    &stable_subject,
                    &stable_obj,
                    target_kind,
                    "X",
                    f,
                    &coverage,
                );
                rows.push(marked(row, configured));
            }
        }
    }

    // al-sem `derivePermissions`: `.sort((a,b) => permKey(a).localeCompare(permKey(b)))`.
    rows.sort_by(|a, b| locale_compare(&a.0, &b.0));
    CborValue::Array(rows.into_iter().map(|(_, v)| v).collect())
}

/// Internal table id `${appGuid}/table/${N}` → stable `${appGuid}:Table:${N}`.
fn stable_table_from_internal(internal: &str) -> String {
    let parts: Vec<&str> = internal.split('/').collect();
    if parts.len() == 3 && parts[1] == "table" {
        format!("{}:Table:{}", parts[0], parts[2])
    } else {
        internal.to_string()
    }
}

/// One required-permission row, derived from capability fact `f`.
fn make_required_perm(
    subject: &str,
    target: &str,
    target_kind: &str,
    right: &str,
    f: FactRef<'_>,
    coverage: &str,
) -> (String, CborValue) {
    let perm_key = format!("R|{subject}|{target}|{target_kind}|{right}");
    let mut m: IndexMap<String, CborValue> = IndexMap::new();
    m.insert("kind".into(), CborValue::Text("required".into()));
    m.insert("subject".into(), CborValue::Text(subject.into()));
    m.insert("target".into(), CborValue::Text(target.into()));
    m.insert("targetKind".into(), CborValue::Text(target_kind.into()));
    m.insert(
        "rights".into(),
        CborValue::Array(vec![CborValue::Text(right.into())]),
    );
    // derivedFromCapability: { op, [witnessCallsiteId], [witnessFirstHopOperationId],
    // [witnessFirstHopEventId] }. A fact inherited through an `implicit-trigger`
    // first hop has no call site; its witness is the firing record op (#96 D5).
    // Through an `event-dispatch` first hop it is the dispatched event (#98 D1).
    let mut dfc: IndexMap<String, CborValue> = IndexMap::new();
    dfc.insert("op".into(), CborValue::Text(f.op().into()));
    if let Some(wc) = f.witness_callsite_id() {
        dfc.insert("witnessCallsiteId".into(), CborValue::Text(wc.to_string()));
    }
    if let Some(op) = f.witness_first_hop_operation_id() {
        dfc.insert(
            "witnessFirstHopOperationId".into(),
            CborValue::Text(op.to_string()),
        );
    }
    if let Some(ev) = f.witness_first_hop_event_id() {
        dfc.insert(
            "witnessFirstHopEventId".into(),
            CborValue::Text(ev.to_string()),
        );
    }
    m.insert("derivedFromCapability".into(), CborValue::Map(dfc));
    m.insert("coverage".into(), CborValue::Text(coverage.into()));
    (perm_key, CborValue::Map(m))
}

// ===========================================================================
// inputs (derive/inputs.ts) + workspaceFingerprint (derive/workspace-fingerprint.ts).
// ===========================================================================

/// One reproducibility input (kind, path, contentHash).
pub struct SnapshotInput {
    pub kind: String,
    pub path: String,
    pub content_hash: String,
}

/// The inputs that contribute to snapshot identity, over the files the
/// command's `WorkspaceInputs` read (#160; `WorkspaceInputs::read` calls this once, under
/// `WorkspaceNeeds::fingerprint_rows`):
///   app.json (readable bytes, parse or no parse) → "app-json"; every
///   dependency-closure `.app` the loader reads (own and ancestor
///   `.alpackages`) → "dep-package", keyed `.alpackages/x.app` /
///   `../.alpackages/y.app`; a closure entry that cannot be listed or read →
///   "dep-package-unreadable"; roots.config.json (only when it loads and
///   validates) → "roots-config"; al-sem.coverage.yaml (if present) → "policy";
///   every source-folder dependency of `al-sem.dependencies.json` (G4) →
///   "dep-source", keyed by its path as the config spells it, hashed by its
///   content hash (its `app.json`, every file path and text); a config that
///   does not load → one "dep-source-unreadable".
/// `None` = no row. A closure `.app`'s hash is `package_sha256(path)`, the
/// SHA-256 of the image the workspace read acquired (`None`: unreadable).
/// Paths workspace-relative, forward-slash normalized. Sorted by (kind|path).
pub(crate) fn derive_inputs_from_parts(
    workspace_dir: &std::path::Path,
    app_json: Option<&[u8]>,
    closure: crate::program::resolve::semantic_golden::ClosureEntries,
    package_sha256: &dyn Fn(&std::path::Path) -> Option<String>,
    roots_config: Option<&[u8]>,
    coverage_yaml: Option<&[u8]>,
    source_deps: &crate::program::source_deps::SourceDependencies,
) -> Vec<SnapshotInput> {
    let mut out: Vec<SnapshotInput> = Vec::new();
    let row = |kind: &str, name: &str, bytes: &[u8]| SnapshotInput {
        kind: kind.into(),
        path: rel(workspace_dir, &workspace_dir.join(name)),
        content_hash: crate::engine::ids::sha256_bytes_hex(bytes),
    };

    // app.json.
    if let Some(bytes) = app_json {
        out.push(row("app-json", "app.json", bytes));
    }

    // The dependency closure the loader reads (own AND ancestor caches, up to
    // the git boundary), from the one shared discovery. An unreadable entry
    // fingerprints by its stable category, never by its OS message, so the
    // same failure fingerprints the same wherever the tree lives.
    let unreadable = |key: String, kind: ClosureErrorKind| SnapshotInput {
        kind: "dep-package-unreadable".into(),
        path: key,
        content_hash: crate::engine::ids::sha256_bytes_hex(kind.as_str().as_bytes()),
    };
    for (key, path) in closure.entries {
        match package_sha256(&path) {
            Some(hash) => out.push(SnapshotInput {
                kind: "dep-package".into(),
                path: key,
                content_hash: hash,
            }),
            None => out.push(unreadable(key, ClosureErrorKind::ReadFailed)),
        }
    }
    for (key, kind, _os_message) in closure.errors {
        out.push(unreadable(key, kind));
    }

    // roots.config.json — included iff it loads+validates (al-sem reads
    // model.identity.rootsConfig, set only when the config was actually loaded).
    if let Some(bytes) = roots_config {
        out.push(row("roots-config", "roots.config.json", bytes));
    }
    // al-sem.coverage.yaml → "policy".
    if let Some(bytes) = coverage_yaml {
        out.push(row("policy", "al-sem.coverage.yaml", bytes));
    }
    // Source-folder dependencies (G4). A config that does not load fingerprints
    // by a fixed category, never its message (which can carry OS text).
    match source_deps {
        Ok(deps) => out.extend(deps.iter().map(|d| SnapshotInput {
            kind: "dep-source".into(),
            path: d.spelled.replace('\\', "/"),
            content_hash: d.content_hash.clone(),
        })),
        Err(_) => out.push(SnapshotInput {
            kind: "dep-source-unreadable".into(),
            path: crate::program::source_deps::CONFIG_FILE.into(),
            content_hash: crate::engine::ids::sha256_bytes_hex(b"invalid"),
        }),
    }

    // al-sem `deriveInputs`: `.sort((a,b) => `${a.kind}|${a.path}`.localeCompare(…))`.
    out.sort_by(|a, b| {
        locale_compare(
            &format!("{}|{}", a.kind, a.path),
            &format!("{}|{}", b.kind, b.path),
        )
    });
    out
}

/// SHA-256 over the sorted (kind, path, contentHash) triples + alsemVersion.
fn compute_workspace_fingerprint(inputs: &[SnapshotInput], driver_version: &str) -> String {
    let mut sorted: Vec<&SnapshotInput> = inputs.iter().collect();
    // al-sem `computeWorkspaceFingerprint`: same localeCompare(kind|path) sort.
    sorted.sort_by(|a, b| {
        locale_compare(
            &format!("{}|{}", a.kind, a.path),
            &format!("{}|{}", b.kind, b.path),
        )
    });
    let mut lines: Vec<String> = sorted
        .iter()
        .map(|i| format!("{}\t{}\t{}", i.kind, i.path, i.content_hash))
        .collect();
    lines.push(format!("alsemVersion\t{driver_version}"));
    sha256_hex(&lines.join("\n"))
}

/// Forward-slash-normalized workspace-relative path.
fn rel(from: &std::path::Path, p: &std::path::Path) -> String {
    let rel = p.strip_prefix(from).unwrap_or(p);
    rel.to_string_lossy().replace('\\', "/")
}

// ===========================================================================
// The four serializers (al-sem serialize-json / serialize-cbor / serialize-cbor-gz)
// + the envelope projection (contracts/snapshot.ts + contracts/document.ts) +
// sharding (snapshot/shard.ts).
// ===========================================================================

/// raw-JSON — `serializeJson(snap)`: sorted-key pretty JSON + trailing newline.
pub fn serialize_json(tree: &CborValue) -> String {
    to_sorted_json(tree)
}

/// CBOR — `serializeCbor(snap)`: cbor-x-compatible bytes (insertion order).
pub fn serialize_cbor(tree: &CborValue) -> Vec<u8> {
    crate::engine::gate::cbor::encode(tree)
}

/// gzip DEFLATE level for the `.cbor.gz` serializer — Bun's zlib default (6). The
/// goldens were first produced with `Bun.gzipSync` (level 6) and matched by flate2's
/// zlib-ng; since TLS-121 flate2 runs on zlib-rs, which wrote the same bytes on the tested
/// inputs (the goldens; gzip fixes the decoded payload, not a unique DEFLATE encoding).
const GZIP_LEVEL: u32 = 6;

/// CBOR + gzip — `serializeCborGz(snap)` with the gzip OS header byte normalized
/// to 0x03 (Unix), level-6 DEFLATE (zlib-rs), header `1f 8b 08 00 00000000 00 03`.
pub fn serialize_cbor_gz(tree: &CborValue) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    let cbor = serialize_cbor(tree);
    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(GZIP_LEVEL));
    // Total over in-memory bytes; the writes cannot fail (Vec sink).
    let _ = encoder.write_all(&cbor);
    let mut out = encoder.finish().unwrap_or_default();
    // Normalize the gzip OS byte (offset 9) to 0x03 (Unix) for host-independence.
    if out.len() >= 10 {
        out[9] = 0x03;
    }
    out
}

/// envelope-JSON — `projectSnapshotDocument(snap, …)` → `serializeDocument(doc)`.
/// Builds the `DocumentEnvelope<"capability-snapshot">`: kind, schemaVersion
/// (contract semver 1.1.0), alsemVersion, deterministic, generatedAt, diagnostics
/// (versionDiagnostic + projected analyzer diagnostics), payload (the snapshot with
/// schemaVersion → snapshotSchemaVersion, alsemVersion + generatedAt LIFTED out).
/// Then serialized sorted-key with `undefined` dropped (no undefined in practice).
pub fn serialize_envelope(
    tree: &CborValue,
    driver_version: &str,
    deterministic: bool,
    diagnostics: &[EnvelopeDiagnostic],
) -> String {
    let doc = build_envelope(tree, driver_version, deterministic, diagnostics);
    let mut s = String::new();
    write_sorted_json_inner(&doc, 0, true, &mut s);
    s.push('\n');
    s
}

/// A projected diagnostic (code, severity, message) for the envelope diagnostics
/// channel. The cli-b dump passes the analyzer diagnostics; with the version
/// override set, `versionDiagnostic()` is None, so the corpus has an empty list.
pub struct EnvelopeDiagnostic {
    pub code: String,
    pub severity: String,
    pub message: String,
}

fn build_envelope(
    tree: &CborValue,
    driver_version: &str,
    deterministic: bool,
    diagnostics: &[EnvelopeDiagnostic],
) -> CborValue {
    // Build the payload: clone the snapshot map, RENAME schemaVersion →
    // snapshotSchemaVersion, DROP alsemVersion + generatedAt (lifted to envelope).
    let CborValue::Map(snap) = tree else {
        return CborValue::Null;
    };
    let mut payload: IndexMap<String, CborValue> = IndexMap::new();
    for (k, v) in snap {
        match k.as_str() {
            "alsemVersion" | "generatedAt" => {} // lifted to the envelope.
            "schemaVersion" => {
                payload.insert("snapshotSchemaVersion".into(), v.clone());
            }
            _ => {
                payload.insert(k.clone(), v.clone());
            }
        }
    }

    // Honor `deterministic`: pinned epoch when true (the golden form), else a live
    // ISO-8601 timestamp — the SAME helper the analyze JSON envelope uses, so the
    // `--deterministic` contract is identical across both envelopes.
    let generated_at = crate::engine::gate::format_json::pinned_or_now_iso8601(deterministic);

    let diags: Vec<CborValue> = diagnostics
        .iter()
        .map(|d| {
            let mut m: IndexMap<String, CborValue> = IndexMap::new();
            m.insert("code".into(), CborValue::Text(d.code.clone()));
            m.insert("severity".into(), CborValue::Text(d.severity.clone()));
            m.insert("message".into(), CborValue::Text(d.message.clone()));
            CborValue::Map(m)
        })
        .collect();

    let mut env: IndexMap<String, CborValue> = IndexMap::new();
    env.insert("kind".into(), CborValue::Text("capability-snapshot".into()));
    // Contract semver — al-sem SNAPSHOT_CONTRACT_VERSION = "1.1.0".
    env.insert("schemaVersion".into(), CborValue::Text("1.1.0".into()));
    env.insert(
        "alsemVersion".into(),
        CborValue::Text(driver_version.to_string()),
    );
    env.insert("deterministic".into(), CborValue::Bool(deterministic));
    env.insert("generatedAt".into(), CborValue::Text(generated_at));
    env.insert("diagnostics".into(), CborValue::Array(diags));
    env.insert("payload".into(), CborValue::Map(payload));
    CborValue::Map(env)
}

// ===========================================================================
// `--inventory-only` lean projection: routine-inventory document.
//
// The doc kind is "routine-inventory", schemaVersion "1.0.0". It reuses the
// ALREADY-composed full-snapshot CborValue tree to extract apps / identities /
// coverage / rootClassifications — byte-identical to the full snapshot's
// corresponding sub-values (projection-subset self-consistency). The heavy
// keys (capabilityFacts, typedEdges, operationIndex, callsiteIndex,
// callsiteResolutions, analysisGaps, inputs, inputsMetadata) are omitted.
//
// The per-routine inventory list (`routineInventory`) is derived directly from
// `resolved.workspace.routines` — every routine's (objectType, objectNumber,
// routineName, stableRoutineId). The source is the same workspace the full
// snapshot's contractFacts and identities derive from, so there is no risk of
// drift; the stableRoutineId is the same field `ModelRoutine::stable_routine_id`
// that the identity table indexes.
//
// Serialized sorted-key JSON (the same `write_sorted_json_inner` the full
// snapshot envelope uses), so consumers can rely on stable key order.
// ===========================================================================

/// Build and serialize the lean `routine-inventory` DocumentEnvelope as sorted-key
/// JSON. Reuses `tree` (the already-composed full-snapshot `CborValue`) to extract
/// the shared sub-values, so they are byte-identical to those in the full snapshot.
pub fn build_inventory_envelope(
    tree: &CborValue,
    resolved: &Model,
    driver_version: &str,
    deterministic: bool,
) -> String {
    let doc = build_inventory_doc(tree, resolved, driver_version, deterministic);
    let mut s = String::new();
    write_sorted_json_inner(&doc, 0, true, &mut s);
    s.push('\n');
    s
}

/// The schemaVersion for the routine-inventory document kind.
/// 1.1.0 (engine-e2): additive optional per-routine fields `enclosingMember` and
/// `originatingObject` for member-trigger routines (field/control/action/dataitem
/// trigger). Rust-only projection (not in the byte-parity harness).
/// 1.2.0 (#220): additive `apps[].role` and `payload.analysisUniverse`.
/// 2.0.0 (MCP output plan 1a): every line is 1-based (`payload.lineBase: 1`).
pub const INVENTORY_SCHEMA_VERSION: &str = "2.0.0";

/// Case-insensitive secondary-sort comparator for the inventory `enclosingMember`
/// key (RE-6). `None` orders before `Some`; two `Some`s compare on their
/// lowercased form so duplicate-`stableRoutineId` rows are content-stable
/// regardless of developer casing. Deterministic (locale-compare on lowercased
/// text; ties resolve only on the tertiary originatingObject key in the caller).
///
/// ⟨task 4⟩ **Kept deliberately, and no longer the ordinary case.** The stable id
/// now folds the enclosing member in, so two field triggers of one object have
/// DISTINCT `stableRoutineId` and the primary key already separates them. What
/// still reaches this comparator is the measured residual — a same member NAME at
/// two XMLport nesting paths, or `#if`/`#else` alternatives of one member (15
/// groups on BC Base App, 0 on DO) — where the members compare equal and the
/// tertiary key decides. Fail-closed for any future duplicate shape; pinned
/// directly by `member_tie_break_is_case_insensitive_and_none_first` because no
/// real fixture can reach it through the projection any more.
fn case_insensitive_compare_opt(a: &Option<String>, b: &Option<String>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(x), Some(y)) => locale_compare(&x.to_lowercase(), &y.to_lowercase()),
    }
}

/// The full three-key inventory-row sort (RE-6): primary `stableRoutineId`
/// (locale_compare) → secondary `enclosingMember` (case-insensitive, `None`
/// first) → tertiary `originatingObject` (locale_compare). Named and called
/// directly by `build_inventory_doc`'s `sort_by` below so that a test exercising
/// this function pins THE SORT ITSELF — not a hand-reimplementation of it that
/// could silently drift from the real comparator chain. See
/// `hand_stated_collision_discriminates_by_member_case_insensitively`
/// (⟨task-4-review.md finding I-2⟩): the previous coverage of this chain's
/// secondary key exercised `case_insensitive_compare_opt` in isolation, so
/// deleting its `.then_with` call from the sort left every test green.
fn inventory_row_cmp(
    a: &(String, Option<String>, Option<String>, CborValue),
    b: &(String, Option<String>, Option<String>, CborValue),
) -> std::cmp::Ordering {
    locale_compare(&a.0, &b.0)
        .then_with(|| case_insensitive_compare_opt(&a.1, &b.1))
        .then_with(|| match (&a.2, &b.2) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(x), Some(y)) => locale_compare(x, y),
        })
}

fn build_inventory_doc(
    tree: &CborValue,
    resolved: &Model,
    driver_version: &str,
    deterministic: bool,
) -> CborValue {
    let CborValue::Map(snap) = tree else {
        return CborValue::Null;
    };

    // Extract the shared sub-values verbatim from the full snapshot CborValue,
    // mirroring build_envelope's key-lift pattern (apps/identities/coverage/
    // rootClassifications are in the snapshot map, not the envelope wrapper).
    // A missing key defaults to `Null` — NOT `[]`: these keys are always composed
    // today, but `coverage` is an object, so an `[]` fallback would be a shape lie.
    // `Null` fails honestly if a future snapshot-map change drops a key.
    let get = |key: &str| -> CborValue { snap.get(key).cloned().unwrap_or(CborValue::Null) };
    let apps = get("apps");
    let identities = get("identities");
    let coverage = get("coverage");
    let root_classifications = get("rootClassifications");

    // Per-routine inventory: every source routine → (objectType, objectNumber,
    // routineName, [enclosingMember], [originatingObject], stableRoutineId). The
    // two member fields (engine-e2, schema 1.1.0) are emitted only for member-
    // trigger routines (field/control/action/dataitem trigger). Sort is three-key
    // (RE-6): primary stableRoutineId (locale_compare) → secondary enclosingMember
    // (case-insensitive; None first) → tertiary originatingObject (locale_compare).
    // ⟨task 4⟩ The primary key now separates two field triggers of one object on
    // its own (the member is folded into the stable id); the secondary/tertiary
    // keys remain as fail-closed cover for the residual duplicate-stableRoutineId
    // shapes — see `inventory_row_cmp` (the sort below) and `case_insensitive_compare_opt`.
    // #220: `routineInventory` is Inventory by `stableRoutineId` (primary only).
    // ENG-1186: a routine of the body that the copies of a split header share is one declaration,
    // at one place.
    let mut listed = std::collections::HashSet::new();
    let mut routine_rows: Vec<(String, Option<String>, Option<String>, CborValue)> = resolved
        .workspace
        .routines
        .iter()
        .filter(|r| resolved.routine_role(r) == Role::Primary)
        .filter(|r| {
            let a = &r.source_anchor;
            let place = (&a.source_unit_id, a.start_line, a.start_column);
            listed.insert((&r.stable_routine_id, place)) || r.object_copy == 0
        })
        .map(|r| {
            let mut m: IndexMap<String, CborValue> = IndexMap::new();
            m.insert("objectType".into(), CborValue::Text(r.object_type.clone()));
            m.insert("objectNumber".into(), CborValue::Int(r.object_number));
            m.insert("routineName".into(), CborValue::Text(r.name.clone()));
            if let Some(member) = &r.enclosing_member {
                m.insert("enclosingMember".into(), CborValue::Text(member.clone()));
            }
            if let Some(obj) = &r.originating_object {
                m.insert("originatingObject".into(), CborValue::Text(obj.clone()));
            }
            m.insert(
                "stableRoutineId".into(),
                CborValue::Text(r.stable_routine_id.clone()),
            );
            // G13: the declaration's anchor (prove's `routine.anchor` shape,
            // 1-based line, 0-based column) and the parameter count.
            m.insert(
                "arity".into(),
                CborValue::Int(i64::try_from(r.parameters.len()).unwrap_or(i64::MAX)),
            );
            let a = &r.source_anchor;
            let mut anchor: IndexMap<String, CborValue> = IndexMap::new();
            anchor.insert("column".into(), CborValue::Int(i64::from(a.start_column)));
            anchor.insert("file".into(), CborValue::Text(a.source_unit_id.to_string()));
            anchor.insert(
                "line".into(),
                CborValue::Int(i64::from(crate::engine::line_base::shown(a.start_line))),
            );
            anchor.insert("sourceKind".into(), CborValue::Text("source".into()));
            m.insert("sourceAnchor".into(), CborValue::Map(anchor));
            (
                r.stable_routine_id.clone(),
                r.enclosing_member.clone(),
                r.originating_object.clone(),
                CborValue::Map(m),
            )
        })
        .collect();
    routine_rows.sort_by(inventory_row_cmp);
    let routine_inventory =
        CborValue::Array(routine_rows.into_iter().map(|(_, _, _, v)| v).collect());

    let generated_at = crate::engine::gate::format_json::pinned_or_now_iso8601(deterministic);

    // Build the lean payload (omits all heavy keys).
    let mut payload: IndexMap<String, CborValue> = IndexMap::new();
    payload.insert("analysisUniverse".into(), get("analysisUniverse"));
    payload.insert("apps".into(), apps);
    payload.insert("identities".into(), identities);
    payload.insert("routineInventory".into(), routine_inventory);
    // G13: `routineInventory[].sourceAnchor.line` is 1-based, as in `prove`.
    payload.insert(
        "lineBase".into(),
        CborValue::Int(i64::from(crate::engine::line_base::LINE_BASE)),
    );
    payload.insert("coverage".into(), coverage);
    payload.insert("rootClassifications".into(), root_classifications);

    // Build the envelope (same shape as the capability-snapshot envelope but
    // with a different kind + schemaVersion).
    let mut env: IndexMap<String, CborValue> = IndexMap::new();
    env.insert("kind".into(), CborValue::Text("routine-inventory".into()));
    env.insert(
        "schemaVersion".into(),
        CborValue::Text(INVENTORY_SCHEMA_VERSION.to_string()),
    );
    env.insert(
        "alsemVersion".into(),
        CborValue::Text(driver_version.to_string()),
    );
    env.insert("deterministic".into(), CborValue::Bool(deterministic));
    env.insert("generatedAt".into(), CborValue::Text(generated_at));
    env.insert("diagnostics".into(), CborValue::Array(Vec::new()));
    env.insert("payload".into(), CborValue::Map(payload));
    CborValue::Map(env)
}

// ===========================================================================
// Sharding (snapshot/shard.ts). Per-app shard files + manifest.json. Source-only:
// the single primary app → one `primary.<ext>` shard. format "json" only for the
// committed goldens.
// ===========================================================================

/// One sharded output file (name → bytes).
pub struct ShardFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Split the snapshot into per-app shards + a manifest. `primary_only` drops
/// dependency shards. The committed goldens use the `json` format; each shard is a
/// raw-JSON `CapabilitySnapshot` that inherits `generatedAt` from `tree` (so the
/// determinism mode is ALREADY baked into the tree by `compose_full_snapshot` — no
/// separate `deterministic` arg here). The manifest carries no diagnostics channel,
/// so it takes none either. `resolved` is the model the tree was composed from:
/// the shard closure maps the anchors' internal routine ids through it.
pub fn serialize_sharded(
    tree: &CborValue,
    resolved: &Model,
    driver_version: &str,
    primary_only: bool,
) -> Vec<ShardFile> {
    let mut out: Vec<ShardFile> = Vec::new();

    let CborValue::Map(snap) = tree else {
        return out;
    };
    let apps: Vec<CborValue> = match snap.get("apps") {
        Some(CborValue::Array(a)) => a.clone(),
        _ => Vec::new(),
    };

    if apps.is_empty() {
        out.push(ShardFile {
            name: "manifest.json".into(),
            bytes: encode_manifest(snap, driver_version, &[]).into_bytes(),
        });
        return out;
    }

    let app_guid = |app: &CborValue| -> String {
        match app {
            CborValue::Map(m) => match m.get("appGuid") {
                Some(CborValue::Text(s)) => s.clone(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    };

    let mut shard_entries: Vec<(String, String, String)> = Vec::new(); // (appGuid, role, file)
    let routine_to_stable = routine_to_stable_of(&resolved.workspace);

    for app in &apps {
        let guid = app_guid(app);
        // #220 D5.4: the row's own `role`, never its position.
        let role = match app {
            CborValue::Map(m) if matches!(m.get("role"), Some(CborValue::Text(r)) if r == Role::Primary.as_str()) => {
                Role::Primary
            }
            _ => Role::Dependency,
        };
        if primary_only && role != Role::Primary {
            continue;
        }
        let mut shard = slice_for_app(snap, &guid);
        close_shard(snap, &mut shard, &routine_to_stable);
        let file_base = if role == Role::Primary {
            "primary".to_string()
        } else {
            format!("dep-{guid}")
        };
        let file_name = format!("{file_base}.json");
        // JSON format: serialize the shard snapshot as raw sorted JSON.
        let bytes = to_sorted_json(&CborValue::Map(shard)).into_bytes();
        out.push(ShardFile {
            name: file_name.clone(),
            bytes,
        });
        shard_entries.push((guid, role.as_str().to_string(), file_name));
    }

    out.push(ShardFile {
        name: "manifest.json".into(),
        bytes: encode_manifest(snap, driver_version, &shard_entries).into_bytes(),
    });
    out
}

/// Narrow the snapshot to a single app's facts (mirrors `sliceForApp`). A fact
/// belongs to the shard whose appGuid prefixes its stableId (`${appGuid}:`,
/// case-insensitive: #220 O13, the role rule over ids).
fn slice_for_app(
    snap: &IndexMap<String, CborValue>,
    app_guid: &str,
) -> IndexMap<String, CborValue> {
    // "Primary relative to `app_guid`": the role rule asked whether `s` is
    // rooted in THIS shard's app, whichever role that app has.
    let in_app = |s: &str| role_of_stable_id(Some(app_guid), s) == Role::Primary;

    // Preserve the compose key order for the shard (it's a CapabilitySnapshot).
    // NOTE: al-sem `sliceForApp` builds a fresh `CapabilitySnapshot` literal that
    // does NOT include `routineOrderFrames` — the shard omits it. `inputsMetadata`
    // IS mirrored (side-band, workspace-scoped). So we SKIP routineOrderFrames here.
    let mut shard: IndexMap<String, CborValue> = IndexMap::new();
    for (k, v) in snap {
        if k == "routineOrderFrames" {
            continue;
        }
        let narrowed = match k.as_str() {
            // Workspace-scoped fields copied verbatim.
            "schemaVersion"
            | "alsemVersion"
            | "workspaceFingerprint"
            | "generatedAt"
            | "inputs"
            | "analysisGaps"
            | "inputsMetadata" => v.clone(),
            "apps" => {
                // Keep only this app. Exact compare: `serialize_sharded` passes
                // this row's own `appGuid`, whatever its case.
                if let CborValue::Array(arr) = v {
                    CborValue::Array(
                        arr.iter()
                            .filter(|a| match a {
                                CborValue::Map(m) => {
                                    matches!(m.get("appGuid"), Some(CborValue::Text(g)) if g == app_guid)
                                }
                                _ => false,
                            })
                            .cloned()
                            .collect(),
                    )
                } else {
                    v.clone()
                }
            }
            "identities" => slice_identities(v, &in_app),
            "contractFacts" | "schemaFacts" => filter_array_by_field(v, "stableId", &in_app),
            "permissionFacts" => filter_permission_facts(v, &in_app),
            "rootClassifications" => filter_array_by_field(v, "routineId", &in_app),
            "capabilityFacts" => filter_array_by_field(v, "subject", &in_app),
            "typedEdges" => filter_typed_edges(v, &in_app),
            "operationIndex" | "callsiteIndex" => filter_array_by_field(v, "routine", &in_app),
            "callsiteResolutions" | EVENTS_BY_BUILD => filter_array_by_field(v, "from", &in_app),
            "coverage" => filter_array_by_field(v, "subject", &in_app),
            "eventDeclarations" => filter_event_declarations(v, &in_app),
            _ => v.clone(),
        };
        shard.insert(k.clone(), narrowed);
    }
    shard
}

fn slice_identities(v: &CborValue, keep: &dyn Fn(&str) -> bool) -> CborValue {
    let CborValue::Map(m) = v else {
        return v.clone();
    };
    let stable_ids = match m.get("stableIds") {
        Some(CborValue::Array(a)) => a,
        _ => return v.clone(),
    };
    let display_names = match m.get("displayNames") {
        Some(CborValue::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    let mut out_ids: Vec<CborValue> = Vec::new();
    let mut out_names: Vec<CborValue> = Vec::new();
    for (i, id) in stable_ids.iter().enumerate() {
        if let CborValue::Text(s) = id
            && keep(s)
        {
            out_ids.push(id.clone());
            out_names.push(
                display_names
                    .get(i)
                    .cloned()
                    .unwrap_or(CborValue::Text(String::new())),
            );
        }
    }
    let mut out: IndexMap<String, CborValue> = IndexMap::new();
    out.insert("stableIds".into(), CborValue::Array(out_ids));
    out.insert("displayNames".into(), CborValue::Array(out_names));
    CborValue::Map(out)
}

fn filter_array_by_field(v: &CborValue, field: &str, in_app: &dyn Fn(&str) -> bool) -> CborValue {
    let CborValue::Array(arr) = v else {
        return v.clone();
    };
    CborValue::Array(
        arr.iter()
            .filter(|item| match item {
                CborValue::Map(m) => match m.get(field) {
                    Some(CborValue::Text(s)) => in_app(s),
                    _ => false,
                },
                _ => false,
            })
            .cloned()
            .collect(),
    )
}

fn filter_permission_facts(v: &CborValue, in_app: &dyn Fn(&str) -> bool) -> CborValue {
    let CborValue::Array(arr) = v else {
        return v.clone();
    };
    CborValue::Array(
        arr.iter()
            .filter(|item| match item {
                CborValue::Map(m) => {
                    let kind = match m.get("kind") {
                        Some(CborValue::Text(s)) => s.as_str(),
                        _ => "",
                    };
                    let field = if kind == "declared" {
                        "permissionSet"
                    } else {
                        "subject"
                    };
                    match m.get(field) {
                        Some(CborValue::Text(s)) => in_app(s),
                        _ => false,
                    }
                }
                _ => false,
            })
            .cloned()
            .collect(),
    )
}

fn filter_typed_edges(v: &CborValue, in_app: &dyn Fn(&str) -> bool) -> CborValue {
    let CborValue::Array(arr) = v else {
        return v.clone();
    };
    CborValue::Array(
        arr.iter()
            .filter(|item| match item {
                CborValue::Map(m) => {
                    let from_ok = matches!(m.get("from"), Some(CborValue::Text(s)) if in_app(s));
                    let to_ok = matches!(m.get("to"), Some(CborValue::Text(s)) if in_app(s));
                    from_ok || to_ok
                }
                _ => false,
            })
            .cloned()
            .collect(),
    )
}

fn filter_event_declarations(v: &CborValue, in_app: &dyn Fn(&str) -> bool) -> CborValue {
    let CborValue::Array(arr) = v else {
        return v.clone();
    };
    CborValue::Array(
        arr.iter()
            .filter(|item| match item {
                CborValue::Map(m) => {
                    let routine_ok =
                        matches!(m.get("routine"), Some(CborValue::Text(s)) if in_app(s));
                    let binding_ok = match m.get("binding") {
                        Some(CborValue::Map(b)) => {
                            matches!(b.get("publisherObject"), Some(CborValue::Text(s)) if in_app(s))
                        }
                        _ => false,
                    };
                    routine_ok || binding_ok
                }
                _ => false,
            })
            .cloned()
            .collect(),
    )
}

/// Encode the shard manifest (kind snapshot-shard-manifest). Field order:
/// kind, schemaVersion, alsemVersion, workspaceFingerprint, shards (sorted by
/// appGuid). Per-shard: appGuid, role, file. Serialized via `JSON.stringify(m,
/// null, 2)` — NOT sorted (al-sem uses the default replacer here).
fn encode_manifest(
    snap: &IndexMap<String, CborValue>,
    driver_version: &str,
    shards: &[(String, String, String)],
) -> String {
    let workspace_fingerprint = match snap.get("workspaceFingerprint") {
        Some(CborValue::Text(s)) => s.clone(),
        _ => String::new(),
    };
    let mut sorted = shards.to_vec();
    // al-sem shard manifest: `.sort((a,b) => a.appGuid.localeCompare(b.appGuid))`.
    sorted.sort_by(|a, b| locale_compare(&a.0, &b.0));

    let mut m: IndexMap<String, CborValue> = IndexMap::new();
    m.insert(
        "kind".into(),
        CborValue::Text("snapshot-shard-manifest".into()),
    );
    m.insert(
        "schemaVersion".into(),
        CborValue::Int(SNAPSHOT_SCHEMA_VERSION),
    );
    m.insert(
        "alsemVersion".into(),
        CborValue::Text(driver_version.to_string()),
    );
    m.insert(
        "workspaceFingerprint".into(),
        CborValue::Text(workspace_fingerprint),
    );
    let shard_arr: Vec<CborValue> = sorted
        .into_iter()
        .map(|(guid, role, file)| {
            let mut sm: IndexMap<String, CborValue> = IndexMap::new();
            sm.insert("appGuid".into(), CborValue::Text(guid));
            sm.insert("role".into(), CborValue::Text(role));
            sm.insert("file".into(), CborValue::Text(file));
            CborValue::Map(sm)
        })
        .collect();
    m.insert("shards".into(), CborValue::Array(shard_arr));

    // INSERTION-order pretty JSON (the manifest uses the default JSON.stringify
    // replacer — NOT sorted keys).
    let mut s = String::new();
    write_insertion_json(&CborValue::Map(m), 0, &mut s);
    s.push('\n');
    s
}

/// Pretty JSON preserving INSERTION key order (manifest.json uses the default
/// `JSON.stringify(m, null, 2)` — no sorting).
fn write_insertion_json(v: &CborValue, indent: usize, out: &mut String) {
    match v {
        CborValue::Null | CborValue::Undefined => out.push_str("null"),
        CborValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        CborValue::Int(n) => out.push_str(&n.to_string()),
        CborValue::Float(f) => out.push_str(&json_number(*f)),
        CborValue::Text(s) => out.push_str(&json_string(s)),
        CborValue::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            let pad = "  ".repeat(indent + 1);
            for (i, item) in items.iter().enumerate() {
                out.push_str(&pad);
                write_insertion_json(item, indent + 1, out);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push(']');
        }
        CborValue::Map(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            let pad = "  ".repeat(indent + 1);
            let n = entries.len();
            for (i, (k, val)) in entries.iter().enumerate() {
                out.push_str(&pad);
                out.push_str(&json_string(k));
                out.push_str(": ");
                write_insertion_json(val, indent + 1, out);
                if i + 1 < n {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&"  ".repeat(indent));
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::l4::capability_cone::CapabilityFact;

    /// #70 row 2e: one discovery for the loader, the closure digest and the
    /// fingerprint. Over a hand-built tree (a repository root holding an
    /// ancestor cache with `b.app`, the workspace below it with its own cache
    /// holding `a.app`), the `dep-package` input paths are exactly the closure
    /// keys: `.alpackages/a.app` (byte-equal to the pre-#70 own-cache path) and
    /// `../.alpackages/b.app`.
    ///
    /// Mutation: a second private walk that drifts (e.g. drops ancestors) ->
    /// `../.alpackages/b.app` missing.
    #[test]
    fn derive_inputs_uses_the_closure_entries() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = dir.path();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join(".alpackages")).unwrap();
        std::fs::write(repo.join(".alpackages").join("b.app"), b"ancestor package").unwrap();
        let ws = repo.join("ws");
        std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
        std::fs::write(ws.join(".alpackages").join("a.app"), b"own package").unwrap();
        std::fs::write(ws.join("app.json"), b"{}").unwrap();

        let needs = crate::program::inputs::WorkspaceNeeds {
            fingerprint_rows: true,
            ..Default::default()
        };
        let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &needs);
        let mut got: Vec<String> = snapshot_rows(&inputs)
            .iter()
            .filter(|i| i.kind == "dep-package")
            .map(|i| i.path.clone())
            .collect();
        got.sort();
        assert_eq!(
            got,
            // Byte order: `../` sorts before `.a`.
            vec![
                "../.alpackages/b.app".to_string(),
                ".alpackages/a.app".to_string()
            ]
        );
    }

    /// ⟨task 4⟩ The RE-6 member tie-break, pinned where it lives.
    ///
    /// The stable id now folds the enclosing member in, so the inventory's PRIMARY
    /// key separates two field triggers of one object by itself and no assembled
    /// fixture can drive this comparator's discriminating branch through
    /// `build_inventory_doc` any more. Its previous coverage
    /// (`cli_p1_inventory`'s two-field ordering assertion) therefore stopped
    /// testing it; this is the replacement, exercising the comparator directly so
    /// the tie-break kept for the residual duplicate-stableRoutineId shapes is not
    /// silently deletable.
    #[test]
    fn member_tie_break_is_case_insensitive_and_none_first() {
        use std::cmp::Ordering;
        let alpha = Some("alpha field".to_string());
        let bravo = Some("Bravo Field".to_string());
        // Case-insensitive: the lowercase `alpha field` still sorts before the
        // uppercase `Bravo Field` (an ordinal compare would put `B` first).
        assert_eq!(case_insensitive_compare_opt(&alpha, &bravo), Ordering::Less);
        assert_eq!(
            case_insensitive_compare_opt(&bravo, &alpha),
            Ordering::Greater
        );
        // Same member differing only in case is a TIE — which is exactly the
        // residual case (one member name, two XMLport nesting paths): the tertiary
        // originatingObject key decides, not this one.
        assert_eq!(
            case_insensitive_compare_opt(&Some("Ctry".to_string()), &Some("ctry".to_string())),
            Ordering::Equal
        );
        // `None` (an object-level trigger / procedure) orders first.
        assert_eq!(case_insensitive_compare_opt(&None, &alpha), Ordering::Less);
        assert_eq!(
            case_insensitive_compare_opt(&alpha, &None),
            Ordering::Greater
        );
        assert_eq!(case_insensitive_compare_opt(&None, &None), Ordering::Equal);
    }

    /// ⟨task-4-review.md finding I-2⟩ The test above pins `case_insensitive_compare_opt`
    /// as a function — it does NOT prove `build_inventory_doc`'s actual `sort_by` still
    /// calls it. Concretely: deleting `.then_with(|| case_insensitive_compare_opt(&a.1,
    /// &b.1))` from the sort left that test (and everything else, including every
    /// golden) green. This test closes the gap the way
    /// `hand_stated_id_collision_keeps_a_real_summary_and_derived_row`
    /// (`detector_context.rs`) closed the analogous gap for the drained-map skip: it
    /// does not ask the id schema for a collision (two real member triggers now get
    /// DISTINCT stable ids — that is this whole arc's point) — it STATES one, by
    /// direct field assignment after assembly, then runs the real
    /// `build_inventory_doc` end to end and asserts on its actual output order.
    #[test]
    fn hand_stated_collision_discriminates_by_member_case_insensitively() {
        use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;

        let src = r#"
page 50816 "T4 I-2 Wizard"
{
    PageType = Card;

    actions
    {
        area(Processing)
        {
            action("Bravo Field")
            {
                trigger OnAction()
                begin
                end;
            }
            action("alpha field")
            {
                trigger OnAction()
                begin
                end;
            }
        }
    }
}
"#;
        let mut resolved = assemble_and_resolve_inline_program_default(
            &[("T4I2Wizard.Page.al".to_string(), src.to_string())],
            "66666666-0000-0000-0000-0000000cp006",
        );
        assert_eq!(
            resolved.workspace.routines.len(),
            2,
            "fixture precondition: exactly the two OnAction triggers"
        );

        // Force the identical-stable-id collision by hand (real source gives these
        // two DISTINCT stable ids under the member discriminator — that is correct
        // and is what makes the collision this comparator guards against otherwise
        // unreachable). Also pin the pre-sort Vec order to "Bravo Field" before
        // "alpha field" — the ordinally-WRONG order — so a working case-insensitive
        // tie-break must visibly swap them, and a `sort_by` that silently drops the
        // tie-break (a stable sort) would leave them in this same wrong order.
        let forced_id = resolved.workspace.routines[0].stable_routine_id.clone();
        for r in &mut resolved.workspace.routines {
            r.stable_routine_id = forced_id.clone();
        }
        let bravo_idx = resolved
            .workspace
            .routines
            .iter()
            .position(|r| r.enclosing_member.as_deref() == Some("Bravo Field"))
            .expect("fixture precondition: a 'Bravo Field' OnAction trigger");
        let alpha_idx = resolved
            .workspace
            .routines
            .iter()
            .position(|r| r.enclosing_member.as_deref() == Some("alpha field"))
            .expect("fixture precondition: an 'alpha field' OnAction trigger");
        if alpha_idx < bravo_idx {
            resolved.workspace.routines.swap(alpha_idx, bravo_idx);
        }
        assert_eq!(
            resolved.workspace.routines[0].enclosing_member.as_deref(),
            Some("Bravo Field"),
            "precondition: 'Bravo Field' precedes 'alpha field' pre-sort"
        );

        let tree = CborValue::Map(IndexMap::new());
        let doc = build_inventory_doc(&tree, &resolved, "test", true);

        let rows = match &doc {
            CborValue::Map(env) => match env.get("payload") {
                Some(CborValue::Map(p)) => match p.get("routineInventory") {
                    Some(CborValue::Array(rows)) => rows,
                    other => panic!("routineInventory not an array: {other:?}"),
                },
                other => panic!("payload not a map: {other:?}"),
            },
            other => panic!("doc not a map: {other:?}"),
        };
        assert_eq!(rows.len(), 2);

        let member_of = |row: &CborValue| -> Option<String> {
            let CborValue::Map(m) = row else {
                panic!("row not a map: {row:?}")
            };
            match m.get("enclosingMember") {
                Some(CborValue::Text(s)) => Some(s.clone()),
                _ => None,
            }
        };
        let stable_id_of = |row: &CborValue| -> String {
            let CborValue::Map(m) = row else {
                panic!("row not a map: {row:?}")
            };
            match m.get("stableRoutineId") {
                Some(CborValue::Text(s)) => s.clone(),
                other => panic!("missing stableRoutineId: {other:?}"),
            }
        };

        assert_eq!(stable_id_of(&rows[0]), forced_id);
        assert_eq!(stable_id_of(&rows[1]), forced_id);
        // The discriminating assertion: case-insensitive fold puts "alpha field"
        // first even though it was declared AFTER "Bravo Field" and an ordinal
        // compare ('B' = 0x42 < 'a' = 0x61) would keep "Bravo Field" first.
        assert_eq!(
            member_of(&rows[0]),
            Some("alpha field".to_string()),
            "case-insensitive secondary key must place 'alpha field' before 'Bravo Field'"
        );
        assert_eq!(member_of(&rows[1]), Some("Bravo Field".to_string()));
    }

    /// ⟨review-branch-final I-3⟩ The test above proves the SECONDARY key
    /// (`enclosingMember`) discriminates; it never reaches the TERTIARY key
    /// (`originatingObject`) at all — that arm needs two rows agreeing on BOTH
    /// `stableRoutineId` AND `enclosingMember`, which the test above does not
    /// construct (it forces only the stable-id collision, then relies on the
    /// members differing). No assembled fixture reaches it either: the member
    /// discriminator already gives same-member, same-object triggers distinct
    /// stable ids. This is the same hand-stated pattern one key further: two
    /// DIFFERENT pages each declare an action with the SAME name, so
    /// `enclosingMember` ("Shared Action") agrees BY CONSTRUCTION — no forcing
    /// needed for that part — while `originatingObject` (each page's own
    /// StableObjectId) differs naturally. Only `stableRoutineId` is forced.
    /// Deleting `inventory_row_cmp`'s tertiary `.then_with` arm must fail this
    /// test (verified by removal, not asserted).
    #[test]
    fn hand_stated_collision_discriminates_by_originating_object_when_member_also_ties() {
        use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;

        let files = vec![
            (
                "T5I3WizardBravo.Page.al".to_string(),
                r#"
page 50817 "T5 I-3 Wizard Bravo"
{
    PageType = Card;

    actions
    {
        area(Processing)
        {
            action("Shared Action")
            {
                trigger OnAction()
                begin
                end;
            }
        }
    }
}
"#
                .to_string(),
            ),
            (
                "T5I3WizardAlpha.Page.al".to_string(),
                r#"
page 50818 "T5 I-3 Wizard Alpha"
{
    PageType = Card;

    actions
    {
        area(Processing)
        {
            action("Shared Action")
            {
                trigger OnAction()
                begin
                end;
            }
        }
    }
}
"#
                .to_string(),
            ),
        ];
        let mut resolved = assemble_and_resolve_inline_program_default(
            &files,
            "66666666-0000-0000-0000-0000000cp007",
        );
        assert_eq!(
            resolved.workspace.routines.len(),
            2,
            "fixture precondition: exactly the two OnAction triggers"
        );

        // Preconditions the whole test rests on: enclosingMember agrees without any
        // forcing (both actions are literally named "Shared Action"); originatingObject
        // does not (real per-page StableObjectId) — exactly what makes the tertiary
        // key reachable at all.
        assert_eq!(
            resolved.workspace.routines[0].enclosing_member,
            resolved.workspace.routines[1].enclosing_member,
            "fixture precondition: both actions share the member name 'Shared Action'"
        );
        assert_ne!(
            resolved.workspace.routines[0].originating_object,
            resolved.workspace.routines[1].originating_object,
            "fixture precondition: the two pages have distinct StableObjectIds"
        );

        // Force the identical-stable-id collision by hand (real source gives these
        // two DISTINCT stable ids — different objects, different object numbers —
        // which is correct; the collision is otherwise unreachable here too).
        let forced_id = resolved.workspace.routines[0].stable_routine_id.clone();
        for r in &mut resolved.workspace.routines {
            r.stable_routine_id = forced_id.clone();
        }

        // Determine the real comparator's order over the two originatingObject
        // values, then pin the pre-sort Vec to the OPPOSITE order — so a working
        // tertiary key must visibly swap them, and a `sort_by` that silently drops
        // the tertiary arm (a stable sort) would leave them in this same wrong order.
        let (obj0, obj1) = (
            resolved.workspace.routines[0].originating_object.clone(),
            resolved.workspace.routines[1].originating_object.clone(),
        );
        let correct_first = match (&obj0, &obj1) {
            (Some(x), Some(y)) if locale_compare(x, y) == std::cmp::Ordering::Greater => 1,
            _ => 0,
        };
        // Pre-sort Vec order: put the correct-SECOND row first (the wrong order).
        if correct_first == 0 {
            resolved.workspace.routines.swap(0, 1);
        }

        let tree = CborValue::Map(IndexMap::new());
        let doc = build_inventory_doc(&tree, &resolved, "test", true);

        let rows = match &doc {
            CborValue::Map(env) => match env.get("payload") {
                Some(CborValue::Map(p)) => match p.get("routineInventory") {
                    Some(CborValue::Array(rows)) => rows,
                    other => panic!("routineInventory not an array: {other:?}"),
                },
                other => panic!("payload not a map: {other:?}"),
            },
            other => panic!("doc not a map: {other:?}"),
        };
        assert_eq!(rows.len(), 2);

        let stable_id_of = |row: &CborValue| -> String {
            let CborValue::Map(m) = row else {
                panic!("row not a map: {row:?}")
            };
            match m.get("stableRoutineId") {
                Some(CborValue::Text(s)) => s.clone(),
                other => panic!("missing stableRoutineId: {other:?}"),
            }
        };
        let originating_object_of = |row: &CborValue| -> Option<String> {
            let CborValue::Map(m) = row else {
                panic!("row not a map: {row:?}")
            };
            match m.get("originatingObject") {
                Some(CborValue::Text(s)) => Some(s.clone()),
                _ => None,
            }
        };

        assert_eq!(stable_id_of(&rows[0]), forced_id);
        assert_eq!(stable_id_of(&rows[1]), forced_id);
        let (expected_first, expected_second) = if correct_first == 0 {
            (&obj0, &obj1)
        } else {
            (&obj1, &obj0)
        };
        assert_eq!(
            &originating_object_of(&rows[0]),
            expected_first,
            "tertiary originatingObject key must place the locale-lesser StableObjectId first"
        );
        assert_eq!(&originating_object_of(&rows[1]), expected_second);
    }

    /// #96 review CR4: a fact inherited through an `implicit-trigger` first hop
    /// has no call site, and its witness is the firing op. The CBOR fact
    /// carries `witnessFirstHopOperationId` last, as the JSON snapshot does, and
    /// a permission row derived from it carries it in `derivedFromCapability`.
    #[test]
    fn trigger_first_fact_keeps_its_first_hop_op_in_cbor_and_permissions() {
        let op = "app/caller/op3".to_string();
        let snap: crate::engine::l5::snapshot::SnapshotCapabilityFact =
            crate::engine::l5::snapshot::SnapshotFactFields {
                subject: "s".to_string(),
                op: "insert".to_string(),
                resource_kind: "table".to_string(),
                resource_id: Some("app/table/1".to_string()),
                resource_arg_source: None,
                confidence: "high".to_string(),
                provenance: "inherited".to_string(),
                via: "OnValidate".to_string(),
                witness_operation_id: Some("app/trigger/op0".to_string()),
                witness_callsite_id: None,
                extra: None,
                witness_first_hop_operation_id: Some(op.clone()),
                witness_first_hop_event_id: None,
                configured: false,
            }
            .into();
        let CborValue::Map(m) = one_capability_fact_to_cbor(&snap) else {
            panic!("a fact is a map");
        };
        assert!(
            matches!(
                m.last(),
                Some((k, CborValue::Text(v))) if k == "witnessFirstHopOperationId" && *v == op
            ),
            "last key: {:?}",
            m.last()
        );

        let fact = CapabilityFact {
            subject: "s".to_string(),
            op: "insert",
            resource_kind: "table",
            resource_id: Some("app/table/1".to_string()),
            resource_arg_source: None,
            confidence: "high",
            provenance: "inherited",
            via: "OnValidate",
            witness_operation_id: Some("app/trigger/op0".to_string()),
            witness_callsite_id: None,
            witness_first_hop_operation_id: Some(op.clone()),
            witness_first_hop_event_id: None,
            extra: None,
        };
        let (_, row) = make_required_perm(
            "s",
            "t",
            "TableData",
            "I",
            FactRef::Direct(&fact),
            "complete",
        );
        let CborValue::Map(row) = row else {
            panic!("a row is a map");
        };
        let Some(CborValue::Map(dfc)) = row.get("derivedFromCapability") else {
            panic!("derivedFromCapability is a map");
        };
        assert!(
            matches!(dfc.get("witnessFirstHopOperationId"), Some(CborValue::Text(v)) if *v == op),
            "derivedFromCapability: {dfc:?}"
        );
        assert!(!dfc.contains_key("witnessCallsiteId"));
        assert!(!dfc.contains_key("witnessFirstHopEventId"));
        assert!(!m.contains_key("witnessFirstHopEventId"));
    }

    /// #98 A4: a fact inherited through an `event-dispatch` first hop has no
    /// call site and no op; its witness is the dispatched event. The CBOR fact
    /// carries `witnessFirstHopEventId` last, and a permission row derived from
    /// it carries it in `derivedFromCapability`. A call-first fact writes
    /// neither key.
    #[test]
    fn event_first_fact_keeps_its_first_hop_event_in_cbor_and_permissions() {
        let ev = "app/Codeunit/1/event/onx".to_string();
        let snap_fact = |first_hop_event: Option<String>,
                         callsite: Option<String>|
         -> crate::engine::l5::snapshot::SnapshotCapabilityFact {
            crate::engine::l5::snapshot::SnapshotFactFields {
                subject: "s".to_string(),
                op: "insert".to_string(),
                resource_kind: "table".to_string(),
                resource_id: Some("app/table/1".to_string()),
                resource_arg_source: None,
                confidence: "high".to_string(),
                provenance: "inherited".to_string(),
                via: "event-dispatch".to_string(),
                witness_operation_id: Some("app/sub/op0".to_string()),
                witness_callsite_id: callsite,
                extra: None,
                witness_first_hop_operation_id: None,
                witness_first_hop_event_id: first_hop_event,
                configured: false,
            }
            .into()
        };
        let CborValue::Map(m) = one_capability_fact_to_cbor(&snap_fact(Some(ev.clone()), None))
        else {
            panic!("a fact is a map");
        };
        assert!(
            matches!(
                m.last(),
                Some((k, CborValue::Text(v))) if k == "witnessFirstHopEventId" && *v == ev
            ),
            "last key: {:?}",
            m.last()
        );
        let CborValue::Map(m) =
            one_capability_fact_to_cbor(&snap_fact(None, Some("app/caller/cs0".to_string())))
        else {
            panic!("a fact is a map");
        };
        assert!(
            !m.contains_key("witnessFirstHopEventId"),
            "call fact: {m:?}"
        );

        let fact = |first_hop_event: Option<String>, callsite: Option<String>| CapabilityFact {
            subject: "s".to_string(),
            op: "insert",
            resource_kind: "table",
            resource_id: Some("app/table/1".to_string()),
            resource_arg_source: None,
            confidence: "high",
            provenance: "inherited",
            via: "event-dispatch",
            witness_operation_id: Some("app/sub/op0".to_string()),
            witness_callsite_id: callsite,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: first_hop_event,
            extra: None,
        };
        let dfc_of = |f: &CapabilityFact| {
            let (_, row) =
                make_required_perm("s", "t", "TableData", "I", FactRef::Direct(f), "complete");
            let CborValue::Map(mut row) = row else {
                panic!("a row is a map");
            };
            let Some(CborValue::Map(dfc)) = row.shift_remove("derivedFromCapability") else {
                panic!("derivedFromCapability is a map");
            };
            dfc
        };
        let dfc = dfc_of(&fact(Some(ev.clone()), None));
        assert!(
            matches!(dfc.get("witnessFirstHopEventId"), Some(CborValue::Text(v)) if *v == ev),
            "derivedFromCapability: {dfc:?}"
        );
        assert!(!dfc.contains_key("witnessCallsiteId"));
        assert!(!dfc.contains_key("witnessFirstHopOperationId"));
        let dfc = dfc_of(&fact(None, Some("app/caller/cs0".to_string())));
        assert!(
            !dfc.contains_key("witnessFirstHopEventId"),
            "call fact derivedFromCapability: {dfc:?}"
        );
    }

    // -----------------------------------------------------------------------
    // #220 (spec §5): key classes on hand-built rows.
    // -----------------------------------------------------------------------

    use crate::engine::l5::snapshot::{
        CapabilitySnapshot, PdArena, RoutineOrderFrames, SnapCapabilityExtra, SnapValueSource,
        SnapshotCallsiteEvidence, SnapshotFactFields, SnapshotIdentityTable,
        SnapshotOperationEvidence,
    };
    use crate::program::body::operation_order::{OperationOrder, ScopeFrame};

    const P: &str = "aaaa0220-0000-0000-0000-0000000000aa";
    const D: &str = "bbbb0220-0000-0000-0000-0000000000bb";

    fn p_routine() -> String {
        format!("{P}:Codeunit:50100#p1")
    }

    fn d_routine(n: u32) -> String {
        format!("{D}:Codeunit:10#d{n}")
    }

    fn order(frame_id: i64) -> Option<OperationOrder> {
        Some(OperationOrder {
            order_id: 0,
            frame_id,
            on_success_path: true,
            dominates_success_return: false,
        })
    }

    fn frames() -> Vec<ScopeFrame> {
        let frame = |frame_id: i64, parent_frame_id: i64, kind: &str| ScopeFrame {
            frame_id,
            parent_frame_id,
            kind: kind.to_string(),
            branch_always_terminates: None,
            branch_may_fall_through: None,
            branch_terminates_by: None,
            arm_of: None,
            flow: None,
        };
        vec![frame(0, -1, "block"), frame(1, 0, "loop")]
    }

    fn op_row(operation_id: &str, routine: &str) -> SnapshotOperationEvidence {
        SnapshotOperationEvidence {
            operation_id: operation_id.to_string(),
            routine: routine.into(),
            source_file: "dep:x:src/Lib.al".into(),
            start_line: 1,
            start_column: 1,
            end_line: 1,
            end_column: 2,
            display_text: "insert".to_string(),
            control_context: None,
            order: order(1),
            under_asserterror: None,
        }
    }

    fn cs_row(callsite_id: &str, routine: &str) -> SnapshotCallsiteEvidence {
        SnapshotCallsiteEvidence {
            callsite_id: callsite_id.to_string(),
            routine: routine.into(),
            source_file: "dep:x:src/Lib.al".into(),
            start_line: 2,
            start_column: 1,
            end_line: 2,
            end_column: 2,
            callee_display: "Work".to_string(),
            control_context: None,
            order: order(1),
            under_asserterror: None,
        }
    }

    /// A row's fields: tests edit them, then convert with `.into()`.
    fn fact(subject: &str) -> SnapshotFactFields {
        SnapshotFactFields {
            subject: subject.to_string(),
            op: "insert".to_string(),
            resource_kind: "table".to_string(),
            resource_id: None,
            resource_arg_source: None,
            confidence: "static".to_string(),
            provenance: "direct".to_string(),
            via: "self".to_string(),
            witness_operation_id: None,
            witness_callsite_id: None,
            extra: None,
            witness_first_hop_operation_id: None,
            witness_first_hop_event_id: None,
            configured: false,
        }
    }

    fn core_with(identities: &[String]) -> CapabilitySnapshot {
        CapabilitySnapshot {
            identities: SnapshotIdentityTable {
                stable_ids: identities.to_vec(),
                display_names: identities.iter().map(|_| "x".to_string()).collect(),
            }
            .into(),
            capability_facts: Vec::new(),
            typed_edges: Default::default(),
            operation_index: Vec::new(),
            callsite_index: Vec::new(),
            callsite_resolutions: Default::default(),
            analysis_gaps: Default::default(),
            coverage: Vec::new().into(),
            event_declarations: Default::default(),
            root_classifications: Default::default(),
            routine_order_frames: None,
            pd_solution: PdArena::default(),
            boundary: None,
            commit_scopes: Default::default(),
            extra_builtin_sites: Default::default(),
            unknown_code: Default::default(),
            flows: Default::default(),
            configured: Default::default(),
        }
    }

    /// How often `needle` occurs in the serialized facts and indexes of `core`
    /// plus `perms` (the "referenced nowhere else" preconditions).
    fn occurrences(core: &CapabilitySnapshot, perms: &CborValue, needle: &str) -> usize {
        let text = format!(
            "{}{}{}{}",
            to_sorted_json(&capability_facts_to_cbor(&core.capability_facts)),
            to_sorted_json(&to_cbor_value(&core.operation_index)),
            to_sorted_json(&to_cbor_value(&core.callsite_index)),
            to_sorted_json(perms),
        );
        text.matches(needle).count()
    }

    /// T9g (#220 spec §5; SN1): a primary fact's `witnessOperationId` and
    /// `witnessCallsiteId` name a DEPENDENCY routine's operation and call-site
    /// rows (each with an `order.frameId` in that routine's frame table); the
    /// routine is referenced by nothing else. Through the production filter,
    /// both Evidence rows, the routine's frame table and its identity are kept.
    ///
    /// Break 1: match operation ids through the identity mapping (object
    /// prefix) instead of verbatim -> the rows are dropped. Break 2: skip filter
    /// step (4) -> the frame table and the identity are missing.
    #[test]
    fn evidence_follows_dependency_witness() {
        let dr = d_routine(1);
        let d_op = "mi/dhash/op0";
        let d_cs = "mi/dhash/cs0";
        let mut core = core_with(&[
            format!("{P}:Codeunit:50100"),
            p_routine(),
            format!("{D}:Codeunit:10"),
            dr.clone(),
        ]);
        let mut f = fact(&p_routine());
        f.witness_operation_id = Some(d_op.to_string());
        f.witness_callsite_id = Some(d_cs.to_string());
        core.capability_facts.push(f.into());
        core.operation_index.push(op_row(d_op, &dr));
        core.callsite_index.push(cs_row(d_cs, &dr));
        core.routine_order_frames =
            Some(RoutineOrderFrames::from_entries(vec![(dr.clone(), frames())]).into());
        let perms = CborValue::Array(Vec::new());
        // Precondition: the dependency routine is named only by its two rows.
        assert_eq!(occurrences(&core, &perms, &dr), 2, "precondition");
        assert!(
            frames().iter().any(|fr| fr.frame_id == 1),
            "precondition: frameId 1 is in the routine's table"
        );

        filter_by_class(&mut core, &perms, P, &Default::default());

        assert!(
            core.operation_index.iter().any(|o| o.operation_id == d_op),
            "the witnessed dependency operation row is kept"
        );
        assert!(
            core.callsite_index.iter().any(|c| c.callsite_id == d_cs),
            "the witnessed dependency call-site row is kept"
        );
        assert!(
            core.routine_order_frames
                .as_ref()
                .and_then(|f| f.get(&dr))
                .is_some(),
            "the kept Evidence rows' frame table is kept"
        );
        assert!(
            core.identities.stable_ids.contains(&dr),
            "the kept Evidence rows' routine identity is kept"
        );
    }

    /// T9d break 4 (#220 spec §5), on hand-built typed rows through the
    /// production filter (as F30 allows): in a composed tree every primary
    /// Evidence row is also referenced by its own routine's fact or typed
    /// edge, so the "rows of a primary routine" arm of step (3) is visible
    /// only on rows no kept row references. A primary routine's operation and
    /// call-site rows, referenced by nothing (asserted), are kept.
    ///
    /// Break: drop primary rows from Evidence (referenced only) -> both
    /// rows are dropped.
    #[test]
    fn evidence_keeps_unreferenced_primary_rows() {
        let p_op = "mi/phash/op0";
        let p_cs = "mi/phash/cs0";
        let mut core = core_with(&[format!("{P}:Codeunit:50100"), p_routine()]);
        core.operation_index.push(op_row(p_op, &p_routine()));
        core.callsite_index.push(cs_row(p_cs, &p_routine()));
        let perms = CborValue::Array(Vec::new());
        assert_eq!(occurrences(&core, &perms, p_op), 1, "precondition");
        assert_eq!(occurrences(&core, &perms, p_cs), 1, "precondition");

        filter_by_class(&mut core, &perms, P, &Default::default());

        assert!(
            core.operation_index.iter().any(|o| o.operation_id == p_op),
            "the primary routine's unreferenced operation row is kept"
        );
        assert!(
            core.callsite_index.iter().any(|c| c.callsite_id == p_cs),
            "the primary routine's unreferenced call-site row is kept"
        );
    }

    /// T9-closure, the value-source and nested-reference arms (#220 spec §5,
    /// S3N2; run on hand-built typed rows through the production filter, F30).
    /// Each arm is a kept primary fact naming a DEPENDENCY table (or operation)
    /// referenced nowhere else (asserted): a `tableId` in `resourceArgSource`,
    /// in `extra.bodyArgSource`, in `extra.keyArgSource`, in
    /// `extra.valueArgSource`, one inside a `constant-var` `initializer` two
    /// levels deep, and a permission row's
    /// `derivedFromCapability.witnessFirstHopOperationId` naming a dependency
    /// operation. Each arm's identity (or operation row) is kept.
    ///
    /// Break 5: read only `resourceArgSource` -> the three `extra` arms fail.
    /// Break 6: no recursion into `initializer` -> the nested arm fails.
    /// Break 7: drop `witnessFirstHopOperationId` from `permissionFacts` -> its
    /// operation row is dropped.
    #[test]
    fn closure_nested_references_keep_their_rows() {
        let table = |n: u32| format!("{D}/table/{n}");
        let stable_table = |n: u32| format!("{D}:Table:{n}");
        let tf = |n: u32| SnapValueSource::TableField {
            table_id: table(n),
            field_name: "No.".to_string(),
        };
        let dr = d_routine(2);
        let d_op = "mi/dhash2/op0";
        let mut ids = vec![format!("{P}:Codeunit:50100"), p_routine(), dr.clone()];
        ids.extend((1..=5).map(stable_table));
        let mut core = core_with(&ids);

        let mut resource = fact(&p_routine());
        resource.resource_arg_source = Some(tf(1));
        let mut body = fact(&p_routine());
        body.resource_kind = "http".to_string();
        body.extra = Some(SnapCapabilityExtra::Http {
            method: "POST".to_string(),
            body_arg_source: Some(tf(2)),
            possible: false,
        });
        let mut storage = fact(&p_routine());
        storage.resource_kind = "storage".to_string();
        storage.extra = Some(SnapCapabilityExtra::Storage {
            key_arg_source: Some(tf(3)),
            value_arg_source: Some(tf(4)),
            scope: None,
        });
        let mut nested = fact(&p_routine());
        nested.resource_arg_source = Some(SnapValueSource::ConstantVar {
            var_name: "A".to_string(),
            initializer: Box::new(SnapValueSource::ConstantVar {
                var_name: "B".to_string(),
                initializer: Box::new(tf(5)),
            }),
        });
        core.capability_facts = vec![resource.into(), body.into(), storage.into(), nested.into()];
        core.operation_index.push(op_row(d_op, &dr));

        let perm_fact = CapabilityFact {
            subject: p_routine(),
            op: "insert",
            resource_kind: "table",
            resource_id: None,
            resource_arg_source: None,
            confidence: "static",
            provenance: "inherited",
            via: "OnValidate",
            witness_operation_id: None,
            witness_callsite_id: None,
            witness_first_hop_operation_id: Some(d_op.to_string()),
            witness_first_hop_event_id: None,
            extra: None,
        };
        let (_, perm_row) = make_required_perm(
            &p_routine(),
            &format!("{P}:Table:50100"),
            "TableData",
            "I",
            FactRef::Direct(&perm_fact),
            "complete",
        );
        let perms = CborValue::Array(vec![perm_row]);

        for n in 1..=5 {
            assert_eq!(
                occurrences(&core, &perms, &table(n)),
                1,
                "precondition: table {n} is referenced once"
            );
        }
        assert_eq!(
            occurrences(&core, &perms, d_op),
            2,
            "precondition: the operation is named by its own row and the permission row only"
        );

        filter_by_class(&mut core, &perms, P, &Default::default());

        for (n, arm) in [
            (1, "resourceArgSource"),
            (2, "extra.bodyArgSource"),
            (3, "extra.keyArgSource"),
            (4, "extra.valueArgSource"),
            (5, "constant-var initializer, two levels deep"),
        ] {
            assert!(
                core.identities.stable_ids.contains(&stable_table(n)),
                "{arm}: the referenced dependency table identity is kept"
            );
        }
        assert!(
            core.operation_index.iter().any(|o| o.operation_id == d_op),
            "derivedFromCapability.witnessFirstHopOperationId: the operation row is kept"
        );
    }

    /// T9-closure, the literal arm (#220 spec §5, S9; F30): a `literal` value
    /// source in a kept primary fact carries a dependency stable id as its
    /// `value`. The literal keeps nothing: that id is not serialized. The arm
    /// also states the positive side (a `table-field` source in the same kept
    /// fact set keeps its table), so the filter must have run.
    ///
    /// Break 1: read every `Text` -> the literal keeps its id.
    #[test]
    fn closure_literal_keeps_nothing() {
        let literal_id = format!("{D}:Table:6");
        let mut core = core_with(&[
            format!("{P}:Codeunit:50100"),
            p_routine(),
            literal_id.clone(),
            format!("{D}:Table:7"),
        ]);
        let mut lit = fact(&p_routine());
        lit.resource_arg_source = Some(SnapValueSource::Literal {
            value: literal_id.clone(),
        });
        let mut tf = fact(&p_routine());
        tf.resource_arg_source = Some(SnapValueSource::TableField {
            table_id: format!("{D}/table/7"),
            field_name: "No.".to_string(),
        });
        core.capability_facts = vec![lit.into(), tf.into()];
        let perms = CborValue::Array(Vec::new());
        assert_eq!(occurrences(&core, &perms, &literal_id), 1, "precondition");

        filter_by_class(&mut core, &perms, P, &Default::default());

        assert!(
            core.identities.stable_ids.contains(&format!("{D}:Table:7")),
            "the table-field source keeps its table"
        );
        assert!(
            !core.identities.stable_ids.contains(&literal_id),
            "a literal value is data: it keeps nothing"
        );
    }

    fn txt(s: &str) -> CborValue {
        CborValue::Text(s.to_string())
    }

    fn map(pairs: Vec<(&str, CborValue)>) -> CborValue {
        CborValue::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    fn texts(v: &CborValue, out: &mut Vec<String>) {
        match v {
            CborValue::Text(s) => out.push(s.clone()),
            CborValue::Array(a) => a.iter().for_each(|x| texts(x, out)),
            CborValue::Map(m) => m.values().for_each(|x| texts(x, out)),
            _ => {}
        }
    }

    /// T8's tree: `apps[]` lists a dependency (`0000…d0`) BEFORE the primary.
    /// A primary fact's `witnessOperationId` names a dependency operation row
    /// (with an `order.frameId`, its routine's frame table in
    /// `routineOrderFrames`), and a primary edge targets a dependency routine.
    /// The operation's routine identity is reached only through that row. The
    /// edge's `callAnchor` names a third dependency routine by its INTERNAL id
    /// (`mi/anc`, as anchors do), which only the model maps (`shard_model`).
    fn shard_tree(primary: &str) -> CborValue {
        let dep = "00000000-0000-0000-0000-0000000000d0";
        let p_obj = format!("{primary}:Codeunit:50100");
        let p_r = format!("{primary}:Codeunit:50100#p1");
        let d_op_routine = format!("{dep}:Codeunit:10#op");
        let d_edge_target = format!("{dep}:Codeunit:10#to");
        let d_anchor = format!("{dep}:Codeunit:10#anc");
        let d_hears = format!("{dep}:Codeunit:10#sub");
        let app = |guid: &str, role: &str| {
            map(vec![
                ("appGuid", txt(guid)),
                ("publisher", txt("probe")),
                ("name", txt(guid)),
                ("version", txt("1.0.0.0")),
                ("role", txt(role)),
            ])
        };
        let ids: Vec<CborValue> = [
            &p_obj,
            &p_r,
            &d_op_routine,
            &d_edge_target,
            &d_anchor,
            &d_hears,
        ]
        .iter()
        .map(|s| txt(s))
        .collect();
        let names: Vec<CborValue> = ids.iter().map(|_| txt("x")).collect();
        let frame = |id: i64, parent: i64| {
            map(vec![
                ("frameId", CborValue::Int(id)),
                ("parentFrameId", CborValue::Int(parent)),
                ("kind", txt("block")),
            ])
        };
        let mut frames_map: IndexMap<String, CborValue> = IndexMap::new();
        frames_map.insert(
            d_op_routine.clone(),
            CborValue::Array(vec![frame(0, -1), frame(1, 0)]),
        );
        map(vec![
            ("schemaVersion", CborValue::Int(4)),
            ("alsemVersion", txt("v")),
            ("workspaceFingerprint", txt("fp")),
            ("generatedAt", txt("1970-01-01T00:00:00Z")),
            ("analysisUniverse", txt("cross-app")),
            (
                "apps",
                CborValue::Array(vec![app(dep, "dependency"), app(primary, "primary")]),
            ),
            (
                "identities",
                map(vec![
                    ("stableIds", CborValue::Array(ids)),
                    ("displayNames", CborValue::Array(names)),
                ]),
            ),
            ("contractFacts", CborValue::Array(vec![])),
            ("schemaFacts", CborValue::Array(vec![])),
            ("permissionFacts", CborValue::Array(vec![])),
            ("rootClassifications", CborValue::Array(vec![])),
            (
                "capabilityFacts",
                CborValue::Array(vec![map(vec![
                    ("subject", txt(&p_r)),
                    ("op", txt("insert")),
                    ("resourceKind", txt("table")),
                    ("confidence", txt("static")),
                    ("provenance", txt("inherited")),
                    ("via", txt("call")),
                    ("witnessOperationId", txt("mi/dop/op0")),
                ])]),
            ),
            (
                "typedEdges",
                CborValue::Array(vec![map(vec![
                    ("edgeId", txt("e1")),
                    ("from", txt(&p_r)),
                    ("kind", txt("direct-call")),
                    ("to", txt(&d_edge_target)),
                    (
                        "callAnchor",
                        map(vec![("enclosingRoutineId", txt("mi/anc"))]),
                    ),
                ])]),
            ),
            (
                "operationIndex",
                CborValue::Array(vec![map(vec![
                    ("operationId", txt("mi/dop/op0")),
                    ("routine", txt(&d_op_routine)),
                    (
                        "order",
                        map(vec![
                            ("orderId", CborValue::Int(0)),
                            ("frameId", CborValue::Int(1)),
                            ("onSuccessPath", CborValue::Bool(true)),
                            ("dominatesSuccessReturn", CborValue::Bool(false)),
                        ]),
                    ),
                ])]),
            ),
            ("callsiteIndex", CborValue::Array(vec![])),
            ("callsiteResolutions", CborValue::Array(vec![])),
            (
                EVENTS_BY_BUILD,
                CborValue::Array(vec![map(vec![
                    ("from", txt(&p_r)),
                    ("candidates", CborValue::Array(vec![txt(&d_hears)])),
                ])]),
            ),
            ("analysisGaps", CborValue::Array(vec![])),
            ("coverage", CborValue::Array(vec![])),
            ("inputs", CborValue::Array(vec![])),
            ("eventDeclarations", CborValue::Array(vec![])),
            ("routineOrderFrames", CborValue::Map(frames_map)),
        ])
    }

    /// The model T8's tree was "composed" from: one dependency routine whose
    /// internal id `mi/anc` maps to the stable id the tree's identities hold.
    fn shard_model() -> Model {
        let mut model = crate::engine::l5::test_support::empty_resolved();
        let mut r = crate::engine::l5::test_support::routine("mi/anc", "procedure");
        r.stable_routine_id = "00000000-0000-0000-0000-0000000000d0:Codeunit:10#anc".into();
        model.workspace.routines.push(r);
        model
    }

    /// T8 (#220 spec §5; O15, S3, S3N1, O3N1): shards read `role`, never the
    /// position `apps[0]`, and a shard is closed over the identity, operation,
    /// callsite and edge domains to a fixpoint, but NOT over frames.
    ///
    /// Break 1: read `apps[0]` -> roles swapped. Break 2: close identities only
    /// -> the operation row is missing. Break 3: one pass instead of a fixpoint
    /// -> the operation's routine identity is missing. Break 4: close the frame
    /// domain too -> the shard gains `routineOrderFrames`.
    ///
    /// Final panel (C8, G4): the anchor's internal id adds its routine's
    /// identity (break: close with an empty routine map -> missing), and the
    /// added identities sit in the full tree's order (break: append -> the
    /// order differs).
    #[test]
    fn shards_read_role_not_position() {
        let tree = shard_tree(P);
        let model = shard_model();
        let dep = "00000000-0000-0000-0000-0000000000d0";
        assert!(
            locale_compare(dep, P) == std::cmp::Ordering::Less,
            "precondition: the dependency sorts first"
        );
        let CborValue::Map(m) = &tree else {
            unreachable!()
        };
        let Some(CborValue::Array(apps)) = m.get("apps") else {
            unreachable!()
        };
        assert!(
            matches!(&apps[0], CborValue::Map(a) if matches!(a.get("appGuid"), Some(CborValue::Text(g)) if g == dep)),
            "precondition: apps[0] is the dependency"
        );

        let files = serialize_sharded(&tree, &model, "v", false);
        let manifest = files
            .iter()
            .find(|f| f.name == "manifest.json")
            .expect("manifest");
        let manifest: serde_json::Value = serde_json::from_slice(&manifest.bytes).unwrap();
        let role_of = |guid: &str| {
            manifest["shards"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["appGuid"] == guid)
                .map(|s| s["role"].as_str().unwrap().to_string())
        };
        assert_eq!(role_of(P).as_deref(), Some("primary"), "{manifest}");
        assert_eq!(role_of(dep).as_deref(), Some("dependency"), "{manifest}");

        let only = serialize_sharded(&tree, &model, "v", true);
        let names: Vec<&str> = only.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["primary.json", "manifest.json"]);
        let shard: serde_json::Value = serde_json::from_slice(&only[0].bytes).unwrap();
        assert_eq!(shard["apps"][0]["appGuid"], P, "the primary's shard");

        let ids: Vec<&str> = shard["identities"]["stableIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(
            shard["operationIndex"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["operationId"] == "mi/dop/op0"),
            "the witnessed dependency operation row is in the primary shard"
        );
        assert!(
            ids.contains(&format!("{dep}:Codeunit:10#to").as_str()),
            "the edge target's identity: {ids:?}"
        );
        assert!(
            ids.contains(&format!("{dep}:Codeunit:10#op").as_str()),
            "the operation's routine identity (second pass): {ids:?}"
        );
        assert!(
            ids.contains(&format!("{dep}:Codeunit:10#anc").as_str()),
            "the anchor's routine identity, through the model: {ids:?}"
        );
        let full_order = [
            format!("{P}:Codeunit:50100"),
            format!("{P}:Codeunit:50100#p1"),
            format!("{dep}:Codeunit:10#op"),
            format!("{dep}:Codeunit:10#to"),
            format!("{dep}:Codeunit:10#anc"),
            // The subscriber that some build only runs so (ENG-1227).
            format!("{dep}:Codeunit:10#sub"),
        ];
        assert_eq!(ids, full_order, "the full tree's identity order");
        assert!(
            shard.get("routineOrderFrames").is_none(),
            "a shard never carries routineOrderFrames"
        );

        // O13: the manifest guid in upper case, every id in lower case. The
        // primary shard still holds its `apps[]` row and the primary rows.
        let upper = P.to_ascii_uppercase();
        let mut tree = tree;
        if let CborValue::Map(m) = &mut tree
            && let Some(CborValue::Array(apps)) = m.get_mut("apps")
            && let CborValue::Map(a) = &mut apps[1]
        {
            a.insert("appGuid".into(), txt(&upper));
        }
        let only = serialize_sharded(&tree, &model, "v", true);
        let shard: serde_json::Value = serde_json::from_slice(&only[0].bytes).unwrap();
        assert_eq!(shard["apps"][0]["appGuid"], upper.as_str(), "{shard}");
        assert!(
            shard["capabilityFacts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["subject"] == format!("{P}:Codeunit:50100#p1")),
            "an upper-case manifest guid keeps the primary's lower-case rows: {shard}"
        );
    }

    /// T9-keys, the shard half (#220 spec §5; O4): every key of
    /// `SNAPSHOT_KEYS` is one `slice_for_app` handles. A tree holding every key,
    /// each row of a FOREIGN app, sliced for the primary: Header, Input and Gap
    /// keys are copied verbatim, `routineOrderFrames` is skipped, and every
    /// other key keeps no foreign string. A classed key the slice does not
    /// match is copied whole and fails.
    #[test]
    fn slice_for_app_handles_every_classed_key() {
        assert!(
            !SNAPSHOT_KEYS.is_empty(),
            "SNAPSHOT_KEYS lists every top-level key"
        );
        let foreign = "ffff0220-0000-0000-0000-0000000000ff";
        let fid = format!("{foreign}:Codeunit:1#f");
        let row = map(vec![
            ("kind", txt("required")),
            ("subject", txt(&fid)),
            ("stableId", txt(&fid)),
            ("routineId", txt(&fid)),
            ("routine", txt(&fid)),
            ("from", txt(&fid)),
            ("to", txt(&fid)),
            ("permissionSet", txt(&fid)),
            ("binding", map(vec![("publisherObject", txt(&fid))])),
        ]);
        // In a snapshot only when it has rows, so no key of `SNAPSHOT_KEYS`.
        let optional = [(EVENTS_BY_BUILD, KeyClass::Behaviour)];
        let mut snap: IndexMap<String, CborValue> = IndexMap::new();
        for (key, class) in SNAPSHOT_KEYS.iter().chain(&optional) {
            let v = match (*key, class) {
                (_, KeyClass::Header | KeyClass::Input | KeyClass::Gap) => {
                    CborValue::Array(vec![txt(&fid)])
                }
                ("apps", _) => CborValue::Array(vec![
                    map(vec![("appGuid", txt(P)), ("role", txt("primary"))]),
                    map(vec![("appGuid", txt(foreign)), ("role", txt("dependency"))]),
                ]),
                ("identities", _) => map(vec![
                    ("stableIds", CborValue::Array(vec![txt(&fid)])),
                    ("displayNames", CborValue::Array(vec![txt("x")])),
                ]),
                ("routineOrderFrames", _) => map(vec![(fid.as_str(), CborValue::Array(vec![]))]),
                _ => CborValue::Array(vec![row.clone()]),
            };
            snap.insert((*key).to_string(), v);
        }
        let shard = slice_for_app(&snap, P);
        for (key, class) in SNAPSHOT_KEYS.iter().chain(&optional) {
            match (*key, class) {
                (_, KeyClass::Header | KeyClass::Input | KeyClass::Gap) => {
                    assert_eq!(
                        format!("{:?}", shard.get(*key)),
                        format!("{:?}", snap.get(*key)),
                        "{key} is copied verbatim"
                    );
                }
                ("routineOrderFrames", _) => {
                    assert!(shard.get(*key).is_none(), "a shard has no {key}");
                }
                _ => {
                    let mut got = Vec::new();
                    texts(shard.get(*key).expect("key kept"), &mut got);
                    assert!(
                        got.iter().all(|s| !s.starts_with(foreign)),
                        "{key} is narrowed by the slice: {got:?}"
                    );
                }
            }
        }
    }

    /// Every leaf path of `v` (array indices dropped), whatever its value.
    fn leaf_paths(v: &CborValue, path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
        match v {
            CborValue::Array(a) => a.iter().for_each(|x| leaf_paths(x, path, out)),
            CborValue::Map(m) => {
                for (k, x) in m {
                    path.push(k.clone());
                    leaf_paths(x, path, out);
                    path.pop();
                }
            }
            _ => out.push(path.clone()),
        }
    }

    /// Final panel F6 (round 2): EVERY variant of every serialized row type,
    /// built by hand with every optional field present, has each leaf field
    /// classified (`is_classified`): every `SnapValueSource` variant (as
    /// `resourceArgSource`, nested in `initializer`, inside `extra` and as
    /// `targetIdSource`), every `SnapTempState`, every `SnapCapabilityExtra`,
    /// every `SnapshotGraphEdge`, the Evidence rows, a resolution, a branch
    /// frame, `inputsMetadata`, a root classification, an event declaration
    /// with its binding, a coverage record and a gap. DD and R5B emit only
    /// some of them.
    ///
    /// Break: drop one data name (`modal`) from `NON_REFERENCE_FIELDS` -> it
    /// is reported.
    #[test]
    fn every_row_variant_field_is_classified() {
        use crate::engine::l4::combined_graph::TriggerFires;
        use crate::engine::l5::snapshot::{
            SnapTempState, SnapshotAnalysisGap, SnapshotCallsiteResolution, SnapshotCoverageRecord,
            SnapshotEventDeclaration, SnapshotGraphEdge, SnapshotRange,
            SnapshotRootClassificationSlot, SnapshotSourceAnchor, SnapshotSubscriberBinding,
            SnapshotUnresolvedCandidate,
        };
        let s = |x: &str| x.to_string();
        let temps = || {
            vec![
                SnapTempState::Known { value: true },
                SnapTempState::ParameterDependent { parameter_index: 1 },
                SnapTempState::Unknown,
            ]
        };
        let mut sources = vec![
            SnapValueSource::Literal { value: s("x") },
            SnapValueSource::Enum {
                enum_name: s("E"),
                member: Some(s("M")),
            },
            SnapValueSource::Parameter {
                index: 0,
                var_name: s("p"),
            },
        ];
        sources.push(SnapValueSource::TableField {
            table_id: format!("{P}/table/1"),
            field_name: s("No."),
        });
        sources.push(SnapValueSource::Expression);
        sources.push(SnapValueSource::Unknown);
        let nested: Vec<SnapValueSource> = sources
            .iter()
            .map(|v| SnapValueSource::ConstantVar {
                var_name: s("c"),
                initializer: Box::new(v.clone()),
            })
            .collect();
        sources.extend(nested);
        let mut extras: Vec<SnapCapabilityExtra> = temps()
            .into_iter()
            .map(|t| SnapCapabilityExtra::Table {
                op_subtype: Some(s("o")),
                record_variable_id: Some(s("r")),
                temp_state: Some(t),
            })
            .collect();
        extras.push(SnapCapabilityExtra::Dispatch {
            object_type: s("Page"),
            modal: Some(true),
        });
        extras.push(SnapCapabilityExtra::Event {
            event_class: s("integration"),
            include_sender: Some(true),
        });
        for v in &sources {
            extras.push(SnapCapabilityExtra::Http {
                method: s("GET"),
                body_arg_source: Some(v.clone()),
                possible: true,
            });
            extras.push(SnapCapabilityExtra::Storage {
                key_arg_source: Some(v.clone()),
                value_arg_source: Some(v.clone()),
                scope: Some(s("company")),
            });
        }
        let routine = format!("{P}:Codeunit:1#a");
        let full_fact = |kind: &str, extra: SnapCapabilityExtra, src: SnapValueSource| {
            let mut f = fact(&routine);
            f.resource_kind = s(kind);
            f.resource_id = Some(format!("{P}/table/1"));
            f.resource_arg_source = Some(src);
            f.witness_operation_id = Some(s("mi/h/op0"));
            f.witness_callsite_id = Some(s("mi/h/cs0"));
            f.extra = Some(extra);
            f.witness_first_hop_operation_id = Some(s("mi/h/op1"));
            f.witness_first_hop_event_id = Some(s("mi/h::E"));
            crate::engine::l5::snapshot::SnapshotCapabilityFact::from(f)
        };
        let mut facts = Vec::new();
        for (i, e) in extras.iter().enumerate() {
            let src = sources[i % sources.len()].clone();
            for kind in ["table", "event", "http"] {
                facts.push(full_fact(kind, e.clone(), src.clone()));
            }
        }
        let anchor = SnapshotSourceAnchor {
            source_unit_id: s("u"),
            range: SnapshotRange {
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: 2,
            },
            enclosing_routine_id: s("mi/h"),
            syntax_kind: s("call"),
        };
        let (cs, from, to, eid) = (s("mi/h/cs0"), routine.clone(), routine.clone(), s("e0"));
        let mut edges = vec![
            SnapshotGraphEdge::DirectCall {
                kind: "direct-call",
                callsite_id: cs.clone(),
                from: from.clone(),
                to: to.clone(),
                source_anchor: anchor.clone(),
                edge_id: eid.clone(),
            },
            SnapshotGraphEdge::VariableTypedCall {
                kind: "variable-typed-call",
                callsite_id: cs.clone(),
                from: from.clone(),
                to: to.clone(),
                receiver_type: s("Codeunit X"),
                fires: None,
                source_anchor: anchor.clone(),
                edge_id: eid.clone(),
            },
            SnapshotGraphEdge::InterfaceDispatch {
                kind: "interface-dispatch",
                callsite_id: cs.clone(),
                from: from.clone(),
                to: to.clone(),
                interface_name: s("I"),
                candidate_count: 2,
                source_anchor: anchor.clone(),
                edge_id: eid.clone(),
            },
            SnapshotGraphEdge::ObjectRunResolved {
                kind: "object-run",
                callsite_id: cs.clone(),
                from: from.clone(),
                to: to.clone(),
                target_object: format!("{P}:Codeunit:1"),
                object_type: s("Codeunit"),
                fires: None,
                source_anchor: anchor.clone(),
                edge_id: eid.clone(),
            },
            SnapshotGraphEdge::EventDispatch {
                kind: "event-dispatch",
                from: from.clone(),
                to: to.clone(),
                event_id: s("mi/h::E"),
                publish_anchor: anchor.clone(),
                subscriber_anchor: anchor.clone(),
                edge_id: eid.clone(),
            },
            SnapshotGraphEdge::ImplicitTrigger {
                kind: "implicit-trigger",
                from: from.clone(),
                to: to.clone(),
                operation_id: s("mi/h/op0"),
                trigger_kind: s("OnValidate"),
                fires: TriggerFires::Maybe,
                anchor: Some(anchor.clone()),
                edge_id: eid.clone(),
            },
        ];
        for v in &sources {
            edges.push(SnapshotGraphEdge::ObjectRunUnresolved {
                kind: "object-run-unresolved",
                callsite_id: cs.clone(),
                from: from.clone(),
                target_object: Some(format!("{P}:Codeunit:1")),
                target_id_source: v.clone(),
                object_type: s("Codeunit"),
                source_anchor: anchor.clone(),
                edge_id: eid.clone(),
            });
        }
        let mut op = op_row("mi/h/op0", &routine);
        op.control_context = Some("loop".into());
        op.under_asserterror = Some(true);
        let mut csr = cs_row("mi/h/cs0", &routine);
        csr.control_context = Some("loop".into());
        csr.under_asserterror = Some(true);
        let resolution = SnapshotCallsiteResolution {
            callsite_id: cs.clone(),
            from: from.clone(),
            callee_display: s("X.Y"),
            dispatch_kind: s("direct"),
            status: s("resolved"),
            resolved_edges: vec![eid.clone()],
            candidates: Some(vec![to.clone()]),
            open_world: Some(true),
            unresolved_candidates: Some(vec![SnapshotUnresolvedCandidate {
                object_id: format!("{P}:Codeunit:1"),
                reason: s("r"),
            }]),
            result_consumed: Some(true),
            under_asserterror: Some(true),
            publisher_scoped: false,
            build_chooses: true,
        };
        let mut frame = frames().remove(1);
        frame.branch_always_terminates = Some(true);
        frame.branch_may_fall_through = Some(false);
        frame.branch_terminates_by = Some(s("error"));
        frame.arm_of = Some(0);
        let mut meta: IndexMap<String, CborValue> = IndexMap::new();
        meta.insert("rootsConfigIgnored".into(), CborValue::Bool(true));

        let rows: Vec<(&str, CborValue)> = vec![
            ("capabilityFacts", capability_facts_to_cbor(&facts)),
            ("typedEdges", to_cbor_value(&edges)),
            ("operationIndex", to_cbor_value(&vec![op])),
            ("callsiteIndex", to_cbor_value(&vec![csr])),
            ("callsiteResolutions", to_cbor_value(&vec![resolution])),
            ("routineOrderFrames", to_cbor_value(&vec![frame])),
            ("inputsMetadata", CborValue::Map(meta)),
            (
                "rootClassifications",
                to_cbor_value(&vec![SnapshotRootClassificationSlot {
                    routine_id: routine.clone(),
                    kinds: vec![s("trigger")],
                    externally_reachable: true,
                    source: s("config"),
                    confidence: s("static"),
                    source_anchor: Some(anchor.clone()),
                    config_entry_id: Some(s("c1")),
                    resolution_status: Some(s("resolved")),
                }]),
            ),
            (
                "eventDeclarations",
                to_cbor_value(&vec![SnapshotEventDeclaration {
                    kind: s("subscriber"),
                    routine: routine.clone(),
                    event_id: s("mi/h::E"),
                    binding: Some(SnapshotSubscriberBinding {
                        publisher_object: format!("{P}:Codeunit:1"),
                        event_name: s("OnX"),
                    }),
                    source_anchor: anchor.clone(),
                }]),
            ),
            (
                "coverage",
                to_cbor_value(&vec![SnapshotCoverageRecord {
                    subject: routine.clone(),
                    direct_status: "complete".into(),
                    inherited_status: "partial".into(),
                    reasons: vec!["r".into()],
                    unknown_targets: vec![routine.as_str().into()],
                }]),
            ),
            (
                "analysisGaps",
                to_cbor_value(&vec![SnapshotAnalysisGap {
                    kind: s("parse-incomplete"),
                    subject: routine.clone(),
                    detail: s("d"),
                    role: s("primary"),
                }]),
            ),
        ];
        let mut unlisted: std::collections::BTreeSet<String> = Default::default();
        let mut seen = 0usize;
        for (key, v) in &rows {
            let mut paths = Vec::new();
            leaf_paths(v, &mut Vec::new(), &mut paths);
            seen += paths.len();
            for p in paths {
                if !is_classified(key, &p) {
                    unlisted.insert(format!("{key}.{}", p.join(".")));
                }
            }
        }
        assert!(
            seen > 500,
            "precondition: every variant built ({seen} leaves)"
        );
        assert!(unlisted.is_empty(), "unclassified fields: {unlisted:?}");
    }
}

/// Cone-memory step 1, T4 (snapshot and permission half): an inherited fact
/// read through the compact view reaches the snapshot row and
/// `make_required_perm` with the right witnesses for each first-hop kind. The
/// policy half is in `policy_facts_oracle_tests`.
#[cfg(test)]
mod stable_field_id_tests {
    /// ENG-217 (sol r2, Fable r2): a key of app X's tableextension may name
    /// a field of the table it extends, declared by app B: its stable id is
    /// B's (`B:Table:36#3`), never the raw internal id.
    /// DISCRIMINATION (2026-11-27, break then restored, green): converting
    /// with the key's table's app only (the old rule) returns the internal id
    /// and fails "another app's field".
    #[test]
    fn a_field_of_another_app_takes_its_own_apps_stable_id() {
        assert_eq!(
            super::internal_field_to_stable("x/table/50100/50100", "x"),
            "x:Table:50100#50100",
            "own app's field"
        );
        assert_eq!(
            super::internal_field_to_stable("b/table/36/3", "x"),
            "b:Table:36#3",
            "another app's field"
        );
    }
}

#[cfg(test)]
mod cone_memory_t4_tests {
    use super::*;
    use crate::engine::l5::snapshot::compose_snapshot_from_base;
    use crate::engine::l5::test_support::{T4_FILES, inline_model};

    fn routine<'m>(m: &'m Model, name: &str) -> &'m crate::program::model::workspace::ModelRoutine {
        let rs: Vec<_> = m
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == name)
            .collect();
        assert_eq!(rs.len(), 1, "precondition: one routine {name}");
        rs[0]
    }

    /// The `derivedFromCapability` of `subject`'s permission row on `target`.
    fn dfc(perms: &CborValue, subject: &str, target: &str) -> IndexMap<String, CborValue> {
        let CborValue::Array(rows) = perms else {
            panic!("permissions are an array")
        };
        let found: Vec<IndexMap<String, CborValue>> = rows
            .iter()
            .filter_map(|r| match r {
                CborValue::Map(m)
                    if matches!(m.get("subject"), Some(CborValue::Text(s)) if s == subject)
                        && matches!(m.get("target"), Some(CborValue::Text(t)) if t == target) =>
                {
                    match m.get("derivedFromCapability") {
                        Some(CborValue::Map(d)) => Some(d.clone()),
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            found.len(),
            1,
            "one permission row of {subject} on {target}"
        );
        found.into_iter().next().unwrap()
    }

    fn text(d: &IndexMap<String, CborValue>, k: &str) -> Option<String> {
        match d.get(k) {
            Some(CborValue::Text(s)) => Some(s.clone()),
            _ => None,
        }
    }

    /// T4a/b/c. (a) call hop: `Caller`'s inherited `execute` names CALLER's
    /// call site, not `Runner`'s own. (b) trigger hop: `Inserter`'s inherited
    /// `modify` has no call site, keeps the trigger's operation witness, and
    /// carries its own `Insert` op as the first-hop op, in the row and the
    /// permission. (c) event hop: `OnT4`'s inherited `modify` carries the
    /// event as the first-hop event, in the row and the permission.
    /// DISCRIMINATION: `witness_callsite_id()` returns the rep's call site →
    /// (a) fails; `witness_first_hop_operation_id()` returns the rep's → (b)
    /// fails; `witness_first_hop_event_id()` returns the rep's → (c) fails.
    #[test]
    fn t4_inherited_witnesses_reach_rows_and_permissions() {
        let m = inline_model(&T4_FILES);
        let base = build_r3a3_source_base_with_arms(&m);
        let snap = compose_snapshot_from_base(&m, &base, None);
        let perms = derive_permissions(&m, &base);
        let rows = |r: &crate::program::model::workspace::ModelRoutine, op: &str| {
            snap.capability_facts
                .iter()
                .filter(|f| {
                    f.subject() == r.stable_routine_id
                        && f.provenance() == "inherited"
                        && f.op() == op
                })
                .collect::<Vec<_>>()
        };

        // (a) call hop.
        let (caller, runner) = (routine(&m, "Caller"), routine(&m, "Runner"));
        let caller_cs = caller
            .call_sites
            .iter()
            .find(|c| {
                matches!(&c.callee, crate::program::body::features::PCallee::Bare { name } if name == "Runner")
            })
            .expect("precondition: Caller's call site to Runner")
            .id
            .clone();
        let runner_direct = &base.direct_full[&runner.id];
        let runner_cs = runner_direct
            .iter()
            .find(|f| f.op == "execute")
            .and_then(|f| f.witness_callsite_id.clone())
            .expect("precondition: Runner's direct execute has its own call-site witness");
        assert_ne!(caller_cs, runner_cs);
        let a = rows(caller, "execute");
        assert_eq!(a.len(), 1, "Caller inherits one execute: {a:?}");
        assert_eq!(a[0].via(), "call");
        assert_eq!(a[0].witness_callsite_id(), Some(caller_cs.as_str()));
        // (An `execute` fact has no resource id, so it makes no permission
        // row: `derive_permissions` needs one. The call site reaches policy's
        // evidence instead, `policy_facts_oracle_tests`'s T4.)
        assert_eq!(a[0].resource_id(), None);

        // (b) trigger hop.
        let ins = routine(&m, "Inserter");
        let ins_op = ins
            .record_operations
            .iter()
            .find(|o| o.op == "Insert")
            .expect("precondition: Inserter's Insert op")
            .id
            .clone();
        let b = rows(ins, "modify");
        assert_eq!(b.len(), 1, "Inserter inherits one modify: {b:?}");
        assert_eq!(b[0].via(), "implicit-trigger");
        assert_eq!(b[0].witness_callsite_id(), None);
        assert_eq!(b[0].witness_first_hop_operation_id(), Some(ins_op.as_str()));
        let trig_op = b[0]
            .witness_operation_id()
            .expect("the trigger's op")
            .to_string();
        assert_ne!(trig_op, ins_op, "witness_operation_id stays the trigger's");
        let other = stable_table_from_internal(b[0].resource_id().unwrap());
        let d = dfc(&perms, &ins.stable_routine_id, &other);
        assert_eq!(text(&d, "witnessFirstHopOperationId"), Some(ins_op));
        assert_eq!(text(&d, "witnessCallsiteId"), None);

        // (c) event hop.
        let publisher = routine(&m, "OnT4");
        let c = rows(publisher, "modify");
        assert_eq!(c.len(), 1, "OnT4 inherits one modify: {c:?}");
        assert_eq!(c[0].via(), "event-dispatch");
        assert_eq!(c[0].witness_callsite_id(), None);
        let ev = c[0]
            .witness_first_hop_event_id()
            .expect("the dispatched event")
            .to_string();
        assert!(
            ev.contains("OnT4") || ev.to_lowercase().contains("ont4"),
            "event id {ev}"
        );
        let d = dfc(&perms, &publisher.stable_routine_id, &other);
        assert_eq!(text(&d, "witnessFirstHopEventId"), Some(ev));
        assert_eq!(text(&d, "witnessCallsiteId"), None);
    }
}
