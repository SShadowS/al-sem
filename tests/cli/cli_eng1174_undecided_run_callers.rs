//! ENG-1174: a call that may run an object is a possible caller of the object's triggers, also when
//! al-sem cannot decide whether it is the run. `if Q.Open then` reads a column `Open` in one build
//! and opens the query in another; `R.SaveAsPdf(X)` is the platform's method or the report's own
//! procedure. Asked downward, such a call was `unknown`; asked upward it was no caller at all, so
//! `callers-have-pending-writes` and `callers-intercept-errors` said a firm `no`.
//!
//! DISCRIMINATION, in `full::site_open_bounds`: leave one method out of the runs, and its rows (no
//! other) read `no`; bound a known object by its kind, and the other query's trigger reads
//! `unknown`; drop the `MayRun::Kind` test, and the codeunit's and interface's rows read `unknown`.

use std::process::Command;

/// `H.Work()`'s answers, for a workspace of `source` beside it, `Log` and `Cust`: `callers-have-
/// pending-writes`, `callers-intercept-errors`. Nothing outside the workspace calls it.
fn answers(source: &str) -> [String; 2] {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"11741174-0000-4000-8000-000000001174","name":"E1174","publisher":"t","version":"1.0.0.0","runtime":"15.0","target":"OnPrem","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/base.al"), BASE).unwrap();
    // `#define`s hold for their own file, so each object has one.
    for (i, object) in source.split("//FILE\n").enumerate() {
        std::fs::write(t.path().join(format!("src/f{i}.al")), object).unwrap();
    }
    ["callers-have-pending-writes", "callers-intercept-errors"].map(|property| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", t.path().to_str().unwrap(), "H::Work", property])
            .args(["--no-dependents", "--deterministic"])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("{property}: {e}; {}", String::from_utf8_lossy(&out.stderr))
        });
        let answer = v["payload"]["result"]["answer"].as_str();
        answer.unwrap_or_else(|| panic!("no answer: {v:#}")).into()
    })
}

const BASE: &str = r#"table 50100 "Log"
{
    fields { field(1; K; Integer) { AutoIncrement = true; } }
    keys { key(PK; K) { } }
}
table 50101 "Cust"
{
    fields { field(1; No; Code[20]) { } field(2; Flag; Boolean) { } }
    keys { key(PK; No) { } }
}
codeunit 50102 "H"
{
    Access = Internal;

    procedure Work()
    begin
        Error('x');
    end;
}
"#;

/// A codeunit that makes `call` with an insert pending (`Go`), and inside a try function (`Outer`).
/// `var`: the declaration of `X`.
fn caller(var: &str, call: &str) -> String {
    format!(
        r#"codeunit 50110 "C"
{{
    Access = Internal;

    procedure Go()
    var
        L: Record "Log";
        C: Code[20];
{var}
    begin
        L.Insert();
{call}
    end;

    [TryFunction]
    local procedure TryGo()
    var
        C: Code[20];
{var}
    begin
{call}
    end;

    procedure Outer()
    begin
        if TryGo() then;
    end;
}}
"#
    )
}

/// The query `Q`, whose `OnBeforeOpen` calls `H.Work()`.
fn query(define: &str, columns: &str, code: &str) -> String {
    format!(
        r#"{define}query 50111 "Q"
{{
    elements
    {{
        dataitem(D; "Cust")
        {{
{columns}
        }}
    }}
    trigger OnBeforeOpen()
    var
        H: Codeunit "H";
    begin
        H.Work();
    end;
{code}}}
"#
    )
}

/// The report or XMLport `P`, whose `start` trigger calls `H.Work()`.
fn runs_work(kind: &str, start: &str, define: &str, code: &str) -> String {
    let body = match kind {
        "report" => "    ProcessingOnly = true;",
        _ => "    schema { textelement(Root) { } }",
    };
    format!(
        r#"{define}{kind} 50112 "P"
{{
{body}
    trigger {start}()
    var
        H: Codeunit "H";
    begin
        H.Work();
    end;
{code}}}
"#
    )
}

/// A procedure `name` of the object's own, in one build only. The file defines something else, so
/// al-sem cannot tell whether that build is the caller's.
fn own(name: &str, parameter: &str) -> String {
    format!("#if FEATURE\n    procedure {name}({parameter})\n    begin\n    end;\n#endif\n")
}

const UNKNOWN: [&str; 2] = ["unknown", "unknown"];
const NO: [&str; 2] = ["no", "no"];
const YES: [&str; 2] = ["yes", "yes"];
const VALUE: &str = "        if X.Open then\n            exit;";
const QUERY: &str = "        X: Query \"Q\";";

/// A column `Open` takes the name read without parentheses, in the builds that have it.
#[test]
fn a_read_that_may_open_the_query_is_a_caller_of_its_trigger() {
    let read =
        |columns: &str| answers(&[query("", columns, ""), caller(QUERY, VALUE)].join("//FILE\n"));
    let one_build =
        "#if A\n            column(Open; Flag) { }\n#else\n            column(No; No) { }\n#endif";
    assert_eq!(read(one_build), UNKNOWN, "a column in one build");
    assert_eq!(
        read("            column(No; No) { }"),
        YES,
        "no such column"
    );
    assert_eq!(
        read("            column(Open; Flag) { }"),
        NO,
        "always a column"
    );
}

/// Each method that runs an object under another name than `Run`, where the object may have its own
/// procedure of that name.
#[test]
fn a_call_that_may_run_the_object_is_a_caller_of_its_trigger() {
    let other = "#define OTHER\n";
    let not_there = |call: &str| format!("#if not FEATURE\n        {call}\n#endif");
    for method in ["SaveAsPdf", "SaveAsXml", "Execute", "Print"] {
        let report = runs_work("report", "OnPreReport", other, &own(method, "C: Code[20]"));
        let go = caller(
            "        X: Report \"P\";",
            &not_there(&format!("X.{method}(C);")),
        );
        assert_eq!(
            answers(&[report, go].join("//FILE\n")),
            UNKNOWN,
            "report {method}"
        );
    }
    let q = |method: &str, parameter: &str, call: &str| {
        let q = query(
            other,
            "            column(No; No) { }",
            &own(method, parameter),
        );
        answers(&[q, caller(QUERY, &not_there(call))].join("//FILE\n"))
    };
    assert_eq!(
        q("SaveAsCsv", "C: Code[20]", "X.SaveAsCsv(C);"),
        UNKNOWN,
        "query SaveAsCsv"
    );
    assert_eq!(q("Open", "", "X.Open();"), UNKNOWN, "query Open");
}

/// `X` is an object in one build and a codeunit in the other, so its type is not known: any object
/// with such a method may run.
#[test]
fn a_call_on_one_of_two_types_is_a_caller_of_the_objects_trigger() {
    let one_of = |object: &str, method: &str, call: &str, source: String| {
        let var =
            format!("#if A\n        X: Codeunit \"Moves\";\n#else\n        X: {object};\n#endif");
        let moves = format!(
            "codeunit 50113 \"Moves\"\n{{\n    procedure {method}\n    begin\n    end;\n}}\n"
        );
        let go = caller(&var, &format!("        X.{call};"));
        answers(&[source, moves, go].join("//FILE\n"))
    };
    for method in ["Import", "Export"] {
        let xmlport = runs_work("xmlport", "OnPreXmlPort", "", "");
        let call = format!("{method}()");
        let got = one_of("XmlPort \"P\"", &call, &call, xmlport);
        assert_eq!(got, UNKNOWN, "XMLport {method}");
    }
    let report = runs_work("report", "OnPreReport", "", "");
    let got = one_of("Report \"P\"", "Print(C: Code[20])", "Print(C)", report);
    assert_eq!(got, UNKNOWN, "report Print");
    let q = query("", "            column(No; No) { }", "");
    let got = one_of("Query \"Q\"", "Open()", "Open()", q);
    assert_eq!(got, UNKNOWN, "query Open");
}

/// A codeunit or an interface that is not loaded has methods al-sem cannot see, but it is no XMLport
/// and no report.
#[test]
fn a_call_on_a_known_type_that_runs_nothing_is_no_caller() {
    for (what, var, call, object) in [
        ("codeunit Import", "Codeunit", "Import()", "xmlport"),
        ("interface Export", "Interface", "Export()", "xmlport"),
        ("codeunit Print", "Codeunit", "Print(C)", "report"),
    ] {
        let start = match object {
            "report" => "OnPreReport",
            _ => "OnPreXmlPort",
        };
        let go = caller(
            &format!("        X: {var} \"Elsewhere\";"),
            &format!("        X.{call};"),
        );
        let got = answers(&[runs_work(object, start, "", ""), go].join("//FILE\n"));
        assert_eq!(got, NO, "{what}");
    }
}

/// The undecided read can only open its own query: another query, or a report, that nobody runs
/// keeps its `no`.
#[test]
fn an_undecided_call_that_cannot_run_the_object_is_no_caller() {
    let columns =
        "#if A\n            column(Open; Flag) { }\n#else\n            column(No; No) { }\n#endif";
    let quiet = query("", columns, "").replace("        H.Work();\n", "");
    let other = query("", "            column(No; No) { }", "")
        .replace("query 50111 \"Q\"", "query 50114 \"Q2\"");
    for (what, object) in [
        ("another query", other),
        ("a report", runs_work("report", "OnPreReport", "", "")),
    ] {
        let got = answers(&[quiet.clone(), object, caller(QUERY, VALUE)].join("//FILE\n"));
        assert_eq!(got, NO, "{what}");
    }
}
