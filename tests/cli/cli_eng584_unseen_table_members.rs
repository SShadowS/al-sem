//! ENG-584: a bare call of a platform name in code over a loaded table is the platform's only
//! when every procedure of the table was seen. A dependency that is not loaded may extend the
//! table with a procedure of that name, and the call is then that procedure's: here the missing
//! app `M` extends Base's table with `CopyStr(S: Text): Text`, which inserts `"UT Log"`. The
//! resolver called the site a sure builtin, so `prove` answered a false `no`.
//!
//! An app extends a table only when it depends on the table's app, and dependencies have no
//! cycles, so the rule asks which app is missing, not whether one is: the controls keep their
//! decided `no`.
//!
//! Red proofs (2026-12-13, each break then restored, green): without the resolver's
//! `table_may_have_unseen_members` check the missing app's row says `no`; with any missing
//! dependency counted (no narrowing) the controls say `unknown`; without `d == home` the row of
//! the older Base says `no`.

use std::path::Path;
use std::process::Command;

const BASE: &str = r#"{"id":"58400000-0000-4000-8000-0000000000b0","name":"UT Base","publisher":"t","version":"1.0.0.0"}"#;
const MISSING: &str = r#"{"id":"58400000-0000-4000-8000-0000000000c0","name":"UT Missing","publisher":"t","version":"1.0.0.0"}"#;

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
/// folder) on `base_deps`.
fn answer(page: &str, ws_deps: &[&str], base_deps: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("ws/app.json"),
        &app_json("58400000-0000-4000-8000-0000000000a0", "UT Ws", ws_deps),
    );
    write(
        &root.join("ws/al-sem.dependencies.json"),
        r#"{"sources":["../base"]}"#,
    );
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
    v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or_else(|| panic!("no answer: {text}"))
        .to_string()
}

#[test]
fn a_missing_dependency_that_may_extend_the_table_leaves_the_name_undecided() {
    assert_eq!(
        answer("UT Base Page", &[BASE, MISSING], &[]),
        "unknown",
        "the missing app may extend Base's table with a CopyStr of its own"
    );
    let newer_base = BASE.replace("1.0.0.0", "2.0.0.0");
    assert_eq!(
        answer("UT Base Page", &[&newer_base], &[]),
        "unknown",
        "the required Base is newer than the loaded one: its table may declare a CopyStr"
    );
}

#[test]
fn a_dependency_that_cannot_extend_the_table_changes_nothing() {
    assert_eq!(
        answer("UT Base Page", &[BASE], &[]),
        "no",
        "every declared dependency is loaded"
    );
    assert_eq!(
        answer("UT Own Page", &[BASE, MISSING], &[]),
        "no",
        "the workspace depends on the missing app, so that app cannot extend its table"
    );
    assert_eq!(
        answer("UT Base Page", &[BASE, MISSING], &[MISSING]),
        "no",
        "Base depends on the missing app, so that app cannot extend Base's table"
    );
}
