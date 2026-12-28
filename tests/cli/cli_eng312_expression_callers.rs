//! ENG-312: an expression outside a routine (a page field's source, a property value)
//! makes no call site, so no reader may say "nobody calls" a routine it may call. Each
//! row runs the same workspace with the expression and with a plain value in its place:
//! the expression is the only difference.

use std::path::Path;
use std::process::Command;

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::inputs::WorkspaceInputs;
use al_sem::program::model::calls::CallTarget;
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
            .all_edges()
            .expect("a single-app model keeps every edge")
            .iter()
            .any(|e| e.target == CallTarget::One(r.id.clone())),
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
        card.contains("an expression al-sem does not follow may call it"),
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

/// A page action checks `Name` before it calls `Stamp`; the page's field calls it with no
/// check. `explain` printed the check as a `caller rule` (d65 reads the same rules).
#[test]
fn no_caller_rule_for_a_routine_a_page_may_call() {
    let card = |source: &str| {
        let mut files = sources(source, "");
        files[0].1 = files[0].1.replace(
            "    var Help:",
            "    actions { area(Processing) { action(DoStamp) { trigger OnAction() begin Rec.TestField(Name); Stamp(); end; } } }\n\n    local procedure Stamp(): Text\n    begin\n        Rec.Name := 'x';\n        Rec.Modify();\n    end;\n\n    var Help:",
        );
        let dir = workspace(&files);
        alsem(
            dir.path(),
            &[
                "explain",
                ".",
                "--routine",
                "E312 Card::Stamp",
                "--format",
                "human",
            ],
        )
    };
    let control = card("''");
    assert!(
        control.contains("caller rule (checked by 1 caller"),
        "control: {control}"
    );
    let marked = card("Stamp()");
    assert!(!marked.contains("caller rule"), "{marked}");
}

/// `query touches --direction up` said "no transitive callers" of a routine a page calls.
#[test]
fn query_up_does_not_say_no_callers() {
    let helper = "    internal procedure Label(): Text\n    var C: Record \"E312 Cust\";\n    begin\n        C.ModifyAll(Name, 'x');\n    end;\n";
    let up = |source: &str| {
        let dir = workspace(&sources(source, helper));
        alsem(
            dir.path(),
            &[
                "query",
                "touches",
                ".",
                "--from",
                "E312 Help::Label",
                "--table",
                "E312 Cust",
                "--direction",
                "up",
            ],
        )
    };
    let control = up("''");
    assert!(
        control.contains("up: no transitive callers\n"),
        "control: {control}"
    );
    let marked = up("Help.Label()");
    assert!(
        marked.contains("one the call graph does not show may call it"),
        "{marked}"
    );
}

/// Code the parser lost may call any routine that is not `local`: `explain` says so too
/// (the attribute is ENG-593's, whose recovery drops every routine after it; the
/// subscriber comment lets the lost code run from other files, `Recovery::anywhere`).
#[test]
fn explain_says_lost_code_may_call_it() {
    let broken = "codeunit 50314 \"E312 Broken\"\n{\n    // [EventSubscriber(\n    [IntegrationEvent(\n#if OLD\n    false, false\n#else\n    true, false\n#endif\n    procedure Gone()\n    begin\n        Help.Label();\n    end;\n\n    var Help: Codeunit \"E312 Help\";\n}\n".to_string();
    assert!(
        al_syntax::parse(&broken)
            .recovery
            .is_some_and(|r| r.lost && r.anywhere),
        "precondition: lost code that may run from anywhere"
    );
    let card = |files: &[(&str, String)]| {
        let dir = workspace(files);
        alsem(
            dir.path(),
            &[
                "explain",
                ".",
                "--routine",
                "E312 Help::Label",
                "--format",
                "human",
            ],
        )
    };
    let [page, help] = sources("''", INTERNAL_HELPER);
    let control = card(&[page.clone(), help.clone()]);
    assert!(!control.contains("could not parse"), "control: {control}");
    let lost = card(&[page, help, ("src/Broken.al", broken)]);
    assert!(
        lost.contains("code al-sem could not parse may call it"),
        "{lost}"
    );
}

const COMMITTER: &str =
    "    procedure DoCommit(): Text\n    begin\n        Commit();\n        exit('');\n    end;\n";
const GAP_NOTE: &str = "expressions outside its routines";

/// `replacen` that must match once (an edit that matched nothing would prove nothing).
fn swap(text: &str, old: &str, new: &str) -> String {
    assert_eq!(text.matches(old).count(), 1, "{old:?} in {text}");
    text.replacen(old, new, 1)
}

/// `prove <routine> <question> [extra]` on `files`: the answer and the whole output.
fn prove_on(
    files: &[(&str, String)],
    routine: &str,
    question: &str,
    extra: &[&str],
) -> (String, String) {
    let dir = workspace(files);
    let out = alsem(
        dir.path(),
        &[&["prove", ".", routine, question][..], extra].concat(),
    );
    let v: serde_json::Value = serde_json::from_str(&out).expect("json");
    let answer = v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (answer, out)
}

/// A runner codeunit whose `Open` runs `page` with `how` (`{}` stands for the page).
fn runner(how: &str, page: &str) -> (&'static str, String) {
    let var = if how.starts_with('P') {
        format!("    var P: Page {page};\n")
    } else {
        String::new()
    };
    let call = how.replace("{}", page);
    (
        "src/Run.al",
        format!(
            "codeunit 50313 \"E312 Run\"\n{{\n    procedure Open()\n{var}    begin\n        {call}\n    end;\n}}\n"
        ),
    )
}

/// Control `no`, gap `unknown` with prove's note.
fn assert_gap(case: &str, control: (String, String), gap: (String, String)) {
    assert_eq!(control.0, "no", "{case} control: {}", control.1);
    assert!(
        !control.1.contains(GAP_NOTE),
        "{case} control: {}",
        control.1
    );
    assert_eq!(gap.0, "unknown", "{case}: {}", gap.1);
    assert!(gap.1.contains(GAP_NOTE), "{case}: {}", gap.1);
}

/// ENG-312 4b: a run of a page whose field source calls code is a coverage gap, so `prove`
/// answers `unknown`, never a definite `no`, through it. Keyword and variable runs (review
/// F1), with no trigger (a run that resolves to nothing) and with one (a resolved run).
#[test]
fn prove_does_not_say_no_through_a_page_with_expressions() {
    let page = "\"E312 Card\"";
    for how in ["Page.RunModal(Page::{});", "P.RunModal();"] {
        for trigger in ["", "trigger OnOpenPage() begin end;\n    "] {
            let prove = |source: &str| {
                let [(path, text), help] = sources(source, COMMITTER);
                let text = swap(&text, "var Help", &format!("{trigger}var Help"));
                prove_on(
                    &[(path, text), help, runner(how, page)],
                    "Open",
                    "may-commit",
                    &[],
                )
            };
            assert_gap(
                &format!("{how} {trigger:?}"),
                prove("Name"),
                prove("Help.DoCommit()"),
            );
        }
    }
}

/// Review F4: the page's source table has the expression (a field's `CaptionClass`).
#[test]
fn prove_counts_the_source_tables_expressions() {
    let prove = |caption: &str| {
        let [(path, text), help] = sources("Name", COMMITTER);
        let text = swap(
            &text,
            "field(2; Name; Text[100]) { }",
            &format!("field(2; Name; Text[100]) {{ {caption} }}"),
        );
        let text = swap(
            &text,
            "    keys { key(PK; \"No.\") { } }\n}",
            "    keys { key(PK; \"No.\") { } }\n    var Help: Codeunit \"E312 Help\";\n}",
        );
        let files = [
            (path, text),
            help,
            runner("Page.RunModal(Page::{});", "\"E312 Card\""),
        ];
        prove_on(&files, "Open", "may-commit", &[])
    };
    assert_gap(
        "source table",
        prove(""),
        prove("CaptionClass = Help.DoCommit();"),
    );
}

/// Review F5: an extension that names its page by number has the expression.
#[test]
fn prove_counts_an_extension_by_number() {
    let prove = |source: &str| {
        let [page, help] = sources("Name", COMMITTER);
        let ext = format!(
            "pageextension 50315 \"E312 Ext\" extends 50311\n{{\n    layout {{ addlast(Content) {{ field(X; {source}) {{ }} }} }}\n    var Help2: Codeunit \"E312 Help\";\n}}\n"
        );
        let files = [
            page,
            help,
            ("src/Ext.al", ext),
            runner("Page.RunModal(Page::{});", "\"E312 Card\""),
        ];
        prove_on(&files, "Open", "may-commit", &[])
    };
    assert_gap("extends 50311", prove("Name"), prove("Help2.DoCommit()"));
}

/// Review F6: a page name with an escaped quote.
#[test]
fn prove_matches_a_name_with_an_escaped_quote() {
    let page = "\"E312 \"\"Q\"\" Card\"";
    // With a trigger the run resolves, and the key comes from the model object's name.
    for trigger in ["", "trigger OnOpenPage() begin end;\n    "] {
        let prove = |source: &str| {
            let [(path, text), help] = sources(source, COMMITTER);
            let text = swap(
                &text,
                "page 50311 \"E312 Card\"",
                &format!("page 50311 {page}"),
            );
            let text = swap(&text, "var Help", &format!("{trigger}var Help"));
            prove_on(
                &[(path, text), help, runner("Page.RunModal(Page::{});", page)],
                "Open",
                "may-commit",
                &[],
            )
        };
        let case = format!("escaped quote {trigger:?}");
        assert_gap(&case, prove("Name"), prove("Help.DoCommit()"));
    }
}

/// Review F2: `commit-between` named only the gaps it knew, so it answered `no`.
#[test]
fn commit_between_does_not_say_no_through_a_page_with_expressions() {
    let go = "codeunit 50313 \"E312 Run\"\n{\n    procedure Go()\n    var C: Record \"E312 Cust\";\n    begin\n        C.Insert();\n        Page.RunModal(Page::\"E312 Card\");\n        C.Modify();\n    end;\n}\n";
    assert!(
        go.lines().nth(5).unwrap().contains("Insert")
            && go.lines().nth(7).unwrap().contains("Modify")
    );
    let prove = |source: &str| {
        let [page, help] = sources(source, COMMITTER);
        let files = [page, help, ("src/Run.al", go.to_string())];
        let sites = ["--after", "src/Run.al:6", "--before", "src/Run.al:8"];
        prove_on(&files, "E312 Run::Go", "commit-between", &sites)
    };
    let (control, gap) = (prove("Name"), prove("Help.DoCommit()"));
    assert_eq!(control.0, "no", "control: {}", control.1);
    assert_eq!(gap.0, "unknown", "{}", gap.1);
    assert!(gap.1.contains("expression-not-followed"), "{}", gap.1);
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
            && impact.contains("an expression al-sem does not follow may call it"),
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
