//! ENG-639 and ENG-627: inside `with X do`, X's members take a bare name before every other
//! scope (alc 18.0.41). Before, X's table was never searched: a parens-less `if Ping then`
//! naming X's writing procedure was dropped as a value read (a false `no`, ENG-639), and
//! `Ping()` read `unknown` (ENG-627). Probe: /work/.al-sem/engine-notes/eng628/with-probe/.

use std::path::Path;
use std::process::Command;

const SRC: &str = r#"table 50000 "B Tab"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Flag; Boolean) { }
    }
    keys { key(PK; Code) { } }

    procedure Ping(): Boolean
    var
        L: Record "B Log";
    begin
        L.Insert();
        exit(true);
    end;
}
table 50001 "B Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50002 "C Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50003 "W Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50100 "W Run"
{
    procedure WithBare()
    var
        R: Record "B Tab";
    begin
        with R do
            if Ping then
                exit;
    end;

    procedure WithParens()
    var
        R: Record "B Tab";
    begin
        with R do
            Ping();
    end;

    procedure WithField()
    var
        R: Record "B Tab";
    begin
        with R do
            if Flag then
                exit;
    end;

    procedure WithOuterBare()
    var
        C: Record "C Tab";
    begin
        with C do
            if Own then
                exit;
    end;

    procedure WithOuterParens()
    var
        C: Record "C Tab";
    begin
        with C do
            Own();
    end;

    procedure WithNested()
    var
        R: Record "B Tab";
        C: Record "C Tab";
    begin
        with C do
            with R do
                if Ping then
                    exit;
    end;

    procedure Own(): Boolean
    var
        L: Record "W Log";
    begin
        L.Insert();
        exit(true);
    end;

    // The own `Ping` loses to the `with` receiver's (alc 18.0.41, ENG-639 probe p2/p2b).
    procedure Ping(): Boolean
    var
        L: Record "W Log";
    begin
        L.Insert();
        exit(true);
    end;
}
table 50004 "B Valid"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure SaveMe()
    begin
        Rec.Modify();
    end;

    procedure WithRecSave()
    begin
        with Rec do
            SaveMe();
    end;

    procedure WithOtherSave()
    var
        Other: Record "B Valid";
    begin
        with Other do
            SaveMe();
    end;
}
table 50010 "D Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
#if FEATURE
    procedure Ping(): Boolean
    begin
        exit(true);
    end;

    procedure GetFilters(): Text
    var
        L: Record "W Log";
    begin
        L.Insert();
        exit('');
    end;
#endif
}
table 50012 "F Tab"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Delete; Boolean) { }
    }
    keys { key(PK; Code) { } }
}
page 50013 "F Page"
{
    var
        Dummy: Integer;
    protected var
        Other: Record "F Tab";
}
pageextension 50014 "F Page Ext" extends "F Page"
{
    // sol r1 P1-1: the base's protected record (this file cannot type it) with a field `Delete`.
    procedure WithDelete()
    begin
        with Other do
            if Delete then
                exit;
    end;
}
table 50015 "G Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; MyFlag; Boolean) { }
    }
    keys { key(PK; Code) { } }
}
table 50016 "G Req"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure MyFlag(): Boolean
    var
        L: Record "W Log";
    begin
        L.Insert();
        exit(true);
    end;
}
report 50017 "G Report"
{
    dataset
    {
        dataitem(D; "G Item")
        {
            // sol r1 P1-3: "C Tab" lacks `MyFlag`; outside the `with`, the dataitem's field
            // `MyFlag` takes it before the request page table's writing procedure.
            trigger OnAfterGetRecord()
            var
                C: Record "C Tab";
            begin
                with C do
                    if MyFlag then
                        exit;
            end;
        }
    }
    requestpage
    {
        SourceTable = "G Req";
    }
}
codeunit 50150 "W Builtin"
{
    // ENG-646: R's `GetFilters` (it writes) exists only under `#if FEATURE`; without it the
    // Record method takes the call (alc p8/p8n). With parentheses, never the builtin alone.
    procedure WithCondBuiltin()
    var
        R: Record "D Tab";
        S: Text;
    begin
        with R do
            S := GetFilters();
    end;

    // Control: "C Tab" has no `GetFilters`, so the Record method takes it in every build.
    procedure WithPlainBuiltin()
    var
        C: Record "C Tab";
        S: Text;
    begin
        with C do
            S := GetFilters();
    end;
}
codeunit 50110 "W Cond"
{
    // sol r1 P1-2: R's `Ping` exists only under `#if FEATURE`; without it the own `Ping`
    // (which writes) takes the name (alc p3).
    procedure WithCond()
    var
        R: Record "D Tab";
    begin
        with R do
            if Ping then
                exit;
    end;

    procedure Ping(): Boolean
    var
        L: Record "W Log";
    begin
        L.Insert();
        exit(true);
    end;
}
codeunit 50120 "W RecOp"
{
    // Opus r1 P1: an own routine named like a Record method; inside `with R do` alc binds R's
    // `Modify` (probe p6), which writes "B Tab".
    procedure WithModify()
    var
        R: Record "B Tab";
    begin
        with R do
            Modify();
    end;

    procedure Modify()
    begin
    end;
}
table 50018 "H Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure Ping(X: Integer): Boolean
    begin
        exit(X > 0);
    end;
}
codeunit 50130 "W Arity"
{
    // R's `Ping` at another arity hides the own one (alc p5: AL0135), so this does not
    // compile; the engine must not pick the own writing `Ping` for it.
    procedure WithArity()
    var
        R: Record "H Tab";
    begin
        with R do
            if Ping then
                exit;
    end;

    procedure Ping(): Boolean
    var
        L: Record "W Log";
    begin
        L.Insert();
        exit(true);
    end;
}
#if CLEAN99
tableextension 50019 "J Ext" extends "C Tab"
{
    procedure Zed2(): Boolean
    begin
        exit(true);
    end;
}
#else
tableextension 50019 "J Ext" extends "B Log"
{
    procedure Zed2(): Boolean
    begin
        exit(true);
    end;
}
#endif
codeunit 50140 "W Ext"
{
    // An extension whose `#if` arms extend two tables loses its target (#264 N2-1); in the
    // CLEAN99 build its `Zed2` is C's and takes the name before the own writing `Zed2`.
    procedure WithExt()
    var
        C: Record "C Tab";
    begin
        with C do
            if Zed2 then
                exit;
    end;

    procedure Zed2(): Boolean
    var
        L: Record "W Log";
    begin
        L.Insert();
        exit(true);
    end;
}
"#;

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

/// prove's answer for `routine` of object `object` writing `table`.
fn answer(ws: &Path, object: u64, routine: &str, table: &str) -> String {
    let ws = ws.to_str().unwrap();
    let inv = alsem(&["fingerprint", ws, "--inventory-only", "--format", "json"]);
    let id = inv["payload"]["routineInventory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["objectNumber"] == object && r["routineName"] == routine)
        .unwrap_or_else(|| panic!("precondition: {object} {routine} is in the inventory"))
        ["stableRoutineId"]
        .as_str()
        .unwrap()
        .to_string();
    let target = format!("writes-table:{table}");
    let v = alsem(&["prove", ws, &id, &target, "--deterministic"]);
    crate::cli_prove_unknown_record::answer_or_not_known(&v["payload"]["result"])
}

fn workspace(root: &Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("app.json"),
        r#"{"id":"63963963-0000-4000-8000-000000000639","name":"W639","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#,
    )
    .unwrap();
    std::fs::write(root.join("src/a.al"), SRC).unwrap();
}

/// Each `(routine, table)` of codeunit 50100 with prove's answer.
fn rows(cases: &[(&str, &str)]) -> Vec<(String, String)> {
    rows_of(50100, cases)
}

/// Each `(routine, table)` of object `object` with prove's answer.
fn rows_of(object: u64, cases: &[(&str, &str)]) -> Vec<(String, String)> {
    let t = tempfile::tempdir().unwrap();
    workspace(t.path());
    cases
        .iter()
        .map(|(routine, table)| {
            (
                format!("{routine} {table}"),
                answer(t.path(), object, routine, table),
            )
        })
        .collect()
}

fn row(name: &str, answer: &str) -> (String, String) {
    (name.to_string(), answer.to_string())
}

/// X's procedure takes the name, with and without parentheses (ENG-639's false `no`, ENG-627's
/// `unknown`); a field of X is a field read (`no`).
#[test]
fn a_bare_name_in_a_with_binds_to_the_receivers_member() {
    assert_eq!(
        rows(&[
            ("WithBare", "B Log"),
            ("WithParens", "B Log"),
            ("WithField", "B Log"),
            ("WithBare", "W Log"),
            ("WithParens", "W Log"),
        ]),
        [
            row("WithBare B Log", "yes"),
            row("WithParens B Log", "yes"),
            row("WithField B Log", "no"),
            // The own `Ping` (which writes "W Log") does not take it.
            row("WithBare W Log", "no"),
            row("WithParens W Log", "no"),
        ]
    );
}

/// ENG-627's rows: in a table, `with Rec do SaveMe();` and `with Other do SaveMe();` (Other a
/// record of the same table) call the table's `SaveMe`, which modifies. Under a `with` the record it
/// runs on is not known to be stored, so the write is found and is no `yes` (ENG-1026).
#[test]
fn a_bare_call_in_a_with_on_the_own_table_binds_to_its_procedure() {
    assert_eq!(
        rows_of(
            50004,
            &[("WithRecSave", "B Valid"), ("WithOtherSave", "B Valid")]
        ),
        [
            row("WithRecSave B Valid", "record-not-known"),
            row("WithOtherSave B Valid", "record-not-known"),
        ]
    );
}

/// X's table has no member of the name: the scopes outside the `with` take it (the own
/// codeunit's `Own`, which writes "W Log").
#[test]
fn a_name_the_receiver_lacks_goes_to_the_outer_scope() {
    assert_eq!(
        rows(&[("WithOuterBare", "W Log"), ("WithOuterParens", "W Log")]),
        [
            row("WithOuterBare W Log", "yes"),
            row("WithOuterParens W Log", "yes"),
        ]
    );
}

/// sol r1: three frames the `with` cannot decide, each one unresolved call, never a definite
/// answer: a procedure of X's table in some builds only (`WithCond`: the own writing `Ping` runs
/// in the others; `no` before), a parens-less field named like a Record method on a receiver
/// this file cannot type (`WithDelete`: the field `Delete` is read, no delete; `yes` before;
/// `unknown` under ENG-26's rule),
/// and a name X lacks that an implicit record's table holds as a field (`OnAfterGetRecord`: the
/// dataitem's field `MyFlag`, not the request page table's writing procedure; `yes` before,
/// ENG-631's procedure-only search), and a record-operation name the object also declares
/// (`WithModify`: R's `Modify` writes; `no` before, Opus r1).
/// `WithArity` (R's `Ping` at another arity, alc p5) and `WithExt` (an extension whose table is
/// not known may add the name) pin the Outer frame's two other "no proof of absence" checks.
/// DISCRIMINATION: one per guard in `with_frame` (proofs.md (g), (h), (i), (j), (n), (o)).
#[test]
fn a_frame_the_with_cannot_decide_is_never_definite() {
    let mut got = rows_of(50110, &[("WithCond", "W Log")]);
    got.extend(rows_of(50014, &[("WithDelete", "F Tab")]));
    got.extend(rows_of(50017, &[("OnAfterGetRecord", "W Log")]));
    got.extend(rows_of(50120, &[("WithModify", "B Tab")]));
    got.extend(rows_of(50130, &[("WithArity", "W Log")]));
    got.extend(rows_of(50140, &[("WithExt", "W Log")]));
    assert_eq!(
        got,
        [
            row("WithCond W Log", "unknown"),
            // The field is read (no delete); ENG-26's rule keeps a base's protected record
            // inside a `with` one unresolved call: `unknown`, never the `yes` it read.
            row("WithDelete F Tab", "unknown"),
            row("OnAfterGetRecord W Log", "unknown"),
            // Opus r1 P1: R's `Modify` writes (alc p6); the engine does not build the operation
            // for this shape yet (ENG-642), so `unknown`, never the `no` it read.
            row("WithModify B Tab", "unknown"),
            // R's `Ping(X)` hides the own `Ping` (alc p5, a compile error): never the own `yes`.
            row("WithArity W Log", "unknown"),
            // An extension with no known table may give C a `Zed2`: never the own `yes`.
            row("WithExt W Log", "unknown"),
        ]
    );
}

/// ENG-646: a call with parentheses the frame cannot decide (R's `GetFilters`, which writes,
/// only under `#if FEATURE`; alc p8 binds R's with FEATURE, p8n the Record method without) is
/// one unresolved call, never the Record method alone (`no` before). Control: on a table without
/// the procedure the Record method takes it (`no`).
/// DISCRIMINATION: drop the parenthesized half of `with_inherited` → `WithCondBuiltin` `no`.
#[test]
fn a_call_the_with_cannot_decide_is_not_the_builtin() {
    assert_eq!(
        rows_of(
            50150,
            &[("WithCondBuiltin", "W Log"), ("WithPlainBuiltin", "W Log")]
        ),
        [
            row("WithCondBuiltin W Log", "unknown"),
            row("WithPlainBuiltin W Log", "no"),
        ]
    );
}

/// Two `with`s: the inner receiver alone cannot decide the name, so the parens-less read stays
/// one unresolved call (`unknown`, never `no`).
#[test]
fn a_bare_name_in_nested_withs_is_undecided() {
    assert_eq!(
        rows(&[("WithNested", "B Log")]),
        [row("WithNested B Log", "unknown")]
    );
}
