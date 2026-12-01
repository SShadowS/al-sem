//! ENG-254: `alsem events contract`, one row per (publisher, raise site) of the workspace's
//! publishers (design `/work/.al-sem/engine-notes/eng254/design.md` r1-r3).
//!
//! The fixture is written by the test (no corpus fixture, so no golden family moves). Each
//! routine of `EC Pub` is one case; a row is found by its caller and line. Red proofs: in the
//! ENG-254 notes (`red-proofs.md`), one per guard named in each test's doc.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const APP_JSON: &str = r#"{
    "id": "11111111-0000-0000-0000-000000000254",
    "name": "Events Contract 254",
    "publisher": "PT",
    "version": "1.0.0.0",
    "dependencies": []
}
"#;

const TABLES: &str = r#"
table 50254 "EC Doc"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
        field(3; Status; Option) { OptionMembers = Open,Closed; }
    }
    keys { key(PK; "No.") { } }
}
"#;

const PUB: &str = r#"
codeunit 50254 "EC Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnBeforePost(var Rec: Record "EC Doc"; var IsHandled: Boolean; Amount: Decimal)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnAfterPost(Name: Text)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnNeverRaised()
    begin
    end;

#if CLEAN
    [IntegrationEvent(false, false)]
    procedure OnSplit(A: Integer)
    begin
    end;
#else
    [IntegrationEvent(false, false)]
    procedure OnSplit(A: Integer)
    begin
    end;
#endif

#if CLEAN
    [IntegrationEvent(false, false)]
    procedure OnSplitDiff(A: Integer)
    begin
    end;
#else
    [IntegrationEvent(false, false)]
    procedure OnSplitDiff(B: Integer)
    begin
    end;
#endif

    procedure Post(var Doc: Record "EC Doc")
    var
        IsHandled: Boolean;
    begin
        if Doc."No." = '' then
            exit;
        if Doc.Amount < 0 then
            if Doc.Status = Doc.Status::Closed then
                exit;
        if Doc.Amount > 0 then
            OnBeforePost(Doc, IsHandled, Doc.Amount); // RAISE-POST
        if IsHandled then
            exit;
        case Doc.Status of
            Doc.Status::Open:
                OnAfterPost('open'); // RAISE-CASE
        end;
    end;

    procedure Loop()
    var
        Doc: Record "EC Doc";
        Done: Boolean;
    begin
        repeat
            OnBeforePost(Doc, Done, 1); // RAISE-UNTIL
        until Done;
    end;

    procedure NotTested()
    var
        Doc: Record "EC Doc";
        H: Boolean;
    begin
        OnBeforePost(Doc, H, 2); // RAISE-NOTTESTED
        Message('x');
    end;

    procedure ReadBefore()
    var
        Doc: Record "EC Doc";
        H: Boolean;
    begin
        if H then
            exit;
        OnBeforePost(Doc, H, 5); // RAISE-BEFORE
        Message('x');
    end;

    procedure ExitWith(): Boolean
    var
        Doc: Record "EC Doc";
        H: Boolean;
    begin
        OnBeforePost(Doc, H, 3); // RAISE-EXIT
        exit(H);
    end;

    procedure Unknown()
    var
        Doc: Record "EC Doc";
        H: Boolean;
    begin
        OnBeforePost(Doc, H, 4); // RAISE-UNKNOWN
        if Check(H) then
            Message('x');
    end;

    local procedure Check(B: Boolean): Boolean
    begin
        exit(B);
    end;

    procedure Split()
    begin
        OnSplit(1); // RAISE-SPLIT
        OnSplitDiff(1); // RAISE-SPLITDIFF
    end;

#if CLEAN
    procedure Armed()
    begin
        if 1 = 1 then
            OnAfterPost('a'); // RAISE-ARM-A
    end;
#else
    procedure Armed()
    begin
        if 2 = 2 then
            OnAfterPost('b'); // RAISE-ARM-B
    end;
#endif
}

codeunit 50255 "EC Caller"
{
    procedure Run()
    var
        P: Codeunit "EC Pub";
    begin
        P.OnAfterPost('member'); // RAISE-MEMBER
    end;
}
"#;

fn workspace() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::Builder::new()
        .prefix("alsem-254-")
        .tempdir()
        .expect("scratch ws");
    let root = tmp.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("app.json"), APP_JSON).unwrap();
    std::fs::write(root.join("src/Tables.al"), TABLES).unwrap();
    std::fs::write(root.join("src/Pub.Codeunit.al"), PUB).unwrap();
    (tmp, root)
}

fn contract(ws: &Path, format: &str) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "contract"])
        .arg(ws)
        .args(["--format", format, "--single-app"])
        .env("RUST_LOG", "off")
        .output()
        .expect("alsem runs");
    assert!(
        out.stderr.is_empty() || out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (
        String::from_utf8(out.stdout).unwrap(),
        out.status.code().unwrap_or(-1),
    )
}

/// The 1-based line of the fixture line holding `marker`.
fn line_of(marker: &str) -> u64 {
    let n = PUB
        .lines()
        .position(|l| l.contains(marker))
        .unwrap_or_else(|| panic!("marker {marker}"));
    n as u64 + 1
}

/// The row of the raise on the fixture line holding `marker`.
fn row<'a>(doc: &'a Value, marker: &str) -> &'a Value {
    let line = line_of(marker);
    let rows: Vec<&Value> = doc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["raiseSite"]["anchor"]["line"] == line)
        .collect();
    assert_eq!(rows.len(), 1, "one row at line {line} ({marker}): {doc:#}");
    rows[0]
}

fn param<'a>(r: &'a Value, name: &str) -> &'a Value {
    r["raiseSite"]["parameters"]
        .as_array()
        .unwrap_or_else(|| panic!("parameters known: {r:#}"))
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("parameter {name}: {r:#}"))
}

fn doc() -> Value {
    let (_tmp, ws) = workspace();
    let (out, code) = contract(&ws, "json");
    assert_eq!(code, 0, "{out}");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
}

/// Conditions: the earlier exit (must be false) and the enclosing `if` (must be true), in source
/// order; a nested exit (`if A then if B then exit;`) is not a listed exit but is counted in
/// `otherExitsBefore`, and the listed exit's own `exit` is not counted again.
///
/// Red proofs: the Exit arm dropped from the merge -> the first condition is the `if` (red);
/// `mustBe` of `then` inverted (red); the listed exit's `exit` counted -> otherExitsBefore 2 (red).
#[test]
fn conditions_exits_and_must_be() {
    let d = doc();
    let r = row(&d, "RAISE-POST");
    let conds = r["raiseSite"]["conditions"].as_array().expect("known");
    let got: Vec<(String, String, Value)> = conds
        .iter()
        .map(|c| {
            (
                c["kind"].as_str().unwrap().to_string(),
                c["text"].as_str().unwrap().to_string(),
                c["mustBe"].clone(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("exit".into(), "Doc.\"No.\" = ''".into(), Value::Bool(false)),
            ("then".into(), "Doc.Amount > 0".into(), Value::Bool(true)),
        ],
        "{r:#}"
    );
    assert_eq!(r["raiseSite"]["otherExitsBefore"], 1, "{r:#}");
    assert_eq!(r["publisher"]["event"], "OnBeforePost");
}

/// A case arm carries its values; the `if IsHandled then exit;` before it is a listed exit.
#[test]
fn case_arm_values_and_a_later_exit() {
    let d = doc();
    let r = row(&d, "RAISE-CASE");
    let conds = r["raiseSite"]["conditions"].as_array().expect("known");
    let arm = conds
        .iter()
        .find(|c| c["kind"] == "case-arm")
        .unwrap_or_else(|| panic!("a case arm: {r:#}"));
    assert_eq!(arm["arm"], "Doc.Status::Open", "{r:#}");
    assert_eq!(arm["mustBe"], Value::Null);
    assert!(
        conds
            .iter()
            .any(|c| c["kind"] == "exit" && c["text"] == "IsHandled"),
        "{r:#}"
    );
}

/// `testedAfterCall` for var parameters: a later `if` (true), `until` (true), `exit(H)` (true), no
/// read (false), a read inside a call (`Check(H)`: null). Not set for a by-value parameter.
///
/// Red proofs: `Loop`'s `until` dropped from the lowerer (until: None) -> RAISE-UNTIL false (red);
/// `ExitValue` not set -> RAISE-EXIT false (red); `Unknown` read as not-read -> RAISE-UNKNOWN false
/// (red); reads before the call counted too -> RAISE-BEFORE true (red).
#[test]
fn tested_after_call() {
    let d = doc();
    for (marker, var, want) in [
        ("RAISE-POST", "IsHandled", Value::Bool(true)),
        ("RAISE-UNTIL", "IsHandled", Value::Bool(true)),
        ("RAISE-EXIT", "IsHandled", Value::Bool(true)),
        ("RAISE-NOTTESTED", "IsHandled", Value::Bool(false)),
        // A read BEFORE the call is not a test of what the subscribers set.
        ("RAISE-BEFORE", "IsHandled", Value::Bool(false)),
        ("RAISE-UNKNOWN", "IsHandled", Value::Null),
    ] {
        let r = row(&d, marker);
        let p = param(r, var);
        assert_eq!(p["var"], true);
        assert_eq!(p["testedAfterCall"], want, "{marker}: {r:#}");
    }
    let r = row(&d, "RAISE-POST");
    assert_eq!(param(r, "Amount")["var"], false);
    assert_eq!(param(r, "Amount")["testedAfterCall"], Value::Null);
    assert_eq!(param(r, "IsHandled")["argument"], "IsHandled");
    assert_eq!(param(r, "IsHandled")["argumentKind"], "identifier");
    assert_eq!(param(r, "Rec")["argument"], "Doc");
}

/// A publisher no loaded code raises has one row with no raise site, counted in the summary; a
/// member call (`P.OnAfterPost`) from another object is a raise site.
///
/// Red proof: publishers with no site skipped -> no null row, neverRaised 0 (red).
#[test]
fn never_raised_and_member_raises() {
    let d = doc();
    let never: Vec<&Value> = d["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["raiseSite"].is_null())
        .collect();
    assert_eq!(never.len(), 1, "{d:#}");
    assert_eq!(never[0]["publisher"]["event"], "OnNeverRaised");
    assert_eq!(d["summary"]["neverRaised"], 1);
    let m = row(&d, "RAISE-MEMBER");
    assert_eq!(m["publisher"]["event"], "OnAfterPost");
    assert!(
        m["raiseSite"]["routine"]
            .as_str()
            .unwrap()
            .contains("EC Caller"),
        "{m:#}"
    );
}

/// Engine limits B2: the routine declared in two `#if` arms reads each arm's own conditions; a
/// publisher declared in two arms (one event id) is one publisher with one raise row, and its
/// parameters are known (the arms agree).
///
/// Red proofs: the first row only for every arm -> RAISE-ARM-B's condition reads `1 = 1` (red);
/// publishers keyed by symbol, not event id -> OnSplit's raise row appears twice (red: `row`
/// finds 2).
#[test]
fn if_arms_and_a_split_publisher() {
    let d = doc();
    for (marker, cond) in [("RAISE-ARM-A", "1 = 1"), ("RAISE-ARM-B", "2 = 2")] {
        let r = row(&d, marker);
        let conds = r["raiseSite"]["conditions"].as_array().expect("known");
        assert!(conds.iter().any(|c| c["text"] == cond), "{marker}: {r:#}");
    }
    let s = row(&d, "RAISE-SPLIT");
    assert_eq!(s["publisher"]["event"], "OnSplit");
    assert_eq!(param(s, "A")["argument"], "1");
    assert_eq!(param(s, "A")["argumentKind"], "integer");
    // Arms with different parameters stay two event symbols with ONE event id: still one
    // publisher and one row (`row` asserts one), whose parameters are not guessed from either arm.
    let s = row(&d, "RAISE-SPLITDIFF");
    assert_eq!(s["publisher"]["event"], "OnSplitDiff");
    assert_eq!(
        s["raiseSite"]["parametersUnknown"],
        "publisher declared in two #if arms with different parameters",
        "{s:#}"
    );
}

/// The human form names each publisher once, with "never raised" and the conditions.
#[test]
fn human_form() {
    let (_tmp, ws) = workspace();
    let (out, code) = contract(&ws, "human");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("OnNeverRaised (integration, 0 subscribers): never raised in the loaded code"),
        "{out}"
    );
    assert!(out.contains("when: exit Doc.\"No.\" = '' ("), "{out}");
    assert!(
        out.contains("IsHandled = IsHandled (var, identifier, tested after the call)"),
        "{out}"
    );
    assert_eq!(out.matches("OnSplit (").count(), 1, "{out}");
}
