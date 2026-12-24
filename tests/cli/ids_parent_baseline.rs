//! Parent-baseline equality for the routine-id migration (context-server design
//! r3 §6.7, T-ids).
//!
//! The internal routine id is `"{prefix}/{64 lowercase hex}"`. The migration
//! changes only the prefix: it used to be the workspace's `modelInstanceId`
//! (a hash over the sorted `.al` file list), and becomes a per-app scope (16 hex
//! of sha256 over the app guid). Nothing a user keeps may move with it:
//!
//! - **finding fingerprints** — what a `--baseline` file stores and what SARIF's
//!   `fingerprints` (`al-sem/v2` since ENG-154) carries. `l5::fingerprint` hashes the `rootCauseKey`
//!   with every internal id swapped for its stable image, by scanning for
//!   `{prefix}/{64 hex}`;
//! - **stable ids** — `{stableObjectId}#{64 hex}` and the stable sub-ids
//!   (`…#{hex}/csN`, `…/opN`) that `stable_sub_id` builds by splitting an
//!   internal sub-id at its SECOND `/`. They reach analyze's `--with-evidence`
//!   JSON, digest and prove output.
//!
//! `tests/ids-parent-baseline/record.json` was MINTED AT THE PARENT COMMIT of the
//! migration (before the encoding changed), and every run compares today's
//! engine against it:
//!
//! 1. `parent_baseline_fingerprints_and_stable_ids_are_unchanged`: per fixture
//!    app, the sorted SARIF `ruleId|fingerprint` list (every registered detector,
//!    `--scope all`) and every stable routine id and stable sub-id occurring in
//!    analyze `--format json --with-evidence` and the all-files digest are equal
//!    to the record.
//! 2. `parent_minted_baselines_still_suppress_every_finding`: the `--baseline`
//!    file the parent minted (`--update-baseline`) for each fixture with findings
//!    still suppresses every finding today (zero SARIF results), and the
//!    unbaselined run still finds the same number.
//!
//! The record is NOT a golden: `REGEN_TEMP_GOLDENS` / `check-goldens --regen`
//! never rewrite it, on purpose — a regen that moved a fingerprint would
//! otherwise re-bless the very regression this test exists to catch. It is
//! re-minted only by hand, with `REMINT_IDS_PARENT_BASELINE=<commit>`, and only at
//! a commit whose fingerprints are known good.
//!
//! Re-minted 2026-11-12 (ENG-22) for one licensed move: d50 changed meaning
//! (owner decision q-20261112T025612-62a3ca62) and its findings were given
//! new ids on purpose, so a baseline of the old claim must NOT suppress the
//! new one. Only `ws-d50-medium`, `ws-d50-pos` and `ws-d50-temp-gate` moved
//! (their d50 fingerprints, baselines, and the run call sites d50's evidence
//! now names), and `ws-txn-d49-neg-run-boundary`, which gained its first d50
//! finding (`Rec.Modify(); if CU.Run(Rec) then;`, the variable form d50 now
//! seeds: BC refuses that run); every other fixture's record is
//! byte-identical.
//!
//! Re-minted 2026-11-13 (TLS-41) to add one fixture, `r0-corpus/ws-grammar-v4-shapes`
//! (no findings; its five stable routine ids). The mint at `dc0608a6` left every
//! other fixture's record byte-identical; `mintedAt` keeps the history.
//!
//! Re-minted 2026-11-13 (TLS-43) to add `r0-corpus/ws-nordic-identifiers`: its two
//! control findings (d19 on `LeavesUbrugt`, d11 on `ModifyUnloaded`) and stable ids.
//! The mint on `14fad659` with TLS-43's fold fix left every other fixture's record
//! byte-identical. Re-minted again after TLS-43's review r1 grew the fixture (d39
//! cases, the `Ålcust` global), after review r2 (the `İndkøb` d33 cases) and after
//! review r3 (the inline `SetRange` control): only that fixture's entry moved each
//! time (checked by comparing the record with that entry left out).
//!
//! Re-minted 2026-11-18 (ENG-20, licensed by the orchestrator under owner decision
//! q-20261118T113518-4b94aa60, option C) at `a73b4bf6+ENG-20`: a request page's own trigger
//! gets its own id part. Exactly one stable id moved, `ws-report-dataitem`'s request-page
//! `OnOpenPage` (Report 51700, `#d5b90afe…` -> `#b0e0b330…`); no fingerprint moved, every
//! other fixture's record is byte-identical (compared with that entry left out).
//!
//! Updated 2026-11-23 (ENG-101, owner decision 2026-11-18: distinct findings must not
//! share a fingerprint) for one licensed move: d54's `rootCauseKey` gained the event
//! publisher and d55's the published event and its repeat number in the loop, so every
//! d54/d55 fingerprint moved, on purpose (a baseline of the old, shared key must not
//! keep suppressing every publish under it). The fixture content ENG-101 added to
//! `ws-d22`, `ws-d54` and `ws-d55` added findings and stable ids there. A full mint at
//! `c6f61f04+ENG-101` moved exactly those three fixtures plus the four whose d55
//! fingerprints moved (`fixtures/ws-d2`, `r0-corpus/ws-d2`, `ws-d2-uncertain`,
//! `ws-e2e`); every other fixture's findings and stable ids were identical. A full
//! mint would also rewrite every fixture's baseline into today's schema 2, and this
//! test would stop proving that a schema-1 baseline still suppresses. So those seven
//! entries were edited by hand to the mint's findings and stable ids, each baseline
//! kept in schema 1 with its fingerprint list updated, and `mintedAt` left as it was.
//! ENG-101's later fixture growth (the d54 cap's `TrySix`, then sol r1's `#if`-arm
//! routines in `ws-d22`, `ws-d54` and `ws-d55`) was added to those three entries the same
//! way, each time checked equal to a full mint's findings and stable ids for every fixture.
//!
//! Re-minted 2026-11-29 (TLS-169, licensed by the orchestrator) as a format-only
//! change at `32cb77856+TLS-169`: 132 baselines moved to today's schema 2, and a
//! named sample of 17 ([`SCHEMA1_SAMPLE`]) stays schema 1, so the suppression test
//! still proves an old file suppresses. Every finding and stableId of all 231
//! fixtures, and every baseline's fingerprints, were byte-identical (a script's
//! comparison, kept in `/work/.al-sem/tools-notes/tls169/`). A full mint now
//! changes only what moved. `parent_baseline_record_is_in_the_minters_format`
//! fails first, with what to do, when `--update-baseline`'s format moves again.
//!
//! Re-minted 2026-11-30 (ENG-28, the fingerprint release part 1; owner decision
//! q-20261113T035844-2c83f9d5) at `79b20dc41+ENG-28`: a finding's fingerprint maps each site
//! id in its `rootCauseKey` to a stable site key (kind, receiver or callee, nth of its class),
//! and d22/d57 tag their variable segment `var:`. Every fingerprint whose key names a site, or
//! is d22's or d57's, moved once, on purpose; every stable id is byte-identical, and the
//! stored baselines changed only in their fingerprint lists (schema 1 and 2 kept as minted).
//!
//! Re-minted 2026-12-01 (ENG-154, the fingerprint release part 2; same owner decision) at
//! `085a3e9fa+ENG-154`: the strict fingerprint hashes no tables, d22's key gains its table
//! and d56's its write site, and the baseline file moves to schema 3 (`fingerprintScheme:
//! "al-sem/v2"`). So every fingerprint moved once, on purpose, and every non-sample baseline
//! is today's schema 3: the format and the content move together here, by design (the
//! scheme IS the new content), so the format-only mint `record_is_in_the_minters_format`
//! asks for cannot be split out. Every stable id is byte-identical except `ws-d56`'s new
//! routine, and the [`SCHEMA1_SAMPLE`] baselines stay schema 1, now to prove an old file is
//! refused with the re-mint steps. The six cross-app fixtures left the sample (Fable code r1
//! P2-2), so their schema-3 baselines keep proving that a cross-app baseline suppresses:
//! 11 sample fixtures, 138 schema-3 baselines.
//!
//! Re-minted 2026-12-08 (ENG-185, d11/d21 design step 3, licensed by the orchestrator) at
//! `59c4fd522+ENG-185`: d11 no longer reports `Validate`, so exactly two d11 findings left the record
//! (`ws-implicit-trigger`'s `Line.Validate(Quantity)`, `c259a25a…`; `ws-triggers`' `Item.Validate(Description)`,
//! `24904742…`) with their entries in those two baselines. Every stable id and every other fixture's record is
//! byte-identical (compared with the pre-mint copy in `/work/.al-sem/engine-notes/eng185/`).
//!
//! Re-minted 2026-12-08 (ENG-494) at `45f8ab048+ENG-494` to add one fixture, `r0-corpus/ws-event-dual-role`
//! (events that are also subscribers: 22 findings and 35 stable ids). Every other fixture's record is
//! byte-identical (compared with the pre-mint copy in `/work/.al-sem/engine-notes/eng494/`, `mintedAt` aside).
//! Re-minted again 2026-12-09 for sol r4 #2: d54 stops at an event, as master does, so the fixture's
//! `CondTry -> CondPub -> OnCondInner` finding (`6aa6890212d1e0c6`) is gone (21 findings); every other
//! fixture's record is identical (compared with that entry left out).
//!
//! Re-minted 2026-12-19 (ENG-720, licensed by the orchestrator): d10 fires only where a loop's own
//! write moves its record in the loop's order (measured on BC 28.4 Linux,
//! `/work/.al-sem/engine-notes/eng720/probe/RESULTS.md`), so 15 d10 findings on loops that change a
//! plain, non-key field left the record: `ws-d56` 1 (`DirectModify`), `ws-d60` 13 (with one stable
//! id, that finding's op), `ws-rollup-multi-detector` 1, with their entries in those baselines. No
//! finding was added; every other fixture's record is byte-identical (compared with the pre-mint
//! copy in `/work/.al-sem/engine-notes/eng720/remint/`).
//!
//! Re-minted 2026-12-19 (ENG-719, licensed by the orchestrator) at `4516139d5+ENG-719`: the new
//! detector d68 (existence check never read) finds two true positives in the corpus,
//! `ws-d3-method-stmt` `FindSetInIfCondition` (`if Customer.FindSet() then begin end;`) and
//! `ws-statement-tree` `IfCondCall` (`if Customer.FindSet() then exit;`). Each gains that one
//! finding, its op's stable id and its baseline entry; nothing was removed, and every other
//! fixture's record is byte-identical (compared with the pre-mint copy
//! `/work/.al-sem/engine-notes/eng719/record.pre.json`).
//!
//! Updated 2026-12-20 (ENG-753, licensed by the orchestrator): d14 no longer calls an `internal`
//! procedure dead when the app's `internalsVisibleTo` names a friend that may call it.
//! `ws-d14-public-dead` names one, so its `DeadInternal` finding left that entry's findings and
//! baseline by hand; its stable ids, `mintedAt` and every other fixture are unchanged.
//!
//! Re-minted 2026-12-20 (ENG-758, licensed by the orchestrator): d5 fires only where one
//! ModifyAll could do the loop's work, so two d5 findings left `ws-d60`, with their baseline
//! entries and the stable id of each one's op: `UpgradeWithConditional` (`76bb0ed174fcaaf8`,
//! `#0f1cf10b…/op0`; an `if`/`else`) and `UpgradeWithCase` (`16f4c7ed94acfe6c`, `#5e22e2fd…/op0`;
//! a `case`). The value each writes depends on the row's `"No."`. The id, routine and op of each
//! are from the parent's own binary (`f8ec703fe`, no product change up to `72c560f75`). Every
//! other fixture's record is byte-identical (compared with the pre-mint copy; both in
//! `/work/.al-sem/engine-notes/eng758/goldens/`).
//!
//! Re-minted 2026-12-21 (ENG-727, licensed by the orchestrator) at `02cc7960e+ENG-727`: d10 now
//! sees a loop's row moved through another variable, and `ws-d56`'s `CloneAndRemapCurrentKey`
//! gained one true d10 finding (`a45cccb920cf7125`) with its baseline entry: the loop walks
//! `Name`, and `CustCopy := Cust; CustCopy.Name := Cust.Name + '-COPY'; CustCopy.Modify()` moves
//! the row ahead of it, so the loop meets it again. Every other fixture's record is
//! byte-identical (compared with `ws-d56` and `mintedAt` left out).
//!
//! Re-minted 2026-12-21 (ENG-830, licensed by the orchestrator) at `a8b876cd7+ENG-830`: a span
//! not proven to fire its Commit once is read over each routine's whole body, and
//! `r0-corpus/ws-callsite-resolutions` gained one d9 finding (`606e41bcb620cae8`), its stable id
//! and its baseline entry. A real re-entry: `OnRun` calls `DirectTarget` (which commits) twice,
//! and `Codeunit.Run(CodeunitId)` with `CodeunitId := 50100` runs `OnRun` again, so the whole body
//! takes in that unresolved run and the span's effect scope is unknown. Every other fixture's
//! record is byte-identical (the diff is that entry and `mintedAt` only).
//!
//! Re-minted 2026-12-22 (ENG-833, licensed by the orchestrator) at `81e183802+ENG-833`: d10's
//! findings with an unknown key have their own opt-in detector id, `d10-key-unknown`, and that id is
//! hashed. So 15 findings changed detector id and fingerprint, one for one, with their baseline
//! entries (the finding `id` stays):
//! `r0-corpus/ws-d10-self-mod` 1 and `r0-corpus/ws-d5-modifyall` 14 (their tables have no `keys`
//! section). No finding was added or lost, every stable id is the same, and every other fixture's
//! record is byte-identical.
//!
//! Re-minted 2026-12-22 (ENG-746, licensed by the orchestrator) at `75633f7d8+ENG-746`: a d43
//! finding is one call site and one subscriber, so the table left its `rootCauseKey`. The eight d43
//! fingerprints changed one for one, with their baseline entries: `r0-corpus/ws-d61` and the six
//! `r0-corpus/ws-event-ishandled*` fixtures (`-multi-dispatch` has two). No finding was added or
//! lost, every stable id is the same, and every other fixture's record is byte-identical.
//!
//! Re-minted 2026-12-22 (ENG-756 part A, licensed by the orchestrator) at `92d111d60+ENG-756`:
//! d35's "yes" evidence now carries its route to the Commit, so `r0-corpus/ws-d35` gained the
//! two stable sub-ids that route names (the call site `…/cs0` and the Commit `…/op0`). No
//! fingerprint moved, no id was lost, and every other fixture's record is byte-identical.
//!
//! Re-minted 2026-12-22 (ENG-757, licensed by the orchestrator) at `f25c3fadc+ENG-757`: d44
//! reports one finding per own subscriber instead of one per event and table, so in each of four
//! fixtures one d44 fingerprint goes and two come: `r0-corpus/ws-d29` (`8a65746e58cd0cb4` to
//! `8c9746d26e515bb7`, `e8d9e306f2c0e032`), `r0-corpus/ws-event-chains` (`3451aaa1d93c5902` to
//! `3cc3776978488d56`, `cbfa5ad61fb956a8`), `r0-corpus/ws-event-multi-sub-overlap`
//! (`efb684043c55a3a1` to `1c91066070f41a9c`, `668777175a05080b`) and
//! `r0-corpus/ws-event-read-after-write` (`31594a6551eb90ee` to `7c65eea9ada8f8a1`,
//! `f7433c50ff2d4592`). The evidence now shows the write or read itself, which adds its operation
//! id; no stable id is lost. Every other fixture's record is byte-identical.
//!
//! Edited by hand (ENG-993): d53 was removed, so `r0-corpus/ws-d53` and
//! `r0-corpus/ws-xhop-tryfunction-committer` each lost their one finding, their baseline and the
//! call site only that finding named (`…/cs0`).
//!
//! Edited by hand (ENG-994): d34's findings through a callee have their own id,
//! `d34-commit-in-callee`, and that id is hashed. One fingerprint changed in each of two fixtures,
//! with its baseline entry: `r0-corpus/ws-d34` (`359e46389835e5ab` to `bf32e4b2eafaa961`) and
//! `r0-corpus/ws-xhop-loop` (`074fd34351d6c837` to `f1a3e153baaf51e4`). No stable id moved.
//!
//! Re-minted 2026-12-23 (ENG-1024, licensed by the orchestrator) at `12de9acde+ENG-1024`: d1 has one
//! finding per loop, keyed by the loop, so d1's fingerprints moved in 17 fixtures. In 16 of them
//! nothing else did. `r0-corpus/ws-rollup-multi-detector` was edited too (its loop now walks the key
//! it changes): it gained d10's `2e4e154f981e71ea`, and the operation it names went from `…/op0` to
//! `…/op2`. The stored baselines have ENG-963's new fields: `severity`, and for d1 `operations`, each
//! with its severity.
//!
//! Edited by hand 2026-12-24 (ENG-1078, licensed by the orchestrator): the start value of a `for`
//! runs once, so d1 no longer reports the `Count` in `for I := Customer.Count() to 10 do`
//! (`r0-corpus/ws-statement-tree`, `ForStartCall`). Its finding `583934fca9d7f96f` left the record,
//! with its baseline entry and the two stable ids only it named (that routine's `/loop0` and `/op0`).
//! Every other fixture's record is unchanged.
//!
//! A recorded string is a stable id and nothing else (`stable_id_re`), so the
//! record cannot move for the reason the migration legitimately moves other
//! output: internal ids and the hashes derived from them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use al_sem::engine::gate::filter::Scope;
use al_sem::engine::gate::run::{AnalyzeArgs, AnalyzeJob, OutputFormat, run_analyze_with_exit};
use al_sem::engine::l5::digest_cli::run_digest_pipeline;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

const VERSION: &str = "ids-parent-baseline-v1";
// ⟨TLS-199⟩ A rewrite switch, so named `REMINT_*`: every gate clears it (it was
// `IDS_PARENT_BASELINE_MINT`, which a gate passed through: the record re-minted, green).
const MINT_ENV: &str = "REMINT_IDS_PARENT_BASELINE";

/// ⟨TLS-169, ENG-154⟩ The fixtures whose recorded baseline stays in schema 1 (the file
/// an alsem before TLS-106 wrote: fingerprints only). Until ENG-154 they proved that a
/// user's old baseline still suppresses; since the fingerprint release (`al-sem/v2`) an
/// old file must be REFUSED with the re-mint steps, never silently match nothing, and
/// the suppression test proves that on them. Every other recorded baseline is what
/// `--update-baseline` writes today, and must suppress every finding. Every 14th
/// fixture with findings; since ENG-154 (Fable code r1 P2-2) none of the six with
/// `.alpackages` (cross-app models), so their minted baselines keep proving that a
/// cross-app baseline suppresses. A mint writes these from the same run's
/// fingerprints, in exactly the bytes a schema-1 alsem wrote ([`schema1_baseline`]).
const SCHEMA1_SAMPLE: &[&str] = &[
    "fixtures/analyze-json",
    "r0-corpus/ws-d1",
    "r0-corpus/ws-d2",
    "r0-corpus/ws-d37",
    "r0-corpus/ws-d52",
    "r0-corpus/ws-d7-event-cycle",
    "r0-corpus/ws-event-partial-coverage",
    "r0-corpus/ws-op-order",
    "r0-corpus/ws-paramfx",
    "r0-corpus/ws-roots-config",
    "r0-corpus/ws-txn-d49-pos-modify-runmodal",
];

/// A schema-1 baseline of `fingerprints`, byte for byte as an alsem before
/// TLS-106 wrote it: `JSON.stringify(file, null, 2) + "\n"` with `generatedAt`
/// pinned to the epoch and the list sorted and deduplicated.
fn schema1_baseline(fingerprints: &[String]) -> String {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Schema1<'a> {
        schema_version: &'a str,
        generated_at: &'a str,
        fingerprints: Vec<&'a String>,
    }
    let mut fps: Vec<&String> = fingerprints.iter().collect();
    fps.sort();
    fps.dedup();
    let mut text = serde_json::to_string_pretty(&Schema1 {
        schema_version: "1",
        generated_at: al_sem::engine::gate::baseline::EPOCH_GENERATED_AT,
        fingerprints: fps,
    })
    .expect("serialize");
    text.push('\n');
    text
}

/// A baseline file's `schemaVersion` and `fingerprints`.
fn baseline_parts(text: &str) -> (String, Vec<String>) {
    let v: serde_json::Value = serde_json::from_str(text).expect("a baseline is JSON");
    let version = match &v["schemaVersion"] {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let fps = v["fingerprints"]
        .as_array()
        .expect("a baseline has `fingerprints`")
        .iter()
        .map(|f| f.as_str().expect("a fingerprint is a string").to_string())
        .collect();
    (version, fps)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureRecord {
    /// Sorted `ruleId|<fingerprints as key=value,…>` per SARIF result.
    findings: Vec<String>,
    /// Sorted, deduplicated stable ids and stable sub-ids occurring in analyze's
    /// `--with-evidence` JSON and the all-files digest JSON.
    stable_ids: Vec<String>,
    /// The `--update-baseline` bytes the minting commit wrote, when the fixture
    /// has findings (`None` otherwise).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    baseline: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    /// The commit the record was minted at (the migration's parent).
    minted_at: String,
    fixtures: BTreeMap<String, FixtureRecord>,
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn record_path() -> PathBuf {
    repo_root()
        .join("tests")
        .join("ids-parent-baseline")
        .join("record.json")
}

/// Every fixture app: each `tests/r0-corpus/*` and `tests/fixtures/*` directory
/// with a root `app.json` (the analyzer's precondition). Several carry
/// `.alpackages` dependencies, so cross-app models with more than one app —
/// hence more than one id prefix after the migration — are in the set.
fn fixture_apps() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for family in ["r0-corpus", "fixtures"] {
        let dir = repo_root().join("tests").join(family);
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .map(|e| e.expect("dir entry").path())
            .filter(|p| p.is_dir() && p.join("app.json").is_file())
            .collect();
        entries.sort();
        for p in entries {
            let name = format!(
                "{family}/{}",
                p.file_name().expect("dir name").to_string_lossy()
            );
            out.push((name, p));
        }
    }
    assert!(
        out.len() > 200,
        "fixture discovery found only {} apps — the corpus moved?",
        out.len()
    );
    out
}

fn all_detectors() -> String {
    al_sem::engine::l5::detectors::registered_detectors()
        .iter()
        .map(|d| d.name.clone())
        .collect::<Vec<_>>()
        .join(",")
}

fn analyze_args(ws: &Path, format: OutputFormat, baseline: Option<String>) -> AnalyzeArgs {
    AnalyzeArgs {
        workspace: ws.to_string_lossy().to_string(),
        min_severity: None,
        detector: Some(all_detectors()),
        preset: None,
        scope: Scope::All,
        limit: None,
        format,
        sarif_version_override: Some(VERSION.to_string()),
        fail_on: None,
        require_dependencies: false,
        baseline,
        update_baseline: false,
        disable_inline_suppression: false,
        group_by: None,
        deterministic: true,
        with_evidence: matches!(format, OutputFormat::Json),
        single_app: false,
        focus: None,
    }
}

fn analyze(args: &AnalyzeArgs) -> al_sem::engine::gate::run::AnalyzeOutput {
    run_analyze_with_exit(&args.read_inputs(), &args.read_request(), args, VERSION)
        .unwrap_or_else(|e| panic!("{}: analyze failed: {e}", args.workspace))
}

/// A stable routine id or stable sub-id: `{guid}:{Type}:{key}#{64 lowercase hex}`
/// (`ids::to_stable_routine_id_from_parts`), optionally followed by the site
/// suffixes `stable_sub_id` re-attaches (`/cs0`, `/op3`, `/loop2`, …). Only the
/// id itself is recorded, never the text around it: a finding id such as
/// `d47/{stable id}/WRITE_PENDING_AT_EXTERNAL_IO|{occurrence}|{occurrence}|` also
/// carries digest occurrence ids, which are sha256 over a canonical key holding
/// INTERNAL routine and operation ids (`l5::digest::occurrence_id_from_key`) —
/// per-run handles that moved with every file add before the migration and move
/// with it once.
fn stable_id_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"[0-9A-Za-z]{8}-[0-9A-Za-z]{4}-[0-9A-Za-z]{4}-[0-9A-Za-z]{4}-[0-9A-Za-z]{12}:[^#|]*?#[0-9a-f]{64}(?:/[a-z]+[0-9]+)*",
        )
        .expect("regex")
    })
}

fn collect_stable_strings(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::String(s) => {
            out.extend(stable_id_re().find_iter(s).map(|m| m.as_str().to_string()));
        }
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_stable_strings(x, out)),
        serde_json::Value::Object(m) => m.values().for_each(|x| collect_stable_strings(x, out)),
        _ => {}
    }
}

fn sarif_findings(sarif: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(sarif).expect("SARIF is JSON");
    let mut out: Vec<String> = v["runs"][0]["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|r| {
            let fps = r["fingerprints"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or("?")))
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .unwrap_or_default();
            // Every result carries a fingerprint; an empty one would make the
            // record blind to the very thing it pins.
            assert!(
                !fps.is_empty(),
                "a SARIF result without `fingerprints`: {r}"
            );
            format!("{}|{fps}", r["ruleId"].as_str().unwrap_or("?"))
        })
        .collect();
    out.sort();
    out
}

fn al_files(ws: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n == ".alpackages") {
                    continue;
                }
                walk(root, &p, out);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("al")) {
                let rel = p.strip_prefix(root).expect("under root");
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(ws, ws, &mut out);
    out.sort();
    out
}

/// `--update-baseline`'s bytes for `ws` (no file before it).
fn update_baseline_bytes(ws: &Path) -> String {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("baseline.json");
    let mut args = analyze_args(ws, OutputFormat::Sarif, Some(path.display().to_string()));
    args.update_baseline = true;
    let bytes = analyze(&args)
        .3
        .expect("--update-baseline returns bytes")
        .bytes;
    String::from_utf8(bytes).expect("baseline is UTF-8")
}

/// Today's record for one fixture. `with_baseline_bytes` also runs
/// `--update-baseline` (minting only); a [`SCHEMA1_SAMPLE`] fixture's baseline
/// is then written in schema 1 from that run's fingerprints.
fn record_fixture(ws: &Path, with_baseline_bytes: bool) -> FixtureRecord {
    // TLS-12: the SARIF and JSON reports as one in-process batch, so the
    // model is built once for both (`analyze` built it per format).
    let (sarif_args, json_args) = (
        analyze_args(ws, OutputFormat::Sarif, None),
        analyze_args(ws, OutputFormat::Json, None),
    );
    let inputs = sarif_args.read_inputs();
    let (sarif_request, json_request) = (sarif_args.read_request(), json_args.read_request());
    let failed = |e: String| -> AnalyzeJob { panic!("{}: analyze failed: {e}", ws.display()) };
    let sarif_job =
        AnalyzeJob::new(&inputs, &sarif_request, &sarif_args, VERSION).unwrap_or_else(failed);
    let json_job =
        AnalyzeJob::new(&inputs, &json_request, &json_args, VERSION).unwrap_or_else(failed);
    let out = crate::batch_in_process(&[&sarif_job, &json_job]);
    let text = |i: usize| String::from_utf8(out[i].1.clone()).expect("UTF-8 report");
    let sarif = text(0);
    let findings = sarif_findings(&sarif);

    let mut stable = Vec::new();
    let json = text(1);
    collect_stable_strings(
        &serde_json::from_str(&json).expect("analyze json"),
        &mut stable,
    );
    let files = al_files(ws);
    if !files.is_empty() {
        let inputs =
            al_sem::program::inputs::WorkspaceInputs::read(ws, &crate::fingerprint_needs());
        if let Ok(d) = run_digest_pipeline(
            &inputs,
            Some(files),
            None,
            None,
            VERSION,
            true,
            None,
            false,
            false,
        ) && let Ok(v) = serde_json::from_str::<serde_json::Value>(&d.json_text)
        {
            collect_stable_strings(&v, &mut stable);
        }
    }
    stable.sort();
    stable.dedup();

    let baseline = (with_baseline_bytes && !findings.is_empty()).then(|| {
        let today = update_baseline_bytes(ws);
        if SCHEMA1_SAMPLE.iter().any(|s| ws.ends_with(s)) {
            schema1_baseline(&baseline_parts(&today).1)
        } else {
            today
        }
    });

    FixtureRecord {
        findings,
        stable_ids: stable,
        baseline,
    }
}

fn read_record() -> Record {
    let path = record_path();
    serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display())),
    )
    .unwrap_or_else(|e| panic!("{} is not a record: {e}", path.display()))
}

/// Mint (only with `REMINT_IDS_PARENT_BASELINE=<commit>`) or compare.
/// Both tests analyze every fixture in parallel. Their `par_iter` runs on the
/// big-stack pool, as every engine call site that lowers AL source does
/// (`al_sem::big_stack`): on rayon's default worker stack the lowerer
/// overflowed on CI's runners (SIGABRT, "has overflowed its stack").
fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    al_sem::big_stack::big_stack_pool().install(f)
}

#[test]
fn parent_baseline_fingerprints_and_stable_ids_are_unchanged() {
    on_big_stack(fingerprints_and_stable_ids_are_unchanged);
}

fn fingerprints_and_stable_ids_are_unchanged() {
    let fixtures = fixture_apps();
    if let Ok(commit) = std::env::var(MINT_ENV) {
        let fixtures: BTreeMap<String, FixtureRecord> = fixtures
            .par_iter()
            .map(|(name, ws)| (name.clone(), record_fixture(ws, true)))
            .collect();
        let n_findings: usize = fixtures.values().map(|f| f.findings.len()).sum();
        let n_stable: usize = fixtures.values().map(|f| f.stable_ids.len()).sum();
        assert!(
            n_findings > 100 && n_stable > 1000,
            "a degenerate record ({n_findings} findings, {n_stable} stable ids) would \
             prove nothing"
        );
        let record = Record {
            minted_at: commit,
            fixtures,
        };
        let path = record_path();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let mut text = serde_json::to_string_pretty(&record).expect("serialize");
        text.push('\n');
        crate::regen::write_golden(&path, text).expect("write record");
        eprintln!(
            "MINTED {} ({n_findings} findings, {n_stable} stable ids)",
            path.display()
        );
        return;
    }

    let record = read_record();
    let mut names: Vec<&String> = fixtures.iter().map(|(n, _)| n).collect();
    names.sort();
    let recorded: Vec<&String> = record.fixtures.keys().collect();
    assert_eq!(
        names, recorded,
        "the fixture set differs from the record minted at {}: re-mint at a commit \
         whose fingerprints are known good",
        record.minted_at
    );

    let failures: Vec<String> = fixtures
        .par_iter()
        .filter_map(|(name, ws)| {
            let want = &record.fixtures[name];
            let got = record_fixture(ws, false);
            let mut why = Vec::new();
            if got.findings != want.findings {
                why.push(format!(
                    "findings: recorded {:?}\n      today {:?}",
                    want.findings, got.findings
                ));
            }
            if got.stable_ids != want.stable_ids {
                let lost: Vec<_> = want
                    .stable_ids
                    .iter()
                    .filter(|s| !got.stable_ids.contains(s))
                    .take(5)
                    .collect();
                let new: Vec<_> = got
                    .stable_ids
                    .iter()
                    .filter(|s| !want.stable_ids.contains(s))
                    .take(5)
                    .collect();
                why.push(format!("stable ids: lost {lost:?}\n      new {new:?}"));
            }
            (!why.is_empty()).then(|| format!("{name}:\n    {}", why.join("\n    ")))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} fixture(s) moved against the record minted at {}:\n{}",
        failures.len(),
        record.minted_at,
        failures.join("\n")
    );
}

/// ⟨TLS-169⟩ The record's baselines are in the format a mint writes today: the
/// [`SCHEMA1_SAMPLE`] fixtures in schema 1, every other one with the schema and
/// top-level keys today's `--update-baseline` writes. When `--update-baseline`'s
/// format moves, this fails first and says so: a full re-mint would otherwise
/// rewrite every baseline and hide the change a licensed re-mint is about.
///
/// Every [`SCHEMA1_SAMPLE`] name must be a recorded fixture, and each sample
/// baseline must be exactly the bytes the minter's schema-1 writer gives for its
/// fingerprints (Fable r1). The probe fixture's stored baseline must be exactly
/// today's `--update-baseline` bytes (TLS-183): a format move inside `entries[]`
/// keeps the schema and the top-level keys.
///
/// Mutations (2026-11-29), each red, restored, green: the record before TLS-169
/// (every baseline schema 1) put back -> "the record stores 132 baseline(s) in
/// a format the minter no longer writes"; the sample minted in schema 2 (its
/// branch in `record_fixture` dropped, a full mint) -> "in the schema-1 sample,
/// stored as schema 2"; a sample name the record lacks -> "SCHEMA1_SAMPLE names
/// fixtures the record does not have"; the schema-1 writer's `generatedAt`
/// changed -> "not the bytes the minter's schema-1 writer gives".
#[test]
fn parent_baseline_record_is_in_the_minters_format() {
    on_big_stack(record_is_in_the_minters_format);
}

fn record_is_in_the_minters_format() {
    if std::env::var(MINT_ENV).is_ok() {
        return; // the record is being minted
    }
    let record = read_record();
    // Every sample name is a recorded fixture (Fable r1): a renamed or deleted
    // fixture must not shrink the sample without a word.
    let missing: Vec<&&str> = SCHEMA1_SAMPLE
        .iter()
        .filter(|s| !record.fixtures.contains_key(**s))
        .collect();
    assert!(
        missing.is_empty(),
        "SCHEMA1_SAMPLE names fixtures the record does not have: {missing:?} (renamed or \
         deleted? pick their replacements in SCHEMA1_SAMPLE and re-mint)"
    );
    let keys = |text: &str| -> (String, Vec<String>) {
        let v: serde_json::Value = serde_json::from_str(text).expect("a baseline is JSON");
        let mut k: Vec<String> = v.as_object().expect("an object").keys().cloned().collect();
        k.sort();
        (baseline_parts(text).0, k)
    };
    // Today's format: one `--update-baseline` on the first fixture outside the
    // sample that has findings.
    let (probe, _) = record
        .fixtures
        .iter()
        .find(|(n, f)| f.baseline.is_some() && !SCHEMA1_SAMPLE.contains(&n.as_str()))
        .expect("a fixture with findings outside the schema-1 sample");
    let ws = repo_root()
        .join("tests")
        .join(probe.replace('/', std::path::MAIN_SEPARATOR_STR));
    let today_bytes = update_baseline_bytes(&ws);
    let today = keys(&today_bytes);
    let mut wrong = Vec::new();
    // ⟨TLS-183⟩ The probe's stored baseline, byte for byte (Fable after-review): a field
    // added inside `entries[]`, or a value spelled another way, keeps the schema and the
    // top-level keys the loop below compares; only the bytes show it.
    if record.fixtures[probe].baseline.as_deref() != Some(today_bytes.as_str()) {
        wrong.push(format!(
            "{probe} (the probe): its stored baseline is not the bytes `--update-baseline` \
             writes today. If `fingerprints_and_stable_ids_are_unchanged` fails too, its \
             findings moved; otherwise the format moved without a schema bump. Today's \
             bytes:\n{today_bytes}"
        ));
    }
    let mut stale = 0;
    for (name, f) in &record.fixtures {
        let in_sample = SCHEMA1_SAMPLE.contains(&name.as_str());
        let Some(text) = f.baseline.as_deref() else {
            if in_sample {
                wrong.push(format!("{name}: in the schema-1 sample, but no baseline"));
            }
            continue;
        };
        let stored = keys(text);
        if in_sample {
            if stored.0 != "1" {
                wrong.push(format!(
                    "{name}: in the schema-1 sample, stored as schema {}",
                    stored.0
                ));
            } else if text != schema1_baseline(&baseline_parts(text).1) {
                // The bytes, not only the schema (Fable r1): exactly what the
                // minter's schema-1 writer gives for these fingerprints.
                wrong.push(format!(
                    "{name}: in the schema-1 sample, but not the bytes the minter's \
                     schema-1 writer gives for its fingerprints"
                ));
            }
        } else if stored != today {
            stale += 1;
            if stale <= 3 {
                wrong.push(format!(
                    "{name}: stored schema {} with keys {:?}",
                    stored.0, stored.1
                ));
            }
        }
    }
    if stale > 0 {
        wrong.insert(
            0,
            format!(
                "the record stores {stale} baseline(s) in a format the minter no longer writes \
                 (today: schema {} with keys {:?}). A full re-mint would rewrite them all and \
                 hide what a licensed re-mint changes: re-mint once as its own format-only \
                 commit, licensed, showing every finding and stableId unchanged (as TLS-169 \
                 did), before any content re-mint",
                today.0, today.1
            ),
        );
    }
    assert!(
        wrong.is_empty(),
        "the record (minted at {}) is not in the minter's format:\n{}",
        record.minted_at,
        wrong.join("\n")
    );
}

/// A baseline the parent minted still suppresses every finding; since ENG-154 a
/// [`SCHEMA1_SAMPLE`] baseline (the old scheme) is instead refused, by the same read a
/// `--baseline` run makes, with the re-mint steps.
///
/// Red proof (ENG-154 notes): `scheme_refusal`'s old-schema arm made `None` -> every
/// sample baseline is read ("not refused").
#[test]
fn parent_minted_baselines_still_suppress_every_finding() {
    on_big_stack(minted_baselines_still_suppress_every_finding);
}

fn minted_baselines_still_suppress_every_finding() {
    if std::env::var(MINT_ENV).is_ok() {
        return; // the record is being minted by the test above
    }
    let record = read_record();
    let with_baseline: Vec<(&String, &FixtureRecord)> = record
        .fixtures
        .iter()
        .filter(|(_, f)| f.baseline.is_some())
        .collect();
    assert!(
        with_baseline.len() >= 20,
        "only {} fixtures carry a parent-minted baseline — the record is degenerate",
        with_baseline.len()
    );
    let failures: Vec<String> = with_baseline
        .par_iter()
        .filter_map(|(name, f)| {
            let ws = repo_root()
                .join("tests")
                .join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
            let tmp = tempfile::tempdir().expect("tempdir");
            let path = tmp.path().join("baseline.json");
            std::fs::write(&path, f.baseline.as_deref().expect("filtered")).expect("write");
            if SCHEMA1_SAMPLE.contains(&name.as_str()) {
                // ENG-154: an old-scheme file is refused, with the steps.
                return match al_sem::engine::gate::baseline::load_baseline(&path) {
                    Ok(_) => Some(format!("{name}: an old-scheme baseline was not refused")),
                    Err(e)
                        if e.contains("older scheme (before al-sem/v2)")
                            && e.contains("--update-baseline") =>
                    {
                        None
                    }
                    Err(e) => Some(format!("{name}: refused without the re-mint steps: {e}")),
                };
            }
            let unbaselined =
                sarif_findings(&analyze(&analyze_args(ws.as_path(), OutputFormat::Sarif, None)).0);
            let kept = sarif_findings(
                &analyze(&analyze_args(
                    ws.as_path(),
                    OutputFormat::Sarif,
                    Some(path.display().to_string()),
                ))
                .0,
            );
            let mut why = Vec::new();
            if unbaselined.len() != f.findings.len() {
                why.push(format!(
                    "{} findings without the baseline, {} at the parent",
                    unbaselined.len(),
                    f.findings.len()
                ));
            }
            if !kept.is_empty() {
                why.push(format!("the parent's baseline let through {kept:?}"));
            }
            (!why.is_empty()).then(|| format!("{name}: {}", why.join("; ")))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "parent-minted baselines no longer suppress (minted at {}):\n{}",
        record.minted_at,
        failures.join("\n")
    );
}
