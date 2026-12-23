//! ENG-754: an operation in a loop whose record is temporary on every path gives no d1 finding. It
//! is counted once per operation, however many loops reach it, and the run says so in one line.

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::registry::{RunOutput, run_detectors};
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000d1abc";

fn run_d1(body: &str) -> RunOutput {
    let src = format!(
        r#"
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
    let files = [("src/T1.al".to_string(), src)];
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
