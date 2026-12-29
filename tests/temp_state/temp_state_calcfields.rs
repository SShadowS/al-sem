//! Task 11 (temp-state-tracking, RV-1): the CalcFields/FlowField gate in d1.
//!
//! A TEMPORARY record's FlowField is still computed by evaluating its CalcFormula
//! against the (physical) flow-target tables — a REAL SQL query, host tempness
//! irrelevant. Blob/Normal field loads on a temp record ARE in-memory. So d1's
//! "temp record ⇒ no finding" (ENG-754) is WRONG for `CalcFields` /
//! `SetAutoCalcFields` when a FlowField is involved.
//!
//! RV-1 policy: for a `CalcFields`/`SetAutoCalcFields` op on a record d1 resolved
//! to Temporary, no finding ONLY when EVERY named field argument resolves
//! (via the table model) to `field_class != "FlowField"`. If ANY field arg is a
//! FlowField, OR any field arg is unresolvable (name not in table / table not
//! resolved / no field args) ⇒ KEEP FIRING at normal severity with the honest
//! FlowField note.
//!
//! These drive the REAL d1 detector over inline AL workspaces (mirrors
//! `tests/temp_state_d1_path.rs`).

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::{DetectorStats, run_detectors};
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000d1abc";

/// Run d1 in isolation over an inline workspace and return its emitted findings.
fn run_d1(files: &[(String, String)]) -> Vec<Finding> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let d1: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d1-db-op-in-loop")
        .collect();
    assert_eq!(d1.len(), 1, "d1 detector must be registered exactly once");
    run_detectors(&resolved, &d1).findings
}

/// Run d1 and return its `DetectorStats` (for the `temporaryRecord` skip).
fn run_d1_stats(files: &[(String, String)]) -> DetectorStats {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let d1: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d1-db-op-in-loop")
        .collect();
    assert_eq!(d1.len(), 1, "d1 detector must be registered exactly once");
    let out = run_detectors(&resolved, &d1);
    out.detector_stats
        .into_iter()
        .find(|s| s.detector == "d1-db-op-in-loop")
        .expect("d1 stats must be present")
}

/// The `temporaryRecord` skip counter (absent ⇒ 0).
fn temporary_record(stats: &DetectorStats) -> u64 {
    stats.skipped.get("temporaryRecord").copied().unwrap_or(0)
}

fn al(name: &str, body: &str) -> (String, String) {
    (format!("src/{name}.al"), body.to_string())
}

const FLOWFIELD_NOTE: &str = "temporary record, but FlowField calculation queries the flow targets";

// --- (a) CalcFields on a Blob field of a temp record → no finding (in-memory) -

/// A TEMPORARY record, `CalcFields("Pen Drawing")` where
/// "Pen Drawing" is a Blob field (field_class "Normal", is_blob_like). The Blob load
/// is in-memory.
#[test]
fn calcfields_blob_on_temp_gives_no_finding() {
    let src = r#"
table 50121 "CF Sketches"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; "Pen Drawing"; Blob) { }
        field(3; "Amount"; Decimal) { FieldClass = FlowField; CalcFormula = sum("CF Ledger".Amount where("Sketch No." = field("No."))); }
    }
    keys { key(PK; "No.") { } }
}

table 50122 "CF Ledger"
{
    fields { field(1; "Sketch No."; Code[20]) { } field(2; Amount; Decimal) { } }
    keys { key(PK; "Sketch No.") { } }
}

codeunit 50121 "CF D1 Blob"
{
    procedure DrawSketches()
    var TempSketches: Record "CF Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempSketches.CalcFields("Pen Drawing");
    end;
}
"#;
    let findings = run_d1(&[al("CFD1Blob", src)]);
    assert!(findings.is_empty(), "{findings:#?}");
}

// --- (b) CalcFields on a FlowField of a temp record → keeps firing ------------

/// A TEMPORARY record, `CalcFields("Amount")` where "Amount" is a FlowField. The
/// FlowField is computed against the physical flow targets (a real SQL query), so
/// d1 must KEEP FIRING at normal severity with the FlowField note — the RV-1 fix
/// (was wrongly downgraded to info before).
#[test]
fn calcfields_flowfield_on_temp_keeps_firing() {
    let src = r#"
table 50123 "FF Sketches"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; "Pen Drawing"; Blob) { }
        field(3; "Amount"; Decimal) { FieldClass = FlowField; CalcFormula = sum("FF Ledger".Amount where("Sketch No." = field("No."))); }
    }
    keys { key(PK; "No.") { } }
}

table 50124 "FF Ledger"
{
    fields { field(1; "Sketch No."; Code[20]) { } field(2; Amount; Decimal) { } }
    keys { key(PK; "Sketch No.") { } }
}

codeunit 50123 "FF D1 Flow"
{
    procedure SumSketches()
    var TempSketches: Record "FF Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempSketches.CalcFields("Amount");
    end;
}
"#;
    let findings = run_d1(&[al("FFD1Flow", src)]);
    assert_eq!(
        findings.len(),
        1,
        "one finding expected. findings: {findings:#?}"
    );
    let f = &findings[0];
    assert_ne!(
        f.severity, "info",
        "CalcFields on a FlowField of a temp record queries the flow targets → must fire. \
         rootCause: {}",
        f.root_cause
    );
    assert!(
        f.root_cause.contains(FLOWFIELD_NOTE),
        "FlowField temp CalcFields must carry the honest FlowField note. rootCause: {}",
        f.root_cause
    );
    assert!(
        !f.root_cause.contains("not a SQL round-trip"),
        "FlowField temp CalcFields must NOT carry the in-memory temporary note. rootCause: {}",
        f.root_cause
    );
}

// --- (c) unresolvable field arg → keeps firing (conservative) -----------------

/// A TEMPORARY record CalcFields naming a field NOT in the table. Unresolvable ⇒
/// conservative ⇒ keep firing with the FlowField note.
#[test]
fn calcfields_unresolvable_field_keeps_firing() {
    let src = r#"
table 50125 "UR Sketches"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; "Pen Drawing"; Blob) { }
    }
    keys { key(PK; "No.") { } }
}

codeunit 50125 "UR D1 Unres"
{
    procedure DrawSketches()
    var TempSketches: Record "UR Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempSketches.CalcFields("Nonexistent Field");
    end;
}
"#;
    let findings = run_d1(&[al("URD1Unres", src)]);
    assert_eq!(
        findings.len(),
        1,
        "one finding expected. findings: {findings:#?}"
    );
    let f = &findings[0];
    assert_ne!(
        f.severity, "info",
        "an unresolvable field arg is conservative → keep firing. rootCause: {}",
        f.root_cause
    );
    assert!(
        f.root_cause.contains(FLOWFIELD_NOTE),
        "unresolvable temp CalcFields keeps the FlowField note. rootCause: {}",
        f.root_cause
    );
}

// --- (d) mixed field args: any FlowField → keeps firing -----------------------

/// `CalcFields("Pen Drawing", "Amount")` on a temp record: "Pen Drawing" is Normal but
/// "Amount" is a FlowField. ANY FlowField ⇒ keep firing.
#[test]
fn calcfields_mixed_args_any_flowfield_keeps_firing() {
    let src = r#"
table 50127 "MX Sketches"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; "Pen Drawing"; Blob) { }
        field(3; "Amount"; Decimal) { FieldClass = FlowField; CalcFormula = sum("MX Ledger".Amount where("Sketch No." = field("No."))); }
    }
    keys { key(PK; "No.") { } }
}

table 50128 "MX Ledger"
{
    fields { field(1; "Sketch No."; Code[20]) { } field(2; Amount; Decimal) { } }
    keys { key(PK; "Sketch No.") { } }
}

codeunit 50127 "MX D1 Mixed"
{
    procedure DrawSketches()
    var TempSketches: Record "MX Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempSketches.CalcFields("Pen Drawing", "Amount");
    end;
}
"#;
    let findings = run_d1(&[al("MXD1Mixed", src)]);
    assert_eq!(
        findings.len(),
        1,
        "one finding expected. findings: {findings:#?}"
    );
    let f = &findings[0];
    assert_ne!(
        f.severity, "info",
        "mixed args with ANY FlowField → keep firing. rootCause: {}",
        f.root_cause
    );
    assert!(
        f.root_cause.contains(FLOWFIELD_NOTE),
        "mixed-args temp CalcFields with a FlowField keeps the FlowField note. rootCause: {}",
        f.root_cause
    );
}

// --- (e) non-CalcFields temp op -----------------------------------------------

/// A TEMPORARY record DeleteAll inside a loop. The RV-1 gate only touches
/// CalcFields/SetAutoCalcFields.
#[test]
fn non_calcfields_temp_op_gives_no_finding() {
    let src = r#"
table 50129 "NC Sketches"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50129 "NC D1 NonCalc"
{
    procedure Purge()
    var TempSketches: Record "NC Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempSketches.DeleteAll();
    end;
}
"#;
    let findings = run_d1(&[al("NCD1NonCalc", src)]);
    assert!(findings.is_empty(), "{findings:#?}");
}

// --- (f) the temporaryRecord skip excludes a gated FlowField CalcFields -------

/// The `temporaryRecord` skip counts what gives no finding: a Blob CalcFields on a temp
/// record, never a FlowField CalcFields on one (GATED: it fires).
#[test]
fn temporary_record_skip_excludes_gated_flowfield_calcfields() {
    // Blob CalcFields on a temp record → no finding → counted.
    let blob_src = r#"
table 50131 "ST Blob Sketches"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; "Pen Drawing"; Blob) { }
    }
    keys { key(PK; "No.") { } }
}

codeunit 50131 "ST D1 Blob"
{
    procedure DrawSketches()
    var TempSketches: Record "ST Blob Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempSketches.CalcFields("Pen Drawing");
    end;
}
"#;
    let blob_stats = run_d1_stats(&[al("STD1Blob", blob_src)]);
    assert_eq!(temporary_record(&blob_stats), 1, "stats: {blob_stats:#?}");

    // FlowField CalcFields on a temp record → GATED (fires) → NOT counted.
    let flow_src = r#"
table 50133 "ST Flow Sketches"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; "Amount"; Decimal) { FieldClass = FlowField; CalcFormula = sum("ST Flow Ledger".Amount where("Sketch No." = field("No."))); }
    }
    keys { key(PK; "No.") { } }
}

table 50134 "ST Flow Ledger"
{
    fields { field(1; "Sketch No."; Code[20]) { } field(2; Amount; Decimal) { } }
    keys { key(PK; "Sketch No.") { } }
}

codeunit 50133 "ST D1 Flow"
{
    procedure SumSketches()
    var TempSketches: Record "ST Flow Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempSketches.CalcFields("Amount");
    end;
}
"#;
    let flow_stats = run_d1_stats(&[al("STD1Flow", flow_src)]);
    assert_eq!(temporary_record(&flow_stats), 0, "stats: {flow_stats:#?}");
}

// --- (g) merge: FlowFieldGated path + physical path on the same op ------------

/// A helper `H(var Sketches)` does `Sketches.CalcFields("Amount")` (PD temp_state, "Amount"
/// is a FlowField). Caller A loops calling `H(TempSketches)` (a TEMPORARY local) → that
/// path resolves Temporary, gate trips → `FlowFieldGated` (fires). Caller B loops
/// calling `H(PhysSketches)` (a PHYSICAL local) → that path resolves `Physical` (fires).
/// Both share the SAME terminal op so `merge_by_terminal` collapses them to ONE
/// finding.
///
/// Both paths FIRE at the SAME op-based severity (CalcFields → high). The
/// terminal-centric assembly collapses them to ONE finding with one `LoopContext`
/// per caller; the FlowField fact must SURVIVE — carried structurally by the
/// `flowfield-on-temp` verdict on the temp caller's context (the redesign
/// replaced the old dual-verdict prose note). This is the defect the dedicated
/// `FlowFieldGated` variant fixes: faking `Physical` would have lost the FlowField
/// fact entirely.
#[test]
fn merge_flowfield_gated_with_physical_preserves_flowfield_note() {
    let src = r#"
table 50135 "MF Sketches"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(3; "Amount"; Decimal) { FieldClass = FlowField; CalcFormula = sum("MF Ledger".Amount where("Sketch No." = field("No."))); }
    }
    keys { key(PK; "No.") { } }
}

table 50136 "MF Ledger"
{
    fields { field(1; "Sketch No."; Code[20]) { } field(2; Amount; Decimal) { } }
    keys { key(PK; "Sketch No.") { } }
}

codeunit 50135 "MF D1 Merge"
{
    procedure CalcHelper(var Sketches: Record "MF Sketches")
    begin
        Sketches.CalcFields("Amount");
    end;

    procedure CallerTemp()
    var TempSketches: Record "MF Sketches" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            CalcHelper(TempSketches);
    end;

    procedure CallerPhysical()
    var PhysSketches: Record "MF Sketches"; i: Integer;
    begin
        for i := 1 to 10 do
            CalcHelper(PhysSketches);
    end;
}
"#;
    let findings = run_d1(&[al("MFD1Merge", src)]);
    assert_eq!(
        findings.len(),
        1,
        "the two callers' paths must merge to one finding. findings: {findings:#?}"
    );
    let f = &findings[0];
    // Both paths FIRE (FlowFieldGated + Physical), so the finding is NOT info.
    assert_ne!(
        f.severity, "info",
        "a merged FlowFieldGated + physical finding must fire. rootCause: {}",
        f.root_cause
    );
    // Both verdicts are surfaced per VERDICT CLASS in cohortContexts[] — the
    // FlowField fact is preserved structurally by the dedicated `flowfield-on-temp`
    // verdict on the temp caller's cohort (the C6 cutover: per-class cohorts
    // replaced the old per-loop contexts + the dropped dual-verdict prose).
    let ccs = f
        .cohort_contexts
        .as_ref()
        .expect("d1 findings carry cohort_contexts");
    assert_eq!(
        ccs.len(),
        2,
        "one cohort per verdict class. cohortContexts: {ccs:#?}"
    );
    let verdicts: std::collections::BTreeSet<&str> =
        ccs.iter().map(|c| c.verdict.as_str()).collect();
    assert_eq!(
        verdicts,
        ["flowfield-on-temp", "physical"].into_iter().collect(),
        "the FlowField fact (flowfield-on-temp) + physical are both surfaced across \
         cohorts. cohortContexts: {ccs:#?}"
    );
    assert!(
        !f.root_cause.contains("temp state varies by caller"),
        "the dual-verdict prose note is gone (verdicts live in contexts). rootCause: {}",
        f.root_cause
    );
}
