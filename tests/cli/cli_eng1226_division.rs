//! ENG-1226: a division raises an error when its divisor is 0, and `prove … throws-error` said a firm
//! `no` past one. Only a number written in the code is known not to be 0, so any other divisor gives
//! `unknown` and names the division.
//!
//! Measured on BC 28.4 (Linux) with a divisor of 0: a division in the argument of a try function's
//! call stands in the caller, and the try function doesn't catch it; one in its own body it does.

use std::path::Path;

use serde_json::Value;

use crate::clean_env::command;

const SHARES: &str = r#"codeunit 50100 "Shares"
{
    var
        Calc: Codeunit "Rate Source";
        Crates: array[7] of Record "Crate";
        Lists: array[7] of List of [Integer];

    procedure Slash(N: Integer): Decimal begin exit(7 / N); end;
    procedure WholeParts(N: Integer): Integer begin exit(7 div N); end;
    procedure Rest(N: Integer): Integer begin exit(7 mod N); end;
    procedure ByDecimal(Weight: Decimal): Decimal begin exit(7 / Weight); end;
    procedure ByCall(): Decimal begin exit(7 / Weigh()); end;
    procedure ByMinus(N: Integer): Decimal begin exit(7 / (-N)); end;
    procedure ByZero(): Decimal begin exit(7 / (0)); end;
    procedure InPlace(N: Integer) var Part: Decimal; begin Part := 7; Part /= N; end;
    procedure InCondition(N: Integer) begin if 7 / N > 2 then; end;
    procedure InArgument(N: Integer) begin Take(7 / N); end;
    procedure InSum(N: Integer): Decimal begin exit(1 + 2 * (7 / N)); end;
    procedure Expected(N: Integer) var Part: Decimal; begin asserterror Part := 7 / N; end;
    procedure OneBuild(N: Integer)
    var
        Part: Decimal;
    begin
#if ROUNDED
        Part := 7 / N;
#endif
    end;
    procedure Reached(N: Integer) begin Branch(true, N); end;
    procedure NotReached(N: Integer) begin Skip(false, N); end;
    procedure NotReachedInPlace(N: Integer) begin SkipInPlace(false, N); end;

    procedure ByNumber(N: Integer): Decimal begin exit(N / 100); end;
    procedure ByFraction(N: Integer): Decimal begin exit(N / 0.05); end;
    procedure ByNegative(N: Integer): Integer begin exit(N div -3); end;
    procedure IsOdd(N: Integer): Boolean begin exit(N mod 2 = 1); end;
    procedure Halve(N: Decimal) begin N /= 2; end;
    procedure OtherCompound(N: Decimal) begin N += N; N -= N; N *= N; end;

    procedure ArgumentOfTryExit(N: Integer): Boolean begin exit(TryTake(7 / N)); end;
    procedure ArgumentOfTryKept(N: Integer) var Ok: Boolean; begin Ok := TryTake(7 / N); end;
    procedure ArgumentOfTryIf(N: Integer) begin if TryTake(7 / N) then; end;
    procedure InsideTry(N: Integer) begin if TryShare(N) then; end;

    procedure InDependency(N: Integer): Decimal begin exit(Calc.Share(N)); end;
    procedure InDependencyByNumber(N: Integer): Decimal begin exit(Calc.Half(N)); end;
    procedure ShowInDependency() begin Calc.Show(); end;
    procedure BehindEvent() begin OnPacked(); end;
    procedure BehindOtherEvent() begin OnWeighed(); end;

    procedure AndAnError(N: Integer) var Part: Decimal; begin Part := 7 / N; Error('x'); end;
    procedure Around(N: Integer)
    begin
        Take(7 / N); // first
        Commit();
        Take(8 / N); // last
    end;
    procedure PastDivisions(N: Integer)
    begin
        Take(11); // from
        Take(7 / N);
        Commit();
        Take(9 / N);
        Take(12); // to
    end;
    procedure PastATry(N: Integer)
    begin
        Take(13); // outer
        if TryShareAndCommit(N) then;
        Take(14); // inner
    end;
    [TryFunction]
    local procedure TryShareAndCommit(N: Integer) begin Take(7 / N); Commit(); end;
    procedure InBound(N: Integer) var I: Integer; begin for I := 1 to 7 div N do; end;
    procedure InUntil(N: Integer) begin repeat until 7 / N > 1; end;
    procedure InSelector(N: Integer) begin case 7 div N of 1: exit; end; end;
    procedure InIndex(N: Integer): Integer var Parts: array[7] of Integer; begin exit(Parts[7 div N]); end;
    procedure InWhile(N: Integer) begin while 7 / N > 9 do; end;
    procedure InRangeLabel(N: Integer) begin case 1 of 3 .. 7 div N: exit; end; end;
    procedure InList(N: Integer): Boolean begin exit(1 in [2, 7 div N]); end;
    procedure InTernary(N: Integer): Integer begin exit(N > 1 ? 7 div N : 2); end;
    procedure InWith(N: Integer) begin with Crates[7 div N] do No := 1; end;
    procedure InForEach(N: Integer) var I: Integer; begin foreach I in Lists[7 div N] do; end;
    procedure InReceiver(N: Integer) begin Crates[7 div N].Reset(); end;
    procedure InBareReceiver(N: Integer) begin Crates[7 div N].Reset; end;
    procedure InBareValue(N: Integer): Integer begin exit(Crates[7 div N].Count); end;
    procedure BehindMember(N: Integer): Boolean begin exit(Crates[7 div N].Photo.HasValue); end;
    procedure ByLong(N: BigInteger): Decimal begin exit(N / 100L); end;
    procedure ByLongZero(N: BigInteger): Decimal begin exit(N / 0L); end;
    procedure PlainReceiver() begin Crates[7].Reset; end;
    procedure CallInReceiver() begin Crates[Fails()].Reset(); end;
    procedure CallInBareReceiver() begin Crates[Fails()].Reset; end;
    procedure CallBehindMember() var Tokens: array[7] of JsonToken; begin Tokens[Fails()].AsValue.AsText; end;
    procedure CallInBareValue(): Integer begin exit(Crates[Fails()].Count); end;

    procedure KnownPast(var Late: Boolean; N: Integer)
    begin
        Late := false;
        if 7 / N > 1 then;
        if Late then Error('x');
    end;
    procedure KnownBeside(var Mode: Integer; N: Integer)
    begin
        Mode := 1;
        if (7 / N > 1) and (Mode = 2) then Error('x');
    end;
    procedure KnownInLoop(var Late: Boolean; N: Integer)
    var
        I: Integer;
    begin
        Late := false;
        for I := 1 to 3 do
            if 7 / N > 1 then;
        if Late then Error('x');
    end;
    procedure CallForgets(var Late: Boolean)
    begin
        Late := false;
        if 7 / Weigh() > 1 then;
        if Late then Error('x');
    end;
    procedure WritesPast(var Late: Boolean; N: Integer)
    var
        Crate: Record "Crate";
    begin
        Late := false;
        if 7 / N > 1 then;
        if Late then Crate.Insert();
    end;

    procedure AroundNothing(N: Integer)
    begin
        Take(7 / N); // start
        Take(9 / N);
        Take(8 / N); // end
        Commit();
    end;
    procedure AroundLabel(N: Integer)
    begin
        Take(1); // over
        case true of
            7 / N > 2:
                Take(2);
        end;
        Take(3); // under
        Commit();
    end;
    procedure AroundPlainLabel(N: Integer)
    begin
        Take(4); // above
        case true of
            7 / 3 > N:
                Take(5);
        end;
        Take(6); // below
        Commit();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnPacked() begin end;
    [IntegrationEvent(false, false)]
    local procedure OnWeighed() begin end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Shares", 'OnPacked', '', false, false)]
    local procedure WhenPacked() var Crate: Record "Crate"; begin if Crate.Insert(true) then; end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Shares", 'OnWeighed', '', false, false)]
    local procedure WhenWeighed() var Crate: Record "Crate"; begin if Crate.Delete(true) then; end;

    local procedure Weigh(): Decimal begin exit(3); end;
    local procedure Fails(): Integer begin Error('x'); end;
    local procedure Take(Part: Decimal) begin end;
    local procedure Branch(Go: Boolean; N: Integer) var Part: Decimal; begin if Go then Part := 7 / N; end;
    local procedure Skip(Go: Boolean; N: Integer) var Part: Decimal; begin if Go then Part := 7 / N; end;
    local procedure SkipInPlace(Go: Boolean; N: Integer) var Part: Decimal; begin if Go then Part /= N; end;
    [TryFunction]
    local procedure TryTake(Part: Decimal) begin end;
    [TryFunction]
    local procedure TryShare(N: Integer) var Part: Decimal; begin Part := 7 / N; end;
}

table 50101 "Crate"
{
    fields { field(1; No; Integer) { } field(2; Pieces; Integer) { } field(3; Each; Decimal) { } field(4; Photo; Blob) { } }
    keys { key(PK; No) { } }
    trigger OnInsert() begin Each := 7 / Pieces; end;
    trigger OnDelete() begin Each := 7 / 2; end;
}
"#;

const RATES: &str = r#"codeunit 50200 "Rate Source"
{
    procedure Share(N: Integer): Decimal begin exit(7 / N); end;
    procedure Half(N: Integer): Decimal begin exit(N / 2); end;
    procedure Show() begin Page.Run(Page::"Rate Card"); end;
}
page 50201 "Rate Card" { layout { area(Content) { field(Share; 7 / Count) { } } } var Count: Integer; }
"#;

/// Every way to run an object that divides outside its routines: `@` stands for the divisor.
const RUNS: &str = r#"codeunit 50110 "Runs"
{
    var
        Calc: Codeunit "Rate Source";

    procedure ReportRun() begin Report.Run(Report::"Share Column"); end;
    procedure ReportRunModal() begin Report.RunModal(Report::"Share Column"); end;
    procedure ReportVariable() var R: Report "Share Column"; begin R.Run(); end;
    procedure RequestPage() begin Report.Run(Report::"Share Request"); end;
    procedure PageRun() begin Page.Run(Page::"Share Field"); end;
    procedure PageRunModal() begin Page.RunModal(Page::"Share Field"); end;
    procedure PageVariable() var P: Page "Share Field"; begin P.RunModal(); end;
    procedure PageWithTrigger() begin Page.Run(Page::"Share Trigger"); end;
    procedure PageProperty() begin Page.Run(Page::"Share Visible"); end;
    procedure PageOfTable() begin Page.Run(Page::"Labelled Card"); end;
    procedure PageExtended() begin Page.Run(Page::"Plain Card"); end;
    procedure TableExtended() begin Page.Run(Page::"Other Card"); end;
    procedure PartOfPage() begin Page.Run(Page::"Host"); end;
    procedure PartOfPart() begin Page.Run(Page::"Outer Host"); end;
    procedure OneCallDown() begin Outer(); end;
    procedure CaughtByTry() begin if TryShow() then; end;
    procedure AtLines()
    begin
        Take(1); // before the run
        Report.Run(Report::"Share Column");
        Take(2); // after the run
        Commit();
    end;

    local procedure Outer() begin Inner(); end;
    local procedure Inner() begin Report.Run(Report::"Share Column"); end;
    local procedure Take(N: Integer) begin end;
    [TryFunction]
    local procedure TryShow() begin Page.Run(Page::"Share Field"); end;
}
report 50111 "Share Column" { dataset { dataitem(Crate; "Crate") { column(Share; 7 / @) { } } } var Pack: Integer; }
report 50112 "Share Request" { dataset { dataitem(Crate; "Crate") { column(No; No) { } } } requestpage { layout { area(Content) { field(Share; 7 mod (@)) { } } } } var Pack: Integer; }
page 50113 "Share Field" { SourceTable = "Crate"; layout { area(Content) { field(Share; 1 + 7 / @) { } } } var Pack: Integer; }
page 50114 "Share Trigger" { SourceTable = "Crate"; layout { area(Content) { field(Share; 7 / @) { } } } trigger OnOpenPage() begin end; var Pack: Integer; }
page 50115 "Share Visible" { SourceTable = "Crate"; layout { area(Content) { field(No; Rec.No) { Visible = 7 div @ > 1; } } } var Pack: Integer; }
page 50116 "Labelled Card" { SourceTable = "Labelled"; layout { area(Content) { field(Name; Rec.Name) { } } } }
page 50117 "Plain Card" { SourceTable = "Crate"; layout { area(Content) { field(No; Rec.No) { } } } }
pageextension 50118 "Plain Card Share" extends "Plain Card" { layout { addlast(Content) { field(Share; 7 / @) { } } } var Pack: Integer; }
page 50120 "Other Card" { SourceTable = "Other"; layout { area(Content) { field(No; Rec.No) { } } } }
// The lower number: al-sem meets it before the part that it shows.
page 50121 "Outer Host" { layout { area(Content) { part(Inner; "Host") { } } } }
page 50122 "Host" { layout { area(Content) { part(Lines; "Share Field") { } } } }
table 50123 "Other" { fields { field(1; No; Integer) { } } }
tableextension 50124 "Other Share" extends "Other"
{
    fields { field(3; Extra; Text[50]) { CaptionClass = Names[7 div @]; } }
    var
        Names: array[7] of Text;
        Pack: Integer;
}
table 50119 "Labelled"
{
    fields { field(1; No; Integer) { } field(2; Name; Text[50]) { CaptionClass = Names[7 div @]; } }
    keys { key(PK; No) { } }
    var
        Names: array[7] of Text;
        Pack: Integer;
}
"#;

fn workspace() -> tempfile::TempDir {
    const DEP: &str = r#""id":"12260000-0000-4000-8000-0000000000dd","name":"Rates","publisher":"t","version":"1.0.0.0""#;
    let t = tempfile::tempdir().unwrap();
    let put = |file: &str, text: &str| {
        let at = t.path().join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    };
    put("dep/app.json", &format!(r#"{{{DEP},"dependencies":[]}}"#));
    put("dep/src/rates.al", RATES);
    put(
        "ws/app.json",
        &format!(
            r#"{{"id":"12260000-0000-4000-8000-0000000000aa","name":"Shares","publisher":"t","version":"1.0.0.0","dependencies":[{{{DEP}}}]}}"#
        ),
    );
    put("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#);
    put("ws/src/shares.al", SHARES);
    t
}

fn ask(t: &Path, routine: &str, question: &[&str]) -> Value {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", t.join("ws").to_str().unwrap()])
        .arg(if routine.contains("::") {
            routine.to_string()
        } else {
            format!("Shares::{routine}")
        })
        .args(question)
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{routine}: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"].clone()
}

/// The blockers of `result` that name a division.
fn divisions(result: &Value) -> Vec<&str> {
    let blockers = result["blockedBy"].as_array().into_iter().flatten();
    blockers
        .filter_map(|b| b["detail"].as_str())
        .filter(|d| d.contains("raises an error if its divisor is 0"))
        .collect()
}

/// Whether `result` is `unknown`, and by divisions alone.
fn only_divisions(result: &Value) -> bool {
    let reasons = result["blockedBy"].as_array().map_or(0, Vec::len);
    result["answer"] == "unknown" && reasons > 0 && divisions(result).len() == reasons
}

#[test]
fn a_divisor_that_may_be_zero_is_unknown_and_named() {
    let t = workspace();
    let mut wrong = Vec::new();
    for routine in [
        "Slash",
        "WholeParts",
        "Rest",
        "ByDecimal",
        "ByCall",
        "ByMinus",
        "ByZero",
        "InPlace",
        "InCondition",
        "InArgument",
        "InSum",
        "Expected",
        "OneBuild",
        "Reached",
        "ArgumentOfTryExit",
        "ArgumentOfTryKept",
        "ArgumentOfTryIf",
        "InDependency",
        "BehindEvent",
        "AroundLabel",
        "InBound",
        "InUntil",
        "InSelector",
        "InIndex",
        "InWhile",
        "InRangeLabel",
        "InList",
        "InTernary",
        "InWith",
        "InForEach",
        "InReceiver",
        "InBareReceiver",
        "InBareValue",
        "BehindMember",
        "ByLongZero",
    ] {
        let result = ask(t.path(), routine, &["throws-error"]);
        if !only_divisions(&result) {
            wrong.push(format!("{routine}: {result}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A call in the index of a receiver runs, also where the call on the receiver has no parentheses.
#[test]
fn a_call_in_a_receivers_index_is_found() {
    let t = workspace();
    for (routine, expected) in [
        ("CallInReceiver", "yes"),
        ("CallInBareReceiver", "yes"),
        ("CallBehindMember", "yes"),
        ("CallInBareValue", "yes"),
        ("PlainReceiver", "no"),
    ] {
        let result = ask(t.path(), routine, &["throws-error"]);
        assert_eq!(result["answer"], expected, "{routine}: {result}");
    }
}

/// A division runs no code, so what is known of a `var` parameter stays known past it. A call in its divisor
/// may change the parameter.
#[test]
fn a_division_changes_no_var_parameter() {
    let t = workspace();
    for routine in ["KnownPast", "KnownBeside", "KnownInLoop"] {
        let result = ask(t.path(), routine, &["throws-error"]);
        assert!(only_divisions(&result), "{routine}: {result}");
    }
    let forgets = ask(t.path(), "CallForgets", &["throws-error"]);
    assert_eq!(forgets["answer"], "yes", "{forgets}");
    let writes = ask(t.path(), "WritesPast", &["writes-table:Crate"]);
    assert_eq!(writes["answer"], "no", "{writes}");
}

/// A division in an expression outside the routines of an object (a column's source, a property value) runs
/// with the object: whoever runs it may get an error, and nothing else is less known.
#[test]
fn a_run_of_an_object_that_divides_outside_its_routines_may_fail() {
    let divides = "divides by a value that may be 0";
    let mut wrong = Vec::new();
    // With `0` such an expression holds no name that could be a call.
    for divisor in ["Pack", "0", "7"] {
        let t = workspace();
        std::fs::write(t.path().join("ws/src/runs.al"), RUNS.replace('@', divisor)).unwrap();
        let mut row = |routine: &str, question: &[&str], expected: &str| {
            let result = ask(t.path(), &format!("Runs::{routine}"), question);
            let blockers = result["blockedBy"].as_array().cloned().unwrap_or_default();
            let only = blockers
                .iter()
                .all(|b| b["detail"].as_str().is_some_and(|d| d.contains(divides)));
            if result["answer"] != expected || !only {
                wrong.push(format!("/ {divisor}, {routine} {question:?}: {result}"));
            }
        };
        let raises = if divisor == "7" { "no" } else { "unknown" };
        for routine in [
            "ReportRun",
            "ReportRunModal",
            "ReportVariable",
            "RequestPage",
            "PageRun",
            "PageRunModal",
            "PageVariable",
            "PageWithTrigger",
            "PageProperty",
            "PageOfTable",
            "PageExtended",
            "TableExtended",
            "PartOfPage",
            "PartOfPart",
            "OneCallDown",
        ] {
            row(routine, &["throws-error"], raises);
            row(routine, &["writes-table:Crate"], "no");
            row(routine, &["may-commit"], "no");
        }
        row("CaughtByTry", &["throws-error"], "no");
        let at = |mark: &str| {
            let line = RUNS.lines().position(|l| l.contains(mark)).unwrap() + 1;
            format!("runs.al:{line}")
        };
        let (a, b) = (at("// before the run"), at("// after the run"));
        let question = ["commit-between", "--after", &a, "--before", &b];
        row("AtLines", &question, "no");
    }
    let t = workspace();
    let far = ask(t.path(), "ShowInDependency", &["throws-error"]);
    let detail = far["blockedBy"][0]["detail"].as_str().unwrap_or_default();
    if far["answer"] != "unknown" || !detail.contains("rates.al:5 ") || !detail.contains(divides) {
        wrong.push(format!("ShowInDependency: {far}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A number other than 0, a division no run reaches, one the try function around it catches.
#[test]
fn a_division_that_raises_nothing_stays_no() {
    let t = workspace();
    let mut wrong = Vec::new();
    for routine in [
        "ByNumber",
        "ByFraction",
        "ByNegative",
        "ByLong",
        "IsOdd",
        "Halve",
        "OtherCompound",
        "NotReached",
        "NotReachedInPlace",
        "InsideTry",
        "InDependencyByNumber",
    ] {
        let result = ask(t.path(), routine, &["throws-error"]);
        if result["answer"] != "no" {
            wrong.push(format!("{routine}: {result}"));
        }
    }
    // Its `Delete` may have reasons of its own.
    let result = ask(t.path(), "BehindOtherEvent", &["throws-error"]);
    if !divisions(&result).is_empty() {
        wrong.push(format!("BehindOtherEvent: {result}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The reason names the place where the division stands, also inside a dependency.
#[test]
fn the_reason_names_the_division() {
    let t = workspace();
    let own = ask(t.path(), "Slash", &["throws-error"]);
    assert_eq!(
        divisions(&own),
        [
            "this division raises an error if its divisor is 0, and whether that happens here is not known"
        ]
    );
    let line = SHARES
        .lines()
        .position(|l| l.contains("procedure Slash("))
        .unwrap()
        + 1;
    assert_eq!(own["blockedBy"][0]["anchor"]["line"], line, "{own}");
    let far = ask(t.path(), "InDependency", &["throws-error"]);
    assert!(divisions(&far)[0].contains("rates.al:3 "), "{far}");
}

/// An error known to be raised still answers, and a filter on `Error` doesn't see a division.
#[test]
fn a_known_error_and_the_filters_keep_their_answers() {
    let t = workspace();
    let known = ask(t.path(), "AndAnError", &["throws-error"]);
    assert_eq!(known["answer"], "yes", "{known}");
    let errors = ask(t.path(), "Slash", &["throws-error", "--op", "Error"]);
    assert_eq!(errors["answer"], "no", "{errors}");
    let line = SHARES
        .lines()
        .position(|l| l.contains("procedure Slash("))
        .unwrap()
        + 1;
    let site = format!("shares.al:{line}");
    for filter in [["--site", site.as_str()], ["--match", "division"]] {
        let result = ask(t.path(), "Slash", &["throws-error", filter[0], filter[1]]);
        assert_eq!(result["answer"], "unknown", "{filter:?}: {result}");
    }
    // The platform words the message, so no text rules a division out. In a dependency the filters find it too.
    for (routine, filter, expected) in [
        ("Slash", ["--match", "divide by zero"], "unknown"),
        ("ByNumber", ["--match", "divide by zero"], "no"),
        ("InDependency", ["--match", "divide by zero"], "unknown"),
        ("InDependency", ["--site", "rates.al:3"], "unknown"),
        ("InDependency", ["--site", "rates.al:4"], "no"),
        ("BehindEvent", ["--match", "divide by zero"], "unknown"),
    ] {
        let result = ask(t.path(), routine, &["throws-error", filter[0], filter[1]]);
        assert_eq!(result["answer"], expected, "{routine} {filter:?}: {result}");
    }
}

/// A line with a call and a division still names one site to `commit-between`, and a division between the two
/// sites commits nothing.
#[test]
fn a_division_is_no_second_site_of_its_line() {
    let t = workspace();
    let at = |mark: &str| {
        let line = SHARES.lines().position(|l| l.contains(mark)).unwrap() + 1;
        format!("shares.al:{line}")
    };
    for (routine, first, last, expected) in [
        ("Around", "// first", "// last", "yes"),
        ("AroundNothing", "// start", "// end", "no"),
        // The flow tree holds nothing of a `case` label, but a division commits nothing whenever it runs.
        ("AroundLabel", "// over", "// under", "no"),
        ("AroundPlainLabel", "// above", "// below", "no"),
        // The question is whether a commit can run there, in some run: where the divisor is not 0 it does.
        ("PastDivisions", "// from", "// to", "yes"),
        ("PastATry", "// outer", "// inner", "yes"),
    ] {
        let (a, b) = (at(first), at(last));
        let question = ["commit-between", "--after", &a, "--before", &b];
        let result = ask(t.path(), routine, &question);
        assert_eq!(result["answer"], expected, "{routine}: {result}");
    }
}
