//! ENG-1343: `extends Mill."50109"` extends the object NAMED 50109, not the one with that number. al-sem
//! once took the digits for the number: the base's `protected` procedures were then none of the
//! extension's, the call fell to another procedure or the platform's, and what they write got a firm
//! `no`. 3.1.0 had it right.
//!
//! The programs compile with alc 18.0.41. It refuses `extends "50109"` (AL0806).

use crate::clean_env::command;

/// `P(1)` runs the `protected` one, which fits better; `IsEmpty()` the table's own, not the platform's.
const OVERLOADS: &str = "procedure P(V: Variant) begin end; protected procedure P(I: Integer) \
     var D: Record Mark; begin D.Insert(); end;";
const IS_EMPTY: &str = "protected procedure IsEmpty(): Boolean \
     var D: Record Mark; begin D.Insert(); exit(true); end;";

fn writes_mark(own: &str, extension: &str, routine: &str) -> String {
    let dir = tempfile::tempdir().expect("tempdir");
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write(
        "app.json",
        r#"{"id":"69169169-0000-4000-8000-000000001343","name":"W","publisher":"t","version":"1.0.0.0"}"#,
    );
    write("own.al", &format!("namespace Mill;\n{own}"));
    write(
        "ext.al",
        &format!("namespace Yard;\nusing Mill;\n{extension}"),
    );
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(dir.path())
        .args([routine, "writes-table:Mark", "--format", "json"])
        .output()
        .expect("alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or_else(|| panic!("no answer: {v}"))
        .to_owned()
}

/// Each kind of object, its base named by digits and by a word; a second object has the digits as its
/// number. Break: drop `!named` in `ResolveIndex::object_extends`; every `"50109"` says `no`.
#[test]
fn a_protected_procedure_of_a_base_named_by_digits_is_run() {
    let mut said = Vec::new();
    for (kind, number, body, code, call) in [
        (
            "table",
            50117,
            "fields { field(1; K; Integer) { } }",
            OVERLOADS,
            "P(1);",
        ),
        (
            "table",
            50117,
            "fields { field(1; K; Integer) { } }",
            IS_EMPTY,
            "if IsEmpty() then;",
        ),
        ("page", 50117, "SourceTable = Mark;", OVERLOADS, "P(1);"),
        (
            "report",
            50117,
            "dataset { dataitem(M; Mark) { } }",
            OVERLOADS,
            "P(1);",
        ),
    ] {
        for name in ["\"50109\"", "Crate"] {
            let own = format!(
                "table 50108 Mark {{ fields {{ field(1; K; Integer) {{ }} }} }}\n\
                 {kind} {number} {name} {{ {body} {code} }}\n{kind} 50109 Other {{ {body} }}\n"
            );
            let extension = format!(
                "{kind}extension 50110 Added extends Mill.{name} \
                 {{ procedure Stamp() begin {call} end; }}\n"
            );
            let routine = match kind {
                "table" => "TableExtension Added::Stamp",
                "page" => "PageExtension Added::Stamp",
                _ => "ReportExtension Added::Stamp",
            };
            let answer = writes_mark(&own, &extension, routine);
            said.push(format!("{kind} {name} {call} {answer}"));
        }
    }
    let wrong: Vec<&String> = said.iter().filter(|s| !s.ends_with(" yes")).collect();
    assert!(wrong.is_empty(), "not yes: {wrong:#?}");
}

/// `extends 50109` where two tables, of two apps, are NAMED 50109: the table with that number has the
/// extension's field all the same. al-sem once said that it has no such field; 3.1.0 had it right. With
/// one table of the name, or two that are named by a word, the field was never lost. Break: only a base
/// without `extends_target` in `number_of` (`build::mark_shared_bases`); the first program fails.
#[test]
fn a_table_extended_by_its_number_keeps_the_field_with_two_tables_named_by_it() {
    const FIELDS: &str = "{ fields { field(1; K; Integer) { } } }";
    const NEAR: &str = r#""id":"69169169-0000-4000-8000-000000001344","name":"Near","publisher":"t","version":"1.0.0.0""#;
    let mut said = Vec::new();
    for (name, second) in [("\"50109\"", true), ("\"50109\"", false), ("Crate", true)] {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |file: &str, text: &str| {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("near/app.json", &format!("{{{NEAR}}}"));
        write(
            "near/a.al",
            &format!("namespace Mill;\ntable 50117 {name} {FIELDS}\n"),
        );
        write("ws/al-sem.dependencies.json", r#"{"sources":["../near"]}"#);
        write(
            "ws/app.json",
            &format!(
                r#"{{"id":"69169169-0000-4000-8000-000000001343","name":"W","publisher":"t","version":"1.0.0.0","dependencies":[{{{NEAR}}}]}}"#
            ),
        );
        let own = if second {
            format!("table 50118 {name} {FIELDS}\n")
        } else {
            String::new()
        };
        write(
            "ws/a.al",
            &format!(
                "namespace Yard;\ntable 50109 Bin {FIELDS}\n{own}\
                 tableextension 50110 Added extends 50109 {{ fields {{ field(50110; Extra; Integer) {{ }} }} }}\n\
                 codeunit 50140 Use {{ procedure Go() var R: Record Bin; begin R.Validate(Extra, 1); end; }}\n"
            ),
        );
        let out = command(env!("CARGO_BIN_EXE_alsem"))
            .arg("explain")
            .arg(dir.path().join("ws"))
            .args(["--table", "Bin", "--field", "Extra"])
            .output()
            .expect("alsem");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let answer = text.lines().find(|l| l.starts_with("answer: "));
        let undecided = text.contains(r#"or table 50109 "Bin" (W)"#);
        said.push(format!("{name} {second}: {answer:?} {undecided}"));
    }
    let found = r#"Some("answer: the field is assigned or validated by 1 routine")"#;
    assert_eq!(
        said,
        [
            format!("\"50109\" true: {found} true"),
            format!("\"50109\" false: {found} false"),
            format!("Crate true: {found} false"),
        ]
    );
}
