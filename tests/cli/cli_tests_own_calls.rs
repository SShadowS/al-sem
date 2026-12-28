//! ENG-1222: a call the engine can't decide may still be the calling object's own procedure, so
//! `alsem tests` and `alsem impact` follow it there. The apps: `Old Base` (the test app asks for a
//! newer version than the one that is there), the production app `Own Prod` and its tests. Every
//! case `X` is a way `<X>Start` -> `<X>Step` -> `Goals.<X>Goal`, with the test `Runs<X>`; the step is
//! the call that isn't decided.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::cli_eng382_undecided_sites::prove;

const BASE: &str =
    r#""id":"12220000-0000-4000-8000-000000000001","name":"Old Base","publisher":"p""#;
const PROD: &str = r#""id":"12220000-0000-4000-8000-000000000002","name":"Own Prod","publisher":"p","version":"1.0.0.0""#;
const GONE: &str = r#""id":"12220000-0000-4000-8000-000000000009","name":"Gone","publisher":"p","version":"1.0.0.0""#;

const BASE_CODE: &str = r#"
table 50140 "B Pallet"
{
    fields { field(1; K; Integer) { } }
    procedure BaseStep(Nr: Integer) begin end;
}
page 50141 "B Card"
{
    SourceTable = "B Pallet";
}
"#;

/// The case, and what starts it: the test's variable and call.
const CASES: [(&str, &str, &str); 32] = [
    // An own procedure, called bare and over `this`.
    ("Bare", "Record \"B Pallet\"", "BareStart"),
    ("This", "Record \"B Pallet\"", "ThisStart"),
    // One of two own procedures takes the call.
    ("Two", "Record \"B Pallet\"", "TwoStart"),
    // The own procedure stands in an `#if`.
    ("Cond", "Record \"B Pallet\"", "CondStart"),
    ("NoArg", "Record \"B Pallet\"", "NoArgStart"),
    // A sibling extension's.
    ("Sibling", "Record \"B Pallet\"", "SiblingStart"),
    // The own one takes two arguments, the sibling's the one the call has.
    ("Arity", "Record \"B Pallet\"", "ArityStart"),
    // The base's own, beside an own one: the change is to `BaseStep` itself.
    ("Base", "Record \"B Pallet\"", "BaseStart"),
    // A page calls its record's procedure bare.
    ("Row", "Page \"P Card\"", "RowStart"),
    ("Page", "Page \"B Card\"", "PageStart"),
    // So does a page extension, here inside a `with` on another record.
    ("PageRow", "Page \"B Card\"", "PageRowStart"),
    // The page's record isn't known: its app isn't there.
    ("Gone", "Page \"P Gone\"", "GoneStart"),
    // The call raises an own event; the change is behind its subscriber.
    ("Event", "Page \"P Gone\"", "EventStart"),
    // The own procedure has the name of a record's method.
    ("Platform", "Record \"P Table\"", "PlatformStart"),
    // So has a procedure of the implicit record, called bare: the table's, an extension's.
    ("RowTable", "Page \"P Row\"", "RowTableStart"),
    ("RowExt", "Page \"P Card\"", "RowExtStart"),
    ("Item", "Report \"P Report\"", "Run"),
    ("OnRun", "Codeunit \"P On Run\"", "Run"),
    // The own procedure has the name of a page's or a report's method.
    ("PageOwn", "Page \"P Row\"", "PageOwnStart"),
    ("ReportOwn", "Report \"P Report\"", "ReportOwnStart"),
    // Another object calls the extension's procedure through the record.
    ("Record", "Codeunit \"P Caller\"", "RecordStart"),
    ("Outside", "Codeunit \"P Caller\"", "OutsideStart"),
    ("CondOutside", "Codeunit \"P Caller\"", "CondOutsideStart"),
    ("Unit", "Codeunit \"P Caller\"", "UnitStart"),
    // The own procedure has the name of a platform function that a bare call can run.
    ("Listed", "Record \"B Pallet\"", "ListedStart"),
    ("Commit", "Record \"B Pallet\"", "CommitStart"),
    // The change is behind an own event's raise.
    ("Raise", "Page \"P Gone\"", "RaiseStart"),
    // The start reaches the step over a longer way of known calls too.
    ("Both", "Page \"P Gone\"", "BothStart"),
    // The start calls `PairGoal` itself, `PairFarGoal` is behind a step.
    ("Pair", "Page \"P Gone\"", "PairStart"),
    // The test declares a page that calls the goal; its way of calls alone is only possible.
    (
        "Shown",
        "Page \"P Gone\"; T: TestPage \"P Shown\"",
        "ShownStart",
    ),
    // The test's page and the start's known calls lead to `FarSureGoal`, the undecided one here.
    ("Far", "Page \"P Gone\"; T: TestPage \"P Far\"", "FarStart"),
    // Behind the step a page calls the goal, and a longer way of calls does.
    ("Long", "Page \"P Gone\"", "LongStart"),
];

/// Two tests of one goal, `MixGoal`: one over an undecided call, one over a longer way of known ones.
const MIX: [(&str, &str, &str); 2] = [
    ("MixMaybe", "Page \"P Gone\"", "MixStart"),
    ("MixSure", "Codeunit \"P Caller\"", "MixSureStart"),
];

const PROD_CODE: &str = r#"
tableextension 50150 "P Ext" extends "B Pallet"
{
    procedure BareStart() begin BareStep(0, 1); end;
    local procedure BareStep(Nr: Decimal; Times: Integer) var G: Codeunit Goals; begin G.BareGoal(); end;
    procedure ThisStart() begin this.ThisStep(0, 1); end;
    local procedure ThisStep(Nr: Decimal; Times: Integer) var G: Codeunit Goals; begin G.ThisGoal(); end;
    procedure TwoStart() begin TwoStep(0); end;
    local procedure TwoStep(Nr: Decimal) var G: Codeunit Goals; begin G.TwoGoal(); end;
    local procedure TwoStep(T: Text) var G: Codeunit Goals; begin G.OtherGoal(); end;
    procedure CondStart() begin CondStep(0); end;
#if SOMETHING
    local procedure CondStep(Nr: Decimal) var G: Codeunit Goals; begin G.CondGoal(); end;
    procedure CondOpen(Nr: Decimal) var G: Codeunit Goals; begin G.CondOutsideGoal(); end;
    local procedure NoArgStep() var G: Codeunit Goals; begin G.NoArgGoal(); end;
#endif
    procedure NoArgStart() begin NoArgStep(); end;
    procedure SiblingStart() begin SiblingStep(0); end;
    procedure ArityStart() begin ArityStep(0); end;
    local procedure ArityStep(Nr: Decimal; T: Text) var G: Codeunit Goals; begin G.NoGoal(); end;
    procedure BaseStart() begin BaseStep(0); end;
    local procedure BaseStep(T: Text) begin end;
    procedure RecordStep(Nr: Decimal) var G: Codeunit Goals; begin G.RecordGoal(); end;
    procedure RowStep(Nr: Decimal) var G: Codeunit Goals; begin G.RowGoal(); end;
    procedure OffStep(Nr: Decimal) var G: Codeunit Goals; begin G.NoGoal(); end;
    procedure PageRowStep(Nr: Decimal) var G: Codeunit Goals; begin G.PageRowGoal(); end;
    procedure Get(Nr: Decimal) var G: Codeunit Goals; begin G.RowExtGoal(); end;
    procedure ListedStart() begin Upload(0, 1); end;
    local procedure Upload(Nr: Decimal; Times: Integer) var G: Codeunit Goals; begin G.ListedGoal(); end;
    procedure CommitStart() begin Commit(); end;
    local procedure Commit() var G: Codeunit Goals; begin G.CommitGoal(); end;
}
page 50158 "P Card"
{
    SourceTable = "B Pallet";
    procedure RowStart() begin RowStep(0); end;
    procedure RowExtStart() begin Get(0); end;
}
tableextension 50151 "P Ext 2" extends "B Pallet"
{
    procedure SiblingStep(Nr: Decimal) var G: Codeunit Goals; begin G.SiblingGoal(); end;
    local procedure BareStep(Nr: Decimal; Times: Integer) var G: Codeunit Goals; begin G.NoGoal(); end;
    procedure ArityStep(Nr: Decimal) var G: Codeunit Goals; begin G.ArityGoal(); end;
}
#pragma implicitwith disable
pageextension 50152 "P Card Ext" extends "B Card"
{
    procedure PageStart() begin PageStep(0); OffStep(0); end;
    local procedure PageStep(Nr: Decimal) var G: Codeunit Goals; begin G.PageGoal(); end;
}
#pragma implicitwith restore
pageextension 50165 "P Card Ext 2" extends "B Card"
{
    procedure PageRowStart() var T: Record "P Table"; begin with T do PageRowStep(0); end;
}
page 50153 "P Gone"
{
    SourceTable = "Gone Table";
    layout { area(Content) { field(X; PropertyStep(0)) { } } }
    procedure PropertyStep(Nr: Decimal): Integer var G: Codeunit Goals; begin G.PropertyGoal(); end;
    procedure EventStart() begin OnOwnEvent(0); end;
    [IntegrationEvent(false, false)] local procedure OnOwnEvent(Nr: Decimal) begin end;
    procedure GoneStart() begin GoneStep(0); end;
    local procedure GoneStep(Nr: Decimal) var G: Codeunit Goals; begin G.GoneGoal(); end;
    procedure RaiseStart() begin RaiseStep(0); end;
    local procedure RaiseStep(Nr: Decimal) var U: Codeunit "P Raiser"; begin U.Go(); end;
    procedure BothStart() var C: Codeunit "P Caller"; begin BothStep(0); C.BothSure(); end;
    procedure BothStep(Nr: Decimal) var G: Codeunit Goals; begin G.BothGoal(); end;
    procedure PairStart() var G: Codeunit Goals; begin G.PairGoal(); PairStep(0); end;
    local procedure PairStep(Nr: Decimal) var G: Codeunit Goals; begin G.PairFarGoal(); end;
    procedure ShownStart() begin ShownStep(0); end;
    local procedure ShownStep(Nr: Decimal) var G: Codeunit Goals; begin G.ShownGoal(); end;
    procedure MixStart() begin MixStep(0); end;
    procedure MixStep(Nr: Decimal) var G: Codeunit Goals; begin G.MixGoal(); end;
    procedure FarStart() var C: Codeunit "P Caller"; begin FarStep(0); C.FarSure(); end;
    local procedure FarStep(Nr: Decimal) var G: Codeunit Goals; begin G.FarGoal(); end;
    procedure LongStart() begin LongStep(0); end;
    local procedure LongStep(Nr: Decimal) var C: Codeunit "P Caller"; begin C.LongRun(); end;
}
page 50170 "P Long"
{
    trigger OnOpenPage() var G: Codeunit Goals; begin G.LongGoal(); end;
}
page 50169 "P Far"
{
    trigger OnOpenPage() var G: Codeunit Goals; begin G.FarSureGoal(); G.FarPageGoal(); end;
}
page 50168 "P Shown"
{
    trigger OnOpenPage() var G: Codeunit Goals; begin G.ShownGoal(); end;
}
codeunit 50166 "P Raiser"
{
    procedure Go() begin OnGo(); end;
    [IntegrationEvent(false, false)] local procedure OnGo() begin end;
}
codeunit 50167 "P Raise Subscriber"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"P Raiser", 'OnGo', '', false, false)]
    local procedure OnGo() var G: Codeunit Goals; begin G.RaiseGoal(); end;
}
table 50154 "P Table"
{
    fields { field(1; K; Integer) { } }
    procedure PlatformStart() begin Rename(0); end;
    procedure Rename(Nr: Decimal) var G: Codeunit Goals; begin G.PlatformGoal(); end;
    procedure Modify(Nr: Decimal) var G: Codeunit Goals; begin G.OutsideGoal(); end;
    procedure Get(Nr: Decimal) var G: Codeunit Goals; begin G.RowTableGoal(); end;
    procedure Next(Nr: Decimal) var G: Codeunit Goals; begin G.ItemGoal(); end;
    procedure SetRange(Nr: Decimal) var G: Codeunit Goals; begin G.OnRunGoal(); end;
}
page 50161 "P Row"
{
    SourceTable = "P Table";
    procedure RowTableStart() begin Get(0); end;
    procedure PageOwnStart() begin Update(0); end;
    procedure Update(Nr: Decimal) var G: Codeunit Goals; begin G.PageOwnGoal(); end;
}
report 50162 "P Report"
{
    dataset { dataitem(It; "P Table") { trigger OnAfterGetRecord() begin Next(0); end; } }
    procedure ReportOwnStart() begin UseRequestPage(0); end;
    procedure UseRequestPage(Nr: Decimal) var G: Codeunit Goals; begin G.ReportOwnGoal(); end;
}
codeunit 50163 "P On Run"
{
    TableNo = "P Table";
    trigger OnRun() begin SetRange(0); end;
}
codeunit 50155 "P Caller"
{
    procedure RecordStart() var C: Record "B Pallet"; begin C.RecordStep(0); end;
    procedure OutsideStart() var T: Record "P Table"; begin T.Modify(0); end;
    procedure CondOutsideStart() var C: Record "B Pallet"; begin C.CondOpen(0); end;
    procedure UnitStart() var U: Codeunit "P Unit"; begin U.Run(0); end;
    procedure BothSure() var P: Page "P Gone"; begin P.BothStep(0); end;
    procedure LongRun() begin Page.Run(Page::"P Long"); LongOne(); end;
    local procedure LongOne() begin LongTwo(); end;
    local procedure LongTwo() begin LongThree(); end;
    local procedure LongThree() var G: Codeunit Goals; begin G.LongGoal(); end;
    procedure FarSure() begin FarSureStep(); end;
    local procedure FarSureStep() var G: Codeunit Goals; begin G.FarSureGoal(); end;
    procedure MixSureStart() begin MixSureStep(); end;
    local procedure MixSureStep() var P: Page "P Gone"; begin P.MixStep(0); end;
}
codeunit 50164 "P Subscriber"
{
    [EventSubscriber(ObjectType::Page, Page::"P Gone", 'OnOwnEvent', '', false, false)]
    local procedure OnEvent(Nr: Decimal) var G: Codeunit Goals; begin G.EventGoal(); end;
}
codeunit 50159 "P Unit"
{
#if SOMETHING
    procedure Run(Nr: Decimal) var G: Codeunit Goals; begin G.UnitGoal(); end;
#endif
}
"#;

/// The production app doesn't see this one, so its pages' calls never run it.
const TEST_EXTENSION: &str = r#"
tableextension 50160 "T Ext" extends "B Pallet"
{
    procedure PageRowStep(T: Text) var G: Codeunit Goals; begin G.NoGoal(); end;
    procedure Get(T: Text) var G: Codeunit Goals; begin G.NoGoal(); end;
}
"#;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The three apps; the test app asks for `asked` of `Old Base`, whose version is 1.0.0.0.
fn program(asked: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let app = |dir: &str, manifest: String, code: &str| {
        write(&t.path().join(dir).join("app.json"), &manifest);
        write(&t.path().join(dir).join("src/A.al"), code);
        write(
            &t.path().join(dir).join("al-sem.dependencies.json"),
            match dir {
                "Base" => r#"{"sources":[]}"#,
                "Prod" => r#"{"sources":["../Base"]}"#,
                _ => r#"{"sources":["../Base","../Prod"]}"#,
            },
        );
    };
    let goals: String = (CASES.iter())
        .map(|(x, _, _)| *x)
        .chain(["Other", "No", "Property", "PairFar", "Mix"])
        .chain(["FarSure", "FarPage"])
        .map(|x| format!("    procedure {x}Goal() begin end;\n"))
        .collect();
    let tests: String = (CASES.iter().chain(&MIX))
        .map(|(x, of, call)| {
            format!("    [Test]\n    procedure Runs{x}() var S: {of}; begin S.{call}(); end;\n")
        })
        .collect();
    app(
        "Base",
        format!(r#"{{{BASE},"version":"1.0.0.0","runtime":"15.0"}}"#),
        BASE_CODE,
    );
    app(
        "Prod",
        format!(
            r#"{{{PROD},"runtime":"15.0","dependencies":[{{{BASE},"version":"1.0.0.0"}},{{{GONE}}}]}}"#
        ),
        &format!("codeunit 50156 Goals\n{{\n{goals}}}\n{PROD_CODE}"),
    );
    app(
        "Test",
        format!(
            r#"{{"id":"12220000-0000-4000-8000-000000000003","name":"Own Tests","publisher":"p","version":"1.0.0.0","runtime":"15.0","dependencies":[{{{BASE},"version":"{asked}"}},{{{PROD}}}]}}"#
        ),
        &format!(
            "codeunit 50157 \"P Tests\"\n{{\n    Subtype = Test;\n\n{tests}}}\n{TEST_EXTENSION}"
        ),
    );
    t
}

/// The tests `command` picks for a change to `<case>Goal`, and why the selection isn't complete, if it
/// isn't.
fn picked(dir: &Path, command: &str, case: &str) -> BTreeSet<String> {
    // The base's own procedure is asked for in its app; `Own Prod` is a dependency there.
    let (ws, routine, tier) = match case {
        "Base" => (
            "Base",
            "B Pallet::BaseStep".to_string(),
            &["--tier", "dependency"][..],
        ),
        _ => ("Prod", format!("Goals::{case}Goal"), &[][..]),
    };
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg(command)
        .arg(dir.join(ws))
        .arg("--test-app")
        .arg(dir.join("Test"))
        .args(["--routine", &routine, "--format", "json"])
        .args(tier)
        .output()
        .expect("spawn alsem");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{case}: {text}");
    let mut v: Value = serde_json::from_str(&text).expect("JSON");
    if command == "impact" {
        v = v["tests"].take();
    }
    let mut out: BTreeSet<String> = (v["runFirst"].as_array().unwrap().iter())
        .map(|t| t["procedure"].as_str().unwrap().to_string())
        .collect();
    // Complete where every test that may reach the change is in the list.
    for why in v["requiredFallback"].as_array().unwrap() {
        out.insert(why["reason"].as_str().unwrap().to_string());
    }
    out
}

#[test]
fn an_undecided_call_still_leads_to_the_objects_own_procedure() {
    let mut wrong = Vec::new();
    for asked in ["1.0.0.0", "2.0.0.0"] {
        let t = program(asked);
        for (case, _, _) in CASES {
            for command in ["tests", "impact"] {
                // `impact` has no `--tier`.
                if command == "impact" && case == "Base" {
                    continue;
                }
                let got = picked(t.path(), command, case);
                if got != BTreeSet::from([format!("Runs{case}")]) {
                    wrong.push(format!("base {asked}, {command} {case}: {got:?}"));
                }
            }
        }
        // The other own overload only where the call isn't decided. Never one with another number of
        // parameters, a sibling's `local` one, the record's where its implicit `with` is off, nor one
        // of an app that production doesn't see: the engine doesn't know those calls, and says so.
        // A call in a property is no edge, and nothing says who runs it.
        let other: &[_] = if asked == "2.0.0.0" {
            &["RunsTwo"]
        } else {
            &[]
        };
        for (goal, want) in [
            ("Other", other),
            ("No", &["tests-left-out"]),
            ("Property", &["hidden-callers", "root-analysis-incomplete"]),
        ] {
            let got = picked(t.path(), "tests", goal);
            if !got.iter().eq(want) {
                wrong.push(format!("base {asked}, {goal}: {got:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Such a step reads as possible, never as certain. `Record` is the control: its call is decided.
#[test]
fn a_step_over_such_a_call_is_marked_possible() {
    let t = program("1.0.0.0");
    let run = |command: &str, routine: &str, format: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg(command)
            .arg(t.path().join("Prod"))
            .arg("--test-app")
            .arg(t.path().join("Test"))
            .args(["--routine", routine, "--format", format])
            .output()
            .expect("spawn alsem");
        String::from_utf8(out.stdout).unwrap()
    };
    let step = "[possible] Page \"P Gone\"::GoneStep";
    for (case, possible) in [("Gone", true), ("Record", false)] {
        let goal = format!("Goals::{case}Goal");
        for command in ["tests", "impact"] {
            let mut v: Value = serde_json::from_str(&run(command, &goal, "json")).unwrap();
            if command == "impact" {
                v = v["tests"].take();
            }
            let row = &v["runFirst"][0];
            // Test, start, step, goal: only the way into the step is possible.
            let want = if possible {
                serde_json::json!([2])
            } else {
                Value::Null
            };
            assert_eq!(row["pathPossible"], want, "{command} {case}: {row:#}");
        }
        let text = run("tests", &goal, "human");
        assert_eq!(text.contains(step), possible, "{text}");
        assert_eq!(text.contains("[possible]"), possible, "{text}");
    }
    // Asked for the step itself: its caller, and what that reaches, isn't established.
    for (routine, possible) in [("P Gone::GoneStep", true), ("P Ext::RecordStep", false)] {
        let v: Value = serde_json::from_str(&run("impact", routine, "json")).unwrap();
        let up = &v["roots"][0]["up"];
        assert_eq!(up["callers"]["count"], 1, "{up:#}");
        assert_eq!(
            up["callers"]["first"][0]["possible"] == true,
            possible,
            "{up:#}"
        );
        let over = &up["byRelation"]["ancestors"]["candidates"]["overRule"];
        assert_eq!(over != 0, possible, "{up:#}");
        assert_eq!(
            up["nearestAncestors"][0]["possible"] == true,
            possible,
            "{up:#}"
        );
        let text = run("impact", routine, "human");
        assert_eq!(
            text.contains("direct code callers: 1, 1 only possible ([possible] "),
            possible,
            "{text}"
        );
    }
}

/// A count says how many of its tests or callers are only possible, and a way of known calls goes
/// before a possible one, though it is longer.
#[test]
fn a_known_way_goes_before_a_possible_one() {
    let t = program("1.0.0.0");
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg(args[0])
            .arg(t.path().join("Prod"))
            .arg("--test-app")
            .arg(t.path().join("Test"))
            .args(&args[1..])
            .output()
            .expect("spawn alsem");
        String::from_utf8(out.stdout).unwrap()
    };
    let json = |args: &[&str]| -> Value {
        serde_json::from_str(&run(&[args, &["--format", "json"]].concat())).unwrap()
    };

    // One test, both ways: nothing about it is only possible.
    let v = json(&["tests", "--routine", "Goals::BothGoal"]);
    assert_eq!(v["runFirst"][0]["procedure"], "RunsBoth", "{v:#}");
    assert!(!v.to_string().contains("ossible\":"), "{v:#}");

    // A known way over a page, and a way of calls that is only possible: the test counts by its page,
    // whether both lead to one changed routine or to two.
    for goals in [&["ShownGoal"][..], &["FarGoal", "FarPageGoal"]] {
        let goals: Vec<String> = goals.iter().map(|g| format!("Goals::{g}")).collect();
        let asked = goals.iter().flat_map(|g| ["--routine", g.as_str()]);
        let v = json(&["tests"].into_iter().chain(asked).collect::<Vec<_>>());
        let row = &v["runFirst"][0];
        assert_eq!(row["pathPossible"], Value::Null, "{row:#}");
        assert_eq!(row["relation"], "UI navigation", "{row:#}");
        // The goal that the page calls.
        let known = v["changed"].as_array().unwrap().iter();
        let known: Vec<_> = known
            .map(|c| &c["nearest"])
            .filter(|n| n["possible"] != true)
            .map(|n| &n["relation"])
            .collect();
        assert_eq!(known, ["UI navigation"], "{v:#}");
        let by = &v["result"]["selection"]["byRelation"];
        assert_eq!(
            *by,
            serde_json::json!({"code": 0, "UI navigation": 1}),
            "{v:#}"
        );
    }
    // Behind the possible step a page, and a longer way of calls: both ways carry the mark.
    let v = json(&["tests", "--routine", "Goals::LongGoal"]);
    let row = &v["runFirst"][0];
    assert_eq!(row["relation"], "code", "{row:#}");
    assert_eq!(row["pathRelation"], "UI navigation", "{row:#}");
    for k in ["pathPossible", "codePathPossible"] {
        assert_eq!(row[k], serde_json::json!([2]), "{k}: {row:#}");
    }
    // A shorter possible way of calls to the one, a longer known one to the other, which the page
    // calls too: the known one is shown.
    let v = json(&[
        "tests",
        "--routine",
        "Goals::FarGoal",
        "--routine",
        "Goals::FarSureGoal",
    ]);
    let row = &v["runFirst"][0];
    assert_eq!(row["relation"], "code", "{row:#}");
    assert_eq!(row["codePathPossible"], Value::Null, "{row:#}");
    let shown = row["codePath"].as_array().unwrap();
    assert_eq!(shown.len(), 5, "{row:#}");
    assert_eq!(shown[4], "Codeunit Goals::FarSureGoal", "{row:#}");

    // Two tests of one goal, one way each.
    let v = json(&["tests", "--routine", "Goals::MixGoal"]);
    assert_eq!(v["result"]["selection"]["total"], 2, "{v:#}");
    assert_eq!(v["result"]["selection"]["possible"], 1, "{v:#}");
    let nearest = &v["changed"][0]["nearest"];
    assert_eq!(
        nearest["test"], "Codeunit \"P Tests\"::RunsMixSure",
        "{v:#}"
    );
    assert_eq!(nearest["possible"], Value::Null, "{v:#}");
    let text = run(&["tests", "--routine", "Goals::MixGoal"]);
    assert!(
        text.contains("local 2, via-dependency 0, via-hub 0; 1 only possible"),
        "{text}"
    );
    let text = run(&["impact", "--routine", "Goals::MixGoal"]);
    for line in [
        "tests with a modeled path: 2 (2 by a local path, 1 only possible); nearest Codeunit \"P Tests\"::RunsMixSure (",
        "superset of the 2 tests picked on a local path, 1 only possible",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    let text = run(&["impact", "--routine", "Goals::GoneGoal"]);
    let line =
        "(1 by a local path, 1 only possible); nearest [possible] Codeunit \"P Tests\"::RunsGone (";
    assert!(text.contains(line), "{text}");
    // The step's callers: `MixStart` over the undecided call, `MixSureStep` over a known one.
    let v = json(&["impact", "--routine", "P Gone::MixStep"]);
    let up = &v["roots"][0]["up"];
    assert_eq!(up["callers"]["count"], 2, "{up:#}");
    assert_eq!(up["callers"]["possible"], 1, "{up:#}");
    for a in up["nearestAncestors"].as_array().unwrap() {
        let maybe = a["display"].as_str().unwrap().ends_with("::MixStart");
        assert_eq!(a["possible"] == true, maybe, "{up:#}");
    }
    // `BothStart` may call the step itself; its known way there has two steps, and is the one told.
    let v = json(&["impact", "--routine", "P Gone::BothStep"]);
    let up = v["roots"][0]["up"]["nearestAncestors"].as_array().unwrap();
    let up: Vec<_> = (up.iter())
        .map(|a| (a["display"].as_str().unwrap(), &a["hops"], &a["possible"]))
        .collect();
    let (one, two) = (serde_json::json!(1), serde_json::json!(2));
    assert_eq!(
        up[..2],
        [
            ("Codeunit \"P Caller\"::BothSure", &one, &Value::Null),
            ("Page \"P Gone\"::BothStart", &two, &Value::Null)
        ],
        "{v:#}"
    );

    // One test, a change to two routines: known to the one, possible to the other.
    let pair = [
        "tests",
        "--routine",
        "Goals::PairGoal",
        "--routine",
        "Goals::PairFarGoal",
    ];
    let v = json(&pair);
    let far = v["changed"].as_array().unwrap().iter();
    let far = far.filter(|c| c["nearest"]["possible"] == true);
    let far: Vec<_> = far.map(|c| (&c["display"], &c["key"])).collect();
    let [(display, key)] = far[..] else {
        panic!("{v:#}");
    };
    assert_eq!(display, "Codeunit Goals::PairFarGoal");
    let reaches = v["runFirst"][0]["reaches"].as_array().unwrap();
    assert_eq!(reaches.len(), 2, "{v:#}");
    for r in reaches {
        assert_eq!(r["possible"] == true, r["changed"] == *key, "{v:#}");
    }
    // The older schemas have a list of ids, and `impact` holds the oldest: the possible one stands apart.
    let [old, impact] = [
        json(&[&pair[..], &["--schema", "2"]].concat()),
        json(&[&["impact"], &pair[1..]].concat())["tests"].clone(),
    ];
    for v in [old, impact] {
        let row = &v["runFirst"][0];
        assert_eq!(row["reaches"].as_array().unwrap().len(), 2, "{v:#}");
        let changed = v["changed"].as_array().unwrap().iter();
        let far: Vec<_> = changed
            .filter(|c| c["display"] == "Codeunit Goals::PairFarGoal")
            .map(|c| c["stableId"].clone())
            .collect();
        assert_eq!(row["reachesOnlyPossible"], Value::Array(far), "{v:#}");
    }
}

/// `alsem tests --events` has no word for such a call, so it leaves it out: the event stays one that a
/// test reaches over an open call only.
#[test]
fn a_raise_behind_such_a_call_is_not_certain() {
    let t = program("1.0.0.0");
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("tests")
        .arg(t.path().join("Prod"))
        .arg("--test-app")
        .arg(t.path().join("Test"))
        .args(["--events", "--event", "OnGo", "--format", "human"])
        .output()
        .expect("spawn alsem");
    let text = String::from_utf8(out.stdout).unwrap();
    let want = "reached only conditionally (openSite) by 1 test";
    assert!(text.contains(want), "{text}");
}

const PROVE_CODE: &str = r#"
table 50166 "V Table"
{
    fields { field(1; K; Integer) { } }
}
codeunit 50167 "V Install"
{
    Subtype = Install;
    trigger OnInstallAppPerCompany() var R: Record "Gone Table"; begin with R do StartStep(); end;
    local procedure StartStep() begin end;
}
codeunit 50168 "V Calls"
{
    // Nothing commits in `KeepStep` if `Keep` leads there: its write is still open then.
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Keep() begin KeepMiddle(); end;
    local procedure KeepMiddle() var R: Record "Gone Table"; begin with R do KeepStep(); end;
    local procedure KeepStep() var T: Record "V Table"; begin T.Insert(); Commit(); KeepAsked(); end;
    local procedure KeepAsked() begin end;

    // A write, then a call that may commit it, or that does nothing.
    procedure Ends() var R: Record "Gone Table"; T: Record "V Table"; begin T.Insert(); with R do EndsStep(); EndsAsked(); end;
    local procedure EndsStep() begin Commit(); end;
    local procedure EndsAsked() begin end;
    procedure Stays() var R: Record "Gone Table"; T: Record "V Table"; begin T.Insert(); with R do StaysStep(); StaysAsked(); end;
    local procedure StaysStep() begin end;
    local procedure StaysAsked() begin end;

    [ErrorBehavior(ErrorBehavior::Collect)]
    procedure Collect() begin CollectMiddle(); end;
    local procedure CollectMiddle() var R: Record "Gone Table"; begin with R do CollectStep(); end;
    local procedure CollectStep() begin Page.RunModal(Page::"V Page"); end;
}
page 50169 "V Page"
{
    SourceTable = "V Table";
    trigger OnAfterGetRecord() begin PageAsked(); end;
    local procedure PageAsked() var Info: ErrorInfo; begin Info.Collectible := true; Error(Info); end;
}
"#;

/// `prove` takes such a call for one it doesn't know: no `yes` over it, and a `no` only with the
/// assumption that such a call leads nowhere. With the `with` gone the calls are known: the control.
#[test]
fn prove_takes_such_a_call_for_no_known_one() {
    let mut wrong = Vec::new();
    for (known, code) in [
        (false, PROVE_CODE.to_string()),
        (true, PROVE_CODE.replace("with R do ", "")),
    ] {
        let t = tempfile::tempdir().unwrap();
        write(
            &t.path().join("app.json"),
            &format!(r#"{{{PROD},"runtime":"15.0","dependencies":[{{{GONE}}}]}}"#),
        );
        write(&t.path().join("src/A.al"), &code);
        let keep = "no CommitBehavior::Ignore comes through a call whose target is not known";
        let collect = "\"collects-errors-further-up\"";
        // The answer over the known call, over the undecided one, and what that one assumes.
        for (routine, question, yes, open, assumed) in [
            (
                "V Install::StartStep",
                "callers-may-run-noninteractive",
                "yes",
                "unknown",
                "\"only-open\"",
            ),
            (
                "V Calls::KeepAsked",
                "callers-have-pending-writes",
                "unknown",
                "no",
                keep,
            ),
            (
                "V Page::PageAsked",
                "callers-intercept-errors",
                "unknown",
                "no",
                collect,
            ),
            // The caller's own write is no firm witness: the call after it may commit.
            (
                "V Calls::EndsAsked",
                "callers-have-pending-writes",
                "unknown",
                "unknown",
                "a call before the site is not resolved",
            ),
            (
                "V Calls::StaysAsked",
                "callers-have-pending-writes",
                "yes",
                "unknown",
                "a call before the site is not resolved",
            ),
            // Downwards: the call is the only way to the `Commit` and the write.
            ("V Calls::KeepMiddle", "may-commit", "yes", "unknown", ""),
            (
                "V Calls::KeepMiddle",
                "writes-table:V Table",
                "yes",
                "unknown",
                "",
            ),
        ] {
            let alone = ["--no-dependents".to_string()];
            let extra = &alone[..usize::from(question.starts_with("callers-"))];
            let got = prove(t.path(), routine, question, extra);
            let right = if known {
                got.answer() == yes
            } else {
                got.answer() == open && got.raw.contains(assumed)
            };
            if !right {
                wrong.push(format!("known {known}, {routine} {question}: {}", &got.raw));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The editor's reference count and "unused" hint take such a call as a possible one. `GoneStart` is
/// the control: nothing in its app calls it.
#[test]
fn the_editor_does_not_call_such_a_procedure_unused() {
    use al_sem::lsp::{encoding::PositionEncoding, lens::code_lenses, snapshot::LspSnapshot};
    let t = program("1.0.0.0");
    let ws = t.path().join("Prod");
    let file = ws.join("src/A.al");
    let snap =
        LspSnapshot::build_full(&ws, al_sem::program::resolve::full::OnDuplicate::Label).unwrap();
    let uri = al_sem::protocol::path_to_uri(&file);
    let lenses = code_lenses(
        &snap,
        PositionEncoding::Utf16,
        uri.as_str(),
        &Default::default(),
    );
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_al-call-hierarchy"))
        .arg("--project")
        .arg(&ws)
        .args(["--analyze", "--format", "json", "--no-telemetry"])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let analysis: Value = serde_json::from_slice(&out.stdout).expect("the analysis JSON");
    let unused = |name: &str| {
        (analysis["findings"].as_array().unwrap().iter()).any(|f| {
            f["category"] == "unused_procedure"
                && f["procedure"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!(".{name}"))
        })
    };
    for (name, references, is_unused) in [
        ("GoneStart", "0 references", true),
        ("GoneStep", "references not known", false),
        ("Rename", "references not known", false),
        ("Update", "references not known", false),
        ("UseRequestPage", "references not known", false),
    ] {
        let title = lenses
            .iter()
            .filter_map(|l| l.command.as_ref())
            .find(|c| c.arguments.as_ref().unwrap()[0]["procedure"] == name)
            .map(|c| c.title.split(" |").next().unwrap().to_string());
        assert_eq!(title.as_deref(), Some(references), "{name}");
        assert_eq!(unused(name), is_unused, "{name}");
    }
    let start = (analysis["metrics"].as_array().unwrap().iter())
        .find(|m| m["procedure_name"] == "GoneStart")
        .unwrap();
    assert_eq!(start["fan_out"], 0, "a possible target is no callee");
}

/// The analyzer's dead routines have their own rule for such a call. With the base too old, the one
/// overload of `TwoStep` and the own `BaseStep` are dead no more; what no call fits still is.
#[test]
fn such_a_procedure_is_no_dead_routine() {
    let t = program("1.0.0.0");
    let ws = t.path().join("Prod");
    let manifest = std::fs::read_to_string(ws.join("app.json")).unwrap();
    for (asked, want) in [
        (
            "1.0.0.0",
            &["ArityStep", "BareStep", "BaseStep", "TwoStep"][..],
        ),
        ("2.0.0.0", &["ArityStep", "BareStep"]),
    ] {
        let base = |v: &str| format!(r#"{{{BASE},"version":"{v}"}}"#);
        write(
            &ws.join("app.json"),
            &manifest.replace(&base("1.0.0.0"), &base(asked)),
        );
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .arg("analyze")
            .arg(&ws)
            .args(["--detector", "d14-dead-routine", "--format", "json"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut dead: Vec<&str> = (v["payload"]["findings"].as_array().unwrap().iter())
            .filter_map(|f| f["rootCause"].as_str()?.split(' ').next())
            .collect();
        dead.sort_unstable();
        assert_eq!(dead, want, "base {asked}");
    }
}
