//! COVERAGE (R2d) — the `AnalysisCoverage` "no silent clean" accounting,
//! ported from al-sem's `src/resolve/coverage.ts` (`buildCoverage`, 67 lines).
//! Moved from `engine::l3` in engine-switch S9.6.
//!
//! A pure function over the model's calls (the program engine's) + the routine
//! flags (`bodyAvailable` / `parseIncomplete`) + the workspace source units + the
//! index-stage diagnostics.
//!
//! === The exact `buildCoverage` contract (Rev 2 MUST-FIXes) ===
//!
//!   - `sourceUnitsTotal` = count of `kind == "source"` units.
//!   - `sourceUnitsParsed` = that count MINUS the units whose `id` appears as the
//!     `sourceRef` of an index-stage diagnostic with EXACTLY
//!     `stage == "index"` && `severity == "warning"` && `sourceRef` present
//!     (`sourceRef === unit.id`). `info`-severity diagnostics do NOT decrement.
//!     SOURCE-ONLY: the corpus never emits such a warning (`failedUnitRefs` is
//!     empty → parsed == total), but the decrement logic is implemented correctly
//!     and exercised by the `warning_unparsed` vector.
//!   - `routinesTotal` = routine count; `routinesBodyAvailable` = count of
//!     `bodyAvailable`; `routinesParseIncomplete` = the StableRoutineId[] of the
//!     `parseIncomplete` routines. `bodyAvailable` and `parseIncomplete` are
//!     INDEPENDENT filters over the L2 flags, NOT a partition (a routine can be
//!     neither, e.g. a syntax-error body that still has a code block → both true).
//!   - `opaqueApps` = the appGuid[] of `sourceKind == "symbol-only"` apps. `[]`
//!     source-only (no deps); NON-EMPTY cross-app (R2.5b) — it lists the symbol-only
//!     dep app guids. As of R3a-0 (al-sem `81d538a`+`f1650ba`, Fix 2): `buildCoverage`
//!     reads `index.identity.apps.filter(sourceKind == "symbol-only")`, and
//!     `withDependencyArtifacts` now stamps the dep `AppIdentity`s (with `sourceKind`,
//!     from the artifact header) into `identity.apps` — so the symbol-only deps appear.
//!   - `unresolvedCallsites` = a MULTISET (`.map` over EDGES — NOT unique sites):
//!     every call-graph edge whose `resolution ∈ {unknown, ambiguous,
//!     member-not-found, external-target}` → its stable callsiteId. Duplicates are
//!     PRESERVED (an interface multi-edge callsite can emit the SAME stable id more
//!     than once); the projection sorts but NEVER dedups. `opaque`, `builtin`, and
//!     `maybe` resolutions are EXCLUDED.
//!   - `dynamicDispatchSites` = a MULTISET: edges with `dispatchKind == "dynamic"`
//!     → their stable operationId. Duplicates preserved; sorted; never deduped.
//!     `dynamicDispatchSites` is `OperationId[]` and `unresolvedCallsites` is
//!     `CallsiteId[]` — they are NOT array-subsets of each other.
//!
//! The projection ids are in STABLE form (StableRoutineId / StableCallsiteId /
//! StableOperationId), matching the golden generator byte-for-byte. Lists are
//! sorted in byte order.

use std::collections::HashMap;

use super::calls::CallEdge;
use super::role::Role;
use super::taxonomy::{DispatchKind, Resolution};
use super::workspace::{Model, ModelRoutine};

// ---------------------------------------------------------------------------
// Inputs the source-unit accounting needs (the L3 `buildCoverage` reads these
// from the index + the workspace providers). Kept minimal + owned so the offline
// vector path can construct them directly.
// ---------------------------------------------------------------------------

/// A workspace source unit (the `SourceUnit` subset `buildCoverage` reads: `id` +
/// `kind`). Only `kind == "source"` units are counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageUnit {
    pub id: String,
    pub kind: String,
}

/// An index-stage diagnostic (the `Diagnostic` subset `buildCoverage` reads:
/// `stage` + `severity` + `sourceRef`). The MESSAGE is intentionally NOT carried —
/// `buildCoverage` keys ONLY on the (stage, severity, sourceRef) triple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageDiagnostic {
    pub stage: String,
    pub severity: String,
    /// `sourceRef === SourceUnit.id` when present. `None` (absent) never decrements.
    pub source_ref: Option<String>,
}

// ---------------------------------------------------------------------------
// The AnalysisCoverage projection — the golden document shape. Field order +
// names match `scripts/r2d-l3cov-projection.ts` (and `model.ts AnalysisCoverage`).
// FORBIDDEN later-gate / L4 fields are structurally absent (built key-by-key).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct AnalysisCoverage {
    #[serde(rename = "sourceUnitsTotal")]
    pub source_units_total: usize,
    #[serde(rename = "sourceUnitsParsed")]
    pub source_units_parsed: usize,
    #[serde(rename = "routinesTotal")]
    pub routines_total: usize,
    #[serde(rename = "routinesBodyAvailable")]
    pub routines_body_available: usize,
    /// SORTED StableRoutineId[] (duplicates preserved — never deduped).
    #[serde(rename = "routinesParseIncomplete")]
    pub routines_parse_incomplete: Vec<String>,
    /// appGuid[] of symbol-only apps — EMPTY source-only.
    #[serde(rename = "opaqueApps")]
    pub opaque_apps: Vec<String>,
    /// SORTED StableCallsiteId MULTISET (the 4 unresolved resolutions; dups preserved).
    #[serde(rename = "unresolvedCallsites")]
    pub unresolved_callsites: Vec<String>,
    /// SORTED StableOperationId MULTISET (dispatchKind == "dynamic"; dups preserved).
    #[serde(rename = "dynamicDispatchSites")]
    pub dynamic_dispatch_sites: Vec<String>,
}

// ---------------------------------------------------------------------------
// The 4 unresolved resolutions. Match EXACTLY — `opaque` / `builtin` / `maybe`
// are NOT counted (Rev 2 MUST-FIX #2).
// ---------------------------------------------------------------------------

fn is_unresolved_resolution(resolution: Resolution) -> bool {
    matches!(
        resolution,
        Resolution::Unknown(_)
            | Resolution::Ambiguous
            | Resolution::MemberNotFound
            | Resolution::ExternalTarget
    )
}

// ---------------------------------------------------------------------------
// Stable-id projection for callsite / operation ids. The internal RoutineId is
// `{appScope}/{hash}` (two `/`-parts) and the callsite / operation ids
// embed it as a prefix; rewrite the prefix to the StableRoutineId.
// ---------------------------------------------------------------------------

fn stable_site(site_id: &str, by_internal: &HashMap<String, String>) -> String {
    match site_id.rsplit_once('/') {
        Some((prefix, suffix)) => {
            let stable_prefix = by_internal
                .get(prefix)
                .cloned()
                .unwrap_or_else(|| prefix.to_string());
            format!("{stable_prefix}/{suffix}")
        }
        None => site_id.to_string(),
    }
}

// ---------------------------------------------------------------------------
// The pure port of `buildCoverage`.
// ---------------------------------------------------------------------------

/// Build the `AnalysisCoverage` from the resolved-workspace inputs:
/// - `routines` — the L3 routines (carry `bodyAvailable` / `parseIncomplete` + the
///   StableRoutineId).
/// - `apps` — the workspace apps (for `opaqueApps`); a `(appGuid, sourceKind)` pair.
///   Source-only → all `"source"` → `opaqueApps` empty.
/// - `call_graph` — the resolved call edges (R2b), INTERNAL ids.
/// - `units` — the workspace source units.
/// - `index_diagnostics` — the index-stage diagnostics (for the decrement).
/// - `by_internal` — internal RoutineId → StableRoutineId map (for stable ids).
///
/// Multisets PRESERVE duplicates (the `.map` over edges); each is sorted with the
/// byte-order comparator at the end. The 4-resolution filter + the dynamic filter
/// match al-sem exactly.
pub fn build_coverage(
    routines: &[ModelRoutine],
    apps: &[(String, String)],
    call_graph: &[CallEdge],
    units: &[CoverageUnit],
    index_diagnostics: &[CoverageDiagnostic],
    by_internal: &HashMap<String, String>,
) -> AnalysisCoverage {
    // --- source units + the warning-diagnostic failedUnitRefs decrement. ---
    let source_units: Vec<&CoverageUnit> = units.iter().filter(|u| u.kind == "source").collect();
    let failed_unit_refs: std::collections::HashSet<&str> = index_diagnostics
        .iter()
        .filter(|d| d.stage == "index" && d.severity == "warning" && d.source_ref.is_some())
        .filter_map(|d| d.source_ref.as_deref())
        .collect();
    let source_units_parsed = source_units
        .iter()
        .filter(|u| !failed_unit_refs.contains(u.id.as_str()))
        .count();

    // --- opaque apps (symbol-only) — empty source-only. ---
    let opaque_apps: Vec<String> = apps
        .iter()
        .filter(|(_, source_kind)| source_kind == "symbol-only")
        .map(|(app_guid, _)| app_guid.clone())
        .collect();

    // --- routine counts + parse-incomplete StableRoutineIds. ---
    let routines_body_available = routines.iter().filter(|r| r.body_available).count();
    let mut routines_parse_incomplete: Vec<String> = routines
        .iter()
        .filter(|r| r.parse_incomplete)
        .map(|r| r.stable_routine_id.clone())
        .collect();
    routines_parse_incomplete.sort();

    // --- unresolved callsites MULTISET (4 resolutions; dups PRESERVED). ---
    let mut unresolved_callsites: Vec<String> = call_graph
        .iter()
        .filter(|e| is_unresolved_resolution(e.resolution))
        .map(|e| stable_site(&e.callsite_id, by_internal))
        .collect();
    unresolved_callsites.sort();

    // --- dynamic dispatch sites MULTISET (dispatchKind == "dynamic"; dups PRESERVED). ---
    let mut dynamic_dispatch_sites: Vec<String> = call_graph
        .iter()
        .filter(|e| e.dispatch_kind == DispatchKind::Dynamic)
        .map(|e| stable_site(&e.operation_id, by_internal))
        .collect();
    dynamic_dispatch_sites.sort();

    AnalysisCoverage {
        source_units_total: source_units.len(),
        source_units_parsed,
        routines_total: routines.len(),
        routines_body_available,
        routines_parse_incomplete,
        opaque_apps,
        unresolved_callsites,
        dynamic_dispatch_sites,
    }
}

/// ENG-1186: for each row, whether an earlier row is the same routine in another copy of a body that
/// the arms of a split header share, under one object number or two. A routine in an `#if` of the body
/// may be in a later copy only.
/// Only the workspace's rows: a symbol-only one has no place.
fn listed_before(routines: &[ModelRoutine], ours: impl Fn(&ModelRoutine) -> bool) -> Vec<bool> {
    let mut first: HashMap<_, (&str, u32)> = HashMap::new();
    (routines.iter())
        .map(|r| {
            let a = &r.source_anchor;
            if !ours(r) || a.source_unit_id.is_empty() {
                return false;
            }
            let place = (&a.source_unit_id, a.start_line, a.start_column);
            let key = (place, &r.name, &r.enclosing_member, r.parameters.len());
            let own = (r.object_id.as_str(), r.object_copy);
            *first.entry(key).or_insert(own) != own
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Model entry point — the post-resolve / pre-summary capture the dump reads.
// ---------------------------------------------------------------------------

impl Model {
    /// Build the `AnalysisCoverage` for the resolved workspace (R2d), over the
    /// model's calls. The primary app's apps are all `"source"` (→ `opaqueApps`
    /// empty), and the workspace carries no index-stage warning (→
    /// `failedUnitRefs` empty → parsed == total). `units` /
    /// `index_diagnostics` are passed in by the caller (the dump supplies the real
    /// discovered units; the offline path supplies the vector's units).
    pub fn project_coverage(
        &self,
        units: &[CoverageUnit],
        index_diagnostics: &[CoverageDiagnostic],
    ) -> AnalysisCoverage {
        let ws = &self.workspace;
        let resolved = &self.calls;
        // Coverage is the primary app's: a cross-app model (engine-switch S8.3) also
        // holds the dependency code the workspace demands, which is not the
        // workspace's to cover. A single-app model holds nothing else.
        // ENG-1186: a body that the copies of a split header share is covered once.
        let again = listed_before(&ws.routines, |r| self.routine_role(r) == Role::Primary);
        let routines: Vec<ModelRoutine> = (ws.routines.iter().zip(&again))
            .filter(|(r, again)| self.routine_role(r) == Role::Primary && !**again)
            .map(|(r, _)| r.clone())
            .collect();

        let by_internal: HashMap<String, String> = (ws.routines.iter())
            .filter(|r| self.routine_role(r) == Role::Primary)
            .map(|r| (r.id.clone(), r.stable_routine_id.clone()))
            .collect();

        // Source-only: every workspace app is `"source"`. The L3 model has no
        // dependency-app boundaries in this path (those arrive in R2.5), so
        // `opaqueApps` is structurally empty. Derive the app guids from the
        // objects' app guid (a single-app source workspace).
        let mut app_guids: Vec<String> = ws
            .objects
            .iter()
            .filter(|o| self.object_role(o) == Role::Primary)
            .map(|o| o.app_guid.clone())
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        app_guids.sort();
        let apps: Vec<(String, String)> = app_guids
            .into_iter()
            .map(|g| (g, "source".to_string()))
            .collect();

        build_coverage(
            &routines,
            &apps,
            // The primary app's coverage: its routines' calls are always kept.
            resolved.kept_edges(),
            units,
            index_diagnostics,
            &by_internal,
        )
    }

    /// The coverage capture (the emitter + differential entry point): the
    /// workspace's `.al` files, as the command's `WorkspaceInputs` listed them, as
    /// `ws:<relPosix>` source units, then the coverage over the resolved model.
    /// SOURCE-ONLY: no index-stage warnings are produced, so `index_diagnostics`
    /// is empty and parsed == total. The unit ids + order match
    /// `project_workspace` byte-for-byte.
    pub fn project_coverage_inputs(
        &self,
        inputs: &crate::program::inputs::WorkspaceInputs,
    ) -> AnalysisCoverage {
        let units = coverage_source_units(inputs);
        let diagnostics: Vec<CoverageDiagnostic> = Vec::new();
        self.project_coverage(&units, &diagnostics)
    }
}

/// A workspace's `.al` files as `ws:<relPosix>` source units, in rel-posix
/// order. `sourceUnitsTotal` matches al-sem's unit count. Empty when the walk
/// failed (`WorkspaceInputs.al_files` is then empty: fail-closed — never throws).
///
/// The same set the model analyses (`select_program_files`): every file, a
/// nested `app.json` folder's included, as alc compiles them into the root app
/// (ENG-256).
pub fn coverage_source_units(
    inputs: &crate::program::inputs::WorkspaceInputs,
) -> Vec<CoverageUnit> {
    inputs
        .al_files
        .iter()
        .map(|f| CoverageUnit {
            id: format!("ws:{}", f.rel_posix),
            kind: "source".to_string(),
        })
        .collect()
}
