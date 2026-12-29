//! ENG-1201: the fields of a table extension that may extend one table or another of the same name. A
//! table may have such a field, so "not in the table's list" is not "the table has no such field"
//! (`ModelTable::field_of`). A write to it always counts. A read is left out where a procedure of the
//! name exists: `T.Rate` without parentheses may then be a call.
//!
//! The record names its table by number, so its table is certain with two tables of the name.

use std::collections::BTreeSet;
use std::path::Path;

use crate::clean_env::command;

/// The app with the second table. Without it (`namespace Two;`) the extension's base is certain.
const SECOND: &str = r#"namespace Two;
table 50207 "Batch"
{
    fields { field(1; No; Code[20]) { } field(2; Kind; Integer) { } }
    keys { key(PK; No) { } }
}
"#;

const TABLES: &str = r#"namespace One;
table 50107 "Batch"
{
    fields { field(1; No; Code[20]) { } field(2; Kind; Integer) { } }
    keys { key(PK; No) { } }

    procedure Weight(): Integer begin exit(1); end;
}
table 50108 "Batch Line"
{
    fields { field(1; Id; Integer) { } field(2; "Batch No"; Code[20]) { } field(3; Amount; Decimal) { } }
    keys { key(PK; Id) { } }
}
"#;

/// `CLASH` stands for one more field.
const EXTENSION: &str = r#"namespace Ext;
using One;
tableextension 50110 "E" extends "Batch"
{
    fields
    {
        field(50110; Flag; Boolean) { }
        field(50111; Total; Decimal) { FieldClass = FlowField; CalcFormula = sum("Batch Line".Amount where("Batch No" = field(No))); }
        field(50112; Grade; Option) { OptionMembers = A,B; }
        field(50113; Note; Text[50]) { }
        CLASH
    }
}
"#;

const USE: &str = r#"namespace One;
codeunit 50312 "Use"
{
    procedure ReadOne(): Boolean
    var
        T: Record 50107;
    begin
        T.Get('A');
        exit(T.Flag);
    end;

    procedure ReadFlow(): Decimal
    var
        T: Record 50107;
    begin
        T.Get('A');
        exit(T.Total);
    end;

    procedure ReadBelow(): Boolean
    var
        T: Record 50107;
    begin
        T.Get('A');
        exit(Below(T));
    end;

    procedure ReadLoaded(): Boolean
    var
        T: Record 50107;
    begin
        T.SetLoadFields(Flag);
        T.Get('A');
        exit(Below(T));
    end;

    procedure ReadNarrow(): Boolean
    var
        T: Record 50107;
    begin
        T.SetLoadFields(Kind);
        T.Get('A');
        exit(Below(T));
    end;

    procedure SumNarrow(): Decimal
    var
        T: Record 50107;
    begin
        T.SetLoadFields(Kind);
        T.Get('A');
        exit(SumBelow(T));
    end;

    procedure LoopAll()
    var
        T: Record 50107;
    begin
        if T.FindSet(true) then
            repeat
                T.Flag := true;
                T.Modify();
            until T.Next() = 0;
    end;

    procedure LoopKey()
    var
        T: Record 50107;
    begin
        T.SetCurrentKey(Note);
        if T.FindSet(true) then
            repeat
                T.Note := 'x' + T.Note;
                T.Modify();
            until T.Next() = 0;
    end;

    procedure FilterGrade()
    var
        T: Record 50107;
    begin
        T.SetFilter(Grade, 'C');
        if T.FindFirst() then;
    end;

    procedure SetPlain(var T: Record 50107)
    begin
        T.Flag := true;
        T.Modify();
    end;

    procedure SetChecked(var T: Record 50107)
    begin
        T.TestField(Kind, 1);
        T.Flag := true;
        T.Modify();
    end;

    procedure SetOwn(var T: Record 50107)
    begin
        T.Kind := 2;
        T.Modify();
    end;

    local procedure Below(var T: Record 50107): Boolean
    begin
        exit(T.Flag);
    end;

    local procedure SumBelow(var T: Record 50107): Decimal
    begin
        exit(T.Total);
    end;
}
"#;

/// Calls of a procedure of the table (`Weight`) and of an extension (`Rate`), where the other table's
/// extension has fields of these names.
const CLASHING: &str = r#"namespace One;
codeunit 50313 "Clash"
{
    procedure ReadWeight(): Integer
    var
        T: Record 50107;
    begin
        T.Get('A');
        exit(T.Weight);
    end;

    procedure ReadRate(): Integer
    var
        T: Record 50107;
    begin
        T.Get('A');
        exit(T.Rate);
    end;

    procedure RateBelow(): Integer
    var
        T: Record 50107;
    begin
        T.Get('A');
        exit(Below(T));
    end;

    procedure RateNarrow(): Integer
    var
        T: Record 50107;
    begin
        T.SetLoadFields(Kind);
        T.Get('A');
        exit(Below(T));
    end;

    local procedure Below(var T: Record 50107): Integer
    begin
        exit(T.Rate + T.Weight);
    end;

    procedure ReadSum(): Decimal
    var
        T: Record 50107;
    begin
        T.Get('A');
        exit(T.Sum);
    end;
}
"#;

/// An assignment, so only where `Rate` is a field.
const LOOP_RATE: &str = r#"namespace One;
codeunit 50318 "Loop"
{
    procedure LoopRate()
    var
        T: Record 50107;
    begin
        if T.FindSet(true) then
            repeat
                T.Rate := 3;
                T.Modify();
            until T.Next() = 0;
    end;
}
"#;

const SET_RATE: &str = r#"namespace One;
codeunit 50314 "Set Rate"
{
    procedure SetRate(var T: Record 50107)
    begin
        T.Rate := 1;
        T.Modify();
    end;
}
"#;

const RATE: &str = r#"namespace Ext;
using One;
tableextension 50120 "E2" extends "Batch"
{
    procedure Rate(): Integer begin exit(1); end;
    procedure Sum(): Decimal begin exit(1); end;
}
"#;

/// More of the second app's file: that app sees only its own table.
const RATE_OF_OTHER: &str = r#"
tableextension 50220 "D2" extends "Batch"
{
    procedure Rate(): Integer begin exit(1); end;
}
"#;

const DEP: &str = r#""id":"12011201-0000-4000-8000-000000001204","name":"D1201F","publisher":"t","version":"1.0.0.0""#;

fn workspace(second: &str, files: &[&str]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let write = |at: &str, text: &str| {
        let at = t.path().join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    };
    let dep = format!(r#"{{{DEP},"runtime":"15.0","dependencies":[]}}"#);
    write("dep/app.json", &dep);
    write("dep/two.al", second);
    write("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#);
    write(
        "ws/app.json",
        &format!(
            r#"{{"id":"12011201-0000-4000-8000-000000001203","name":"E1201F","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{{DEP}}}]}}"#
        ),
    );
    write("ws/tables.al", TABLES);
    for (i, text) in files.iter().enumerate() {
        write(&format!("ws/f{i}.al"), text);
    }
    t
}

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

const DETECTORS: [&str; 6] = [
    "d3-missing-setloadfields",
    "d5-set-based-opportunity",
    "d10-self-modifying-loop",
    "d22-flowfield-without-calcfields",
    "d42-cross-call-wrong-setloadfields",
    "d66-hard-coded-related-value",
];

/// `<detector> <rootCause>` of each finding.
fn findings(ws: &Path) -> BTreeSet<String> {
    let list = DETECTORS.join(",");
    let ws = ws.to_str().unwrap();
    let args = [
        "analyze",
        ws,
        "--detector",
        &list,
        "--format",
        "json",
        "--deterministic",
    ];
    let v = alsem(&args);
    let of = |f: &serde_json::Value| {
        let detector = f["detector"].as_str().unwrap();
        let detector = detector.split('-').next().unwrap();
        format!("{detector} {}", f["rootCause"].as_str().unwrap())
    };
    let all = v["payload"]["findings"].as_array().unwrap();
    all.iter().map(of).collect()
}

/// Each finding by its detector and the routine its text starts with.
fn short(all: &BTreeSet<String>) -> BTreeSet<&str> {
    let end = |f: &str| f.match_indices(' ').nth(1).map_or(f.len(), |(i, _)| i);
    all.iter().map(|f| &f[..end(f)]).collect()
}

/// A second table of the name changes no finding, neither lost nor new.
///
/// DISCRIMINATION: with `FieldOf::Possible` read as `No` in one detector, that one's rows go (`d42`: `d42
/// SumNarrow` is new, a FlowField read as a stored field); with the possible fields left out of
/// `l4::analysis::field_index`, `d3 ReadBelow`, `d3 ReadNarrow` and `d42 ReadNarrow` go.
#[test]
fn a_field_that_the_table_may_have_gives_the_same_findings() {
    let extension = EXTENSION.replace("CLASH", "");
    let one = workspace("namespace Two;\n", &[&extension, USE]);
    let two = workspace(SECOND, &[&extension, USE]);
    let one = findings(&one.path().join("ws"));
    let right = BTreeSet::from([
        "d10 LoopKey",
        "d22 ReadFlow",
        "d3 LoopKey",
        "d3 ReadBelow",
        "d3 ReadNarrow",
        "d3 ReadOne",
        "d42 ReadNarrow",
        "d5 LoopAll",
        "d66 FilterGrade",
    ]);
    assert_eq!(short(&one), right, "one table of the name: {one:#?}");
    assert_eq!(findings(&two.path().join("ws")), one);
}

/// `CalcFields` of a temporary record reads the database only for a FlowField, as with one table.
///
/// DISCRIMINATION: with `FieldOf::Possible` read as `No` in `flowfield_gate_blocks_downgrade`, `Pictures`
/// is reported; with every one read as a stored field, `Totals` gets a lower severity. Read as `No` in
/// `Tables::sel_reads` (`flow_fields.rs`), `Pictures` is reported too.
#[test]
fn a_calcfields_of_a_field_that_the_table_may_have_is_judged_by_its_class() {
    let extension = EXTENSION.replace("CLASH", "field(50116; Picture; Blob) { }");
    let procedure = |name: &str, field: &str| {
        format!(
            "    procedure {name}()\n    var\n        T: Record 50107 temporary;\n        I: Integer;\n    \
             begin\n        for I := 1 to 9 do\n            T.CalcFields({field});\n    end;\n"
        )
    };
    let code = format!(
        "namespace One;\ncodeunit 50315 \"Calc\"\n{{\n{}{}}}\n",
        procedure("Pictures", "Picture"),
        procedure("Totals", "Total")
    );
    for second in ["namespace Two;\n", SECOND] {
        let t = workspace(second, &[&extension, &code]);
        let ws = t.path().join("ws");
        let detector = "d1-db-op-in-loop";
        let v = alsem(&[
            "analyze",
            ws.to_str().unwrap(),
            "--detector",
            detector,
            "--format",
            "json",
        ]);
        let all = v["payload"]["findings"].as_array().unwrap();
        let said = |name: &str| {
            all.iter()
                .find(|f| f["rootCause"].as_str().unwrap().contains(name))
                .map(|f| f["severity"].as_str().unwrap())
        };
        assert_eq!(
            (said("Pictures"), said("Totals")),
            (None, Some("medium")),
            "{all:#?}"
        );
    }
}

/// A second table of the name that comes in with another app removes no field.
///
/// DISCRIMINATION: without the possible fields in `snapshot_full::derive_schema`, each field of the
/// extension is reported as removed.
#[test]
fn a_second_table_of_the_name_removes_no_field() {
    let extension = EXTENSION.replace("CLASH", "");
    let one = workspace("namespace Two;\n", &[&extension, USE]);
    let two = workspace(SECOND, &[&extension, USE]);
    let without = workspace("namespace Two;\n", &[USE]);
    let ws = |t: &tempfile::TempDir| t.path().join("ws").to_str().unwrap().to_string();
    let diff = |new: &tempfile::TempDir| {
        alsem(&["diff", &ws(&one), &ws(new), "--format", "json"]).to_string()
    };
    assert!(!diff(&two).contains("table-field-removed"));
    assert!(diff(&without).contains("table-field-removed"));
}

/// Where a procedure of the name exists, of a table or of an extension that may extend it, the read may
/// be a call: no finding. A procedure that the record's own table may have makes the read a call before
/// any detector sees it (`own`, and `Rate` in `other`); one of the other table reaches the detectors.
///
/// DISCRIMINATION, all in `other`: without the tables' procedures in `TableScope::rivals_declare`,
/// `d3 ReadWeight` is reported; without those of the extensions, `d5 LoopRate`. Without its own test of
/// `or_procedure`, `d3` reports `ReadWeight`, `d5` `LoopRate`, `d22` `ReadSum` and `d42` `RateNarrow`.
#[test]
fn a_name_that_a_procedure_has_too_is_no_read_of_a_field() {
    let extension = |using: &str| {
        format!(
            "namespace Ext;\nusing {using};\ntableextension 50110 \"E\" extends \"Batch\"\n{{\n    \
             fields\n    {{\n        field(50114; Weight; Integer) {{ }}\n        \
             field(50115; Rate; Integer) {{ }}\n        \
             field(50117; Sum; Decimal) {{ FieldClass = FlowField; CalcFormula = \
             sum(One.\"Batch Line\".Amount where(\"Batch No\" = field(No))); }}\n    }}\n}}\n"
        )
    };
    let own = workspace(SECOND, &[&extension("Two"), CLASHING, RATE]);
    assert_eq!(findings(&own.path().join("ws")), BTreeSet::new(), "own");
    // The same code reads the fields: the procedures are the other table's.
    let second = SECOND.replace(
        "keys { key(PK; No) { } }",
        "keys { key(PK; No) { } }\n    procedure Weight(): Integer begin exit(1); end;\n    \
         procedure Sum(): Decimal begin exit(1); end;",
    ) + RATE_OF_OTHER;
    let other = workspace(&second, &[&extension("One"), CLASHING, LOOP_RATE]);
    let tables = other.path().join("ws/tables.al");
    let weight = "    procedure Weight(): Integer begin exit(1); end;\n";
    assert!(TABLES.contains(weight));
    std::fs::write(tables, TABLES.replace(weight, "")).unwrap();
    assert_eq!(findings(&other.path().join("ws")), BTreeSet::new(), "other");
}

/// A pin never passes a writer of a field that the table may have: it writes it, whichever extension
/// declares it. A procedure of the name changes nothing: a call takes no assignment.
///
/// DISCRIMINATION: with `FieldOf::Possible` read as `No` in `field_writes`, `SetPlain` and `SetRate` pass.
#[test]
fn a_pin_counts_a_writer_of_a_field_that_the_table_may_have() {
    let extension = EXTENSION.replace("CLASH", "field(50115; Rate; Integer) { }");
    let mut policy = String::from("version: 2\nrules:\n");
    let writers = [
        ("SetPlain", "Flag", "violated"),
        ("SetChecked", "Flag", "passed"),
        ("SetRate", "Rate", "violated"),
        ("SetOwn", "Kind", "violated"),
    ];
    for (routine, field, _) in writers {
        policy.push_str(&format!(
            "  - id: pin-{}\n    severity: medium\n    onUnknown: fail-open\n    when:\n      routine.name: \
             {routine}\n      write.table: Batch\n      write.field: {field}\n    requires:\n      rule.kind: \
             TestField\n",
            routine.to_ascii_lowercase()
        ));
    }
    let mut wrong = Vec::new();
    // By its name the record is the live table; the other one was in another namespace, so the extension's
    // base stays open.
    let gone = SECOND.replacen('{', "{\n    ObsoleteState = Removed;", 1);
    let by_name = |code: &str| code.replace("Record 50107", "Record \"Batch\"");
    let (named, named_rate) = (by_name(USE), by_name(SET_RATE));
    for (what, second, code, set_rate) in [
        ("one table", "namespace Two;\n", &*named, &*named_rate),
        ("two tables", SECOND, USE, SET_RATE),
        ("two tables, one gone", &gone, &named, &named_rate),
    ] {
        // One table can't have the field and the procedure.
        let rate = if what == "one table" {
            String::new()
        } else {
            RATE.replace("One", "Two")
        };
        let t = workspace(second, &[&extension, code, set_rate, &rate]);
        let at = t.path().join("p.yaml");
        std::fs::write(&at, &policy).unwrap();
        let ws = t.path().join("ws");
        let v = alsem(&[
            "policy",
            "check",
            ws.to_str().unwrap(),
            "--policy",
            at.to_str().unwrap(),
            "--format",
            "json",
        ]);
        for (routine, _, right) in writers {
            let id = format!("pin-{}", routine.to_ascii_lowercase());
            let rules = v["ruleSummaries"].as_array().unwrap();
            let s = rules.iter().find(|s| s["ruleId"] == id).unwrap();
            let got = match (&s["routinesMatched"], &s["routinesSkippedUnknown"]) {
                (m, _) if *m != 0 => "violated",
                (_, u) if *u != 0 => "unknown",
                _ => "passed",
            };
            // The check on a record named by its table's number is not read as this table's.
            if got != right && (routine, what) != ("SetChecked", "two tables") {
                wrong.push(format!("{what}, {routine}: {got}, right: {right}: {s}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The reason why a call may raise says "the field" only of what can't be a call.
///
/// DISCRIMINATION: with `FieldOf::Possible` read as `No` in `Values::origin` (`call_raises.rs`), the second
/// row says only "a value"; without its test of `or_procedure`, the third says "the field".
#[test]
fn a_reason_names_a_field_that_the_table_may_have() {
    let extension = EXTENSION.replace("CLASH", "field(50115; Rate; Integer) { }");
    let open = "namespace One;\ncodeunit 50317 \"Open\"\n{\n    procedure OpenRate(T: Record 50107)\n    var\n        \
                R: RecordRef;\n    begin\n        R.Open(T.Rate);\n    end;\n}\n";
    let field = "the value from the field \"Rate\"";
    for (second, from) in [
        ("namespace Two;\n", field),
        (SECOND, field),
        (
            &*format!("{SECOND}{RATE_OF_OTHER}"),
            "a value it is given or reads",
        ),
    ] {
        let t = workspace(second, &[&extension, open]);
        let ws = t.path().join("ws");
        let ws = ws.to_str().unwrap();
        let routine = "Codeunit \"Open\"::OpenRate";
        let v = alsem(&["prove", ws, routine, "throws-error", "--format", "json"]);
        let text = v.to_string().replace("\\\"", "\"");
        let want = format!("R.Open can raise an error if {from} does not fit");
        assert!(text.contains(&want), "not {from}: {text}");
    }
}

/// `query touches --field` and `explain --field` answer for such a field and say that it may be another
/// table's.
///
/// DISCRIMINATION: with `FieldOf::Possible` read as `No` in `field_touches::resolve_field` or in
/// `explain::find_field`, the field is not found by that one; without `may_belong` in `field_touches`,
/// nothing says whose it is; with it read as `No` in `has_number`, `CopyAll` is missing.
#[test]
fn a_question_about_a_field_that_the_table_may_have_says_so() {
    let extension = EXTENSION.replace("CLASH", "");
    let said = "the field may belong to another table: tableextension 50110 \"E\" (E1201F) may extend table";
    for (second, open) in [("namespace Two;\n", false), (SECOND, true)] {
        let copy = "namespace One;\ncodeunit 50316 \"Copy\"\n{\n    procedure CopyAll(var A: Record 50107; \
                    var B: Record 50107)\n    begin\n        A.TransferFields(B);\n        A.Modify();\n    \
                    end;\n}\n";
        let t = workspace(second, &[&extension, USE, copy]);
        let ws = t.path().join("ws");
        let ws = ws.to_str().unwrap();
        let table = "12011201-0000-4000-8000-000000001203/table/50107";
        let touches = ["query", "touches", ws];
        let explain = ["explain", ws];
        for (asked, names) in [
            (
                &touches[..],
                &[
                    "ReadOne",
                    "LoopAll",
                    "SetPlain",
                    "SetChecked",
                    "Below",
                    "CopyAll",
                ][..],
            ),
            (&explain[..], &["LoopAll", "SetPlain", "SetChecked"][..]),
        ] {
            let mut args = asked.to_vec();
            args.extend(["--table", table, "--field", "Flag", "--format", "json"]);
            let text = alsem(&args).to_string().replace("\\\"", "\"");
            for name in names {
                assert!(text.contains(name), "{name} is missing: {text}");
            }
            assert_eq!(text.contains(said), open, "{text}");
        }
    }
}
