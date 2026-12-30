//! ENG-1047: a table declared `TableType = Temporary` in every build has no rows in the database, so
//! `writes-table` is `no` for it whatever else may run. A table that is temporary in one build only,
//! another table and another question keep their answer.

use std::process::Command;

const SOURCE: &str = r#"table 50760 "TT Buf"
{
    TableType = Temporary;
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50761 "TT Arm"
{
#if FEATURE
    TableType = Temporary;
#endif
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50762 "TT Log"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
interface "TT Sink"
{
    procedure Put();
}
codeunit 50763 "TT Use"
{
    procedure UnknownRef(var R: RecordRef)
    begin
        R.Insert();
    end;

    procedure UnknownSink(S: Interface "TT Sink")
    begin
        S.Put();
    end;

    procedure UnknownRun(Id: Integer)
    begin
        Codeunit.Run(Id);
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

/// [`SOURCE`] as an app whose app.json also has `more`.
fn workspace(more: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{ "id": "10470000-0000-0000-0000-000000000001", "name": "TT", "publisher": "Test",
            "version": "1.0.0.0", {more} "runtime": "14.0" }}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("src/a.al"), SOURCE).unwrap();
    dir
}

/// ENG-1315: the platform's package isn't loaded here. Right is `no`, but al-sem doesn't know every app
/// then, and one of them may have a stored table of the name.
#[test]
fn without_the_platforms_package_a_temporary_table_may_be_written() {
    let ws = workspace(r#""platform": "26.0.0.0","#);
    for question in ["writes-table:TT Buf", "writes-table:50760"] {
        let ws = ws.path().to_str().unwrap();
        let v = alsem_json(&["prove", ws, "TT Use::UnknownRef", question]);
        let answer = &v["payload"]["result"]["answer"];
        assert_eq!(answer, "unknown", "{question}: {v}");
    }
}

/// `prove`, and `explain` and `digest` with `--writes-table`.
#[test]
fn a_table_that_is_always_temporary_is_never_written() {
    let dir = workspace("");
    let ws = dir.path().to_str().unwrap();

    let mut wrong = Vec::new();
    let mut check = |what: String, got: &serde_json::Value, want: &str| {
        if got != want {
            wrong.push(format!("{what}: {got}, not {want}"));
        }
    };
    let tables = [
        ("TT Buf", "no"),
        ("TT Arm", "unknown"),
        ("TT Log", "unknown"),
    ];
    for (routine, commits) in [
        ("UnknownRef", "no"),
        ("UnknownSink", "unknown"),
        ("UnknownRun", "unknown"),
    ] {
        let selector = format!("TT Use::{routine}");
        let v = alsem_json(&["prove", ws, &selector, "may-commit"]);
        let what = format!("{routine} may-commit");
        check(what, &v["payload"]["result"]["answer"], commits);
        for (table, want) in tables {
            let question = format!("writes-table:{table}");
            let mut args = vec!["prove", ws, &selector, &question];
            let v = alsem_json(&args);
            let what = format!("{routine} {question}");
            check(what, &v["payload"]["result"]["answer"], want);
            // A question about one kind of write takes the same answer.
            args.extend(["--op", "Insert"]);
            let v = alsem_json(&args);
            let what = format!("{routine} {question} --op Insert");
            check(what, &v["payload"]["result"]["answer"], want);
        }
        for command in ["explain", "digest"] {
            let mut args = vec![command, ws, "--routine", &selector];
            args.extend(tables.iter().flat_map(|(t, _)| ["--writes-table", *t]));
            let v = alsem_json(&args);
            let answers = match command {
                "explain" => &v["cards"][0]["tableAnswers"],
                _ => &v["payload"]["entries"][0]["tableAnswers"],
            };
            for (i, (table, want)) in tables.iter().enumerate() {
                let what = format!("{routine} {command} {table}");
                check(what, &answers[i]["answer"], want);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
