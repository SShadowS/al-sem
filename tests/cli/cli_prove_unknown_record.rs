//! ENG-1026: `prove writes-table` where a call on the way loses the record it hands over (a `with`, or a
//! body no control tree could be built for): the record may be temporary, so the write is no `yes`, and
//! it rules out `no`. A body whose `#if` arms split a block loses its records only if it may hold a
//! `with`.
//! Breaks: brk b34 (the marks are not set), b35 (a known stored write does not vouch), b36 (a caller's
//! unknown record counts as stored), b37 (the word `with` is not looked for), b38 (every such body
//! loses its records), b39 (the per-site search).

use std::path::Path;
use std::process::Command;

use crate::dep_dispatch_fixture as dd;

/// Every routine twice: called in the workspace (one row per write), or in a dependency (a group row).
const CODE: &str = r#"
table {T} "UR Buf"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit {C} "UR Code"
{
    procedure Insert1(var T: Record "UR Buf" temporary)
    begin
        T.Insert();
    end;

    procedure Split(Q: Integer; var T: Record "UR Buf" temporary)
    begin
#if not CLEAN
        if Q <> 0 then begin
#endif
            Q := 3;
#if not CLEAN
        end;
#endif
        Insert1(T);
    end;

    procedure SplitComment(Q: Integer; var T: Record "UR Buf" temporary)
    begin
        // done With care
#if not CLEAN
        if Q <> 0 then begin
#endif
            Q := 3;
#if not CLEAN
        end;
#endif
        Insert1(T);
    end;

    procedure SplitWith(Q: Integer; var T: Record "UR Buf" temporary)
    var
        Other: Record "UR Buf";
    begin
#if not CLEAN
        if Q <> 0 then begin
#endif
            Q := 3;
#if not CLEAN
        end;
#endif
        with Other do
            Q := K;
        Insert1(T);
    end;

    procedure PlainWith(Q: Integer; var T: Record "UR Buf" temporary)
    var
        Other: Record "UR Buf";
    begin
        with Other do
            Q := K;
        Insert1(T);
    end;

    procedure DirectWith(Q: Integer; var T: Record "UR Buf" temporary)
    var
        Other: Record "UR Buf";
    begin
        with Other do
            Q := K;
        T.Insert();
    end;

    procedure Stores()
    var
        Stored: Record "UR Buf";
    begin
        Stored.Insert();
    end;
}
"#;

const ASKED: &str = r#"
codeunit 50995 "UR Asked"
{
    procedure AskSplit()
    var
        Code: Codeunit "UR Code";
        T: Record "UR Buf" temporary;
    begin
        Code.Split(1, T);
    end;

    procedure AskSplitStored()
    var
        Code: Codeunit "UR Code";
        T: Record "UR Buf";
    begin
        Code.Split(1, T);
    end;

    procedure AskSplitComment()
    var
        Code: Codeunit "UR Code";
        T: Record "UR Buf" temporary;
    begin
        Code.SplitComment(1, T);
    end;

    procedure AskSplitWith()
    var
        Code: Codeunit "UR Code";
        T: Record "UR Buf" temporary;
    begin
        Code.SplitWith(1, T);
    end;

    procedure AskPlainWith()
    var
        Code: Codeunit "UR Code";
        T: Record "UR Buf" temporary;
    begin
        Code.PlainWith(1, T);
    end;

    procedure AskByCaller(var T: Record "UR Buf" temporary)
    var
        Code: Codeunit "UR Code";
    begin
        Code.Insert1(T);
    end;

    procedure AskWithAndStored()
    var
        Code: Codeunit "UR Code";
        T: Record "UR Buf" temporary;
    begin
        Code.PlainWith(1, T);
        Code.Stores();
    end;
}
"#;

fn code(table: u32, codeunit: u32) -> String {
    CODE.replace("{T}", &table.to_string())
        .replace("{C}", &codeunit.to_string())
}

fn result(ws: &Path, routine: &str, more: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", ".", routine, "writes-table:UR Buf"])
        .args(["--format", "json", "--deterministic"])
        .args(more)
        .current_dir(ws)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    doc["payload"]["result"].clone()
}

fn not_known(v: &serde_json::Value) -> bool {
    v["blockedBy"]
        .as_array()
        .is_some_and(|b| b.iter().any(|b| b["kind"] == "record-not-known"))
}

/// The answer of a prove `result`; `record-not-known` for an `unknown` about a write it found on such
/// a record, so a test that wants the write found still sees it.
pub(crate) fn answer_or_not_known(result: &serde_json::Value) -> String {
    let answer = result["answer"].as_str();
    let answer = answer.unwrap_or_else(|| panic!("no answer: {result:#}"));
    match answer == "unknown" && not_known(result) {
        true => "record-not-known".to_string(),
        false => answer.to_string(),
    }
}

const ROWS: [(&str, &str); 6] = [
    ("UR Asked.AskSplit", "no"),
    ("UR Asked.AskSplitStored", "yes"),
    ("UR Asked.AskSplitComment", "unknown"),
    ("UR Asked.AskSplitWith", "unknown"),
    ("UR Asked.AskPlainWith", "unknown"),
    ("UR Asked.AskWithAndStored", "yes"),
];

/// Break: b53 (the group rows of a dependency keep no record's state).
fn judge(ws: &Path, place: &str, wrong: &mut Vec<String>) {
    // Its own caller decides, whichever app writes.
    let v = result(ws, "UR Asked.AskByCaller", &[]);
    let by_caller = v["blockedBy"].as_array().is_some_and(|b| {
        b.iter()
            .any(|b| b["kind"] == "temp-state-depends-on-caller")
    });
    if v["answer"] != "unknown" || !by_caller {
        wrong.push(format!(
            "{place} AskByCaller: {} {}",
            v["answer"], v["blockedBy"]
        ));
    }
    for (routine, want) in ROWS {
        let v = result(ws, routine, &[]);
        if v["answer"] != want || not_known(&v) != (want == "unknown") {
            wrong.push(format!(
                "{place} {routine}, want {want}: {} {}",
                v["answer"], v["blockedBy"]
            ));
        }
    }
}

#[test]
fn a_write_on_a_record_nobody_knows_is_no_yes() {
    let mut wrong = Vec::new();
    let own = tempfile::tempdir().unwrap();
    dd::write_own(own.path(), &format!("{}{ASKED}", code(50990, 50991)));
    judge(own.path(), "own code", &mut wrong);
    // The routine that writes its parameter: its caller's record is not known, so not `yes` either.
    let v = result(own.path(), "UR Code.Insert1", &[]);
    if v["answer"] != "yes" {
        wrong.push(format!("Insert1, which AskSplitStored reaches: {v}"));
    }
    // The search per site says the same.
    for (routine, want) in [
        ("UR Code.DirectWith", "unknown"),
        ("UR Asked.AskWithAndStored", "yes"),
    ] {
        let v = result(own.path(), routine, &["--op", "Insert"]);
        if v["answer"] != want {
            wrong.push(format!("--op Insert {routine}, want {want}: {v}"));
        }
    }
    let dep = tempfile::tempdir().unwrap();
    let outer = "codeunit 10 \"Dep Lib\"\n{\n    procedure Outer()\n    begin\n    end;\n}\n";
    dd::write_own_lib(dep.path(), ASKED, &format!("{}{outer}", code(60, 61)));
    judge(dep.path(), "dependency", &mut wrong);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Nobody measured what a `var` array parameter declared `temporary` does with a stored array, so
/// nothing firm is said about it. The routine's own arrays are as temporary as they say.
/// Breaks: b44 (the caller's array counts as temporary), b45 (the detectors lose the author's word),
/// b46 (an array another build declares otherwise counts as stored).
#[test]
fn a_callers_array_is_not_temporary_by_its_keyword() {
    const ARRAYS: &str = r#"
table 50996 "UR Buf"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50997 "UR Array"
{
    procedure Key(var A: array[2] of Record "UR Buf" temporary)
    begin
        A[1].Insert();
        AfterKey();
    end;

    local procedure AfterKey()
    begin
    end;

    procedure Stored()
    var
        S: array[2] of Record "UR Buf";
    begin
        Key(S);
    end;

    procedure Own()
    var
        T: array[2] of Record "UR Buf" temporary;
    begin
        T[1].Insert();
    end;

    procedure OwnStored()
    var
        S: array[2] of Record "UR Buf";
    begin
        S[1].Insert();
    end;

    procedure ByBuild()
    var
#if CLEAN
        S: array[2] of Record "UR Buf" temporary;
#else
        S: array[2] of Record "UR Buf";
#endif
    begin
        S[1].Insert();
    end;

    procedure ByBuildTurned()
    var
#if CLEAN
        S: array[2] of Record "UR Buf";
#else
        S: array[2] of Record "UR Buf" temporary;
#endif
    begin
        S[1].Insert();
    end;

    procedure ByValue(T: array[2] of Record "UR Buf" temporary)
    begin
        T[1].Insert();
    end;
}
"#;
    let own = tempfile::tempdir().unwrap();
    dd::write_own(own.path(), ARRAYS);
    for (routine, want) in [
        ("Key", "unknown"),
        ("Stored", "unknown"),
        ("Own", "no"),
        ("ByValue", "no"),
        ("OwnStored", "yes"),
        ("ByBuild", "unknown"),
        ("ByBuildTurned", "unknown"),
    ] {
        let v = result(own.path(), &format!("UR Array.{routine}"), &[]);
        assert_eq!(v["answer"], want, "{routine}: {v:#}");
    }
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", ".", "UR Array.AfterKey"])
        .args(["callers-have-pending-writes", "--no-dependents"])
        .args(["--format", "json"])
        .current_dir(own.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["payload"]["result"]["answer"], "unknown", "{doc:#}");
}

/// Each `Root` runs after a call that writes through its parameters: what the call hands over decides.
/// Breaks: b50 (an argument nobody follows counts as stored), b51 (an array parameter is not seen).
#[test]
fn an_argument_nobody_follows_leaves_the_pending_write_open() {
    const CALLS: &str = r#"
table 50996 "UR Buf"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50997 "UR Calls"
{
    local procedure Ins(var T: Record "UR Buf" temporary)
    begin
        T.Insert();
    end;

    local procedure Fill(var A: array[2] of Record "UR Buf" temporary; var B: Record "UR Buf")
    begin
        A[1].Insert();
        B.Insert();
    end;

    local procedure FillArray(var A: array[2] of Record "UR Buf" temporary)
    begin
        A[1].Insert();
    end;

    procedure Element()
    var
        A: array[2] of Record "UR Buf" temporary;
    begin
        Ins(A[1]);
        RootElement();
    end;

    procedure UnderWith()
    var
        T: Record "UR Buf" temporary;
        Other: Record "UR Buf";
    begin
        with Other do
            Ins(T);
        RootWith();
    end;

    procedure ArrayAndBuffer()
    var
        S: array[2] of Record "UR Buf";
        T: Record "UR Buf" temporary;
    begin
        Fill(S, T);
        RootBoth();
    end;

    procedure ArrayAndStored()
    var
        S: array[2] of Record "UR Buf";
        Stored: Record "UR Buf";
    begin
        Fill(S, Stored);
        RootStored();
    end;

    procedure ArrayOnly()
    var
        A: array[2] of Record "UR Buf" temporary;
    begin
        FillArray(A);
        RootArray();
    end;

    procedure Named()
    var
        T: Record "UR Buf" temporary;
    begin
        Ins(T);
        RootNamed();
    end;

    local procedure RootElement() begin end;
    local procedure RootWith() begin end;
    local procedure RootBoth() begin end;
    local procedure RootStored() begin end;
    local procedure RootArray() begin end;
    local procedure RootNamed() begin end;
}
"#;
    let own = tempfile::tempdir().unwrap();
    dd::write_own(own.path(), CALLS);
    let mut wrong = Vec::new();
    for (routine, want) in [
        ("RootElement", "unknown"),
        ("RootWith", "unknown"),
        ("RootBoth", "unknown"),
        ("RootStored", "yes"),
        ("RootArray", "unknown"),
        ("RootNamed", "no"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", ".", &format!("UR Calls.{routine}")])
            .args(["callers-have-pending-writes", "--no-dependents"])
            .args(["--format", "json"])
            .current_dir(own.path())
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let answer = &doc["payload"]["result"]["answer"];
        if answer != want {
            wrong.push(format!("{routine}, want {want}: {answer}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A caller whose own record is not known proves no write of the routine it calls.
#[test]
fn a_callers_unknown_record_is_no_stored_one() {
    let own = tempfile::tempdir().unwrap();
    let asked = ASKED
        .replace("Code.Split(1, T);", "")
        .replace("Code.SplitComment(1, T);", "");
    dd::write_own(own.path(), &format!("{}{asked}", code(50990, 50991)));
    let v = result(own.path(), "UR Code.Insert1", &[]);
    assert_eq!(v["answer"], "unknown", "{v:#}");
}
