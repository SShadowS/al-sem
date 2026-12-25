//! Task 10 (temp-state-tracking, Component 3 / RV-6): d1 consumes the PATH-RESOLVED
//! temp state + the worst-severity merge-tie with a dual-verdict note.
//!
//! These drive the REAL d1 detector over inline AL workspaces (via
//! `assemble_and_resolve_inline_program_default` + `run_detectors`) and inspect the emitted
//! findings. The unit-level edge-kind allowlist guard (case c) lives in
//! `tests/temp_state_path.rs` (`edge_kind_guard_dynamic_hop_resolves_unknown`);
//! these cover the end-to-end detector behaviour:
//!   (a) mixed callers — per-path severity then worst-severity merge-tie + dual note;
//!   (b) PD resolves to temporary on a pure temp-caller path: no finding (ENG-754);
//!   (d) a non-PD terminal already Known(true): no finding;
//!   (e) what keeps the finding beside a temporary path.

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-0000000d1abc";

/// Run d1 in isolation over an inline workspace and return its finding of each operation, which the
/// loops' findings stand for (ENG-1024), with d1's own severity (a report shows at most `medium`).
fn run_d1(files: &[(String, String)]) -> Vec<Finding> {
    let resolved = assemble_and_resolve_inline_program_default(files, APP_GUID);
    let d1: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d1-db-op-in-loop")
        .collect();
    assert_eq!(d1.len(), 1, "d1 detector must be registered exactly once");
    let run = run_detectors(&resolved, &d1);
    let index = run.d1_cohort_index.as_ref().expect("d1's index");
    let operations = index.loops.values().flat_map(|l| &l.operations);
    operations.map(|o| o.finding.clone()).collect()
}

fn al(name: &str, body: &str) -> (String, String) {
    (format!("src/{name}.al"), body.to_string())
}

// --- (a) mixed callers: per-path severity then worst-severity merge-tie ------

/// Helper `H(var Cust)` does `Cust.Modify()` → terminal op temp_state = PD(0).
/// Caller A loops calling `H(TempCust)` (a TEMPORARY local) → that path resolves
/// Known(true) → info/temporary. Caller B loops calling `H(PhysCust)` (a PHYSICAL
/// local) → that path resolves Known(false) → high/physical. Both paths share the
/// SAME terminal op so the terminal-centric assembly collapses them to ONE
/// finding with one `LoopContext` per caller loop. The WINNER (the physical
/// route — higher verdict quality) drives severity (worst = high) and the note;
/// BOTH verdicts are surfaced structurally across `contexts[]` (the redesign
/// replaced the old dual-verdict prose note — verdicts now live in the contexts).
#[test]
fn mixed_callers_worst_severity_and_context_verdicts() {
    let src = r#"
table 50111 "MT Cust"
{
    fields { field(1; "No."; Code[20]) { } field(2; Name; Text[100]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50111 "MT D1 Mixed"
{
    procedure ModifyHelper(var Cust: Record "MT Cust")
    begin
        Cust.Modify();
    end;

    procedure CallerTemp()
    var TempCust: Record "MT Cust" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            ModifyHelper(TempCust);
    end;

    procedure CallerPhysical()
    var PhysCust: Record "MT Cust"; i: Integer;
    begin
        for i := 1 to 10 do
            ModifyHelper(PhysCust);
    end;
}
"#;
    let findings = run_d1(&[al("MTD1Mixed", src)]);

    // The two paths collapse to ONE finding on the shared terminal Modify.
    assert_eq!(
        findings.len(),
        1,
        "the two callers' paths must merge to one finding. findings: {:#?}",
        findings
            .iter()
            .map(|f| (&f.id, &f.severity, &f.root_cause))
            .collect::<Vec<_>>()
    );
    let f = &findings[0];

    // Worst severity wins: the physical path fires at "high" (Modify-in-loop), the
    // temp path would be "info". The winner (physical) drives the finding severity.
    assert_eq!(
        f.severity, "high",
        "worst severity must win (physical 'high' over temp 'info'). rootCause: {}",
        f.root_cause
    );

    // Both callers' verdicts are surfaced per VERDICT CLASS in cohortContexts[]
    // (the C6 cutover: one cohort per class, winner first — the two single-caller
    // loops fall into distinct physical/temporary classes).
    let ccs = f
        .cohort_contexts
        .as_ref()
        .expect("d1 findings carry cohort_contexts");
    assert_eq!(
        ccs.len(),
        2,
        "one cohort per verdict class. cohortContexts: {ccs:#?}"
    );
    // The winner (cohortContexts[0]) is the physical route (higher verdict quality).
    assert_eq!(
        ccs[0].verdict, "physical",
        "the physical route wins on verdict quality. cohortContexts: {ccs:#?}"
    );
    let verdicts: std::collections::BTreeSet<&str> =
        ccs.iter().map(|c| c.verdict.as_str()).collect();
    assert_eq!(
        verdicts,
        ["physical", "temporary"].into_iter().collect(),
        "both verdicts surfaced across cohorts. cohortContexts: {ccs:#?}"
    );
    // The winner is physical, so NO temp note on the rootCause; and the deleted
    // dual-verdict prose note must not reappear.
    assert!(
        !f.root_cause.contains("temp state varies by caller"),
        "the dual-verdict prose note is gone (verdicts live in contexts). rootCause: {}",
        f.root_cause
    );
    assert!(
        !f.root_cause.contains("temporary record"),
        "a physical winner carries no temporary note. rootCause: {}",
        f.root_cause
    );
}

// --- (b) PD resolves to temporary on a pure temp-caller path -----------------

/// Single caller passing a TEMPORARY local to `H(var Cust)` whose `Cust.Modify()` is
/// PD(0). The one path resolves Known(true) → no finding, though the op's own state is
/// undecided.
#[test]
fn pd_gives_no_finding_on_a_temp_caller_path() {
    let src = r#"
table 50112 "PT Cust"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50112 "PT D1 TempOnly"
{
    procedure ModifyHelper(var Cust: Record "PT Cust")
    begin
        Cust.Modify();
    end;

    procedure OnlyCaller()
    var TempCust: Record "PT Cust" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            ModifyHelper(TempCust);
    end;
}
"#;
    let findings = run_d1(&[al("PTD1TempOnly", src)]);
    assert!(findings.is_empty(), "{findings:#?}");
}

// --- (d) non-PD terminal already Known(true) ----------------------------------

/// A DIRECT in-loop temp op (a temporary LOCAL var, op temp_state already
/// Known(true), no caller hop) resolves Known(true) with NO stepping.
#[test]
fn direct_known_temp_gives_no_finding() {
    let src = r#"
table 50113 "DT Cust"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50113 "DT D1 Direct"
{
    procedure DirectTemp()
    var TempCust: Record "DT Cust" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            TempCust.Modify();
    end;
}
"#;
    let findings = run_d1(&[al("DTD1Direct", src)]);
    assert!(findings.is_empty(), "{findings:#?}");
}

// --- (e) ENG-754: one path that is not proven temporary keeps the finding -----

/// The helper's caller is out of sight (a public procedure's own parameter), so beside the
/// temporary caller there is an undecided one.
#[test]
fn an_uncertain_path_beside_a_temporary_one_keeps_the_finding() {
    let src = r#"
table 50114 "UT Cust"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50114 "UT D1 Mixed"
{
    procedure ModifyHelper(var Cust: Record "UT Cust")
    begin
        Cust.Modify();
    end;

    procedure CallerTemp()
    var TempCust: Record "UT Cust" temporary; i: Integer;
    begin
        for i := 1 to 10 do
            ModifyHelper(TempCust);
    end;

    procedure CallerUnknown(var Cust: Record "UT Cust")
    var i: Integer;
    begin
        for i := 1 to 10 do
            ModifyHelper(Cust);
    end;
}
"#;
    let findings = run_d1(&[al("UTD1Mixed", src)]);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].severity, "high");
    let verdicts: Vec<&str> = findings[0]
        .cohort_contexts
        .iter()
        .flatten()
        .map(|c| c.verdict.as_str())
        .collect();
    assert_eq!(verdicts, ["uncertain", "temporary"]);
}

/// The insert into the temporary record costs nothing, but its trigger writes a physical table
/// once per iteration: that write is reported, beside the insert's own info finding.
#[test]
fn a_temporary_records_trigger_that_writes_a_physical_table_is_reported() {
    let src = r#"
table 50115 "TT Log"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

table 50116 "TT Buffer"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }

    trigger OnInsert()
    var Log: Record "TT Log";
    begin
        Log.Insert();
    end;
}

codeunit 50116 "TT D1 Trigger"
{
    procedure Fill()
    var i: Integer;
    begin
        for i := 1 to 10 do
            Add();
    end;

    local procedure Add()
    var TempBuffer: Record "TT Buffer" temporary;
    begin
        TempBuffer.Insert(true);
    end;
}
"#;
    let findings = run_d1(&[al("TTD1Trigger", src)]);
    let mut got: Vec<(&str, bool)> = findings
        .iter()
        .map(|f| (f.severity.as_str(), f.root_cause.contains("TT Log")))
        .collect();
    got.sort_unstable();
    assert_eq!(got, [("high", true), ("info", false)], "{findings:#?}");
}

/// Why each finding on a temporary record is kept: its note. They are all `info`, but for a `var`
/// parameter to which a caller does pass a physical record: `high`, as without the keyword (ENG-1026), and
/// without a note when every caller does (ENG-1073).
fn kept_because(findings: &[Finding]) -> Vec<&'static str> {
    let note = |f: &Finding| {
        if f.severity == "high" && !f.root_cause.contains("temp") {
            return ALL_PHYSICAL;
        }
        if f.root_cause.contains(&format!("({PHYSICAL})")) {
            assert_eq!(f.severity, "high", "{f:#?}");
            return PHYSICAL;
        }
        assert_eq!(f.severity, "info", "{f:#?}");
        [RUNS_CODE, COMPUTES, KEYWORD, UNNAMED]
            .into_iter()
            .find(|n| f.root_cause.contains(&format!(", but {n})")))
            .unwrap_or("no note")
    };
    findings.iter().map(note).collect()
}

const RUNS_CODE: &str = "its trigger or a subscriber may use a physical table";
const COMPUTES: &str = "FlowField calculation queries the flow targets";
const KEYWORD: &str = "it may come from a caller that passes a physical one";
const UNNAMED: &str = "al-sem cannot tell what makes it temporary";
const PHYSICAL: &str = "temp state uncertain";
const ALL_PHYSICAL: &str = "every caller passes a physical record";

/// Why d1 keeps its findings for `for i := 1 to 10 do {op}` on a temporary `TC Buffer`, whose
/// `OnInsert` runs `on_insert`; `more` is further objects. No finding: the empty list.
fn direct_op(op: &str, on_insert: &str, more: &str) -> Vec<&'static str> {
    kept_because(&direct_findings(op, on_insert, more))
}

fn direct_findings(op: &str, on_insert: &str, more: &str) -> Vec<Finding> {
    let src = format!(
        r#"
table 50117 "TC Log"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}

table 50118 "TC Buffer"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}

    trigger OnInsert()
    var
        Log: Record "TC Log";
        TempLog: Record "TC Log" temporary;
    begin
        {on_insert}
    end;
}}

codeunit 50118 "TC D1 Direct"
{{
    procedure Fill()
    var
        TempBuffer: Record "TC Buffer" temporary;
        TempElsewhere: Record "TC Not Loaded" temporary;
        Stored: Record "TC Buffer";
        i: Integer;
    begin
        for i := 1 to 10 do
            {op}
    end;

    local procedure Put(var TempR: Record "TC Buffer" temporary)
    begin
        TempR.Insert();
    end;
}}
{more}"#
    );
    run_d1(&[al("TCD1Direct", &src)])
}

/// d1 does not start from an operation's trigger (ENG-350), so an operation directly in the loop
/// keeps its info finding when the code it runs reaches a physical table, or may.
#[test]
fn a_temporary_operation_that_runs_physical_code_keeps_its_finding() {
    let subscriber = |body: &str| {
        format!(
            r#"
codeunit 50119 "TC Subscriber"
{{
    [EventSubscriber(ObjectType::Table, Database::"TC Buffer", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnAfterInsert(var Rec: Record "TC Buffer")
    var
        Log: Record "TC Log";
        TempLog: Record "TC Log" temporary;
    begin
        {body}
    end;
}}
"#
        )
    };
    let kept = [RUNS_CODE];
    let none: [&str; 0] = [];
    let insert = "TempBuffer.Insert(true);";
    assert_eq!(direct_op(insert, "Log.Insert();", ""), kept, "physical");
    assert_eq!(
        direct_op(insert, "TempLog.Insert();", ""),
        none,
        "temporary"
    );
    assert_eq!(direct_op(insert, "", ""), none, "no database work");
    assert_eq!(
        direct_op("TempBuffer.Insert(false);", "Log.Insert();", ""),
        none,
        "the trigger does not run"
    );
    assert_eq!(
        direct_op("TempElsewhere.Insert(true);", "", ""),
        kept,
        "the table's code is not loaded"
    );
    // A table event runs whatever the RunTrigger.
    assert_eq!(
        direct_op("TempBuffer.Insert();", "", &subscriber("Log.Insert();")),
        kept,
        "a subscriber that writes a physical table"
    );
    assert_eq!(
        direct_op("TempBuffer.Insert();", "", &subscriber("TempLog.Insert();")),
        none,
        "a subscriber that writes a temporary record"
    );
    // ENG-1026: it does nothing for a temporary record, also where the callers make the record one.
    // `exits` of `table_event_guard` holds the shapes; here one of each side.
    let guard = "if Rec.IsTemporary() then exit;";
    let write = "Log.Insert();";
    for op in ["TempBuffer.Insert();", "Put(TempBuffer);"] {
        for (body, want) in [
            (format!("{guard} {write}"), &none[..]),
            (format!("{write} {guard}"), &kept),
            (format!("if Log.FindFirst() then; {guard} {write}"), &kept),
            (
                format!("if Rec.IsTemporary() and (Rec.\"No.\" = '') then exit; {write}"),
                &kept,
            ),
            (
                format!("if TempLog.IsTemporary() then exit; {write}"),
                &kept,
            ),
        ] {
            let got = direct_op(op, "", &subscriber(&body));
            assert_eq!(got, want, "{op} {body}");
        }
    }
    // Every `#if` arm has to exit (break: `any` for `all` in `exits_for_a_temporary_record`).
    let (exits, writes) = (subscriber(&format!("{guard} {write}")), subscriber(write));
    for (first, second) in [(&exits, &writes), (&writes, &exits)] {
        let arms = format!("#if ARM\n{first}\n#else\n{second}\n#endif\n");
        let got = direct_op("TempBuffer.Insert();", "", &arms);
        assert_eq!(got, kept, "{arms}");
    }
    // A stored record on one path: the operation stays, whatever the subscriber does.
    let both = "begin Put(TempBuffer); Put(Stored); end;";
    let found = direct_findings(both, "", &subscriber(&format!("{guard} {write}")));
    let severities: Vec<&str> = found.iter().map(|f| f.severity.as_str()).collect();
    assert_eq!(severities, ["high"], "{found:#?}");
    // The parentheses make the attribute unreadable: it may be for this table's event.
    let unreadable = subscriber("").replace("Database::\"TC Buffer\"", "(Database::\"TC Buffer\")");
    assert_eq!(
        direct_op("TempBuffer.Insert();", "", &unreadable),
        kept,
        "a subscriber the engine cannot read"
    );
    assert_eq!(
        direct_op("TempBuffer.Modify();", "", &unreadable),
        none,
        "it is for an insert"
    );
}

/// ENG-593's lost code: an attribute that never closes makes the parser drop the routine after it.
#[test]
fn a_temporary_operation_that_may_run_lost_code_keeps_its_finding() {
    let lost = |head: &str, attribute: &str, routine: &str| {
        let text = format!(
            "{head}    [{attribute}(\n#if OLD\n    false, false\n#else\n    true, false\n#endif\n{routine}}}\n"
        );
        let file = al_syntax::parse(&text);
        assert!(file.recovery.is_some(), "no recovery:\n{text}");
        assert!(file.objects.iter().all(|o| o.routines.is_empty()), "{text}");
        text
    };
    let of = |op: &str, broken: &str| {
        let src = format!(
            r#"
table 50120 "LC Buffer"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}

codeunit 50120 "LC D1"
{{
    procedure Fill()
    var
        TempBuffer: Record "LC Buffer" temporary;
        TempLost: Record "LC Lost" temporary;
        i: Integer;
    begin
        for i := 1 to 10 do
            {op}
    end;
}}
"#
        );
        kept_because(&run_d1(&[al("LCD1", &src), al("LCLost", broken)]))
    };
    let table = "table 50121 \"LC Lost\"\n{\n    fields { field(1; A; Integer) { } }\n    keys { key(PK; A) { } }\n";
    let trigger = "    trigger OnInsert() begin end;\n";
    let lost_trigger = lost(table, "IntegrationEvent", trigger);
    let whole = format!("{table}{trigger}}}\n");
    let kept = [RUNS_CODE];
    let none: [&str; 0] = [];
    assert_eq!(
        of("TempLost.Insert(true);", &lost_trigger),
        kept,
        "its table lost a trigger"
    );
    assert_eq!(of("TempLost.Insert(true);", &whole), none, "nothing lost");
    assert_eq!(
        of("TempBuffer.Insert(true);", &lost_trigger),
        none,
        "another table"
    );
    // A lost subscriber may be for any event; a read raises none.
    let subscriber = lost(
        "codeunit 50122 \"LC Sub\"\n{\n",
        "EventSubscriber",
        "    local procedure Op() begin end;\n",
    );
    assert_eq!(
        of("TempBuffer.Insert();", &subscriber),
        kept,
        "any subscriber"
    );
    assert_eq!(
        of("if TempBuffer.FindFirst() then;", &subscriber),
        none,
        "a read runs no code"
    );
}

/// A FlowField is computed from its own table, whatever the record it is on: reading one through
/// `SetAutoCalcFields`, or under a filter on it, queries that table in every iteration.
#[test]
fn a_temporary_read_that_computes_a_physical_flow_field_keeps_its_finding() {
    let of = |setup: &str, op: &str| {
        let src = format!(
            r#"
table 50123 "FF Entry"
{{
    fields {{ field(1; "Entry No."; Integer) {{ }} field(2; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "Entry No.") {{ }} }}
}}

table 50124 "FF Memory Entry"
{{
    TableType = Temporary;
    fields {{ field(1; "Entry No."; Integer) {{ }} field(2; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "Entry No.") {{ }} }}
}}

table 50125 "FF Host"
{{
    fields
    {{
        field(1; "No."; Code[20]) {{ }}
        field(2; Name; Text[50]) {{ }}
        field(3; Entries; Integer) {{ FieldClass = FlowField; CalcFormula = count("FF Entry" where("No." = field("No."))); }}
        field(4; "Memory Entries"; Integer) {{ FieldClass = FlowField; CalcFormula = count("FF Memory Entry" where("No." = field("No."))); }}
    }}
    keys {{ key(PK; "No.") {{ }} }}
}}

codeunit 50125 "FF D1"
{{
    procedure Read()
    var
        TempHost: Record "FF Host" temporary;
        TempOther: Record "FF Host" temporary;
        TempUnknown: Record "FF Not Loaded" temporary;
        i: Integer;
    begin
        {setup}
        for i := 1 to 10 do
            {op}
    end;
}}
"#
        );
        kept_because(&run_d1(&[al("FFD1", &src)]))
    };
    let get = "if TempHost.Get('') then;";
    let find = "if TempHost.FindSet() then;";
    let count = "if TempHost.IsEmpty() then;";
    let kept = [COMPUTES];
    let none: [&str; 0] = [];
    for (setup, op, want) in [
        ("TempHost.SetAutoCalcFields(Entries);", get, &kept[..]),
        ("TempHost.SetAutoCalcFields(Entries);", find, &kept),
        (
            "TempHost.SetAutoCalcFields(\"Memory Entries\");",
            get,
            &none,
        ),
        ("TempOther.SetAutoCalcFields(Entries);", get, &none),
        ("", get, &none),
        // Counting rows computes no field unless a filter needs it.
        ("TempHost.SetAutoCalcFields(Entries);", count, &none),
        ("TempHost.SetFilter(Entries, '>0');", find, &kept),
        ("TempHost.SetRange(Entries, 1);", count, &kept),
        ("TempHost.SetFilter(\"Memory Entries\", '>0');", find, &none),
        ("TempHost.SetFilter(Name, 'A*');", find, &none),
        ("TempOther.SetFilter(Entries, '>0');", find, &none),
        // `Get` reads by the primary key, whatever the filters.
        ("TempHost.SetFilter(Entries, '>0');", get, &none),
        // The fields of a table that is not loaded are not known.
        (
            "TempUnknown.SetAutoCalcFields(Entries);",
            "if TempUnknown.Get('') then;",
            &kept,
        ),
        ("", "if TempUnknown.Get('') then;", &none),
    ] {
        assert_eq!(of(setup, op), want, "{setup} {op}");
    }
}

/// alc lets a caller pass a physical record to a `var ... temporary` parameter, so the callers decide,
/// not the keyword.
#[test]
fn a_temporary_keyword_on_a_var_parameter_is_as_good_as_its_callers() {
    let fill = |parameter: &str, body: &str, callers: &str| {
        let src = format!(
            r#"
table 50126 "KW Row"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}

    procedure Put()
    begin
        Insert();
    end;
}}

table 50127 "KW Memory Row"
{{
    TableType = Temporary;
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}

codeunit 50126 "KW D1"
{{
    procedure Fill({parameter})
    var
        i: Integer;
    begin
        {body}
    end;

    local procedure Add(var R: Record "KW Row")
    begin
        R.Insert();
    end;

    procedure Start()
    var
        TempR: Record "KW Row" temporary;
        R: Record "KW Row";
        Other: Record "KW Row";
    begin
        {callers}
    end;

    procedure Plain(var R: Record "KW Row")
    begin
        Fill(R);
    end;

    procedure Keyword(var TempR: Record "KW Row" temporary)
    begin
        Fill(TempR);
    end;
}}
"#
        );
        // `Plain` and `Keyword` are there only where a row calls them: each is a caller.
        let mut src = src;
        for (name, call) in [("Plain", "Plain("), ("Keyword", "Keyword(")] {
            if !callers.contains(call) {
                let start = src.find(&format!("    procedure {name}(")).unwrap();
                let end = start + src[start..].find("    end;\n").unwrap() + "    end;\n".len();
                src.replace_range(start..end, "");
            }
        }
        kept_because(&run_d1(&[al("KWD1", &src)]))
    };
    let parameter = "var TempR: Record \"KW Row\" temporary";
    let insert = "for i := 1 to 10 do TempR.Insert();";
    let of = |callers: &str| fill(parameter, insert, callers);
    let (physical, kept) = ([ALL_PHYSICAL], [KEYWORD]);
    let none: [&str; 0] = [];
    assert_eq!(of("Fill(TempR);"), none, "every caller's is temporary");
    assert_eq!(of("Fill(R);"), physical, "a physical record");
    assert_eq!(of("Fill(TempR); Fill(R);"), [PHYSICAL], "one of two");
    assert_eq!(of("Plain(TempR);"), none, "through a plain parameter");
    assert_eq!(of("Plain(R);"), physical, "a physical one through it");
    assert_eq!(of("Keyword(TempR);"), none, "through a second keyword");
    assert_eq!(of("Keyword(R);"), physical, "a physical one through it");
    assert_eq!(of("with Other do Fill(TempR);"), kept, "not decided");
    assert_eq!(of(""), kept, "no caller seen");
    // The comment keeps `Plain` in the source: a caller, itself uncalled.
    let uncalled = "Fill(TempR); // Plain(";
    assert_eq!(of(uncalled), kept, "one caller's own caller not seen");
    // The keyword is above the operation's own routine.
    for (body, how) in [
        ("for i := 1 to 10 do Add(TempR);", "an argument"),
        ("for i := 1 to 10 do TempR.Put();", "a table's method"),
    ] {
        assert_eq!(fill(parameter, body, "Fill(TempR);"), none, "{how}");
        assert_eq!(fill(parameter, body, "Fill(R);"), physical, "{how}");
    }
    // What does prove it, whoever calls.
    let guard = format!("if not TempR.IsTemporary() then Error('');\n        {insert}");
    assert_eq!(fill(parameter, &guard, "Fill(R);"), none, "a guard");
    let memory = "var TempR: Record \"KW Memory Row\" temporary";
    assert_eq!(fill(memory, insert, ""), none, "a temporary table");
    // Its own calls show nothing.
    let recursive = format!("{insert}\n        Fill(TempR);");
    assert_eq!(fill(parameter, &recursive, ""), kept, "only itself");
}

/// ENG-1026: the caller of an interface method is a caller of each of its implementations.
#[test]
fn an_interface_call_is_a_caller_of_every_implementation() {
    // `fill`: what both implementations of `Fill` do. `go`: what the caller does.
    let of = |fill: &str, go: &str, more: &str| {
        let implementation = |id: u32, name: &str| {
            format!(
                r#"
codeunit {id} "{name}" implements "IF Sink"
{{
    procedure Fill(var TempR: Record "IF Row" temporary)
    var
        i: Integer;
    begin
        {fill}
    end;
}}
"#
            )
        };
        let src = format!(
            r#"
table 50130 "IF Row"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}

interface "IF Sink"
{{
    procedure Fill(var TempR: Record "IF Row" temporary);
}}
{}{}
codeunit 50133 "IF Caller"
{{
    procedure Go(Sink: Interface "IF Sink")
    var
        TempR: Record "IF Row" temporary;
        R: Record "IF Row";
        One: Codeunit "IF One";
        i: Integer;
    begin
        {go}
    end;
{more}
}}
"#,
            implementation(50131, "IF One"),
            implementation(50132, "IF Two")
        );
        run_d1(&[al("IFD1", &src)])
    };
    let none: [&str; 0] = [];
    // The loop is in the implementations: their callers decide.
    let inside = "for i := 1 to 10 do TempR.Insert();";
    let of_inside = |go: &str, more: &str| kept_because(&of(inside, go, more));
    assert_eq!(of_inside("Sink.Fill(TempR);", ""), none, "temporary");
    let both = [ALL_PHYSICAL, ALL_PHYSICAL];
    assert_eq!(of_inside("Sink.Fill(R);", ""), both, "physical");
    let mixed = "Sink.Fill(TempR); One.Fill(R);";
    assert_eq!(of_inside(mixed, ""), [PHYSICAL], "one of them directly");
    let undecided = r#"
    procedure Pass(Sink: Interface "IF Sink"; var Own: Record "IF Row")
    begin
        Sink.Fill(Own);
    end;
"#;
    let kept = [KEYWORD, KEYWORD];
    assert_eq!(of_inside("Sink.Fill(TempR);", undecided), kept, "undecided");
    // An inactive arm still counts as an argument, so nobody knows what this one calls.
    let unseen = r#"
    procedure Unseen()
    var
        R: Record "IF Row";
        Missing: Codeunit "IF Not Loaded";
    begin
        Missing.Fill(R
#if NEVER
            , true
#endif
        );
    end;
"#;
    assert_eq!(of_inside("Sink.Fill(TempR);", unseen), kept, "unseen");
    // The loop is two calls up: d1 follows the path into both.
    let through = r#"
    local procedure Through(Sink: Interface "IF Sink"; var Own: Record "IF Row")
    begin
        Sink.Fill(Own);
    end;
"#;
    // The second call, outside the loop, leaves it to the path which record it is.
    let from_loop = |record: &str| {
        let go = format!("for i := 1 to 10 do Through(Sink, {record}); Through(Sink, R);");
        let findings = of("TempR.Insert();", &go, through);
        let severity = |f: &Finding| f.severity.clone();
        findings.iter().map(severity).collect::<Vec<_>>()
    };
    let noted = ["info", "info"];
    assert_eq!(from_loop("TempR"), noted, "temporary, along the path");
    let both = ["high", "high"];
    assert_eq!(from_loop("R"), both, "physical, along the path");
}

/// d1's findings when `Start` passes a temporary "SC Row" to `Go`, which `code` declares.
fn sc_row(table_code: &str, code: &str) -> Vec<Finding> {
    let src = format!(
        r#"
table 50128 "SC Row"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
{table_code}
}}

codeunit 50128 "SC D1"
{{
    procedure Start()
    var
        TempR: Record "SC Row" temporary;
    begin
        Go(TempR);
    end;
{code}
}}
"#
    );
    run_d1(&[al("SCD1", &src)])
}

/// Why d1 keeps the `Modify` in [`sc_row`]; the operation that leads to it is not asked.
fn sc_modify(table_code: &str, code: &str) -> Vec<&'static str> {
    let mut all = sc_row(table_code, code);
    all.retain(|f| f.root_cause.contains("reaches Modify on"));
    kept_because(&all)
}

const SC_PHYSICAL: &str = r#"
    procedure Physical()
    var
        R: Record "SC Row";
    begin
        Go(R);
    end;
"#;

/// The write behind the trigger that a RecordRef of the parameter fires.
#[test]
fn a_trigger_fired_through_a_record_ref_keeps_its_write() {
    let on_insert = "\n    trigger OnInsert()\n    begin\n        Rec.Modify();\n    end;\n";
    let fires = |by: &str, more: &str| {
        let code = format!(
            r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            Step(TempR);
    end;

    procedure Step(var TempR: Record "SC Row" temporary)
    var
        RecRef: RecordRef;
    begin
        RecRef.GetTable(TempR);
        {by}.Insert(true);
    end;
{more}"#
        );
        sc_modify(on_insert, &code)
    };
    let none: [&str; 0] = [];
    assert_eq!(fires("TempR", ""), none, "control: by name");
    assert_eq!(fires("TempR", SC_PHYSICAL), [PHYSICAL], "control: found");
    assert_eq!(fires("RecRef", SC_PHYSICAL), [PHYSICAL], "a RecordRef");
    assert_eq!(fires("RecRef", ""), none, "no physical caller");
}

/// The table's `Get` or the platform's: no typed edge, but d1 follows it to `Rec`.
#[test]
fn a_table_method_the_platform_also_has_keeps_its_write() {
    let get = r#"
    procedure Get(X: RecordRef): Boolean
    begin
        Rec.Modify();
    end;
"#;
    let into_rec = |caller: &str| {
        let code = format!(
            r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    var
        RR: RecordRef;
        i: Integer;
    begin
        for i := 1 to 10 do
            if TempR.Get(RR) then;
    end;
{caller}"#
        );
        sc_modify(get, &code)
    };
    let none: [&str; 0] = [];
    assert_eq!(into_rec(""), none, "control: only a temporary caller");
    assert_eq!(into_rec(SC_PHYSICAL), [PHYSICAL], "a physical caller");
}

/// d1 leaves an operation out only where it can say what makes the record temporary and who calls. Each
/// source here has a caller that does pass a temporary record.
#[test]
fn a_temporary_parameter_with_a_source_or_caller_al_sem_cannot_name_keeps_its_finding() {
    let why = |table_code: &str, code: &str| kept_because(&sc_row(table_code, code));
    let go = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            TempR.Insert();
    end;
"#;
    let none: [&str; 0] = [];
    assert_eq!(why("", go), none, "control: its one caller's is temporary");

    // ENG-1026: the loop is in a `local` routine whose parameter does not say `temporary`.
    let inner = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    begin
        Inner(TempR);
    end;

    local procedure Inner(var R: Record "SC Row")
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            R.Insert();
    end;
"#;
    assert_eq!(why("", inner), none, "through a plain parameter");
    let with_physical = format!("{inner}{SC_PHYSICAL}");
    assert_eq!(why("", &with_physical), [PHYSICAL], "and a physical caller");

    let by_value = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    begin
        Own(TempR);
    end;

    procedure Own(TempR: Record "SC Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            TempR.Insert();
    end;

    procedure Physical()
    var
        R: Record "SC Row";
    begin
        Go(R);
    end;
"#;
    assert_eq!(why("", by_value), none, "control: its own temporary copy");

    let record_ref = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    var
        RecRef: RecordRef;
        i: Integer;
    begin
        RecRef.GetTable(TempR);
        for i := 1 to 10 do
            RecRef.Insert();
    end;
"#;
    assert_eq!(why("", record_ref), [UNNAMED], "a RecordRef of it");
    let with_physical = format!("{record_ref}{SC_PHYSICAL}");
    assert_eq!(
        why("", &with_physical),
        [PHYSICAL],
        "with a physical caller"
    );

    let array = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    var
        TempA: array[2] of Record "SC Row" temporary;
    begin
        Fill(TempA);
    end;

    procedure Fill(var TempA: array[2] of Record "SC Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            TempA[1].Insert();
    end;
"#;
    assert_eq!(why("", array), [UNNAMED], "an array");

    // `event_param_temp` marks the subscriber's plain parameter temporary.
    let event = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    begin
        OnGo(TempR);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnGo(var R: Record "SC Row")
    begin
    end;

    procedure Physical()
    var
        R: Record "SC Row";
    begin
        Go(R);
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"SC D1", 'OnGo', '', false, false)]
    local procedure Handle(var R: Record "SC Row")
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            R.Insert();
    end;
"#;
    assert_eq!(why("", event), [KEYWORD], "a local event's subscriber");
    let no_physical = event.replace("        Go(R);\n", "");
    assert_ne!(no_physical, event);
    let what = "its raiser's callers are not followed";
    assert_eq!(why("", &no_physical), [KEYWORD], "{what}");

    // The platform fires `OnInsert` too.
    let trigger = r#"
    trigger OnInsert()
    begin
        Fill(Rec);
    end;

    procedure Fill(var R: Record "SC Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            R.Modify();
    end;
"#;
    let fires = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    begin
        TempR.Insert(true);
    end;
"#;
    assert_eq!(why(trigger, fires), [KEYWORD], "a table's trigger");

    // `Physical` calls the platform's `Copy` or the table's: no typed edge.
    let copy = r#"
    procedure Twice(var TempR: Record "SC Row" temporary)
    begin
        Copy(TempR);
    end;

    procedure Copy(var From: Record "SC Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            From.Modify();
    end;
"#;
    let maybe = r#"
    procedure Go(var TempR: Record "SC Row" temporary)
    begin
        TempR.Twice(TempR);
    end;

    procedure Physical()
    var
        R: Record "SC Row";
        Target: Record "SC Row";
    begin
        Target.Copy(R);
    end;
"#;
    assert_eq!(why(copy, maybe), [KEYWORD], "a call that may be another's");
    // An inactive arm still counts as an argument.
    let unknown = format!(
        r#"{go}
    procedure Physical()
    var
        R: Record "SC Row";
        Missing: Codeunit "SC Not Loaded";
    begin
        Missing.Go(R
#if NEVER
            , true
#endif
        );
    end;
"#
    );
    assert_eq!(why("", &unknown), [KEYWORD], "an #if in its arguments");
    let other_name = unknown.replace("Missing.Go(", "Missing.Other(");
    assert_ne!(other_name, unknown);
    assert_eq!(why("", &other_name), none, "control: another name");

    let itself = format!(
        r#"{go}
    procedure Plain(var R: Record "SC Row")
    begin
        Go(R);
        Plain(R);
    end;
"#
    );
    assert_eq!(why("", &itself), [KEYWORD], "a caller only it itself calls");

    // ENG-1026: an `OnRun`'s record is as temporary as the one its codeunit is run with (ENG-1074).
    let run_with = |statement: &str| {
        let on_run = r#"
}

codeunit 50129 "SC Run"
{
    TableNo = "SC Row";

    trigger OnRun()
    var
        D1: Codeunit "SC D1";
    begin
        D1.Go(Rec);
    end;
"#;
        let runs = format!(
            r#"{go}
    procedure Runs()
    var
        TempR: Record "SC Row" temporary;
        R: Record "SC Row";
        Run: Codeunit "SC Run";
    begin
        {statement}
    end;
"#
        );
        why(on_run, &runs)
    };
    for statement in [
        "Codeunit.Run(Codeunit::\"SC Run\", TempR);",
        "Run.Run(TempR);",
        "Codeunit.Run(Codeunit::\"SC Run\", R);",
        "Codeunit.Run(Codeunit::\"SC Run\");",
    ] {
        assert_eq!(run_with(statement), [KEYWORD], "{statement}");
    }

    // Only the last arm checks its record; both share one id.
    let arms = r#"
#if FIRST
    procedure Go(var TempR: Record "SC Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            TempR.Insert();
    end;
#else
    procedure Go(var TempR: Record "SC Row" temporary)
    begin
        if not TempR.IsTemporary() then
            Error('');
    end;
#endif

    procedure Physical()
    var
        R: Record "SC Row";
    begin
        Go(R);
    end;
"#;
    assert_eq!(why("", arms), [PHYSICAL], "another #if arm's guard");
}
