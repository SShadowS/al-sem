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
    }
    keys { key(PK; K) { } }

    procedure SaveMe()
    begin
        Rec.Modify();
    end;
}

codeunit 50991 "V Helper"
{
    procedure Save(var R: Record "V Entry")
    begin
        R.Modify();
    end;

    procedure Look(R: Record "V Entry")
    begin
        R.Modify();
    end;

    [EventSubscriber(ObjectType::Table, Database::"V Entry", 'OnAfterValidateEvent', 'BySubscriber', false, false)]
    local procedure OnBySubscriber(var Rec: Record "V Entry"; var xRec: Record "V Entry"; CurrFieldNo: Integer)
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

    // Silent: a parameter (the caller owns the load), as for Modify.
    procedure ParamRecord(var A: Record "V Entry")
    begin
        A.Validate(Direct, 5);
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

fn reported(dir: &Path) -> BTreeSet<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "ws", "--single-app", "--format", "json"])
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
/// passes.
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
        "DirectWrite",
        "HelperWrite",
        "SubscriberWrite",
        "TableProcWrite",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(got, want);
}
