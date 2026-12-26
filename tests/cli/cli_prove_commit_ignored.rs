//! ENG-1095: `prove callers-have-pending-writes` past a `Commit` that a `CommitBehavior::Ignore`, on
//! the routine or on one above it, may stop. Microsoft Learn ("CommitBehavior attribute"): the
//! `Commit` then does nothing, so what was written before it is still open.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use crate::dep_dispatch_fixture as dd;

const CODE: &str = r#"
table 50970 "CI Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50971 "CI Valid"
{
    fields
    {
        field(1; K; Integer) { trigger OnValidate() begin KAsked(); end; }
        field(2; L; Integer) { trigger OnValidate() begin LAsked(); end; }
    }
    keys { key(PK; K) { } }
    local procedure KAsked() begin end;
    local procedure LAsked() begin end;
}
codeunit 50970 "CI Calls"
{
    var
        G: Record "CI Row";
        V: Record "CI Valid";

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Own() begin G.Modify(); Commit(); OwnAsked(); end;
    local procedure OwnAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Above() begin G.Modify(); Middle(); end;
    local procedure Middle() begin Commit(); AboveAsked(); end;
    local procedure AboveAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Quiet() begin QuietMiddle(); end;
    local procedure QuietMiddle() begin Commit(); QuietAsked(); end;
    local procedure QuietAsked() begin end;

    procedure Plain() begin G.Modify(); Commit(); PlainAsked(); end;
    local procedure PlainAsked() begin end;

    // The Commit raises an error, so the call never runs.
    [CommitBehavior(CommitBehavior::Error)]
    procedure Raises() begin G.Modify(); Commit(); RaisesAsked(); end;
    local procedure RaisesAsked() begin end;
    [CommitBehavior(CommitBehavior::Error)]
    procedure RaisesAbove() begin G.Modify(); RaisesMiddle(); end;
    local procedure RaisesMiddle() begin Commit(); RaisesBelowAsked(); end;
    local procedure RaisesBelowAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure After() begin Commit(); G.Modify(); AfterAsked(); end;
    local procedure AfterAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Guard() begin G.Modify(); if IsInWriteTransaction() then Commit(); GuardAsked(); end;
    local procedure GuardAsked() begin end;

    // No Commit surely runs here, so the write is open either way.
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Query() begin G.Modify(); if IsInWriteTransaction() then; QueryAsked(); end;
    local procedure QueryAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Branch(X: Boolean) begin G.Modify(); if X then Commit(); BranchAsked(); end;
    local procedure BranchAsked() begin end;

    // This write came after the Commit; the query ends nothing.
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Later() begin Commit(); G.Modify(); if IsInWriteTransaction() then; LaterAsked(); end;
    local procedure LaterAsked() begin end;

    // The trigger of the next pass runs after the subscriber's write for this one.
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Validates() begin repeat V.Validate(K, 1); Commit(); until V.Next() = 0; end;
    procedure ValidatesPlain() begin repeat V.Validate(L, 1); Commit(); until V.Next() = 0; end;
    [EventSubscriber(ObjectType::Table, Database::"CI Valid", 'OnAfterValidateEvent', 'K', false, false)]
    local procedure HearK() begin G.Modify(); end;
    [EventSubscriber(ObjectType::Table, Database::"CI Valid", 'OnAfterValidateEvent', 'L', false, false)]
    local procedure HearL() begin G.Modify(); end;

#if SOME
    [CommitBehavior(CommitBehavior::Ignore)]
#endif
    procedure Build() begin G.Modify(); Commit(); BuildAsked(); end;
    local procedure BuildAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Raise() begin G.Modify(); OnAsk(); end;
    [IntegrationEvent(false, false)]
    local procedure OnAsk() begin end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"CI Calls", 'OnAsk', '', false, false)]
    local procedure Hear() begin Commit(); EventAsked(); end;
    local procedure EventAsked() begin end;

    // Nothing in the workspace calls the dependency's `Preview`: the model leaves it out.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Lib", 'OnPreview', '', false, false)]
    local procedure HearLibrary() begin Commit(); LibraryAsked(); end;
    local procedure LibraryAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Runs() begin G.Modify(); Codeunit.Run(Codeunit::"CI Run"); end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Checks() begin if Codeunit.Run(Codeunit::"CI Loop") then; end;

    procedure ChecksPlain() begin if Codeunit.Run(Codeunit::"CI Loop Plain") then; end;

    [CommitBehavior(CommitBehavior::Error)]
    procedure ChecksError() begin if Codeunit.Run(Codeunit::"CI Loop Plain") then; end;

    // Another session.
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Starts()
    var
        Id: Integer;
    begin
        StartSession(Id, Codeunit::"CI Session");
    end;
}
codeunit 50971 "CI Object"
{
    InherentCommitBehavior = Ignore;
    var
        G: Record "CI Row";

    procedure Whole() begin G.Modify(); Commit(); WholeAsked(); end;
    local procedure WholeAsked() begin end;
}
codeunit 50972 "CI Session"
{
    var
        G: Record "CI Row";

    trigger OnRun() begin G.Modify(); Commit(); SessionAsked(); end;
    local procedure SessionAsked() begin end;
}
codeunit 50973 "CI Run"
{
    trigger OnRun() begin Commit(); RunAsked(); end;
    local procedure RunAsked() begin end;
}
codeunit 50974 "CI Loop"
{
    var
        G: Record "CI Row";

    trigger OnRun() begin repeat Middle(); Commit(); until G.Next() = 0; end;
    local procedure Middle() begin LoopAsked(); G.Modify(); end;
    local procedure LoopAsked() begin end;
}
codeunit 50975 "CI Loop Plain"
{
    var
        G: Record "CI Row";

    trigger OnRun() begin repeat Middle(); Commit(); until G.Next() = 0; end;
    local procedure Middle() begin LoopAsked(); G.Modify(); end;
    local procedure LoopAsked() begin end;
}
codeunit 50976 "CI Passes"
{
    var
        G: Record "CI Row";

    // The Commits are ignored, so a write of an earlier pass is still open.
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Top1() begin repeat Mid1(); until G.Next() = 0; end;
    local procedure Mid1() begin Commit(); Again1(); end;
    local procedure Again1() begin Asked1(); G.Modify(); end;
    local procedure Asked1() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Top2() begin Commit(); repeat Mid2(); Commit(); until G.Next() = 0; end;
    local procedure Mid2() begin Asked2(); G.Modify(); end;
    local procedure Asked2() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Top3() begin Asked3(); repeat Mid3(); until G.Next() = 0; end;
    local procedure Mid3() begin Commit(); Asked3(); G.Modify(); Commit(); end;
    local procedure Asked3() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Top4() begin Asked4(); repeat Mid4(); until G.Next() = 0; end;
    local procedure Mid4() begin Commit(); Again4(); end;
    local procedure Again4() begin Asked4(); G.Modify(); Commit(); end;
    local procedure Asked4() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Top5() begin repeat Commit(); Again5(); until G.Next() = 0; end;
    local procedure Again5() begin Asked5(); G.Modify(); Commit(); end;
    local procedure Asked5() begin end;
}
"#;

const LIB: &str = r#"codeunit 10 "Dep Lib"
{
    procedure Outer() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Preview() begin RaisePreview(); end;

    local procedure RaisePreview()
    var
        Cust: Record Customer;
    begin
        Cust.Insert();
        OnPreview();
    end;

    [IntegrationEvent(false, false)]
    procedure OnPreview() begin end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent() begin end;
}
"#;

const ASKED: [(&str, &str); 26] = [
    ("CI Calls.RaisesBelowAsked", "no"),
    ("CI Calls.LaterAsked", "yes"),
    ("CI Valid.KAsked", "unknown"),
    ("CI Valid.LAsked", "no"),
    ("CI Passes.Asked1", "unknown"),
    ("CI Passes.Asked2", "unknown"),
    ("CI Passes.Asked3", "unknown"),
    ("CI Passes.Asked4", "unknown"),
    ("CI Passes.Asked5", "unknown"),
    ("CI Calls.GuardAsked", "unknown"),
    ("CI Calls.QueryAsked", "yes"),
    ("CI Calls.BranchAsked", "yes"),
    ("CI Calls.BuildAsked", "unknown"),
    ("CI Calls.EventAsked", "unknown"),
    ("CI Calls.LibraryAsked", "unknown"),
    ("CI Run.RunAsked", "unknown"),
    ("CI Loop.LoopAsked", "unknown"),
    ("CI Loop Plain.LoopAsked", "no"),
    ("CI Calls.OwnAsked", "unknown"),
    ("CI Calls.AboveAsked", "unknown"),
    ("CI Object.WholeAsked", "unknown"),
    ("CI Calls.QuietAsked", "no"),
    ("CI Calls.PlainAsked", "no"),
    ("CI Calls.RaisesAsked", "no"),
    ("CI Session.SessionAsked", "no"),
    ("CI Calls.AfterAsked", "yes"),
];

#[test]
fn a_commit_that_may_be_ignored_ends_nothing() {
    let own = tempfile::tempdir().unwrap();
    dd::write_own_lib(own.path(), CODE, LIB);
    let mut wrong = Vec::new();
    for (routine, want) in ASKED {
        let result = asked(own.path(), routine, &["--no-dependents"]);
        let blocked = result["blockedBy"].to_string();
        // In a loop the Commit comes after the call.
        let said = blocked.contains("may do nothing") || blocked.contains("an earlier pass");
        if result["answer"] != want || said != (want == "unknown") {
            wrong.push(format!("{routine}, want {want}: {result}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn prove(dir: &Path, routine: &str, flags: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", ".", routine, "callers-have-pending-writes"])
        .args(flags)
        .current_dir(dir)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.stdout.is_empty(), "{routine}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

fn asked(dir: &Path, routine: &str, flags: &[&str]) -> serde_json::Value {
    let text = prove(dir, routine, &[flags, &["--format", "json"]].concat());
    serde_json::from_str::<serde_json::Value>(&text).unwrap()["payload"]["result"].take()
}

/// Base Application's id: the configured workflow is known by the app, the signature and the case.
const UNCERTAIN_APP: &str = r#"{"id":"437dbf0e-84ff-417a-965d-ed2bb9650972","name":"Base Application","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{"from":50100,"to":50199}]}"#;

const UNCERTAIN: &str = r#"
table 50100 "CA Row"
{
    LookupPageId = "CA Pick";
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50101 "Workflow Step Instance"
{
    fields { field(1; ID; Guid) { } field(2; "Function Name"; Code[128]) { } }
}
table 50102 "Workflow Response"
{
    fields { field(1; "Function Name"; Code[128]) { } }
}
codeunit 50100 "CA Calls"
{
    var
        G: Record "CA Row";
        Shared: Codeunit "CA Shared";

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Opens() begin OpensDeep(); end;
    local procedure OpensDeep() begin Page.Run(Page::"CA Page"); end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Shows() begin ShowsDeep(); end;
    local procedure ShowsDeep() var Modal: Page "CA Modal"; begin if Modal.RunModal() = Action::OK then; end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Picks() begin PicksDeep(); end;
    local procedure PicksDeep() begin if Page.RunModal(0, G) = Action::LookupOK then; end;

    local procedure Logs() var Log: Record "CA Log"; begin Log.Insert(); end;

    [EventSubscriber(ObjectType::Table, Database::"CA Log", 'OnAfterInsertEvent', '', false, false)]
    local procedure HearLog() begin G.Modify(); InsertMiddle(); end;
    local procedure InsertMiddle() begin Commit(); InsertAsked(); end;
    local procedure InsertAsked() begin end;

    [EventSubscriber(ObjectType::Page, Page::"CA Page", 'OnOpenPageEvent', '', false, false)]
    local procedure HearOpen() begin G.Modify(); OpenMiddle(); end;
    local procedure OpenMiddle() begin Commit(); OpenAsked(); end;
    local procedure OpenAsked() begin end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"CA Missing", 'OnPost', '', false, false)]
    local procedure HearMissing() begin G.Modify(); MissingMiddle(); end;
    local procedure MissingMiddle() begin Commit(); MissingAsked(); end;
    local procedure MissingAsked() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Prints() begin PrintsDeep(); end;
    local procedure PrintsDeep() begin Report.RunModal(Report::"CA Coded"); end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure OpensItself() begin Page.RunModal(Page::"CA Own Page"); end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Runs(Id: Integer) begin RunsDeep(Id); end;
    local procedure RunsDeep(Id: Integer) begin Codeunit.Run(Id); end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Direct() begin Shared.Both(); end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Responds()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    protected procedure Kept() begin G.Modify(); KeptMiddle(); end;
    local procedure KeptMiddle() begin Commit(); KeptAsked(); end;
    local procedure KeptAsked() begin end;

    procedure Seen() begin G.Modify(); SeenMiddle(); end;
    local procedure SeenMiddle() begin Commit(); SeenAsked(); end;
    local procedure SeenAsked() begin end;
}
report 50110 "CA Acted"
{
    var
        G: Record "CA Row";

    trigger OnPreReport() begin G.Modify(); Middle(); end;
    local procedure Middle() begin Commit(); ActedAsked(); end;
    local procedure ActedAsked() begin end;
}
report 50111 "CA Coded"
{
    var
        G: Record "CA Row";

    trigger OnPreReport() begin G.Modify(); Middle(); end;
    local procedure Middle() begin Commit(); CodedAsked(); end;
    local procedure CodedAsked() begin end;
}
codeunit 50101 "CA Shared"
{
    procedure Both() begin Commit(); BothAsked(); end;
    local procedure BothAsked() begin end;

    procedure Two() begin Commit(); TwoAsked(); end;
    local procedure TwoAsked() begin end;

    procedure Calm() begin Commit(); EitherAsked(); end;
    procedure Wrote() begin Commit(); EitherAsked(); end;
    local procedure EitherAsked() begin end;
}
table 50103 "CA Log"
{
    // A RecordRef of another app may still write to it.
    Access = Internal;
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    var
        G: Record "CA Row";

    trigger OnInsert() begin G.Modify(); Middle(); end;
    local procedure Middle() begin Commit(); LogAsked(); end;
    local procedure LogAsked() begin end;
}
page 50102 "CA Modal"
{
    layout { area(Content) { part(L; "CA Lines") { } } }
    actions
    {
        area(processing)
        {
            action(Go) { trigger OnAction() begin G.Modify(); Middle(); end; }
            action(Print) { RunObject = Report "CA Acted"; }
        }
    }
    var
        G: Record "CA Row";

    trigger OnOpenPage() begin G.Modify(); OpenMiddle(); end;
    local procedure OpenMiddle() begin Commit(); AtOpenAsked(); end;
    local procedure AtOpenAsked() begin end;
    local procedure Middle() begin Commit(); ClickAsked(); end;
    local procedure ClickAsked() begin end;
}
page 50105 "CA Pick"
{
    actions
    {
        area(processing)
        {
            action(Go) { trigger OnAction() begin G.Modify(); Middle(); end; }
        }
    }
    var
        G: Record "CA Row";

    trigger OnOpenPage() begin end;
    local procedure Middle() begin Commit(); PickAsked(); end;
    local procedure PickAsked() begin end;
}
page 50103 "CA Lines"
{
    actions
    {
        area(processing)
        {
            action(Go) { trigger OnAction() begin G.Modify(); Middle(); end; }
        }
    }
    var
        G: Record "CA Row";

    local procedure Middle() begin Commit(); PartAsked(); end;
    local procedure PartAsked() begin end;
}
pageextension 50104 "CA Modal Ext" extends "CA Modal"
{
    actions
    {
        addlast(processing)
        {
            action(More) { trigger OnAction() begin X.Modify(); ExtMiddle(); end; }
        }
    }
    var
        X: Record "CA Row";

    local procedure ExtMiddle() begin Commit(); ExtAsked(); end;
    local procedure ExtAsked() begin end;
}
codeunit 50102 "CA Run"
{
    var
        G: Record "CA Row";
        Shared: Codeunit "CA Shared";

    trigger OnRun() begin G.Modify(); Shared.Two(); G.Modify(); Shared.Wrote(); G.Modify(); Middle(); end;
    local procedure Middle() begin Commit(); RunAsked(); end;
    local procedure RunAsked() begin end;
}
codeunit 50103 "Workflow Response Handling"
{
    var
        G: Record "CA Row";

    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
    begin
        if not WorkflowResponse.Get(ResponseWorkflowStepInstance."Function Name") then
            exit;
        case WorkflowResponse."Function Name" of
            PostCode():
                PostIt();
        end;
    end;

    procedure PostCode(): Code[128] begin exit('POST'); end;
    local procedure PostIt() begin G.Modify(); PostMiddle(); end;
    local procedure PostMiddle() begin Commit(); PostAsked(); end;
    local procedure PostAsked() begin end;
}
page 50100 "CA Page"
{
    actions
    {
        area(processing)
        {
            action(Go)
            {
                trigger OnAction()
                begin
                    G.Modify();
                    Shared.Both();
                    G.Modify();
                    Shared.Two();
                    G.Modify();
                    Middle();
                end;
            }
            action(Calm) { trigger OnAction() begin CalmMiddle(); end; }
            action(Either) { trigger OnAction() begin Shared.Calm(); end; }
            action(Loops) { trigger OnAction() begin repeat LoopMiddle(); Commit(); until G.Next() = 0; end; }
        }
    }
    var
        G: Record "CA Row";
        Shared: Codeunit "CA Shared";

    local procedure LoopMiddle() begin LoopAsked(); G.Modify(); end;
    local procedure LoopAsked() begin end;

    local procedure Middle() begin Commit(); PageAsked(); end;
    local procedure PageAsked() begin end;
    local procedure CalmMiddle() begin Commit(); CalmAsked(); end;
    local procedure CalmAsked() begin end;
}
page 50101 "CA Own Page"
{
    actions
    {
        area(processing)
        {
            action(Go) { trigger OnAction() begin G.Modify(); Middle(); end; }
        }
    }
    var
        G: Record "CA Row";

    local procedure Middle() begin Commit(); OwnPageAsked(); end;
    local procedure OwnPageAsked() begin end;
}
"#;

const FIRM: &[&str] = &["--no-dependents"];
const MODAL: &str = "::Shows, in a page opened with RunModal (ws:Code.al:";

/// The routine, the flags, the answer, the kinds of assumption beside it, and the procedure the
/// text names.
type Row = (
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static [&'static str],
    &'static str,
);

fn uncertain(code: &str, rows: &[Row]) {
    let own = tempfile::tempdir().unwrap();
    std::fs::write(own.path().join("app.json"), UNCERTAIN_APP).unwrap();
    std::fs::write(own.path().join("Code.al"), code).unwrap();
    let mut wrong = Vec::new();
    for (routine, flags, want, kinds, names) in rows {
        let result = asked(own.path(), routine, flags);
        let assumed = &result["assumedCommitsNotIgnored"];
        // One routine each, so one per kind.
        let want_kinds: BTreeMap<&str, u32> = kinds.iter().map(|k| (*k, 1)).collect();
        let want_counts = match kinds.len() {
            0 => serde_json::Value::Null,
            n => serde_json::json!([n, n, want_kinds]),
        };
        let counts = match assumed["examples"].as_array() {
            None => serde_json::Value::Null,
            Some(e) => serde_json::json!([assumed["count"], e.len(), assumed["kinds"]]),
        };
        let shown = match *want {
            "no" => assumed.to_string(),
            _ => result["blockedBy"].to_string(),
        };
        // A known way names no uncertain link.
        let apart = *want == "no" || !shown.contains(", through ");
        let label = result["assumptions"]
            .to_string()
            .contains("commits-not-ignored");
        if result["answer"] != *want
            || counts != want_counts
            || !shown.contains(names)
            || !apart
            || label == kinds.is_empty()
        {
            wrong.push(format!(
                "{routine} {flags:?}, want {want} {kinds:?}: {result}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An `Ignore` that comes only through a link nobody can say runs leaves the `no`, with the
/// assumption beside it. A known way, and a link its own procedure makes, give `unknown`.
#[test]
fn an_uncertain_link_leaves_a_no_with_its_assumption() {
    uncertain(
        UNCERTAIN,
        &[
            (
                "CA Page.PageAsked",
                FIRM,
                "no",
                &["opened-page"],
                "::Opens,",
            ),
            ("CA Page.CalmAsked", FIRM, "no", &[], ""),
            (
                "CA Own Page.OwnPageAsked",
                FIRM,
                "unknown",
                &[],
                "OpensItself",
            ),
            ("CA Run.RunAsked", FIRM, "no", &["unknown-target"], "::Runs"),
            (
                "CA Shared.TwoAsked",
                FIRM,
                "no",
                &["opened-page", "unknown-target"],
                "::Opens,",
            ),
            // The page changes nothing: no write is open above its Commit.
            (
                "CA Shared.EitherAsked",
                FIRM,
                "no",
                &["unknown-target"],
                "::Runs",
            ),
            (
                "CA Calls.OpenAsked",
                FIRM,
                "no",
                &["opened-page"],
                "::Opens,",
            ),
            // Measured on BC 28: it holds in a page opened with RunModal.
            ("CA Modal.ClickAsked", FIRM, "unknown", &[], MODAL),
            ("CA Modal.AtOpenAsked", FIRM, "unknown", &[], MODAL),
            ("CA Modal Ext.ExtAsked", FIRM, "unknown", &[], MODAL),
            ("CA Lines.PartAsked", FIRM, "unknown", &[], MODAL),
            // Not measured for what an action's RunObject starts, below such a page too.
            (
                "CA Acted.ActedAsked",
                FIRM,
                "no",
                &["action-run"],
                ", through an action's RunObject (in Page ",
            ),
            ("CA Coded.CodedAsked", FIRM, "unknown", &[], "::Prints"),
            // The table's lookup page.
            (
                "CA Pick.PickAsked",
                FIRM,
                "unknown",
                &[],
                "::Picks, in a page opened with RunModal (ws:Code.al:",
            ),
            // A Commit at the end of each pass.
            (
                "CA Page.LoopAsked",
                FIRM,
                "no",
                &["opened-page"],
                "::Opens,",
            ),
            // An app that is not loaded may insert into the table.
            ("CA Calls.InsertAsked", FIRM, "no", &[], ""),
            (
                "CA Calls.InsertAsked",
                &[],
                "no",
                &["unseen-app"],
                "not loaded calls",
            ),
            // The app with the event is no dependent of this one.
            (
                "CA Calls.MissingAsked",
                FIRM,
                "no",
                &["unseen-app"],
                "::HearMissing subscribes to, is raised by an app that is not loaded",
            ),
            ("CA Log.LogAsked", FIRM, "no", &[], ""),
            (
                "CA Log.LogAsked",
                &[],
                "no",
                &["unseen-app"],
                "not loaded calls",
            ),
            ("CA Shared.BothAsked", FIRM, "unknown", &[], "::Direct"),
            (
                "Workflow Response Handling.PostAsked",
                FIRM,
                "no",
                &["configured-dispatch"],
                "::Responds,",
            ),
            // It may run the codeunit, or extend its object.
            (
                "CA Run.RunAsked",
                &[],
                "no",
                &["unknown-target", "unseen-app"],
                "not loaded calls",
            ),
            (
                "CA Calls.KeptAsked",
                &[],
                "no",
                &["unseen-app"],
                "not loaded calls",
            ),
            ("CA Calls.SeenAsked", FIRM, "no", &[], ""),
            (
                "CA Calls.SeenAsked",
                &[],
                "no",
                &["unseen-app"],
                "not loaded calls",
            ),
        ],
    );
    // The procedure itself runs an unknown codeunit: that is what its attribute is there for.
    let own = UNCERTAIN.replace("begin RunsDeep(Id); end;", "begin Codeunit.Run(Id); end;");
    assert_ne!(own, UNCERTAIN);
    uncertain(&own, &[("CA Run.RunAsked", FIRM, "unknown", &[], "::Runs")]);
}

#[test]
fn the_text_never_calls_an_assumed_no_decided() {
    let own = tempfile::tempdir().unwrap();
    std::fs::write(own.path().join("app.json"), UNCERTAIN_APP).unwrap();
    std::fs::write(own.path().join("Code.al"), UNCERTAIN).unwrap();
    let flags = ["--no-dependents", "--format", "human"];
    let text = prove(own.path(), "CA Page.PageAsked", &flags);
    assert!(!text.contains("every candidate decided"), "{text}");
    for want in [
        "no, under an assumption — ",
        ", assuming that no CommitBehavior::Ignore comes through an opened page (the Commit in ",
        "::Opens, through an opened page (ws:Code.al:",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    // explain's callers' context: its line, and the short form of the card's answer.
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["explain", ".", "--routine", "CA Page.PageAsked"])
        .args(["--callers-context", "--format", "human"])
        .current_dir(own.path())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    for want in [
        "pending writes: no, under an assumption (below)",
        "pending writes: no, under an assumption, assuming that no CommitBehavior::Ignore comes",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
}

const DOES: &str = r#"codeunit 10 "Dep Lib"
{
    procedure Outer() begin end;
    procedure DoIt() begin OnDoIt(); end;
    procedure Writes() var Cust: Record Customer; begin Cust.Insert(); Middle(); end;
    local procedure Middle() begin Commit(); DepAsked(); end;
    local procedure DepAsked() begin end;

    [IntegrationEvent(false, false)]
    local procedure OnDoIt() begin end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent() begin end;
}
"#;

/// An app that is not loaded may call a dependency's procedure, which raises the event. Nobody in
/// the workspace raises it.
#[test]
fn an_unseen_app_may_come_in_through_a_dependency() {
    let own = tempfile::tempdir().unwrap();
    let code = r#"codeunit 50190 "CS Hears"
{
    var
        G: Record "Ws Flag";

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Lib", 'OnDoIt', '', false, false)]
    local procedure Hear() begin G.Modify(); Middle(); end;
    local procedure Middle() begin Commit(); HearAsked(); end;
    local procedure HearAsked() begin end;
}
"#;
    dd::write_own_lib(own.path(), code, DOES);
    let firm = asked(own.path(), "CS Hears.HearAsked", FIRM);
    assert_eq!(firm["answer"], "no", "{firm}");
    assert!(firm["assumedCommitsNotIgnored"].is_null(), "{firm}");
    let open = asked(own.path(), "CS Hears.HearAsked", &[]);
    assert_eq!(open["answer"], "no", "{open}");
    assert_eq!(
        open["assumedCommitsNotIgnored"]["kinds"],
        serde_json::json!({"unseen-app": 1}),
        "{open}"
    );
}

/// An app without source may call the procedures of an app it depends on, also from an extension
/// or a table, whose triggers and local procedures its package does not list.
#[test]
fn an_app_without_source_may_call_a_dependency() {
    let calls = r#""Codeunits":[{"Id":50900,"Name":"Y Calls","Methods":[{"Name":"Go","Id":1}]}]"#;
    let table = r#""Tables":[{"Id":50900,"Name":"Y Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}]"#;
    for (what, holds, depends, folder, want) in [
        ("a codeunit", calls, true, false, "unknown"),
        ("no dependency", calls, false, false, "no"),
        ("only a table", table, true, false, "unknown"),
        ("a source folder", calls, true, true, "unknown"),
    ] {
        beside_an_app_without_source(what, holds, depends, folder, want);
    }
}

/// `DepAsked` beside the app `YSym`, which holds `holds` and may depend on `XBase`, itself a
/// package or a source `folder`.
fn beside_an_app_without_source(what: &str, holds: &str, depends: bool, folder: bool, want: &str) {
    let root = tempfile::tempdir().unwrap();
    let own = root.path().join("ws");
    // The model holds the dependency code the workspace calls.
    let code = r#"codeunit 50190 "CS Calls"
{
    procedure Go() var Lib: Codeunit "Dep Lib"; begin Lib.Writes(); end;
}
"#;
    dd::write_own_lib(&own, code, DOES);
    let dep = dd::DEP_GUID;
    if folder {
        std::fs::remove_file(own.join(".alpackages").join(dd::DEP_APP_FILE)).unwrap();
        let at = root.path().join("dep");
        std::fs::create_dir(&at).unwrap();
        for (file, text) in [
            (
                "app.json",
                format!(
                    r#"{{"id":"{dep}","name":"XBase","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":10,"to":20}}]}}"#
                ),
            ),
            ("Lib.al", DOES.to_string()),
            (
                "Customer.al",
                r#"table 18 Customer { fields { field(1; "No."; Code[20]) { } } }"#.to_string(),
            ),
        ] {
            std::fs::write(at.join(file), text).unwrap();
        }
        let sources = r#"{"sources":["../dep"]}"#;
        std::fs::write(own.join("al-sem.dependencies.json"), sources).unwrap();
    }
    let id = {
        let inputs = al_sem::program::inputs::WorkspaceInputs::read(&own, &Default::default());
        let target = al_sem::engine::gate::run::AnalysisTarget::build(&inputs, false, "t").unwrap();
        let of = &target.resolved().workspace.routines;
        let asked = of.iter().find(|r| r.name == "DepAsked");
        asked
            .expect("the dependency's routine")
            .stable_routine_id
            .clone()
    };
    let alone = asked(&own, &id, FIRM);
    assert_eq!(alone["answer"], "no", "{what}: {alone}");
    let uses = depends.then_some((dd::DEP_GUID, "XBase"));
    add_app_without_source(&own, holds, uses);
    let result = asked(&own, &id, FIRM);
    assert_eq!(result["answer"], want, "{what}: {result}");
    let blocked = result["blockedBy"].to_string();
    assert_eq!(
        blocked.contains("YSym, loaded without source"),
        want == "unknown",
        "{what}: {result}"
    );
}

/// Adds the app `YSym` without source, which holds `holds` and may depend on the app `uses`, to the
/// workspace `own` and its dependencies.
fn add_app_without_source(own: &Path, holds: &str, uses: Option<(&str, &str)>) {
    let sym = "cccc7070-0000-0000-0000-000000000070";
    let on = uses.map_or(String::new(), |(id, name)| {
        format!(
            r#"<Dependencies><Dependency Id="{id}" Name="{name}" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        )
    });
    crate::symbol_app::write_source_app(
        &own.join(".alpackages/probe_YSym_1.0.0.0.app"),
        sym,
        "YSym",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"13.0","AppId":"{sym}","Name":"YSym","Publisher":"probe","Version":"1.0.0.0",
 {holds}}}"#
        ),
        &[],
        &on,
    );
    let app = std::fs::read_to_string(own.join("app.json")).unwrap();
    let more = format!(
        r#""dependencies":[{{"id":"{sym}","name":"YSym","publisher":"probe","version":"1.0.0.0"}},"#
    );
    let app = app.replacen(r#""dependencies":["#, &more, 1);
    std::fs::write(own.join("app.json"), app).unwrap();
}

/// ENG-1097, ENG-1125: a loaded app without source may subscribe to an event of an app it depends on,
/// and what its pages do at a close nobody can see. Nor what a dependency's page does whose
/// trigger the model holds no body of.
#[test]
fn page_code_nobody_can_see_keeps_the_answer_open() {
    let answer = |own: &Path, question: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", ".", "CS Target::R", question, "--no-dependents"])
            .args(["--format", "json"])
            .current_dir(own)
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let all: serde_json::Value = serde_json::from_str(&text).unwrap();
        let result = &all["payload"]["result"];
        let blocked = result["blockedBy"].to_string();
        (
            result["answer"].as_str().unwrap_or(&text).to_string(),
            blocked,
        )
    };
    let table = r#""Tables":[{"Id":50900,"Name":"Y Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}]"#;
    let page = r#""Pages":[{"Id":50901,"Name":"Y Page"}]"#;
    let target = |body: &str| {
        format!(
            "codeunit 50190 \"CS Target\" {{ procedure R() var Lib: Codeunit \"Dep Lib\"; begin {body} end; }}\n"
        )
    };
    // Opened by code that collects errors, so what an unread error may be decides.
    let step = r#"page 50191 "CS Step" { trigger OnAfterGetCurrRecord() var T: Codeunit "CS Target"; begin T.R(); end; }
        codeunit 50194 "CS Opener" { [ErrorBehavior(ErrorBehavior::Collect)] procedure Open() begin Page.RunModal(Page::"CS Step"); end; }"#;
    let ext = |base: &str| {
        format!(
            r#"pageextension 50192 "CS Ext" extends "{base}" {{ trigger OnClosePage() var T: Codeunit "CS Target"; begin T.R(); end; }}"#
        )
    };
    let customer = |body: &str| {
        format!(
            "codeunit 50190 \"CS Target\" {{ procedure R() var Cust: Record Customer; Tmp: Record Customer temporary; begin {body} end; }}\n"
        ) + step
    };
    let own_page = r#"page 50193 "CS Page" { layout { area(Content) { part(P; "Y Page") { } } }
        trigger OnQueryClosePage(How: Action): Boolean var Cust: Record Customer; begin Cust.Insert(); exit(true); end;
        trigger OnClosePage() var T: Codeunit "CS Target"; begin T.R(); end; }"#;
    let face = DOES.to_string()
        + "\ninterface \"Dep Face\" { procedure Act(); }\ncodeunit 12 \"Dep Acts\" implements \"Dep Face\" { procedure Act() begin end; }\n";
    let acts = "codeunit 50190 \"CS Target\" { procedure R() var Face: Interface \"Dep Face\"; begin Face.Act(); end; }\n"
        .to_string()
        + step;
    let dep_page = |code: &str| format!("{DOES}\npage 11 \"Dep Page\" {{ {code} }}\n");
    let closes = r#"trigger OnQueryClosePage(How: Action): Boolean var Cust: Record Customer; begin Cust.Insert(); exit(true); end;"#;
    let (intercept, pending) = ("callers-intercept-errors", "callers-have-pending-writes");
    let lib_app = (dd::DEP_GUID, "XBase");
    let other_app = ("dddd7070-0000-0000-0000-000000000070", "ZOther");
    let mut wrong = Vec::new();
    for (what, code, lib, unread, question, want, named) in [
        (
            "no app without source",
            target("Lib.DoIt();") + step,
            DOES.to_string(),
            None,
            intercept,
            "no",
            "",
        ),
        (
            "one that cannot subscribe",
            target("Lib.DoIt();") + step,
            DOES.to_string(),
            Some((table, None)),
            intercept,
            "no",
            "",
        ),
        (
            "one that uses another app only",
            target("Lib.DoIt();") + step,
            DOES.to_string(),
            Some((table, Some(other_app))),
            intercept,
            "no",
            "",
        ),
        (
            "one that may subscribe",
            target("Lib.DoIt();") + step,
            DOES.to_string(),
            Some((table, Some(lib_app))),
            intercept,
            "unknown",
            "OnDoIt",
        ),
        (
            "a table's event",
            customer("Tmp.Insert();"),
            DOES.to_string(),
            Some((table, Some(lib_app))),
            intercept,
            "unknown",
            "Insert",
        ),
        (
            "a table's event nobody hears",
            customer("Tmp.Insert();"),
            DOES.to_string(),
            None,
            intercept,
            "no",
            "",
        ),
        (
            "a field's event",
            customer("Cust.Validate(\"No.\");"),
            DOES.to_string(),
            Some((table, Some(lib_app))),
            intercept,
            "unknown",
            "Validate",
        ),
        (
            "a field's event nobody hears",
            customer("Cust.Validate(\"No.\");"),
            DOES.to_string(),
            None,
            intercept,
            "no",
            "",
        ),
        (
            "an interface it may implement",
            acts.clone(),
            face.clone(),
            Some((table, Some(lib_app))),
            intercept,
            "unknown",
            "another implementer of the interface",
        ),
        (
            "an interface nobody implements",
            acts.clone(),
            DOES.to_string() + "\ninterface \"Dep Face\" { procedure Act(); }\n",
            None,
            intercept,
            "unknown",
            "Act",
        ),
        (
            "an interface with source",
            acts.clone(),
            face.clone(),
            None,
            intercept,
            "no",
            "",
        ),
        (
            "a base page it may extend",
            target("") + &ext("Dep Page"),
            dep_page(""),
            Some((table, Some(lib_app))),
            pending,
            "unknown",
            "Dep Page",
        ),
        (
            "its page as a part",
            target("") + own_page,
            DOES.to_string(),
            Some((page, None)),
            pending,
            "unknown",
            "Y Page",
        ),
        (
            "a base page that writes",
            target("") + &ext("Dep Page"),
            dep_page(closes),
            None,
            pending,
            "unknown",
            "OnQueryClosePage",
        ),
        (
            "a base page with no such trigger",
            target("") + &ext("Dep Page"),
            dep_page(""),
            None,
            pending,
            "no",
            "",
        ),
        (
            "a base page without source",
            target("") + &ext("Y Page"),
            DOES.to_string(),
            Some((page, None)),
            pending,
            "unknown",
            "Y Page",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let own = root.path().join("ws");
        dd::write_own_lib(&own, &code, &lib);
        if let Some((holds, uses)) = unread {
            if let Some((id, name)) = uses.filter(|&uses| uses == other_app) {
                crate::symbol_app::write_source_app(
                    &own.join(format!(".alpackages/probe_{name}_1.0.0.0.app")),
                    id,
                    name,
                    "1.0.0.0",
                    &format!(
                        r#"{{"RuntimeVersion":"13.0","AppId":"{id}","Name":"{name}","Publisher":"probe","Version":"1.0.0.0"}}"#
                    ),
                    &[(
                        "src/Z.al",
                        "codeunit 60 \"Z Other\" { procedure Z() begin end; }\n",
                    )],
                    "",
                );
            }
            add_app_without_source(&own, holds, uses);
        }
        let (got, blocked) = answer(&own, question);
        if got != want || !blocked.contains(named) {
            wrong.push(format!("{what}: {got}, not {want}: {blocked}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Nobody can see whether an app without source declares an `Ignore` above the event it raises.
#[test]
fn an_app_without_source_may_ignore_the_commit() {
    let event = r#""Codeunits":[{"Id":50000,"Name":"Dep Pub","Methods":[{"Name":"OnA","Id":1,"Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]}]}]"#;
    may_ignore(event, &[], "CS Hears.HearAsked", "unknown");
    // Its package lists no procedure, but its own code may insert into its table.
    let table = r#""Tables":[{"Id":50000,"Name":"Dep Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}]"#;
    may_ignore(table, &[], "CS Row Ext.ExtAsked", "unknown");
    // With source it shows there is none; a control add-in is in the symbols of every app.
    let source = r#"codeunit 50000 "Dep Pub"
{
    procedure Go() begin OnA(); end;

    [IntegrationEvent(false, false)]
    local procedure OnA() begin end;
}
"#;
    let addin = format!(
        r#"{event},"ControlAddIns":[{{"Name":"Dep Timer","Methods":[{{"Name":"Start"}}]}}]"#
    );
    may_ignore(&addin, &[], "CS Hears.HearAsked", "unknown");
    may_ignore(
        &addin,
        &[("src/DepPub.al", source)],
        "CS Hears.HearAsked",
        "no",
    );
    // ENG-1120: the add-in is no unknown caller of the app's subscribers either.
    may_ignore(&addin, &[("src/DepPub.al", source)], "CS Hears.Hear", "no");
    // It raises nothing itself, so nobody loaded raises this one.
    let unraised = r#"codeunit 50000 "Dep Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnA() begin end;
}
"#;
    let result = may_ignore(
        &addin,
        &[("src/DepPub.al", unraised)],
        "CS Hears.HearAsked",
        "no",
    );
    let kinds = &result["assumedCommitsNotIgnored"]["kinds"];
    assert!(kinds["unseen-app"].is_number(), "{result}");
}

/// `routine` below code of `XBase`, which holds `holds` and embeds `sources`.
fn may_ignore(
    holds: &str,
    sources: &[(&str, &str)],
    routine: &str,
    want: &str,
) -> serde_json::Value {
    let own = tempfile::tempdir().unwrap();
    dd::write_workspace(
        own.path(),
        r#"codeunit 50190 "CS Hears"
{
    var
        G: Record "Ws Flag";

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Pub", 'OnA', '', false, false)]
    local procedure Hear() begin G.Modify(); Middle(); end;
    local procedure Middle() begin Commit(); HearAsked(); end;
    local procedure HearAsked() begin end;
}
tableextension 50191 "CS Row Ext" extends "Dep Row"
{
    var
        G: Record "Ws Flag";

    trigger OnAfterInsert() begin G.Modify(); ExtMiddle(); end;
    local procedure ExtMiddle() begin Commit(); ExtAsked(); end;
    local procedure ExtAsked() begin end;
}
"#,
    );
    let guid = dd::DEP_GUID;
    crate::symbol_app::write_source_app(
        &own.path().join(".alpackages").join(dd::DEP_APP_FILE),
        guid,
        "XBase",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"13.0","AppId":"{guid}","Name":"XBase","Publisher":"probe","Version":"1.0.0.0",
 {holds}}}"#
        ),
        sources,
        "",
    );
    let result = asked(own.path(), routine, FIRM);
    let blocked = result["blockedBy"].to_string();
    assert_eq!(result["answer"], want, "{result}");
    let named = blocked.contains("XBase, loaded without source, starts the path there");
    assert_eq!(named, want == "unknown", "{result}");
    result
}
