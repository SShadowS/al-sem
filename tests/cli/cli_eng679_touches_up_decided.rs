//! ENG-679: `query touches --direction up` lists a caller as "does not touch" only when that
//! caller's own `down` answer is `no` (but for the ENG-690 cases, `the_cases_down_still_doubts`). A caller whose cone holds code the engine could not read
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

    // An effect that is not a database operation: no reason to doubt an absence.
    procedure Msg()
    begin
        Message('x');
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

    // A read whose result is used: no implicit error, so no effect but the read.
    procedure ReadUsed()
    var
        T: Record "D Tab";
    begin
        if T.FindFirst() then;
    end;

    // A read two routines into dependency code: the index follows one routine.
    procedure Hop()
    begin
        ReadUsed();
    end;

    // A bulk update no operation fact stands for (ENG-679, sol r2).
    procedure Dt()
    var
        DT: DataTransfer;
    begin
        DT.SetTables(Database::"D Tab", Database::"D Tab");
        DT.CopyFields();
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

    // A call into dependency code whose only effect is a message.
    procedure MsgCaller()
    var
        D: Codeunit "D Mgt";
    begin
        Leaf();
        D.Msg();
    end;

    // A call into code the parser lost part of.
    procedure LostCaller()
    var
        X: Codeunit "W Lost";
    begin
        Leaf();
        X.Broken();
    end;

    // A bulk update in workspace code: it may write W Tab, and no index sees it.
    procedure DtCaller()
    var
        DT: DataTransfer;
    begin
        Leaf();
        DT.SetTables(Database::"W Log", Database::"W Tab");
        DT.CopyFields();
    end;

    // The same in dependency code.
    procedure DepDtCaller()
    var
        D: Codeunit "D Mgt";
    begin
        Leaf();
        D.Dt();
    end;

    // Builtins that hand AL over (a test handler's, a platform event subscriber's): no
    // unmodelled write here; that AL is reached by no edge yet (ENG-691).
    procedure UiCaller(): Decimal
    begin
        Leaf();
        Message('x');
        if Confirm('x') then;
        exit(Round(1.5));
    end;

    // Locks on a known table write nothing: not an unmodelled write.
    procedure LockCaller()
    var
        L: Record "W Log";
    begin
        Leaf();
        L.ReadIsolation(IsolationLevel::UpdLock);
        if L.FindSet(true) then;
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
        [
            "CleanCaller",
            "DepCaller",
            "LockCaller",
            "MsgCaller",
            "UiCaller"
        ],
        "{up:#}"
    );
    assert_eq!(
        names(&up, "unknown"),
        [
            "DeepCaller",
            "DepDtCaller",
            "DtCaller",
            "HopCaller",
            "LostCaller",
            "ReadCaller",
            "TableUnknownCaller",
            "UnresolvedCaller",
            "WrCaller"
        ],
        "{up:#}"
    );
    assert_contract(ws, "W Tab", &up);
}

/// A builtin that may write a table no operation fact stands for (`DataTransfer.CopyFields`),
/// in workspace code and in dependency code: no index sees its write, so neither side says
/// `no`, each with `unmodelled-write` (before, both said a false `no`). Locks on a known table
/// (`ReadIsolation`, `FindSet(true)`) write nothing and are not such a call.
#[test]
fn a_write_no_index_sees_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let up = touches(ws, "Codeunit W Calls::Leaf", "up");
    for c in up["up"]["unknown"].as_array().unwrap() {
        let name = up["routines"][c["routine"].as_str().unwrap()]["display"]
            .as_str()
            .unwrap();
        if matches!(name, "DtCaller" | "DepDtCaller") {
            assert_eq!(
                c["blockedBy"],
                serde_json::json!(["unmodelled-write"]),
                "{name}: {up:#}"
            );
        }
    }
    for caller in ["DtCaller", "DepDtCaller"] {
        let d = touches(ws, &format!("Codeunit W Calls::{caller}"), "down");
        assert_eq!(d["down"]["absence"]["answer"], "unknown", "{caller}: {d:#}");
        assert_eq!(reason_kinds(&d), ["unmodelled-write"], "{caller}: {d:#}");
    }
    for caller in ["LockCaller", "UiCaller"] {
        let d = touches(ws, &format!("Codeunit W Calls::{caller}"), "down");
        assert_eq!(d["down"]["absence"]["answer"], "no", "{caller}: {d:#}");
    }
}

/// The contract: every caller `up` lists as not touching is one whose own `down` does not
/// touch and says `no`, and every caller it lists as unknown is one whose own `down` misses
/// with `unknown` or `beyond`. `down` may still say `unknown` for a not-touching caller only
/// in the cases ENG-690 carries, named here by selector (see `the_cases_down_still_doubts`).
fn assert_contract(ws: &str, table: &str, up: &serde_json::Value) {
    assert_contract_except(ws, table, up, &[]);
}

fn assert_contract_except(ws: &str, table: &str, up: &serde_json::Value, eng690: &[&str]) {
    for (list, want) in [
        ("notTouching", &["no"][..]),
        ("unknown", &["unknown", "beyond"][..]),
    ] {
        for c in up["up"][list].as_array().unwrap() {
            let r = c["routine"].as_str().unwrap();
            let selector = up["routines"][r]["selector"].as_str().unwrap();
            let down = touches_on(ws, table, selector, "down");
            assert_eq!(down["down"]["touches"], false, "{selector}: {down:#}");
            let answer = down["down"]["absence"]["answer"].as_str();
            let want: &[&str] = if list == "notTouching" && eng690.contains(&selector) {
                &["unknown"]
            } else {
                want
            };
            assert!(
                answer.is_some_and(|a| want.contains(&a)),
                "{list} {selector}: {down:#}"
            );
        }
    }
}

/// ENG-690 (filed from ENG-679's review): `down`'s list of calls not resolved is stricter than
/// the cone's coverage for a call after a terminating statement (dead): `up` lists the caller
/// as not touching, which is true; its own `down` still says `unknown` (calls not resolved).
/// The same for a targeted site the list still calls not resolved: a bare `Insert()` inside
/// `with R do` that may bind the table's `#if` procedure `Insert` (a `Direct` / `Maybe` call,
/// which the cone follows; Opus r2). ENG-690's fix flips these rows to `no`. A call the
/// overloads leave ambiguous is NOT such a case: it has no target, so it is a coverage hole and
/// both sides say `unknown`. (The card's last case, a root with no cone or coverage record, has
/// no fixture yet: no shape found; ENG-690 looks again.)
#[test]
fn the_cases_down_still_doubts() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(
        &ws.join("app.json"),
        r#"{"id":"67967967-0000-4000-8000-000000000683","name":"W679X","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}"#,
    );
    write(
        &ws.join("src/X.al"),
        r#"table 50100 "W Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50101 "W Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50691 "X Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure Insert()
    begin
    end;
#endif
}

codeunit 50690 "X Calls"
{
    procedure WithCaller()
    var
        R: Record "X Entry";
    begin
        Leaf();
        with R do
            Insert();
    end;

    procedure Leaf()
    var
        L: Record "W Log";
    begin
        L.Insert();
    end;

    procedure AmbCaller()
    begin
        Leaf();
        Amb(1);
    end;

    local procedure Amb(X: Integer)
    begin
    end;

    local procedure Amb(X: Decimal)
    begin
    end;

    procedure DeadCaller()
    var
        M: Codeunit "No Such Codeunit";
    begin
        Leaf();
        Error('x');
        M.Run();
    end;
}
"#,
    );
    let ws = ws.to_str().unwrap();
    let up = touches(ws, "Codeunit X Calls::Leaf", "up");
    assert_eq!(names(&up, "unknown"), ["AmbCaller"], "{up:#}");
    assert_eq!(
        names(&up, "notTouching"),
        ["DeadCaller", "WithCaller"],
        "{up:#}"
    );
    for caller in ["AmbCaller", "DeadCaller", "WithCaller"] {
        let d = touches(ws, &format!("Codeunit X Calls::{caller}"), "down");
        assert_eq!(d["down"]["absence"]["answer"], "unknown", "{caller}: {d:#}");
        assert_eq!(reason_kinds(&d), ["calls-not-resolved"], "{caller}: {d:#}");
    }
    assert_contract_except(
        ws,
        "W Tab",
        &up,
        &[
            "Codeunit \"X Calls\"::DeadCaller",
            "Codeunit \"X Calls\"::WithCaller",
        ],
    );
}

/// The reason kinds of a `down` miss.
fn reason_kinds(down: &serde_json::Value) -> Vec<String> {
    down["down"]["absence"]["reasons"]
        .as_array()
        .unwrap_or_else(|| panic!("{down:#}"))
        .iter()
        .map(|r| r["kind"].as_str().unwrap().to_string())
        .collect()
}

/// A read two routines into dependency code whose result is used (`Hop` calls `ReadUsed`,
/// `if T.FindFirst() then;`): the index follows one routine in, and the read is the call's only
/// effect, so no dependency crossing was counted and `down` said a false `no` (before ENG-679).
/// It is `unknown` (dependency depth). A call into dependency code whose only effect is a
/// message (`MsgCaller` -> `Msg`) touches no table: `down` is `no`, and `up` agrees (first test).
#[test]
fn a_read_deeper_in_dependency_code_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let hop = touches_on(ws, "D Tab", "Codeunit W Calls::HopCaller", "down");
    assert_eq!(hop["down"]["touches"], false, "{hop:#}");
    assert_eq!(hop["down"]["absence"]["answer"], "unknown", "{hop:#}");
    assert_eq!(reason_kinds(&hop), ["dependency-depth"], "{hop:#}");
    for caller in ["DepCaller", "MsgCaller"] {
        let d = touches_on(ws, "D Tab", &format!("Codeunit W Calls::{caller}"), "down");
        assert_eq!(d["down"]["absence"]["answer"], "no", "{caller}: {d:#}");
    }
    let up = touches_on(ws, "D Tab", "Codeunit W Calls::Leaf", "up");
    assert_contract(ws, "D Tab", &up);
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
    // The cut search finds no call past 64 levels; the coverage does, and the cut stays a
    // reason while coverage is incomplete.
    assert_eq!(
        reason_kinds(&down),
        ["search-cut-short", "coverage-incomplete"],
        "{down:#}"
    );
    let up = touches(ws, "Codeunit W Chain::C68", "up");
    assert_eq!(up["up"]["callersNotTouching"], 0, "{up:#}");
    assert_eq!(up["up"]["callersUnknown"], 68, "{up:#}");
}

/// A `Record.Insert()` that may bind a table procedure under `#if` or the platform insert
/// (`Maybe`, ENG-173/651): the capability cone does not follow the procedure, so the call is a
/// coverage hole (ENG-679), not a complete cone. Before, `up` listed the caller as not touching
/// an unrelated table while its own `down` was `unknown` (the call listed not resolved).
#[test]
fn a_call_that_may_bind_a_table_procedure_is_no_complete_cone() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    write(
        &ws.join("app.json"),
        r#"{"id":"67967967-0000-4000-8000-000000000682","name":"W679M","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}"#,
    );
    write(
        &ws.join("src/M.al"),
        r#"table 50100 "W Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50101 "W Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50651 "CP Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure Insert()
    var
        L: Record "W Log";
    begin
        L.Insert();
    end;
#endif
}

codeunit 50652 "CP Mgt"
{
    procedure Leaf()
    var
        L: Record "W Log";
    begin
        L.Insert();
    end;

    procedure MemberAny()
    var
        R: Record "CP Entry";
    begin
        Leaf();
        R.Insert();
    end;
}
"#,
    );
    let ws = ws.to_str().unwrap();
    let up = touches(ws, "Codeunit CP Mgt::Leaf", "up");
    assert_eq!(names(&up, "unknown"), ["MemberAny"], "{up:#}");
    assert_eq!(
        up["up"]["unknown"][0]["blockedBy"],
        serde_json::json!(["coverage-incomplete"]),
        "{up:#}"
    );
    assert_contract(ws, "W Tab", &up);
}
