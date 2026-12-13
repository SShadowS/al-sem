//! ENG-584: a bare call of a platform name in code over a loaded table is the platform's only
//! when every procedure of the table was seen. A dependency that is not loaded may extend the
//! table with a procedure of that name, and the call is then that procedure's: here the missing
//! app `M` extends Base's table with `CopyStr(S: Text): Text`, which inserts `"UT Log"`. The
//! resolver called the site a sure builtin, so `prove` answered a false `no`.
//!
//! Any dependency not loaded as declared counts, for a table of another app. A table of the
//! workspace itself stays decided: no app the workspace depends on can extend it.
//!
//! Red proofs (2026-12-13, each break then restored, green): without the resolver's
//! `closure_complete` check the missing app's row says `no`; without `table_app !=
//! from_object.id.app` the own-table row says `unknown`; without the too-old app marked
//! itself (`wire_dependency_topology`) Mid's row says `no`; with `dependency_ledger`
//! keeping the first declarer only, the note names no app when Mid alone needs the newer Base;
//! with a requirement from outside the workspace's closure counted, the leftover app's row says
//! `unknown`; without `missing_apps_hint` the note names no app.

use std::path::Path;
use std::process::Command;

const BASE: &str = r#"{"id":"58400000-0000-4000-8000-0000000000b0","name":"UT Base","publisher":"t","version":"1.0.0.0"}"#;
const MISSING: &str = r#"{"id":"58400000-0000-4000-8000-0000000000c0","name":"UT Missing","publisher":"t","version":"1.0.0.0"}"#;

const MID: &str = r#"{"id":"58400000-0000-4000-8000-0000000000d0","name":"UT Mid","publisher":"t","version":"1.0.0.0"}"#;

/// An app between the workspace and Base (it always asks for Base 1.0.0.0).
const MID_SRC: &str = r#"page 50300 "UT Mid Page"
{
    SourceTable = "UT Base Table";

    procedure Root()
    var
        S: Text;
    begin
        S := CopyStr('abc');
    end;
}
"#;

/// Base's table, and a log table nothing loaded writes.
const BASE_SRC: &str = r#"table 50200 "UT Base Table"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50201 "UT Log"
{
    fields { field(1; Id; Integer) { } }
    keys { key(PK; Id) { } }
}
"#;

const WS_SRC: &str = r#"table 50100 "UT Own Table"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
page 50101 "UT Base Page"
{
    SourceTable = "UT Base Table";

    procedure Root()
    var
        S: Text;
    begin
        S := CopyStr('abc');
    end;
}
page 50102 "UT Own Page"
{
    SourceTable = "UT Own Table";

    procedure Root()
    var
        S: Text;
    begin
        S := CopyStr('abc');
    end;
}
codeunit 50103 "UT Mid Caller"
{
    procedure Root()
    var
        P: Page "UT Mid Page";
    begin
        P.Root();
    end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn app_json(guid: &str, name: &str, deps: &[&str]) -> String {
    format!(
        r#"{{"id":"{guid}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{}]}}"#,
        deps.join(",")
    )
}

/// `prove <page>::Root writes-table:UT Log`: the workspace depends on `ws_deps`, Base (a source
/// folder) on `base_deps`, Mid on Base 1.0.0.0. The answer, and the note on undecided calls
/// (empty when none).
fn answer(page: &str, ws_deps: &[&str], base_deps: &[&str]) -> (String, String) {
    answer_with_mid(page, ws_deps, base_deps, BASE)
}

/// [`answer`], with the Base entry Mid's manifest declares.
fn answer_with_mid(
    page: &str,
    ws_deps: &[&str],
    base_deps: &[&str],
    mid_base: &str,
) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("ws/app.json"),
        &app_json("58400000-0000-4000-8000-0000000000a0", "UT Ws", ws_deps),
    );
    write(
        &root.join("ws/al-sem.dependencies.json"),
        r#"{"sources":["../base","../mid"]}"#,
    );
    write(
        &root.join("mid/app.json"),
        &app_json(
            "58400000-0000-4000-8000-0000000000d0",
            "UT Mid",
            &[mid_base],
        ),
    );
    write(&root.join("mid/src/Mid.al"), MID_SRC);
    write(&root.join("ws/src/Ws.al"), WS_SRC);
    write(
        &root.join("base/app.json"),
        &app_json("58400000-0000-4000-8000-0000000000b0", "UT Base", base_deps),
    );
    write(&root.join("base/src/Base.al"), BASE_SRC);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", root.join("ws").to_str().unwrap()])
        .args([&format!("{page}::Root"), "writes-table:UT Log"])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!("{e}: {text}\n{}", String::from_utf8_lossy(&out.stderr));
    });
    let answer = v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or_else(|| panic!("no answer: {text}"))
        .to_string();
    let note = v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["message"].as_str())
        .find(|m| m.contains("(binding-undecided)"))
        .unwrap_or_default()
        .to_string();
    (answer, note)
}

#[test]
fn a_dependency_not_loaded_as_declared_leaves_the_name_undecided() {
    let (a, note) = answer("UT Base Page", &[BASE, MISSING], &[]);
    assert_eq!(
        a, "unknown",
        "the missing app may extend Base's table with a CopyStr of its own"
    );
    assert!(
        note.contains("\"UT Missing\"") && note.contains("is missing"),
        "the note names the missing app: {note}"
    );
    let newer_base = BASE.replace("1.0.0.0", "2.0.0.0");
    let (a, note) = answer("UT Base Page", &[&newer_base], &[]);
    assert_eq!(
        a, "unknown",
        "the required Base is newer than the loaded one: its table may declare a CopyStr"
    );
    assert!(
        note.contains("\"UT Base\"") && note.contains("only at version 1.0.0.0"),
        "the note names the older app: {note}"
    );
    // Mid asks only for the loaded Base, but it runs against the newer one the workspace needs.
    let (a, _) = answer("UT Mid Caller", &[&newer_base, MID], &[]);
    assert_eq!(a, "unknown", "another app requires the newer Base");
    // The workspace asks for the loaded Base, only Mid for the newer one: the note says Mid.
    let (a, note) = answer_with_mid("UT Base Page", &[BASE, MID], &[], &newer_base);
    assert_eq!(a, "unknown", "Mid requires the newer Base");
    assert!(
        note.contains("declared by \"UT Mid\" at version 2.0.0.0"),
        "the note names who needs the newer app: {note}"
    );
    // Base needs the missing app too, so as loaded that app cannot extend Base's table. But the
    // missing app may need a newer Base, which may have dropped it: nothing here is proven.
    let (a, _) = answer("UT Base Page", &[BASE, MISSING], &[MISSING]);
    assert_eq!(a, "unknown", "Base needs the missing app too");
}

#[test]
fn a_table_whose_procedures_were_all_seen_keeps_the_decided_answer() {
    assert_eq!(
        answer("UT Base Page", &[BASE], &[]),
        ("no".to_string(), String::new()),
        "every declared dependency is loaded"
    );
    assert_eq!(
        answer("UT Mid Caller", &[BASE, MID], &[]),
        ("no".to_string(), String::new()),
        "every declared dependency is loaded, Mid's page"
    );
    // Mid is loaded, but nothing the workspace needs depends on it.
    let newer_base = BASE.replace("1.0.0.0", "2.0.0.0");
    assert_eq!(
        answer_with_mid("UT Base Page", &[BASE], &[], &newer_base),
        ("no".to_string(), String::new()),
        "only a leftover app requires the newer Base"
    );
    let (a, _) = answer("UT Own Page", &[BASE, MISSING], &[]);
    assert_eq!(
        a, "no",
        "the workspace depends on the missing app, so that app cannot extend its table"
    );
}
