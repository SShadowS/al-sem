//! ENG-848: on a page with `SourceTableTemporary = true`, `Rec` is a temporary record, so a write on it is no
//! write to the table. But a procedure whose `var` section or header stands in `#if` arms may declare its own
//! `Rec`, a stored one, and al-sem doesn't list that declaration: whether `Rec` is the page's isn't known
//! there, and `prove` must not say `no`.

use serde_json::Value;

const VAT: &str = r#"table 50000 "Vat"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
    procedure Fill()
    begin
        Rec.Insert();
    end;
}
"#;
const TAKE: &str = r#"
    local procedure Take(var V: Record "Vat")
    begin
        V.Insert();
    end;
"#;

/// The procedure `name` runs `body`; its whole `var` section stands in both arms and declares `record`.
fn split_var(name: &str, record: &str, body: &str) -> String {
    format!(
        "    procedure {name}()\n#if OLD\n    var\n        {record}: Record \"Vat\";\n        N: Integer;\n    begin\n        N := 1;\n#else\n    var\n        {record}: Record \"Vat\";\n    begin\n#endif\n        {body}\n    end;\n"
    )
}

/// The parameters of `name` differ between the arms, and one arm has a stored `Rec`.
fn split_head(name: &str, body: &str) -> String {
    format!(
        "#if OLD\n    procedure {name}(N: Integer)\n#else\n    procedure {name}(Rec: Record \"Vat\")\n#endif\n    begin\n        {body}\n    end;\n"
    )
}

fn plain(name: &str, body: &str) -> String {
    format!("    procedure {name}()\n    begin\n        {body}\n    end;\n")
}

/// Each case's answer to "does it write the table?", on `object` with the procedures `code`.
fn answers(object: &str, files: &str, names: &[&str]) -> Vec<String> {
    answers_about("Vat", object, files, names)
}

/// The table `Vat` and `files` as a workspace.
fn program(files: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"08480000-0000-4000-8000-000000000001","name":"Vats","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("Code.al"), format!("{VAT}{files}")).unwrap();
    dir
}

fn answers_about(table: &str, object: &str, files: &str, names: &[&str]) -> Vec<String> {
    let dir = program(files);
    (names.iter())
        .map(|name| {
            let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
                .arg("prove")
                .arg(dir.path())
                .args([format!("{object}::{name}"), format!("writes-table:{table}")])
                .args(["--format", "json"])
                .output()
                .unwrap();
            let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
                panic!("{name}: {e}; {}", String::from_utf8_lossy(&out.stderr))
            });
            let answer = &v["payload"]["result"]["answer"];
            format!("{name}: {}", answer.as_str().unwrap_or("none"))
        })
        .collect()
}

#[test]
fn a_rec_that_a_hidden_declaration_may_name_is_not_surely_the_temporary_one() {
    let cases = [
        (split_var("Own", "Rec", "Rec.Insert();"), "Own: unknown"),
        (split_var("Handed", "Rec", "Take(Rec);"), "Handed: unknown"),
        (
            split_var("Quoted", "\"Rec\"", "Rec.Insert();"),
            "Quoted: unknown",
        ),
        (split_var("Upper", "REC", "Rec.Insert();"), "Upper: unknown"),
        (split_var("Old", "xRec", "xRec.Insert();"), "Old: unknown"),
        // A stored record's own procedure: nothing takes that for temporary.
        (split_var("Called", "Rec", "Rec.Fill();"), "Called: yes"),
        // al-sem doesn't read which names the arms declare.
        (
            split_var("Other", "Cask", "Rec.Insert();"),
            "Other: unknown",
        ),
        (split_head("Head", "Rec.Insert();"), "Head: unknown"),
        // al-sem reads the first arm's parameter or return value; the other build's is the stored `Rec`.
        (
            "    procedure InList(N: Integer\n#if OLD\n        ; M: Integer\n#else\n        ; Rec: Record \"Vat\"\n#endif\n    )\n    begin\n        Rec.Insert();\n    end;\n"
                .to_string(),
            "InList: unknown",
        ),
        (
            "    procedure Gives()\n#if OLD\n        Num: Integer\n#else\n        Rec: Record \"Vat\"\n#endif\n    begin\n        Rec.Insert();\n    end;\n"
                .to_string(),
            "Gives: unknown",
        ),
        // The opposite: every declaration is listed.
        (plain("Plain", "Rec.Insert();"), "Plain: no"),
        (plain("PlainHanded", "Take(Rec);"), "PlainHanded: no"),
    ];
    let code: String = cases.iter().map(|c| c.0.as_str()).collect::<String>() + TAKE;
    let want: Vec<&str> = cases.iter().map(|c| c.1).collect();
    let names: Vec<&str> = (want.iter())
        .map(|w| w.split(':').next().unwrap())
        .collect();
    let page = |body: &str| {
        format!(
            "page 50001 \"Card\"\n{{\n    SourceTable = \"Vat\";\n    SourceTableTemporary = true;\n{body}}}\n"
        )
    };
    assert_eq!(answers("Page Card", &page(&code), &names), want);
    let extension = format!("pageextension 50002 \"More\" extends \"Card\"\n{{\n{code}}}\n");
    assert_eq!(
        answers("PageExtension More", &(page("") + &extension), &names),
        want
    );
}

/// A table's procedure may hide a stored `Rec` of its own too: then a temporary record of the caller's says nothing.
#[test]
fn a_tables_procedure_that_may_declare_its_own_rec_is_not_surely_on_the_callers() {
    let cases = [
        (split_var("Deep", "Rec", "Rec.Insert();"), "Deep: unknown"),
        (split_var("Handed", "Rec", "Take(Rec);"), "Handed: unknown"),
        (split_var("Further", "Rec", "Rec.OnIt();"), "Further: unknown"),
        (
            "    procedure Gives()\n#if OLD\n        Num: Integer\n#else\n        Rec: Record \"Vat\"\n#endif\n    begin\n        Rec.Insert();\n    end;\n"
                .to_string(),
            "Gives: unknown",
        ),
        // The opposite: every declaration is listed.
        (plain("OnIt", "Rec.Insert();"), "OnIt: no"),
    ];
    let code: String = cases.iter().map(|c| c.0.as_str()).collect::<String>() + TAKE;
    let want: Vec<&str> = cases.iter().map(|c| c.1).collect();
    let names: Vec<&str> = (want.iter())
        .map(|w| w.split(':').next().unwrap())
        .collect();
    let calls: String = (names.iter())
        .map(|n| {
            format!(
                "    procedure {n}()\n    var\n        T: Record \"Vat\" temporary;\n    begin\n        T.{n}();\n    end;\n"
            )
        })
        .collect();
    let on_page: String = (names.iter())
        .map(|n| plain(&format!("On{n}"), &format!("Rec.{n}();")))
        .collect();
    let rest = format!(
        "codeunit 50006 \"Uses\"\n{{\n{calls}}}\npage 50007 \"Card\"\n{{\n    SourceTable = \"Vat\";\n    SourceTableTemporary = true;\n{on_page}}}\n"
    );
    let extension =
        format!("tableextension 50005 \"Vat More\" extends \"Vat\"\n{{\n{code}}}\n{rest}");
    let pages: Vec<String> = names.iter().map(|n| format!("On{n}")).collect();
    let pages: Vec<&str> = pages.iter().map(String::as_str).collect();
    let on_page: Vec<String> = want.iter().map(|w| format!("On{w}")).collect();
    assert_eq!(answers("Page Card", &extension, &pages), on_page);
    assert_eq!(answers("Codeunit Uses", &extension, &names), want);
    // The same procedures in the table itself.
    let table = format!(
        "table 50008 \"Cask\"\n{{\n    fields {{ field(1; Mark; Integer) {{ }} }}\n    keys {{ key(PK; Mark) {{ }} }}\n{}}}\n{}",
        code.replace("\"Vat\"", "\"Cask\""),
        rest.replace("\"Vat\"", "\"Cask\"")
    );
    assert_eq!(answers_about("Cask", "Codeunit Uses", &table, &names), want);
}

/// So may a trigger of a data item with `UseTemporary = true`.
#[test]
fn a_dataitems_trigger_that_may_declare_its_own_rec_is_not_surely_on_the_temporary_row() {
    let trigger = split_var("P", "Rec", "Rec.Insert();")
        .replace("procedure P()", "trigger OnAfterGetRecord()");
    // The data item goes by its own name too, in the whole report.
    let code = split_var("Hides", "Row", "Row.Insert();")
        + &plain("Plain", "Row.Insert();")
        + &split_var("Stored", "Kept", "Kept.Insert();");
    let report = format!(
        "report 50009 \"Round\"\n{{\n    dataset\n    {{\n        dataitem(Row; \"Vat\")\n        {{\n            UseTemporary = true;\n{trigger}        }}\n        dataitem(Kept; \"Vat\") {{ }}\n    }}\n{code}}}\n"
    );
    assert_eq!(
        answers(
            "Report Round",
            &report,
            &["OnAfterGetRecord", "Hides", "Plain", "Stored"]
        ),
        [
            "OnAfterGetRecord: unknown",
            "Hides: unknown",
            "Plain: no",
            "Stored: yes"
        ]
    );
}

/// A subscriber that leaves for a temporary record still runs where the record may be the procedure's own.
#[test]
fn a_subscriber_that_leaves_for_a_temporary_record_may_still_run() {
    let cases = [
        (split_var("Own", "Rec", "Rec.Insert();"), "Own: unknown"),
        (split_var("Old", "xRec", "xRec.Insert();"), "Old: unknown"),
        (
            "    procedure InList(N: Integer\n#if OLD\n        ; M: Integer\n#else\n        ; Rec: Record \"Vat\"\n#endif\n    )\n    begin\n        Rec.Insert();\n    end;\n"
                .to_string(),
            "InList: unknown",
        ),
        (plain("Plain", "Rec.Insert();"), "Plain: no"),
    ];
    let code: String = cases.iter().map(|c| c.0.as_str()).collect();
    let want: Vec<&str> = cases.iter().map(|c| c.1).collect();
    let names: Vec<&str> = (want.iter())
        .map(|w| w.split(':').next().unwrap())
        .collect();
    let files = format!(
        "table 50010 \"Slip\"\n{{\n    fields {{ field(1; Mark; Integer) {{ }} }}\n    keys {{ key(PK; Mark) {{ }} }}\n}}\ncodeunit 50011 \"Listens\"\n{{\n    [EventSubscriber(ObjectType::Table, Database::\"Vat\", OnAfterInsertEvent, '', false, false)]\n    local procedure AfterVat(var Rec: Record \"Vat\")\n    var\n        Slip: Record \"Slip\";\n    begin\n        if Rec.IsTemporary() then\n            exit;\n        Slip.Insert();\n    end;\n}}\npage 50001 \"Card\"\n{{\n    SourceTable = \"Vat\";\n    SourceTableTemporary = true;\n{code}}}\n"
    );
    assert_eq!(answers_about("Slip", "Page Card", &files, &names), want);
}

/// The page's own `Rec` counts as before on a stored page: `query touches` calls both assignments persistent.
#[test]
fn a_stored_pages_rec_stays_a_stored_one() {
    let code = "    procedure Sets(N: Integer\n#if OLD\n        ; M: Integer\n#endif\n    )\n    begin\n        Rec.Mark := 1;\n    end;\n";
    let dir = program(&format!(
        "page 50001 \"Card\"\n{{\n    SourceTable = \"Vat\";\n{code}}}\npageextension 50002 \"More\" extends \"Card\"\n{{\n{}}}\n",
        code.replace("Sets", "SetsToo")
    ));
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["query", "touches"])
        .arg(dir.path())
        .args(["--table", "Vat", "--field", "Mark", "--format", "json"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["payload"]["fieldSummary"]["sitesByTempState"],
        serde_json::json!({"persistent": 2})
    );

    // Its operations and calls count as before too.
    let bodies = [
        ("Named", "Rec.Insert();"),
        ("Bare", "Insert();"),
        ("Handed", "Take(Rec);"),
        ("Called", "Rec.Fill();"),
    ];
    let code: String = (bodies.iter())
        .map(|(name, body)| split_var(name, "Other", body))
        .collect::<String>()
        + TAKE;
    let page = "page 50001 \"Card\"\n{\n    SourceTable = \"Vat\";\n";
    let names = bodies.map(|(name, _)| name);
    let want = names.map(|name| format!("{name}: yes"));
    assert_eq!(
        answers("Page Card", &format!("{page}{code}}}\n"), &names),
        want
    );
    let extension =
        format!("{page}}}\npageextension 50002 \"More\" extends \"Card\"\n{{\n{code}}}\n");
    assert_eq!(answers("PageExtension More", &extension, &names), want);
}

/// Only a page's `Rec` is marked: a codeunit's stays the stored record it runs on.
#[test]
fn a_codeunits_rec_stays_a_stored_one() {
    let run = split_var("P", "Other", "Rec.Insert();")
        .replace("    procedure P()", "    trigger OnRun()");
    let code = format!("codeunit 50014 \"Posts\"\n{{\n    TableNo = \"Vat\";\n{run}}}\n");
    assert_eq!(answers("Codeunit Posts", &code, &["OnRun"]), ["OnRun: yes"]);
}

/// al-sem doesn't list `Deep`, but no global of a page can be called `Rec`.
#[test]
fn a_global_that_is_not_listed_leaves_the_pages_rec_temporary() {
    let page = format!(
        "page 50001 \"Card\"\n{{\n    SourceTable = \"Vat\";\n    SourceTableTemporary = true;\n    var\n#if A\n#if B\n        Deep: Record \"Vat\";\n#endif\n#endif\n        N: Integer;\n{}}}\n",
        plain("Plain", "Rec.Insert();") + &plain("Called", "Rec.Fill();")
    );
    assert_eq!(
        answers("Page Card", &page, &["Plain", "Called"]),
        ["Plain: no", "Called: no"]
    );
}
