//! ENG-1259: `policy check` where every known caller applies a pinned rule and one that alsem doesn't see
//! may not. The writer is no violation then, nor does it pass: each output names the rule, the routine
//! and the reason, and the text gives no all-clear.
//!
//! DISCRIMINATION (2026-12-28), each alone: without the `Dependency` or the `Unread` arm of
//! `CrossRules::unseen_caller` its rows pass or are violated; in `rules_index`, without
//! `known_caller_rules` every checked writer is violated, without `own_way_in` `open` is not judged,
//! without `platform_runs` `pressed` and `installed` aren't beside lost code, with procedures alone `heard`
//! isn't; without `internal` there `inner` is violated, and with `Dependency` counted for a writer that has no
//! known caller `lone` is not judged; with `surely_without` true for such a writer `inner` is violated,
//! and without `surely_shown` `shown` and `hidden` are not judged.

use std::path::Path;

use serde_json::Value;

/// `NAME` stands for the case. Its trigger writes `Fill`; the pin asks for the check on `Seal`.
const CASK: &str = r#"table NUM "NAME"
{
    fields
    {
        field(1; Mark; Integer) { }
        field(2; Seal; Option) { OptionMembers = Whole,Broken; }
        field(3; Fill; Decimal) { }
        field(4; Hoops; Integer) { trigger OnValidate() begin Rec.Fill := 1; end; }
    }
    keys { key(PK; Mark) { } }
    trigger OnModify() begin Rec.Fill := 1; end;
}
"#;

/// Both callers check, `Loose` has one more that doesn't, and `Lone` none at all.
const CODE: &str = r#"codeunit 53650 "Cask Hand"
{
    procedure Plain(var C: Record "Plain") begin C.TestField(Seal, C.Seal::Whole); C.Modify(true); end;
    procedure PlainHoops(var C: Record "Plain") begin C.TestField(Seal, C.Seal::Whole); C.Validate(Hoops, 1); end;
    procedure Carded(var C: Record "Carded") begin C.TestField(Seal, C.Seal::Whole); C.Modify(true); end;
    procedure CardedHoops(var C: Record "Carded") begin C.TestField(Seal, C.Seal::Whole); C.Validate(Hoops, 1); end;
    procedure Listed(var C: Record "Listed") begin C.TestField(Seal, C.Seal::Whole); C.Modify(true); end;
    procedure ListedHoops(var C: Record "Listed") begin C.TestField(Seal, C.Seal::Whole); C.Validate(Hoops, 1); end;
    procedure Loose(var C: Record "Loose") begin C.TestField(Seal, C.Seal::Whole); C.Modify(true); end;
    procedure LooseToo(var C: Record "Loose") begin C.Modify(true); end;
    procedure LooseHoops(var C: Record "Loose") begin C.TestField(Seal, C.Seal::Whole); C.Validate(Hoops, 1); end;
    procedure LooseHoopsToo(var C: Record "Loose") begin C.Validate(Hoops, 1); end;
    procedure Runs(var C: Record "Run") var Filler: Codeunit "Filler"; begin C.TestField(Seal, C.Seal::Whole); Filler.Run(C); end;
    procedure Far(var F: Record "Far Cask") begin F.TestField(Seal, F.Seal::Whole); F.Modify(true); end;
}
codeunit 53651 "Filler"
{
    TableNo = "Run";
    trigger OnRun() begin Rec.Fill := 1; end;
}
page 53652 "Carded Card"
{
    PageType = Card;
    SourceTable = "Carded";
    layout { area(Content) { field(Mark; Rec.Mark) { } field(Hoops; Rec.Hoops) { } } }
}
page 53653 "Listed List"
{
    PageType = List;
    SourceTable = "Listed";
    Editable = false;
    layout { area(Content) { repeater(R) { field(Mark; Rec.Mark) { } field(Hoops; Rec.Hoops) { } } } }
}
page 53654 "Shown Card"
{
    PageType = Card;
    SourceTable = "Shown";
    layout { area(Content) { field(Sum; Total(Rec)) { } } }
    procedure Again(var C: Record "Shown") begin C.TestField(Seal, C.Seal::Whole); Total(C); end;
    local procedure Total(var C: Record "Shown"): Decimal begin C.Fill := 1; exit(C.Fill); end;
}
page 53658 "Acted Card"
{
    PageType = Card;
    SourceTable = "Acted";
    actions { area(Processing) { action(Again) { trigger OnAction() var C: Record "Acted"; begin C.TestField(Seal, C.Seal::Whole); Topped(C); end; } action(Press) { trigger OnAction() var C: Record "Acted"; begin C.Fill := 1; end; } } }
    local procedure Topped(var C: Record "Acted") begin C.Fill := 1; end;
}
page 53659 "Kept Card"
{
    PageType = Card;
    SourceTable = "Kept";
    layout { area(Content) { field(Sum; Hidden(Rec)) { } field(Rest; Open(Rec)) { } field(Inner; Hand.Inner(Rec)) { } field(Lid; Hand.Lid(Rec)) { } } }
    var Hand: Codeunit "Kept Hand";
    local procedure Hidden(var C: Record "Kept"): Decimal begin C.Fill := 1; exit(C.Fill); end;
    procedure Open(var C: Record "Kept"): Decimal begin C.Fill := 1; exit(C.Fill); end;
}
page 53660 "Kept After"
{
    PageType = Card;
    SourceTable = "Kept";
    layout { area(Content) { field(After; Checked(Rec) + After(Rec)) { } } }
    local procedure Checked(var C: Record "Kept"): Decimal begin C.TestField(Seal, C.Seal::Whole); end;
    local procedure After(var C: Record "Kept"): Decimal begin C.Fill := 1; exit(C.Fill); end;
}
codeunit 53670 "Kept Hand"
{
    internal procedure Inner(var C: Record "Kept"): Decimal begin C.Fill := 1; exit(C.Fill); end;
    internal procedure Lid(var C: Record "Kept"): Decimal begin C.Fill := 1; exit(C.Fill); end;
    procedure Lids(var C: Record "Kept") begin C.TestField(Seal, C.Seal::Whole); Lid(C); end;
}
page 53672 "Far Card"
{
    PageType = Card;
    SourceTable = "Far Cask";
    layout { area(Content) { field(Sum; Farther(Rec)) { } } }
    local procedure Farther(var F: Record "Far Cask"): Decimal begin F.Fill := 1; exit(F.Fill); end;
}
codeunit 53675 "Setter"
{
    Subtype = Install;
    trigger OnInstallAppPerCompany() var C: Record "Set"; begin C.Fill := 1; end;
}
codeunit 53676 "Listener"
{
    [EventSubscriber(ObjectType::Table, Database::"Heard", OnAfterInsertEvent, '', false, false)]
    procedure Hears(var Rec: Record "Heard") begin Rec.Fill := 1; end;
}
tableextension 53655 "Far Cask Lid" extends "Far Cask"
{
    trigger OnBeforeModify() begin Rec.Fill := 1; end;
}
"#;

/// The dependency, with source: it saves its table without a check, which runs our trigger.
const FAR: &str = r#"codeunit 53656 "Far Hand"
{
    procedure Save(var F: Record "Far Cask") begin F.Modify(true); end;
}
"#;

const DEPENDENCY: &str =
    "alsem can't show that a user, or code in a dependency, gets here without the check";
const UNREAD: &str =
    "alsem can't show that a user, or code that it can't follow, gets here without the check";
const ONLY_UNREAD: &str =
    "alsem follows no call to it, and code that it can't follow may make the check";

/// Rule, routine, answer. `Carded`: its page lets a user enter `Hoops` and save, and nothing checks there, so
/// "violated" would be right for both of its rows; alsem doesn't say it yet (ENG-1264). `Press` is an action
/// that writes itself. `Total` and `Hidden` are what a field of their own page shows, without a check;
/// `Farther` too, but an app that isn't loaded here (the Base Application) may give another app's table a
/// procedure of that name. `After` is called behind `Checked`, `Inner` and `Lid` on another object: such calls
/// are not followed. `Open` and the subscriber `Hears` anyone may call, and then nothing checks; the platform
/// runs the install trigger with no code before it.
const ROWS: [(&str, &str, &str, &str); 23] = [
    ("plain-save", "Plain", "OnModify", DEPENDENCY),
    ("plain-hoops", "Plain", "OnValidate", DEPENDENCY),
    ("carded-save", "Carded", "OnModify", DEPENDENCY),
    ("carded-hoops", "Carded", "OnValidate", DEPENDENCY),
    ("listed-save", "Listed", "OnModify", DEPENDENCY),
    ("listed-hoops", "Listed", "OnValidate", DEPENDENCY),
    ("run", "Run", "OnRun", DEPENDENCY),
    ("far", "Far Cask", "OnBeforeModify", DEPENDENCY),
    ("far-sum", "Far Cask", "Farther", ONLY_UNREAD),
    ("shown", "Shown", "Total", "violated"),
    ("acted", "Acted", "Topped", "passed"),
    ("pressed", "Acted", "OnAction", "violated"),
    ("hidden", "Kept", "Hidden", "violated"),
    ("after", "Kept", "After", ONLY_UNREAD),
    ("inner", "Kept", "Inner", ONLY_UNREAD),
    ("lid", "Kept", "Lid", UNREAD),
    ("open", "Kept", "Open", "violated"),
    ("loose-save", "Loose", "OnModify", "violated"),
    ("loose-hoops", "Loose", "OnValidate", "violated"),
    ("lone-save", "Lone", "OnModify", "violated"),
    ("lone-hoops", "Lone", "OnValidate", "violated"),
    ("installed", "Set", "OnInstallAppPerCompany", "violated"),
    ("heard", "Heard", "Hears", "violated"),
];

/// How many of [`ROWS`] are violated, and how many are not judged.
fn violated_and_open() -> (usize, usize) {
    let of = |answer: &str| ROWS.iter().filter(|r| r.3 == answer).count();
    let violated = of("violated");
    (violated, ROWS.len() - violated - of("passed"))
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn app_json(id: char, name: &str, deps: &str) -> String {
    format!(
        r#"{{"id":"12590000-0000-4000-8000-00000000000{id}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","platform":"27.0.0.0","application":"27.0.0.0","dependencies":[{deps}]}}"#
    )
}

/// The policy of `rows`, each `(id, table, routine)`, with `on_unknown`.
fn policy(on_unknown: &str) -> String {
    let rule = |(id, table, routine, _): &(&str, &str, &str, &str)| {
        format!(
            "  - id: {id}\n    severity: medium\n    onUnknown: {on_unknown}\n    when:\n      routine.name: {routine}\n      write.table: \"{table}\"\n      write.field: Fill\n    requires:\n      rule.kind: TestField\n      rule.atoms: \"seal <> ::whole\"\n"
        )
    };
    let rules: String = ROWS.iter().map(rule).collect();
    format!("version: 2\nrules:\n{rules}")
}

/// A file that lost code, which may be a caller of anything but another object's `local` procedures.
const SPILLED: &str =
    "codeunit 53671 \"Spilled Hand\"\n{\n    procedure Spill() begin end;\n}\n@@@ { (\n";

/// The same by a header that `#if` cuts in two: the object isn't read.
const CUT: &str = "codeunit 53671\n#if OLD\n\"Old Hand\"\n#else\n\"Cut Hand\"\n#endif\n{\n    procedure Calm() begin end;\n}\n";

/// `alsem policy check` of the program above; exit 0 in every case.
fn check(on_unknown: &str, args: &[&str]) -> String {
    check_beside("", on_unknown, args)
}

/// [`check`] with one more file in the workspace.
fn check_beside(extra: &str, on_unknown: &str, args: &[&str]) -> String {
    check_policy(extra, &policy(on_unknown), args)
}

/// [`check_beside`] with another policy.
fn check_policy(extra: &str, policy: &str, args: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    let cask = |num: usize, name: &str| CASK.replace("NUM", &num.to_string()).replace("NAME", name);
    let names = [
        "Plain", "Carded", "Listed", "Loose", "Lone", "Run", "Shown", "Acted", "Kept", "Set",
        "Heard",
    ];
    let tables: String = (names.iter().enumerate())
        .map(|(i, n)| cask(53660 + i, n))
        .collect();
    let far = r#"{"id":"12590000-0000-4000-8000-00000000000f","name":"Far","publisher":"t","version":"1.0.0.0"}"#;
    write(&ws.join("app.json"), &app_json('a', "Casks", far));
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../far"]}"#,
    );
    write(&ws.join("src/Casks.al"), &format!("{tables}{CODE}"));
    write(&ws.join("src/Extra.al"), extra);
    write(&ws.join("own.yaml"), policy);
    let far = dir.path().join("far");
    write(&far.join("app.json"), &app_json('f', "Far", ""));
    write(
        &far.join("src/Far.al"),
        &format!("{}{FAR}", cask(53657, "Far Cask")),
    );
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check", ws.to_str().unwrap(), "--policy"])
        .arg(ws.join("own.yaml"))
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    String::from_utf8(out.stdout).unwrap()
}

/// Per rule of [`ROWS`]: the reason it is not judged, `violated`, or `passed`.
fn answers(v: &Value) -> Vec<String> {
    let of = |id: &str| {
        let s = (v["ruleSummaries"].as_array().unwrap().iter())
            .find(|s| s["ruleId"] == id)
            .unwrap();
        // ENG-1237: beside an object that is not read, each rule has a note without a routine too. It
        // leaves a violation one; it is why a rule that would pass is not judged.
        let notes = || {
            (v["notJudged"]["first"].as_array().into_iter().flatten()).filter(|n| n["ruleId"] == id)
        };
        let of_the_rule = notes().find(|n| n["routine"].is_null() && s["findingsEmitted"] == 0);
        let open = (notes().find(|n| !n["routine"].is_null()).or(of_the_rule))
            .map(|n| n["reason"].as_str().unwrap());
        match (&s["findingsEmitted"], open) {
            (n, None) if *n == 1 => "violated".to_string(),
            (n, Some(why)) if *n == 0 && s["routinesSkippedUnknown"] != 0 => why.to_string(),
            (n, None) if *n == 0 && s["routinesSkippedUnknown"] == 0 => "passed".to_string(),
            _ => format!("{s} {open:?}"),
        }
    };
    ROWS.iter()
        .map(|(id, ..)| format!("{id}: {}", of(id)))
        .collect()
}

#[test]
fn a_writer_whose_callers_may_not_all_be_known_is_neither_broken_nor_passed() {
    let v: Value = serde_json::from_str(&check("fail-open", &["--format", "json"])).unwrap();
    let want: Vec<String> = (ROWS.iter())
        .map(|(id, .., want)| format!("{id}: {want}"))
        .collect();
    assert_eq!(answers(&v), want, "{v:#}");
    assert_eq!(v["notJudged"]["total"], violated_and_open().1, "{v:#}");
    let first = &v["notJudged"]["first"][0];
    assert_eq!(first["routine"], "Page \"Kept After\"::After", "{first:#}");
    assert_eq!(first["primaryLocation"]["sourceUnitId"], "ws:src/Casks.al");

    // The workspace alone: no dependency code counts, so only the calls no routine makes stay open.
    let v = check("fail-open", &["--single-app", "--format", "json"]);
    let v: Value = serde_json::from_str(&v).unwrap();
    let want: Vec<String> = (ROWS.iter())
        .filter(|r| !r.0.starts_with("far"))
        .map(|(id, .., want)| {
            let alone = if *want == DEPENDENCY { "passed" } else { want };
            format!("{id}: {alone}")
        })
        .collect();
    let mut got = answers(&v);
    got.retain(|a| !a.starts_with("far"));
    assert_eq!(got, want, "{v:#}");
}

/// Beside a file that lost code, a writer whose known callers all check may have a caller there that
/// doesn't; a trigger without a known caller may have its only caller there, and that one may check.
#[test]
fn lost_code_may_be_a_caller_too() {
    let want: Vec<String> = (ROWS.iter())
        .map(|(id, .., want)| {
            let want = match *want {
                DEPENDENCY => UNREAD,
                _ if id.starts_with("lone-") => ONLY_UNREAD,
                want => want,
            };
            format!("{id}: {want}")
        })
        .collect();
    // An error in the header alone.
    let junk = (SPILLED.replace("@@@ { (\n", "")).replace("Hand\"\n", "Hand\" ) = (\n");
    for extra in [SPILLED, &junk, CUT] {
        let v = check_beside(extra, "fail-open", &["--format", "json"]);
        let v: Value = serde_json::from_str(&v).unwrap();
        let mut want = want.clone();
        if extra == CUT {
            let acted = want.iter_mut().find(|w| **w == "acted: passed").unwrap();
            *acted = "acted: object header cut by `#if` in Casks::src/Extra.al:1, not read".into();
        }
        assert_eq!(answers(&v), want, "{extra}\n{v:#}");
    }
}

/// `OnModify` writes two tables. Its caller checks only the first, so the second write breaks the rule and
/// the first is not known. The finding lists the one, "Not judged" names the other, whatever `onUnknown` says.
///
/// DISCRIMINATION: without the entry in `run_pin` for a routine that is violated too, `notJudged` is missing.
#[test]
fn an_open_write_beside_a_violation_is_named() {
    const MIXED: &str = r#"table 53673 "Mixture"
{
    fields { field(1; Mark; Integer) { } field(2; Seal; Option) { OptionMembers = Whole,Broken; } field(3; Fill; Decimal) { } }
    keys { key(PK; Mark) { } }
    trigger OnModify() var Lid: Record "Mixture Lid"; begin Rec.Fill := 1; Lid.Fill := 1; end;
}
table 53674 "Mixture Lid"
{
    fields { field(1; Mark; Integer) { } field(2; Seal; Option) { OptionMembers = Whole,Broken; } field(3; Fill; Decimal) { } }
    keys { key(PK; Mark) { } }
}
codeunit 53673 "Mixer"
{
    procedure Mix(var M: Record "Mixture") begin M.TestField(Seal, M.Seal::Whole); M.Modify(true); end;
}
"#;
    for on_unknown in ["fail-open", "fail-closed"] {
        let policy = format!(
            "version: 2\nrules:\n  - id: mixed\n    severity: medium\n    onUnknown: {on_unknown}\n    when:\n      write.table: \"Mixture*\"\n      write.field: Fill\n    requires:\n      rule.kind: TestField\n"
        );
        let v = check_policy(MIXED, &policy, &["--format", "json"]);
        let v: Value = serde_json::from_str(&v).unwrap();
        let s = &v["ruleSummaries"][0];
        assert_eq!(s["routinesMatched"], 1, "{v:#}");
        assert_eq!(s["routinesSkippedUnknown"], 0, "{v:#}");
        let findings = v["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{v:#}");
        let writes = findings[0]["evidencePath"].as_array().unwrap();
        assert_eq!(writes.len(), 1, "{v:#}");
        assert!(
            writes[0]["note"]
                .as_str()
                .unwrap()
                .contains("Mixture Lid.Fill")
        );
        assert_eq!(v["notJudged"]["total"], 1, "{v:#}");
        let open = &v["notJudged"]["first"][0];
        assert_eq!(open["routine"], "Table Mixture::OnModify", "{v:#}");
        assert_eq!(open["alsoViolated"], true, "{v:#}");
        let reason = format!("for 1 of its writes (another one breaks the rule): {DEPENDENCY}");
        assert_eq!(open["reason"], reason, "{v:#}");
        let text = check_policy(MIXED, &policy, &[]);
        assert!(text.contains(&reason), "{text}");
    }
}

#[test]
fn the_text_and_sarif_name_what_could_not_be_judged() {
    let (violated, not_judged) = violated_and_open();
    let text = check("fail-open", &[]);
    let open = format!("Table Plain::OnModify (ws:src/Casks.al:11): {DEPENDENCY}\n");
    for title in [
        format!("\nFindings ({violated}):\n"),
        format!("\nNot judged ({not_judged}):\n"),
    ] {
        assert!(text.contains(&title), "{title}{text}");
    }
    assert!(
        text.contains(&format!("\tpolicy-plain-save — {open}")),
        "{text}"
    );

    let v: Value = serde_json::from_str(&check("fail-open", &["--format", "sarif"])).unwrap();
    let run = &v["runs"][0];
    assert_eq!(
        run["results"].as_array().unwrap().len(),
        violated,
        "{run:#}"
    );
    let notes = &run["invocations"][0]["toolExecutionNotifications"];
    assert_eq!(notes.as_array().unwrap().len(), not_judged, "{run:#}");
    // Each names a rule of the run's own list, though that rule has no finding.
    let rules = run["tool"]["driver"]["rules"].as_array().unwrap();
    for n in notes.as_array().unwrap() {
        let id = &n["associatedRule"]["id"];
        assert!(rules.iter().any(|r| r["id"] == *id), "{id} in {rules:?}");
    }
    assert_eq!(notes[0]["associatedRule"]["id"], "policy-after");

    // With `fail-closed` each is a finding that gives the reason, and nothing is listed twice: the
    // summaries still count each as unknown.
    let v: Value = serde_json::from_str(&check("fail-closed", &["--format", "json"])).unwrap();
    let unknown = (v["ruleSummaries"].as_array().unwrap().iter())
        .map(|s| s["routinesSkippedUnknown"].as_u64().unwrap());
    assert_eq!(unknown.sum::<u64>(), not_judged as u64, "{v:#}");
    let findings = v["findings"].as_array().unwrap();
    assert_eq!(findings.len(), violated + not_judged, "{v:#}");
    assert_eq!(v.get("notJudged"), None);
    // Each row, in the JSON and in the text: with its reason and its place.
    let text = check("fail-closed", &[]);
    for (id, .., want) in ROWS {
        let of_the_rule = |f: &&Value| f["detector"] == format!("policy-{id}");
        let got: Vec<&Value> = findings.iter().filter(of_the_rule).collect();
        if want == "passed" {
            assert!(got.is_empty(), "{id}: {got:#?}");
            continue;
        }
        assert_eq!(got.len(), 1, "{id}: {got:#?}");
        let why = format!("The rule could not be judged here: {want} (onUnknown=fail-closed).");
        let cause = got[0]["rootCause"].as_str().unwrap();
        assert_eq!(cause == why, want != "violated", "{id}: {cause}");
        let line = (text.lines())
            .find(|l| l.contains(&format!("] policy-{id} — ")))
            .unwrap();
        assert_eq!(line.ends_with(&why), want != "violated", "{line}");
    }
    let place = "policy-plain-save — plain-save (ws:src/Casks.al:11): The rule could";
    assert!(text.contains(place), "{text}");
}
