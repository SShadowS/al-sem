//! G-13 — d10 (self-modifying-loop) and d39 (record-left-dirty-across-chain)
//! were never temp-gated: they fired on `Known(true)` TEMPORARY records.
//!
//!  - d10: an in-memory cursor self-modify is safe — cursor corruption only
//!    applies to physical SQL cursors. A `Delete`/`Modify` of the iterating
//!    record inside its own loop must NOT fire when the record is temporary.
//!  - d39: discarding in-memory state has no SQL consequence — a temporary
//!    record left Validate-dirty across a helper chain must NOT fire.
//!
//! Suppression-direction guard: the gate ONLY skips on `temp_state` Known(true).
//! PHYSICAL (Known(false)) and Unknown records keep firing — the CONTROL tests
//! prove the detectors still fire on physical records.
//!
//! Drives the REAL detectors in-process over inline AL workspaces, exactly like
//! `tests/temp_state_d1_path.rs`.

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000g13ab";

/// Run a single detector in isolation over an inline workspace.
fn run_detector(detector_name: &str, files: &[(String, String)]) -> Vec<Finding> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let selected: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == detector_name)
        .collect();
    assert_eq!(
        selected.len(),
        1,
        "{detector_name} must be registered exactly once"
    );
    run_detectors(&resolved, &selected).findings
}

fn al(name: &str, body: &str) -> (String, String) {
    (format!("src/{name}.al"), body.to_string())
}

// --- d10: self-modifying loop ------------------------------------------------

/// `repeat ... until Buf.Next() = 0` over a TEMPORARY record doing
/// `Buf.DeleteAll()` on the iterating record → an in-memory cursor self-modify,
/// no SQL cursor to corrupt → NO d10 finding. (ENG-720: `DeleteAll`, which ends a physical
/// loop, measured; a plain `Delete` of the current record is safe on a physical one too.)
#[test]
fn d10_temp_iterating_record_suppressed() {
    let src = r#"
table 50131 "G13 Line"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50131 "G13 D10 Temp"
{
    procedure PruneTemp()
    var
        Buf: Record "G13 Line" temporary;
    begin
        if Buf.FindSet() then
            repeat
                Buf.DeleteAll();
            until Buf.Next() = 0;
    end;
}
"#;
    let findings = run_detector("d10-self-modifying-loop", &[al("G13D10Temp", src)]);
    assert!(
        findings.is_empty(),
        "d10 must NOT fire on a Known(true) TEMPORARY iterating record. findings: {:#?}",
        findings
            .iter()
            .map(|f| (&f.id, &f.root_cause))
            .collect::<Vec<_>>()
    );
}

/// CONTROL: the IDENTICAL loop over a PHYSICAL record → d10 STILL fires
/// (suppression-direction guard).
#[test]
fn d10_physical_iterating_record_still_fires() {
    let src = r#"
table 50132 "G13 Phys Line"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50132 "G13 D10 Phys"
{
    procedure PrunePhysical()
    var
        Line: Record "G13 Phys Line";
    begin
        if Line.FindSet() then
            repeat
                Line.DeleteAll();
            until Line.Next() = 0;
    end;
}
"#;
    let findings = run_detector("d10-self-modifying-loop", &[al("G13D10Phys", src)]);
    assert_eq!(
        findings.len(),
        1,
        "d10 must STILL fire on a PHYSICAL iterating record. findings: {:#?}",
        findings
            .iter()
            .map(|f| (&f.id, &f.root_cause))
            .collect::<Vec<_>>()
    );
}

// --- d39: record left dirty across helper chain --------------------------------

/// Caller forwards a TEMPORARY record by-var to a helper that Validates and
/// exits dirty; caller never persists → discarding in-memory state has no SQL
/// consequence → NO d39 finding.
#[test]
fn d39_temp_source_record_suppressed() {
    let src = r#"
table 50133 "G13 Cust"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50133 "G13 D39 Temp"
{
    procedure ApplyName(var Cust: Record "G13 Cust")
    begin
        Cust.Validate(Name, 'X');
    end;

    procedure RunTemp()
    var
        TempCust: Record "G13 Cust" temporary;
    begin
        ApplyName(TempCust);
    end;
}
"#;
    let findings = run_detector(
        "d39-record-left-dirty-across-chain",
        &[al("G13D39Temp", src)],
    );
    assert!(
        findings.is_empty(),
        "d39 must NOT fire when the forwarded record is Known(true) TEMPORARY. findings: {:#?}",
        findings
            .iter()
            .map(|f| (&f.id, &f.root_cause))
            .collect::<Vec<_>>()
    );
}

/// CONTROL: the IDENTICAL chain with a PHYSICAL record → d39 STILL fires
/// (suppression-direction guard).
#[test]
fn d39_physical_source_record_still_fires() {
    let src = r#"
table 50134 "G13 Phys Cust"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50134 "G13 D39 Phys"
{
    procedure ApplyName(var Cust: Record "G13 Phys Cust")
    begin
        Cust.Validate(Name, 'X');
    end;

    procedure RunPhysical()
    var
        Cust: Record "G13 Phys Cust";
    begin
        ApplyName(Cust);
    end;
}
"#;
    let findings = run_detector(
        "d39-record-left-dirty-across-chain",
        &[al("G13D39Phys", src)],
    );
    assert_eq!(
        findings.len(),
        1,
        "d39 must STILL fire when the forwarded record is PHYSICAL. findings: {:#?}",
        findings
            .iter()
            .map(|f| (&f.id, &f.root_cause))
            .collect::<Vec<_>>()
    );
}

// --- ENG-1026: a `var` parameter declared `temporary` --------------------------

/// The routines work on their `var` parameter `Buf`, declared with `{keyword}`.
const VAR_PARAM: &str = r#"
table 50135 "G13 Row"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50135 "G13 Var Param"
{
    procedure ApplyName(var Row: Record "G13 Row")
    begin
        Row.Validate(Name, 'X');
    end;

    procedure ReadName(var Row: Record "G13 Row"): Text
    begin
        exit(Row.Name);
    end;

    procedure Forward(var Buf: Record "G13 Row" {keyword})
    begin
        ApplyName(Buf);
        Buf.FindFirst();
    end;

    procedure Load(var Buf: Record "G13 Row" {keyword})
    begin
        Message(ReadName(Buf));
    end;

    procedure Fill(var Buf: Record "G13 Row" {keyword})
    var
        Row: Record "G13 Row";
    begin
        if Row.FindSet() then
            repeat
                Buf := Row;
                Buf.Modify();
            until Row.Next() = 0;
    end;

    procedure SetName(var Buf: Record "G13 Row" {keyword})
    begin
        Buf.Name := 'X';
    end;

    procedure Store(var Buf: Record "G13 Row" {keyword})
    begin
        Buf.Insert();
    end;
}
"#;

/// The author's word for the parameter counts, as it does in the other detectors. Without the
/// keyword each still fires.
///
/// Breaks (2026-12-24), each back to `temp_state_suppresses` / `known_temp_suppresses`: d39, d40, d56
/// -> that detector's row; the two in `cross_rules::own_writes` -> `SetName` and `Store`.
#[test]
fn a_var_parameter_declared_temporary_is_taken_as_temporary() {
    use al_sem::engine::l5::cross_rules::{CrossRules, CrossRulesIndex};
    let mut wrong = Vec::new();
    for (keyword, fires) in [("temporary", 0), ("", 1)] {
        let files = [al("G13VarParam", &VAR_PARAM.replace("{keyword}", keyword))];
        for (detector, places) in [
            ("d39-record-left-dirty-across-chain", 1),
            ("d40-transitive-load-missing", 2),
            ("d56-clone-before-write-in-loop", 1),
        ] {
            let found = run_detector(detector, &files).len();
            if found != fires * places {
                wrong.push(format!("{detector}, `{keyword}`: {found}"));
            }
        }
        let model = assemble_and_resolve_inline_program_default(&files, APP_GUID);
        let index = CrossRulesIndex::new(&model);
        let rules = CrossRules::over(&model, &index);
        for name in ["SetName", "Store"] {
            let rows = &model.workspace.routines;
            let row = rows.iter().position(|r| r.name == name).expect(name);
            let writes = usize::from(rules.first_write(row).is_some());
            if writes != fires {
                wrong.push(format!("{name}, `{keyword}`: {writes}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `HandlePosted` fills a buffer; the table's insert subscriber exits for a temporary record, else runs
/// `{after}`. `{own}` is in `HandlePosted` itself, `{caller}` another caller of `Fill`.
const IDLE_EVENT: &str = r#"
table 50136 "G13 Line"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50136 "G13 Idle Event"
{
    [IntegrationEvent(false, false)]
    procedure OnPosted()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Idle Event", 'OnPosted', '', false, false)]
    local procedure HandlePosted()
    var
        TempLine: Record "G13 Line" temporary;
    begin
        Fill(TempLine);
        {own}
    end;

    local procedure Fill(var TempLine: Record "G13 Line" temporary)
    begin
        TempLine.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::"G13 Line", 'OnAfterInsertEvent', '', false, false)]
    local procedure HandleInsert(var Rec: Record "G13 Line"; RunTrigger: Boolean)
    begin
        {guard}
        {after}
    end;

    procedure RunUnread()
    var
        Id: Integer;
    begin
        Evaluate(Id, 'x');
        Codeunit.Run(Id);
    end;
    {caller}
}
"#;

/// d35 does not follow a table event whose subscriber exits first thing for a temporary record, when no
/// caller is seen to hand over a stored one (Microsoft's JournalErrorsMgt had 18 false findings).
///
/// Breaks (2026-12-24) in `table_event_runs_nothing`: always false -> the first row; no temporary
/// check -> the stored caller's rows; no exit check -> the no-guard rows. `gaps` empty in d35 -> the
/// own gap's rows. No route in d35 -> the last row.
#[test]
fn d35_does_not_follow_an_event_that_runs_nothing() {
    const EXIT: &str = "if Rec.IsTemporary() then exit;";
    const STORED: &str = "procedure Other() var Line: Record \"G13 Line\"; begin Fill(Line); end;";
    const COMMITS: &str = "procedure Commits() begin Commit(); end;";
    const OPEN: Option<&str> =
        Some("Commit may be reachable from event subscriber (incomplete call coverage)");
    const PROVEN: Option<&str> = Some("Commit reachable from event subscriber (via callee)");
    let title = |own: &str, guard: &str, after: &str, caller: &str| -> Option<String> {
        let src = IDLE_EVENT
            .replace("{own}", own)
            .replace("{guard}", guard)
            .replace("{after}", after)
            .replace("{caller}", caller);
        let found = run_detector("d35-commit-in-event-subscriber", &[al("G13Idle", &src)]);
        let mut of = found
            .iter()
            .filter(|f| f.root_cause.starts_with("HandlePosted "));
        let one = of.next().map(|f| f.title.to_string());
        assert!(of.next().is_none(), "one finding: {found:#?}");
        one
    };
    let (gap, commit) = ("RunUnread();", "Commit();");
    let mut wrong = Vec::new();
    for (own, guard, after, caller, want) in [
        ("", EXIT, gap, "", None),
        ("", EXIT, commit, "", None),
        (gap, EXIT, commit, "", OPEN),
        (gap, EXIT, "", "", OPEN),
        ("", EXIT, gap, STORED, OPEN),
        ("", EXIT, commit, STORED, PROVEN),
        ("", "", gap, "", OPEN),
        ("", "", commit, "", PROVEN),
        ("Commits();", EXIT, commit, COMMITS, PROVEN),
    ] {
        let got = title(own, guard, after, caller);
        if got.as_deref() != want {
            wrong.push(format!(
                "{own} | {guard} | {after} | {caller}: {got:?}, not {want:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The subscriber has to leave for a temporary record in every `#if` version of it: a build may have
/// the other one. Break (2026-12-24): `any` for `all` in `exits_for_a_temporary_record`.
#[test]
fn d35_follows_an_event_whose_subscriber_leaves_in_one_version_only() {
    const EXIT: &str = "if Rec.IsTemporary() then exit;";
    const SUBSCRIBER: &str = "    [EventSubscriber(ObjectType::Table,";
    const NEXT: &str = "    procedure RunUnread()";
    let found = |first: &str, second: &str| {
        let (head, rest) = IDLE_EVENT.split_once(SUBSCRIBER).unwrap();
        let (handler, tail) = rest.split_once(NEXT).unwrap();
        let version = |guard| format!("{SUBSCRIBER}{handler}").replace("{guard}", guard);
        let (first, second) = (version(first), version(second));
        let src = format!("{head}#if G13\n{first}#else\n{second}#endif\n{NEXT}{tail}")
            .replace("{own}", "")
            .replace("{after}", "Commit();")
            .replace("{caller}", "");
        run_detector("d35-commit-in-event-subscriber", &[al("G13Versions", &src)])
            .iter()
            .filter(|f| f.root_cause.starts_with("HandlePosted "))
            .count()
    };
    assert_eq!(found(EXIT, EXIT), 0, "both leave");
    assert_eq!(found(EXIT, ""), 1, "the second runs its Commit");
    assert_eq!(found("", EXIT), 1, "the first runs its Commit");
}

/// The same for a record that is known to be temporary: `HandleFill`'s, as its `local` event is raised
/// with a temporary one only. Break (2026-12-24): no known state in `table_event_runs_nothing`.
#[test]
fn d35_does_not_follow_an_idle_event_of_a_known_temporary_record() {
    let raised = |line: &str, buf: &str| {
        let more = r#"
    procedure Raise()
    var
        Line: Record "G13 Line" {line};
    begin
        OnFill(Line);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnFill(var Buf: Record "G13 Line")
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Idle Event", 'OnFill', '', false, false)]
    local procedure HandleFill(var Buf: Record "G13 Line" {buf})
    begin
        Buf.Insert();
    end;"#
            .replace("{line}", line)
            .replace("{buf}", buf);
        let src = IDLE_EVENT
            .replace("{own}", "")
            .replace("{guard}", "if Rec.IsTemporary() then exit;")
            .replace("{after}", "Commit();")
            .replace("{caller}", &more);
        run_detector("d35-commit-in-event-subscriber", &[al("G13Known", &src)])
            .iter()
            .filter(|f| f.root_cause.starts_with("HandleFill "))
            .count()
    };
    assert_eq!(raised("temporary", "temporary"), 0);
    assert_eq!(raised("temporary", ""), 0, "without the keyword");
    assert_eq!(raised("", ""), 1, "a stored record: the Commit runs");
}

/// `{keyword}` is on every parameter `Buf`; `{body}` is the row's own code.
const BUFFER: &str = r#"
table 50139 "G13 Buf Row"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}
table 50140 "G13 A"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}
table 50141 "G13 B"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}
codeunit 50142 "G13 Worker"
{
    trigger OnRun()
    begin
    end;
}
codeunit 50143 "G13 Buffer"
{
    {body}
}
"#;

/// The detectors that name or count the stored tables a routine writes leave a caller's buffer out: a
/// parameter declared `temporary` that no caller is seen to hand a stored record. Without the keyword
/// each names the table (the control). The last rows are d43's alone, one per condition.
///
/// Breaks (2026-12-24): `fills_only` always empty -> d43, d44 and d45; `Handed::Buffer` never given ->
/// d8, d9 and d50; no buffers in `sibling_pending` -> d50's sibling; no `NOT_THROUGH_PARAMETER` check
/// -> `writes its own too`; no table is `stored` in `filled_buffers` -> `a second parameter`;
/// `reads_only` always empty -> `a buffer read`; `fact_other`'s buffer never seen -> `a missing table`.
/// Break to run: `RunCleanCones::of` as before (`add_cone`, no `in_buffer`) -> the `beside a run` rows.
#[test]
fn no_detector_counts_a_write_into_the_callers_buffer() {
    const RAISES: &str = r#"
    procedure Collect(var Buf: Record "G13 Buf Row" {keyword})
    begin
        OnCollect(Buf);
    end;

    [IntegrationEvent(false, false)]
    procedure OnCollect(var Buf: Record "G13 Buf Row" {keyword})
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnCollect', '', false, false)]
    local procedure FirstFills(var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf.Insert();
    end;
"#;
    const SECOND: &str = r#"
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnCollect', '', false, false)]
    local procedure SecondFills(var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf.Insert();
    end;
"#;
    const RUNS: &str = r#"
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnCollect', '', false, false)]
    local procedure SecondRuns()
    begin
        if Codeunit.Run(Codeunit::"G13 Worker") then;
    end;
"#;
    const COMMITS: &str = r#"
    procedure PostIt(var Buf: Record "G13 Buf Row" {keyword})
    var
        A: Record "G13 A";
        B: Record "G13 B";
    begin
        A.Insert();
        B.Insert();
        Buf.Insert();
        Finish();
    end;

    local procedure Finish()
    begin
        Commit();
    end;
"#;
    const CHECKED_RUN: &str = r#"
    procedure Drain(var Buf: Record "G13 Buf Row" {keyword})
    begin
        Fill(Buf);
        if Codeunit.Run(Codeunit::"G13 Worker") then;
    end;

    local procedure Fill(var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf.Insert();
    end;
"#;
    // The run stores rows of the table too, so what `Second` writes in all is not only the buffer.
    const RUN_BESIDE_BUFFER: &str = r#"
    trigger OnRun()
    var
        Stored: Record "G13 Buf Row";
    begin
        Stored.Insert();
    end;

    procedure Go()
    var
        A: Record "G13 A";
        Buf: Record "G13 Buf Row" {keyword};
    begin
        if A.FindSet() then
            repeat
                First(Buf);
                Second(Buf);
            until A.Next() = 0;
    end;

    local procedure First(var Buf: Record "G13 Buf Row" {keyword})
    begin
        if not Codeunit.Run(Codeunit::"G13 Buffer") then
            Fill(Buf);
    end;

    local procedure Second(var Buf: Record "G13 Buf Row" {keyword})
    begin
        if not Codeunit.Run(Codeunit::"G13 Buffer") then
            Fill(Buf);
    end;

    local procedure Fill(var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf.Insert();
    end;
"#;
    const COPIES: &str = r#"
    procedure Drain(var Buf: Record "G13 Buf Row" {keyword})
    var
        Stored: Record "G13 Buf Row";
    begin
        CopyRow(Stored, Buf);
        if Codeunit.Run(Codeunit::"G13 Worker") then;
    end;

    local procedure CopyRow(var Source: Record "G13 Buf Row"; var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf := Source;
        Buf.Insert();
    end;

    local procedure CopyBack(var Buf: Record "G13 Buf Row" {keyword}; var Target: Record "G13 Buf Row")
    begin
        if Buf.FindFirst() then;
        Target.Insert();
    end;
"#;
    const READS: &str = r#"
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnCollect', '', false, false)]
    local procedure SecondReads(var Buf: Record "G13 Buf Row" {keyword})
    begin
        if Buf.FindFirst() then;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnCollect', '', false, false)]
    local procedure ThirdStores()
    var
        Stored: Record "G13 Buf Row";
    begin
        Stored.Insert();
    end;
"#;
    const MISSING: &str = r#"
    procedure Drain(var Buf: Record "G13 Buf Row Missing" {keyword})
    begin
        Buf.Insert();
        if Codeunit.Run(Codeunit::"G13 Worker") then;
    end;
"#;
    // The same through a call. `Gone` is a stored record of the same missing table.
    const MISSING_CALLED: &str = r#"
    procedure Drain(var Buf: Record "G13 Buf Row Missing" {keyword})
    var
        Gone: Record "G13 Buf Row Missing";
    begin
        Fill(Buf);
        if Codeunit.Run(Codeunit::"G13 Worker") then;
    end;

    local procedure Fill(var Buf: Record "G13 Buf Row Missing" {keyword})
    begin
        Buf.Insert();
    end;

    local procedure FillAndRef(var Buf: Record "G13 Buf Row Missing" {keyword})
    var
        Any: RecordRef;
    begin
        Buf.Insert();
        Any.Insert();
    end;

    local procedure FillBoth(var Buf: Record "G13 Buf Row Missing" {keyword}; var Other: Record "G13 Buf Row Missing")
    begin
        Buf.Insert();
        Other.Insert();
    end;
"#;
    const MISSING_SIBLING: &str = r#"
    procedure Collect(var Buf: Record "G13 Buf Row Missing" {keyword})
    begin
        OnCollect(Buf);
    end;

    [IntegrationEvent(false, false)]
    procedure OnCollect(var Buf: Record "G13 Buf Row Missing" {keyword})
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnCollect', '', false, false)]
    local procedure FirstFills(var Buf: Record "G13 Buf Row Missing" {keyword})
    begin
        Buf.Insert();
    end;
"#;
    // Got from two records, `Any` names no table.
    const TWO_IN_ONE_REF: &str = r#"
    procedure Drain(var Buf: Record "G13 A" {keyword})
    var
        Stored: Record "G13 B";
    begin
        FillBoth(Buf, Stored);
        if Codeunit.Run(Codeunit::"G13 Worker") then;
    end;

    local procedure FillBoth(var Buf: Record "G13 A" {keyword}; var Other: Record "G13 B" {keyword})
    var
        Any: RecordRef;
    begin
        Any.GetTable(Buf);
        Any.Insert();
        Any.GetTable(Other);
        Any.Insert();
    end;
"#;
    // `CopyLinks` writes the Record Link table, whatever table its record is of.
    const LINKS: &str = r#"
    procedure Collect(var Buf: Record "G13 Buf Row" {keyword})
    var
        Stored: Record "G13 A";
    begin
        OnCollect(Buf, Stored);
    end;

    [IntegrationEvent(false, false)]
    procedure OnCollect(var Buf: Record "G13 Buf Row" {keyword}; var Target: Record "G13 A")
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnCollect', '', false, false)]
    local procedure Links(var Buf: Record "G13 Buf Row" {keyword}; var Target: Record "G13 A")
    var
        Source: Record "G13 A";
    begin
        Target.CopyLinks(Source);
    end;
"#;
    const HANDLED: &str = r#"
    procedure Work(var Buf: Record "G13 Buf Row" {keyword})
    var
        Stored: Record "G13 Buf Row";
        IsHandled: Boolean;
    begin
        OnBeforeWork(IsHandled);
        if IsHandled then
            exit;
        {write}
    end;

    [IntegrationEvent(false, false)]
    local procedure OnBeforeWork(var IsHandled: Boolean)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"G13 Buffer", 'OnBeforeWork', '', false, false)]
    local procedure Skip(var IsHandled: Boolean)
    begin
        IsHandled := true;
    end;

    local procedure Fill(var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf.Insert();
    end;

    local procedure FillBoth(var Buf: Record "G13 Buf Row" {keyword}; var Other: Record "G13 Buf Row")
    begin
        Buf.Insert();
        Other.Insert();
    end;

    local procedure CopyRow(var Source: Record "G13 Buf Row"; var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf := Source;
        Buf.Insert();
    end;

    local procedure FillAndStore(var Buf: Record "G13 Buf Row" {keyword})
    var
        Stored: Record "G13 Buf Row";
    begin
        Buf.Insert();
        Stored.Insert();
    end;

    local procedure FillStored(var Buf: Record "G13 Buf Row" {keyword})
    begin
        Buf.Insert();
    end;

    procedure HandsAStoredOne()
    var
        Stored: Record "G13 Buf Row";
    begin
        FillStored(Stored);
    end;
"#;
    let names_it = |detector: &str, keyword: &str, body: &str| {
        let src = BUFFER.replace("{body}", body).replace("{keyword}", keyword);
        run_detector(detector, &[al("G13Buffer", &src)])
            .iter()
            .any(|f| {
                let text = format!("{f:?}");
                [
                    "50139",
                    "G13 Buf Row",
                    "a table that does not resolve",
                    // d50 names a sibling whose writes name no table by itself.
                    "subscriber FirstFills of event",
                    "2000000068",
                ]
                .iter()
                .any(|t| text.contains(t))
            })
    };
    let (d43, d44) = (
        "d43-event-ishandled-skip",
        "d44-event-multi-subscriber-overlap",
    );
    let (d45, d50) = (
        "d45-event-transitive-table-exposure",
        "d50-checked-run-implicit-commit",
    );
    let handled = |write: &str| HANDLED.replace("{write}", write);
    let mut wrong = Vec::new();
    for (what, detector, body, with_keyword) in [
        ("overlap", d44, format!("{RAISES}{SECOND}"), false),
        ("exposure", d45, RAISES.to_string(), false),
        (
            "posting",
            "d8-commit-in-transaction",
            COMMITS.to_string(),
            false,
        ),
        (
            "span",
            "d9-transaction-span-summary",
            COMMITS.to_string(),
            false,
        ),
        (
            "posting, an array",
            "d8-commit-in-transaction",
            COMMITS
                .replace("Buf: Record", "Buf: array[2] of Record")
                .replace("Buf.Insert", "Buf[1].Insert"),
            false,
        ),
        ("a checked run", d50, CHECKED_RUN.to_string(), false),
        (
            "beside a run that stores",
            d50,
            RUN_BESIDE_BUFFER.to_string(),
            false,
        ),
        (
            "beside a run that stores, its own",
            d50,
            RUN_BESIDE_BUFFER.replace("Fill(Buf);", "Buf.Insert();"),
            false,
        ),
        (
            "beside a run, a missing table",
            d50,
            RUN_BESIDE_BUFFER.replace("Buf Row", "Buf Row Missing"),
            false,
        ),
        (
            "beside a run, a missing table, its own",
            d50,
            RUN_BESIDE_BUFFER
                .replace("Buf Row", "Buf Row Missing")
                .replace("Fill(Buf);", "Buf.Insert();"),
            false,
        ),
        ("its sibling", d50, format!("{RAISES}{RUNS}"), false),
        ("skipped, a call", d43, handled("Fill(Buf);"), false),
        ("skipped, its own", d43, handled("Buf.Insert();"), false),
        (
            "writes its own too",
            d43,
            handled("FillAndStore(Buf);"),
            true,
        ),
        (
            "a second parameter",
            d43,
            handled("FillBoth(Buf, Stored);"),
            true,
        ),
        (
            "a stored source",
            d43,
            handled("CopyRow(Stored, Buf);"),
            false,
        ),
        ("a stored source", d50, COPIES.to_string(), false),
        (
            "a stored target",
            d50,
            COPIES.replace("CopyRow(Stored, Buf);", "CopyBack(Buf, Stored);"),
            true,
        ),
        ("a buffer read", d44, format!("{RAISES}{READS}"), false),
        ("a missing table", d50, MISSING.to_string(), false),
        (
            "a missing table, called",
            d50,
            MISSING_CALLED.to_string(),
            false,
        ),
        (
            "a missing table, its sibling",
            d50,
            format!("{MISSING_SIBLING}{RUNS}"),
            false,
        ),
        (
            "a missing table and a RecordRef",
            d50,
            MISSING_CALLED.replace(" Fill(Buf);", " FillAndRef(Buf);"),
            true,
        ),
        (
            "a missing table, stored too",
            d50,
            MISSING_CALLED.replace(" Fill(Buf);", " FillBoth(Buf, Gone);"),
            true,
        ),
        (
            "two in one RecordRef",
            d50,
            TWO_IN_ONE_REF.to_string(),
            true,
        ),
        ("links on a stored record", d45, LINKS.to_string(), true),
        ("a stored caller", d43, handled("FillStored(Buf);"), true),
    ] {
        for (keyword, want) in [("temporary", with_keyword), ("", true)] {
            if names_it(detector, keyword, &body) != want {
                wrong.push(format!("{what}, `{keyword}`: not {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-1227: what only some `#if` build decides is no finding. A record that is temporary at the caller
/// stays so for d39 and d40 when the called procedure may take a copy of it, and a subscriber that may
/// leave first thing for a temporary record counts as leaving for d1.
#[test]
fn what_an_if_leaves_open_is_no_finding() {
    let copied =
        "\n#if not X\nvar Row: Record \"G13 Open\"\n#else\nRow: Record \"G13 Open\"\n#endif\n";
    let program = |record: &str, list: &str, tail: &str, guard: &str| {
        format!(
            r#"
table 50136 "G13 Open"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} field(2; Name; Text[100]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}
table 50137 "G13 Open Log" {{ fields {{ field(1; K; Integer) {{ }} }} keys {{ key(PK; K) {{ }} }} }}
codeunit 50136 "G13 Opened"
{{
    procedure Dirty() var R: Record "G13 Open"{record}; begin Name({list_arg}); end;
    procedure Unread(): Text var R: Record "G13 Open"{record}; begin exit(Show({list_arg})); end;
    procedure Loop() var R: Record "G13 Open"{record}; I: Integer; begin for I := 1 to 9 do R.Insert(); end;
    procedure Name({list}) begin Row.Validate(Name, 'X'); end;
    procedure Show({list}): Text begin exit(Row.Name); end;
    [EventSubscriber(ObjectType::Table, Database::"G13 Open", 'OnAfterInsertEvent', '', false, false)]
    local procedure Hears(var Rec: Record "G13 Open"{tail}) var L: Record "G13 Open Log"; begin {guard} L.Insert(); end;
}}
"#,
            list_arg = "R"
        )
    };
    let plain = "var Row: Record \"G13 Open\"";
    let leaves = "if Rec.IsTemporary() then exit;";
    let varies = "\n#if X\n; RunTrigger: Boolean\n#endif\n";
    let (d1, d39, d40) = (
        "d1-db-op-in-loop",
        "d39-record-left-dirty-across-chain",
        "d40-transitive-load-missing",
    );
    // The table's own `IsTemporary` asks something else: the write in the subscriber still counts.
    let own = program(" temporary", plain, "", leaves).replacen(
        "keys { key(PK; \"No.\") { } }",
        "keys { key(PK; \"No.\") { } } procedure IsTemporary(): Boolean begin exit(false); end;",
        1,
    );
    assert!(own.contains("procedure IsTemporary"));
    // Passed on by a procedure whose callers may hand it either: that call is not decided.
    let passed = |list| {
        let src = program("", list, "", "");
        let direct = "begin exit(Show(R)); end;";
        assert_eq!(src.matches(direct).count(), 1);
        // It hands over a stored record itself, so d40 names it either way.
        let dirty = "procedure Dirty() var R: Record \"G13 Open\"; begin Name(R); end;";
        assert_eq!(src.matches(dirty).count(), 1);
        src.replace(dirty, "").replace(direct, "begin exit(Passed(R)); end; procedure Passed(var P: Record \"G13 Open\"): Text begin exit(Show(P)); end;")
    };
    let mut wrong = Vec::new();
    for (what, detector, src, want) in [
        ("passed on", d40, passed(plain), true),
        ("passed on, copied", d40, passed(copied), false),
        ("own name", d1, own, true),
        (
            "temporary",
            d39,
            program(" temporary", copied, "", ""),
            false,
        ),
        (
            "temporary",
            d40,
            program(" temporary", copied, "", ""),
            false,
        ),
        ("stored", d39, program("", copied, "", ""), true),
        ("stored", d40, program("", copied, "", ""), true),
        ("no guard", d1, program(" temporary", plain, "", ""), true),
        (
            "leaves",
            d1,
            program(" temporary", plain, "", leaves),
            false,
        ),
        (
            "may leave",
            d1,
            program(" temporary", plain, varies, leaves),
            false,
        ),
    ] {
        if run_detector(detector, &[al("G13Open", &src)]).is_empty() == want {
            wrong.push(format!("{detector}, {what}: not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
