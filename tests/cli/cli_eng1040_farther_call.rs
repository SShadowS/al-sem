//! ENG-1040: digest lists a dependency's table write or event once per root, at the nearest call
//! that reaches it. When a literal argument rules that call out, a farther call, or an own write
//! farther away, may still run it: `prove` said a false `no`.
//!
//! `Near` and `PostIf` call themselves: inside a call cycle a literal is followed only in the
//! literal pass, which is where the row was ruled out.
//!
//! Every test runs the shipped binary.

use std::path::Path;

use serde_json::Value;

use crate::cli_eng762_configured_readers::alsem;

const LIB: &str = r#"table 50100 "Stock Entry"
{
    fields { field(1; "Entry No."; Integer) { } }
    keys { key(PK; "Entry No.") { } }
}

codeunit 50100 "Stock Poster"
{
    procedure PostNow()
    begin
        AddEntry();
    end;

    procedure PostLater()
    begin
        AddEntry();
    end;

    procedure PostIf(Direct: Boolean; Rounds: Integer)
    var
        StockEntry: Record "Stock Entry";
    begin
        if Direct then begin
            StockEntry.Insert();
            OnEntryAdded();
        end;
        if Rounds > 0 then
            PostIf(Direct, Rounds - 1);
    end;

    procedure PostTo(var StockEntry: Record "Stock Entry")
    begin
        StockEntry.Insert();
    end;

    procedure PostTemp()
    var
        TempEntry: Record "Stock Entry" temporary;
    begin
        TempEntry.Insert();
    end;

    procedure ReadEntry()
    var
        StockEntry: Record "Stock Entry";
    begin
        StockEntry.FindFirst();
    end;

    procedure PostOther()
    begin
        OnOther();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnOther()
    begin
    end;

    procedure AnyTable(var Ref: RecordRef)
    begin
        Ref.Insert();
    end;

    local procedure AddEntry()
    var
        StockEntry: Record "Stock Entry";
    begin
        StockEntry.Insert();
        OnEntryAdded();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnEntryAdded()
    begin
    end;
}
"#;

const APP: &str = r#"codeunit 50110 "Shop"
{
    procedure NearRuledOut()
    begin
        Near(false, 1);
        Far();
    end;

    procedure InsideRuledOut()
    begin
        Inside();
        Far();
    end;

    procedure ThirdRuns()
    begin
        Near(false, 1);
        Inside();
        Far();
    end;

    procedure OwnWrite()
    begin
        Near(false, 1);
        Own();
    end;

    procedure OwnWriteInside()
    begin
        Inside();
        Own();
    end;

    procedure UnknownTable(var Ref: RecordRef)
    begin
        NearRef(Ref, false, 1);
        FarRef(Ref);
    end;

    procedure MaybeTemporary()
    begin
        Near(false, 1);
        FarTo();
    end;

    procedure TemporaryFirst()
    var
        TempEntry: Record "Stock Entry" temporary;
    begin
        Near(false, 1);
        AddTo(TempEntry);
        OwnTo();
    end;

    procedure TemporaryBeforeLibrary()
    var
        TempEntry: Record "Stock Entry" temporary;
    begin
        Near(false, 1);
        AddTo(TempEntry);
        FarTo();
    end;

    procedure OnlyTemporaryLibrary()
    begin
        NearTemp(false, 1);
        FarTemp();
    end;

    procedure RuledOutInBothClasses()
    begin
        Near(false, 1);
        NearOwnTemp(false, 1);
        OwnTo();
    end;

    procedure RuledOutTemporary()
    begin
        NearOwnTemp(false, 1);
        OwnTo();
    end;

    local procedure NearOwnTemp(Direct: Boolean; Rounds: Integer)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            NearOwnTemp(Direct, Rounds - 1);
        if Direct then
            StockPoster.PostTemp();
    end;

    procedure OnlyNearRead()
    begin
        NearRead(false, 1);
    end;

    local procedure NearTemp(Direct: Boolean; Rounds: Integer)
    var
        TempEntry: Record "Stock Entry" temporary;
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            NearTemp(Direct, Rounds - 1);
        if Direct then
            StockPoster.PostTo(TempEntry);
    end;

    local procedure FarTemp()
    begin
        FartherTemp();
    end;

    local procedure FartherTemp()
    var
        TempEntry: Record "Stock Entry" temporary;
        StockPoster: Codeunit "Stock Poster";
    begin
        StockPoster.PostTo(TempEntry);
    end;

    local procedure NearRead(Direct: Boolean; Rounds: Integer)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            NearRead(Direct, Rounds - 1);
        if Direct then
            StockPoster.ReadEntry();
    end;

    procedure OnlyTemporary()
    var
        TempEntry: Record "Stock Entry" temporary;
    begin
        Near(false, 1);
        AddTo(TempEntry);
    end;

    procedure OwnEvent()
    begin
        NearOther(false, 1);
        Announce();
    end;

    procedure ByWorkflow()
    begin
        Near(false, 1);
        Approve();
    end;

    procedure OnlyWorkflow()
    begin
        Approve();
    end;

    procedure UnlessHandled()
    begin
        Near(false, 1);
        FarIfHandled();
        // Its own assumption has nothing to do with the table.
        OtherIfHandled();
    end;

    procedure TemporaryThenHandled()
    var
        TempEntry: Record "Stock Entry" temporary;
    begin
        Near(false, 1);
        AddTo(TempEntry);
        FarIfHandled();
    end;

    procedure TwoHelpersIfHandled()
    var
        TempEntry: Record "Stock Entry" temporary;
        StockEntry: Record "Stock Entry";
        IsHandled: Boolean;
    begin
        Near(false, 1);
        OnBeforeFar(IsHandled);
        if IsHandled then begin
            AddTo(TempEntry);
            PutTo(StockEntry);
        end;
    end;

    procedure OwnThenLibraryIfHandled()
    var
        TempEntry: Record "Stock Entry" temporary;
        IsHandled: Boolean;
    begin
        Near(false, 1);
        OnBeforeFar(IsHandled);
        if IsHandled then begin
            AddTo(TempEntry);
            FarTo();
        end;
    end;

    local procedure PutTo(var StockEntry: Record "Stock Entry")
    begin
        StockEntry.Insert();
    end;

    procedure MaybeTemporaryIfHandled()
    begin
        Near(false, 1);
        FarToIfHandled();
    end;

    procedure TwoPublishers(var Ref: RecordRef)
    var
        IsHandled: Boolean;
    begin
        NearRef(Ref, false, 1);
        FarIfHandled();
        OnBeforeOther(IsHandled);
        if IsHandled then
            FartherRef(Ref);
    end;

    procedure OnlyTemporaryIfHandled()
    var
        TempEntry: Record "Stock Entry" temporary;
        IsHandled: Boolean;
    begin
        Near(false, 1);
        OnBeforeFar(IsHandled);
        if IsHandled then
            AddTo(TempEntry);
    end;

    procedure UnknownTableIfHandled(var Ref: RecordRef)
    begin
        NearRef(Ref, false, 1);
        FarRefIfHandled(Ref);
    end;

    procedure OnlyHandled()
    begin
        FarIfHandled();
    end;

    procedure OnlyNear()
    begin
        Near(false, 1);
    end;

    procedure OnlyInside()
    begin
        Inside();
    end;

    procedure BothRuledOut()
    begin
        Near(false, 1);
        Step();
    end;

    procedure OnlyNearRef(var Ref: RecordRef)
    begin
        NearRef(Ref, false, 1);
    end;

    local procedure Near(Direct: Boolean; Rounds: Integer)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            Near(Direct, Rounds - 1);
        if Direct then
            StockPoster.PostNow();
    end;

    local procedure Step()
    begin
        NearLater(false, 1);
    end;

    local procedure NearLater(Direct: Boolean; Rounds: Integer)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            NearLater(Direct, Rounds - 1);
        if Direct then
            StockPoster.PostLater();
    end;

    local procedure Inside()
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        StockPoster.PostIf(false, 1);
    end;

    local procedure Far()
    begin
        Farther();
    end;

    local procedure Farther()
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        StockPoster.PostLater();
    end;

    local procedure Own()
    begin
        Owner();
    end;

    local procedure Owner()
    begin
        Ownest();
    end;

    local procedure Ownest()
    var
        StockEntry: Record "Stock Entry";
    begin
        StockEntry.Insert();
    end;

    local procedure NearRef(var Ref: RecordRef; Direct: Boolean; Rounds: Integer)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            NearRef(Ref, Direct, Rounds - 1);
        if Direct then
            StockPoster.AnyTable(Ref);
    end;

    local procedure FarRef(var Ref: RecordRef)
    begin
        FartherRef(Ref);
    end;

    local procedure FartherRef(var Ref: RecordRef)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        StockPoster.AnyTable(Ref);
    end;

    local procedure FarTo()
    begin
        FartherTo();
    end;

    local procedure FartherTo()
    var
        StockEntry: Record "Stock Entry";
        StockPoster: Codeunit "Stock Poster";
    begin
        StockPoster.PostTo(StockEntry);
    end;

    local procedure AddTo(var StockEntry: Record "Stock Entry")
    begin
        StockEntry.Insert();
    end;

    local procedure OwnTo()
    begin
        OwnerTo();
    end;

    local procedure OwnerTo()
    var
        StockEntry: Record "Stock Entry";
    begin
        AddTo(StockEntry);
    end;

    local procedure NearOther(Direct: Boolean; Rounds: Integer)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            NearOther(Direct, Rounds - 1);
        if Direct then
            StockPoster.PostOther();
    end;

    // One call farther from the event than the library's way to it, so the library's row lists it.
    local procedure Announce()
    begin
        AnnounceAll();
    end;

    local procedure AnnounceAll()
    begin
        Announcer();
    end;

    local procedure Announcer()
    begin
        Announcest();
    end;

    local procedure Announcest()
    begin
        OnShopDone();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Stock Poster", 'OnOther', '', false, false)]
    local procedure HandleOther()
    begin
        OnShopDone();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnShopDone()
    begin
    end;

    local procedure OtherIfHandled()
    var
        IsHandled: Boolean;
    begin
        IsHandled := false;
        OnBeforeOther(IsHandled);
        if IsHandled then
            Announce();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnBeforeOther(var IsHandled: Boolean)
    begin
    end;

    local procedure FarToIfHandled()
    var
        IsHandled: Boolean;
    begin
        IsHandled := false;
        OnBeforeFar(IsHandled);
        if IsHandled then
            FartherTo();
    end;

    local procedure FarRefIfHandled(var Ref: RecordRef)
    var
        IsHandled: Boolean;
    begin
        IsHandled := false;
        OnBeforeFar(IsHandled);
        if IsHandled then
            FartherRef(Ref);
    end;

    local procedure FarIfHandled()
    var
        IsHandled: Boolean;
    begin
        IsHandled := false;
        OnBeforeFar(IsHandled);
        if IsHandled then
            Farther();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnBeforeFar(var IsHandled: Boolean)
    begin
    end;

    local procedure Approve()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;
}

table 50111 "Workflow Step Instance"
{
    fields { field(1; ID; Guid) { } field(2; "Function Name"; Code[128]) { } }
}

table 50112 "Workflow Response"
{
    fields { field(1; "Function Name"; Code[128]) { } }
}

codeunit 50113 "Workflow Response Handling"
{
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

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;

    local procedure PostIt()
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        StockPoster.PostLater();
    end;
}
"#;

const WRITE: &str = "writes-table:Stock Entry";
const EVENT: &str = "publishes-event:OnEntryAdded";

/// The library and the app beside it; the app's folder is the second value.
pub(crate) fn workspace() -> (tempfile::TempDir, String) {
    let t = tempfile::tempdir().unwrap();
    let write = |p: &str, text: &str| {
        let p = t.path().join(p);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    write(
        "lib/app.json",
        r#"{"id":"a1000000-0000-4000-8000-000000000001","name":"Ledger Lib","publisher":"Test","version":"1.0.0.0","platform":"28.0.0.0","runtime":"15.0","idRanges":[{"from":50100,"to":50109}],"dependencies":[]}"#,
    );
    write("lib/src/Lib.al", LIB);
    write(
        "app/app.json",
        r#"{"id":"437dbf0e-84ff-417a-965d-ed2bb9650972","name":"Base Application","publisher":"Microsoft","version":"1.0.0.0","platform":"28.0.0.0","runtime":"15.0","idRanges":[{"from":50110,"to":50119}],"dependencies":[{"id":"a1000000-0000-4000-8000-000000000001","name":"Ledger Lib","publisher":"Test","version":"1.0.0.0"}]}"#,
    );
    write("app/al-sem.dependencies.json", r#"{"sources":["../lib"]}"#);
    write("app/src/Shop.al", APP);
    let ws = t.path().join("app");
    let ws = Path::to_str(&ws).unwrap().to_string();
    (t, ws)
}

/// `prove` on `routine` of "Shop": the answer, the routines on the evidence's first path, and
/// the blockers' kinds and details.
fn prove(ws: &str, routine: &str, question: &str) -> (String, Vec<String>, Vec<(String, String)>) {
    let routine = format!("Shop::{routine}");
    let out = alsem(&["prove", ws, &routine, question, "--deterministic"]);
    let doc: Value = serde_json::from_str(&out).unwrap();
    let result = &doc["payload"]["result"];
    let texts = |v: &Value, out: &mut Vec<String>| {
        fn walk(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::String(s) => out.push(s.clone()),
                Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
                Value::Object(o) => o.values().for_each(|v| walk(v, out)),
                _ => {}
            }
        }
        walk(v, out);
    };
    let mut evidence = Vec::new();
    texts(&result["evidence"], &mut evidence);
    let blockers = result["blockedBy"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let text = |k: &str| b[k].as_str().unwrap_or_default().to_string();
            (text("kind"), text("detail"))
        })
        .collect();
    (
        result["answer"].as_str().unwrap().to_string(),
        evidence,
        blockers,
    )
}

/// What only a farther call (or an own write farther away) may do is neither `yes` nor `no`: the
/// search does not read every condition on that route. The reason names the call and what does it.
#[test]
fn a_farther_call_is_unknown_and_names_the_route() {
    let (_t, ws) = workspace();
    // An event names no operation, so one ruled out inside the library keeps its nearer row (ENG-1050).
    assert_eq!(prove(&ws, "InsideRuledOut", EVENT).0, "yes");
    assert_eq!(prove(&ws, "ThirdRuns", EVENT).0, "yes");
    let later = ["Farther", "PostLater", "AddEntry"];
    for (routine, question, names) in [
        ("NearRuledOut", WRITE, &later[..]),
        (
            "NearRuledOut",
            EVENT,
            &["Farther", "PostLater", "OnEntryAdded"],
        ),
        ("InsideRuledOut", WRITE, &later),
        ("ThirdRuns", WRITE, &later),
        ("OwnWrite", WRITE, &["Ownest"]),
        ("OwnWriteInside", WRITE, &["Ownest"]),
        // A write through a record parameter: the first call passes a temporary record.
        ("TemporaryFirst", WRITE, &["AddTo"]),
        // An own event, which the library's subscriber raises too.
        ("OwnEvent", "publishes-event:OnShopDone", &["OnShopDone"]),
    ] {
        let (answer, evidence, blockers) = prove(&ws, routine, question);
        assert_eq!(answer, "unknown", "{routine} {question}: {evidence:?}");
        assert!(
            blockers.iter().any(|(k, d)| k == "another-call-not-settled"
                && names.iter().all(|n| d.contains(n))
                && d.contains("not checked")
                // The row is at that place, not at the call that was ruled out.
                && !d.contains("the call named here does not run it")),
            "{routine} {question} names {names:?}: {blockers:?}"
        );
    }
}

/// No call runs it: the row stays ruled out.
#[test]
fn no_call_that_runs_is_a_no() {
    let (_t, ws) = workspace();
    for (routine, question) in [
        ("OnlyNear", WRITE),
        ("OnlyNear", EVENT),
        ("OnlyInside", WRITE),
        ("BothRuledOut", WRITE),
        ("BothRuledOut", EVENT),
        ("OnlyNearRef", WRITE),
        ("OnlyTemporary", WRITE),
        ("OnlyTemporaryLibrary", WRITE),
    ] {
        let (answer, evidence, blockers) = prove(&ws, routine, question);
        assert_eq!(
            answer, "no",
            "{routine} {question}: {evidence:?} {blockers:?}"
        );
    }
}

/// Not settled: no `yes`, no `no`, and the reason.
#[test]
fn a_farther_call_that_is_not_settled_is_unknown() {
    let (_t, ws) = workspace();
    for (routine, kind, why) in [
        ("UnknownTable", "unknown-table-write", "AnyTable"),
        (
            "MaybeTemporary",
            "another-call-not-settled",
            "nor whether the record is temporary",
        ),
        // The nearest other route writes a temporary record; the next one may not.
        (
            "TemporaryBeforeLibrary",
            "another-call-not-settled",
            "PostTo",
        ),
    ] {
        let (answer, evidence, blockers) = prove(&ws, routine, WRITE);
        assert_eq!(answer, "unknown", "{routine}: {evidence:?} {blockers:?}");
        assert!(
            blockers.iter().any(|(k, d)| k == kind && d.contains(why)),
            "{routine}: {blockers:?}"
        );
    }
}

/// The farther call runs only if a subscriber that is not loaded sets `IsHandled`: the `no`
/// rests on that and names it, as it does with no ruled-out call before it.
#[test]
fn a_no_that_rests_on_the_loaded_subscribers_says_so() {
    let (_t, ws) = workspace();
    let result = |routine: &str| {
        let routine = format!("Shop::{routine}");
        let out = alsem(&["prove", &ws, &routine, WRITE, "--deterministic"]);
        let doc: Value = serde_json::from_str(&out).unwrap();
        doc["payload"]["result"].clone()
    };
    let (want, got) = (result("OnlyHandled"), result("UnlessHandled"));
    assert_eq!(want["answer"], "no", "precondition: {want:#}");
    assert!(
        want["assumptionRecords"].is_array(),
        "precondition: {want:#}"
    );
    for key in ["answer", "assumptions", "assumptionRecords"] {
        assert_eq!(got[key], want[key], "{key}: {got:#}");
    }
    // The same where the farther write is not settled (`unknown` without the assumption), and
    // where a write to a temporary record is nearer, run or not.
    for routine in [
        "MaybeTemporaryIfHandled",
        "UnknownTableIfHandled",
        "TemporaryThenHandled",
        "TwoHelpersIfHandled",
        // The first of its two routes writes a temporary record; the second is the library's.
        "OwnThenLibraryIfHandled",
    ] {
        let got = result(routine);
        assert_eq!(got["answer"], "no", "{routine}: {got:#}");
        assert_eq!(
            got["assumptionRecords"][0]["publisher"], "Codeunit Shop::OnBeforeFar",
            "{routine}: {got:#}"
        );
    }
    // Both assumptions, though the first write alone is a `yes` without them.
    let got = result("TwoPublishers");
    assert_eq!(got["answer"], "no", "{got:#}");
    let mut publishers: Vec<&str> = got["assumptionRecords"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["publisher"].as_str().unwrap())
        .collect();
    publishers.sort_unstable();
    assert_eq!(
        publishers,
        ["Codeunit Shop::OnBeforeFar", "Codeunit Shop::OnBeforeOther"],
        "{got:#}"
    );
    // `no` without the assumption too: it does not rest on it.
    let got = result("OnlyTemporaryIfHandled");
    assert_eq!(got["answer"], "no", "{got:#}");
    assert!(got["assumptionRecords"].is_null(), "{got:#}");
}

/// The status of each of `routine`'s effects of type `kind`, as digest lists them.
fn statuses(routine: &str, kind: &str) -> Vec<Value> {
    let (_t, ws) = workspace();
    let file = ["--file", "src/Shop.al", "--include-reads"];
    let shape = ["--detail", "--format", "json", "--deterministic"];
    let out = alsem(&[&["digest", &ws][..], &file, &shape].concat());
    let doc: Value = serde_json::from_str(&out).unwrap();
    let p = &doc["payload"];
    let entries = p["entries"].as_array().unwrap();
    let entry = entries
        .iter()
        .find(|e| e["routine"].to_string().contains(routine))
        .expect("the routine is an entry");
    entry["effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| p["effects"][e["effect"].as_str().unwrap()]["type"] == kind)
        .map(|e| e["status"].clone())
        .chain(not_settled(entry, kind))
        .collect()
}

/// `not-settled` for each effect of type `kind` the entry keeps apart.
fn not_settled(entry: &Value, kind: &str) -> Vec<Value> {
    let all = entry["notSettled"].as_array().into_iter().flatten();
    all.flat_map(|n| n["effects"].as_array().unwrap())
        .filter(|e| e["effectType"] == kind)
        .map(|_| "not-settled".into())
        .collect()
}

/// A read has no place to look for: one ruled out is still listed once, as ruled out.
#[test]
fn a_ruled_out_read_stays_ruled_out() {
    assert_eq!(statuses("OnlyNearRead", "DB_READ"), ["literal-dead"]);
}

/// Two library calls are ruled out, one that writes a stored record and one that writes its own
/// temporary one: two rows, since a table is listed once per class. The own write through a
/// record parameter may be either, so both rows end there: it is listed once. Where only the
/// temporary one is ruled out, the own write is listed as live, and not as unsettled too.
#[test]
fn an_own_write_is_listed_once() {
    for (routine, want) in [
        ("RuledOutInBothClasses", "not-settled"),
        ("RuledOutTemporary", "live"),
    ] {
        let mut all = statuses(routine, "DB_INSERT");
        all.retain(|s| s != "literal-dead");
        assert_eq!(all, [want], "{routine}");
    }
}

/// An own write that is not settled names its table, as one beyond a call does: without it, it
/// reads as a write on a table that is not known.
#[test]
fn an_own_row_names_its_table() {
    let (_t, ws) = workspace();
    let card = ["explain", &ws, "--routine", "Shop::OwnWrite"];
    let text = alsem(&card);
    assert!(
        text.contains("not settled: DB_INSERT Stock Entry"),
        "{text}"
    );
}

/// Only a configured workflow runs it: the same answer as with no ruled-out call before it,
/// never a `yes` by code.
#[test]
fn a_workflow_alone_keeps_its_mark() {
    let (_t, ws) = workspace();
    for question in [WRITE, EVENT] {
        let (alone, _, want) = prove(&ws, "OnlyWorkflow", question);
        assert_eq!(alone, "unknown", "precondition: {want:?}");
        assert!(
            want.iter()
                .any(|(_, d)| d.contains("only through a configured")),
            "precondition: {want:?}"
        );
        let (answer, evidence, got) = prove(&ws, "ByWorkflow", question);
        assert_eq!(answer, "unknown", "{evidence:?}");
        assert_eq!(got, want);
    }
}
