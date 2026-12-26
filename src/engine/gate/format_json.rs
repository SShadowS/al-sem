//! `format_json` — port of al-sem `src/contracts/document.ts` (`serializeDocument`),
//! `src/contracts/analyze.ts` (`wrapAnalyzeReport`), and
//! `src/cli/format-compact-json.ts` (`buildCompactReport`).
//!
//! ## Canonical serializer
//!
//! `serialize_document(value)` mirrors `serializeDocument(doc)` exactly:
//!   - Recursively sorts all object keys alphabetically.
//!   - Drops JSON null values (mirrors JS `undefined` omission: al-sem's
//!     `sortedReplacer` drops keys whose value is `undefined`; in Rust we never
//!     insert `null` for `None` fields — they are simply absent from the
//!     `serde_json::Value` we build by hand).
//!   - 2-space indent.
//!   - Single trailing `\n`.
//!
//! The A1 `serialize_detector_stats` in `registry.rs` is now a thin wrapper
//! over this canonical serializer (the stats array is a plain `Value::Array`
//! whose object elements already have sorted keys from `to_json_value`; wrapping
//! them through `serialize_document_value` is a no-op sort-wise).
//!
//! ## Envelope + payload assembly
//!
//! `build_analyze_json` assembles the full `DocumentEnvelope<"analyze-report", _>`
//! from the gate pipeline outputs and returns the serialized string (no trailing
//! newline — the caller appends one, matching al-sem's `process.stdout.write`).

use crate::engine::gate::projection::FindingSummary;
use crate::engine::l5::finding::StableEvidenceStep;
use crate::engine::l5::registry::{DetectorStats, Diagnostic};
use crate::program::model::coverage::AnalysisCoverage;

/// Per-finding opt-in evidence augmentation (only built/consumed under
/// `--with-evidence`). Aligned BY INDEX with `JsonFormatInputs.findings`.
///
/// - `evidence_path` is the stable-projected call chain (routineIds in `:`-form).
/// - `enclosing_member` / `originating_object` are the POSITION-derived member-trigger
///   discriminator (RE-1/RE-2): the member-wrapper whose range CONTAINS the finding's
///   primaryLocation start, smallest containing range. `None` when no member-trigger
///   wrapper contains the finding (object-level / procedure findings) — omitted.
pub struct FindingEvidence {
    pub evidence_path: Vec<StableEvidenceStep>,
    pub enclosing_member: Option<String>,
    pub originating_object: Option<String>,
}

// ---------------------------------------------------------------------------
// Canonical serializer (mirrors `serializeDocument` / `sortedReplacer`)
// ---------------------------------------------------------------------------

/// Recursively sort all object keys in a `serde_json::Value` alphabetically,
/// dropping any `Value::Null` entries (mirrors JS `undefined`-drop). Arrays
/// keep their order; primitives are returned as-is.
pub fn sort_and_drop_nulls(value: serde_json::Value) -> serde_json::Value {
    sort_keys(value, true)
}

/// [`sort_and_drop_nulls`] that KEEPS `null`s: for a value with a field whose
/// `null` is meaningful (digest's `testCoverage.ratio`, #254), sorted without
/// relying on serde_json's `Map` order.
pub fn sort_keys_keep_nulls(value: serde_json::Value) -> serde_json::Value {
    sort_keys(value, false)
}

fn sort_keys(value: serde_json::Value, drop_nulls: bool) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            // Collect, drop nulls, sort by key, recurse into values.
            //
            // NULL-vs-UNDEFINED ASSUMPTION (mirrors al-sem `sortedReplacer`, which
            // drops `undefined` but KEEPS `null`): this engine NEVER builds a genuine
            // JSON `null` into the analyze payload — every optional field is ABSENT
            // (the `if let Some(..)` insert pattern) when undefined, never inserted as
            // `Value::Null`. So dropping nulls here is equivalent to JS's undefined-drop.
            // If a future field is legitimately `null`-valued (not absent-when-missing),
            // this drop would silently squelch it — revisit then.
            let mut pairs: Vec<(String, serde_json::Value)> = map
                .into_iter()
                .filter(|(_, v)| !(drop_nulls && v.is_null()))
                .map(|(k, v)| (k, sort_keys(v, drop_nulls)))
                .collect();
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            let sorted: serde_json::Map<String, serde_json::Value> = pairs.into_iter().collect();
            serde_json::Value::Object(sorted)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.into_iter().map(|v| sort_keys(v, drop_nulls)).collect())
        }
        other => other,
    }
}

/// Canonical document serializer: recursively sorted object keys, null-drop,
/// 2-space indent, trailing `\n`.
///
/// Mirrors `serializeDocument` in al-sem `src/contracts/document.ts`.
/// This is the SINGLE canonical serializer used by both the JSON envelope and
/// the A1 `serialize_detector_stats` wrapper.
pub fn serialize_document_value(value: serde_json::Value) -> String {
    serialize_normalized_value(&sort_and_drop_nulls(value))
}

/// [`serialize_document_value`]'s formatting for a value whose keys are already
/// sorted ([`sort_and_drop_nulls`] / [`sort_keys_keep_nulls`]), so a caller can
/// keep a field whose `null` must stay (digest's `testCoverage.ratio`, #254).
pub fn serialize_normalized_value(value: &serde_json::Value) -> String {
    let mut out =
        serde_json::to_string_pretty(value).expect("serde_json serialization of sorted Value");
    out.push('\n');
    out
}

// ---------------------------------------------------------------------------
// FindingSummary → serde_json::Value (the payload `findings[]` shape)
// ---------------------------------------------------------------------------

/// Project a `FindingLocation` to a `serde_json::Value` object (sorted key
/// insertion order is irrelevant — `sort_and_drop_nulls` will sort them).
fn location_to_value(loc: &crate::engine::gate::projection::FindingLocation) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    obj.insert("column".to_string(), loc.column.into());
    obj.insert("file".to_string(), loc.file.clone().into());
    obj.insert("line".to_string(), loc.line.into());
    if let Some(ref oid) = loc.object_id {
        obj.insert("objectId".to_string(), oid.clone().into());
    }
    if let Some(ref oname) = loc.object_name {
        obj.insert("objectName".to_string(), oname.clone().into());
    }
    if let Some(ref rid) = loc.routine_id {
        obj.insert("routineId".to_string(), rid.clone().into());
    }
    if let Some(ref rname) = loc.routine_name {
        obj.insert("routineName".to_string(), rname.clone().into());
    }
    serde_json::Value::Object(obj)
}

/// Like `location_to_value`, but additionally attaches the POSITION-derived
/// `enclosingMember`/`originatingObject` discriminator (RE-1/RE-2) when present.
/// Used ONLY for a finding's `primaryLocation` under `--with-evidence`; both keys
/// are OMITTED when `None` (object-level/procedure findings) so absence is honest.
fn primary_location_to_value(
    loc: &crate::engine::gate::projection::FindingLocation,
    ev: &FindingEvidence,
) -> serde_json::Value {
    let mut v = location_to_value(loc);
    if let serde_json::Value::Object(ref mut obj) = v {
        if let Some(ref member) = ev.enclosing_member {
            obj.insert("enclosingMember".to_string(), member.clone().into());
        }
        if let Some(ref oo) = ev.originating_object {
            obj.insert("originatingObject".to_string(), oo.clone().into());
        }
    }
    v
}

/// The `--with-evidence` `evidencePath` as JSON, its lines 1-based (#368).
///
/// The steps hold the model's 0-based rows (`project_evidence_path` shares
/// `StableSourceAnchor` with the R4 finding projection, which keeps them); this is
/// where an evidence line leaves the engine, so the conversion happens here, once
/// ([`crate::engine::line_base`]). Columns stay 0-based.
fn evidence_path_to_value(steps: &[StableEvidenceStep]) -> serde_json::Value {
    use crate::engine::line_base::shown;
    let shown_steps: Vec<StableEvidenceStep> = steps
        .iter()
        .map(|s| {
            let mut s = s.clone();
            s.source_anchor.range.start_line = shown(s.source_anchor.range.start_line);
            s.source_anchor.range.end_line = shown(s.source_anchor.range.end_line);
            s
        })
        .collect();
    serde_json::to_value(&shown_steps).expect("StableEvidenceStep[] serializes to JSON")
}

/// Project a `FindingSummary` to a `serde_json::Value` (the `findings[]` element
/// shape from `src/projection/finding-summary.ts` as consumed by
/// `buildCompactReport`). Key order is irrelevant — `sort_and_drop_nulls` sorts.
fn finding_summary_to_value(s: &FindingSummary, ev: Option<&FindingEvidence>) -> serde_json::Value {
    let mut obj = serde_json::Map::new();

    // affectedObjects (always present, even when empty)
    let ao: Vec<serde_json::Value> = s
        .affected_objects
        .iter()
        .map(|x| x.clone().into())
        .collect();
    obj.insert("affectedObjects".to_string(), serde_json::Value::Array(ao));

    // affectedTables (always present, even when empty)
    let at: Vec<serde_json::Value> = s.affected_tables.iter().map(|x| x.clone().into()).collect();
    obj.insert("affectedTables".to_string(), serde_json::Value::Array(at));

    // confidence: { level, [cappedBy] }
    let mut conf = serde_json::Map::new();
    conf.insert("level".to_string(), s.confidence_level.clone().into());
    if let Some(ref cb) = s.confidence_capped_by {
        let arr: Vec<serde_json::Value> = cb.iter().map(|x| x.clone().into()).collect();
        conf.insert("cappedBy".to_string(), serde_json::Value::Array(arr));
    }
    obj.insert("confidence".to_string(), serde_json::Value::Object(conf));

    obj.insert("detector".to_string(), s.detector.clone().into());

    // evidencePath (opt-in, --with-evidence only) — the stable-projected call chain.
    // Always emitted under the flag (even when empty []) so the key's presence is the
    // schema signal; OMITTED entirely on the default path (ev is None).
    if let Some(e) = ev {
        obj.insert(
            "evidencePath".to_string(),
            evidence_path_to_value(&e.evidence_path),
        );
    }

    obj.insert("fingerprint".to_string(), s.fingerprint.clone().into());

    // fixHint (optional — omit when absent)
    if let Some((ref desc, ref safety)) = s.fix_hint {
        let mut fh = serde_json::Map::new();
        fh.insert("description".to_string(), desc.clone().into());
        fh.insert("safety".to_string(), safety.clone().into());
        obj.insert("fixHint".to_string(), serde_json::Value::Object(fh));
    }

    obj.insert("id".to_string(), s.id.clone().into());

    // #247: the routine-independent key (JSON only — never SARIF `fingerprints`,
    // where an equal value would merge distinct results).
    obj.insert(
        "looseFingerprint".to_string(),
        s.loose_fingerprint.clone().into(),
    );

    // ENG-718: the overlapping analyzer rule, only when there is one.
    if let Some(rule) = s.overlaps_rule {
        obj.insert("overlapsRule".to_string(), rule.into());
    }

    // pathCount — always emit (even 1); `pathCount` is defined as `number`
    // (not `number | undefined`) after projectFinding always assigns it.
    obj.insert(
        "pathCount".to_string(),
        serde_json::Value::Number(s.path_count.into()),
    );

    // primaryLocation (always present). Under --with-evidence it additionally carries the
    // position-derived enclosingMember/originatingObject discriminator (omitted when None).
    obj.insert(
        "primaryLocation".to_string(),
        match ev {
            Some(e) => primary_location_to_value(&s.primary_location, e),
            None => location_to_value(&s.primary_location),
        },
    );

    obj.insert("rootCause".to_string(), s.root_cause.clone().into());
    obj.insert("severity".to_string(), s.severity.clone().into());

    // terminalLocation (optional — omit when absent)
    if let Some(ref tl) = s.terminal_location {
        obj.insert("terminalLocation".to_string(), location_to_value(tl));
    }

    obj.insert("title".to_string(), s.title.clone().into());

    serde_json::Value::Object(obj)
}

// ---------------------------------------------------------------------------
// Diagnostic projection (mirrors `projectOneDiagnostic` + `projectDiagnostics`
// from `src/contracts/snapshot.ts`)
// ---------------------------------------------------------------------------

/// Project a single `Diagnostic` to its contract shape: `{ code, severity, message }`.
/// `code = "DIAG-${d.stage}"` — no anchor/subject (those are deferred in al-sem).
///
/// Mirrors `projectOneDiagnostic` from al-sem `src/contracts/snapshot.ts`.
fn project_one_diagnostic(d: &Diagnostic) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    obj.insert("code".to_string(), format!("DIAG-{}", d.stage).into());
    obj.insert("message".to_string(), d.message.clone().into());
    obj.insert("severity".to_string(), d.severity.clone().into());
    serde_json::Value::Object(obj)
}

/// Project `Vec<Diagnostic>` to the contract diagnostics array.
///
/// This engine does not implement al-sem's VERSION001 cache-version diagnostic
/// (the `versionDiagnostic()` prepend some callers may expect) — diagnostics are
/// projected as-is, with no version-mismatch entry ever injected.
pub fn project_diagnostics(diags: &[Diagnostic]) -> serde_json::Value {
    let arr: Vec<serde_json::Value> = diags.iter().map(project_one_diagnostic).collect();
    serde_json::Value::Array(arr)
}

// ---------------------------------------------------------------------------
// Envelope + payload assembly (mirrors `buildCompactReport` + `wrapAnalyzeReport`
// + `makeEnvelope`)
// ---------------------------------------------------------------------------

/// `schemaVersion` of the `analyze --with-evidence` document.
///
/// 1.1.0 (E3): additive `evidencePath` and `primaryLocation.enclosingMember` /
/// `originatingObject`. 2.0.0 (#368, MCP output plan §4.1): every `evidencePath`
/// line is 1-based and `payload.lineBase: 1` says so (a value's meaning changed:
/// major). 3.1.0 (ENG-1151): [`ANALYZE_SCHEMA_VERSION`] 3.0.0 plus the keys above.
pub const ANALYZE_EVIDENCE_SCHEMA_VERSION: &str = "3.1.0";

/// `schemaVersion` of the `analyze` document without `--with-evidence`.
///
/// 3.0.0 (ENG-1151; it never was 2.0.0, which meant the document with evidence): no key is
/// gone, but what a finding means changed since 1.0.0: a d1 finding stands on the loop, not on
/// the operation (ENG-1024); a detector reports at most `medium` unless its findings proved
/// useful (ENG-1023); far fewer detectors run by default (ENG-994). `the_analyze_versions_state_what_a_finding_means` pins the three.
pub const ANALYZE_SCHEMA_VERSION: &str = "3.0.0";

/// The inputs the JSON formatter needs from the resolved pipeline.
pub struct JsonFormatInputs<'a> {
    /// Post-filter, post-scope, post-limit findings (pre-sorted).
    pub findings: &'a [FindingSummary],
    /// Detector diagnostics from `RunOutput`.
    pub diagnostics: &'a [Diagnostic],
    /// Per-detector stats from `RunOutput`.
    pub detector_stats: &'a [DetectorStats],
    /// Coverage from `resolved.project_coverage_inputs`.
    pub coverage: &'a AnalysisCoverage,
    /// The program build's encrypted dependency packages
    /// (`FreshCoverage::encrypted_packages`), emitted as
    /// `payload.summary.encryptedPackages` (G3). Empty when the coverage could
    /// not be verified.
    pub encrypted_packages: &'a [String],
    /// `--deterministic` flag (pins `generatedAt`).
    pub deterministic: bool,
    /// Effective driver version (from `driver_version()`).
    pub driver_version: String,
    /// Opt-in `--with-evidence` augmentation. `None` ⇒ default path: NO `evidencePath`,
    /// NO `enclosingMember`/`originatingObject`, `schemaVersion`
    /// [`ANALYZE_SCHEMA_VERSION`]. `Some(slice)` ⇒ per-finding evidence aligned BY INDEX with `findings`,
    /// emitted on each finding (+ its `primaryLocation`), `payload.lineBase: 1`, and
    /// `schemaVersion` [`ANALYZE_EVIDENCE_SCHEMA_VERSION`].
    pub evidence: Option<&'a [FindingEvidence]>,
    /// `--focus`'s statement, emitted as `payload.summary.hidden` (ENG-168). `None`
    /// (no `--focus`) emits no key, byte-identical to before.
    pub hidden: Option<serde_json::Value>,
    /// `--update-baseline`'s counts (`BaselineUpdate::to_json`), emitted as
    /// `payload.summary.baselineUpdate` (TLS-106). `None` without the flag, so
    /// every other output is byte-identical.
    pub baseline_update: Option<serde_json::Value>,
    /// ENG-1024: finding id → what a d1 finding, one loop, stands for ([`loop_to_value`]). A finding
    /// of another detector has no such keys.
    pub loops: std::collections::HashMap<&'a str, serde_json::Map<String, serde_json::Value>>,
    /// ENG-963: finding id → `changedSinceAccepted`, for a finding of the baseline that is more than
    /// what was accepted.
    pub changed: std::collections::HashMap<&'a str, serde_json::Value>,
}

/// The keys of one d1 finding: `operations`, all the loop's, the worst first, each with the step
/// `inLoop` that leads to it and, with `path_ids` (`--with-evidence`), its `evidencePath`; and
/// `otherLoops`, the loops without a finding that reach some of them.
pub(crate) fn loop_to_value(
    l: &crate::engine::l5::finding::D1LoopFinding,
    idx: &crate::engine::gate::projection::ProjectionIndex,
    path_ids: Option<&std::collections::HashMap<String, String>>,
) -> serde_json::Map<String, serde_json::Value> {
    let place = |a: &crate::engine::l5::finding::SourceAnchor| {
        location_to_value(&crate::engine::gate::projection::to_location(a, idx))
    };
    let operations = l.operations.iter().map(|o| {
        let step = o.in_loop();
        let mut v = serde_json::json!({
            "id": o.finding.id,
            "inLoop": { "location": place(&step.source_anchor), "note": step.note },
            "location": place(&o.finding.primary_location),
            "operation": o.note(),
            "severity": o.shown_severity(),
            "tableId": o.finding.affected_tables.first().map(|t| &**t),
            "verdict": o.verdict(),
        });
        if let Some(ids) = path_ids {
            let steps = crate::engine::l5::d1_witness::flatten_witness(o.witness());
            v["evidencePath"] = evidence_path_to_value(
                &crate::engine::l5::finding::project_evidence_path(&steps, ids),
            );
        }
        v
    });
    let mut out = serde_json::Map::new();
    out.insert("operations".to_string(), operations.collect());
    let others = l.other_loops.iter().map(place);
    out.insert("otherLoops".to_string(), others.collect());
    out
}

/// Build the `DocumentEnvelope<"analyze-report", _>` as a `serde_json::Value`,
/// then serialize it with `serialize_document_value`.
///
/// Returns the serialized string WITHOUT the trailing newline (the caller appends
/// one, matching al-sem's `process.stdout.write`).
pub fn build_analyze_json(inputs: &JsonFormatInputs<'_>) -> String {
    // --- payload.summary.bySeverity + byDetector ---
    let mut by_severity: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    let mut by_detector: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    for f in inputs.findings {
        let sev_count = by_severity
            .entry(f.severity.clone())
            .or_insert(serde_json::Value::Number(0u64.into()));
        if let Some(n) = sev_count.as_u64() {
            *sev_count = (n + 1).into();
        }
        let det_count = by_detector
            .entry(f.detector.clone())
            .or_insert(serde_json::Value::Number(0u64.into()));
        if let Some(n) = det_count.as_u64() {
            *det_count = (n + 1).into();
        }
    }

    // --- payload.summary.detectorStats ---
    let stats_arr: Vec<serde_json::Value> = inputs
        .detector_stats
        .iter()
        .map(|s| s.to_json_value())
        .collect();

    // --- payload.summary.opaqueApps ---
    let opaque_arr: Vec<serde_json::Value> = inputs
        .coverage
        .opaque_apps
        .iter()
        .map(|s| s.clone().into())
        .collect();

    // --- payload.summary ---
    let mut summary = serde_json::Map::new();
    summary.insert(
        "byDetector".to_string(),
        serde_json::Value::Object(by_detector),
    );
    summary.insert(
        "bySeverity".to_string(),
        serde_json::Value::Object(by_severity),
    );
    summary.insert(
        "detectorStats".to_string(),
        serde_json::Value::Array(stats_arr),
    );
    summary.insert(
        "encryptedPackages".to_string(),
        inputs.encrypted_packages.into(),
    );
    summary.insert(
        "opaqueApps".to_string(),
        serde_json::Value::Array(opaque_arr),
    );
    summary.insert(
        "routinesAnalyzed".to_string(),
        inputs.coverage.routines_total.into(),
    );
    summary.insert(
        "sourceUnitsParsed".to_string(),
        inputs.coverage.source_units_parsed.into(),
    );
    summary.insert("totalFindings".to_string(), inputs.findings.len().into());
    if let Some(hidden) = &inputs.hidden {
        summary.insert("hidden".to_string(), hidden.clone());
    }
    if let Some(update) = &inputs.baseline_update {
        summary.insert("baselineUpdate".to_string(), update.clone());
    }

    // --- payload.findings ---
    // Under --with-evidence (`inputs.evidence` Some), each finding is paired BY INDEX with
    // its FindingEvidence; on the default path (None) evidence is None for every finding so
    // no new keys are emitted (byte-identical to today).
    let findings_arr: Vec<serde_json::Value> = inputs
        .findings
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let mut v = finding_summary_to_value(f, inputs.evidence.and_then(|e| e.get(i)));
            for (key, value) in inputs.loops.get(f.id.as_str()).into_iter().flatten() {
                v[key] = value.clone();
            }
            if let Some(changed) = inputs.changed.get(f.id.as_str()) {
                v["changedSinceAccepted"] = changed.clone();
            }
            v
        })
        .collect();

    // --- payload ---
    let mut payload = serde_json::Map::new();
    payload.insert(
        "findings".to_string(),
        serde_json::Value::Array(findings_arr),
    );
    payload.insert("summary".to_string(), serde_json::Value::Object(summary));
    // #368: the evidence document states its line base (every line in it is 1-based:
    // `primaryLocation`/`terminalLocation` always were, `evidencePath` is since 2.0.0).
    // The default document has no `lineBase`.
    if inputs.evidence.is_some() {
        payload.insert(
            "lineBase".to_string(),
            crate::engine::line_base::LINE_BASE.into(),
        );
    }

    // --- envelope ---
    // Pinned `"1970-01-01T00:00:00Z"` (deterministic) or a live 24-byte
    // `toISOString()`-shaped timestamp. Shared with the cli-b snapshot envelope.
    let generated_at = pinned_or_now_iso8601(inputs.deterministic);

    let mut envelope = serde_json::Map::new();
    envelope.insert(
        "alsemVersion".to_string(),
        inputs.driver_version.clone().into(),
    );
    envelope.insert("deterministic".to_string(), inputs.deterministic.into());
    envelope.insert(
        "diagnostics".to_string(),
        project_diagnostics(inputs.diagnostics),
    );
    // ENG-154: the scheme of every `fingerprint`/`looseFingerprint` below; compare two
    // reports' fingerprints only when this is equal.
    envelope.insert(
        "fingerprintScheme".to_string(),
        crate::engine::l5::fingerprint::FINGERPRINT_SCHEME.into(),
    );
    envelope.insert("generatedAt".to_string(), generated_at.into());
    envelope.insert("kind".to_string(), "analyze-report".into());
    envelope.insert("payload".to_string(), serde_json::Value::Object(payload));
    // RE-8: the document with evidence has a version of its own.
    let schema_version = if inputs.evidence.is_some() {
        ANALYZE_EVIDENCE_SCHEMA_VERSION
    } else {
        ANALYZE_SCHEMA_VERSION
    };
    envelope.insert("schemaVersion".to_string(), schema_version.into());

    // Serialize (sort all keys, drop nulls, 2-space indent, trailing newline).
    // Strip the trailing newline — the caller appends it.
    let serialized = serialize_document_value(serde_json::Value::Object(envelope));
    // serialize_document_value always appends '\n' — strip it for the caller.
    serialized
        .strip_suffix('\n')
        .unwrap_or(&serialized)
        .to_string()
}

/// Approximate Gregorian calendar (no leap second, but correct for Gregorian
/// leap years). Only used on the non-deterministic code path (tests pin to
/// UNIX epoch via `--deterministic`).
fn days_to_ymd(mut days: u64) -> (u64, u64, u64) {
    // Gregorian 400-year cycle = 146097 days.
    let mut year = 1970u64;
    loop {
        let leap = is_leap(year);
        let days_in_year = if leap { 366 } else { 365 };
        if days < days_in_year {
            break;
        }
        days -= days_in_year;
        year += 1;
    }
    let months = [31u64, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut month = 1u64;
    for &dm in &months {
        let dm2 = if month == 2 && is_leap(year) { 29 } else { dm };
        if days < dm2 {
            break;
        }
        days -= dm2;
        month += 1;
    }
    (year, month, days + 1)
}

fn is_leap(y: u64) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}

/// The envelope `generatedAt` value for a given determinism mode. `deterministic`
/// → the LITERAL pinned `"1970-01-01T00:00:00Z"` (20 bytes, NO milliseconds — the
/// form the golden corpus pins, NOT `toISOString()` of epoch 0). Non-deterministic
/// → a live 24-byte `YYYY-MM-DDTHH:mm:ss.sssZ` timestamp matching JS
/// `new Date().toISOString()`. Shared by the analyze JSON envelope and the cli-b
/// capability-snapshot envelope so both honor `--deterministic` identically.
pub fn pinned_or_now_iso8601(deterministic: bool) -> String {
    if deterministic {
        "1970-01-01T00:00:00Z".to_string()
    } else {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let secs = now.as_secs();
        let ms = now.subsec_millis();
        let s = secs % 60;
        let m = (secs / 60) % 60;
        let h = (secs / 3600) % 24;
        let days = secs / 86400;
        let (y, mo, d) = days_to_ymd(days);
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
    }
}

/// A Unix time in milliseconds as `YYYY-MM-DDTHH:mm:ssZ` (UTC, seconds).
#[must_use]
pub fn iso8601_of_unix_ms(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    let (s, m, h) = (secs % 60, (secs / 60) % 60, (secs / 3600) % 24);
    let (y, mo, d) = days_to_ymd(secs / 86400);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// ENG-1151: what a reader of these versions takes for granted. If one of these moves on
    /// purpose, decide whether an old reader would now misread the document; if so, raise both
    /// majors.
    #[test]
    fn the_analyze_versions_state_what_a_finding_means() {
        use crate::engine::gate::filter::Scope;
        use crate::engine::gate::run::{AnalyzeArgs, OutputFormat, run_analyze_with_exit};
        use crate::engine::l5::detectors;

        // Which detectors run when nobody names one.
        let default: Vec<String> = detectors::default_detectors()
            .iter()
            .map(|d| d.name.split('-').next().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            default,
            ["d1", "d2", "d5", "d29", "d32", "d34", "d36", "d42", "d60"]
        );
        // Which of all detectors can report above `medium`.
        let above: Vec<String> = detectors::registered_detectors()
            .iter()
            .filter(|d| detectors::shown_severity(&d.name, "high") != "medium")
            .map(|d| d.name.to_string())
            .collect();
        assert_eq!(above, ["d2-event-fanout-in-loop"]);

        // Where a d1 finding stands: on the loop in `CallerA`, not on the `Modify` it reaches.
        for (with_evidence, version) in [(false, "3.0.0"), (true, "3.1.0")] {
            let args = AnalyzeArgs {
                workspace: concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/r0-corpus/ws-d1-multi-caller"
                )
                .to_string(),
                min_severity: None,
                detector: None,
                preset: None,
                scope: Scope::Primary,
                limit: None,
                format: OutputFormat::Json,
                sarif_version_override: None,
                fail_on: None,
                require_dependencies: false,
                baseline: None,
                update_baseline: false,
                disable_inline_suppression: false,
                group_by: None,
                deterministic: true,
                with_evidence,
                single_app: false,
                focus: None,
            };
            let (out, ..) =
                run_analyze_with_exit(&args.read_inputs(), &args.read_request(), &args, "0.0.0")
                    .unwrap_or_else(|e| panic!("analyze: {e}"));
            let doc: serde_json::Value = serde_json::from_str(&out).expect("json");
            let d1 = &doc["payload"]["findings"][0];
            assert_eq!(d1["detector"], "d1-db-op-in-loop");
            assert_eq!(d1["severity"], "medium");
            assert_eq!(d1["primaryLocation"]["routineName"], "CallerA");
            assert_eq!(d1["primaryLocation"]["line"], 26);
            assert_eq!(
                d1["operations"][0]["location"]["routineName"],
                "ModifyHelper"
            );
            assert_eq!(doc["schemaVersion"], version);
        }
    }

    /// #254 R8: the digest's coverage block keeps `null` and is key-sorted
    /// whatever order its map was built in.
    #[test]
    fn sort_keys_keep_nulls_sorts_and_keeps_null() {
        let mut inner = serde_json::Map::new();
        inner.insert("z".into(), serde_json::Value::Null);
        inner.insert("a".into(), 1.into());
        let mut outer = serde_json::Map::new();
        outer.insert("y".into(), serde_json::Value::Object(inner));
        outer.insert("b".into(), serde_json::Value::Null);
        let text =
            serialize_normalized_value(&sort_keys_keep_nulls(serde_json::Value::Object(outer)));
        assert_eq!(
            text,
            "{\n  \"b\": null,\n  \"y\": {\n    \"a\": 1,\n    \"z\": null\n  }\n}\n"
        );
    }

    /// #254 R8: pins that serde_json's `Map` iterates in key order (no
    /// `preserve_order` in this build). Every serializer here re-sorts anyway;
    /// this fails loudly if a dependency turns `preserve_order` on, so the
    /// assumption is never silent.
    #[test]
    fn serde_json_map_iterates_in_key_order() {
        let mut m = serde_json::Map::new();
        m.insert("b".into(), 1.into());
        m.insert("a".into(), 2.into());
        let keys: Vec<&str> = m.keys().map(String::as_str).collect();
        assert_eq!(keys, vec!["a", "b"]);
    }

    #[test]
    fn sorted_keys_basic() {
        let v = serde_json::json!({ "z": 1, "a": 2, "m": 3 });
        let out = serialize_document_value(v);
        // Keys must be in alphabetical order.
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        let keys: Vec<&str> = parsed
            .as_object()
            .unwrap()
            .keys()
            .map(|s| s.as_str())
            .collect();
        assert_eq!(keys, vec!["a", "m", "z"]);
    }

    #[test]
    fn null_dropped() {
        let v = serde_json::json!({ "a": 1, "b": null, "c": "x" });
        let out = serialize_document_value(v);
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        let obj = parsed.as_object().unwrap();
        assert!(obj.contains_key("a"), "a must be present");
        assert!(!obj.contains_key("b"), "b (null) must be dropped");
        assert!(obj.contains_key("c"), "c must be present");
    }

    #[test]
    fn empty_object_serializes_as_braces() {
        let v = serde_json::json!({});
        let out = serialize_document_value(v);
        assert_eq!(out.trim(), "{}");
    }

    #[test]
    fn arrays_keep_order() {
        let v = serde_json::json!([3, 1, 2]);
        let out = serialize_document_value(v);
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        let arr: Vec<u64> = parsed
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect();
        assert_eq!(arr, vec![3, 1, 2]);
    }

    #[test]
    fn trailing_newline() {
        let v = serde_json::json!({});
        let out = serialize_document_value(v);
        assert!(out.ends_with('\n'), "must end with \\n");
    }

    #[test]
    fn nested_object_keys_sorted() {
        let v = serde_json::json!({ "z": { "y": 1, "a": 2 }, "a": { "z": 3, "b": 4 } });
        let out = serialize_document_value(v);
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        let outer_keys: Vec<&str> = parsed
            .as_object()
            .unwrap()
            .keys()
            .map(|s| s.as_str())
            .collect();
        assert_eq!(outer_keys, vec!["a", "z"]);
        let inner_a: Vec<&str> = parsed["a"]
            .as_object()
            .unwrap()
            .keys()
            .map(|s| s.as_str())
            .collect();
        assert_eq!(inner_a, vec!["b", "z"]);
    }

    #[test]
    fn two_space_indent() {
        let v = serde_json::json!({ "a": 1 });
        let out = serialize_document_value(v);
        // serde_json pretty with 2-space indent produces `{\n  "a": 1\n}\n`.
        assert!(out.contains("  \"a\""), "must use 2-space indent");
    }
}
