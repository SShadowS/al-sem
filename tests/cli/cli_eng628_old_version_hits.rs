//! ENG-628: a parens-less name that another app's table takes, while the caller's closure is not
//! complete (that app loaded below the version the workspace requires), is not decided by the
//! loaded version: the version that runs may hold a field where the loaded one holds a procedure,
//! or the reverse (alc 18.0.41 compiles `if R.Ping then` and a page's bare `if Ping then`
//! against both; probe `/work/.al-sem/engine-notes/eng628/probe-routine-hits.md`). Each row
//! reads `unknown` with B loaded at 1.0.0.0 and required at 2.0.0.0, and its definite answer
//! when 1.0.0.0 is required (the control).

use std::path::Path;
use std::process::Command;

const B_LOG: &str = r#"table 50001 "B Log"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
"#;

/// "B Tab" with `members` (fields or procedures) beside its key field.
fn b_tab(fields: &str, procedures: &str) -> String {
    format!(
        r#"table 50000 "B Tab"
{{
    fields
    {{
        field(1; Code; Code[20]) {{ }}
{fields}
    }}
    keys {{ key(PK; Code) {{ }} }}
{procedures}
}}
"#
    )
}

/// `Ping` as a procedure that inserts into "B Log".
const PING_WRITES: &str = r#"
    procedure Ping(): Boolean
    var
        L: Record "B Log";
    begin
        L.Insert();
        exit(true);
    end;"#;

const W_SRC: &str = r#"codeunit 50100 "W Run"
{
    procedure P()
    var
        R: Record "B Tab";
    begin
        if R.Ping then
            exit;
    end;

    procedure D()
    var
        R: Record "B Tab";
    begin
        if R.Delete then
            exit;
    end;
}
page 50101 "W Page"
{
    SourceTable = "B Tab";
    trigger OnOpenPage()
    begin
        if Ping then
            exit;
    end;
}
table 50103 "W Req"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    procedure GuiAllowed(): Boolean
    var
        L: Record "B Log";
    begin
        L.Insert();
        exit(true);
    end;
}
report 50102 "W Report"
{
    dataset
    {
        dataitem(Item; "B Tab")
        {
            trigger OnAfterGetRecord()
            begin
                if GuiAllowed then
                    exit;
            end;
        }
    }
    requestpage
    {
        SourceTable = "W Req";
    }
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

const B_ID: &str = "62862862-0000-4000-8000-000000000628";

/// A workspace requiring B at `required` beside B's source at 1.0.0.0, holding `b_src`.
fn workspace(root: &Path, b_src: &str, required: &str) -> std::path::PathBuf {
    write(
        &root.join("b/app.json"),
        &format!(
            r#"{{"id":"{B_ID}","name":"B628","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}}"#
        ),
    );
    write(&root.join("b/src/B.al"), &format!("{B_LOG}{b_src}"));
    let ws = root.join("ws");
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"62862862-0000-4000-8000-000000000629","name":"W628","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{B_ID}","name":"B628","publisher":"t","version":"{required}"}}]}}"#
        ),
    );
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../b"]}"#,
    );
    write(&ws.join("src/W.al"), W_SRC);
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
    alsem(&["prove", ws, &id, &target, "--deterministic"])["payload"]["result"]["answer"]
        .as_str()
        .unwrap()
        .to_string()
}

/// For B's source `b_src`: each `(object, routine, table)`'s answer with B required at 2.0.0.0
/// (too old) and at 1.0.0.0 (the control).
fn rows(b_src: &str, cases: &[(u64, &str, &str)]) -> Vec<(String, String, String)> {
    cases
        .iter()
        .map(|(object, routine, table)| {
            let old = tempfile::tempdir().unwrap();
            let ok = tempfile::tempdir().unwrap();
            (
                format!("{object} {routine}"),
                answer(
                    &workspace(old.path(), b_src, "2.0.0.0"),
                    *object,
                    routine,
                    table,
                ),
                answer(
                    &workspace(ok.path(), b_src, "1.0.0.0"),
                    *object,
                    routine,
                    table,
                ),
            )
        })
        .collect()
}

fn row(name: &str, old: &str, ok: &str) -> (String, String, String) {
    (name.to_string(), old.to_string(), ok.to_string())
}

/// Probe row 1: the loaded B has `procedure Ping()` that writes; in the required version `Ping`
/// may be a field. Before ENG-628 both read a definite `yes`.
#[test]
fn a_procedure_of_an_old_version_table_does_not_take_a_parensless_name() {
    let got = rows(
        &b_tab("", PING_WRITES),
        &[(50100, "P", "B Log"), (50101, "OnOpenPage", "B Log")],
    );
    assert_eq!(
        got,
        [
            row("50100 P", "unknown", "yes"),
            row("50101 OnOpenPage", "unknown", "yes"),
        ]
    );
}

/// Probe row 2: the loaded B has a field `Ping`; in the required version `Ping` may be a
/// procedure that writes. Before ENG-628 both read a definite `no`.
#[test]
fn a_field_of_an_old_version_table_does_not_take_a_parensless_name() {
    let got = rows(
        &b_tab("        field(2; Ping; Boolean) { }", ""),
        &[(50100, "P", "B Log"), (50101, "OnOpenPage", "B Log")],
    );
    assert_eq!(
        got,
        [
            row("50100 P", "unknown", "no"),
            row("50101 OnOpenPage", "unknown", "no"),
        ]
    );
}

/// ENG-25's record-op rule: the loaded B has a field `Delete`, so `if R.Delete then` reads it
/// (`no`); in the required version the field may be gone and `Delete` deletes.
#[test]
fn a_record_operation_named_like_an_old_version_field_is_unresolved() {
    let got = rows(
        &b_tab("        field(2; Delete; Boolean) { }", ""),
        &[(50100, "D", "B Tab")],
    );
    assert_eq!(got, [row("50100 D", "unknown", "no")]);
}

/// The card's value-lookup shape: a report dataitem over B's table, which declares a field
/// `GuiAllowed`. The field takes the bare name before the request page table's `GuiAllowed()`,
/// which writes (`no`). In the required version the field may be gone, and that procedure runs.
#[test]
fn a_listed_name_an_old_version_field_takes_is_undecided() {
    let got = rows(
        &b_tab("        field(2; GuiAllowed; Boolean) { }", ""),
        &[(50102, "OnAfterGetRecord", "B Log")],
    );
    assert_eq!(got, [row("50102 OnAfterGetRecord", "unknown", "no")]);
}
