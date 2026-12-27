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

    [IntegrationEvent(true, false)]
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

#if CLEAN
    [IntegrationEvent(false, false)]
    procedure OnCountArms(A: Integer)
    begin
    end;
#else
    [IntegrationEvent(false, false)]
    procedure OnCountArms(A: Integer; B: Integer)
    begin
    end;
#endif

#if CLEAN
    [IntegrationEvent(false, false)]
    procedure OnVarArms(A: Boolean)
    begin
    end;
#else
    [IntegrationEvent(false, false)]
    procedure OnVarArms(var A: Boolean)
    begin
    end;
#endif

#if CLEAN
    procedure CountArms()
    begin
        OnCountArms(1); // RAISE-COUNT-ONE
    end;
#else
    procedure CountArms()
    begin
        OnCountArms(1, 2); // RAISE-COUNT-TWO
    end;
#endif

    procedure VarArms()
    var
        H: Boolean;
    begin
        OnVarArms(H); // RAISE-VARARMS
    end;

    procedure ReadsInUnknown()
    var
        Doc: Record "EC Doc";
        H: Boolean;
        Skip: Boolean;
    begin
        OnBeforePost(Doc, H, 6); // RAISE-XOR
        if H xor Skip then
            exit;
    end;

    procedure ReadsInCallArg()
    var
        Doc: Record "EC Doc";
        H: Boolean;
    begin
        OnBeforePost(Doc, H, 7); // RAISE-NOTARG
        if Check(not H) then
            Message('x');
    end;

    procedure OtherInUnknown()
    var
        Doc: Record "EC Doc";
        H: Boolean;
        Skip: Boolean;
        Other: Boolean;
    begin
        OnBeforePost(Doc, H, 8); // RAISE-OTHER
        if Other xor Skip then
            exit;
    end;

    procedure QuotedActual()
    var
        Doc: Record "EC Doc";
        "Is-Handled": Boolean;
        "Is Handled": Boolean;
    begin
        OnBeforePost(Doc, "Is-Handled", 9); // RAISE-QUNKNOWN
        if Check("Is-Handled") then
            Message('x');
        OnBeforePost(Doc, "Is Handled", 10); // RAISE-QDIRECT
        if "Is Handled" then
            exit;
    end;

    procedure ElseArm(var Doc: Record "EC Doc")
    begin
        if Doc.Amount > 0 then
            Message('x')
        else
            OnAfterPost('else'); // RAISE-ELSE
    end;

    procedure CaseElse(var Doc: Record "EC Doc")
    begin
        case Doc.Status of
            Doc.Status::Open:
                Message('x');
            else
                OnAfterPost('case-else'); // RAISE-CASEELSE
        end;
    end;

    procedure WhileAround()
    var
        Doc: Record "EC Doc";
        H: Boolean;
        I: Integer;
    begin
        for I := 1 to 3 do
            if I = 2 then
                break;
        while not H do begin
            if I > 5 then
                continue;
            OnBeforePost(Doc, H, 11); // RAISE-WHILE
        end;
    end;

    procedure Arguments(var Doc: Record "EC Doc")
    begin
        OnAfterPost(Doc."No."); // RAISE-FIELD
        OnSplit(Doc.Status::Open); // RAISE-ENUMARG
    end;

    procedure ByValue(N: Text)
    begin
        OnAfterPost(N); // RAISE-BYVAL
    end;
}

interface "EC IFace"
{
    procedure OnIface(A: Integer);
}

// alc 18.0.41 compiles a publisher that implements an interface method (ENG-254 notes, alc-iface).
codeunit 50257 "EC Impl" implements "EC IFace"
{
    [IntegrationEvent(false, false)]
    procedure OnIface(A: Integer)
    begin
    end;
}

codeunit 50255 "EC Caller"
{
    procedure Run()
    var
        P: Codeunit "EC Pub";
    begin
        P.OnAfterPost('member'); // RAISE-MEMBER
    end;

    procedure UseIface(I: Interface "EC IFace")
    begin
        I.OnIface(1); // RAISE-IFACE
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
    run(ws, &["--format", format, "--single-app"])
}

/// `alsem events contract <ws> <args>`: (stdout, exit code).
fn run(ws: &Path, args: &[&str]) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "contract"])
        .arg(ws)
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("alsem runs");
    assert!(
        out.stderr.is_empty() || out.status.success() || out.status.code() == Some(2),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (
        String::from_utf8(out.stdout).unwrap(),
        out.status.code().unwrap_or(-1),
    )
}

fn json_of(ws: &Path, args: &[&str]) -> Value {
    let (out, code) = run(ws, args);
    assert_eq!(code, 0, "{out}");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
}

const DEP_GUID: &str = "22222222-0000-0000-0000-000000000254";

/// The fixture plus a dependency `EC Dep` (source embedded in its `.app`) whose public event
/// `OnDepEvent` the workspace raises once.
fn workspace_with_dep() -> (tempfile::TempDir, PathBuf) {
    let (tmp, root) = workspace();
    let app = format!(
        r#"{{
    "id": "11111111-0000-0000-0000-000000000254",
    "name": "Events Contract 254",
    "publisher": "PT",
    "version": "1.0.0.0",
    "dependencies": [
        {{ "id": "{DEP_GUID}", "name": "EC Dep", "publisher": "probe", "version": "1.0.0.0" }}
    ]
}}
"#
    );
    std::fs::write(root.join("app.json"), app).unwrap();
    std::fs::write(
        root.join("src/DepCaller.Codeunit.al"),
        r#"
codeunit 50256 "EC Dep Caller"
{
    procedure RaiseDep()
    var
        D: Codeunit "EC Dep";
    begin
        D.OnDepEvent(1);
    end;
}
"#,
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"EC Dep","Publisher":"probe","Version":"1.0.0.0","Codeunits":[{{"Id":50300,"Name":"EC Dep","Methods":[]}}],"Tables":[]}}"#
    );
    crate::symbol_app::write_source_app(
        &root.join(".alpackages/probe_EC Dep_1.0.0.0.app"),
        DEP_GUID,
        "EC Dep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Dep.Codeunit.al",
            r#"
codeunit 50300 "EC Dep"
{
    [IntegrationEvent(false, false)]
    procedure OnDepEvent(A: Integer)
    begin
    end;
}
"#,
        )],
        "",
    );
    (tmp, root)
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

/// The whole JSON (schema `al-sem.events-contract/1`: key set, order, values) and human output of
/// the fixture, byte for byte: `tests/cli-c-events-goldens/events-contract.{json,human.txt}`,
/// Rust-owned; refresh with `scripts/check-goldens --regen` and READ the diff.
#[test]
fn json_and_human_goldens() {
    let (_tmp, ws) = workspace();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/cli-c-events-goldens");
    for (format, name) in [
        ("json", "events-contract.json"),
        ("human", "events-contract.human.txt"),
    ] {
        let (out, code) = contract(&ws, format);
        assert_eq!(code, 0, "{out}");
        let got = out.replace(&ws.display().to_string(), "<ws>");
        check_golden(&dir.join(name), &got);
    }
}

/// Compare `got` with the committed golden, or (regen) write it through `write_golden`, the one
/// atomic writer (`regen_atomic_writes`). Kept apart from the scratch workspace's writes.
fn check_golden(golden: &Path, got: &str) {
    if crate::regen::regen_mode() {
        crate::regen::write_golden(golden, got)
            .unwrap_or_else(|e| panic!("regen write {}: {e}", golden.display()));
        return;
    }
    let want = std::fs::read_to_string(golden).unwrap_or_else(|e| {
        panic!(
            "read {}: {e} (mint it with REGEN_TEMP_GOLDENS=1)",
            golden.display()
        )
    });
    assert_eq!(
        got,
        want,
        "{} drifted; regen and read the diff",
        golden.display()
    );
}

/// `--event` keeps the named publishers (by name, any case, or by event id); a name that matches
/// no workspace publisher is a diagnostic and exit code 2.
///
/// Red proofs: the filter ignored (every publisher kept) -> rows of other events (red); the exit
/// code left 0 -> `code == 2` fails (red).
#[test]
fn event_filter_and_exit_code() {
    let (_tmp, ws) = workspace();
    let by_name = json_of(
        &ws,
        &["--format", "json", "--single-app", "--event", "onsplit"],
    );
    let rows = by_name["rows"].as_array().expect("rows");
    assert!(!rows.is_empty(), "{by_name:#}");
    assert!(
        rows.iter().all(|r| r["publisher"]["event"] == "OnSplit"),
        "{by_name:#}"
    );
    let id = rows[0]["publisher"]["eventId"]
        .as_str()
        .unwrap()
        .to_string();
    let by_id = json_of(&ws, &["--format", "json", "--single-app", "--event", &id]);
    assert_eq!(by_id["rows"], by_name["rows"]);
    let (out, code) = run(
        &ws,
        &["--format", "json", "--single-app", "--event", "Nope"],
    );
    assert_eq!(code, 2, "{out}");
    let doc: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(
        doc["diagnostics"],
        serde_json::json!(["no workspace event 'Nope'"])
    );
    // r2 P3-6: one name that matched beside one that did not is still exit 2, with the rows.
    let (out, code) = run(
        &ws,
        &[
            "--format",
            "json",
            "--single-app",
            "--event",
            "OnSplit",
            "--event",
            "Nope",
        ],
    );
    assert_eq!(code, 2, "{out}");
    let mixed: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!(mixed["rows"], by_name["rows"]);
}

/// The default (cross-app) mode gives the same rows as `--single-app` (dependency code cannot call
/// a workspace publisher), and names the dependency event the workspace raises in the summary,
/// with its workspace raise sites; `--single-app` cannot resolve it.
///
/// Red proof: a dependency event's workspace raises not counted -> `dependencyEventsRaised`
/// empty (red).
#[test]
fn default_mode_and_a_dependency_event() {
    let (_tmp, ws) = workspace_with_dep();
    let cross = json_of(&ws, &["--format", "json"]);
    let single = json_of(&ws, &["--format", "json", "--single-app"]);
    assert_eq!(cross["rows"], single["rows"], "the same rows in both modes");
    assert_eq!(
        cross["summary"]["dependencyEventsRaised"],
        serde_json::json!([{
            "event": "OnDepEvent",
            "publisher": "Codeunit \"EC Dep\" (50300)::OnDepEvent",
            "workspaceRaiseSites": 1,
            "note": "its other raise sites are not loaded",
        }]),
        "{:#}",
        cross["summary"]
    );
    assert_eq!(
        single["summary"]["dependencyEventsRaised"],
        serde_json::json!([]),
        "{:#}",
        single["summary"]
    );
}

/// The kinds around a raise and `mustBe`: an `else` branch must be false, a `case else` and a loop
/// condition carry none; a `while` around the call is a condition, and its test of the actual
/// after the call counts. `break`/`continue` count as earlier exits only inside a loop that
/// encloses the call. An unconditional raise has `conditions: []`, not null.
///
/// Red proofs: `else` mapped to true (red); the enclosing-loop rule dropped (every `break`
/// counted) -> RAISE-WHILE otherExitsBefore 2 (red); the `while` around the call not read ->
/// RAISE-WHILE testedAfterCall false (red).
#[test]
fn else_case_else_and_loops() {
    let d = doc();
    let conds = |marker: &str| -> Vec<Value> {
        let r = row(&d, marker);
        r["raiseSite"]["conditions"]
            .as_array()
            .unwrap_or_else(|| panic!("known conditions: {r:#}"))
            .clone()
    };
    let e = conds("RAISE-ELSE");
    assert_eq!(e.len(), 1, "{e:#?}");
    assert_eq!(e[0]["kind"], "else", "{e:#?}");
    assert_eq!(e[0]["mustBe"], false, "{e:#?}");
    let ce = conds("RAISE-CASEELSE");
    assert_eq!(ce.len(), 1, "{ce:#?}");
    assert_eq!(ce[0]["kind"], "case-else", "{ce:#?}");
    assert_eq!(ce[0]["mustBe"], Value::Null, "{ce:#?}");
    let w = row(&d, "RAISE-WHILE");
    let wc = conds("RAISE-WHILE");
    assert!(
        wc.iter().any(|c| c["text"] == "not H"
            && c["kind"] == "loop-entry"
            && c["construct"] == "while"
            && c["mustBe"] == Value::Null),
        "the while's condition, no mustBe: {w:#}"
    );
    // The `continue` in the enclosing while counts; the `break` of the earlier `for` does not.
    assert_eq!(w["raiseSite"]["otherExitsBefore"], 1, "{w:#}");
    assert_eq!(param(w, "IsHandled")["testedAfterCall"], true, "{w:#}");
    let u = conds("RAISE-NOTTESTED");
    assert!(u.is_empty(), "an unconditional raise: {u:#?}");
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
/// read (false), a read inside a call (`Check(H)`: null). Not set for a by-value parameter. Also
/// `callerParameter`/`callerParameterVar` and the publisher's attribute flags.
///
/// Red proofs: `Loop`'s `until` dropped from the lowerer (until: None) -> RAISE-UNTIL false (red);
/// `ExitValue` not set -> RAISE-EXIT false (red); `Unknown` read as not-read -> RAISE-UNKNOWN false
/// (red); reads before the call counted too -> RAISE-BEFORE true (red); `text_names` splitting only
/// on non-space punctuation (the r1 code) -> RAISE-XOR false (red); every unknown read kept as
/// Maybe -> RAISE-OTHER null (red); the caller-parameter match never made -> `Rec`
/// callerParameter false (red); the attribute argument index swapped -> OnAfterPost includeSender
/// false (red).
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
        // r1 P1-2: an unknown expression that names the actual next to a keyword or inside a call's
        // argument, or as a quoted name with `-`, is null; one that names another variable is false.
        ("RAISE-XOR", "IsHandled", Value::Null),
        ("RAISE-NOTARG", "IsHandled", Value::Null),
        ("RAISE-QUNKNOWN", "IsHandled", Value::Null),
        ("RAISE-OTHER", "IsHandled", Value::Bool(false)),
        // A quoted actual tested directly.
        ("RAISE-QDIRECT", "IsHandled", Value::Bool(true)),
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
    // Design R1: `Doc` is `Post`'s own `var` parameter; `IsHandled` is a local.
    assert_eq!(param(r, "Rec")["callerParameter"], true, "{r:#}");
    assert_eq!(param(r, "Rec")["callerParameterVar"], true, "{r:#}");
    assert_eq!(param(r, "IsHandled")["callerParameter"], false, "{r:#}");
    assert_eq!(param(r, "IsHandled")["callerParameterVar"], Value::Null);
    let b = row(&d, "RAISE-BYVAL");
    assert_eq!(param(b, "Name")["callerParameter"], true, "{b:#}");
    assert_eq!(param(b, "Name")["callerParameterVar"], false, "{b:#}");
    // The event attribute's arguments, per publisher.
    assert_eq!(r["publisher"]["includeSender"], false);
    assert_eq!(r["publisher"]["globalVarAccess"], false);
    let a = row(&d, "RAISE-CASE");
    assert_eq!(a["publisher"]["includeSender"], true, "{a:#}");
    assert_eq!(a["publisher"]["globalVarAccess"], false, "{a:#}");
    assert_eq!(
        r["raiseSite"]["app"],
        "11111111-0000-0000-0000-000000000254"
    );
    // A field and an enum value as arguments keep their own kinds.
    let f = row(&d, "RAISE-FIELD");
    assert_eq!(param(f, "Name")["argument"], "Doc.\"No.\"");
    assert_eq!(
        param(f, "Name")["argumentKind"],
        "member_expression",
        "{f:#}"
    );
    let en = row(&d, "RAISE-ENUMARG");
    assert_eq!(param(en, "A")["argument"], "Doc.Status::Open");
    assert_eq!(
        param(en, "A")["argumentKind"],
        "qualified_enum_value",
        "{en:#}"
    );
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
/// finds 2); the arms taken from the first symbol's routine id only (the r1 code) -> RAISE-COUNT-TWO
/// "no publisher declaration takes this many arguments" (red); ambiguous calls not read ->
/// RAISE-VARARMS has no row and OnVarArms reads "never raised" (red).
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
        "two declarations of the publisher (#if arms or overloads) take these arguments with different parameters",
        "{s:#}"
    );
    // r1 P1-1: arms that differ in COUNT or `var` have two routine ids under one event id. Each
    // call is matched to the arm with its argument count; arms of one count that differ in `var`
    // leave the parameters unknown. One publisher row each.
    let one = row(&d, "RAISE-COUNT-ONE");
    let two = row(&d, "RAISE-COUNT-TWO");
    let names = |r: &Value| -> Vec<String> {
        r["raiseSite"]["parameters"]
            .as_array()
            .unwrap_or_else(|| panic!("known parameters: {r:#}"))
            .iter()
            .map(|p| p["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names(one), ["A"], "{one:#}");
    assert_eq!(names(two), ["A", "B"], "{two:#}");
    assert_eq!(param(two, "B")["argument"], "2");
    assert_ne!(
        one["raiseSite"]["publisherArmLine"], two["raiseSite"]["publisherArmLine"],
        "each call names its own arm"
    );
    // Arms of ONE arity that differ in `var` are an overload the resolver cannot bind: the raise is
    // a row (r1 P2-3: not "never raised"), marked, with its parameters unknown.
    let v = row(&d, "RAISE-VARARMS");
    assert_eq!(v["raiseSite"]["resolution"], "ambiguous-overload", "{v:#}");
    assert_eq!(
        v["raiseSite"]["parametersUnknown"],
        "an ambiguous call: the resolver could not bind it to one declaration",
        "{v:#}"
    );
    assert_eq!(one["raiseSite"]["resolution"], "exact");
    // r2 P3-3: the block of declarations with different signatures is named without one's.
    assert!(
        one["publisher"]["routine"]
            .as_str()
            .unwrap()
            .ends_with("::OnCountArms"),
        "{one:#}"
    );
    // r2 P2-2: a publisher that implements an interface method, reached by a dispatch through the
    // interface: a row marked `interface-dispatch`, parameters not guessed.
    let i = row(&d, "RAISE-IFACE");
    assert_eq!(i["publisher"]["event"], "OnIface", "{i:#}");
    assert_eq!(i["raiseSite"]["resolution"], "interface-dispatch", "{i:#}");
    assert_eq!(
        i["raiseSite"]["parametersUnknown"],
        "an interface dispatch: this publisher is one of its implementations",
        "{i:#}"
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
    assert!(
        out.contains("when: not (if Doc.\"No.\" = '' then exit) ("),
        "{out}"
    );
    assert!(
        out.contains("IsHandled = IsHandled (var, identifier, tested after the call)"),
        "{out}"
    );
    assert_eq!(out.matches("OnSplit (").count(), 1, "{out}");
}

const UNDECIDED: &str = r#"
tableextension 50100 "Row Ext" extends "Dep Row"
{
    [IntegrationEvent(false, false)]
    procedure OnExtBare()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnExtMember()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnOfRecord()
    begin
    end;
}
page 50101 "Card"
{
    SourceTable = "Dep Row";

    trigger OnOpenPage()
    var
        R: Record "Dep Row";
        C: Codeunit "Dep Cu";
    begin
        OnCard(1);
        OnExtBare();
        Rec.OnExtMember();
        R.OnOfRecord();
        C.OnSameName();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnCard(A: Integer)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnNobody()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnInBase()
    begin
    end;
}
pageextension 50106 "Card A" extends "Card"
{
    [IntegrationEvent(false, false)]
    procedure OnInA()
    begin
    end;
}
pageextension 50107 "Card B" extends "Card"
{
    trigger OnClosePage()
    begin
        OnInA();
        OnInBase();
    end;
}
report 50102 "Rep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(D; "Dep Row")
        {
            trigger OnAfterGetRecord()
            begin
                OnRow();
            end;
        }
    }

    [IntegrationEvent(false, false)]
    local procedure OnRow()
    begin
    end;
}
codeunit 50103 "Same Names"
{
    [IntegrationEvent(false, false)]
    procedure OnSameName()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnRow()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnInWith()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnExtMember()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnOfPage(A: Integer)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnStep()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure Update(A: Boolean)
    begin
    end;
}
pageextension 50108 "Dep Page Ext" extends "Dep Page"
{
    [IntegrationEvent(false, false)]
    procedure OnOfPage(A: Integer)
    begin
    end;

    // "Dep Page" has an OnTwice(Text).
    [IntegrationEvent(false, false)]
    procedure OnTwice(A: Integer)
    begin
    end;

    // "Dep Page" has an OnFound(Integer).
    [IntegrationEvent(false, false)]
    procedure OnFound(A: Integer; B: Integer)
    begin
    end;
}
// The report has the page's name.
reportextension 50109 "Dep Rep Ext" extends "Dep Page"
{
    [IntegrationEvent(false, false)]
    procedure OnOfReport()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnOfPage(A: Integer)
    begin
    end;
}
page 50110 "Other"
{
    SourceTable = "Own Row";

    trigger OnOpenPage()
    begin
        Rec.K := 1;
        CurrPage.Update(true);
    end;

    [IntegrationEvent(false, false)]
    procedure OnInBase()
    begin
    end;
}
pageextension 50111 "Other Ext" extends "Other"
{
    [IntegrationEvent(false, false)]
    procedure OnInA()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnOfPage(A: Integer)
    begin
    end;
}
interface "My Step" extends "Dep Step"
{
    procedure Mine();
}
codeunit 50112 "Stepper" implements "My Step"
{
    [IntegrationEvent(false, false)]
    procedure OnStep()
    begin
    end;

    procedure Mine()
    begin
    end;
}
table 50104 "Own Row"
{
    fields { field(1; K; Integer) { } }

    [IntegrationEvent(false, false)]
    procedure OnCard()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnExtBare()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnOfRecord()
    begin
    end;
}
codeunit 50105 "Withs"
{
    procedure Go()
    var
        S: Codeunit "Same Names";
        P: Page "Dep Page";
        R: Report "Dep Page";
        I: Interface "Dep Step";
    begin
        with S do
            OnInWith();
        P.OnOfPage(1);
        P.OnTwice(1);
        R.OnOfReport();
        I.OnStep();
        P.OnFound(
#if CLEAN
            1);
#else
            2);
#endif
#if CLEAN
        OnArmA(1,
#else
        OnArmB(1,
#endif
            2);
        OnRow(
#if CLEAN
            1);
#else
            2);
#endif
    end;

    [IntegrationEvent(false, false)]
    local procedure OnRow(A: Integer)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnArmA(A: Integer; B: Integer)
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnArmB(A: Integer; B: Integer)
    begin
    end;
}
"#;

/// ENG-1014: a call al-sem can't decide, for the app of the record it may belong to isn't loaded, may
/// raise the event it names: a row like an ambiguous call's, never "never raised". Only an event the
/// call can reach gets it. With the app loaded each call is a raise. (`with` stays undecided while the
/// System package isn't loaded, and a call whose name an `#if` chooses always is.) The same goes for a
/// call on a page or report of that app, to an event of the project's own extension of it.
///
/// Red proofs (2026-12-26), each with its rule of `UndecidedCalls` broken. A row is lost: `Card.OnCard` and
/// `Rep.OnRow` (own object), `OnExtBare` (the record's table), `OnInA` and `OnInBase` (extensions), `OnInWith`
/// (`with`), `OnArmA` and `OnArmB` (`#if`). A row is invented: `Own Row.OnCard` (number of arguments),
/// `Same Names.OnRow` (what a bare call can name; which routines the arms name), `.OnExtMember` (`Rec`),
/// `.OnSameName` (an undecided call only), `Own Row.OnOfRecord` (the record's table), `.OnExtBare` (`local`).
///
/// Red proofs (2026-12-27). A row is lost: `OnOfPage`, `OnTwice`, `OnFound` and `OnOfReport` (calls on the app's
/// page or report), `Stepper.OnStep` (an interface nobody implements). A row is invented: `Same Names.Update`
/// (the triggers of `CurrPage.Update(true)`), `Same Names.OnStep` (implements nothing), `Other.OnInBase` and
/// `Other Ext.OnInA` (extends another page), `Other Ext.OnOfPage` (the page's name), `Dep Rep Ext.OnOfPage` (its
/// kind), and with the app loaded `OnFound` (a call to the page's own procedure).
#[test]
fn a_call_that_could_not_be_decided_may_raise_the_event() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        APP_JSON.replace(
            "\"dependencies\": []",
            &format!(
                "\"dependencies\": [{{ \"id\": \"{DEP_GUID}\", \"name\": \"EC Dep\", \"publisher\": \"probe\", \"version\": \"1.0.0.0\" }}]"
            ),
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/U.al"), UNDECIDED).unwrap();
    // `<object>.<event> <resolution>` of each publisher's rows, sorted; `never` without a raise.
    let answers = |args: &[&str]| -> (Vec<String>, Value) {
        let d = json_of(ws, args);
        let mut rows: Vec<String> = d["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let publisher = r["publisher"]["routine"].as_str().unwrap();
                let object = publisher.split("::").next().unwrap().replace('"', "");
                let how = r["raiseSite"]["resolution"].as_str().unwrap_or("never");
                format!(
                    "{object}.{} {how}",
                    r["publisher"]["event"].as_str().unwrap()
                )
            })
            .collect();
        rows.sort();
        (rows, d)
    };

    let never = [
        "Codeunit Same Names.OnExtMember never",
        "Codeunit Same Names.OnOfPage never",
        "Codeunit Same Names.OnRow never",
        "Codeunit Same Names.OnSameName never",
        "Codeunit Same Names.OnStep never",
        "Codeunit Same Names.Update never",
        "Page Card.OnNobody never",
        "Page Other.OnInBase never",
        "PageExtension Other Ext.OnInA never",
        "PageExtension Other Ext.OnOfPage never",
        "ReportExtension Dep Rep Ext.OnOfPage never",
        "Table Own Row.OnCard never",
        "Table Own Row.OnExtBare never",
        "Table Own Row.OnOfRecord never",
    ];
    let always = [
        "Codeunit Same Names.OnInWith binding-undecided",
        "Codeunit Withs.OnArmA binding-undecided",
        "Codeunit Withs.OnArmB binding-undecided",
        "Codeunit Withs.OnRow exact",
        // Two overloads in two apps: the types of the arguments do not decide yet.
        "PageExtension Dep Page Ext.OnTwice binding-undecided",
    ];
    let called = [
        "Page Card.OnCard",
        "Page Card.OnInBase",
        "PageExtension Card A.OnInA",
        "PageExtension Dep Page Ext.OnOfPage",
        "Report Rep.OnRow",
        "ReportExtension Dep Rep Ext.OnOfReport",
        "TableExtension Row Ext.OnExtBare",
        "TableExtension Row Ext.OnExtMember",
        "TableExtension Row Ext.OnOfRecord",
    ];
    let want = |resolution: &str, step: &str, found: &str| {
        let mut want: Vec<String> = (never.iter().chain(&always))
            .map(ToString::to_string)
            .collect();
        want.extend(called.iter().map(|c| format!("{c} {resolution}")));
        want.push(format!("Codeunit Stepper.OnStep {step}"));
        want.push(format!("PageExtension Dep Page Ext.OnFound {found}"));
        want.sort();
        want
    };
    let modes = [
        &["--format", "json"][..],
        &["--format", "json", "--single-app"],
    ];
    for args in modes {
        let (rows, d) = answers(args);
        let may = "binding-undecided";
        assert_eq!(rows, want(may, may, may), "{args:?}");
        assert_eq!(d["summary"]["neverRaised"], 14, "{args:?}");
        assert_eq!(d["summary"]["mayRaiseSites"], 15, "{args:?}");
        assert!(!d.to_string().contains("names no publisher"), "{d:#}");
    }
    let (human, _) = run(ws, &["--format", "human"]);
    assert!(
        human.contains("Rep::OnRow (integration, 0 subscribers): 1 call that may raise it"),
        "{human}"
    );

    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"EC Dep","Publisher":"probe","Version":"1.0.0.0","Codeunits":[{{"Id":50201,"Name":"Dep Cu","Methods":[{{"Name":"OnSameName","Parameters":[]}}]}}],"Tables":[{{"Id":50200,"Name":"Dep Row","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}]}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_EC Dep_1.0.0.0.app"),
        DEP_GUID,
        "EC Dep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/D.al",
            "table 50200 \"Dep Row\" { fields { field(1; K; Integer) { } } }
             codeunit 50201 \"Dep Cu\" { procedure OnSameName() begin end; }
             page 50202 \"Dep Page\" {
                 procedure OnTwice(A: Text) begin end;
                 procedure OnFound(A: Integer) begin end;
             }
             report 50203 \"Dep Page\" { ProcessingOnly = true; }
             interface \"Dep Step\" { procedure OnStep(); }",
        )],
        "",
    );
    for args in modes {
        let (rows, _) = answers(args);
        let want = want("exact", "interface-dispatch", "never");
        assert_eq!(rows, want, "the app is loaded, {args:?}");
    }
}
