//! ENG-1026: a table's subscriber that leaves at once for a temporary record, behind a routine that
//! writes a record its caller handed over. `var X: Record T` is the caller's own record, with or
//! without the keyword `temporary` (measured on BC 28.4), so the answer follows the record from the
//! caller that owns it, and says neither yes nor no where nobody loaded does.

use std::process::Command;

const SOURCE: &str = r#"table 50750 "CR Rec"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50751 "CR Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50754 "CR Setup"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50755 "CR Part"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50756 "CR Whole"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Parts; Integer) { FieldClass = FlowField; CalcFormula = count("CR Part"); }
    }
    keys { key(PK; K) { } }
}
table 50757 "CR Own"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure Insert()
    begin
        ReadsPart();
    end;
#endif

    procedure ReadsPart()
    var
        P: Record "CR Part";
    begin
        if P.FindFirst() then;
    end;
}
codeunit 50752 "CR Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"CR Rec", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnAfterInsert(var Rec: Record "CR Rec"; RunTrigger: Boolean)
    var
        L: Record "CR Log";
        S: Record "CR Setup";
    begin
        if Rec.IsTemporary() then
            exit;
        if S.FindFirst() then;
        L.Insert();
        Commit();
    end;
}
codeunit 50753 "CR Callers"
{
    procedure Keyword(var X: Record "CR Rec" temporary)
    begin
        X.Insert();
    end;

    procedure Plain(var X: Record "CR Rec")
    begin
        X.Insert();
    end;

    procedure KeywordTemp()
    var
        Tmp: Record "CR Rec" temporary;
    begin
        Keyword(Tmp);
    end;

    procedure KeywordStored()
    var
        Stored: Record "CR Rec";
    begin
        Keyword(Stored);
    end;

    procedure PlainTemp()
    var
        Tmp: Record "CR Rec" temporary;
    begin
        Plain(Tmp);
    end;

    procedure PlainStored()
    var
        Stored: Record "CR Rec";
    begin
        Plain(Stored);
    end;

    // One route with each record.
    procedure BothRecords()
    var
        Tmp: Record "CR Rec" temporary;
        Stored: Record "CR Rec";
    begin
        Keyword(Tmp);
        Keyword(Stored);
    end;

    // The caller's own record, one call further on.
    procedure HandsOn(var X: Record "CR Rec" temporary)
    begin
        Keyword(X);
    end;

    procedure HandsOnTemp()
    var
        Tmp: Record "CR Rec" temporary;
    begin
        HandsOn(Tmp);
    end;

    procedure WriteIf(var X: Record "CR Rec" temporary; Go: Boolean)
    begin
        if Go then
            X.Insert();
    end;

    procedure IfTempTrue()
    var
        Tmp: Record "CR Rec" temporary;
    begin
        WriteIf(Tmp, true);
    end;

    procedure IfStoredFalse()
    var
        Stored: Record "CR Rec";
    begin
        WriteIf(Stored, false);
    end;

    procedure IfStoredTrue()
    var
        Stored: Record "CR Rec";
    begin
        WriteIf(Stored, true);
    end;

    // Each one of the two conditions holds on a route, and never both on one.
    procedure IfNeverBoth()
    var
        Tmp: Record "CR Rec" temporary;
        Stored: Record "CR Rec";
    begin
        WriteIf(Tmp, true);
        WriteIf(Stored, false);
    end;

    procedure Swap(var A: Record "CR Rec" temporary; var B: Record "CR Rec" temporary; N: Integer)
    begin
        if N = 0 then
            exit;
        A.Insert();
        Swap(B, A, N - 1);
    end;

    procedure SwapTempStored()
    var
        Tmp: Record "CR Rec" temporary;
        Stored: Record "CR Rec";
    begin
        Swap(Tmp, Stored, 2);
    end;

    procedure SwapTempTemp()
    var
        Tmp: Record "CR Rec" temporary;
        Other: Record "CR Rec" temporary;
    begin
        Swap(Tmp, Other, 2);
    end;

    // Copying rows or fields into a variable never changes whether it is temporary.
    procedure CopyIntoTemp()
    var
        Tmp: Record "CR Rec" temporary;
        Stored: Record "CR Rec";
    begin
        Tmp.Copy(Stored);
        Keyword(Tmp);
    end;

    procedure CopyIntoStored()
    var
        Tmp: Record "CR Rec" temporary;
        Stored: Record "CR Rec";
    begin
        Stored.Copy(Tmp);
        Keyword(Stored);
    end;

    procedure AssignTemp()
    var
        Tmp: Record "CR Rec" temporary;
        Stored: Record "CR Rec";
    begin
        Tmp := Stored;
        Keyword(Tmp);
    end;

    procedure AssignStored()
    var
        Tmp: Record "CR Rec" temporary;
        Stored: Record "CR Rec";
    begin
        Stored := Tmp;
        Keyword(Stored);
    end;

    procedure Refill(var X: Record "CR Rec")
    var
        Other: Record "CR Rec";
    begin
        X := Other;
    end;

    procedure RefillTemp()
    var
        Tmp: Record "CR Rec" temporary;
    begin
        Refill(Tmp);
        Keyword(Tmp);
    end;

    // The called codeunit is not known, so nothing is ruled out.
    procedure TempBesideAnUnknownCall(Id: Integer)
    var
        Tmp: Record "CR Rec" temporary;
    begin
        Keyword(Tmp);
        Codeunit.Run(Id);
    end;

    procedure ReadIf(Go: Boolean)
    var
        S: Record "CR Setup";
    begin
        if Go then
            if S.FindFirst() then;
    end;

    procedure ReadNever()
    begin
        ReadIf(false);
    end;

    procedure ReadOnOneOfTwoRoutes()
    begin
        ReadIf(false);
        ReadIf(true);
    end;

    // The read of the FlowField's table is a row of its own at the `FindSet`.
    procedure ReadsThroughAutoCalc()
    var
        W: Record "CR Whole";
    begin
        W.SetAutoCalcFields(Parts);
        if W.FindSet() then;
    end;

    // A read through a `FieldRef` sits at its call, in a list of its own.
    procedure CalcFieldIf(Go: Boolean)
    var
        W: RecordRef;
        F: FieldRef;
    begin
        W.Open(Database::"CR Whole");
        F := W.Field(2);
        if Go then
            F.CalcField();
    end;

    procedure CalcFieldNever()
    begin
        CalcFieldIf(false);
    end;

    procedure CalcFieldRuns()
    begin
        CalcFieldIf(true);
    end;

    // The table's own `Insert` or the platform's, by an `#if`: the literal search follows neither
    // reading into the procedure, and the rows do.
    procedure ReadsBehindAnUndecidedCall()
    var
        O: Record "CR Own";
    begin
        O.Insert();
    end;
}
"#;

fn alsem_json(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}: {}", String::from_utf8_lossy(&out.stderr)))
}

fn workspace(root: &std::path::Path) -> String {
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"37373737-0000-4000-8000-000000000075","name":"CR","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    ws.to_str().unwrap().to_string()
}

/// `query effects`: a read is marked `ruledOut` only when no route may run it, also not one that
/// only the rows follow.
#[test]
fn a_read_no_route_runs_is_marked_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut wrong = Vec::new();
    for (routine, table, marked) in [
        ("KeywordTemp", "CR Setup", true),
        ("PlainTemp", "CR Setup", true),
        ("ReadNever", "CR Setup", true),
        ("CalcFieldNever", "CR Part", true),
        ("CalcFieldRuns", "CR Part", false),
        // Asked itself: nobody says what `Go` is.
        ("CalcFieldIf", "CR Part", false),
        ("KeywordStored", "CR Setup", false),
        ("BothRecords", "CR Setup", false),
        // Undecided: the caller's record.
        ("Keyword", "CR Setup", false),
        ("ReadOnOneOfTwoRoutes", "CR Setup", false),
        ("ReadsThroughAutoCalc", "CR Part", false),
        ("ReadsBehindAnUndecidedCall", "CR Part", false),
    ] {
        let selector = format!("CR Callers::{routine}");
        let args = ["query", "effects", &ws, "--routine", &selector, "--all"];
        let v = alsem_json(&args);
        let rows: Vec<&serde_json::Value> = v["payload"]["effects"]
            .as_array()
            .unwrap_or_else(|| panic!("{routine}: no rows: {v:#}"))
            .iter()
            .filter(|r| {
                let id = r["table"].as_str().unwrap_or_default();
                v["payload"]["tables"][id]["name"] == table
            })
            .collect();
        let status = |r: &&serde_json::Value| r["literalRoute"]["status"].clone();
        let got: Vec<_> = rows.iter().map(status).collect();
        let want = |s: &serde_json::Value| (*s == "ruledOut") == marked;
        if got.is_empty() || !got.iter().all(want) {
            wrong.push(format!("{routine}: {got:?}, marked should be {marked}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `query effects`: a call through a public interface hands over that caller's record. It says nothing
/// of the implementation itself, which an app that is not loaded may call with a stored one.
///
/// Break (2026-12-24): `interface` left out of `substitute_pd_temp_state`'s and `cross_edge`'s kinds
/// -> `Temporary`.
#[test]
fn an_interface_call_hands_over_its_own_callers_record_only() {
    const VIA_INTERFACE: &str = r#"
table 50750 "CR Rec"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
interface "CR Filler"
{
    procedure Fill(var R: Record "CR Rec")
}
codeunit 50751 "CR Fills" implements "CR Filler"
{
    procedure Fill(var R: Record "CR Rec")
    begin
        R.Insert();
    end;
}
codeunit 50752 "CR Asks"
{
    procedure Temporary()
    var
        T: Record "CR Rec" temporary;
        Fills: Codeunit "CR Fills";
        Filler: Interface "CR Filler";
    begin
        Filler := Fills;
        Filler.Fill(T);
    end;

    procedure Stored()
    var
        S: Record "CR Rec";
        Fills: Codeunit "CR Fills";
        Filler: Interface "CR Filler";
    begin
        Filler := Fills;
        Filler.Fill(S);
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    std::fs::write(dir.path().join("ws/src/a.al"), VIA_INTERFACE).unwrap();
    let mut wrong = Vec::new();
    for (routine, temporary) in [
        ("CR Asks::Temporary", true),
        ("CR Asks::Stored", false),
        ("CR Fills::Fill", false),
    ] {
        let v = alsem_json(&["query", "effects", &ws, "--routine", routine, "--all"]);
        let states: Vec<_> = v["payload"]["effects"]
            .as_array()
            .unwrap_or_else(|| panic!("{routine}: no rows: {v:#}"))
            .iter()
            .filter(|r| r["op"] == "Insert")
            .map(|r| r["tempState"].clone())
            .collect();
        if states.len() != 1 || (states[0] == "temporary") != temporary {
            wrong.push(format!("{routine}: {states:?}, temporary is {temporary}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-1090: a routine that leaves at once unless its record is temporary writes no stored table, whoever
/// hands it what. The caller goes on after the `exit`, so its own write of the same record stays.
#[test]
fn a_stored_record_handed_to_a_routine_that_exits_for_it_is_not_written() {
    let source = |guard: &str| {
        format!(
            r#"
table 50750 "CR Rec"
{{
    fields {{ field(1; K; Integer) {{ }} }}
    keys {{ key(PK; K) {{ }} }}
}}
codeunit 50751 "CR Callers"
{{
    procedure Fill(var X: Record "CR Rec")
    begin
        {guard}
        X.Insert();
    end;

    procedure Stored()
    var
        S: Record "CR Rec";
    begin
        Fill(S);
    end;

    procedure StoredAndItsOwn()
    var
        S: Record "CR Rec";
    begin
        Fill(S);
        S.Insert();
    end;
}}
"#
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut wrong = Vec::new();
    for (guard, fill, stored) in [
        ("if not X.IsTemporary() then exit;", "no", "no"),
        // Every caller hands `Fill` a stored record.
        ("", "yes", "yes"),
    ] {
        std::fs::write(dir.path().join("ws/src/a.al"), source(guard)).unwrap();
        for (routine, want) in [
            ("Fill", fill),
            ("Stored", stored),
            ("StoredAndItsOwn", "yes"),
        ] {
            let of = format!("CR Callers::{routine}");
            let v = alsem_json(&["prove", &ws, &of, "writes-table:CR Rec"]);
            let got = v["payload"]["result"]["answer"].as_str();
            if got != Some(want) {
                wrong.push(format!("{guard:?} {routine}: {got:?}, want {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-1090: what the guarded routine hands on is temporary, as an argument or as a call's own record.
/// `Put` itself also gets a stored record from another caller, and still writes that one.
#[test]
fn a_guarded_routine_hands_on_a_temporary_record() {
    let source = |guard: &str| {
        format!(
            r#"
table 50750 "CR Rec"
{{
    fields {{ field(1; K; Integer) {{ }} }}
    keys {{ key(PK; K) {{ }} }}

    procedure PutItself()
    begin
        Rec.Insert();
    end;

    procedure PutsItself()
    begin
        {}
        PutItself();
    end;

    procedure GuardsAnother(var X: Record "CR Rec")
    begin
        {guard}
        PutItself();
    end;
}}
codeunit 50751 "CR Callers"
{{
    procedure Put(var R: Record "CR Rec")
    begin
        R.Insert();
    end;

    procedure Argument(var X: Record "CR Rec")
    begin
        {guard}
        Put(X);
    end;

    procedure Receiver(var X: Record "CR Rec")
    begin
        {guard}
        X.PutItself();
    end;

    procedure Another(var X: Record "CR Rec")
    var
        Own: Record "CR Rec";
    begin
        {guard}
        Put(Own);
    end;

    procedure Quoted(var "My Rec": Record "CR Rec")
    begin
        {quoted}
        Put("my Rec");
        "My REC".PutItself();
    end;

    procedure StoredQuoted()
    var
        S: Record "CR Rec";
    begin
        Quoted(S);
    end;

    procedure Refuses(var X: Record "CR Rec")
    begin
        if not X.IsTemporary() then
            Error(Refused(X));
    end;

    procedure Refused(var Y: Record "CR Rec"): Text
    begin
        Y.Insert();
        Commit();
        exit('refused');
    end;

    procedure StoredRefused()
    var
        S: Record "CR Rec";
    begin
        Refuses(S);
    end;

    procedure StoredBesideAnother()
    var
        S: Record "CR Rec";
        TempB: Record "CR Rec" temporary;
    begin
        S.GuardsAnother(TempB);
    end;

    procedure StoredArgument()
    var
        S: Record "CR Rec";
    begin
        Argument(S);
    end;

    procedure StoredReceiver()
    var
        S: Record "CR Rec";
    begin
        Receiver(S);
    end;

    procedure StoredBareCall()
    var
        S: Record "CR Rec";
    begin
        S.PutsItself();
    end;

    procedure StoredPut()
    var
        S: Record "CR Rec";
    begin
        Put(S);
    end;
}}
"#,
            guard.replace("X.", "Rec."),
            quoted = guard.replace("X.", "\"MY Rec\".")
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut wrong = Vec::new();
    for (guard, handed_on) in [
        ("if not X.IsTemporary() then exit;", "no"),
        ("if not X.IsTemporary() then Error('stored');", "no"),
        ("", "yes"),
    ] {
        std::fs::write(dir.path().join("ws/src/a.al"), source(guard)).unwrap();
        for (routine, want) in [
            ("StoredArgument", handed_on),
            ("StoredReceiver", handed_on),
            ("StoredBareCall", handed_on),
            ("StoredQuoted", handed_on),
            ("Another", "yes"),
            // The guard is on `X`; the bare call runs on the table's own record.
            ("StoredBesideAnother", "yes"),
            // The call stands in the guard's own `Error`: it runs for a stored record only.
            ("StoredRefused", "yes"),
            ("StoredPut", "yes"),
            ("Put", "yes"),
        ] {
            let of = format!("CR Callers::{routine}");
            let v = alsem_json(&["prove", &ws, &of, "writes-table:CR Rec"]);
            let got = v["payload"]["result"]["answer"].as_str();
            if got != Some(want) {
                wrong.push(format!("{guard:?} {routine}: {got:?}, want {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Each routine is asked for the subscriber's write of another table and for its commit.
#[test]
fn a_subscriber_that_leaves_for_a_temporary_record_follows_the_callers_record() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut wrong = Vec::new();
    for (routine, want) in [
        // Asked itself: whose record it is, nobody says.
        ("Keyword", "unknown"),
        ("Plain", "unknown"),
        ("HandsOn", "unknown"),
        ("KeywordTemp", "no"),
        ("PlainTemp", "no"),
        ("HandsOnTemp", "no"),
        ("KeywordStored", "yes"),
        ("PlainStored", "yes"),
        ("BothRecords", "yes"),
        ("IfTempTrue", "no"),
        ("IfStoredFalse", "no"),
        ("IfStoredTrue", "yes"),
        ("IfNeverBoth", "no"),
        ("SwapTempStored", "yes"),
        ("SwapTempTemp", "no"),
        ("CopyIntoTemp", "no"),
        ("CopyIntoStored", "yes"),
        ("AssignTemp", "no"),
        ("AssignStored", "yes"),
        ("RefillTemp", "no"),
        ("TempBesideAnUnknownCall", "unknown"),
    ] {
        for question in ["writes-table:CR Log", "may-commit"] {
            let v = alsem_json(&["prove", &ws, &format!("CR Callers::{routine}"), question]);
            let got = v["payload"]["result"]["answer"].as_str();
            if got != Some(want) {
                wrong.push(format!("{routine} {question}: {got:?}, want {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
