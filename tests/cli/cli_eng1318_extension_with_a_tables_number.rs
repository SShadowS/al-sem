//! ENG-1318: a table extension may have the number of a table of its app (alc 18.0.41 accepts it). The model
//! keeps a row for each, under one id, and whichever file came last gave that id its name.

use std::path::Path;

use crate::clean_env::command;

const TABLE: &str = "table 50400 Crate
{
    fields { field(1; No; Integer) { } }
    keys { key(PK; No) { } }

    trigger OnInsert()
    var
        C: Record Crate;
    begin
        C.Modify();
    end;
}
";
const EXTENSION: &str = "tableextension 50400 \"Crate Ext\" extends Bin
{
    fields { field(50400; Lid; Integer) { } }
}
";
const REST: &str = "table 50401 Bin
{
    fields { field(1; No; Integer) { } }
    keys { key(PK; No) { } }
}
codeunit 50402 Asker
{
    procedure Ref()
    var
        C: Record Crate;
        R: RecordRef;
    begin
        R.GetTable(C);
        CheckRef(R);
    end;

    procedure AsVariant()
    var
        C: Record Crate;
    begin
        CheckVar(C);
    end;

    procedure Writes()
    var
        C: Record Crate;
    begin
        C.Insert();
    end;

    procedure WritesWithTrigger()
    var
        C: Record Crate;
    begin
        C.Insert(true);
    end;

    procedure Raises()
    var
        C: Record Crate;
    begin
        C.FieldError(No);
    end;

    procedure Validates()
    var
        C: Record Crate;
    begin
        C.Validate(No, 1);
    end;

    procedure Modifies()
    var
        C: Record Crate;
    begin
        C.Modify();
    end;

    local procedure CheckRef(R: RecordRef)
    begin
        if R.Number <> Database::Crate then
            exit;
        Commit();
    end;

    local procedure CheckVar(V: Variant)
    var
        R: RecordRef;
    begin
        R.GetTable(V);
        case R.Number of
            Database::Crate:
                Commit();
        end;
    end;
}
codeunit 50403 Listener
{
    [EventSubscriber(ObjectType::Table, Database::Crate, @'OnAfterValidateEvent', @'No', false, false)]
    local procedure Heard()
    var
        C: Record Crate;
    begin
        Commit();
        C.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::Crate, 'OnAfterModifyEvent', '', false, false)]
    local procedure Modified()
    var
        C: Record Crate;
    begin
        C.Insert();
    end;
}
";

/// The routine, the question and its right answer.
type Row = (&'static str, &'static [&'static str], &'static str);

/// A filter by a table's name must mean that table, not the extension.
const ROWS: &[Row] = &[
    ("Asker::Ref", &["may-commit"], "yes"),
    ("Asker::AsVariant", &["may-commit"], "yes"),
    (
        "Asker::Writes",
        &["writes-table:Crate", "--op", "Insert"],
        "yes",
    ),
    (
        "Asker::Raises",
        &["throws-error", "--table", "Crate"],
        "yes",
    ),
    // al-sem can't read the subscriber's two `@'..'` texts (alc takes them), so it may be for any event of the table.
    ("Asker::Validates", &["may-commit"], "unknown"),
    ("Asker::Validates", &["writes-table:Crate"], "unknown"),
    // The twin: a subscriber that al-sem reads writes the table.
    (
        "Asker::Modifies",
        &["writes-table:Crate", "--op", "Insert"],
        "yes",
    ),
];

const MAY_FOLLOW: &[Row] = &[(
    "Asker::Writes",
    &["writes-table:Crate", "--op", "Modify"],
    "unknown",
)];
const INSERT_ONLY: &[Row] = &[
    (
        "Asker::Writes",
        &["writes-table:Crate", "--op", "Modify"],
        "no",
    ),
    (
        "Asker::WritesWithTrigger",
        &["writes-table:Crate", "--op", "Modify"],
        "yes",
    ),
];
const ON_INSERT: &str = "codeunit 50404 Follower
{
    [EventSubscriber(ObjectType::Table, Database::Crate, OnAfterInsertEvent, '', false, false)]
    local procedure Inserted()
    var
        C: Record Crate;
    begin
        C.Modify();
    end;
}
";
const WITH_ON_INSERT: &[Row] = &[(
    "Asker::Writes",
    &["writes-table:Crate", "--op", "Modify"],
    "yes",
)];

/// An extension named as its base; `EXT` is its name.
const NAMESAKE: &str = "tableextension 50400 EXT extends Customer
{
    fields { field(50400; Lid; Integer) { } }

    procedure Fill()
    begin
        Modify();
    end;
}
";
const BASE: &str = "table 50401 Customer
{
    fields { field(1; No; Integer) { } }
    keys { key(PK; No) { } }
}
";
const ON_THE_BASE: &str = "codeunit 50402 Asker
{
    procedure Ref()
    var
        C: Record Customer;
        R: RecordRef;
    begin
        R.GetTable(C);
        CheckRef(R);
    end;

    procedure Raises()
    var
        C: Record Customer;
    begin
        C.FieldError(No);
    end;

    procedure Writes()
    var
        C: Record Customer;
    begin
        C.Insert();
    end;

    local procedure CheckRef(R: RecordRef)
    begin
        if R.Number <> Database::Customer then
            exit;
        Commit();
    end;
}
";
const LOADED: &[Row] = &[
    ("Asker::Ref", &["may-commit"], "yes"),
    (
        "Asker::Raises",
        &["throws-error", "--table", "Customer"],
        "yes",
    ),
    ("Asker::Writes", &["writes-table:Customer"], "yes"),
];
const LOADED_BESIDE: &[Row] = &[
    ("Asker::Writes", &["writes-table:Crate"], "no"),
    ("EXT::Fill", &["writes-table:Crate"], "no"),
];
const NOT_LOADED: &[Row] = &[
    ("Asker::Ref", &["may-commit"], "yes"),
    (
        "Asker::Raises",
        &["throws-error", "--table", "Customer"],
        REFUSED,
    ),
];
/// ENG-1366: a question about a table that isn't loaded is an error, whatever extension has its name.
const REFUSED: &str = "refused";
/// Right would be `no`; al-sem says `unknown` for any table that isn't loaded.
const NOT_LOADED_BESIDE: &[Row] = &[
    ("Asker::Writes", &["writes-table:Crate"], "unknown"),
    ("EXT::Fill", &["writes-table:Crate"], "unknown"),
];

/// The rows that a workspace of `files` answers otherwise, `EXT` being `extension`.
fn wrong(files: &[&str], extension: &str, rows: &[&[Row]]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write(
        "app.json",
        r#"{"id":"13181318-0000-4000-8000-000000001318","name":"Harbour","publisher":"t","version":"1.0.0.0"}"#,
    );
    for (i, text) in files.iter().enumerate() {
        write(
            &format!("f{i}.al"),
            &text.replace("EXT", &format!("\"{extension}\"")),
        );
    }
    let mut wrong = Vec::new();
    for (routine, question, want) in rows.iter().copied().flatten() {
        let got = answer(dir.path(), &routine.replace("EXT", extension), question);
        if got != *want {
            wrong.push(format!("{routine} {question:?}: {got}, want {want}"));
        }
    }
    wrong
}

fn answer(ws: &Path, routine: &str, question: &[&str]) -> String {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(ws)
        .arg(routine)
        .args(question)
        .args(["--format", "json"])
        .output()
        .expect("spawn alsem");
    if String::from_utf8_lossy(&out.stderr).contains("prove: unknown table '") {
        return REFUSED.to_string();
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or("no answer")
        .to_string()
}

/// DISCRIMINATION: with the last row's name (as before) in one map only, with the table's file first:
/// `recref_flow` fails `Ref` and `AsVariant`, `prove_slice` fails `Writes`, `Modifies` and `Raises`,
/// `combined_graph` fails both `Validates` rows with a `no`.
#[test]
fn an_extension_with_a_tables_number_leaves_the_table_its_name() {
    let table_first = wrong(&[TABLE, EXTENSION, REST], "", &[ROWS]);
    let extension_first = wrong(&[EXTENSION, TABLE, REST], "", &[ROWS]);
    assert!(
        table_first.is_empty() && extension_first.is_empty(),
        "table first {table_first:#?}, extension first {extension_first:#?}"
    );
}

/// An insert is no modify, unless the table's `OnInsert` trigger or a subscriber modifies the table, or a
/// subscriber may be for the insert.
/// DISCRIMINATION: with the last row's name (as before) in `prove_slice`, the `no` is an `unknown`.
#[test]
fn an_insert_is_a_modify_only_where_something_modifies() {
    let readable = REST.replace("@'", "'");
    let alone = wrong(&[TABLE, EXTENSION, &readable], "", &[INSERT_ONLY]);
    let followed = wrong(
        &[TABLE, EXTENSION, &readable, ON_INSERT],
        "",
        &[WITH_ON_INSERT],
    );
    let unread = wrong(&[TABLE, EXTENSION, REST], "", &[MAY_FOLLOW]);
    assert!(
        alone.is_empty() && followed.is_empty() && unread.is_empty(),
        "alone {alone:#?}, followed {followed:#?}, an unreadable subscriber {unread:#?}"
    );
}

/// An extension is no table: a record of its unloaded base, whose name it has, isn't the app's table with the
/// extension's number. An extension with a name of its own gets the same answers.
/// DISCRIMINATION: extensions among the tables of a name fail rows of the extension named `Customer`.
#[test]
fn an_extension_named_as_its_base_is_not_the_base() {
    let mut all = Vec::new();
    for extension in ["Customer", "Customer Ext"] {
        for (what, files, rows) in [
            (
                "not loaded, table first",
                &[TABLE, NAMESAKE, ON_THE_BASE][..],
                &[NOT_LOADED, NOT_LOADED_BESIDE][..],
            ),
            (
                "not loaded, extension first",
                &[NAMESAKE, TABLE, ON_THE_BASE],
                &[NOT_LOADED, NOT_LOADED_BESIDE],
            ),
            (
                "not loaded, no table of the number",
                &[NAMESAKE, ON_THE_BASE],
                &[NOT_LOADED],
            ),
            (
                "loaded, table first",
                &[TABLE, NAMESAKE, BASE, ON_THE_BASE],
                &[LOADED, LOADED_BESIDE],
            ),
            (
                "loaded, extension first",
                &[NAMESAKE, TABLE, BASE, ON_THE_BASE],
                &[LOADED, LOADED_BESIDE],
            ),
            (
                "loaded, no table of the number",
                &[NAMESAKE, BASE, ON_THE_BASE],
                &[LOADED],
            ),
        ] {
            let found = wrong(files, extension, rows);
            all.extend(found.iter().map(|w| format!("{extension}, {what}: {w}")));
        }
    }
    assert!(all.is_empty(), "{all:#?}");
}
