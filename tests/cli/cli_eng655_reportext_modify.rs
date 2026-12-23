//! ENG-655 (with ENG-663 and ENG-664): a report dataitem trigger's record operations run on that
//! dataitem's record, also in a report extension's dataset `modify(<dataitem>)` trigger, and a
//! `UseTemporary` dataitem's record is temporary. alc 18.0.41 (probe
//! `/work/.al-sem/engine-notes/eng655/probe.md`): in `modify(Item)`, `I := Delete;` with
//! `I: Integer` is AL0122 Boolean->Integer, and `if Delete then`, `Delete;`, `FindFirst;` and
//! `Item.Delete();` compile; `UseTemporary = true` on a dataitem compiles. Before ENG-655, prove
//! read a false `no` for the extension's operations and a false `yes` for a temporary dataitem's.

use std::path::Path;
use std::process::Command;

const B_ID: &str = "65565565-0000-4000-8000-000000000655";
const C_ID: &str = "65565565-0000-4000-8000-000000000657";

const B_SRC: &str = r#"table 50000 "B Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure Wipe()
    begin
        Rec.Delete();
    end;
}

table 50001 "B Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

codeunit 50005 "B Mgt"
{
    procedure Delete(): Boolean
    var
        L: Record "B Log";
    begin
        L.Insert();
        exit(true);
    end;
}

report 50010 "B Rep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(Item; "B Tab")
        {
        }
    }

    protected var
        Other: Record "B Tab";
        TOther: Record "B Tab" temporary;
        Mgt: Codeunit "B Mgt";
}

report 50011 "B TRep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(TItem; "B Tab")
        {
            UseTemporary = true;
        }
    }
}

report 50012 "B IfRep"
{
    ProcessingOnly = true;
    dataset
    {
#if CLEAN
        dataitem(Item; "B Tab")
        {
        }
#else
        dataitem(Item; "B Log")
        {
        }
#endif
    }
}

report 50013 "B TIfRep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(Item; "B Tab")
        {
#if CLEAN
            UseTemporary = true;
#endif
        }
    }
}

table 50020 "A""B"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50021 "A""""B"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

report 50014 "B EscRep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(Item; "A""B")
        {
        }
    }
}
"#;

/// ENG-670 (both reviewers r1): a source base report whose file did not parse cleanly (the
/// trigger's `if then`; its dataitem survives). An extension of it is in doubt: ENG-593's
/// lost-code rule (`LostCode::of` → `source_lost_gaps`) blocks a negative answer built on the
/// L4 graph for its routines (a matching write still answers `yes`).
const B2_SRC: &str = r#"report 50015 "B BadRep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(Item; "B Tab")
        {
        }
    }

    trigger OnPreReport()
    begin
        if then;
    end;
}
"#;

const W_SRC: &str = r#"reportextension 50100 "W Rep Ext" extends "B Rep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            begin
                if Delete then
                    exit;
            end;

            trigger OnBeforeAfterGetRecord()
            begin
                Delete;
            end;

            trigger OnAfterPreDataItem()
            begin
                Item.Delete();
            end;

            trigger OnBeforePreDataItem()
            begin
                Other.Delete();
            end;

            trigger OnBeforePostDataItem()
            begin
                TOther.Delete();
            end;

            trigger OnAfterPostDataItem()
            begin
                Mgt.Delete();
            end;
        }
    }
}

reportextension 50101 "W TRep Ext" extends "B TRep"
{
    dataset
    {
        modify(TItem)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Delete;
            end;

            trigger OnBeforeAfterGetRecord()
            begin
                Wipe;
            end;

            trigger OnAfterPreDataItem()
            begin
                TItem.Delete();
            end;
        }
    }
}

report 50102 "W TRep"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(WT; "B Tab")
        {
            UseTemporary = true;

            trigger OnAfterGetRecord()
            begin
                Delete;
            end;
        }
        dataitem(WP; "B Tab")
        {
            trigger OnPreDataItem()
            begin
                Delete;
            end;
        }
    }
}

reportextension 50103 "W SymRep Ext" extends "C Rep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Delete;
            end;

            trigger OnBeforeAfterGetRecord()
            begin
                Item.Delete();
            end;

            trigger OnAfterPreDataItem()
            begin
                if Item.Delete then
                    exit;
            end;
        }
    }
}

reportextension 50111 "W NoRep Ext" extends "No Such Rep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterPreDataItem()
            begin
                if Item.Delete then
                    exit;
            end;
        }
    }
}

reportextension 50105 "W TIfRep Ext" extends "B TIfRep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Delete;
            end;
        }
    }
}

reportextension 50104 "W IfRep Ext" extends "B IfRep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Delete;
            end;

            trigger OnBeforeAfterGetRecord()
            begin
                if Item.Delete then
                    exit;
            end;
        }
    }
}

reportextension 50106 "W Clash Ext" extends "B Rep"
{
    dataset
    {
        addlast(Item)
        {
            dataitem(Item; "B Tab")
            {
                UseTemporary = true;
            }
        }
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Delete;
            end;
        }
    }
}

reportextension 50107 "W EscRep Ext" extends "B EscRep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Delete;
            end;
        }
    }
}

reportextension 50109 "W RefRep Ext" extends "B Rep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            var
                Item: RecordRef;
            begin
                Item.Open(50001);
                Item.Delete();
            end;

            trigger OnBeforeAfterGetRecord()
            var
                Item: Codeunit "B Mgt";
            begin
                Item.Delete();
            end;
        }
    }
}

reportextension 50110 "W WipeRep Ext" extends "B Rep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterAfterGetRecord()
            begin
                Wipe;
            end;

            // ENG-670's control: `Foo` names no dataitem of the base, whose dataset is known.
            // `Foo` is declared nowhere on purpose (alc: AL0118): the row pins the guard.
            trigger OnBeforeAfterGetRecord()
            begin
                if Foo.Delete then
                    exit;
            end;

            // ENG-670 r1: the statement form is a call statement, never a value read: kept
            // unresolved whatever the base, while `Foo` is untyped.
            trigger OnAfterPreDataItem()
            begin
                Foo.Delete;
            end;
        }
    }
}

reportextension 50112 "W BadRep Ext" extends "B BadRep"
{
    dataset
    {
        modify(Item)
        {
            trigger OnAfterPreDataItem()
            begin
                if Foo.Delete then
                    exit;
            end;
        }
    }
}
"#;

/// ENG-666: a dataitem or table element `D` declared in two `#if` arms, read by its name from
/// another trigger of its object. `UseTemporary` in the first arm only (50120, 50123), in the
/// second only (50121), in both (50122).
const ARMS_SRC: &str = r#"report 50120 "W First Arm"
{
    ProcessingOnly = true;
    dataset
    {
#if X
        dataitem(D; "B Tab") { UseTemporary = true; }
#else
        dataitem(D; "B Tab") { }
#endif
    }

    trigger OnPreReport()
    begin
        D.Delete();
    end;
}

report 50121 "W Second Arm"
{
    ProcessingOnly = true;
    dataset
    {
#if X
        dataitem(D; "B Tab") { }
#else
        dataitem(D; "B Tab") { UseTemporary = true; }
#endif
    }

    trigger OnPreReport()
    begin
        D.Delete();
    end;
}

report 50122 "W Both Arms"
{
    ProcessingOnly = true;
    dataset
    {
#if X
        dataitem(D; "B Tab") { UseTemporary = true; }
#else
        dataitem(D; "B Tab") { UseTemporary = true; }
#endif
    }

    trigger OnPreReport()
    begin
        D.Delete();
    end;
}

xmlport 50123 "W Port Arm"
{
    schema
    {
        textelement(Root)
        {
#if X
            tableelement(D; "B Tab") { UseTemporary = true; }
#else
            tableelement(D; "B Tab") { }
#endif
        }
    }

    trigger OnPreXmlPort()
    begin
        D.Delete();
    end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A workspace holding [`W_SRC`] beside B's source, and C as symbols only: table "C Tab" and
/// report "C Rep", whose dataset the symbols do not carry.
fn workspace(root: &Path) -> std::path::PathBuf {
    write(
        &root.join("b/app.json"),
        &format!(
            r#"{{"id":"{B_ID}","name":"B655","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}}"#
        ),
    );
    write(&root.join("b/src/B.al"), B_SRC);
    write(&root.join("b/src/B2.al"), B2_SRC);
    let ws = root.join("ws");
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/t_C655_1.0.0.0.app"),
        C_ID,
        "C655",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"15.0","AppId":"{C_ID}","Name":"C655","Publisher":"t","Version":"1.0.0.0","Tables":[{{"Id":50500,"Name":"C Tab","Fields":[{{"Id":1,"Name":"Code","TypeDefinition":{{"Name":"Code"}}}}]}}],"Reports":[{{"Id":50501,"Name":"C Rep"}}]}}"#
        ),
    );
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"65565565-0000-4000-8000-000000000656","name":"W655","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{B_ID}","name":"B655","publisher":"t","version":"1.0.0.0"}},{{"id":"{C_ID}","name":"C655","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../b"]}"#,
    );
    write(&ws.join("src/W.al"), W_SRC);
    write(&ws.join("src/Arms.al"), ARMS_SRC);
    ws
}

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

/// prove's answer for each `(object, routine, table)`.
fn answers(cases: &[(u64, &str, &str)]) -> Vec<(String, String)> {
    results(cases)
        .into_iter()
        .map(|(name, r)| (name, r["answer"].as_str().unwrap().to_string()))
        .collect()
}

/// prove's whole result for each `(object, routine, table)`.
fn results(cases: &[(u64, &str, &str)]) -> Vec<(String, serde_json::Value)> {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let inv = alsem(&["fingerprint", ws, "--inventory-only", "--format", "json"]);
    let inv = inv["payload"]["routineInventory"].as_array().unwrap();
    cases
        .iter()
        .map(|(object, routine, table)| {
            let id = inv
                .iter()
                .find(|r| r["objectNumber"] == *object && r["routineName"] == *routine)
                .unwrap_or_else(|| panic!("precondition: {object} {routine} is in the inventory"))
                ["stableRoutineId"]
                .as_str()
                .unwrap()
                .to_string();
            let target = format!("writes-table:{table}");
            let result =
                alsem(&["prove", ws, &id, &target, "--deterministic"])["payload"]["result"].clone();
            (format!("{object} {routine} {table}"), result)
        })
        .collect()
}

/// The `tempState` of each DB effect digest lists for each `(object, routine)`, sorted, once each.
fn temp_states(cases: &[(u64, &str)]) -> Vec<(String, Vec<String>)> {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let inv = alsem(&["fingerprint", ws, "--inventory-only", "--format", "json"]);
    let inv = inv["payload"]["routineInventory"].as_array().unwrap();
    cases
        .iter()
        .map(|(object, routine)| {
            let id = inv
                .iter()
                .find(|r| r["objectNumber"] == *object && r["routineName"] == *routine)
                .unwrap_or_else(|| panic!("precondition: {object} {routine} is in the inventory"))
                ["stableRoutineId"]
                .as_str()
                .unwrap()
                .to_string();
            let doc = alsem(&["digest", ws, "--routine", &id, "--format", "json"]);
            let mut states: Vec<String> = doc["payload"]["entries"][0]["effects"]
                .as_array()
                .unwrap_or_else(|| panic!("precondition: {object} {routine} has effects: {doc}"))
                .iter()
                .filter_map(|e| e["detail"]["tempState"].as_str().map(str::to_string))
                .collect();
            states.sort();
            states.dedup();
            (format!("{object} {routine}"), states)
        })
        .collect()
}

fn row(name: &str, answer: &str) -> (String, String) {
    (name.to_string(), answer.to_string())
}

/// ENG-655 rows 1a/1b: the bare `if Delete then` and `Delete;` in `modify(Item)` delete from
/// "B Tab" (a false `no` before). ENG-663 row 2: `Item.Delete()` there, the base's dataitem by
/// name (a false `no` before).
#[test]
fn a_record_operation_in_a_modify_trigger_runs_on_the_base_dataitem() {
    assert_eq!(
        answers(&[
            (50100, "OnAfterAfterGetRecord", "B Tab"),
            (50100, "OnBeforeAfterGetRecord", "B Tab"),
            (50100, "OnAfterPreDataItem", "B Tab"),
            (50110, "OnAfterAfterGetRecord", "B Tab"),
        ]),
        [
            row("50100 OnAfterAfterGetRecord B Tab", "yes"),
            row("50100 OnBeforeAfterGetRecord B Tab", "yes"),
            row("50100 OnAfterPreDataItem B Tab", "yes"),
            // The physical twin of row 4's `Wipe;`: the table procedure deletes from "B Tab".
            row("50110 OnAfterAfterGetRecord B Tab", "yes"),
        ]
    );
}

/// sol r1: the dataitem's table is the one its reference names, by its logical name. Two tables
/// whose names differ by an escape (`A"B`, `A""B`): `modify(Item)` over `dataitem(Item; "A""B")`
/// deletes from `A"B`, never from `A""B`.
#[test]
fn a_modify_trigger_types_its_record_by_the_logical_table_name() {
    assert_eq!(
        answers(&[
            (50107, "OnAfterAfterGetRecord", "A\"B"),
            (50107, "OnAfterAfterGetRecord", "A\"\"B"),
        ]),
        [
            row("50107 OnAfterAfterGetRecord A\"B", "yes"),
            row("50107 OnAfterAfterGetRecord A\"\"B", "no"),
        ]
    );
}

/// ENG-664 row 3: a `UseTemporary` dataitem's record is temporary, so its trigger's bare `Delete`
/// writes no table (a false `yes` before); the physical dataitem beside it (the control) writes.
/// Row 4: the same in an extension's `modify` of a temporary base dataitem.
#[test]
fn a_record_operation_on_a_temporary_dataitem_writes_no_table() {
    assert_eq!(
        answers(&[
            (50102, "OnAfterGetRecord", "B Tab"),
            (50102, "OnPreDataItem", "B Tab"),
            (50101, "OnAfterAfterGetRecord", "B Tab"),
        ]),
        [
            row("50102 OnAfterGetRecord B Tab", "no"),
            row("50102 OnPreDataItem B Tab", "yes"),
            row("50101 OnAfterAfterGetRecord B Tab", "no"),
        ]
    );
    // Row 4 says `no` for the right reason: the operation is built (on the temporary record),
    // so the cone raises its table events and prove assumes only the loaded subscribers; with
    // no operation (before ENG-655) it assumed nothing.
    // The dataitem's table procedure called bare runs on the same temporary record, so its own
    // `Rec.Delete()` writes no table either (the call passes the record's temp state).
    assert_eq!(
        answers(&[
            (50101, "OnBeforeAfterGetRecord", "B Tab"),
            (50101, "OnAfterPreDataItem", "B Tab"),
        ]),
        [
            row("50101 OnBeforeAfterGetRecord B Tab", "no"),
            // ENG-663: the temporary base dataitem by name, `TItem.Delete()`.
            row("50101 OnAfterPreDataItem B Tab", "no"),
        ]
    );
    let r = results(&[(50101, "OnAfterAfterGetRecord", "B Tab")]);
    assert_eq!(
        r[0].1["assumptions"],
        serde_json::json!(["loaded-subscribers"]),
        "{}",
        r[0].1
    );
    // sol r2: `TItem.Delete()`'s `no` is its operation's, on the temporary record, not a dropped
    // operation's (digest lists the operation, temporary).
    assert_eq!(
        temp_states(&[(50101, "OnAfterPreDataItem")]),
        [(
            "50101 OnAfterPreDataItem".to_string(),
            vec!["temporary".to_string()]
        )]
    );
}

/// ENG-666: a dataitem temporary in one `#if` arm only is a real record in the other build, so a
/// delete through its name writes the table there: never `no` (a false `no` before, whichever arm
/// held `UseTemporary`). An XmlPort table element is the same. Temporary in both arms: `no`.
///
/// Break: the named rows of `ir_record_variables` taking any declaration's `UseTemporary` gives
/// `no` for 50120, 50121 and 50123.
#[test]
fn a_dataitem_temporary_in_one_arm_only_may_write_its_table() {
    assert_eq!(
        answers(&[
            (50120, "OnPreReport", "B Tab"),
            (50121, "OnPreReport", "B Tab"),
            (50122, "OnPreReport", "B Tab"),
            (50123, "OnPreXmlPort", "B Tab"),
        ]),
        [
            row("50120 OnPreReport B Tab", "yes"),
            row("50121 OnPreReport B Tab", "yes"),
            row("50122 OnPreReport B Tab", "no"),
            row("50123 OnPreXmlPort B Tab", "yes"),
        ]
    );
    // The `yes` is an unknown temp state's, as 50105's below: not a claim that `D` is real in
    // every build.
    assert_eq!(
        temp_states(&[(50120, "OnPreReport")]),
        [(
            "50120 OnPreReport".to_string(),
            vec!["not resolved".to_string()]
        )]
    );
}

/// A base report known only by its symbols (no dataset), and a base whose dataitem `Item` is "B Tab"
/// in one build and "B Log" in the other: the table is not known, so the answer is `unknown`,
/// never `no` (the bare operation and, on the symbol-only base, `Item.Delete()`: a name found
/// nowhere). A base dataitem `UseTemporary` in one build only, and an extension dataitem
/// `Item` (temporary) clashing with the base's `Item` (not): the table is known but not
/// whether the record is temporary, and an unknown temp state counts as a table write
/// (`rollup::classify`, `TempStateUnknown`), so `yes`, never `no`.
#[test]
fn a_record_operation_on_an_unknown_base_dataitem_is_undecided() {
    assert_eq!(
        answers(&[
            (50103, "OnAfterAfterGetRecord", "C Tab"),
            (50103, "OnBeforeAfterGetRecord", "C Tab"),
            (50104, "OnAfterAfterGetRecord", "B Tab"),
            (50105, "OnAfterAfterGetRecord", "B Tab"),
            (50106, "OnAfterAfterGetRecord", "B Tab"),
            (50104, "OnBeforeAfterGetRecord", "B Tab"),
        ]),
        [
            row("50103 OnAfterAfterGetRecord C Tab", "unknown"),
            row("50103 OnBeforeAfterGetRecord C Tab", "unknown"),
            row("50104 OnAfterAfterGetRecord B Tab", "unknown"),
            row("50105 OnAfterAfterGetRecord B Tab", "yes"),
            row("50106 OnAfterAfterGetRecord B Tab", "yes"),
            // sol r1: `Item.Delete()` on a base dataitem whose table is not known.
            row("50104 OnBeforeAfterGetRecord B Tab", "unknown"),
            // Two whole-object `#if` copies of a base report: ENG-669.
        ]
    );
    // ENG-670: a parens-less `if Item.Delete then` where the base's dataitems cannot be listed
    // (symbol-only base 50103, a base that does not resolve 50111) is one unresolved call, not a
    // value read (`no` before). A base whose file did not parse cleanly (50112) needs no such
    // rule: ENG-593's lost-code rule already blocks a `no` for an extension of it (asserted
    // below: `coverage-incomplete`, source-lost), so the row reads `unknown` with or without
    // it. The control: on a cleanly parsed base whose dataset is known, a name that is no
    // dataitem (`Foo`, 50110) still reads as a value in a condition, as before. The statement
    // form `Foo.Delete;` is a call statement, kept unresolved there too (as on master): this
    // filter drops value reads only.
    assert_eq!(
        answers(&[
            (50103, "OnAfterPreDataItem", "C Tab"),
            (50111, "OnAfterPreDataItem", "C Tab"),
            (50112, "OnAfterPreDataItem", "B Tab"),
            (50110, "OnBeforeAfterGetRecord", "B Tab"),
            (50110, "OnAfterPreDataItem", "B Tab"),
        ]),
        [
            row("50103 OnAfterPreDataItem C Tab", "unknown"),
            row("50111 OnAfterPreDataItem C Tab", "unknown"),
            row("50112 OnAfterPreDataItem B Tab", "unknown"),
            row("50110 OnBeforeAfterGetRecord B Tab", "no"),
            row("50110 OnAfterPreDataItem B Tab", "unknown"),
        ]
    );
    // sol r2: pin why 50112 reads `unknown`: the lost code, not an unresolved call.
    let bad = results(&[(50112, "OnAfterPreDataItem", "B Tab")])
        .remove(0)
        .1;
    let blocked = bad["blockedBy"].as_array().unwrap();
    assert!(
        blocked.iter().any(|b| b["kind"] == "coverage-incomplete"
            && b["detail"].as_str().unwrap().contains("source-lost")),
        "50112 is blocked by the lost code: {bad}"
    );
    assert_eq!(bad["obligations"]["unresolvedCallsites"], 0, "{bad}");
    // Both reviewers (r1): 50105's and 50106's `yes` is an unknown temp state's (ENG-665), not
    // a physical record's; the physical base dataitem (50100) is the control. Digest spells an
    // unknown temp state "not resolved" and `known(false)` "not temporary".
    assert_eq!(
        temp_states(&[
            (50105, "OnAfterAfterGetRecord"),
            (50106, "OnAfterAfterGetRecord"),
            (50100, "OnBeforeAfterGetRecord"),
        ]),
        [
            (
                "50105 OnAfterAfterGetRecord".to_string(),
                vec!["not resolved".to_string()]
            ),
            (
                "50106 OnAfterAfterGetRecord".to_string(),
                vec!["not resolved".to_string()]
            ),
            (
                "50100 OnBeforeAfterGetRecord".to_string(),
                vec!["not temporary".to_string()]
            ),
        ]
    );
}

/// The base report's protected vars, from the extension's `modify` triggers: a Record deletes
/// from its table, a temporary one writes none, and a codeunit's `procedure Delete` is that
/// procedure (it inserts into "B Log", never deletes from "B Tab").
#[test]
fn a_base_protected_var_keeps_its_own_binding() {
    assert_eq!(
        answers(&[
            (50100, "OnBeforePreDataItem", "B Tab"),
            (50100, "OnBeforePostDataItem", "B Tab"),
            (50100, "OnAfterPostDataItem", "B Tab"),
            (50100, "OnAfterPostDataItem", "B Log"),
        ]),
        [
            row("50100 OnBeforePreDataItem B Tab", "yes"),
            row("50100 OnBeforePostDataItem B Tab", "no"),
            row("50100 OnAfterPostDataItem B Tab", "no"),
            row("50100 OnAfterPostDataItem B Log", "yes"),
        ]
    );
}

/// Opus r1 P3-1: a local `Item: RecordRef` in a `modify(Item)` trigger is that local, never the
/// base's dataitem `Item` ("B Tab"): its `Delete()` deletes from the table it is opened on.
#[test]
fn a_local_named_like_a_base_dataitem_is_that_local() {
    assert_eq!(
        answers(&[
            (50109, "OnAfterAfterGetRecord", "B Tab"),
            (50109, "OnAfterAfterGetRecord", "B Log"),
            (50109, "OnBeforeAfterGetRecord", "B Tab"),
            (50109, "OnBeforeAfterGetRecord", "B Log"),
        ]),
        [
            row("50109 OnAfterAfterGetRecord B Tab", "no"),
            row("50109 OnAfterAfterGetRecord B Log", "yes"),
            // A local codeunit `Item`: its `procedure Delete` inserts into "B Log".
            row("50109 OnBeforeAfterGetRecord B Tab", "no"),
            row("50109 OnBeforeAfterGetRecord B Log", "yes"),
        ]
    );
}
