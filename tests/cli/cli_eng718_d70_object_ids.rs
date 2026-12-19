//! ENG-718: d70 (hard-coded object id) and the `overlapsRule` table.
//!
//! One workspace; each routine of codeunit "D70 Calls" is one row. The first test asserts the
//! exact set of routines d70 fires on, with the object each finding names (or `unresolved`), its
//! severity and confidence, and the `idZero` skip count. The second proves every row of
//! `OVERLAPS_RULES` against a key its detector really emits.

use std::collections::BTreeSet;
use std::process::Command;

const DETECTOR: &str = "d70-hard-coded-object-id";

const SOURCE: &str = r#"table 50703 "D70 Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
}
page 50700 "D70 Page"
{
    PageType = Card;
    SourceTable = "D70 Row";
}
report 50702 "D70 Report"
{
    ProcessingOnly = true;
}
codeunit 50701 "D70 Target"
{
    trigger OnRun()
    begin
    end;
}
codeunit 50704 "D70 Calls"
{
    // ---- must fire ----

    procedure RunCodeunitById()
    begin
        Codeunit.Run(50701);
    end;

    procedure RunModalPageById()
    var
        R: Record "D70 Row";
    begin
        Page.RunModal(50700, R);
    end;

    procedure RunReportById()
    begin
        Report.Run(50702);
    end;

    procedure StartSessionById()
    var
        S: Integer;
    begin
        StartSession(S, 50701);
    end;

    procedure OpenRecRefById()
    var
        RR: RecordRef;
    begin
        RR.Open(50703);
    end;

    // No object 59999 in the workspace or its dependencies.
    procedure RunUnknownId()
    begin
        Codeunit.Run(59999);
    end;

    // ---- must NOT fire ----

    procedure RunCodeunitByName()
    begin
        Codeunit.Run(Codeunit::"D70 Target");
    end;

    // Id 0: the platform's default page (idZero).
    procedure RunDefaultPage()
    var
        R: Record "D70 Row";
    begin
        Page.Run(0, R);
    end;

    // Id 0 again (idZero).
    procedure RunModalDefaultPage()
    begin
        Page.RunModal(0);
    end;

    // Not a literal: no site.
    procedure RunById(Id: Integer)
    begin
        Codeunit.Run(Id);
    end;
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e7180718-0000-4000-8000-0000000000aa","name":"ENG718","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/d70.al"), SOURCE).unwrap();
    t
}

/// `alsem analyze <ws> --detector <d> --format <format> --scope all`, stdout parsed as JSON.
fn analyze(ws: &std::path::Path, detector: &str, format: &str) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(ws)
        .args(["--detector", detector, "--format", format, "--scope", "all"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

/// ENG-718: the exact rows d70 fires on: (routine, the object it names or `unresolved`,
/// severity, confidence); and the two id-0 calls counted as `idZero`.
///
/// Discrimination (2026-12-19; each break alone, failing exactly its rows, restored and passing):
/// the id-0 guard off fires `RunDefaultPage` and `RunModalDefaultPage` (unresolved); page ids
/// looked up as codeunits leave `RunModalPageById` unresolved; the RecordRef arm off drops
/// `OpenRecRefById`; the starter arm off drops `StartSessionById`; the keyword-member arm flipped
/// drops `RunModalPageById`; an unresolved id at `likely` fails `RunUnknownId`.
#[test]
fn d70_fires_on_literal_object_ids_only() {
    let t = workspace();
    let v = analyze(t.path(), DETECTOR, "json");
    let mut got: BTreeSet<(String, String, String, String)> = BTreeSet::new();
    for f in v["payload"]["findings"].as_array().expect("findings") {
        assert_eq!(f["detector"], DETECTOR);
        let rc = f["rootCause"].as_str().unwrap();
        let routine = rc.split_whitespace().next().unwrap_or_default().to_string();
        let target = match rc.split_once(" could name ") {
            Some((_, named)) => named.trim_end_matches('.').to_string(),
            None => {
                assert!(
                    rc.contains("is not in the workspace or its dependencies"),
                    "{rc}"
                );
                "unresolved".to_string()
            }
        };
        got.insert((
            routine,
            target,
            f["severity"].as_str().unwrap().to_string(),
            f["confidence"]["level"].as_str().unwrap().to_string(),
        ));
    }
    let want: BTreeSet<(String, String, String, String)> = [
        ("RunCodeunitById", "Codeunit::\"D70 Target\"", "confirmed"),
        ("RunModalPageById", "Page::\"D70 Page\"", "confirmed"),
        ("RunReportById", "Report::\"D70 Report\"", "confirmed"),
        ("StartSessionById", "Codeunit::\"D70 Target\"", "confirmed"),
        ("OpenRecRefById", "Database::\"D70 Row\"", "confirmed"),
        ("RunUnknownId", "unresolved", "possible"),
    ]
    .into_iter()
    .map(|(r, t, c)| {
        (
            r.to_string(),
            t.to_string(),
            "low".to_string(),
            c.to_string(),
        )
    })
    .collect();
    assert_eq!(got, want);

    let stats = v["payload"]["summary"]["detectorStats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["detector"] == DETECTOR)
        .expect("d70 stats");
    assert_eq!(stats["skipped"]["idZero"], 2, "{stats}");
}

/// The fixture workspace that makes `detector` emit a finding (one per `OVERLAPS_RULES` row's
/// detector). A new row without a fixture fails here, by name.
fn fixture_for(detector: &str) -> tempfile::TempDir {
    match detector {
        DETECTOR => workspace(),
        "d68-existence-check-reads-row" | "d69-findfirst-before-next-loop" => {
            crate::cli_eng719_d68_d69::workspace()
        }
        other => panic!("no fixture for {other}: add one to fixture_for"),
    }
}

/// ENG-718 (orchestrator's condition on the `overlapsRule` table): for EVERY row
/// `(detector, key prefix, rule)`, the detector really emits findings whose rootCauseKey starts
/// with the prefix (`aldump --r4-findings`, the stable projection, carries the key), and exactly
/// that many of its findings carry `overlapsRule: <rule>` in the analyze JSON and in the SARIF
/// results' `properties`. A renamed key prefix (detector or table) fails its row.
///
/// Discrimination (2026-12-19): d70's key prefix renamed (`d70x/`) fails `keyed > 0`; the
/// table row's prefix renamed (`d71/`) fails it too; SARIF `properties` dropped fails the SARIF
/// count; the JSON `overlapsRule` insert dropped fails the JSON count. Each restored, passing.
#[test]
fn every_overlaps_rule_row_matches_a_key_its_detector_emits() {
    use al_sem::engine::gate::projection::OVERLAPS_RULES;
    assert!(!OVERLAPS_RULES.is_empty());
    for &(detector, prefix, rule) in OVERLAPS_RULES {
        let t = fixture_for(detector);

        let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
            .args(["--r4-findings"])
            .arg(t.path())
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn aldump");
        let r4: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        let keyed = r4["findings"]
            .as_array()
            .expect("r4 findings")
            .iter()
            .filter(|f| {
                f["detector"] == detector
                    && f["rootCauseKey"]
                        .as_str()
                        .is_some_and(|k| k.starts_with(prefix))
            })
            .count();
        assert!(
            keyed > 0,
            "{detector}: no rootCauseKey starts with {prefix:?}"
        );

        let json = analyze(t.path(), detector, "json");
        let tagged = json["payload"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["detector"] == detector && f["overlapsRule"] == rule)
            .count();
        assert_eq!(tagged, keyed, "{detector}: JSON overlapsRule {rule}");

        let sarif = analyze(t.path(), detector, "sarif");
        let tagged = sarif["runs"][0]["results"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["ruleId"] == detector && r["properties"]["overlapsRule"] == rule)
            .count();
        assert_eq!(
            tagged, keyed,
            "{detector}: SARIF properties.overlapsRule {rule}"
        );
    }
}
