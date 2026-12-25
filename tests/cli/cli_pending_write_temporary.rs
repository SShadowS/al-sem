//! ENG-1026: a write a called routine makes through its `var` parameter is no write pending in the
//! caller that handed it a temporary record. d50 and `callers-have-pending-writes` share the walk; the
//! question says a firm `no` only where the parameter is declared `temporary`, else `unknown`.

use std::process::Command;

const SOURCE: &str = r#"table 50770 "PT Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Keep()
    begin
        Insert();
    end;
}
table 50771 "PT Shadow"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    // `Get(RecordRef)` may be this or the platform's.
    procedure Get(X: RecordRef): Boolean
    var
        Stored: Record "PT Row";
    begin
        Stored.Insert();
    end;
}
interface "PT Sink"
{
    procedure Take(var R: Record "PT Row");
}
codeunit 50772 "PT Sink One" implements "PT Sink"
{
    procedure Take(var R: Record "PT Row")
    begin
        R.Insert();
    end;
}
codeunit 50773 "PT Worker"
{
    trigger OnRun()
    begin
    end;
}
page 50775 "PT Page"
{
    SourceTable = "PT Row";

    trigger OnOpenPage()
    var
        Stored: Record "PT Row";
    begin
        Stored.Insert();
    end;
}
codeunit 50777 "PT Subscriber"
{
    // Takes only the event's second record.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PT Ops", 'OnTwo', '', false, false)]
    local procedure WritesB(var B: Record "PT Row")
    begin
        B.Insert();
    end;
}
table 50778 "PT In Temporary"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    begin
    end;
}
table 50779 "PT In Undecided"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    begin
    end;
}
table 50780 "PT In Stored"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    begin
    end;
}
table 50781 "PT Shadow Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    // `Copy(Record)` may be this or the platform's.
    procedure Copy(var R: Record "PT Row")
    begin
        R.Insert();
        AfterMaybeCall();
    end;

    local procedure AfterMaybeCall()
    begin
    end;
}
codeunit 50782 "PT Inside"
{
    procedure Temporary(var R: Record "PT In Temporary")
    begin
        R.Insert(true);
    end;

    procedure Undecided(var R: Record "PT In Undecided")
    begin
        R.Insert(true);
    end;

    procedure Stored(var R: Record "PT In Stored")
    begin
        R.Insert(true);
    end;

    procedure Hands()
    var
        Temp: Record "PT In Temporary" temporary;
        Row: Record "PT In Stored";
    begin
        Temporary(Temp);
        Stored(Row);
    end;

    procedure MayCall()
    var
        Buffer: Record "PT Row" temporary;
        Shadow: Record "PT Shadow Row" temporary;
    begin
        Shadow.Copy(Buffer);
    end;
}
codeunit 50774 "PT Ops"
{
    procedure PutAndStore(var R: Record "PT Row")
    var
        Stored: Record "PT Row";
    begin
        R.Insert();
        Stored.Insert();
    end;

    procedure CalleeStoresItToo()
    var
        Temp: Record "PT Row" temporary;
    begin
        PutAndStore(Temp);
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    [IntegrationEvent(false, false)]
    local procedure OnTwo(var A: Record "PT Row"; var B: Record "PT Row")
    begin
    end;

    procedure RaisesWithTemporary()
    var
        Temp: Record "PT Row" temporary;
    begin
        OnTwo(Temp, Temp);
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    procedure RaisesWithStored()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        OnTwo(Temp, Row);
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    procedure Put(var R: Record "PT Row")
    begin
        R.Insert();
    end;

    procedure Temporary()
    var
        Temp: Record "PT Row" temporary;
    begin
        Put(Temp);
        if Codeunit.Run(Codeunit::"PT Worker") then;
        AfterTemporary();
    end;

    procedure PutByKeyword(var R: Record "PT Row" temporary)
    begin
        R.Insert();
    end;

    procedure TemporaryByKeyword()
    var
        Temp: Record "PT Row" temporary;
    begin
        PutByKeyword(Temp);
        AfterTemporaryByKeyword();
    end;

    local procedure AfterTemporaryByKeyword()
    begin
    end;

    procedure Stored()
    var
        Row: Record "PT Row";
    begin
        Put(Row);
        if Codeunit.Run(Codeunit::"PT Worker") then;
        AfterStored();
    end;

    procedure Both()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        Put(Temp);
        Put(Row);
        if Codeunit.Run(Codeunit::"PT Worker") then;
        AfterBoth();
    end;

    procedure HandedOn(var R: Record "PT Row")
    begin
        Put(R);
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    procedure BesideACallNobodyFollows(X: RecordRef)
    var
        Temp: Record "PT Row" temporary;
        Shadow: Record "PT Shadow" temporary;
    begin
        Put(Temp);
        if Shadow.Get(X) then;
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    procedure InterfaceTemporary(Sink: Interface "PT Sink")
    var
        Temp: Record "PT Row" temporary;
    begin
        Sink.Take(Temp);
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    procedure InterfaceStored(Sink: Interface "PT Sink")
    var
        Row: Record "PT Row";
    begin
        Sink.Take(Row);
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    // What the page's trigger writes is its own.
    procedure OpensAPage()
    var
        Temp: Record "PT Row" temporary;
    begin
        Page.Run(Page::"PT Page", Temp);
        if Codeunit.Run(Codeunit::"PT Worker") then;
    end;

    procedure WritesItLater()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        Put(Temp);
        AfterTemporaryBeforeStored();
        Row.Insert();
    end;

    procedure PutTwo(var A: Record "PT Row"; var B: Record "PT Row")
    begin
        if A.FindFirst() then;
        B.Insert();
    end;

    procedure PutEach(var A: Record "PT Row"; var B: Record "PT Row")
    begin
        A.Insert();
        B.Insert();
    end;

    procedure Mixed()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        PutTwo(Temp, Row);
        AfterMixed();
    end;

    procedure StoredSource()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        PutTwo(Row, Temp);
        if Codeunit.Run(Codeunit::"PT Worker") then;
        AfterStoredSource();
    end;

    procedure StoredTarget()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        PutTwo(Temp, Row);
        if Codeunit.Run(Codeunit::"PT Worker") then;
        AfterStoredTarget();
    end;

    // The parameters change places on the way down.
    procedure PutTurned(var A: Record "PT Row"; var B: Record "PT Row"; Depth: Integer)
    begin
        if Depth = 0 then
            exit;
        B.Insert();
        PutTurned(B, A, Depth - 1);
    end;

    procedure Turned()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        PutTurned(Row, Temp, 2);
        AfterTurned();
    end;

    procedure ByItsMethod()
    var
        Temp: Record "PT Row" temporary;
    begin
        Temp.Keep();
        AfterItsMethod();
    end;

    procedure ByItsMethodStored()
    var
        Row: Record "PT Row";
    begin
        Row.Keep();
        AfterItsMethodStored();
    end;

    local procedure AfterStoredTarget()
    begin
    end;

    local procedure AfterTurned()
    begin
    end;

    local procedure AfterItsMethod()
    begin
    end;

    local procedure AfterItsMethodStored()
    begin
    end;

    procedure EachWritten()
    var
        Temp: Record "PT Row" temporary;
        Row: Record "PT Row";
    begin
        PutEach(Row, Temp);
        if Codeunit.Run(Codeunit::"PT Worker") then;
        AfterEachWritten();
    end;

    local procedure AfterStoredSource()
    begin
    end;

    local procedure AfterEachWritten()
    begin
    end;

    // From here on: a routine that writes through its own parameter before the call.
    procedure OwnStored(var R: Record "PT Row")
    begin
        R.Insert();
        AfterOwnStored();
    end;

    procedure OwnTemporary(var R: Record "PT Row")
    begin
        R.Insert();
        AfterOwnTemporary();
    end;

    procedure OwnTemporaryByKeyword(var R: Record "PT Row" temporary)
    begin
        R.Insert();
        AfterOwnTemporaryByKeyword();
    end;

    procedure OwnBoth(var R: Record "PT Row")
    begin
        R.Insert();
        AfterOwnBoth();
    end;

    procedure OwnUncalled(var R: Record "PT Row")
    begin
        R.Insert();
        AfterOwnUncalled();
    end;

    procedure OwnUncalledByKeyword(var R: Record "PT Row" temporary)
    begin
        R.Insert();
        AfterOwnUncalledByKeyword();
    end;

    local procedure AfterOwnUncalledByKeyword()
    begin
    end;

    procedure OnwardTemporary(var R: Record "PT Row")
    begin
        Put(R);
        AfterOnwardTemporary();
    end;

    // An earlier pass of the loop wrote.
    procedure LoopTemporary(var R: Record "PT Row")
    var
        I: Integer;
    begin
        for I := 1 to 3 do begin
            AfterLoopTemporary();
            R.Insert();
        end;
    end;

    procedure LoopUncalled(var R: Record "PT Row")
    var
        I: Integer;
    begin
        for I := 1 to 3 do begin
            AfterLoopUncalled();
            R.Insert();
        end;
    end;

    // The loop is the caller's.
    procedure WritesAfterTheCall(var R: Record "PT Row")
    begin
        BeforeTheWrite();
        R.Insert();
    end;

    procedure LoopsOverIt()
    var
        Temp: Record "PT Row" temporary;
        I: Integer;
    begin
        for I := 1 to 3 do
            WritesAfterTheCall(Temp);
    end;

    local procedure BeforeTheWrite()
    begin
    end;

    local procedure AfterLoopTemporary()
    begin
    end;

    local procedure AfterLoopUncalled()
    begin
    end;

    procedure OnwardUncalled(var R: Record "PT Row")
    begin
        Put(R);
        AfterOnwardUncalled();
    end;

    procedure Hands()
    var
        Temp: Record "PT Row" temporary;
    begin
        // First: what a parameter without the keyword takes stays undecided for every call after it.
        OwnTemporaryByKeyword(Temp);
        OwnTemporary(Temp);
        OwnBoth(Temp);
        OnwardTemporary(Temp);
        LoopTemporary(Temp);
    end;

    procedure HandsStored()
    var
        Row: Record "PT Row";
    begin
        OwnStored(Row);
    end;

    procedure HandsStoredToBoth()
    var
        Row: Record "PT Row";
    begin
        OwnBoth(Row);
    end;

    local procedure AfterOwnStored()
    begin
    end;

    local procedure AfterOwnTemporary()
    begin
    end;

    local procedure AfterOwnTemporaryByKeyword()
    begin
    end;

    local procedure AfterOwnBoth()
    begin
    end;

    local procedure AfterOwnUncalled()
    begin
    end;

    local procedure AfterOnwardTemporary()
    begin
    end;

    local procedure AfterOnwardUncalled()
    begin
    end;

    local procedure AfterTemporaryBeforeStored()
    begin
    end;

    local procedure AfterMixed()
    begin
    end;

    local procedure AfterTemporary()
    begin
    end;

    local procedure AfterStored()
    begin
    end;

    local procedure AfterBoth()
    begin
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
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("app.json"),
        r#"{"id":"37373737-0000-4000-8000-000000000077","name":"PT","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/a.al"), SOURCE).unwrap();
    root.to_str().unwrap().to_string()
}

/// `CopyLinks` writes the Record Link table through its own record, so a temporary `Record Link`
/// handed over beside it says nothing of that write.
/// Break (2026-12-24): `Scratch::add` keeps the parameter of a Record Link write -> `no`.
#[test]
fn a_link_write_is_not_judged_by_a_temporary_record_link() {
    const SYSTEM: &str = "8874ed3a-0643-4247-9ced-7a7002f7135d";
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{"id":"37373737-0000-4000-8000-000000000079","name":"PL","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{SYSTEM}","name":"System","publisher":"Microsoft","version":"28.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":2000000068,"Name":"Record Link","Fields":[{{"Id":1,"Name":"Link ID","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{SYSTEM}","Name":"System","Publisher":"Microsoft","Version":"28.0.0.0"}}"#
    );
    crate::symbol_app::write_symbol_app(
        &dir.path().join(".alpackages/Microsoft_System_28.0.0.0.app"),
        SYSTEM,
        "System",
        "28.0.0.0",
        &symbols,
    );
    std::fs::write(
        dir.path().join("src/a.al"),
        r#"table 50795 "PL Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50796 "PL Ops"
{
    procedure Links()
    var
        TempLink: Record "Record Link" temporary;
        Stored: Record "PL Row";
    begin
        Put(TempLink, Stored);
        After();
    end;

    local procedure Put(var Link: Record "Record Link"; var Target: Record "PL Row")
    var
        Source: Record "PL Row";
    begin
        Link.Insert();
        Target.CopyLinks(Source);
    end;

    local procedure After()
    begin
    end;
}
"#,
    )
    .unwrap();
    let question = "callers-have-pending-writes";
    let doc = alsem_json(&["prove", &ws, "PL Ops.After", question, "--no-dependents"]);
    assert_eq!(doc["payload"]["result"]["answer"], "yes", "{doc:#}");
}

#[test]
fn d50_counts_no_write_to_the_callers_temporary_record() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let d50 = "d50-checked-run-implicit-commit";
    let doc = alsem_json(&["analyze", &ws, "--detector", d50, "--scope", "all"]);
    let findings = doc["payload"]["findings"].as_array().unwrap();
    let mut wrong = Vec::new();
    // What d50 says is pending at the routine's checked run; `None`: it reports nothing there.
    for (routine, pending) in [
        ("Temporary", None),
        ("Stored", Some("PT Row")),
        ("Both", Some("PT Row")),
        ("HandedOn", Some("PT Row")),
        ("BesideACallNobodyFollows", Some("PT Row")),
        ("InterfaceTemporary", None),
        ("InterfaceStored", Some("PT Row")),
        ("OpensAPage", Some("PT Row")),
        ("CalleeStoresItToo", Some("PT Row")),
        ("RaisesWithTemporary", None),
        ("RaisesWithStored", Some("PT Row")),
        ("StoredSource", None),
        ("StoredTarget", Some("PT Row")),
        ("EachWritten", Some("PT Row")),
    ] {
        let cause = findings
            .iter()
            .find(|f| f["primaryLocation"]["routineName"] == routine)
            .map(|f| f["rootCause"].as_str().unwrap());
        let right = match (cause, pending) {
            (None, None) => true,
            (Some(c), Some(p)) => c.contains(p),
            _ => false,
        };
        if !right {
            wrong.push(format!("{routine}: want {pending:?}, got {cause:?}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// `digest` does not take the author's word for a `var` parameter declared `temporary`: what its
/// Commit says of the transaction fits what `prove` answers for the same procedure.
///
/// Breaks (2026-12-24): no `pending_in_buffer` branch in `tx_context_map` -> `Keep` has no known
/// writes; `undisputed_keyword_params` keeps a parameter handed a stored record -> `KeepStored`.
#[test]
fn a_digests_commit_fits_proves_answer_for_the_callers_buffer() {
    const SOURCE: &str = r#"table 50790 "PD Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50791 "PD Ops"
{
    procedure Keep(var Buf: Record "PD Row" temporary)
    begin
        Buf.Insert();
        Commit();
    end;

    procedure KeepStored(var Buf: Record "PD Row" temporary)
    begin
        Buf.Insert();
        Commit();
    end;

    procedure HandsAStoredOne()
    var
        Stored: Record "PD Row";
    begin
        KeepStored(Stored);
    end;

    procedure KeepOwn()
    var
        TempOwn: Record "PD Row" temporary;
    begin
        TempOwn.Insert();
        Commit();
    end;

    procedure KeepCopy(var Buf: Record "PD Row" temporary)
    var
        Stored: Record "PD Row";
    begin
        PutSecond(Stored, Buf);
        Commit();
    end;

    procedure KeepTarget(var Buf: Record "PD Row" temporary)
    var
        Stored: Record "PD Row";
    begin
        PutSecond(Buf, Stored);
        Commit();
    end;

    procedure KeepEach(var Buf: Record "PD Row" temporary)
    var
        Stored: Record "PD Row";
    begin
        PutEach(Stored, Buf);
        Commit();
    end;

    procedure PutSecond(var A: Record "PD Row"; var B: Record "PD Row")
    begin
        if A.FindFirst() then;
        B.Insert();
    end;

    procedure PutEach(var A: Record "PD Row"; var B: Record "PD Row")
    begin
        A.Insert();
        B.Insert();
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    std::fs::write(dir.path().join("src/a.al"), SOURCE).unwrap();
    let mut wrong = Vec::new();
    for (routine, context, reason, answer) in [
        (
            "Keep",
            "unknown",
            Some("temp-state-depends-on-caller"),
            "unknown",
        ),
        ("KeepStored", "span-has-known-writes", None, "yes"),
        ("KeepOwn", "span-has-no-known-writes", None, "no"),
        (
            "KeepCopy",
            "unknown",
            Some("temp-state-depends-on-caller"),
            "unknown",
        ),
        ("KeepTarget", "span-has-known-writes", None, "yes"),
        ("KeepEach", "span-has-known-writes", None, "yes"),
    ] {
        let selector = format!("PD Ops.{routine}");
        let digest = alsem_json(&["digest", &ws, "--routine", &selector]);
        let effects = digest["payload"]["effects"].as_object();
        let commit = effects
            .unwrap_or_else(|| panic!("{routine}: {digest:#}"))
            .values()
            .find(|e| e["type"] == "COMMIT")
            .unwrap_or_else(|| panic!("{routine}: no COMMIT row: {digest:#}"));
        let got = &commit["transactionContext"];
        let why = commit
            .get("transactionContextReason")
            .and_then(|r| r.as_str());
        if got != context || why != reason {
            wrong.push(format!("digest {routine}: {got} {why:?}"));
        }
        let prove = alsem_json(&["prove", &ws, &selector, "writes-table:PD Row"]);
        let got = &prove["payload"]["result"]["answer"];
        if got != answer {
            wrong.push(format!("prove {routine}: {got}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn callers_have_no_pending_write_to_their_temporary_record() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let mut wrong = Vec::new();
    for (routine, want) in [
        // A temporary record rules the write out only where the parameter written has the keyword.
        // Breaks: b54 (at the call), b55 (what the callers hand over), b56 (nor with the keyword).
        ("AfterTemporary", "unknown"),
        ("AfterTemporaryByKeyword", "no"),
        ("AfterStored", "yes"),
        ("AfterBoth", "yes"),
        ("AfterTemporaryBeforeStored", "unknown"),
        ("AfterMixed", "yes"),
        // Only the parameter that is written counts. Break (2026-12-24): no `written` check in
        // `written_through_arguments` -> this row, d50's and the two detector rows "a stored source".
        ("AfterStoredSource", "unknown"),
        ("AfterStoredTarget", "yes"),
        ("AfterEachWritten", "yes"),
        ("AfterTurned", "yes"),
        ("AfterItsMethod", "unknown"),
        ("AfterItsMethodStored", "yes"),
        ("AfterOwnStored", "yes"),
        ("AfterOwnTemporary", "unknown"),
        ("AfterOwnTemporaryByKeyword", "no"),
        ("AfterOwnBoth", "yes"),
        ("AfterOwnUncalled", "unknown"),
        // Nobody calls it, so the keyword alone is no proof.
        ("AfterOwnUncalledByKeyword", "unknown"),
        ("AfterOnwardTemporary", "unknown"),
        ("AfterOnwardUncalled", "unknown"),
        ("AfterLoopTemporary", "unknown"),
        ("AfterLoopUncalled", "unknown"),
        ("BeforeTheWrite", "unknown"),
        ("PT Shadow Row.AfterMaybeCall", "unknown"),
        ("PT In Temporary.OnInsert", "unknown"),
        ("PT In Undecided.OnInsert", "unknown"),
        ("PT In Stored.OnInsert", "yes"),
    ] {
        let selector = match routine.contains('.') {
            true => routine.to_string(),
            false => format!("PT Ops.{routine}"),
        };
        let question = "callers-have-pending-writes";
        let doc = alsem_json(&["prove", &ws, &selector, question, "--no-dependents"]);
        let answer = &doc["payload"]["result"]["answer"];
        if answer != want {
            wrong.push(format!("{routine}: want {want}, got {answer}"));
        }
        if routine == "AfterBoth" {
            // The write it names is the stored one, not the temporary one before it.
            let line = doc["payload"]["result"]["evidence"][0]["evidence"]["line"].as_u64();
            let named = SOURCE.lines().nth(line.unwrap() as usize - 1).unwrap();
            if named.trim() != "Put(Row);" {
                wrong.push(format!("AfterBoth names {named}"));
            }
        }
    }
    // Another app may call the public `OwnTemporaryByKeyword` with a stored record.
    let question = "callers-have-pending-writes";
    let doc = alsem_json(&["prove", &ws, "PT Ops.AfterOwnTemporaryByKeyword", question]);
    let answer = &doc["payload"]["result"]["answer"];
    if answer != "unknown" {
        wrong.push(format!("callers in other apps: want unknown, got {answer}"));
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// The workspace hands `PD Lib` temporary records only. What the dependency's own code hands it is
/// not in the model's kept calls, so those alone never prove a `no`. Break: b58, here and in the next
/// test.
#[test]
fn a_dependencys_own_callers_may_hand_over_a_stored_record() {
    const DEP: &str = r#"table 50870 "PD Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50871 "PD Lib"
{
    procedure FillCalled(var Row: Record "PD Row" temporary)
    begin
        Row.Insert();
        OnAfterFillCalled();
    end;

    procedure FillUncalled(var Row: Record "PD Row" temporary)
    begin
        Row.Insert();
        OnAfterFillUncalled();
    end;

    [IntegrationEvent(false, false)]
    procedure OnAfterFillCalled()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnAfterFillUncalled()
    begin
    end;
}
codeunit 50872 "PD Own"
{
    procedure Called()
    var
        Row: Record "PD Row";
        Lib: Codeunit "PD Lib";
    begin
        Lib.FillCalled(Row);
    end;

    procedure Uncalled()
    var
        Row: Record "PD Row";
        Lib: Codeunit "PD Lib";
    begin
        Lib.FillUncalled(Row);
    end;
}
"#;
    const WS: &str = r#"codeunit 50880 "PD Ws"
{
    procedure Start()
    var
        TempRow: Record "PD Row" temporary;
        Lib: Codeunit "PD Lib";
        Own: Codeunit "PD Own";
    begin
        Lib.FillCalled(TempRow);
        Lib.FillUncalled(TempRow);
        Own.Called();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PD Lib", 'OnAfterFillCalled', '', false, false)]
    local procedure AfterCalled()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PD Lib", 'OnAfterFillUncalled', '', false, false)]
    local procedure AfterUncalled()
    begin
    end;
}
"#;
    let dep_ref = r#"{"id":"37373737-0000-4000-8000-000000000078","name":"PD","publisher":"t","version":"1.0.0.0"}"#;
    let ws_app = format!(
        r#"{{"id":"37373737-0000-4000-8000-000000000079","name":"PW","publisher":"t","version":"1.0.0.0","dependencies":[{dep_ref}]}}"#
    );
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("dep/app.json", dep_ref),
        ("dep/src/a.al", DEP),
        ("ws/app.json", &ws_app),
        ("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#),
        ("ws/src/a.al", WS),
    ] {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let ws = dir.path().join("ws");
    let ws = ws.to_str().unwrap();
    let got = ["AfterCalled", "AfterUncalled"].map(|routine| {
        let selector = format!("PD Ws.{routine}");
        let question = "callers-have-pending-writes";
        let doc = alsem_json(&["prove", ws, &selector, question, "--no-dependents"]);
        let answer = &doc["payload"]["result"]["answer"];
        answer.as_str().unwrap_or("none").to_string()
    });
    // The model reads `Called`'s body, which hands over a stored record; `Uncalled`'s it does not.
    assert_eq!(got, ["yes", "unknown"]);
}

/// A dependency that ships symbols only may call the workspace's `Take` through its own interface,
/// with a record nobody sees. `Other` it cannot name.
#[test]
fn a_symbol_only_dependency_may_call_through_its_interface() {
    const SYMBOLS: &str = r#"{"RuntimeVersion":"15.0",
"Tables":[{"Id":50890,"Name":"PS Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}],"Keys":[{"Name":"PK","FieldNames":["K"]}]}],
"Interfaces":[{"Name":"PS Sink","Methods":[{"Name":"Take","Parameters":[{"Name":"R","IsVar":true,"TypeDefinition":{"Name":"Record","Temporary":true,"Subtype":{"Name":"PS Row","Id":50890}}}]}]}]}"#;
    const WS: &str = r#"codeunit 50895 "PS Impl" implements "PS Sink"
{
    procedure Take(var R: Record "PS Row" temporary)
    begin
        R.Insert();
        AfterTake();
    end;

    procedure Other(var R: Record "PS Row" temporary)
    begin
        R.Insert();
        AfterOther();
    end;

    local procedure AfterTake()
    begin
    end;

    local procedure AfterOther()
    begin
    end;
}
codeunit 50896 "PS Ws"
{
    procedure Start()
    var
        TempRow: Record "PS Row" temporary;
        Impl: Codeunit "PS Impl";
    begin
        Impl.Take(TempRow);
        Impl.Other(TempRow);
    end;
}
"#;
    const DEP_GUID: &str = "37373737-0000-4000-8000-000000000088";
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"37373737-0000-4000-8000-000000000089","name":"PSW","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{DEP_GUID}","name":"PS","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("a.al"), WS).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_PS_1.0.0.0.app"),
        DEP_GUID,
        "PS",
        "1.0.0.0",
        SYMBOLS,
        &[],
        "",
    );
    let got = ["AfterTake", "AfterOther"].map(|routine| {
        let selector = format!("PS Impl.{routine}");
        let question = "callers-have-pending-writes";
        let ws = ws.to_str().unwrap();
        let doc = alsem_json(&["prove", ws, &selector, question, "--no-dependents"]);
        let result = &doc["payload"]["result"];
        // Both are `unknown`: the interface's method has no body, so the walk lets it call anything.
        // Only the write on the way there tells whether the record counts as temporary.
        assert_eq!(result["answer"], "unknown", "{result:#}");
        let blockers = result["blockedBy"].as_array().unwrap();
        blockers.iter().any(|b| b["kind"] == "effects-incomplete")
    });
    assert_eq!(got, [true, false]);
}

/// The walk sees one run of a trigger or a loop's body, so an earlier pass may have written a stored
/// record (ENG-1095). Where only an interface's parameter list, or the text of a body that `#if`
/// splits, says that a write before the call goes to a temporary record, that is no `no`. Breaks: brk
/// b59 (no such rule), b60 (split bodies left out), b62 (another subscriber's write left out), b63 (only
/// the routine itself, not its callers).
#[test]
fn a_temporary_record_deeper_down_makes_no_no() {
    const SPLIT: &str = "\n#if PWX\nif T.IsEmpty() then begin\n#else\nif not T.IsEmpty() then \
                         begin\n#endif\nT.Modify(); end;\n";
    let own_split = format!("{SPLIT} Walk();");
    // A codeunit, its procedure's body, and the answer for its `Walk`.
    let rows = [
        ("Interface", "Help.ByInterface(); Walk();", "unknown"),
        ("Deeper", "Help.Outer(); Walk();", "unknown"),
        ("Trigger", "T.Insert(true); Walk();", "unknown"),
        ("Split", "Help.BySplit(); Walk();", "unknown"),
        // Here the order of the statements is not known, which says enough.
        ("OwnSplit", &own_split, "unknown"),
        // A Commit that a caller's [CommitBehavior] may stop.
        ("Commits", "Commit(); Help.Outer(); Walk();", "unknown"),
        (
            "Loop",
            "for I := 1 to 2 do begin Walk(); Help.Outer(); end;",
            "unknown",
        ),
        (
            "SplitLoop",
            "for I := 1 to 2 do begin Walk(); Help.BySplit(); end;",
            "unknown",
        ),
        // The implementation asks for a temporary record, or the call says who writes.
        ("Keyword", "Help.ByKeyword(); Walk();", "no"),
        ("Call", "Help.ByCall(); Walk();", "no"),
        ("After", "Walk(); Help.Outer();", "no"),
    ];
    let mut source = r#"
table 50900 "PW Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50901 "PW Fires"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    trigger OnInsert()
    var
        Help: Codeunit "PW Help";
    begin
        Help.Outer();
    end;
}
table 50902 "PW Shown"
{
    fields
    {
        field(1; K; Integer)
        {
            trigger OnValidate() begin Modify(); Walk(); end;
        }
    }
    keys { key(PK; K) { } }
    local procedure Walk() begin end;
}
page 50902 "PW Card"
{
    PageType = Card;
    SourceTable = "PW Shown";
    layout { area(Content) { field(K; Rec.K) { } } }
}
interface "PW Sink" { procedure Take(var C: Record "PW Row"); }
codeunit 50900 "PW Impl" implements "PW Sink"
{
    procedure Take(var C: Record "PW Row") begin C.Modify(); end;
}
interface "PW Buffer" { procedure Fill(var C: Record "PW Row" temporary); }
codeunit 50901 "PW Filler" implements "PW Buffer"
{
    procedure Fill(var C: Record "PW Row" temporary) begin C.Modify(); end;
}
codeunit 50902 "PW Help"
{
    procedure ByInterface()
    var
        T: Record "PW Row" temporary;
        Impl: Codeunit "PW Impl";
        Sink: Interface "PW Sink";
    begin
        Sink := Impl;
        Sink.Take(T);
    end;

    procedure Outer() begin ByInterface(); end;

    procedure ByKeyword()
    var
        T: Record "PW Row" temporary;
        Filler: Codeunit "PW Filler";
        Buffer: Interface "PW Buffer";
    begin
        Buffer := Filler;
        Buffer.Fill(T);
    end;

    procedure ByCall()
    var
        T: Record "PW Row" temporary;
    begin
        T.Modify();
        Change(T);
    end;

    local procedure Change(var C: Record "PW Row") begin C.Modify(); end;

    procedure BySplit()
    var
        T: Record "PW Row" temporary;
    begin
"#
    .to_string();
    source += &format!("{SPLIT}\n    end;\n}}\n");
    for (n, (name, body, _)) in rows.iter().enumerate() {
        let table = if *name == "Trigger" {
            "PW Fires"
        } else {
            "PW Row"
        };
        source += &format!(
            "codeunit {} \"PW {name}\"\n{{\n    procedure Go()\n    var\n        T: Record \"{table}\" \
             temporary;\n        Help: Codeunit \"PW Help\";\n        I: Integer;\n    begin\n        \
             {body}\n    end;\n\n    local procedure Walk() begin end;\n}}\n",
            50910 + n
        );
    }
    source += r#"
codeunit 50903 "PW Sibling"
{
    procedure Go() begin OnDone(); end;

    [IntegrationEvent(false, false)]
    local procedure OnDone() begin end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PW Sibling", 'OnDone', '', false, false)]
    local procedure Asked() begin Walk(); end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PW Sibling", 'OnDone', '', false, false)]
    local procedure MayRunFirst()
    var
        Help: Codeunit "PW Help";
    begin
        Help.Outer();
    end;

    local procedure Walk() begin end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"37373737-0000-4000-8000-000000000091","name":"PW","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("a.al"), source).unwrap();
    let ws = dir.path().to_str().unwrap();
    let mut wrong = Vec::new();
    // ENG-1081: a user may have changed the field on the page, so `yes` would be right.
    // Another subscriber of the event may run first.
    let more = [("Shown", "", "unknown"), ("Sibling", "", "unknown")];
    for (name, _, want) in rows.iter().chain(&more) {
        let selector = format!("PW {name}.Walk");
        let question = "callers-have-pending-writes";
        let doc = alsem_json(&["prove", ws, &selector, question, "--no-dependents"]);
        let result = &doc["payload"]["result"];
        let says_why = result["blockedBy"]
            .to_string()
            .contains("that may be temporary");
        let other_reason = ["OwnSplit", "Shown", "Sibling"].contains(name);
        if result["answer"] != *want || says_why != (*want == "unknown" && !other_reason) {
            wrong.push(format!("{name}, want {want}: {result:#}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A raise of a `local` event from a body that `#if` splits proves nothing of the subscriber's parameter,
/// so its write is no reason for a `no` (ENG-1095, as above). Break: brk b64 (such a raise counts as any
/// other).
#[test]
fn a_raise_from_a_split_body_proves_no_temporary_record() {
    let codeunit = |n: u32, name: &str, params: &str, own: &str, handed: &str, go: &str| {
        format!(
            r#"
codeunit {n} "PY {name}"
{{
    procedure Go()
    var
        T: Record "PY Row" temporary;
    begin
        {go}(T);
        Walk();
    end;

    procedure Other({params})
    {own}
    begin
#if PYX
        if {handed}.IsEmpty() then begin
#else
        if not {handed}.IsEmpty() then begin
#endif
            OnFill({handed});
        end;
    end;

    [IntegrationEvent(false, false)]
    local procedure OnFill(var R: Record "PY Row") begin end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PY {name}", 'OnFill', '', false, false)]
    local procedure Fill(var R: Record "PY Row") begin R.Modify(); end;

    local procedure Walk() begin end;
}}
"#
        )
    };
    let table =
        "table 50930 \"PY Row\" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }";
    let own = "var T: Record \"PY Row\" temporary;";
    let param = "var C: Record \"PY Row\" temporary";
    let source = [
        table.to_string(),
        codeunit(50930, "Raised", "", own, "T", "OnFill"),
        codeunit(50931, "Called", param, "", "C", "Fill"),
    ]
    .concat();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"37373737-0000-4000-8000-000000000092","name":"PY","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("a.al"), source).unwrap();
    let ws = dir.path().to_str().unwrap();
    let got = ["PY Raised.Walk", "PY Called.Walk"].map(|selector| {
        let question = "callers-have-pending-writes";
        let doc = alsem_json(&["prove", ws, selector, question, "--no-dependents"]);
        let answer = doc["payload"]["result"]["answer"].as_str();
        answer.unwrap().to_string()
    });
    assert_eq!(got, ["unknown", "unknown"]);
}

/// Nobody can tell which `Walk` runs for `0`, so the one asked about may get the stored record: no `no`
/// that rests on the caller seen. The `Commit` keeps the walk from meeting that call. Break: brk b40.
#[test]
fn a_call_to_one_of_two_overloads_may_hand_over_a_stored_record() {
    let answer = |last: &str, writes_first: bool| {
        let writes = "procedure Walk(var C: Record \"PV Row\" temporary; N: Decimal) \
                      begin Commit(); C.Insert(); Root(); end;";
        let other = "procedure Walk(var C: Record \"PV Row\"; N: BigInteger) begin end;";
        let (a, b) = if writes_first {
            (writes, other)
        } else {
            (other, writes)
        };
        let source = format!(
            r#"table 50860 "PV Row" {{ fields {{ field(1; K; Integer) {{ }} }} }}
codeunit 50861 "PV Busy"
{{
    {a}
    {b}
    local procedure Root() begin end;
}}
codeunit 50862 "PV Caller"
{{
    procedure Known()
    var
        TempC: Record "PV Row" temporary;
        Busy: Codeunit "PV Busy";
    begin
        Busy.Walk(TempC, 1.5);
    end;

    procedure Last()
    var
        C: Record "PV Row";
        TempC: Record "PV Row" temporary;
        Busy: Codeunit "PV Busy";
    begin
        {last}
    end;
}}
"#
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"37373737-0000-4000-8000-000000000090","name":"PV","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("a.al"), source).unwrap();
        let ws = dir.path().to_str().unwrap();
        let question = "callers-have-pending-writes";
        let doc = alsem_json(&["prove", ws, "PV Busy.Root", question, "--no-dependents"]);
        doc["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for writes_first in [true, false] {
        assert_eq!(answer("Busy.Walk(C, 0);", writes_first), "unknown");
        assert_eq!(answer("Busy.Walk(TempC, 2.5);", writes_first), "no");
        assert_eq!(answer("Busy.Walk(C, 2.5);", writes_first), "yes");
    }
}
