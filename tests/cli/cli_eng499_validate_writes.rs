//! ENG-499: d11 reports a `Validate` on a record that was never loaded when the field's `OnValidate`, or a
//! subscriber of the table's validate events, may write the record: the write saves a row built from defaults.
//! A `Validate` whose validation writes nothing, or on a loaded record, stays silent (ENG-185).

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"table 50990 "V Entry"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Direct; Integer)
        {
            trigger OnValidate()
            begin
                Modify();
            end;
        }
        field(3; ViaHelper; Integer)
        {
            trigger OnValidate()
            var
                H: Codeunit "V Helper";
            begin
                H.Save(Rec);
            end;
        }
        field(4; ViaTableProc; Integer)
        {
            trigger OnValidate()
            begin
                SaveMe();
            end;
        }
        field(5; AssignsOnly; Integer)
        {
            trigger OnValidate()
            begin
                K := 2;
            end;
        }
        field(6; BySubscriber; Integer) { }
        field(7; OtherRecord; Integer)
        {
            trigger OnValidate()
            var
                O: Record "V Entry";
            begin
                O.Get(1);
                O.Modify();
            end;
        }
        field(8; ByValueHelper; Integer)
        {
            trigger OnValidate()
            var
                H: Codeunit "V Helper";
            begin
                H.Look(Rec);
            end;
        }
        field(9; Reloads; Integer)
        {
            trigger OnValidate()
            begin
                if Rec.Find() then
                    Rec.Modify();
            end;
        }
        field(10; Inserts; Integer)
        {
            trigger OnValidate()
            begin
                Insert();
            end;
        }
        field(11; BySubBefore; Integer) { }
        field(12; ReloadsByCall; Integer)
        {
            trigger OnValidate()
            begin
                ReloadMe();
                Modify();
            end;
        }
        field(13; ReloadsByCopy; Integer)
        {
            trigger OnValidate()
            var
                O: Record "V Entry";
            begin
                O.Get(1);
                Rec := O;
                Modify();
            end;
        }
        field(14; DeadWrite; Integer)
        {
            trigger OnValidate()
            begin
                Error('stop');
                Modify();
            end;
        }
        field(15; TwoWitnesses; Integer)
        {
            trigger OnValidate()
            var
                H: Codeunit "V Helper";
            begin
                H.Save(Rec);
                Modify();
            end;
        }
        field(16; ExtValidated; Integer) { }
        field(17; R; Integer) { }
        field(18; FieldWriteFirst; Integer)
        {
            trigger OnValidate()
            var
                H: Codeunit "V Helper";
            begin
                H.SaveAfterFieldWrite(Rec);
            end;
        }
        // sol r1 (1): the call that would write never runs.
        field(19; DeadCall; Integer)
        {
            trigger OnValidate()
            begin
                Error('stop');
                SaveMe();
            end;
        }
        // sol r1 (2): the writing trigger and the caller are in opposite `#if` arms (SAFE is not defined).
        field(20; ArmSplit; Integer)
        {
#if SAFE
            trigger OnValidate()
            begin
            end;
#else
            trigger OnValidate()
            begin
                Rec.Modify();
            end;
#endif
        }
        // sol r1 (3): an OnBeforeValidateEvent subscriber loads Rec before the trigger writes it.
        field(21; BeforeLoads; Integer)
        {
            trigger OnValidate()
            begin
                Modify();
            end;
        }
        // sol r1 (4): one record under two `var` names; the helper loads one and writes the other.
        field(22; AliasHand; Integer)
        {
            trigger OnValidate()
            var
                H: Codeunit "V Helper";
            begin
                H.LoadThenSave(Rec, Rec);
            end;
        }
        // sol r1 (5): a firm Clear resets the record before the write.
        field(23; ClearsFirst; Integer)
        {
            trigger OnValidate()
            begin
                Clear(Rec);
                Rec.K := 2;
                Rec.Modify();
            end;
        }
        // sol r1 (T): a reload, then a write through a table procedure.
        field(24; ReloadThenProc; Integer)
        {
            trigger OnValidate()
            begin
                Rec.Get(1);
                SaveMe();
            end;
        }
        // sol r1 (T): a reload, then a write through a helper's `var` parameter.
        field(25; ReloadThenHelper; Integer)
        {
            trigger OnValidate()
            var
                H: Codeunit "V Helper";
            begin
                Rec.Get(1);
                H.Save(Rec);
            end;
        }
        // Fable r3 (P2-A): the trigger reloads Rec through a bare table procedure; an OnAfterValidateEvent
        // subscriber writes the reloaded row.
        field(26; LaterStageReloads; Integer)
        {
            trigger OnValidate()
            begin
                ReloadMe();
            end;
        }
        // Fable r3 (P2-B): one record handed as a table procedure's receiver and as its `var` parameter.
        field(27; ReceiverAlias; Integer)
        {
            trigger OnValidate()
            begin
                LoadAndSave(Rec);
            end;
        }
    }
    keys { key(PK; K) { } }

    procedure SaveMe()
    begin
        Rec.Modify();
    end;

    procedure LoadAndSave(var O: Record "V Entry")
    begin
        O.Get(2);
        Rec.Modify();
    end;

    procedure ReloadMe()
    begin
        Rec.Get(Rec.K);
    end;
}

tableextension 50993 "V Entry Ext" extends "V Entry"
{
    fields
    {
        modify(ExtValidated)
        {
            trigger OnAfterValidate()
            begin
                Rec.Modify();
            end;
        }
    }
}

codeunit 50991 "V Helper"
{
    procedure Save(var R: Record "V Entry")
    begin
        R.Modify();
    end;

    // A field write named like the record (`O.R`) is no reload of `R`.
    procedure SaveAfterFieldWrite(var R: Record "V Entry")
    var
        O: Record "V Entry";
    begin
        O.R := 1;
        R.Modify();
    end;

    procedure Look(R: Record "V Entry")
    begin
        R.Modify();
    end;

    procedure LoadThenSave(var X: Record "V Entry"; var Y: Record "V Entry")
    begin
        X.Get(2);
        Y.Modify();
    end;

    [EventSubscriber(ObjectType::Table, Database::"V Entry", 'OnBeforeValidateEvent', 'BeforeLoads', false, false)]
    local procedure OnBeforeLoads(var Rec: Record "V Entry"; var xRec: Record "V Entry"; CurrFieldNo: Integer)
    begin
        Rec.Get(2);
    end;

    [EventSubscriber(ObjectType::Table, Database::"V Entry", 'OnAfterValidateEvent', 'BySubscriber', false, false)]
    local procedure OnBySubscriber(var Rec: Record "V Entry"; var xRec: Record "V Entry"; CurrFieldNo: Integer)
    begin
        Rec.Modify();
    end;

    [EventSubscriber(ObjectType::Table, Database::"V Entry", 'OnAfterValidateEvent', 'LaterStageReloads', false, false)]
    local procedure OnLaterStageReloads(var Rec: Record "V Entry"; var xRec: Record "V Entry"; CurrFieldNo: Integer)
    begin
        Rec.Modify();
    end;

    [EventSubscriber(ObjectType::Table, Database::"V Entry", 'OnBeforeValidateEvent', 'BySubBefore', false, false)]
    local procedure OnBySubBefore(var Rec: Record "V Entry"; var xRec: Record "V Entry"; CurrFieldNo: Integer)
    begin
        Rec.Modify();
    end;
}

codeunit 50992 "V Mgt"
{
    // Reported: the field's OnValidate modifies the record.
    procedure DirectWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(Direct, 5);
    end;

    // Reported: the OnValidate hands Rec to a helper by var, which modifies it.
    procedure HelperWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ViaHelper, 5);
    end;

    // Reported: the OnValidate calls a table procedure on Rec, which modifies it.
    procedure TableProcWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ViaTableProc, 5);
    end;

    // Reported: a validate-event subscriber modifies its var Rec.
    procedure SubscriberWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(BySubscriber, 5);
    end;

    // Silent: loaded first.
    procedure LoadedFirst()
    var A: Record "V Entry";
    begin
        A.Get(1);
        A.Validate(Direct, 5);
    end;

    // Silent: the OnValidate only assigns fields.
    procedure AssignsOnlyField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(AssignsOnly, 5);
    end;

    // Silent: the OnValidate writes another record of the table.
    procedure OtherRecordField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(OtherRecord, 5);
    end;

    // Silent: the helper takes the record by value; its Modify is on its own copy.
    procedure ByValueField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ByValueHelper, 5);
    end;

    // Silent: the OnValidate reloads the record before it writes it; the row written is the database's.
    procedure ReloadedField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(Reloads, 5);
    end;

    // Reported: Insert is a write too.
    procedure InsertWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(Inserts, 5);
    end;

    // Reported: an OnBeforeValidateEvent subscriber modifies its var Rec.
    procedure BeforeSubscriberWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(BySubBefore, 5);
    end;

    // Reported: a table extension's OnAfterValidate of the field modifies Rec.
    procedure ExtTriggerWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ExtValidated, 5);
    end;

    // Reported, with one evidence path every run: the helper's write and the trigger's own both qualify.
    procedure TwoWitnessWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(TwoWitnesses, 5);
    end;

    // Reported: the helper writes a field of another record named like its parameter, then writes the parameter.
    procedure FieldWriteThenWrite()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(FieldWriteFirst, 5);
    end;

    // Silent: the OnValidate reloads Rec through a table procedure before its Modify.
    procedure ReloadByCallField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ReloadsByCall, 5);
    end;

    // Silent: the OnValidate copies a loaded record into Rec before its Modify.
    procedure ReloadByCopyField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ReloadsByCopy, 5);
    end;

    // Silent: the OnValidate's Modify never runs (after Error).
    procedure DeadWriteField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(DeadWrite, 5);
    end;

    // Silent: a FieldRef.Validate on a loaded record; the op is named after the FieldRef, not a record.
    procedure FieldRefLoaded()
    var
        A: Record "V Entry";
        RecRef: RecordRef;
        FldRef: FieldRef;
    begin
        A.Get(1);
        RecRef.GetTable(A);
        FldRef := RecRef.Field(2);
        FldRef.Validate(5);
    end;

    // Silent: a parameter (the caller owns the load), as for Modify.
    procedure ParamRecord(var A: Record "V Entry")
    begin
        A.Validate(Direct, 5);
    end;

    // Silent (sol r1 (1)): the OnValidate's writing call comes after an Error.
    procedure DeadCallField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(DeadCall, 5);
    end;

#if SAFE
    // Silent (sol r1 (2)): no build compiles this caller and the writing trigger arm together.
    procedure ArmSplitField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ArmSplit, 5);
    end;
#endif

    // Silent (sol r2): a caller split by `#if`; one arm validates a quiet field, the other a writing one. The
    // arms share the routine's id and so its operation ids: no route is read for either arm's `Validate`.
#if SAFE
    procedure CallerArms()
    var A: Record "V Entry";
    begin
        A.Validate(K, 1);
    end;
#else
    procedure CallerArms()
    var A: Record "V Entry";
    begin
        A.Validate(Direct, 1);
    end;
#endif

    // Silent (sol r1 (3)): the before-validate subscriber loads Rec; the trigger writes the loaded row.
    procedure BeforeLoadsField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(BeforeLoads, 5);
    end;

    // Silent (sol r1 (4)): the helper loads the record through one name before writing it through the other.
    procedure AliasHandField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(AliasHand, 5);
    end;

    // Silent (sol r1 (5)): the OnValidate clears Rec before it writes.
    procedure ClearsFirstField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ClearsFirst, 5);
    end;

    // Silent (sol r1 (6)): the validated record is a function's result, loaded there.
    procedure CallResultField()
    begin
        GetLoaded().Validate(Direct, 5);
    end;

    local procedure GetLoaded(): Record "V Entry"
    var R: Record "V Entry";
    begin
        R.Get(1);
        exit(R);
    end;

    // Silent (sol r1 (T)): the OnValidate reloads Rec, then writes it through a table procedure.
    procedure ReloadThenProcField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ReloadThenProc, 5);
    end;

    // Silent (sol r1 (T)): the OnValidate reloads Rec, then hands it by var to a helper that writes it.
    procedure ReloadThenHelperField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ReloadThenHelper, 5);
    end;

    // Silent (Fable r3 P2-A): the trigger reloads Rec by a bare table procedure before the subscriber writes it.
    procedure LaterStageReloadsField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(LaterStageReloads, 5);
    end;

    // Silent (Fable r3 P2-B): `LoadAndSave(Rec)` loads the record through `O` and writes it as `Rec`.
    procedure ReceiverAliasField()
    var A: Record "V Entry";
    begin
        A.K := 1;
        A.Validate(ReceiverAlias, 5);
    end;

    // Silent: built for an insert; the Validate's OnValidate writes nothing (ENG-185's shape).
    procedure BuildForInsert()
    var A: Record "V Entry";
    begin
        A.Init();
        A.K := 3;
        A.Validate(AssignsOnly, 5);
        A.Insert();
    end;
}
"#;

const DEP_GUID: &str = "e499e499-0000-4000-8000-0000000004d1";

/// A dependency table whose field's OnValidate modifies the record, shipped with its source.
const DEP_SOURCE: &str = r#"table 50995 "Dep V Entry"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; Direct; Integer)
        {
            trigger OnValidate()
            begin
                Modify();
            end;
        }
        field(3; AssignsOnly; Integer)
        {
            trigger OnValidate()
            begin
                K := 2;
            end;
        }
    }
    keys { key(PK; K) { } }
}
"#;

const DEP_SYMBOLS: &str = r#"{"RuntimeVersion":"15.0","Tables":[{"Id":50995,"Name":"Dep V Entry","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}},{"Id":2,"Name":"Direct","TypeDefinition":{"Name":"Integer"}},{"Id":3,"Name":"AssignsOnly","TypeDefinition":{"Name":"Integer"}}]}]}"#;

const WS_ON_DEP: &str = r#"codeunit 50996 "Dep V Mgt"
{
    // Reported (cross-app): the dependency field's OnValidate modifies the record.
    procedure DepDirect()
    var A: Record "Dep V Entry";
    begin
        A.K := 1;
        A.Validate(Direct, 5);
    end;

    // Silent: that OnValidate only assigns.
    procedure DepAssignsOnly()
    var A: Record "Dep V Entry";
    begin
        A.K := 1;
        A.Validate(AssignsOnly, 5);
    end;
}
"#;

fn reported(dir: &Path) -> BTreeSet<String> {
    reported_with(dir, &["--single-app"])
}

fn d11_findings(dir: &Path, extra: &[&str]) -> Vec<serde_json::Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "ws", "--format", "json"])
        .args(["--detector", "d11-modify-without-get"])
        .args(extra)
        .current_dir(dir)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}; stderr: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == "d11-modify-without-get")
        .cloned()
        .collect()
}

/// The evidence notes of the d11 finding in `routine`.
fn evidence_notes(dir: &Path, routine: &str) -> Vec<String> {
    let f = d11_findings(dir, &["--single-app", "--with-evidence"])
        .into_iter()
        .find(|f| f["primaryLocation"]["routineName"] == routine)
        .unwrap_or_else(|| panic!("no d11 finding in {routine}"));
    f["evidencePath"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["note"].as_str().unwrap().to_string())
        .collect()
}

fn reported_with(dir: &Path, extra: &[&str]) -> BTreeSet<String> {
    d11_findings(dir, extra)
        .iter()
        .map(|f| {
            f["primaryLocation"]["routineName"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// Discrimination (2026-12-08, `validate_writes.rs`): every route counted as a write reports
/// `AssignsOnlyField`, `OtherRecordField` and `ByValueField`; a by-value argument followed as by `var` reports
/// `ByValueField`; the reload guard off reports `ReloadedField`; a bare call not run on the caller's `Rec` drops
/// `TableProcWrite`; a validate-event subscriber's `var Rec` not read drops `SubscriberWrite`. Each restored,
/// passes. Fable r1 round (2026-12-08), all restored and green: the `FieldRef.Validate` skip off reports
/// `FieldRefLoaded`; `bare_call_loads_rec` off reports `ReloadByCallField` (ENG-508 moved that rule into
/// `call_site_loads`'s bare tier 3; its break reports `ReloadByCallField` again, 2026-12-08); the whole-record assignment clause off reports `ReloadByCopyField`;
/// `op_never_runs` off reports `DeadWriteField`; the routines walked in `routine_by_id`'s hash order cites the
/// trigger's own `Modify` instead of the helper's in 3 runs of 3 (`TwoWitnessWrite`'s evidence). Fable r2: a field
/// write counted as a whole-record assignment (`!lhs_is_member` off) drops `FieldWriteThenWrite`; restored, green.
/// sol r1 (2026-12-10), each off alone reports its row, restored green: the unreachable-site skip `DeadCallField`;
/// `is_collided` `ArmSplitField`; another stage loading `BeforeLoadsField`; two `var` slots of one source
/// `AliasHandField`; `firm_clear_of` `ClearsFirstField`; d11's call-result skip `CallResultField`; the reset check
/// on a bare table-procedure call `ReloadThenProcField`; on a by-var hand-on `ReloadThenHelperField`. Fable r3
/// (2026-12-10), each off alone reports its row, restored green: another stage's reset (`first_reset`) not
/// counted `LaterStageReloadsField`; the receiver-and-`var` alias check `ReceiverAliasField`. sol r2
/// (2026-12-11): d11's collided-routine skip for a `Validate` off reports `CallerArms`; restored, green.
#[test]
fn a_validate_whose_validation_writes_an_unloaded_record_is_reported() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e499e499-0000-4000-8000-000000000499","name":"E499","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    let got = reported(t.path());
    let want: BTreeSet<String> = [
        "BeforeSubscriberWrite",
        "DirectWrite",
        "ExtTriggerWrite",
        "FieldWriteThenWrite",
        "HelperWrite",
        "InsertWrite",
        "SubscriberWrite",
        "TableProcWrite",
        "TwoWitnessWrite",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(got, want);
    // Fable r1: the witness was picked in hash-map order; every run must cite the same write.
    for _ in 0..5 {
        assert_eq!(
            evidence_notes(t.path(), "TwoWitnessWrite"),
            [
                "Validate on A with no prior Get/Find in this routine runs code that writes the record",
                "hands the record to Save, which may write it",
                "Modify writes R",
            ]
        );
    }
}

/// The validated table is a dependency's, shipped with source: in the default (cross-app) mode its OnValidate is
/// a model routine with its edge, so the write is seen; `--single-app` has no dependency body and stays silent.
/// Discrimination (2026-12-08): `validate_write_path` skipping routes to dependency routines drops `DepDirect`
/// (red); restored, green. CDO and DO have 0 such sites (before-after 371418897 -> 65657306e), so this test is
/// the only proof the rule reaches dependency tables.
#[test]
fn a_dependency_fields_validation_that_writes_is_seen_cross_app() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e499e499-0000-4000-8000-000000000498","name":"E499X","publisher":"t","version":"1.0.0.0","runtime":"15.0",
            "dependencies":[{{"id":"{DEP_GUID}","name":"Dep499","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), WS_ON_DEP).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep499_1.0.0.0.app"),
        DEP_GUID,
        "Dep499",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/DepVEntry.Table.al", DEP_SOURCE)],
        "",
    );
    assert_eq!(
        reported_with(t.path(), &[]),
        BTreeSet::from(["DepDirect".to_string()])
    );
    assert_eq!(reported(t.path()), BTreeSet::new());
}
