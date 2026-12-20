//! ENG-312: an expression outside a routine (a page field's source, a property value)
//! makes no call site, so no reader may say "nobody calls" a routine it may call. Each
//! row runs the same workspace with the expression and with a plain value in its place:
//! the expression is the only difference.

use std::path::Path;
use std::process::Command;

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::inputs::WorkspaceInputs;
use al_sem::program::model::program_calls::assemble_and_resolve_workspace_program;
use al_sem::program::model::workspace::{AssemblyNeeds, Model};

const APP: &str = r#"{"id":"e3120000-0000-4000-8000-0000000000a1","name":"E312","publisher":"probe","version":"1.0.0.0","runtime":"13.0","dependencies":[]}"#;

/// The table, a helper codeunit, and a page whose field shows `source`.
fn sources(source: &str, helper: &str) -> [(&'static str, String); 2] {
    let page = format!(
        r#"table 50310 "E312 Cust"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} field(2; Name; Text[100]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}

page 50311 "E312 Card"
{{
    SourceTable = "E312 Cust";
    layout {{ area(Content) {{ field(Shown; {source}) {{ }} }} }}
    var Help: Codeunit "E312 Help";
}}
"#
    );
    [
        ("src/Page.al", page),
        (
            "src/Help.al",
            format!("codeunit 50312 \"E312 Help\"\n{{\n{helper}}}\n"),
        ),
    ]
}

fn workspace(files: &[(&str, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.json"), APP).unwrap();
    for (rel, text) in files {
        let p = dir.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

fn model(dir: &Path) -> Model {
    let inputs = WorkspaceInputs::read(dir, &Default::default());
    assemble_and_resolve_workspace_program(&inputs, true, AssemblyNeeds::BASE).expect("build")
}

/// The routines `detector` names first in its findings, sorted, and its skip counts.
fn run(m: &Model, detector: &str) -> (Vec<String>, std::collections::BTreeMap<String, u64>) {
    let selected: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == detector)
        .collect();
    assert_eq!(selected.len(), 1, "{detector}");
    let out = run_detectors(m, &selected);
    let mut names: Vec<String> = out
        .findings
        .iter()
        .map(|f| f.root_cause.split_whitespace().next().unwrap_or("").into())
        .collect();
    names.sort();
    let skips = out
        .detector_stats
        .iter()
        .find(|s| s.detector == detector)
        .map(|s| s.skipped.clone().into_iter().collect())
        .unwrap_or_default();
    (names, skips)
}

fn alsem(ws: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(ws)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.code().is_some_and(|c| c <= 1),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// The precondition every row states: the helper's only caller is the expression.
fn only_the_expression_calls(m: &Model, name: &str, marked: bool) {
    let r = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("{name} assembled"));
    assert!(r.body_available, "{name} has a body");
    assert!(
        !m.calls
            .edges
            .iter()
            .any(|e| e.to.as_deref() == Some(&*r.id)),
        "precondition: no call site calls {name}"
    );
    assert_eq!(
        m.calls.expression_called.contains(&r.id),
        marked,
        "{name} marked"
    );
}

const INTERNAL_HELPER: &str =
    "    internal procedure Label(): Text\n    begin\n        exit('x');\n    end;\n";

/// d14 reported an `internal` helper only a page calls as dead.
#[test]
fn d14_does_not_call_a_helper_a_page_shows_dead() {
    let case = |source: &str| {
        let dir = workspace(&sources(source, INTERNAL_HELPER));
        let m = model(dir.path());
        only_the_expression_calls(&m, "Label", source != "''");
        run(&m, "d14-dead-routine")
    };
    assert_eq!(case("''").0, ["Label"], "control: dead without the page");
    let (names, skips) = case("Help.Label()");
    assert!(names.is_empty(), "{names:?}");
    assert_eq!(skips.get("unseenCaller"), Some(&1));
    // Without parentheses alc calls it too.
    assert!(case("Help.Label").0.is_empty());
}

/// A page's `local` procedure every call site passes `false` to, which the page's field
/// calls with `true`: the parameter is not constant.
#[test]
fn d32_skips_a_parameter_a_page_may_pass() {
    let run32 = |source: &str| {
        let mut files = sources(source, "");
        files[0].1 = files[0].1.replace(
            "    var Help:",
            "    trigger OnOpenPage()\n    begin\n        Pick(false);\n        Pick(false);\n    end;\n\n    local procedure Pick(Short: Boolean): Text\n    begin\n        if Short then exit('s');\n    end;\n\n    var Help:",
        );
        let dir = workspace(&files);
        run(&model(dir.path()), "d32-constant-boolean-parameter").0
    };
    assert_eq!(run32("''"), ["Pick"], "control");
    assert!(run32("Pick(true)").is_empty());
}

/// `explain` said `callers: none` for a routine a page calls.
#[test]
fn explain_says_an_expression_may_call_it() {
    let dir = workspace(&sources("Help.Label()", INTERNAL_HELPER));
    let card = alsem(
        dir.path(),
        &[
            "explain",
            ".",
            "--routine",
            "E312 Help::Label",
            "--format",
            "human",
        ],
    );
    assert!(
        card.contains("an expression outside a routine may call it"),
        "{card}"
    );
    let dir = workspace(&sources("''", INTERNAL_HELPER));
    let card = alsem(
        dir.path(),
        &[
            "explain",
            ".",
            "--routine",
            "E312 Help::Label",
            "--format",
            "human",
        ],
    );
    assert!(!card.contains("an expression outside"), "control: {card}");
}

/// `impact` printed no hidden reason at all; `tests` named the reason "other".
#[test]
fn impact_and_tests_name_the_expression() {
    // `tests` judges a selection only with a test to select from.
    let test = "codeunit 50313 \"E312 Test\"\n{\n    Subtype = Test;\n\n    [Test]\n    procedure T()\n    begin\n    end;\n}\n".to_string();
    let [page, help] = sources("Help.Label()", INTERNAL_HELPER);
    let dir = workspace(&[page, help, ("src/Test.al", test)]);
    let routine = ["--routine", "E312 Help::Label"];
    let impact = alsem(
        dir.path(),
        &[&["impact", ".", "--no-tests"][..], &routine].concat(),
    );
    assert!(
        impact.contains("may also run with no call site shown")
            && impact.contains("an expression outside a routine may call it"),
        "{impact}"
    );
    let tests = alsem(dir.path(), &[&["tests", "."][..], &routine].concat());
    // The human text names the class; the JSON carries the sentence.
    assert!(
        tests.contains("hidden-callers") && tests.contains("expression-caller 1"),
        "{tests}"
    );
    let dir = workspace(&sources("''", INTERNAL_HELPER));
    let impact = alsem(
        dir.path(),
        &[&["impact", ".", "--no-tests"][..], &routine].concat(),
    );
    assert!(!impact.contains("no call site shown"), "control: {impact}");
}
