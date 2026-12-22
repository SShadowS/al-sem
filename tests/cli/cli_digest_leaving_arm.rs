//! ENG-909: what runs before an `if` is paired with what runs in an arm that always leaves: with
//! the condition true, both run. The other way round (the earlier op in the leaving arm, the later
//! one after it) no run does both.
//!
//! ENG-935: two `if`s (or `case`s) in a row are not either/or; only the arms of one are.

use std::process::Command;

const SOURCE: &str = r#"codeunit 50909 "Leaving Arm"
{
    procedure CommitInLeavingArm(B: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        C.Get('https://example.com', R);
        if B then begin
            Commit();
            exit;
        end;
    end;

    procedure CommitInLeavingCase(N: Integer)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        C.Get('https://example.com', R);
        case N of
            0:
                begin
                    Commit();
                    exit;
                end;
        end;
    end;

    procedure RequestInLeavingArm(B: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        if B then begin
            C.Get('https://example.com', R);
            exit;
        end;
        Commit();
    end;

    procedure TwoIfs(A: Boolean; B: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        if A then
            C.Get('https://example.com', R);
        if B then
            Commit();
    end;

    procedure TwoCases(M: Integer; N: Integer)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        case M of
            0:
                C.Get('https://example.com', R);
        end;
        case N of
            0:
                Commit();
        end;
    end;

    procedure IfThenElseOfTheNext(A: Boolean; B: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        if A then
            C.Get('https://example.com', R);
        if B then begin end else
            Commit();
    end;

    procedure ExitBetween(A: Boolean; B: Boolean; X: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        if A then
            C.Get('https://example.com', R);
        if X then
            exit;
        if B then
            Commit();
    end;

    procedure ErrorBetween(A: Boolean; B: Boolean; X: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        if A then
            C.Get('https://example.com', R);
        if X then
            Error('x');
        if B then
            Commit();
    end;

    procedure OneIfElse(A: Boolean)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        if A then
            C.Get('https://example.com', R)
        else
            Commit();
    end;

    procedure OneCase(N: Integer)
    var
        C: HttpClient;
        R: HttpResponseMessage;
    begin
        case N of
            0:
                C.Get('https://example.com', R);
            else
                Commit();
        end;
    end;

    procedure OneIfElseInALoop(A: Boolean; N: Integer)
    var
        C: HttpClient;
        R: HttpResponseMessage;
        I: Integer;
    begin
        for I := 1 to N do
            if A then
                C.Get('https://example.com', R)
            else
                Commit();
    end;

    procedure WriteThenPublish(A: Boolean; B: Boolean)
    var
        L: Record "Leaving Log";
    begin
        L.Insert();
        OnWritten(A, B);
    end;

    [IntegrationEvent(false, false)]
    procedure OnWritten(A: Boolean; B: Boolean)
    begin
    end;
}

codeunit 50910 "Leaving Subscriber"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Leaving Arm", 'OnWritten', '', false, false)]
    local procedure HandleWritten(A: Boolean; B: Boolean)
    var
        C: HttpClient;
        H: HttpContent;
        R: HttpResponseMessage;
    begin
        //BODY
    end;
}

table 50909 "Leaving Log"
{
    fields
    {
        field(1; "Entry No."; Integer) { }
    }
}
"#;

/// `body` is what the event subscriber does.
fn workspace(body: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"c0c00909-0000-4000-8000-000000000909","name":"Leaving","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let source = SOURCE.replace("//BODY", body);
    std::fs::write(t.path().join("LeavingArm.Codeunit.al"), source).unwrap();
    t
}

/// The labels of each effect of `routine`, one list per effect.
fn labels(ws: &str, routine: &str) -> Vec<Vec<String>> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["digest", ws, "--routine", routine])
        .args(["--single-app", "--detail", "--compact=false"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let doc = crate::as_v3(doc);
    let effects = doc["payload"]["entries"][0]["effects"]
        .as_array()
        .expect("effects");
    assert!(!effects.is_empty(), "{routine} has effects");
    effects
        .iter()
        .map(|e| {
            let rows = e["scopedGuarantees"].as_array().into_iter().flatten();
            rows.filter_map(|g| g["label"].as_str().map(str::to_string))
                .collect()
        })
        .collect()
}

#[test]
fn a_request_is_paired_with_the_commits_a_run_can_reach_after_it() {
    let t = workspace("");
    let ws = t.path().to_str().unwrap();
    for (routine, paired) in [
        ("CommitInLeavingArm", true),
        ("CommitInLeavingCase", true),
        ("RequestInLeavingArm", false),
        ("TwoIfs", true),
        ("TwoCases", true),
        ("IfThenElseOfTheNext", true),
        ("ExitBetween", true),
        ("ErrorBetween", true),
        ("OneIfElse", false),
        ("OneCase", false),
        // No round does both; two rounds can (ENG-968).
        ("OneIfElseInALoop", false),
    ] {
        let found = labels(ws, &format!("Leaving Arm::{routine}"));
        assert_eq!(
            found
                .iter()
                .filter(|e| e.iter().any(|l| l == "EXTERNAL_IO_BEFORE_COMMIT"))
                .count(),
            if paired { 2 } else { 0 },
            "{routine}, on the request and on the commit: {found:?}"
        );
    }
}

/// ENG-935: the order index of a dependency keeps which arms belong to one statement.
#[test]
fn a_dependencys_else_names_its_first_arm() {
    use al_sem::program::model::{program_calls, workspace::AssemblyNeeds};
    let t = tempfile::tempdir().unwrap();
    let inner = "if Cust.Get('A') then Cust.Insert() else Commit();";
    crate::dep_dispatch_fixture::write_own_inner(t.path(), "", inner);
    let model = program_calls::assemble_and_resolve_cross_app_program(
        &al_sem::program::inputs::WorkspaceInputs::read(t.path(), &Default::default()),
        false,
        AssemblyNeeds::BASE,
    )
    .expect("cross-app model");
    let artifacts = al_sem::engine::deps::dep_artifact_l4::dep_artifacts_from_model(&model);
    let arms: Vec<_> = artifacts
        .iter()
        .filter_map(|a| a.abi.dep_order_index.as_ref())
        .flat_map(|i| &i.routines)
        .flat_map(|r| &r.scope_frames)
        .filter(|f| f.kind == "if-else")
        .map(|f| (f.frame_id, f.arm_of))
        .collect();
    assert_eq!(arms, [(2, Some(1))]);
}

/// ENG-935: the advisory on a subscriber's request inside the publisher's write transaction is given
/// only when no commit may lie in between. In the first of two `if`s one may, as before a request
/// with no `if` of its own.
#[test]
fn a_commit_that_may_lie_in_between_withholds_the_open_transaction_advisory() {
    for (body, open) in [
        ("if B then C.Post('u', H, R);", true),
        ("if A then Commit() else C.Post('u', H, R);", true),
        ("if A then Commit(); if B then C.Post('u', H, R);", false),
        ("if A then Commit(); C.Post('u', H, R);", false),
        // ENG-938: in a loop only a commit of every pass withholds it.
        ("while A do begin Commit(); C.Post('u', H, R); end;", false),
        (
            "while A do begin Commit(); if B then C.Post('u', H, R); end;",
            false,
        ),
        (
            "while A do begin if B then Commit(); C.Post('u', H, R); end;",
            true,
        ),
    ] {
        let t = workspace(body);
        let found = labels(t.path().to_str().unwrap(), "Leaving Arm::WriteThenPublish");
        assert_eq!(
            found
                .iter()
                .flatten()
                .any(|l| l == "EXTERNAL_IO_IN_EVENT_SUBSCRIBER_TXN"),
            open,
            "{body}: {found:?}"
        );
    }
}
