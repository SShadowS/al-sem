//! ENG-754: an operation in a loop whose record is temporary on every path gives no d1 finding. It
//! is counted once per operation, however many loops reach it, and the run says so in one line.

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::registry::{RunOutput, run_detectors};
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000d1abc";

fn run_d1(body: &str) -> RunOutput {
    run_d1_beside("", body)
}

/// `body` in a codeunit, `objects` beside it.
fn run_d1_beside(objects: &str, body: &str) -> RunOutput {
    run_d1_with_file(objects, body, None)
}

/// `other`: the text of a second file.
fn run_d1_with_file(objects: &str, body: &str, other: Option<&str>) -> RunOutput {
    let src = format!(
        r#"
{objects}
table 50101 "T1 Cust"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}

codeunit 50101 "T1 D1 Temp"
{{
{body}
}}
"#
    );
    let mut files = vec![("src/T1.al".to_string(), src)];
    files.extend(other.map(|text| ("src/Other.al".to_string(), text.to_string())));
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let d1: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d1-db-op-in-loop")
        .collect();
    assert_eq!(d1.len(), 1);
    run_detectors(&resolved, &d1)
}

fn skipped(out: &RunOutput) -> Vec<(&str, u64)> {
    out.detector_stats[0]
        .skipped
        .iter()
        .map(|(k, n)| (k.as_str(), *n))
        .collect()
}

const DIRECT: &str = r#"
    procedure DirectTemp()
    var TempCust: Record "T1 Cust" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempCust.Modify();
    end;
"#;

/// One operation in its own loop, and one two loops reach through a helper: two in all.
#[test]
fn each_operation_counts_once_and_the_run_says_so() {
    let out = run_d1(&format!(
        r#"{DIRECT}
    procedure TempHelper(var TempCust: Record "T1 Cust" temporary)
    begin
        TempCust.Modify();
    end;

    procedure Caller1()
    var TempCust: Record "T1 Cust" temporary; i: Integer;
    begin
        for i := 1 to 3 do
            TempHelper(TempCust);
    end;

    procedure Caller2()
    var TempCust: Record "T1 Cust" temporary; i: Integer;
    begin
        for i := 1 to 7 do
            TempHelper(TempCust);
    end;
"#
    ));
    assert!(out.findings.is_empty(), "{:#?}", out.findings);
    assert_eq!(skipped(&out), [("temporaryRecord", 2)]);
    assert_eq!(
        out.not_reported,
        [
            "d1-db-op-in-loop: 2 operations on temporary records in loops are not reported: they \
             cost no SQL round trip."
        ]
    );
}

#[test]
fn one_operation_reads_as_one() {
    let out = run_d1(DIRECT);
    assert_eq!(
        out.not_reported,
        [
            "d1-db-op-in-loop: 1 operation on temporary records in loops is not reported: they cost \
             no SQL round trip."
        ]
    );
}

#[test]
fn a_physical_record_is_reported_and_nothing_is_left_out() {
    let out = run_d1(
        r#"
    procedure NonTemp()
    var Cust: Record "T1 Cust"; i: Integer;
    begin
        for i := 1 to 10 do
            Cust.Modify();
    end;
"#,
    );
    assert_eq!(out.findings.len(), 1);
    assert_eq!(skipped(&out), []);
    assert_eq!(out.not_reported, Vec::<String>::new());
}

/// ENG-1073: the loop's own routine gets its record from its callers.
const WALK: &str = r#"
    procedure Walk(var C: Record "T1 Cust")
    var i: Integer;
    begin
        for i := 1 to 10 do
            C.Modify();
    end;
"#;

/// Hands `Walk` whatever it gets.
const OUTER: &str = r#"
    procedure Outer(var C: Record "T1 Cust")
    begin
        Walk(C);
    end;
"#;

fn by_value(procedure: &str) -> String {
    assert!(procedure.contains("(var C:"));
    procedure.replace("(var C:", "(C:")
}

const TEMPORARY: &str = r#"
    procedure Temporary()
    var TempC: Record "T1 Cust" temporary;
    begin
        Walk(TempC);
    end;
"#;

const STORED: &str = r#"
    procedure Stored()
    var C: Record "T1 Cust";
    begin
        Walk(C);
    end;
"#;

/// ENG-1090: `Walk` leaves at once for a stored record, so its loop never works on one. As the second
/// statement the same `if` is no entry guard.
#[test]
fn a_loop_behind_an_exit_for_a_stored_record_is_not_reported() {
    let walk = |first: &str| {
        assert!(WALK.contains("    begin\n"));
        let walk = WALK.replacen("    begin\n", &format!("    begin\n        {first}\n"), 1);
        run_d1(&format!("{walk}{STORED}")).findings.len()
    };
    let guard = "if not C.IsTemporary() then exit;";
    assert_eq!(walk(guard), 0);
    assert_eq!(walk(&format!("i := 1; {guard}")), 1);
    assert_eq!(walk(""), 1);
}

const TEMPORARY_THROUGH_OUTER: &str = r#"
    procedure ThroughOuter()
    var TempC: Record "T1 Cust" temporary;
    begin
        Outer(TempC);
    end;
"#;

const STORED_THROUGH_OUTER: &str = r#"
    procedure StoredThroughOuter()
    var C: Record "T1 Cust";
    begin
        Outer(C);
    end;
"#;

/// A codeunit that is not there: al-sem cannot tell which routine the call runs.
fn unresolved(procedure: &str) -> String {
    format!(
        r#"
    procedure Unresolved()
    var TempC: Record "T1 Cust" temporary; Lost: Codeunit "Not There";
    begin
        Lost.{procedure}(TempC);
    end;
"#
    )
}

const ON_RUN: &str = r#"
codeunit 50102 "T1 On Run"
{
    TableNo = "T1 Cust";
    trigger OnRun()
    var Loops: Codeunit "T1 D1 Temp";
    begin
        Loops.Walk(Rec);
    end;
}
"#;

/// Its call is in no routine.
const ON_PAGE: &str = r#"
page 50105 "T1 On Page"
{
    SourceTable = "T1 Cust";
    layout { area(Content) { field(Shown; Loops.Walk(Rec)) { } } }
    var Loops: Codeunit "T1 D1 Temp";
}
"#;

/// Two routines that hand the record to each other, and to `Walk`.
const CYCLE: &str = r#"
    procedure Outer(var C: Record "T1 Cust")
    begin
        Walk(C);
        Back(C);
    end;

    procedure Back(var C: Record "T1 Cust")
    begin
        Outer(C);
    end;
"#;

const UNCERTAIN: &str = " (temp state uncertain)";

#[derive(Debug, PartialEq)]
enum Record {
    LeftOut,
    Uncertain,
    Physical,
}

fn record_of(out: &RunOutput) -> Record {
    match &out.findings[..] {
        [] => Record::LeftOut,
        [f] if f.root_cause.contains(UNCERTAIN) => Record::Uncertain,
        [f] => {
            assert!(!f.root_cause.contains("temporary"), "{}", f.root_cause);
            Record::Physical
        }
        more => panic!("one operation, {} findings", more.len()),
    }
}

#[test]
fn the_callers_of_the_loops_routine_say_what_its_record_is() {
    let (near, far) = (unresolved("Walk"), unresolved("Outer"));
    let again = by_value(OUTER)
        .replace("Outer", "Again")
        .replace("Walk", "Outer");
    let temporary_again = TEMPORARY_THROUGH_OUTER.replace("Outer(TempC)", "Again(TempC)");
    let stored_again = STORED_THROUGH_OUTER.replace("Outer(C)", "Again(C)");
    let rows: [(&str, &str, &[&str], Record); 21] = [
        (
            "temporary, round a cycle",
            "",
            &[CYCLE, TEMPORARY_THROUGH_OUTER],
            Record::LeftOut,
        ),
        (
            "stored, round a cycle",
            "",
            &[CYCLE, STORED_THROUGH_OUTER],
            Record::Physical,
        ),
        (
            "an unresolved caller of a cycle",
            "",
            &[CYCLE, TEMPORARY_THROUGH_OUTER, &unresolved("Back")],
            Record::Uncertain,
        ),
        ("all temporary", "", &[TEMPORARY], Record::LeftOut),
        (
            "temporary, handed on",
            "",
            &[OUTER, TEMPORARY_THROUGH_OUTER],
            Record::LeftOut,
        ),
        (
            "both ways temporary",
            "",
            &[TEMPORARY, OUTER, TEMPORARY_THROUGH_OUTER],
            Record::LeftOut,
        ),
        ("all stored", "", &[STORED], Record::Physical),
        (
            "stored, handed on",
            "",
            &[OUTER, STORED_THROUGH_OUTER],
            Record::Physical,
        ),
        ("one of each", "", &[TEMPORARY, STORED], Record::Uncertain),
        (
            "one of each, one handed on",
            "",
            &[TEMPORARY, OUTER, STORED_THROUGH_OUTER],
            Record::Uncertain,
        ),
        ("no caller", "", &[], Record::Uncertain),
        (
            "a caller nobody calls hands on",
            "",
            &[TEMPORARY, OUTER],
            Record::Uncertain,
        ),
        (
            "an unresolved caller",
            "",
            &[TEMPORARY, &near],
            Record::Uncertain,
        ),
        (
            "an unresolved caller further up",
            "",
            &[OUTER, TEMPORARY_THROUGH_OUTER, &far],
            Record::Uncertain,
        ),
        (
            "the record of an OnRun",
            ON_RUN,
            &[TEMPORARY],
            Record::Uncertain,
        ),
        (
            "a page field's expression",
            ON_PAGE,
            &[TEMPORARY],
            Record::Uncertain,
        ),
        // Whether BC's copy of a temporary record is temporary is not measured.
        (
            "temporary, handed on as a copy",
            "",
            &[&by_value(OUTER), TEMPORARY_THROUGH_OUTER],
            Record::Uncertain,
        ),
        (
            "stored, handed on as a copy",
            "",
            &[&by_value(OUTER), STORED_THROUGH_OUTER],
            Record::Physical,
        ),
        (
            "a copy nobody is seen to pass",
            "",
            &[&by_value(OUTER), STORED],
            Record::Uncertain,
        ),
        (
            "temporary, a copy of a copy",
            "",
            &[&by_value(OUTER), &again, &temporary_again],
            Record::Uncertain,
        ),
        (
            "stored, a copy of a copy",
            "",
            &[&by_value(OUTER), &again, &stored_again],
            Record::Physical,
        ),
    ];
    for (name, objects, callers, expected) in rows {
        let out = run_d1_beside(objects, &format!("{WALK}{}", callers.concat()));
        assert_eq!(record_of(&out), expected, "{name}: {:#?}", out.findings);
    }
    let out = run_d1_beside("", &format!("{}{TEMPORARY}", by_value(WALK)));
    assert_eq!(record_of(&out), Record::Physical, "{:#?}", out.findings);
}

/// The parser drops `Gone`, and with it a call that passes a stored record.
#[test]
fn a_caller_in_lost_code_counts() {
    let lost = r#"
codeunit 50103 "T1 Broken"
{
    [IntegrationEvent(
#if OLD
    false, false
#else
    true, false
#endif
    procedure Gone()
    var C: Record "T1 Cust"; Loops: Codeunit "T1 D1 Temp";
    begin
        Loops.Walk(C);
    end;
}
"#;
    let parsed = al_syntax::parse(lost);
    assert!(parsed.recovery.is_some_and(|r| r.lost && !r.anywhere));
    assert!(parsed.objects.iter().all(|o| o.routines.is_empty()));

    let local = WALK.replace("procedure", "local procedure");
    for (walk, expected) in [
        (WALK, Record::Uncertain),
        // Another object's code cannot call it.
        (&local, Record::LeftOut),
    ] {
        let out = run_d1_with_file("", &format!("{walk}{TEMPORARY}"), Some(lost));
        assert_eq!(record_of(&out), expected, "{:#?}", out.findings);
    }
}

/// `S.Walk(C, 0)` finds `Quiet`'s procedure, but cannot tell which of `Busy`'s two it runs.
#[test]
fn an_interface_call_unresolved_for_one_implementation_counts() {
    let objects = |overload: &str| {
        format!(
            r#"
interface "T1 Sink" {{ procedure Walk(var C: Record "T1 Cust"; N: Decimal); }}
codeunit 50110 "T1 Quiet" implements "T1 Sink"
{{
    procedure Walk(var C: Record "T1 Cust"; N: Decimal) begin end;
}}
codeunit 50111 "T1 Busy" implements "T1 Sink"
{{
    procedure Walk(var C: Record "T1 Cust"; N: Decimal)
    var i: Integer;
    begin
        for i := 1 to 10 do
            C.Modify();
    end;
    {overload}
}}
"#
        )
    };
    let callers = r#"
    procedure Direct()
    var TempC: Record "T1 Cust" temporary; Busy: Codeunit "T1 Busy";
    begin
        Busy.Walk(TempC, 1.5);
    end;

    procedure Through(S: Interface "T1 Sink")
    var TempC: Record "T1 Cust" temporary;
    begin
        S.Walk(TempC, 0);
    end;
"#;
    let two = r#"procedure Walk(var C: Record "T1 Cust"; N: BigInteger) begin end;"#;
    for (overload, expected) in [("", Record::LeftOut), (two, Record::Uncertain)] {
        let out = run_d1_beside(&objects(overload), callers);
        assert_eq!(record_of(&out), expected, "{overload}: {:#?}", out.findings);
    }
}

/// The record of a table's own procedure is what the caller calls it on.
#[test]
fn a_table_procedures_own_record_is_the_callers() {
    let table = r#"
table 50103 "T1 Own"
{
    fields { field(1; "No."; Code[20]) { } }
    procedure WalkOwn()
    var i: Integer;
    begin
        for i := 1 to 10 do
            Rec.Modify();
    end;
}
"#;
    for (temporary, expected) in [(" temporary", Record::LeftOut), ("", Record::Physical)] {
        let go = format!(
            r#"
    procedure Go()
    var Own: Record "T1 Own"{temporary};
    begin
        Own.WalkOwn();
    end;
"#
        );
        let out = run_d1_beside(table, &go);
        assert_eq!(
            record_of(&out),
            expected,
            "{temporary}: {:#?}",
            out.findings
        );
    }
}

/// `Own.Find('-')` runs the table's procedure or the platform's method. The temporary record of such a
/// call counts beside a stored one all the same.
#[test]
fn a_call_that_may_run_the_platforms_method_counts() {
    let table = r#"
table 50103 "T1 Own"
{
    fields { field(1; "No."; Code[20]) { } }
    procedure Find(Which: Text): Boolean
    var i: Integer;
    begin
        for i := 1 to 10 do
            Rec.Modify();
    end;
}
"#;
    let calls = |second: &str| {
        format!(
            r#"
    procedure Go()
    var Own: Record "T1 Own"; Other: Record "T1 Own"{second};
    begin
        Own.Find('-');
        Other.Find('-');
    end;
"#
        )
    };
    for (second, expected) in [("", Record::Physical), (" temporary", Record::Uncertain)] {
        let out = run_d1_beside(table, &calls(second));
        assert_eq!(record_of(&out), expected, "{second}: {:#?}", out.findings);
        // The same through a parameter.
        let handed_on = r#"
    procedure Go() var Own: Record "T1 Own"; begin Own.Find('-'); end;
    procedure Hand(var Own: Record "T1 Own") begin Own.Find('-'); end;
    procedure Start() var Other: Record "T1 Own""#;
        let out = run_d1_beside(
            table,
            &format!("{handed_on}{second}; begin Hand(Other); end;"),
        );
        let found = &out.findings;
        assert_eq!(record_of(&out), expected, "handed on{second}: {found:#?}");
    }
}

/// The record is in memory, what its trigger writes is not.
#[test]
fn a_callers_temporary_record_whose_trigger_writes_a_table_is_reported() {
    let table = r#"
table 50103 "T1 Own"
{
    fields { field(1; "No."; Code[20]) { } }
    trigger OnModify()
    var Cust: Record "T1 Cust";
    begin
        Cust.Insert();
    end;
}
"#;
    let out = run_d1_beside(
        table,
        r#"
    procedure Walk(var Own: Record "T1 Own")
    var i: Integer;
    begin
        for i := 1 to 10 do
            Own.Modify(true);
    end;

    procedure Go()
    var TempOwn: Record "T1 Own" temporary;
    begin
        Walk(TempOwn);
    end;
"#,
    );
    assert!(!out.findings.is_empty());
    assert_eq!(out.not_reported, Vec::<String>::new());
}

/// ENG-800: a name that is a temporary record in one build and a stored one in another says nothing,
/// whichever arm stands first. The same for a codeunit variable that is another codeunit in each.
#[test]
fn a_name_that_differs_between_builds_leaves_the_record_uncertain() {
    const T: &str = r#"C: Record "T1 Cust" temporary;"#;
    const S: &str = r#"C: Record "T1 Cust";"#;
    let arms = |a: &str, b: &str| format!("\n#if CLEAN\n{a}\n#else\n{b}\n#endif\n");
    let local = |vars: &str| format!("procedure Go() var {vars} begin Walk(C); end;");
    let global = |vars: &str| format!("procedure Go() begin Walk(C); end; var {vars}");
    let hidden = |own: &str, vars: &str| format!("{} var {vars}", local(own));
    let parameter = |a: &str, b: &str| {
        let header = arms(a.trim_end_matches(';'), b.trim_end_matches(';'));
        format!(
            "procedure Outer({header}) begin Walk(C); end; \
             procedure Go() var {} begin Outer(Stored); end;",
            S.replace("C:", "Stored:")
        )
    };
    let by_ref = format!("var {S}");
    let codeunit = |a: &str, b: &str| {
        let header = arms(
            &format!("M: Codeunit \"{a}\""),
            &format!("M: Codeunit \"{b}\""),
        );
        format!("{TEMPORARY} procedure Through({header}) var {S} begin M.Walk(C); end;")
    };
    let quiet = r#"
codeunit 50110 "T1 Quiet" { procedure Walk(var C: Record "T1 Cust") begin end; }
"#;
    let rows = [
        ("a local, temporary first", local(&arms(T, S))),
        ("a local, stored first", local(&arms(S, T))),
        ("a global, temporary first", global(&arms(T, S))),
        ("a global, stored first", global(&arms(S, T))),
        ("a parameter, temporary first", parameter(T, &by_ref)),
        (
            "a temporary local of one build over a stored global",
            hidden(&arms(T, ""), S),
        ),
        (
            "a stored local of one build over a temporary global",
            hidden(&arms(&arms(S, ""), ""), T),
        ),
        (
            "a codeunit parameter, the other one first",
            codeunit("T1 Quiet", "T1 D1 Temp"),
        ),
        (
            "a codeunit parameter, the loop's first",
            codeunit("T1 D1 Temp", "T1 Quiet"),
        ),
    ];
    let wrong: Vec<_> = rows
        .iter()
        .map(|(name, go)| {
            (
                name,
                record_of(&run_d1_beside(quiet, &format!("{WALK}{go}"))),
            )
        })
        .filter(|(_, record)| *record != Record::Uncertain)
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The platform fires a trigger too, from a page or another app.
#[test]
fn a_triggers_own_record_stays_uncertain() {
    let table = r#"
table 50103 "T1 Own"
{
    fields { field(1; "No."; Code[20]) { } }
    trigger OnInsert()
    var i: Integer;
    begin
        for i := 1 to 10 do
            Rec.Modify();
    end;
}
"#;
    let out = run_d1_beside(
        table,
        r#"
    procedure Go()
    var TempOwn: Record "T1 Own" temporary;
    begin
        TempOwn.Insert(true);
    end;
"#,
    );
    assert_eq!(record_of(&out), Record::Uncertain, "{:#?}", out.findings);
}

/// The record is in memory, the table its FlowField counts is not.
#[test]
fn a_flow_field_on_a_callers_temporary_record_is_reported() {
    let table = r#"
table 50104 "T1 Flow"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Customers; Integer) { FieldClass = FlowField; CalcFormula = count("T1 Cust"); }
    }
}
"#;
    let out = run_d1_beside(
        table,
        r#"
    procedure Count(var F: Record "T1 Flow")
    var i: Integer;
    begin
        for i := 1 to 10 do
            F.CalcFields(Customers);
    end;

    procedure Go()
    var TempF: Record "T1 Flow" temporary;
    begin
        Count(TempF);
    end;
"#,
    );
    let [f] = &out.findings[..] else {
        panic!("{:#?}", out.findings)
    };
    let note = "(temporary record, but FlowField calculation queries the flow targets)";
    assert!(f.root_cause.contains(note), "{}", f.root_cause);
    assert_eq!(out.not_reported, Vec::<String>::new());
}

/// The run's line tells the operations only the callers speak for from the others, and names the loops
/// that lose their finding with them.
#[test]
fn the_run_says_what_rests_on_the_callers() {
    let first = |n: usize| {
        let (s, are) = if n == 1 { ("", "is") } else { ("s", "are") };
        format!(
            "d1-db-op-in-loop: {n} operation{s} on temporary records in loops {are} not reported: \
             they cost no SQL round trip."
        )
    };
    let public = "; a public procedure could get a stored one from another app.";

    // `DIRECT`'s record is temporary by its own declaration.
    let out = run_d1(&format!("{DIRECT}{WALK}{TEMPORARY}"));
    assert_eq!(skipped(&out), [("temporaryRecord", 2)]);
    let one =
        "1 of them is left out only because every caller al-sem sees passes a temporary record";
    assert_eq!(
        out.not_reported,
        [format!(
            "{} {one}, and 1 loop has no finding for that reason{public}",
            first(2)
        )]
    );

    // One loop, a record of each kind: the loop keeps its finding.
    let out = run_d1(
        r#"
    procedure Both(var A: Record "T1 Cust"; var B: Record "T1 Cust")
    var i: Integer;
    begin
        for i := 1 to 10 do begin
            A.Modify();
            B.Modify();
        end;
    end;

    procedure Go()
    var TempC: Record "T1 Cust" temporary; C: Record "T1 Cust";
    begin
        Both(TempC, C);
    end;
"#,
    );
    assert_eq!(record_of(&out), Record::Physical);
    assert_eq!(out.not_reported, [format!("{} {one}{public}", first(1))]);

    // Two operations in one loop, one in another: three operations, two loops.
    let out = run_d1(
        r#"
    procedure Three(var A: Record "T1 Cust")
    var i: Integer;
    begin
        for i := 1 to 10 do begin
            A.Modify();
            A.Delete();
        end;
        for i := 1 to 10 do
            A.Insert();
    end;

    procedure Go()
    var TempC: Record "T1 Cust" temporary;
    begin
        Three(TempC);
    end;
"#,
    );
    assert!(out.findings.is_empty(), "{:#?}", out.findings);
    assert_eq!(
        out.not_reported,
        [format!(
            "{} 3 of them are left out only because every caller al-sem sees passes a temporary \
             record, and 2 loops have no finding for that reason{public}",
            first(3)
        )]
    );
}
