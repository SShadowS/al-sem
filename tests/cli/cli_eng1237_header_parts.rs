//! ENG-1237: an object's header with only a part of it in `#if` arms, or with arms that each open
//! the body. The grammar reads these since tree-sitter-al `main` 8abd83e3.
//!
//! Such an object is not read. So nothing is reported in it, no answer elsewhere is firm where it
//! could matter, and each command says which file it is.

use std::path::Path;

use serde_json::Value;

use crate::clean_env::command;

const TABLES: &str = r#"table 50100 Mark
{
    fields { field(1; Line; Integer) { } }
    keys { key(PK; Line) { } }
}
table 50101 Depot
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50102 Shed
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50103 Crate
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
codeunit 50120 Use
{
    procedure InDepot()
    var
        R: Record Depot;
    begin
        R.Insert(true);
    end;

    procedure InShed()
    var
        R: Record Shed;
    begin
        R.Insert(true);
    end;

    procedure InCrate()
    var
        R: Record Crate;
    begin
        R.Insert(true);
    end;

    procedure Calm()
    begin
    end;
}
"#;

/// A trigger that writes `Mark`.
const TRIGGER: &str = "    trigger OnAfterInsert()\n    var\n        M: Record Mark;\n    begin\n        M.Insert();\n    end;\n";

/// The header of a codeunit that is not read.
const CUT: &str = "\n#if A\nUser\n#else\n\"User Old\"\n#endif";

fn workspace(at: &Path, files: &[(&str, &str)]) {
    std::fs::create_dir_all(at.join("src")).unwrap();
    std::fs::write(
        at.join("app.json"),
        r#"{"id":"12371237-0000-4000-8000-000000001237","name":"E1237","publisher":"t","version":"1.0.0.0","runtime":"15.0","target":"OnPrem","dependencies":[]}"#,
    )
    .unwrap();
    for (name, text) in files {
        std::fs::write(at.join("src").join(name), text).unwrap();
    }
}

/// The exit code and stdout.
fn run(args: &[&str]) -> (Option<i32>, String) {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!text.is_empty(), "{args:?}: {err}");
    (out.status.code(), text)
}

fn alsem(args: &[&str]) -> Value {
    let (_, text) = run(args);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{args:?}: {e}; {text}"))
}

/// Whether each of `routines` writes `Mark`.
fn writes_mark(files: &[(&str, &str)], routines: &[&str]) -> Vec<String> {
    let t = tempfile::tempdir().unwrap();
    workspace(t.path(), files);
    let ws = t.path().to_str().unwrap();
    (routines.iter())
        .map(|r| {
            let v = alsem(&["prove", ws, r, "writes-table:Mark", "--deterministic"]);
            let answer = v["payload"]["result"]["answer"].as_str();
            answer
                .unwrap_or_else(|| panic!("{r}: no answer: {v:#}"))
                .into()
        })
        .collect()
}

fn arms(a: &str, b: &str) -> String {
    format!("#if A\n{a}\n#else\n{b}\n#endif")
}

/// An extension whose base stands in arms may extend anything: no insert is firm. Without `#if` each
/// answer is. The other objects of the file are read (`Use` stands beside the header).
#[test]
fn an_extension_with_its_base_in_arms_leaves_every_insert_open() {
    const ASK: [&str; 3] = ["Use::InDepot", "Use::InShed", "Use::InCrate"];
    let head = "tableextension 50110 Yard";
    let plain = format!("{TABLES}{head} extends Depot\n{{\n{TRIGGER}}}\n");
    assert_eq!(
        writes_mark(&[("all.al", &plain)], &ASK),
        ["yes", "no", "no"],
        "no `#if`"
    );
    for (shape, ext) in [
        (
            "`extends` in arms",
            format!(
                "{head}\n{}\n{{\n{TRIGGER}}}\n",
                arms("extends Depot", "extends Shed")
            ),
        ),
        (
            "the base in arms",
            format!(
                "{head} extends\n{}\n{{\n{TRIGGER}}}\n",
                arms("Depot", "Shed")
            ),
        ),
        (
            "arms that open the body",
            format!(
                "{}\n{TRIGGER}}}\n",
                arms(
                    &format!("{head} extends Depot {{"),
                    &format!("{head} extends Shed {{")
                )
            ),
        ),
    ] {
        let all = format!("{TABLES}{ext}");
        assert_eq!(
            writes_mark(&[("all.al", &all)], &ASK),
            ["unknown", "unknown", "unknown"],
            "{shape}"
        );
    }
}

/// The spellings alc takes and the grammar still gives as an error: nothing is ruled out, not even
/// for a procedure that does nothing.
#[test]
fn the_spellings_the_grammar_does_not_read_rule_nothing_out() {
    let body = format!("{{\n{TRIGGER}}}\n");
    let empty = "{\n    procedure P()\n    begin\n    end;\n}\n";
    for (what, text) in [
        (
            "the name with `extends` and the base",
            format!(
                "tableextension 50110\n{}\n{body}",
                arms("Yard extends Depot", "Court extends Shed")
            ),
        ),
        (
            "two groups for the base",
            format!(
                "tableextension 50110 Yard extends\n#if A\nDepot\n#endif\n#if not A\nShed\n#endif\n{body}"
            ),
        ),
        (
            "two groups that open the body",
            format!(
                "#if A\ntableextension 50110 Yard extends Depot {{\n#endif\n#if not A\ntableextension 50110 Yard extends Shed {{\n#endif\n{TRIGGER}}}\n"
            ),
        ),
        (
            "two groups for the name",
            format!("codeunit 50110\n#if A\nYard\n#endif\n#if not A\nCourt\n#endif\n{empty}"),
        ),
        (
            "only the number",
            format!("codeunit\n{}\nYard\n{empty}", arms("50110", "50111")),
        ),
        (
            "interface arms that open the body",
            format!(
                "{}\n    procedure P();\n}}\n",
                arms("interface Yard {", "interface Court {")
            ),
        ),
    ] {
        let ask = ["Use::InDepot", "Use::InShed", "Use::InCrate", "Use::Calm"];
        let got = writes_mark(&[("base.al", TABLES), ("ext.al", &text)], &ask);
        assert!(!got.iter().any(|a| a == "no"), "{what}: {got:?}");
        // No build writes there, so `yes` would be wrong.
        assert_eq!(got[2..], ["unknown", "unknown"], "{what}");
    }
}

/// The headers of a table, a codeunit and a page whose names, or numbers and names, stand in arms.
const SHAPES: [&str; 3] = ["the name", "number and name", "arms that open the body"];

/// One object of `shape`: `kind`, its two numbers and names, and what its braces hold.
fn cut(shape: &str, kind: &str, numbers: [u32; 2], names: [&str; 2], inside: &str) -> String {
    let [m, n] = numbers;
    let [a, b] = names;
    match shape {
        "the name" => format!("{kind} {m}\n{}\n{{\n{inside}}}\n", arms(a, b)),
        "number and name" => format!(
            "{kind}\n{}\n{{\n{inside}}}\n",
            arms(&format!("{m} {a}"), &format!("{n} {b}"))
        ),
        _ => format!(
            "{}\n{inside}}}\n",
            arms(&format!("{kind} {m} {a} {{"), &format!("{kind} {n} {b} {{"))
        ),
    }
}

/// `trigger`, which writes a `table` of one field `Line`.
fn writes(trigger: &str, table: &str) -> String {
    format!(
        "    {trigger}\n    var\n        L: Record {table};\n    begin\n        L.Insert();\n    end;\n"
    )
}

/// A program that uses a table, a codeunit and a page by the names of both arms, each use in the
/// build that has the name. `Mark` is written by their own code, `Heard` by a subscriber of the
/// table, `Grown` by its extension.
fn both_names(shape: &str) -> Vec<(&'static str, String)> {
    let mut cuts = cut(
        shape,
        "table",
        [50201, 50202],
        ["Depot", "\"Depot Old\""],
        &format!(
            "    fields {{ field(1; Code; Code[20]) {{ }} }}\n    keys {{ key(PK; Code) {{ }} }}\n{}",
            writes("trigger OnInsert()", "Mark")
        ),
    );
    cuts += &cut(
        shape,
        "codeunit",
        [50203, 50204],
        ["Worker", "\"Worker Old\""],
        &format!(
            "{}\n    internal procedure Work()\n    begin\n    end;\n",
            writes("trigger OnRun()", "Mark")
        ),
    );
    cuts += &cut(
        shape,
        "page",
        [50205, 50206],
        ["Board", "\"Board Old\""],
        &writes("trigger OnOpenPage()", "Mark"),
    );
    let uses = |n: &str, table: &str, worker: &str, board: &str| {
        // The first arm's number, or the second's where it has one of its own.
        let second = n == "Old" && shape != "the name";
        let number = if second { 50204 } else { 50203 };
        let sub = writes("local procedure Hear()", "Heard");
        let ext = writes("trigger OnAfterInsert()", "Grown");
        format!(
            r#"codeunit 50220 Use{n}
{{
    procedure Inserts()
    var
        R: Record {table};
    begin
        R.Insert(true);
    end;

    procedure InsertsByRef()
    var
        R: RecordRef;
    begin
        R.Open(Database::{table});
        R.Insert(true);
    end;

    procedure Runs()
    begin
        Codeunit.Run(Codeunit::{worker});
    end;

    procedure RunsByNumber()
    begin
        Codeunit.Run({number});
    end;

    procedure Opens()
    begin
        Page.Run(Page::{board});
    end;

    procedure Calm()
    begin
    end;
}}
codeunit 50221 Hear{n}
{{
    [EventSubscriber(ObjectType::Table, Database::{table}, OnAfterInsertEvent, '', false, false)]
{sub}}}
tableextension 50222 Grow{n} extends {table}
{{
{ext}}}"#
        )
    };
    let new = uses("New", "Depot", "Worker", "Board");
    let old = uses("Old", "\"Depot Old\"", "\"Worker Old\"", "\"Board Old\"");
    let small = |n: u32, name: &str| {
        format!(
            "table {n} {name}\n{{\n    fields {{ field(1; Line; Integer) {{ }} }}\n    keys {{ key(PK; Line) {{ }} }}\n}}\n"
        )
    };
    vec![
        (
            "small.al",
            small(50100, "Mark") + &small(50101, "Heard") + &small(50102, "Grown"),
        ),
        ("cuts.al", cuts),
        ("uses.al", arms(&new, &old) + "\n"),
    ]
}

/// What each use of a name does in the build that has it is never ruled out. No object of either
/// name is read, so `yes` isn't known either.
///
/// DISCRIMINATION: `first` in `unread_shapes.rs` without `HEADER_PARTS`, and `cut_header` without
/// its second half, one at a time.
#[test]
fn no_use_of_either_name_is_ruled_out() {
    const ASK: [(&str, &str); 8] = [
        ("Inserts", "Mark"),
        ("Inserts", "Heard"),
        ("Inserts", "Grown"),
        ("InsertsByRef", "Mark"),
        ("Runs", "Mark"),
        ("RunsByNumber", "Mark"),
        ("Opens", "Mark"),
        ("Calm", "Mark"),
    ];
    let mut wrong = Vec::new();
    for shape in SHAPES {
        let t = tempfile::tempdir().unwrap();
        let files = both_names(shape);
        let files: Vec<_> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
        workspace(t.path(), &files);
        let ws = t.path().to_str().unwrap();
        for n in ["New", "Old"] {
            for (routine, table) in ASK {
                let question = format!("writes-table:{table}");
                let routine = format!("Use{n}::{routine}");
                let v = alsem(&["prove", ws, &routine, &question, "--deterministic"]);
                let answer = &v["payload"]["result"]["answer"];
                if answer != "unknown" {
                    wrong.push(format!("{shape}: {routine} {table}: {answer}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// In the build where the cut header has the other name, a plain object has the first. It is read, so
/// what it writes is `yes`; what the cut object writes is not known. (alc 18.0.41 compiles the four
/// programs with and without the symbol.)
#[test]
fn a_plain_object_of_the_same_name_is_read() {
    const WRITES: &str = "var M: Record Mark; begin M.Insert(); end;";
    const CALM: &str = "begin end;";
    for (first, other) in [(true, "not A"), (false, "A")] {
        for cut_writes in [true, false] {
            let name = |n: &str| match first {
                true => arms(n, &format!("\"{n} Old\"")),
                false => arms(&format!("\"{n} Old\""), n),
            };
            let (cut, plain) = match cut_writes {
                true => (WRITES, CALM),
                false => (CALM, WRITES),
            };
            let (worker, depot) = (name("Worker"), name("Depot"));
            let keys = "fields { field(1; Code; Code[20]) { } } keys { key(PK; Code) { } }";
            let text = format!(
                r#"table 50100 Mark {{ {keys} }}
codeunit 50103
{worker}
{{ trigger OnRun() {cut} procedure Work() {cut} }}
table 50101
{depot}
{{ {keys} trigger OnInsert() {cut} }}
#if {other}
codeunit 50199 Worker {{ trigger OnRun() {plain} procedure Work() {plain} }}
table 50198 Depot {{ {keys} trigger OnInsert() {plain} }}
codeunit 50120 Use
{{
    procedure RunName() begin Codeunit.Run(Codeunit::Worker); end;
    procedure CallVar() var C: Codeunit Worker; begin C.Work(); end;
    procedure Ins() var D: Record Depot; begin D.Insert(true); end;
}}
#endif
"#
            );
            let ask = ["Use::RunName", "Use::CallVar", "Use::Ins"];
            let want = if cut_writes { "unknown" } else { "yes" };
            assert_eq!(
                writes_mark(&[("a.al", &text)], &ask),
                [want; 3],
                "the shared name first: {first}, the cut object writes: {cut_writes}"
            );
        }
    }
}

/// What only an unread object uses is not called dead, unused or without a subscriber, and `tests`
/// doesn't say that it found every test. `Helper.Work` is called, and `Helper.OnDone` subscribed to,
/// by one codeunit only.
///
/// DISCRIMINATION: d12 without `unread`; `expression_may_call` without `cut_header` (the hint of
/// `--analyze`).
#[test]
fn what_only_an_unread_object_uses_is_not_called_dead() {
    const HELPER: &str = r#"codeunit 50140 Helper
{
    Access = Internal;

    internal procedure Work()
    begin
        OnDone();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnDone()
    begin
    end;
}
codeunit 50142 Tries
{
    Subtype = Test;

    [Test]
    procedure Try()
    begin
    end;
}
"#;
    const USES: &str = r#"    trigger OnRun()
    var
        H: Codeunit Helper;
    begin
        H.Work();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Helper, OnDone, '', false, false)]
    local procedure Hear()
    begin
    end;
"#;
    let detectors = al_sem::engine::l5::detectors::registered_detectors();
    let detectors = (detectors.into_iter().map(|d| d.name))
        .collect::<Vec<_>>()
        .join(",");
    // `(d12 and d14, the hint of --analyze, tests says that its selection lacks lost code)`
    let says = |header: &str, body: &str| {
        let t = tempfile::tempdir().unwrap();
        let user = format!("codeunit 50141 {header}\n{{\n{body}}}\n");
        workspace(t.path(), &[("helper.al", HELPER), ("user.al", &user)]);
        let ws = t.path().to_str().unwrap();
        let v = alsem(&["analyze", ws, "--detector", &detectors, "--format", "json"]);
        let mut found: Vec<String> = (v["payload"]["findings"].as_array().unwrap().iter())
            .map(|f| f["detector"].as_str().unwrap())
            .filter(|d| d.starts_with("d12-") || d.starts_with("d14-"))
            .map(|d| d[..3].to_string())
            .collect();
        found.sort_unstable();
        found.dedup();
        let out = command(env!("CARGO_BIN_EXE_al-call-hierarchy"))
            .args(["--project", ws, "--analyze", "--format", "json"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let hint = String::from_utf8_lossy(&out.stdout).contains("Helper.Work' is never called");
        let v = alsem(&["tests", ws, "--routine", "Helper::Work", "--format", "json"]);
        let why = v["requiredFallback"].as_array().unwrap();
        let lost = why.iter().any(|f| f["reason"] == "parse-errors");
        assert!(!lost || v["selectionComplete"] == false, "{v:#}");
        (found.join(" "), hint, lost)
    };
    let answer = |found: &str, hint, lost| (found.to_string(), hint, lost);
    assert_eq!(says("User", ""), answer("d12 d14", true, false), "no user");
    assert_eq!(says("User", USES), answer("", false, false), "a user");
    assert_eq!(says(CUT, USES), answer("", false, true), "not read");
}

/// Asked by a name of a cut header: each command that looks one up fails on it, as on any name it
/// does not find, and says that the source may declare it all the same. None gives an empty list.
/// The MCP tools do the same.
#[test]
fn asking_by_a_name_of_a_cut_header_is_an_error_that_says_why() {
    const WHY: &str = "the name may be declared in source that could not be read whole (a parse \
                       error, or an object header with `#if`)";
    let t = tempfile::tempdir().unwrap();
    let mut files = both_names("the name");
    files.push((
        "test.al",
        "codeunit 50230 Tries\n{\n    Subtype = Test;\n\n    [Test]\n    procedure Try()\n    var\n        U: Codeunit UseNew;\n    begin\n        U.Calm();\n    end;\n}\n".into(),
    ));
    let files: Vec<_> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    workspace(t.path(), &files);
    let ws = t.path().to_str().unwrap();
    let mut wrong = Vec::new();
    for (table, routine) in [("Depot", "Worker::Work"), ("Depot Old", "Worker Old::Work")] {
        let question = format!("writes-table:{table}");
        let asks: [&[&str]; 11] = [
            &["prove", ws, "UseNew::Calm", &question],
            &["prove", ws, routine, "may-commit"],
            &["explain", ws, "--routine", routine],
            &["explain", ws, "--table", table, "--field", "Code"],
            &["digest", ws, "--routine", routine],
            &["query", "touches", ws, "--table", table],
            &["query", "effects", ws, "--routine", routine],
            &["events", "table", ws, "--table", table],
            &["fingerprint", ws, "--routine", routine],
            &["tests", ws, "--routine", routine],
            &["impact", ws, "--routine", routine],
        ];
        for ask in asks {
            for format in ["human", "json"] {
                let out = command(env!("CARGO_BIN_EXE_alsem"))
                    .args(ask)
                    .args(["--format", format])
                    .env("RUST_LOG", "off")
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                let said = stdout.contains(WHY) || stderr.contains(WHY);
                if !said || out.status.code() == Some(0) {
                    let code = out.status.code();
                    wrong.push(format!(
                        "{ask:?} {format}: exit {code:?}\n{stdout}\n{stderr}"
                    ));
                }
            }
        }
    }
    let (table, routine) = ("Depot Old", "Worker Old::Work");
    let mut server = crate::mcp_server::Server::ready(t.path(), None);
    for (id, (tool, args)) in [
        (
            "alsem_prove",
            serde_json::json!({"routine": "UseNew::Calm", "question": "writes-table:Depot Old"}),
        ),
        (
            "alsem_prove",
            serde_json::json!({"routine": routine, "question": "may-commit"}),
        ),
        ("alsem_explain", serde_json::json!({"routines": [routine]})),
        (
            "alsem_explain",
            serde_json::json!({"table": table, "field": "Code"}),
        ),
        ("alsem_digest", serde_json::json!({"routines": [routine]})),
        ("alsem_query_touches", serde_json::json!({"table": table})),
        (
            "alsem_query_effects",
            serde_json::json!({"routine": routine}),
        ),
        ("alsem_events_table", serde_json::json!({"tables": [table]})),
        ("alsem_tests", serde_json::json!({"routines": [routine]})),
        ("alsem_impact", serde_json::json!({"routines": [routine]})),
    ]
    .into_iter()
    .enumerate()
    {
        let r = server.call(id as i64 + 1, tool, args);
        let failed = r["isError"] == true || r["structuredContent"]["exitCode"] != 0;
        if !failed || !r.to_string().contains(WHY) {
            wrong.push(format!("{tool}: {r:#}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A field that only an unread codeunit assigns: `explain` doesn't say that no routine does it.
/// Break: drop the `f.lost` arm in `explain_header`.
#[test]
fn a_field_an_unread_object_assigns_has_no_firm_no_writer() {
    let answer = |header: &str, statement: &str| {
        let user = format!(
            "codeunit 50141 {header}\n{{\n    procedure SetCode()\n    var\n        D: Record Depot;\n    begin\n        {statement}\n    end;\n}}\n"
        );
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &[("tables.al", TABLES), ("user.al", &user)]);
        let ws = t.path().to_str().unwrap();
        run(&["explain", ws, "--table", "Depot", "--field", "Code"]).1
    };
    let cut = answer(CUT, "D.Code := 'X';");
    assert!(cut.contains("answer: not known whether a routine"), "{cut}");
    assert!(cut.contains("source not read whole at"), "{cut}");
    let none = answer("User", "");
    assert!(none.contains("validated by no routine"), "{none}");
    let one = answer("User", "D.Code := 'X';");
    assert!(one.contains("validated by 1 routine"), "{one}");
}

/// Each command's diagnostics name the file and the line once and say why, in text and in JSON. The
/// exit code stays.
///
/// DISCRIMINATION: `workspace_diagnostics` without the rows of `cut_headers`.
#[test]
fn a_warning_names_the_file_of_a_cut_header_and_says_why() {
    const WHY: &str = "`#if` cuts the header of an object here, so the object is not read";
    for (header, warned) in [("User", 0), (CUT, 1)] {
        let t = tempfile::tempdir().unwrap();
        // Two in one file: one row.
        let one = format!("codeunit 50141 {header}\n{{\n}}\n");
        let two = one.replace("50141", "50143").replace("User", "Usher");
        let user = one + &two;
        workspace(t.path(), &[("tables.al", TABLES), ("user.al", &user)]);
        let ws = t.path().to_str().unwrap();
        for ask in [
            &["analyze", ws][..],
            &["prove", ws, "Use::Calm", "may-commit"],
            &["digest", ws, "--routine", "Use::Calm"],
        ] {
            let mut json = ask.to_vec();
            json.extend(["--format", "json"]);
            let (code, text) = run(&json);
            assert_eq!(code, Some(0), "{ask:?}");
            let v: Value = serde_json::from_str(&text).unwrap();
            let rows = v["diagnostics"].as_array().unwrap();
            let rows: Vec<_> = (rows.iter())
                .filter(|d| d["message"].as_str().unwrap().contains(WHY))
                .collect();
            assert_eq!(rows.len(), warned, "{ask:?}: {v:#}");
            for d in rows {
                assert_eq!(d["severity"], "warning");
                let message = d["message"].as_str().unwrap();
                assert!(message.contains("src/user.al:1: "), "{message}");
            }
        }
        let out = command(env!("CARGO_BIN_EXE_alsem"))
            .args(["analyze", ws])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0));
        let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert_eq!(said.matches(WHY).count(), warned, "{said}");
    }
}

/// `policy check` counts no routine as passed beside an unread object: `Mark`'s trigger runs a
/// codeunit that commits. A violation that is seen stays one.
///
/// DISCRIMINATION: `pipeline.rs` without the block of `cut_headers`; the block without its
/// `std::mem::take`.
#[test]
fn a_policy_rule_says_that_it_could_not_judge() {
    const REASON: &str = "object header cut by `#if` in E1237::src/user.al:1, not read";
    const RUN: &str = "Codeunit.Run(Codeunit::\"User Old\");";
    // `(matched, passed, unknown)` of the rule, the JSON, the text and the SARIF.
    let check = |header: &str, statement: &str| {
        let mark = format!(
            "table 50100 Mark\n{{\n    fields {{ field(1; Line; Integer) {{ }} }}\n    keys {{ key(PK; Line) {{ }} }}\n\n    trigger OnInsert()\n    begin\n        {statement}\n    end;\n}}\n"
        );
        let user = format!(
            "codeunit 50141 {header}\n{{\n    trigger OnRun()\n    begin\n        Commit();\n    end;\n}}\n"
        );
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &[("mark.al", &mark), ("user.al", &user)]);
        let ws = t.path().to_str().unwrap();
        let ask = |format| run(&["policy", "check", ws, "--deterministic", "--format", format]);
        let (code, json) = ask("json");
        assert_eq!(code, Some(0));
        let v: Value = serde_json::from_str(&json).unwrap();
        let rule = (v["ruleSummaries"].as_array().unwrap().iter())
            .find(|r| r["ruleId"] == "no-commit-in-triggers")
            .unwrap_or_else(|| panic!("{v:#}"));
        let counts = ["Matched", "Passed", "SkippedUnknown"]
            .map(|k| rule[format!("routines{k}")].as_u64().unwrap());
        (counts, v, ask("human").1, ask("sarif").1)
    };

    let (counts, v, text, sarif) = check("\"User Old\"", RUN);
    assert_eq!(counts, [1, 0, 0], "the codeunit is read");
    assert_eq!(v["notJudged"], Value::Null);
    assert!(!text.contains("judged"), "{text}");
    assert!(!sarif.contains("invocations"), "{sarif}");

    let (counts, v, text, sarif) = check(CUT, RUN);
    assert_eq!(counts, [0, 0, 1], "it is not read");
    let rules = v["ruleSummaries"].as_array().unwrap().len();
    assert_eq!(v["notJudged"]["total"], rules, "one per rule: {v:#}");
    for row in v["notJudged"]["first"].as_array().unwrap() {
        assert_eq!(row["reason"], REASON);
        assert_eq!(row["routine"], Value::Null);
    }
    assert!(
        text.contains("but not everything could be judged."),
        "{text}"
    );
    let line = format!("policy-no-commit-in-triggers: {REASON}");
    assert_eq!(text.matches(&line).count(), 1, "{text}");
    let s: Value = serde_json::from_str(&sarif).unwrap();
    assert_eq!(s["runs"][0]["results"], serde_json::json!([]));
    let notes = &s["runs"][0]["invocations"][0]["toolExecutionNotifications"];
    assert_eq!(notes.as_array().unwrap().len(), rules, "{s:#}");

    let (counts, ..) = check(CUT, "Commit();");
    assert_eq!(counts, [1, 0, 0], "a commit of its own");
}

/// `alsem diff` where one side has the header whole and the other cut: the object is neither removed
/// nor added, nor is a procedure of it, and a note names it. The same from saved snapshots. An object
/// that is really gone from a side read whole is reported.
///
/// DISCRIMINATION: `take_not_comparable` without each of its two directions; `contract_snapshot` and
/// `assemble_full_snapshot` without `insert_cut_headers`, one at a time.
#[test]
fn diff_does_not_call_an_unread_object_removed_or_added() {
    const STAYS: &str = "codeunit 50142 Stays\n{\n    procedure Stay()\n    begin\n    end;\n}\n";
    let user = |header: &str| {
        format!(
            "codeunit 50141 {header}\n{{\n    procedure Open()\n    begin\n    end;\n}}\n{STAYS}"
        )
    };
    // `(a finding names User or Open, there is a note)`.
    let diff = |old: &str, new: &str| {
        let t = tempfile::tempdir().unwrap();
        let sides = [("old", old), ("new", new)].map(|(side, text)| {
            let ws = t.path().join(side);
            workspace(&ws, &[("user.al", text)]);
            let ws = ws.to_str().unwrap().to_string();
            let file = format!("{ws}.json");
            let out = command(env!("CARGO_BIN_EXE_alsem"))
                .args(["fingerprint", &ws, "--format", "json", "--deterministic"])
                .args(["--out", &file])
                .env("RUST_LOG", "off")
                .output()
                .unwrap();
            assert!(Path::new(&file).is_file(), "{out:?}");
            [ws, file]
        });
        let [folders, files] = [0, 1].map(|i| {
            let v = alsem(&["diff", &sides[0][i], &sides[1][i], "--format", "json"]);
            let v = &v["payload"];
            let found = (v["findings"].as_array().unwrap().iter()).any(|f| {
                let name = f["subject"]["displayName"].as_str().unwrap();
                name.contains("User") || name.contains("Open")
            });
            let note = (v["diagnostics"].as_array().unwrap().iter())
                .find(|d| d["kind"] == "objects-not-comparable");
            if let Some(d) = note {
                assert_eq!(d["count"], 1, "{d}");
                assert!(d["objects"].to_string().contains("User"), "{d}");
                assert!(d["notRead"].to_string().contains("src/user.al:1"), "{d}");
                assert!(d["message"].to_string().contains("--fail-on"), "{d}");
            }
            (found, note.is_some())
        });
        assert_eq!(folders, files, "two workspaces, two snapshots");
        folders
    };
    let (whole, cut) = (user("User"), user(CUT));
    assert_eq!(diff(&whole, STAYS), (true, false), "removed");
    assert_eq!(diff(STAYS, &whole), (true, false), "added");
    assert_eq!(diff(&whole, &cut), (false, true), "cut on the new side");
    assert_eq!(diff(&cut, &whole), (false, true), "cut on the old side");
    assert_eq!(diff(&cut, &cut), (false, false), "on both");
}

/// What a read object does through an unread one is not judged either: `Use.R` runs `User`, which
/// writes `Mark` and raises an event; `Yard` adds a field to `Mark`. `--raises` says "not known"
/// for the unread object's procedure and for the event that `Use.R` raises on one side only.
///
/// DISCRIMINATION: `take_not_comparable` without `through`; `status_of` without `not_comparable`;
/// the row of an event without a finding dropped.
#[test]
fn diff_judges_nothing_that_goes_through_an_unread_object() {
    let sources = |header: &str, base: &str| {
        format!(
            r#"table 50100 Mark
{{
    fields {{ field(1; Line; Integer) {{ }} }}
    keys {{ key(PK; Line) {{ }} }}
}}
codeunit 50142 Use
{{
    procedure R()
    begin
        Codeunit.Run(50141);
    end;
}}
codeunit 50141 {header}
{{
    trigger OnRun()
    var
        M: Record Mark;
    begin
        M.Insert();
        OnDone();
    end;

    procedure Open()
    begin
    end;

    [IntegrationEvent(false, false)]
    local procedure OnDone()
    begin
    end;
}}
tableextension 50110 Yard extends {base}
{{
    fields {{ field(50110; Extra; Integer) {{ }} }}
    keys {{ key(K; Line) {{ }} }}
}}
"#
        )
    };
    let whole = sources("User", "Mark");
    let gone = whole[..whole.find("codeunit 50141").unwrap()].replace("Codeunit.Run(50141);", "");
    let cut = sources(CUT, "\n#if A\nMark\n#else\nShed\n#endif");
    // `Yard`'s key is over a field of the table that is not read.
    let table_cut = whole.replace(
        "table 50100 Mark",
        "table 50100\n#if A\n\"Mark Old\"\n#else\nMark\n#endif",
    );
    // `(kinds of the findings, statuses of User::Open and Use::R, states of Use::R's events, exit)`.
    let diff = |old: &str, new: &str| {
        let t = tempfile::tempdir().unwrap();
        let (old_text, new_text) = (old.to_string(), new);
        let [old, new] = [("old", old), ("new", new)].map(|(side, text)| {
            let ws = t.path().join(side);
            workspace(&ws, &[("a.al", text)]);
            ws.to_str().unwrap().to_string()
        });
        let v = alsem(&["diff", &old, &new, "--format", "json"]);
        // The output says what is not judged, and only beside an unread object.
        let said = run(&["diff", &old, &new]).1;
        let says =
            said.contains("changed permissions, added or removed table fields, and changed table");
        assert_eq!(says, (old_text + new_text).contains("#if"), "{said}");
        let kinds: std::collections::BTreeSet<String> =
            (v["payload"]["findings"].as_array().unwrap().iter())
                .map(|f| f["kind"].as_str().unwrap().to_string())
                .collect();
        let (code, text) = run(&[
            "diff",
            &old,
            &new,
            "--raises",
            "--fail-on",
            "medium",
            "--format",
            "json",
        ]);
        let v: Value = serde_json::from_str(&text).unwrap();
        let entry = |name: &str| {
            (v["payload"]["entries"].as_array().unwrap().iter())
                .find(|e| e["entry"]["display"].as_str().unwrap().contains(name))
                .unwrap_or_else(|| panic!("{name}: {v:#}"))
        };
        let status = |name| entry(name)["status"].as_str().unwrap().to_string();
        let states: Vec<String> = (entry("::R")["rows"].as_array().unwrap().iter())
            .map(|r| r["state"].as_str().unwrap().to_string())
            // No event, but the note that some call is not resolved.
            .filter(|s| s != "unchanged-unknown")
            .collect();
        (kinds, [status("::Open"), status("::R")], states, code)
    };
    let own = |s: [&str; 2]| s.map(str::to_string);

    let (kinds, status, states, code) = diff(&whole, &gone);
    for kind in ["permission-target-removed", "table-field-removed"] {
        assert!(kinds.contains(kind), "{kind}: {kinds:?}");
    }
    assert_eq!(status, own(["removed", "present"]));
    assert_eq!((states, code), (vec!["dropped".to_string()], Some(1)));
    let (kinds, status, ..) = diff(&gone, &whole);
    for kind in ["permission-target-added", "table-field-added"] {
        assert!(kinds.contains(kind), "{kind}: {kinds:?}");
    }
    assert_eq!(status, own(["added", "present"]));

    for (old, new, state) in [
        (&whole, &cut, "became-unknown"),
        (&cut, &whole, "became-known"),
    ] {
        let (kinds, status, states, code) = diff(old, new);
        assert!(kinds.is_empty(), "{state}: {kinds:?}");
        assert_eq!(status, own(["not-known", "present"]), "{state}");
        assert_eq!((states, code), (vec![state.to_string()], Some(0)));
    }
    for (old, new) in [(&whole, &table_cut), (&table_cut, &whole)] {
        let (kinds, status, _, code) = diff(old, new);
        assert!(kinds.is_empty(), "the table is cut: {kinds:?}");
        assert_eq!((status, code), (own(["present", "present"]), Some(0)));
    }
}

/// KNOWN LIMIT, a WRONG answer held on purpose (ENG-1269): the header has the SAME name in both
/// arms and only the number differs, and a dependency has an object of that name. The name then
/// means the dependency's object, so `prove` says `yes` for a write that only that one makes. Right
/// is `unknown`, which al-sem says when the own object is read (`plain`). When this test goes red
/// because the answer is `unknown`, the limit is gone: change the row and drop the CHANGELOG's line.
#[test]
fn known_limit_a_name_of_an_unread_object_means_the_one_of_a_dependency() {
    const KEYS: &str = "fields { field(1; No; Code[20]) { } } keys { key(PK; No) { } }";
    const DEP: &str = r#""id":"12371237-0000-4000-8000-000000000012","name":"Far","publisher":"t","version":"1.0.0.0""#;
    let far = format!(
        r#"namespace Acme.Far;
table 60200 Depot {{ {KEYS} trigger OnInsert() var L: Record Ledger; begin L.Insert(); end; }}
table 60201 Ledger {{ {KEYS} }}
codeunit 60202 Helper {{ procedure Go() var L: Record Ledger; begin L.Insert(); end; }}
"#
    );
    let answers = |table: &str, unit: &str| -> Vec<String> {
        let near = format!(
            r#"namespace Acme.Near;
table 50108 Mark {{ {KEYS} }}
table {table} {{ {KEYS} }}
codeunit {unit} {{ procedure Go() begin end; }}
codeunit 53220 Asker
{{
    procedure Trig() var R: Record Acme.Far.Depot; begin R.Insert(true); end;
    procedure Own() var R: Record Depot; begin R.Insert(true); end;
    procedure Unit() var H: Codeunit Helper; begin H.Go(); end;
}}
"#
        );
        let yard = "namespace Acme.Near;\nusing Acme.Far;\ntableextension 50300 Yard extends Depot { trigger OnAfterInsert() var M: Record Mark; begin M.Insert(); end; }\n";
        let t = tempfile::tempdir().unwrap();
        let (ws, dep) = (t.path().join("ws"), t.path().join("dep"));
        workspace(&dep, &[("far.al", &far)]);
        workspace(&ws, &[("near.al", &near), ("yard.al", yard)]);
        let (own, id) = (
            std::fs::read_to_string(ws.join("app.json")).unwrap(),
            r#"{"id":"12371237-0000-4000-8000-000000001237","name":"E1237","publisher":"t","version":"1.0.0.0""#,
        );
        assert!(own.contains(id) && own.contains(r#""dependencies":[]"#));
        std::fs::write(dep.join("app.json"), own.replace(id, &format!("{{{DEP}"))).unwrap();
        let depends = format!(r#""dependencies":[{{{DEP}}}]"#);
        let own = own.replace(r#""dependencies":[]"#, &depends);
        std::fs::write(ws.join("app.json"), own).unwrap();
        std::fs::write(
            ws.join("al-sem.dependencies.json"),
            r#"{"sources":["../dep"]}"#,
        )
        .unwrap();
        let ws = ws.to_str().unwrap();
        (["Trig|Mark", "Own|Ledger", "Unit|Ledger"].iter())
            .map(|ask| {
                let (routine, table) = ask.split_once('|').unwrap();
                let (routine, question) =
                    (format!("Asker::{routine}"), format!("writes-table:{table}"));
                let v = alsem(&["prove", ws, &routine, &question, "--deterministic"]);
                (v["payload"]["result"]["answer"].as_str().unwrap()).to_string()
            })
            .collect()
    };
    let plain = answers("50100 Depot", "50110 Helper");
    assert_eq!(plain, ["unknown"; 3], "the own objects are read");
    let arms = |a: &str, b: &str| format!("\n#if A\n{a}\n#else\n{b}\n#endif\n");
    let cut = answers(
        &arms("50100 Depot", "50101 Depot"),
        &arms("50110 Helper", "50111 Helper"),
    );
    // WRONG: `unknown` is right for each.
    assert_eq!(cut, ["yes"; 3], "ENG-1269");
}

/// KNOWN LIMIT, a WRONG answer held on purpose (ENG-1269): the table has `Pack(Text)`, which writes,
/// and an extension that is not read has `Pack(Integer)`, which does not. `Pack(5)` runs the second,
/// but al-sem takes it for the first and says `yes`. Right is `unknown`. When this test goes red
/// because the answer is `unknown`, the limit is gone: change the row and drop the CHANGELOG's line.
#[test]
fn known_limit_an_overload_of_an_unread_extension_is_not_weighed() {
    const OBJECTS: &str = r#"table 50100 Mark
{
    fields { field(1; Line; Integer) { } }
    keys { key(PK; Line) { } }
}
table 50101 Depot
{
    fields { field(1; Line; Integer) { } }
    keys { key(PK; Line) { } }

    procedure Pack(Label: Text)
    var
        M: Record Mark;
    begin
        M.Insert();
    end;
}
table 50102 Shed
{
    fields { field(1; Line; Integer) { } }
    keys { key(PK; Line) { } }
}
codeunit 50120 Use
{
    procedure Go()
    var
        R: Record Depot;
    begin
        R.Pack(5);
    end;
}
"#;
    let answer = |base: &str| {
        let all = format!(
            "{OBJECTS}tableextension 50110 Yard extends {base}\n{{\n    procedure Pack(Pieces: Integer)\n    begin\n    end;\n}}\n"
        );
        writes_mark(&[("all.al", &all)], &["Use::Go"])
    };
    assert_eq!(answer("Depot"), ["unknown"], "the extension is read");
    let cut = answer(&format!("\n{}", arms("Shed", "Depot")));
    // WRONG: `unknown` is right.
    assert_eq!(cut, ["yes"], "ENG-1269");
}

/// KNOWN LIMIT, a WRONG answer held on purpose (ENG-1259): the only caller of `Bill` checks `State`
/// first, so the rule with `requires` passes. An object that is not read could call `Bill` too; then
/// al-sem counts no caller's check, and says `violated`. Right is "not known". When this test goes
/// red because the rule is not known, the limit is gone: change the row and drop the CHANGELOG's line.
#[test]
fn known_limit_a_rule_with_requires_is_violated_beside_an_unread_object() {
    const OBJECTS: &str = r#"table 50101 Parcel
{
    fields
    {
        field(1; Line; Integer) { }
        field(2; State; Option) { OptionMembers = Loose,Sealed; }
        field(3; Weight; Decimal) { }
    }
    keys { key(PK; Line) { } }
}
codeunit 50120 Scale
{
    procedure Bill(var P: Record Parcel)
    begin
        P.Weight := 1;
        P.Modify();
    end;
}
codeunit 50121 Counter
{
    procedure Go(var P: Record Parcel)
    var
        S: Codeunit Scale;
    begin
        P.TestField(State, P.State::Loose);
        S.Bill(P);
    end;
}
"#;
    const POLICY: &str = r#"version: 2
rules:
  - id: loose-only
    severity: medium
    onUnknown: fail-open
    when:
      routine.name: Bill
      write.table: Parcel
      write.field: Weight
    requires:
      rule.kind: TestField
      rule.atoms: "state <> ::loose"
"#;
    // `(violated, passed, not known)`.
    let counts = |header: &str| {
        let t = tempfile::tempdir().unwrap();
        let user =
            format!("codeunit 50141 {header}\n{{\n    procedure Calm()\n    begin\n    end;\n}}\n");
        workspace(t.path(), &[("all.al", OBJECTS), ("user.al", &user)]);
        let policy = t.path().join("policy.yaml");
        std::fs::write(&policy, POLICY).unwrap();
        let v = alsem(&[
            "policy",
            "check",
            t.path().to_str().unwrap(),
            "--policy",
            policy.to_str().unwrap(),
            "--deterministic",
            "--format",
            "json",
        ]);
        ["Matched", "Passed", "SkippedUnknown"].map(|k| {
            v["ruleSummaries"][0][format!("routines{k}")]
                .as_u64()
                .unwrap()
        })
    };
    assert_eq!(counts("User"), [0, 1, 0], "every object is read");
    // WRONG: [0, 0, 1] is right.
    assert_eq!(counts(CUT), [1, 0, 0], "ENG-1259");
}

/// `impact --base`: a routine of an object that one side doesn't read is neither deleted nor added,
/// and what a routine does through such an object is not compared. A routine that is really gone is
/// deleted.
///
/// DISCRIMINATION: `may_not_read` always false (rows 1 and 2); `compute` without the use of
/// `not_comparable` (the row of `Use.R`).
#[test]
fn impact_calls_no_routine_of_an_unread_object_deleted_or_added() {
    use crate::cli_impact_base::{impact, repo};
    let sources = |header: &str, line: &str| {
        format!(
            r#"codeunit 50142 Use
{{
    procedure R()
    var
        One: Record "FX One";
    begin
        {line}
        Codeunit.Run(50141);
    end;
}}
codeunit 50141 {header}
{{
    trigger OnRun()
    var
        One: Record "FX One";
    begin
        {line}
        One.Insert();
    end;
}}
"#
        )
    };
    let ask = |base: &str, new: &str| {
        let r = repo(base);
        r.write("src/Core.al", new);
        // The text says that the counts are not complete, and only beside an unread object.
        let out = command(env!("CARGO_BIN_EXE_alsem"))
            .args(["impact", r.ws().to_str().unwrap(), "--base", "HEAD"])
            .arg("--no-tests")
            .env("AL_SEM_IMPACT_BASE_CACHE", r.cache())
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let said = String::from_utf8(out.stdout).unwrap();
        let cut = (base.to_string() + new).contains("#if");
        let not_complete = "not complete: an object is not read";
        assert_eq!(said.contains(not_complete), cut, "{said}");
        assert_eq!(said.contains("complete inventories"), !cut, "{said}");
        let v = impact(&r, &[]);
        // Each count of changed routines says how many it can't judge.
        let not_known = v["behavior"]["notKnown"].as_u64();
        assert_eq!(not_known.is_some(), cut, "{v:#}");
        let counts = said.matches("behavior changed in ").count();
        assert!(counts > 0, "{said}");
        let beside = not_known.map_or(0, |n| {
            said.matches(&format!("paired with the base (not known for {n} more"))
                .count()
        });
        assert_eq!(beside, if cut { counts } else { 0 }, "{said}");
        v
    };
    let root = |v: &Value, name: &str| -> Value {
        (v["roots"].as_array().unwrap().iter())
            .find(|r| r["display"].as_str().unwrap().ends_with(name))
            .unwrap_or_else(|| panic!("{name}: {v:#}"))
            .clone()
    };
    let (whole, edited) = (sources("User", ""), sources("User", "One.Init();"));
    let (cut, cut_edited) = (sources(CUT, ""), sources(CUT, "One.Init();"));
    let gone = edited[..edited.find("codeunit 50141").unwrap()].to_string();

    let v = ask(&whole, &gone);
    assert_eq!(v["behavior"]["deleted"], 1, "really gone: {v:#}");
    assert_eq!(v["deleted"][0]["notKnown"], Value::Null);

    let v = ask(&whole, &cut_edited);
    assert_eq!(v["behavior"]["deleted"], 0, "cut on the new side: {v:#}");
    let why = v["deleted"][0]["notKnown"].as_str().unwrap();
    assert!(why.contains("src/Core.al:11"), "{why}");
    let why = root(&v, "::R")["delta"]["notComputed"].to_string();
    assert!(why.contains("one side does not have"), "{why}");

    let v = ask(&cut, &edited);
    assert_eq!(v["behavior"]["added"], 0, "cut in the base: {v:#}");
    let run = root(&v, "::OnRun");
    assert_eq!(run["delta"]["pairing"], "notKnown", "{run:#}");
    let v = ask(&gone, &edited);
    assert_eq!(v["behavior"]["added"], 1, "really new: {v:#}");
}

/// A `local` subscriber of an event in an unread object: `--analyze` doesn't say "never called".
/// It does where the object is not there at all.
///
/// DISCRIMINATION: `expression_may_call` without the subscribers.
#[test]
fn a_subscriber_of_an_unread_object_is_not_called_unused() {
    let hint = |header: &str| {
        let user = format!(
            r#"codeunit 50141 {header}
{{
    [IntegrationEvent(false, false)]
    procedure OnDone()
    begin
    end;
}}
codeunit 50143 Hears
{{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::User, OnDone, '', false, false)]
    local procedure Hear()
    begin
    end;

    local procedure Idle()
    begin
    end;
}}
"#
        );
        let t = tempfile::tempdir().unwrap();
        workspace(t.path(), &[("user.al", &user)]);
        let out = command(env!("CARGO_BIN_EXE_al-call-hierarchy"))
            .args(["--project", t.path().to_str().unwrap()])
            .args(["--analyze", "--format", "json"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let said = String::from_utf8(out.stdout).unwrap();
        ["Hear", "Idle"].map(|p| said.contains(&format!("Hears.{p}' is never called")))
    };
    assert_eq!(hint("User"), [false, true], "read");
    assert_eq!(hint("Other"), [true, true], "not there");
    assert_eq!(hint(CUT), [false, true], "not read");
}

/// ENG-1237: a workspace where every object has a cut header has no model, and `analyze` still
/// names the file.
///
/// DISCRIMINATION: `empty_output_result` without the rows of `cut_header`.
#[test]
fn analyze_names_the_file_when_nothing_else_is_read() {
    let t = tempfile::tempdir().unwrap();
    workspace(
        t.path(),
        &[("user.al", &format!("codeunit 50141 {CUT}\n{{\n}}\n"))],
    );
    let v = alsem(&["analyze", t.path().to_str().unwrap(), "--format", "json"]);
    let rows: Vec<&str> = (v["diagnostics"].as_array().unwrap().iter())
        .filter_map(|d| d["message"].as_str())
        .filter(|m| m.contains("src/user.al"))
        .collect();
    assert_eq!(rows.len(), 1, "{v:#}");
    assert!(rows[0].contains("so the object is not read"), "{rows:?}");
}
