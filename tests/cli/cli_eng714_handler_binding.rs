//! ENG-714: one binding of a test's `[HandlerFunctions]`. The engine's binder
//! (`member_catalog::bound_test_handlers`: a routine of the test's object with that name, a
//! handler attribute and a build the test may share) now also feeds `alsem graph`'s
//! `testHandler` edges, the up relation (`query touches --direction up`, `throughDependency`)
//! and `digest --tests`' coverage. A name that names a routine with no handler attribute binds
//! nothing; a name that names no routine at all keeps the test's selection open.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const P_ID: &str = "71471471-0000-4000-8000-000000000001";

/// The dependency: `D Lib.Go` raises `OnGo`, which the workspace's `W Subs.Sub` handles.
const P_SRC: &str = r#"codeunit 60141 "D Lib"
{
    procedure Go()
    begin
        OnGo();
    end;

    [IntegrationEvent(false, false)]
    procedure OnGo()
    begin
    end;
}
"#;

const W_SRC: &str = r#"table 50139 "W Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

codeunit 50138 "W Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"D Lib", 'OnGo', '', false, false)]
    local procedure Sub()
    var
        T: Record "W Tab";
    begin
        T.Code := 'S';
        T.Insert();
    end;
}

codeunit 50140 "W Target"
{
    procedure Ping()
    begin
    end;

    procedure Pong()
    begin
    end;
}

codeunit 50141 "W Tests"
{
    Subtype = Test;

    // The card's repro: the handler calls dependency code, whose event reaches `W Subs.Sub`.
    [Test]
    [HandlerFunctions('H')]
    procedure T()
    begin
        Message('x');
    end;

    [MessageHandler]
    procedure H(Msg: Text[1024])
    var
        D: Codeunit "D Lib";
        W: Codeunit "W Target";
    begin
        D.Go();
        W.Pong();
    end;

    // Named in `HandlerFunctions`, but no handler: the runner never calls it.
    [Test]
    [HandlerFunctions('NotAHandler')]
    procedure TNoKind()
    begin
    end;

    procedure NotAHandler(Msg: Text[1024])
    var
        W: Codeunit "W Target";
    begin
        W.Ping();
    end;

    // A name that names no routine at all.
    [Test]
    [HandlerFunctions('Missing')]
    procedure TUnbound()
    begin
    end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn workspace(root: &Path) -> PathBuf {
    write(
        &root.join("p/app.json"),
        &format!(
            r#"{{"id":"{P_ID}","name":"P714","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}}"#
        ),
    );
    write(&root.join("p/src/P.al"), P_SRC);
    let ws = root.join("ws");
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"71471471-0000-4000-8000-000000000002","name":"W714","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{P_ID}","name":"P714","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../p"]}"#,
    );
    write(&ws.join("src/W.al"), W_SRC);
    ws
}

/// `alsem <args before the workspace> <ws> <the rest>`: the workspace goes after the leading
/// subcommand words (`query touches`, `graph`, `digest`).
fn alsem(ws: &Path, args: &[&str]) -> String {
    let words = if args[0] == "query" { 2 } else { 1 };
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(&args[..words])
        .arg(ws)
        .args(&args[words..])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// The card's P2 wrong answer: `T`'s only path to `W Subs.Sub` (a write of `W Tab`) is its
/// handler `H` -> the dependency's `D Lib.Go` -> its event `OnGo` -> `Sub`. The solve graph's
/// callers stop at dependency code and the through-dependency list dropped the handler hop,
/// so `T` was listed nowhere (`H` was).
///
/// Discrimination (2026-12-19): `Boundary::TestHandler => false` in
/// `reverse::is_code_call_site` fails it ("the test is a caller through its handler": no
/// `"W Tests"::T` in either list); restored, it passes.
#[test]
fn a_test_reaching_dependency_code_through_its_handler_is_a_caller() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let doc: Value = serde_json::from_str(&alsem(
        &ws,
        &[
            "query",
            "touches",
            "--table",
            "W Tab",
            "--from",
            "W Subs::Sub",
            "--direction",
            "up",
            "--callers",
            "--format",
            "json",
        ],
    ))
    .unwrap();
    let up = &crate::as_v3(doc)["payload"]["up"];
    let names: BTreeSet<String> = up["callers"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(
            up["throughDependency"]["list"]
                .as_array()
                .into_iter()
                .flatten(),
        )
        .map(|c| {
            format!(
                "{}::{}",
                c["routine"]["objectDisplay"].as_str().unwrap_or("?"),
                c["routine"]["display"].as_str().unwrap_or("?")
            )
        })
        .collect();
    assert!(
        names.iter().any(|n| n.ends_with("\"W Tests\"::T")),
        "the test is a caller through its handler: {names:?}\n{up:#}"
    );
}

/// `alsem graph`'s rows, and a node's id by object and member name.
fn graph(ws: &Path) -> Vec<Value> {
    alsem(ws, &["graph"])
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn node(rows: &[Value], object: &str, member: &str) -> String {
    rows.iter()
        .find(|r| {
            r["t"] == "node" && r["v"]["objectName"] == object && r["v"]["memberName"] == member
        })
        .unwrap_or_else(|| panic!("no node {object}::{member}"))["v"]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// `(callee, confidence)` of every `testHandler` edge from `caller`.
fn handler_edges(rows: &[Value], caller: &str) -> Vec<(String, String)> {
    rows.iter()
        .filter(|r| {
            r["t"] == "edge" && r["v"]["caller"] == caller && r["v"]["via"] == "testHandler"
        })
        .map(|r| {
            (
                r["v"]["callee"].as_str().unwrap().to_string(),
                r["v"]["confidence"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// The graph bc-dev-mcp's test selection reads: `T` reaches its real handler, `TNoKind` no
/// longer reaches a routine with no handler attribute (it was bound by name), and `TUnbound`
/// (a name naming no routine) keeps an open edge, so its selection stays incomplete.
///
/// Discrimination (2026-12-19): dropping the handler-attribute check in
/// `bound_test_handlers` fails it ("a routine with no handler attribute is no handler"); not
/// emitting the open edge fails it ("an unbound name keeps an open edge: []"); each restored,
/// it passes.
#[test]
fn the_graph_binds_handlers_by_kind_and_keeps_an_unbound_name_open() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let rows = graph(&ws);
    let t = node(&rows, "W Tests", "T");
    let h = node(&rows, "W Tests", "H");
    assert_eq!(
        handler_edges(&rows, &t)
            .into_iter()
            .map(|(c, _)| c)
            .collect::<Vec<_>>(),
        vec![h]
    );
    let no_kind = node(&rows, "W Tests", "TNoKind");
    assert!(
        handler_edges(&rows, &no_kind).is_empty(),
        "a routine with no handler attribute is no handler"
    );
    let unbound = node(&rows, "W Tests", "TUnbound");
    let open = handler_edges(&rows, &unbound);
    assert!(
        open.len() == 1 && open[0].1 == "Open",
        "an unbound name keeps an open edge: {open:?}"
    );
}

/// `digest --tests`' coverage reads the same binding: `Pong` (called from the handler `H`) is
/// covered by `T`; `Ping` (called only from `NotAHandler`, no handler) is covered by no test.
///
/// Discrimination (2026-12-19): skipping `SnapshotGraphEdge::TestHandler` in
/// `test_coverage::from_snapshot` again fails it ("Pong is covered through T's handler");
/// dropping the binder's handler-attribute check fails it too (`Ping` covered through
/// `NotAHandler`); each restored, it passes.
#[test]
fn digest_coverage_reads_the_bound_handlers() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let doc: Value = serde_json::from_str(&alsem(
        &ws,
        &[
            "digest",
            "--routine",
            "W Target::Ping",
            "--routine",
            "W Target::Pong",
            "--tests",
            "--format",
            "json",
            "--deterministic",
        ],
    ))
    .unwrap();
    let b = &doc["payload"]["testCoverage"];
    let names = |k: &str| -> Vec<String> {
        b[k].as_array()
            .unwrap_or_else(|| panic!("{k}: {b:#}"))
            .iter()
            .map(|i| i["display"].as_str().unwrap_or("?").to_string())
            .collect()
    };
    assert!(
        names("covered").iter().any(|n| n.contains("Pong")),
        "Pong is covered through T's handler: {b:#}"
    );
    assert!(
        names("uncovered").iter().any(|n| n.contains("Ping")),
        "Ping is reached only from a routine that is no handler: {b:#}"
    );
}
