//! ENG-679: `query touches --direction up` lists a caller as "does not touch" only when that
//! caller's own `down` answer is `no`. A caller whose cone holds code the engine could not read
//! (lost to a parse error), a call not resolved, an operation on a table not resolved, or a
//! call into dependency code is `unknown`, with the reason `down` gives. Before ENG-679 the
//! up probe read only the per-operation index, so every such caller was a false "does not".

use std::path::Path;
use std::process::Command;

const D_ID: &str = "67967967-0000-4000-8000-000000000679";

/// The dependency (source). `Nop` has no database operation, so `down` answers `no` through it.
/// `Wr` writes a dependency table, `Deep` reaches `Wr` through a call, and `ReadOnly` only
/// reads: each makes the caller's `down` answer not `no` (dependency depth), so `up` must not
/// list those callers as not touching, though no workspace operation is indexed for them.
const D_SRC: &str = r#"table 50001 "D Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

codeunit 50000 "D Mgt"
{
    procedure Nop()
    begin
    end;

    procedure Wr()
    var
        T: Record "D Tab";
    begin
        T.Insert();
    end;

    procedure Deep()
    begin
        Wr();
    end;

    procedure ReadOnly()
    var
        T: Record "D Tab";
    begin
        T.FindFirst();
    end;

    // A read two routines into dependency code: the index follows one routine.
    procedure Hop()
    begin
        ReadOnly();
    end;
}
"#;

const W_SRC: &str = r#"table 50100 "W Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50101 "W Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

codeunit 50110 "W Calls"
{
    // The routine asked about: it does not touch W Tab.
    procedure Leaf()
    var
        L: Record "W Log";
    begin
        L.Insert();
    end;

    // The control: nothing but Leaf. Its down answer is `no`.
    procedure CleanCaller()
    begin
        Leaf();
    end;

    // A call not resolved: the codeunit is not loaded.
    procedure UnresolvedCaller()
    var
        M: Codeunit "No Such Codeunit";
    begin
        Leaf();
        M.Run();
    end;

    // An operation on a table not resolved (a RecordRef opened on a run-time number).
    procedure TableUnknownCaller(No: Integer)
    var
        RR: RecordRef;
    begin
        Leaf();
        RR.Open(No);
        RR.DeleteAll();
    end;

    // A call into dependency code with no database operation there.
    procedure DepCaller()
    var
        D: Codeunit "D Mgt";
    begin
        Leaf();
        D.Nop();
    end;

    // A call into dependency code that writes a dependency table.
    procedure WrCaller()
    var
        D: Codeunit "D Mgt";
    begin
        Leaf();
        D.Wr();
    end;

    // A call into dependency code that reaches a write through another call.
    procedure DeepCaller()
    var
        D: Codeunit "D Mgt";
    begin
        Leaf();
        D.Deep();
    end;

    // A call into dependency code that only reads a dependency table.
    procedure ReadCaller()
    var
        D: Codeunit "D Mgt";
    begin
        Leaf();
        D.ReadOnly();
    end;

    // A call into dependency code that reads a dependency table one routine further in.
    procedure HopCaller()
    var
        D: Codeunit "D Mgt";
    begin
        Leaf();
        D.Hop();
    end;

    // A call into code the parser lost part of.
    procedure LostCaller()
    var
        X: Codeunit "W Lost";
    begin
        Leaf();
        X.Broken();
    end;
}
"#;

/// A codeunit whose file does not parse cleanly (`if then`).
const W_LOST_SRC: &str = r#"codeunit 50111 "W Lost"
{
    procedure Broken()
    begin
        if then;
    end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn workspace(root: &Path) -> std::path::PathBuf {
    write(
        &root.join("d/app.json"),
        &format!(
            r#"{{"id":"{D_ID}","name":"D679","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}}"#
        ),
    );
    write(&root.join("d/src/D.al"), D_SRC);
    let ws = root.join("ws");
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"67967967-0000-4000-8000-000000000680","name":"W679","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{D_ID}","name":"D679","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../d"]}"#,
    );
    write(&ws.join("src/W.al"), W_SRC);
    write(&ws.join("src/WLost.al"), W_LOST_SRC);
    ws
}

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

fn touches(ws: &str, from: &str, direction: &str) -> serde_json::Value {
    touches_on(ws, "W Tab", from, direction)
}

fn touches_on(ws: &str, table: &str, from: &str, direction: &str) -> serde_json::Value {
    alsem(&[
        "query",
        "touches",
        ws,
        "--table",
        table,
        "--from",
        from,
        "--direction",
        direction,
        "--format",
        "json",
    ])["payload"]
        .clone()
}

/// The display names of an `up` list's routines (`r:N` refs joined to `payload.routines`).
fn names(payload: &serde_json::Value, list: &str) -> Vec<String> {
    let mut out: Vec<String> = payload["up"][list]
        .as_array()
        .unwrap_or_else(|| panic!("up.{list}: {payload:#}"))
        .iter()
        .map(|c| {
            let r = c["routine"].as_str().unwrap();
            payload["routines"][r]["display"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    out.sort();
    out
}

#[test]
fn a_caller_is_not_touching_only_when_its_own_down_says_no() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let up = touches(ws, "Codeunit W Calls::Leaf", "up");
    assert_eq!(up["from"]["resolution"], "resolved", "{up:#}");
    assert_eq!(
        names(&up, "notTouching"),
        ["CleanCaller", "DepCaller"],
        "{up:#}"
    );
    assert_eq!(
        names(&up, "unknown"),
        [
            "DeepCaller",
            "HopCaller",
            "LostCaller",
            "ReadCaller",
            "TableUnknownCaller",
            "UnresolvedCaller",
            "WrCaller"
        ],
        "{up:#}"
    );
    // The contract: every caller up lists as not touching is one whose own down says `no`.
    for c in up["up"]["notTouching"].as_array().unwrap() {
        let r = c["routine"].as_str().unwrap();
        let selector = up["routines"][r]["selector"].as_str().unwrap();
        let down = touches(ws, selector, "down");
        assert_eq!(
            down["down"]["absence"]["answer"], "no",
            "{selector}: {down:#}"
        );
    }
    // And each unknown caller's own down is not `no` (the two answers agree both ways).
    for c in up["up"]["unknown"].as_array().unwrap() {
        let r = c["routine"].as_str().unwrap();
        let selector = up["routines"][r]["selector"].as_str().unwrap();
        let down = touches(ws, selector, "down");
        assert_ne!(
            down["down"]["absence"]["answer"], "no",
            "{selector}: {down:#}"
        );
    }
}

/// A read two routines into dependency code (`Hop` calls `ReadOnly`, which reads `D Tab`):
/// the index follows one routine in, so `down` decides it from the dependency routine entered
/// (dependency depth) and says `unknown`; a call into dependency code with no db effect
/// (`DepCaller` -> `Nop`) is `no`. `up`'s own computation of the same fact agrees (the
/// contract in the first test).
#[test]
fn a_read_deeper_in_dependency_code_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let hop = touches_on(ws, "D Tab", "Codeunit W Calls::HopCaller", "down");
    assert_eq!(hop["down"]["touches"], false, "{hop:#}");
    assert_eq!(hop["down"]["absence"]["answer"], "unknown", "{hop:#}");
    let kinds: Vec<&str> = hop["down"]["absence"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["dependency-depth"], "{hop:#}");
    let dep = touches_on(ws, "D Tab", "Codeunit W Calls::DepCaller", "down");
    assert_eq!(dep["down"]["absence"]["answer"], "no", "{dep:#}");
}

/// A workspace of one codeunit whose procedures `C0`..`C69` call each other in a chain (deeper
/// than the unresolved-call search's 64 levels); the last writes `W Log`, and with
/// `unresolved` also runs a codeunit that is not loaded.
fn chain_workspace(root: &Path, unresolved: bool) -> std::path::PathBuf {
    let mut src = String::from(
        "table 50100 \"W Tab\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n\n\
         table 50101 \"W Log\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n\n\
         codeunit 50120 \"W Chain\"\n{\n",
    );
    for i in 0..69 {
        src.push_str(&format!(
            "    procedure C{i}()\n    begin\n        C{}();\n    end;\n\n",
            i + 1
        ));
    }
    src.push_str("    procedure C69()\n    var\n        L: Record \"W Log\";\n");
    if unresolved {
        src.push_str("        M: Codeunit \"No Such Codeunit\";\n");
    }
    src.push_str("    begin\n        L.Insert();\n");
    if unresolved {
        src.push_str("        M.Run();\n");
    }
    src.push_str("    end;\n}\n");
    let ws = root.join("ws");
    write(
        &ws.join("app.json"),
        r#"{"id":"67967967-0000-4000-8000-000000000681","name":"W679C","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}"#,
    );
    write(&ws.join("src/Chain.al"), &src);
    ws
}

/// The unresolved-call search stops at 64 levels. A cone deeper than that whose coverage is
/// complete has no call left unresolved, so `down` says `no` (and `up` agrees); the same chain
/// with a call not resolved below the cut is `unknown`, caught by the cone's coverage.
#[test]
fn a_deep_cone_is_decided_by_its_coverage_not_the_search_cut() {
    let dir = tempfile::tempdir().unwrap();
    let ws = chain_workspace(dir.path(), false);
    let ws = ws.to_str().unwrap();
    let down = touches(ws, "Codeunit W Chain::C0", "down");
    assert_eq!(down["down"]["absence"]["answer"], "no", "{down:#}");
    let up = touches(ws, "Codeunit W Chain::C69", "up");
    assert_eq!(names(&up, "unknown"), Vec::<String>::new(), "{up:#}");
    assert_eq!(up["up"]["callersNotTouching"], 69, "{up:#}");

    let dir = tempfile::tempdir().unwrap();
    let ws = chain_workspace(dir.path(), true);
    let ws = ws.to_str().unwrap();
    let down = touches(ws, "Codeunit W Chain::C0", "down");
    assert_eq!(down["down"]["absence"]["answer"], "unknown", "{down:#}");
    let up = touches(ws, "Codeunit W Chain::C68", "up");
    assert_eq!(up["up"]["callersNotTouching"], 0, "{up:#}");
    assert_eq!(up["up"]["callersUnknown"], 68, "{up:#}");
}
