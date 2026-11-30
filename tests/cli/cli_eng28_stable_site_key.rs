//! ENG-28: a finding's fingerprint survives an unrelated site added above it (owner, 2026-11-13: keyed by (kind,
//! receiver, nth), no loose fallback). Before ENG-28 the fingerprint hashed the site's ordinal (`/op3`), so one
//! record op added above the finding's op, or above a call site (every call's `operation_id` is `op{op_count + i}`),
//! moved it, and the user's baseline stopped suppressing an unchanged finding (ENG-25's CDO triage: 139 findings).
//!
//! Each case analyzes one workspace in two states through the real binary: the fingerprint of the same finding is
//! equal, and a baseline written from the first state suppresses it in the second. The same-class case (an op of the
//! same kind on the same receiver inserted above) is the one the owner's key still moves, asserted as such.

use std::path::Path;
use std::process::Command;

fn alsem(cwd: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

/// A workspace with `src/a.al` = `body` (one table "S T" with a FlowField-free field, one codeunit).
fn workspace(dir: &Path, body: &str) {
    let ws = dir.join("ws");
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e2800000-0000-4000-8000-000000000028","name":"E28","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), body).unwrap();
}

/// The (detector, routine, line) → fingerprint of every finding of the workspace.
fn fingerprints(dir: &Path, detector: &str) -> Vec<(String, String)> {
    let (_, out) = alsem(dir, &["analyze", "ws", "--single-app", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&out).expect("analyze json");
    v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == detector)
        .map(|f| {
            (
                f["primaryLocation"]["routineName"]
                    .as_str()
                    .unwrap()
                    .to_string(),
                f["fingerprint"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

const TABLE: &str = r#"table 50280 "S T"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    keys { key(PK; K) { } }
}

table 50281 "S Other"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#;

/// `ProcName`'s body, with `above` inserted before the loop.
fn codeunit(above: &str) -> String {
    format!(
        r#"{TABLE}
codeunit 50282 "S Cu"
{{
    procedure WriteInLoop()
    var
        T: Record "S T";
        O: Record "S Other";
        I: Integer;
    begin
{above}
        for I := 1 to 10 do begin
            T.Get(I);
            T.V := I;
            T.Modify();
        end;
    end;

    procedure CallInLoop()
    var
        O: Record "S Other";
        I: Integer;
    begin
{above}
        for I := 1 to 10 do
            Helper(I);
    end;

    local procedure Helper(I: Integer)
    var
        T: Record "S T";
    begin
        T.Get(I);
    end;
}}
"#
    )
}

/// An unrelated record op (another receiver) added above: the d1 finding keyed on `WriteInLoop`'s own record op keeps
/// its fingerprint (the red proof with site ids left raw moves it), and a baseline written before suppresses after. The
/// `Helper` finding is keyed on `Helper`'s own op, which the edit does not touch (a control). Call-site keys (`cs{n}`
/// and a call's `operation_id`) are pinned through the index in `l5::fingerprint`'s `eng28_*` tests.
#[test]
fn an_unrelated_op_above_keeps_every_fingerprint_and_the_baseline() {
    let t = tempfile::tempdir().unwrap();
    workspace(t.path(), &codeunit(""));
    let before = fingerprints(t.path(), "d1-db-op-in-loop");
    assert!(
        before.iter().any(|(r, _)| r == "WriteInLoop") && before.iter().any(|(r, _)| r == "Helper"),
        "precondition: a d1 finding in WriteInLoop and one in Helper: {before:?}"
    );
    let baseline = t.path().join("baseline.json");
    let (code, _) = alsem(
        t.path(),
        &[
            "analyze",
            "ws",
            "--single-app",
            "--format",
            "json",
            "--update-baseline",
            "--baseline",
            &baseline.to_string_lossy(),
        ],
    );
    assert!(
        baseline.exists(),
        "precondition: the baseline is written (exit {code})"
    );

    workspace(
        t.path(),
        &codeunit("        if O.FindFirst() then;\n        O.Init();"),
    );
    let after = fingerprints(t.path(), "d1-db-op-in-loop");
    assert_eq!(
        after, before,
        "an op on another receiver above moves no d1 fingerprint"
    );

    let (_, out) = alsem(
        t.path(),
        &[
            "analyze",
            "ws",
            "--single-app",
            "--format",
            "json",
            "--baseline",
            &baseline.to_string_lossy(),
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let left: Vec<&serde_json::Value> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == "d1-db-op-in-loop")
        .collect();
    assert!(
        left.is_empty(),
        "the baseline still suppresses every d1 finding: {left:?}"
    );
}

/// The owner's key still moves for the same class: a `Get` on the same receiver added above the finding's `Get`
/// makes it the second `Get` of `T`.
#[test]
fn a_same_class_op_above_moves_the_fingerprint() {
    let t = tempfile::tempdir().unwrap();
    workspace(t.path(), &codeunit(""));
    let before = fingerprints(t.path(), "d1-db-op-in-loop");
    workspace(
        t.path(),
        &codeunit("        if O.FindFirst() then;").replace(
            "        for I := 1 to 10 do begin\n            T.Get(I);",
            "        T.Get(0);\n        for I := 1 to 10 do begin\n            T.Get(I);",
        ),
    );
    let after = fingerprints(t.path(), "d1-db-op-in-loop");
    let fp =
        |v: &[(String, String)], r: &str| v.iter().find(|(x, _)| x == r).map(|(_, f)| f.clone());
    assert_ne!(
        fp(&after, "WriteInLoop"),
        fp(&before, "WriteInLoop"),
        "a same-class op above is the one case the key still moves"
    );
}
