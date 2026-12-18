//! ENG-707: a call the platform record method and a table's own procedure of its name may both
//! take is one edge with two routes, exactly one of which binds: by the build when the procedure
//! is missing from some builds of the call (ENG-651, `someBuilds`), else by the argument types
//! (ENG-173, `ambiguousDispatch`). Neither route is a definite run: the call-graph export reads
//! the edge `OverApprox` (so test selection takes no exact raise from it), and the platform
//! `Consistent(false)` beside a table's own `Consistent` marks nothing for certain.

use std::path::Path;
use std::process::Command;

const WS: &str = r#"
table 57070 "TR Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure SetRecFilter()
    begin
    end;

    procedure GetFilters(): Text
    begin
    end;
#endif

    // The platform `Consistent(Boolean)` may take `E.Consistent(false)` as this may: the types
    // decide.
    procedure Consistent(V: Variant)
    begin
    end;
}

codeunit 57070 "TR Worker"
{
    trigger OnRun()
    begin
    end;
}

codeunit 57071 "TR Calls"
{
    procedure FiltersParenless(): Text
    var
        E: Record "TR Entry";
    begin
        exit(E.GetFilters);
    end;

    procedure CallsSome()
    var
        E: Record "TR Entry";
    begin
        E.SetRecFilter();
    end;

    procedure MarksMaybe()
    var
        E: Record "TR Entry";
    begin
        E.Consistent(false);
        if Codeunit.Run(Codeunit::"TR Worker") then;
    end;
}

table 57072 "TR Over"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    // Two same-arity overloads a Variant argument cannot choose between (an `AmbiguousOverload`
    // set), and the platform `Consistent(Boolean)` may take it as well.
    procedure Consistent(I: Integer)
    begin
    end;

    procedure Consistent(T: Text)
    begin
    end;
}

codeunit 57072 "TR Over Calls"
{
    procedure OverCall()
    var
        E: Record "TR Over";
        X: Variant;
    begin
        E.Consistent(X);
    end;
}
"#;

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"70707070-0000-4000-8000-000000000707","name":"ENG707","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{"from":50000,"to":59999}]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), WS).unwrap();
    t
}

fn alsem(ws: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .arg(ws)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf8")
}

/// The export's call edges from routine `from` (by name) whose target names `to`:
/// (confidence, conditions).
fn edges(ws: &Path, from: &str, to: &str) -> Vec<(String, Vec<String>)> {
    let lines: Vec<serde_json::Value> = alsem(ws, &["graph"])
        .lines()
        .map(|l| serde_json::from_str(l).expect("jsonl"))
        .collect();
    let name_of = |id: &serde_json::Value| {
        lines
            .iter()
            .find(|n| n["t"] == "node" && n["v"]["id"] == *id)
            .and_then(|n| n["v"]["memberName"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    lines
        .iter()
        .filter(|e| e["t"] == "edge")
        .map(|e| &e["v"])
        .filter(|e| name_of(&e["caller"]) == from && name_of(&e["callee"]) == to)
        .map(|e| {
            (
                e["confidence"].as_str().unwrap_or_default().to_string(),
                e["conditions"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| c.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// The call-graph export (bc-dev-mcp's test selection reads it): the table procedure's edge of
/// each two-reading call is `OverApprox`, with the condition naming why, never `Resolved` (an
/// exact raise if the procedure were an event publisher).
///
/// Discrimination (2026-12-18): `mark_two_readings` marking nothing fails both (`Resolved`, no
/// conditions); the record rule always taking `AmbiguousDispatch` fails `CallsSome`.
#[test]
fn a_two_reading_call_is_no_exact_edge_in_the_export() {
    let t = workspace();
    let some = edges(t.path(), "CallsSome", "SetRecFilter");
    let types = edges(t.path(), "MarksMaybe", "Consistent");
    assert_eq!(
        (some, types),
        (
            vec![("OverApprox".to_string(), vec!["someBuilds".to_string()])],
            vec![(
                "OverApprox".to_string(),
                vec!["ambiguousDispatch".to_string()]
            )],
        )
    );
}

/// ENG-659 (ENG-706 plan review r1, Opus P1-3): `exit(E.GetFilters)`, a call read as a value without
/// parentheses, beside the table's maybe-absent `GetFilters()`, is the call it is in the build that has
/// the procedure (ENG-173's record pair; pre-existing on master): the export keeps its edge.
///
/// Discrimination (2026-12-18): `full.rs`'s parenless rule dropping a site whose routes hold a
/// user procedure fails it (no edge).
#[test]
fn a_parenless_two_reading_call_stays_a_call() {
    let t = workspace();
    assert_eq!(
        edges(t.path(), "FiltersParenless", "GetFilters"),
        vec![("OverApprox".to_string(), vec!["someBuilds".to_string()])]
    );
}

/// `E.Consistent(false)` on a table with its own `Consistent(V: Variant)`: the types decide which
/// binds, so the site reads as a non-literal argument does (ENG-480), not as a certain mark: d50
/// names no table "marked inconsistent by Consistent(false)" for it.
///
/// Discrimination (2026-12-18): `consistent_sites` reading a route that does not fire by default
/// fails it (the mark's label).
#[test]
fn a_consistent_call_a_table_procedure_may_take_marks_nothing_for_certain() {
    let t = workspace();
    let out = alsem(
        t.path(),
        &[
            "analyze",
            "--detector",
            "d50-checked-run-implicit-commit",
            "--deterministic",
            "--scope",
            "all",
            "--format",
            "json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&out).expect("json");
    let marked: Vec<&serde_json::Value> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| {
            f["primaryLocation"]["routineName"] == "MarksMaybe"
                && f["rootCause"]
                    .as_str()
                    .is_some_and(|c| c.contains("marked inconsistent by Consistent(false)"))
        })
        .collect();
    assert!(marked.is_empty(), "{marked:#?}");
}

/// Review r1 (sol P1, Opus P2): `E.Consistent(X)` on "TR Over", whose two overloads the Variant
/// cannot choose between, with the platform method beside them: one closed set, exactly one
/// binding. The call is `conditionalResolved`, never `ambiguousResolved` (a same-object overload
/// set, the north-star bucket) nor `unknown`.
///
/// Discrimination (2026-12-18): the record rule keeping the overload set's shape fails it
/// (`unknown`: `is_ambiguous_resolved` refuses the platform route, so the set reads degraded).
#[test]
fn an_overload_set_beside_the_platform_method_is_conditional() {
    let t = workspace();
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--program-call-graph-stats")
        .arg(t.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "aldump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stats JSON");
    let s = &v["primaryScoped"];
    assert_eq!(
        (&s["ambiguousResolved"], &s["unknown"]),
        (&serde_json::json!(0), &serde_json::json!(0)),
        "{s:#}"
    );
    // CallsSome, FiltersParenless, MarksMaybe and OverCall.
    assert_eq!(s["conditionalResolved"], 4, "{s:#}");
}
