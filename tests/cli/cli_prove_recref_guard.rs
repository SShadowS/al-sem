//! G34: `prove` follows the table a RecordRef holds into `if R.Number <>
//! Database::"T" then exit;`, through `GetTable`, `Duplicate()`, parameters and
//! a codeunit global of an instance the caller owns
//! (`literal_reach` + `recref_flow`).
//!
//! `NoteCrate` writes the log only for a crate. A pallet reaches it along each of
//! those ways, and the answer must not be a `yes` that rests on the check alone.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50400 "RG Crate" { fields { field(1; K; Integer) { } } }
table 50401 "RG Pallet" { fields { field(1; K; Integer) { } } }
table 50402 "RG Log" { fields { field(1; K; Integer) { } } }
codeunit 50403 "RG Scale"
{
    var
        OnScale: RecordRef;
        Turns: Integer;

    procedure PutOn(var CargoRef: RecordRef)
    begin
        Turns += 1;
        OnScale := CargoRef;
    end;

    procedure Weigh(Goods: Variant)
    var
        CargoRef: RecordRef;
        Desk: Codeunit "RG Desk";
    begin
        CargoRef.GetTable(Goods);
        if Turns > 0 then
            CargoRef := OnScale.Duplicate();
        Desk.NoteCrate(CargoRef);
    end;
}
codeunit 50404 "RG Desk"
{
    // Closing the record after the check changes nothing for the check.
    procedure NoteCrate(var Parcel: RecordRef)
    var
        Log: Record "RG Log";
    begin
        if Parcel.Number <> Database::"RG Crate" then
            exit;
        Log.Insert();
        Parcel.Close();
    end;

    procedure AnnounceAndNote(Goods: Variant)
    var
        CargoRef: RecordRef;
    begin
        CargoRef.GetTable(Goods);
        OnArrival(CargoRef);
        NoteCrate(CargoRef);
    end;

    // G43: the set form of the check.
    procedure NoteListed(Parcel: RecordRef)
    var
        Log: Record "RG Log";
    begin
        if not (Parcel.Number in [Database::"RG Log", Database::"RG Crate"]) then
            exit;
        Log.Insert();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnArrival(var Parcel: RecordRef)
    begin
    end;
}
codeunit 50405 "RG Swapper"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"RG Desk", 'OnArrival', '', false, false)]
    local procedure SwapOnArrival(var Parcel: RecordRef)
    begin
        Parcel.Open(Database::"RG Crate");
    end;
}
codeunit 50406 "RG Yard"
{
    procedure CrateWeighed(var Crate: Record "RG Crate")
    var
        Scale: Codeunit "RG Scale";
        CargoRef: RecordRef;
    begin
        CargoRef.GetTable(Crate);
        Scale.PutOn(CargoRef);
        Scale.Weigh(Crate);
    end;

    procedure PalletWeighed(var Pallet: Record "RG Pallet")
    var
        Scale: Codeunit "RG Scale";
        CargoRef: RecordRef;
    begin
        CargoRef.GetTable(Pallet);
        Scale.PutOn(CargoRef);
        Scale.Weigh(Pallet);
    end;

    procedure PalletSwappedOnScale(var Pallet: Record "RG Pallet")
    var
        Scale: Codeunit "RG Scale";
        CargoRef: RecordRef;
    begin
        CargoRef.GetTable(Pallet);
        Scale.PutOn(CargoRef);
        Swap(CargoRef);
        Scale.Weigh(Pallet);
    end;

    procedure PalletSwappedByTwin(var Pallet: Record "RG Pallet")
    var
        Scale: Codeunit "RG Scale";
        CargoRef: RecordRef;
    begin
        CargoRef.GetTable(Pallet);
        SwapTwin(CargoRef);
        Scale.PutOn(CargoRef);
        Scale.Weigh(Pallet);
    end;

    procedure PalletAnnounced(var Pallet: Record "RG Pallet")
    var
        Desk: Codeunit "RG Desk";
    begin
        Desk.AnnounceAndNote(Pallet);
    end;

    procedure PalletListed(var Pallet: Record "RG Pallet")
    var
        CargoRef: RecordRef;
        Desk: Codeunit "RG Desk";
    begin
        CargoRef.GetTable(Pallet);
        Desk.NoteListed(CargoRef);
    end;

    procedure CrateListed(var Crate: Record "RG Crate")
    var
        CargoRef: RecordRef;
        Desk: Codeunit "RG Desk";
    begin
        CargoRef.GetTable(Crate);
        Desk.NoteListed(CargoRef);
    end;

    local procedure Swap(var CargoRef: RecordRef)
    begin
        CargoRef.Open(Database::"RG Crate");
    end;

    local procedure SwapTwin(CargoRef: RecordRef)
    var
        Twin: RecordRef;
    begin
        Twin := CargoRef;
        Twin.Open(Database::"RG Crate");
    end;
}
"#;

/// G35: Base Application's workflow loop (`ExecuteResponses`) passes one
/// Variant to every response by `var`. `ReleaseDocument` swaps it for the
/// approved record only in its `Database::"Approval Entry"` branch, and
/// `PostDocument` posts only a document. From a requisition batch neither
/// branch can run, however often the loop goes round.
const LOOP_SOURCE: &str = r#"table 50410 "CF Batch"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50411 "CF Approval"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50412 "CF Doc"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50413 "CF Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50414 "CF Responses"
{
    procedure Responses(Variant: Variant)
    var
        Variant1: Variant;
        i: Integer;
    begin
        Variant1 := Variant;
        for i := 1 to 3 do
            Execute(Variant1);
    end;

    local procedure Execute(var Variant: Variant)
    begin
        Inspect(Variant);
        Release(Variant);
        Post(Variant);
    end;

    local procedure Inspect(Variant: Variant)
    var
        Approval: Record "CF Approval";
    begin
        // Its own copy: the caller's Variant keeps what it held.
        Variant := Approval;
    end;

    local procedure Release(var Variant: Variant)
    var
        Approval: Record "CF Approval";
        RecRef: RecordRef;
        TargetRecRef: RecordRef;
    begin
        RecRef.GetTable(Variant);
        case RecRef.Number of
            Database::"CF Approval":
                begin
                    Approval := Variant;
                    TargetRecRef.Open(Database::"CF Doc");
                    Variant := TargetRecRef;
                end;
        end;
    end;

    local procedure Post(Variant: Variant)
    var
        Log: Record "CF Log";
        RecRef: RecordRef;
    begin
        RecRef.GetTable(Variant);
        case RecRef.Number of
            Database::"CF Doc":
                begin
                    Log.Code := 'X';
                    Log.Insert();
                end;
        end;
    end;
}
codeunit 50415 "CF Roots"
{
    procedure FromBatch(var Batch: Record "CF Batch")
    var
        Responses: Codeunit "CF Responses";
    begin
        Responses.Responses(Batch);
    end;

    procedure FromApproval(var Approval: Record "CF Approval")
    var
        Responses: Codeunit "CF Responses";
    begin
        Responses.Responses(Approval);
    end;
}
"#;

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

#[test]
fn a_recordref_number_guard_reads_the_table_the_root_put_in() {
    recordref_guard_answers(SOURCE);
}

/// TLS-43: the same answers when the RecordRefs, the Variants and the alias
/// carry non-ASCII capitals (`ÆCargoRef`, `ØGoods`, `ÅTwin`,
/// `ÉParcel`). `recref_flow` and `literal_reach` look these names up in
/// the L2 rows, which fold with `fold_identifier`; an ASCII-only fold on either
/// side never matches them.
///
/// Discrimination (2026-11-13): `recref_flow::lc` back on `to_ascii_lowercase`
/// fails this test; restored, it passes.
#[test]
fn a_recordref_number_guard_reads_nordic_names_alike() {
    let nordic = SOURCE
        .replace("CargoRef", "ÆCargoRef")
        .replace("Goods", "ØGoods")
        .replace(" Twin", " ÅTwin")
        .replace("Parcel", "ÉParcel");
    assert_ne!(nordic, SOURCE, "precondition: the names were renamed");
    recordref_guard_answers(&nordic);
}

fn recordref_guard_answers(source: &str) {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"34343434-0000-4000-8000-000000000034","name":"RG","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), source).unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let prove = |name: &str| -> serde_json::Value {
        let id = inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string();
        alsem(
            t.path(),
            &["prove", "ws", &id, "writes-table:RG Log", "--deterministic"],
        )["payload"]["result"]
            .clone()
    };
    // Precondition: with the guard's own table the log is written. The scale's
    // global holds it (put there before weighing).
    let own = prove("CrateWeighed");
    assert_eq!(own["answer"], "yes", "precondition: {own}");

    // A pallet reaches the guard through the global's Duplicate() and the
    // Variant's GetTable alike, so the write cannot run in fact. ENG-145's
    // sound rule loses that: the scale's global and the Variant parameter may
    // be kept by code the routine cannot see, so a call that may run user code
    // before the guard may rebind them. No code names a crate for them, so it is
    // `unknown`, not `yes` (ENG-1056). Winning the `no` back soundly
    // (interprocedural escape analysis) is ENG-161.
    let pallet = prove("PalletWeighed");
    assert_eq!(pallet["answer"], "unknown", "{pallet}");

    // Rebinding the RecordRef after it went into the global rebinds the
    // global too (`OnScale := CargoRef` shares it): it holds a crate, and BC
    // writes. A called procedure put it into the global, which the engine takes
    // as possible, not as known: no firm `yes` rests on it (ENG-1056; ENG-1063).
    let swapped = prove("PalletSwappedOnScale");
    assert_eq!(swapped["answer"], "unknown", "{swapped}");

    // `Twin := CargoRef` shares the RecordRef, so opening the twin opens
    // the caller's (passed by value, still the same RecordRef).
    let twin = prove("PalletSwappedByTwin");
    assert_eq!(twin["answer"], "yes", "{twin}");

    // A loaded subscriber of an event the RecordRef is passed to may rebind
    // it before the guard.
    let event = prove("PalletAnnounced");
    assert_eq!(event["answer"], "yes", "{event}");

    // G43: `if not (R.Number in [Database::"RG Log", Database::"RG Crate"]) then
    // exit;` lets a crate through and stops a pallet. No call that may run user code comes
    // between filling the RecordRef and the check, and the RecordRef flow reads it at
    // its position (ENG-159 Part A), so the sound rule no longer loses this.
    let listed = prove("CrateListed");
    assert_eq!(listed["answer"], "yes", "precondition: {listed}");
    let stopped = prove("PalletListed");
    assert_eq!(stopped["answer"], "no", "{stopped}");
}

#[test]
fn a_branch_on_the_variants_table_rebinds_it_only_for_that_table() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"35353535-0000-4000-8000-000000000035","name":"CF","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), LOOP_SOURCE).unwrap();
    let inv = alsem(
        t.path(),
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    let prove = |name: &str| -> serde_json::Value {
        let id = inv["payload"]["routineInventory"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["routineName"] == name)
            .unwrap_or_else(|| panic!("precondition: {name} is in the inventory"))
            ["stableRoutineId"]
            .as_str()
            .unwrap()
            .to_string();
        alsem(
            t.path(),
            &["prove", "ws", &id, "writes-table:CF Log", "--deterministic"],
        )["payload"]["result"]
            .clone()
    };
    // Precondition: an approval is swapped for a document on one round of
    // the loop and posted on the next.
    let approval = prove("FromApproval");
    assert_eq!(approval["answer"], "yes", "precondition: {approval}");

    // A batch takes neither branch on any round, so the log is not written in
    // fact; ENG-145's sound rule loses that (a Variant parameter may be kept
    // elsewhere and rebound by the loop's calls). `Release` opens a Doc only
    // once the Variant holds an approval, which nothing puts there: `unknown`,
    // not `yes` (ENG-1056).
    let batch = prove("FromBatch");
    assert_eq!(batch["answer"], "unknown", "{batch}");
}
