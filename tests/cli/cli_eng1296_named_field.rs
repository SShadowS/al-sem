//! ENG-1296: `C.TestField(C.Seal)` is the check `C.TestField(Seal)`, but it counts for a write only where it surely
//! is on the same row: the write is the very next statement, a plain assignment to the same record that runs no code.
//! Everywhere else the answers stay as they were: a rule on `seal is empty` doesn't take it, one on the older text
//! `c.seal is empty` does.

use serde_json::Value;

/// `Turn` and `Peg`: a field and a procedure of one name. `N := C.Turn` and `C.Peg := 1` run the procedure (alc 18.0.41,
/// the second also measured on BC 28.4).
const TABLES: &str = r#"table 53928 "Gate Cask"
{
    fields
    {
        field(1; Mark; Integer) { }
        field(2; Seal; Code[10]) { }
        field(3; "Seal No."; Integer) { }
        field(4; Fill; Decimal) { }
        field(5; Lot; Integer) { }
        field(6; Turn; Integer) { }
        field(8; Peg; Integer) { }
#if OLD
        field(7; Knob; Integer) { }
        field(9; FilterGroup; Integer) { }
#endif
    }
    keys { key(PK; Mark) { } }

    procedure Turn(): Integer begin exit(Next()); end;
    procedure Peg(X: Integer) begin Next(); end;
#if not OLD
    procedure Knob(): Integer begin exit(Next()); end;
#endif
"#;

/// Name, body, whether the check counts for `Fill`, and whether it does so in the short spelling (as before ENG-1296,
/// right or not). `C` and `B` are `var` parameters and records of one table.
const ROWS: &[(&str, &str, bool, bool)] = &[
    ("Plain", "C.TestField(C.Seal); C.Fill := 1;", true, true),
    (
        "Among",
        "C.Get(1); C.TestField(C.Seal); C.Fill += -(B.Lot) + N * 2; C.Modify();",
        true,
        true,
    ),
    (
        "InLoop",
        "repeat C.TestField(C.Seal); C.Fill := 1; until C.Next() = 0;",
        true,
        true,
    ),
    // An earlier check's condition is no part of this one.
    (
        "AfterCheck",
        "if B.Lot = 1 then Error(''); C.TestField(C.Seal); C.Fill := 1;",
        true,
        true,
    ),
    // Another record.
    ("Another", "C.TestField(C.Seal); B.Fill := 1;", false, true),
    ("InCallee", "Checks.Check(B); C.Fill := 1;", false, true),
    // Something stands between.
    (
        "MovedOn",
        "C.TestField(C.Seal); C.Next(); C.Fill := 1;",
        false,
        true,
    ),
    (
        "Changed",
        "C.TestField(C.Seal); C.Seal := ''; C.Fill := 1;",
        false,
        true,
    ),
    (
        "SecondWrite",
        "C.TestField(C.Seal); C.Lot := 2; C.Fill := 1;",
        false,
        true,
    ),
    (
        "WriteInIf",
        "C.TestField(C.Seal); if C.Next() = 1 then C.Fill := 1;",
        false,
        true,
    ),
    (
        "MovedInBuild",
        "C.TestField(C.Seal);\n#if OLD\nC.Next();\n#endif\nC.Fill := 1;",
        false,
        true,
    ),
    // The write's own value moves the record.
    (
        "CallInValue",
        "C.TestField(C.Seal); C.Fill := Move(C);",
        false,
        true,
    ),
    (
        "CallInIndex",
        "C.TestField(C.Seal); C.Fill := L[Move(C)];",
        false,
        true,
    ),
    (
        "NextInValue",
        "C.TestField(C.Seal); C.Fill := C.Next;",
        false,
        true,
    ),
    (
        "TurnInValue",
        "C.TestField(C.Seal); C.Fill := C.Turn;",
        false,
        true,
    ),
    (
        "KnobInValue",
        "C.TestField(C.Seal); C.Fill := C.Knob;",
        false,
        true,
    ),
    // A field in one build, the record's method in the other.
    (
        "FilterInBuild",
        "C.TestField(C.Seal); C.Fill := C.FilterGroup;",
        false,
        true,
    ),
    (
        "PartOfValue",
        "C.TestField(C.Seal); C.Fill := C.Lot\n#if OLD\n + C.Next()\n#endif\n;",
        false,
        true,
    ),
    // On a page the record's own names would come before the global.
    (
        "GlobalInValue",
        "C.TestField(C.Seal); C.Fill := Held.Lot;",
        false,
        true,
    ),
    // The write is reached without the check, or the check has a condition.
    (
        "UnderIf",
        "if S then C.TestField(C.Seal); C.Fill := 1;",
        false,
        true,
    ),
    (
        "BothInIf",
        "if S then begin C.TestField(C.Seal); C.Fill := 1; end;",
        false,
        true,
    ),
    (
        "Asserted",
        "asserterror C.TestField(C.Seal); C.Fill := 1;",
        false,
        false,
    ),
    // `Validate` runs code.
    (
        "ByValidate",
        "C.TestField(C.Seal); C.Validate(Fill, 1);",
        false,
        true,
    ),
    ("Without", "C.Fill := 1;", false, false),
];

/// The other procedures that write `Fill`, and whether their check counts.
const OTHERS: &[(&str, bool)] = &[
    ("OwnRec", true),
    ("OwnBare", true),
    ("OwnOther", false),
    // The bare name is the table's own row, not the parameter's.
    ("OwnParameter", false),
    // Under a `with` a bare name is the other record's.
    ("OwnInWith", false),
    // `Rec` is a variable in one build.
    ("OwnInBuild", false),
    // `Rec` is a record of another table in the other build.
    ("InExtension", false),
    ("Quoted", true),
    // A field or a procedure of the page's record would come before a global.
    ("OfGlobal", false),
    ("OfThis", false),
    // With `implicitwith` off this is the page's own procedure, though the table has a field of that name.
    ("OnPage", false),
    // The table's procedure `Turn` comes before the page's global (measured on BC 28.4).
    ("OnList", false),
    // No field: a method of the record that is no database operation.
    ("OfFilter", false),
    ("No", false),
    ("Five", false),
    // A check with an `ErrorInfo` may not stop.
    ("WithInfo", false),
];

/// The app's code, each check in the long or the short spelling.
fn workspace(long: bool) -> tempfile::TempDir {
    let mut code = TABLES.to_string();
    code += r#"    procedure OwnRec() begin Rec.TestField(Rec.Seal); Rec.Fill := 1; end;
    procedure OwnBare() begin TestField(Rec.Seal); Fill := 1; end;
    procedure OwnOther(var D: Record "Gate Cask") begin TestField(Rec.Seal); D.Fill := 1; end;
    procedure OwnParameter(var Rec: Record "Gate Cask") begin Rec.TestField(Rec.Seal); Fill := 1; end;
    procedure OwnInWith(var D: Record "Gate Cask") begin with D do begin Rec.TestField(Rec.Seal); Fill := 1; end; end;
    procedure OwnInBuild()
#if OLD
    var Rec: Record "Gate Cask";
#endif
    begin Rec.TestField(Rec.Seal); Rec.Fill := 1; end;
}
table 53927 "Gate Drum"
{
    fields { field(1; Mark; Integer) { } field(2; Seal; Code[10]) { } field(4; Fill; Decimal) { } }
    keys { key(PK; Mark) { } }
}
#if OLD
tableextension 53941 "Gate Ext" extends "Gate Drum"
#else
tableextension 53941 "Gate Ext" extends "Gate Cask"
#endif
{
    procedure InExtension() begin Rec.TestField(Rec.Seal); Rec.Fill := 1; end;
}
table 53944 "Gate Tub"
{
    fields { field(1; Mark; Integer) { } field(2; Seal; Code[10]) { } field(4; Fill; Decimal) { } }
    keys { key(PK; Mark) { } }
    procedure TestField(X: Code[10]) begin end;
}
#pragma implicitwith disable
page 53943 "Gate Card"
{
    SourceTable = "Gate Cask";
    procedure OnPage(var C: Record "Gate Cask") begin C.TestField(C.Seal); C.Fill := Lot; end;
    procedure Lot(): Integer begin exit(Held.Next()); end;
    var Held: Record "Gate Cask";
}
#pragma implicitwith restore
page 53945 "Gate List"
{
    SourceTable = "Gate Cask";
    procedure OnList(var C: Record "Gate Cask") begin C.TestField(C.Seal); C.Fill := Turn; end;
    var Turn: Integer;
}
codeunit 53929 "Gate Setters"
{
    procedure Quoted(var "My C": Record "Gate Cask") begin "My C".TestField("My C".Seal); "My C".Fill := 1; end;
    procedure OfGlobal() begin Held.TestField(Held.Seal); Held.Fill := 1; end;
    procedure OfThis() begin Held.TestField(this.Held.Seal); Held.Fill := 1; end;
    procedure No(var C: Record "Gate Cask") begin C.TestField(C."Seal No."); C.Fill := 1; end;
    procedure Five(var C: Record "Gate Cask") begin C.TestField(C."Seal No.", 5); C.Fill := 1; end;
    procedure WithInfo(var C: Record "Gate Cask"; Info: ErrorInfo) begin C.TestField(C.Seal, Info); C.Fill := 1; end;
    procedure OfFilter(var C: Record "Gate Cask"; var T: Record "Gate Tub") begin C.TestField(C.Seal); C.Fill := T.FilterGroup; end;
    procedure SetsPeg(var C: Record "Gate Cask") begin C.TestField(C.Seal); C.Peg := 1; end;
    procedure OwnTestField(var T: Record "Gate Tub") begin T.TestField(T.Seal); T.Fill := 1; end;
    local procedure Move(var C: Record "Gate Cask"): Integer begin exit(C.Next()); end;
    var Held: Record "Gate Cask";
"#;
    for (name, body, ..) in ROWS {
        code += &format!(
            "    procedure {name}(var C: Record \"Gate Cask\"; var B: Record \"Gate Cask\"; S: Boolean) var N: Integer; L: array[3] of Integer; Checks: Codeunit \"Gate Checks\"; begin {body} end;\n"
        );
    }
    code += "}\n";
    let as_asked = |text: &str| {
        if long {
            text.to_string()
        } else {
            text.replace("C.TestField(C.Seal)", "C.TestField(Seal)")
        }
    };
    let code = as_asked(&code);
    // The callee's own write stands at the line and column of `InCallee`'s, in the other file.
    let (line, text) = (code.lines().enumerate())
        .find(|(_, l)| l.contains("procedure InCallee("))
        .unwrap();
    let checks = format!(
        "codeunit 53930 \"Gate Checks\"\n{{\n    procedure Check(var C: Record \"Gate Cask\") begin C.TestField(C.Seal);{}{}C.Lot := 1234; end;\n}}\n",
        "\n".repeat(line - 2),
        " ".repeat(text.find("C.Fill").unwrap()),
    );
    let dir = tempfile::tempdir().unwrap();
    app(dir.path(), "Gate", 1, "");
    std::fs::write(dir.path().join("Code.al"), code).unwrap();
    std::fs::write(dir.path().join("Checks.al"), as_asked(&checks)).unwrap();
    dir
}

fn app(folder: &std::path::Path, name: &str, id: u8, dependency: &str) {
    std::fs::create_dir_all(folder).unwrap();
    let json = format!(
        r#"{{"id":"12960000-0000-4000-8000-00000000000{id}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{dependency}]}}"#
    );
    std::fs::write(folder.join("app.json"), json).unwrap();
}

fn alsem(args: &[&str]) -> Vec<u8> {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{args:?}: {err}");
    out.stdout
}

/// The app's procedures: the rows, and the nine that don't write `Fill`.
const ALL: usize = ROWS.len() + OTHERS.len() + 9;

/// The procedures that write `table`'s `field` without what `requires` asks for. `all`: how many the app has.
fn without(
    ws: &std::path::Path,
    (table, field): (&str, &str),
    requires: &str,
    all: usize,
) -> Vec<String> {
    let policy = ws.join("own.yaml");
    std::fs::write(
        &policy,
        format!(
            "version: 2\nrules:\n  - id: pin-fill\n    severity: medium\n    onUnknown: fail-open\n    when:\n      write.table: \"{table}\"\n      write.field: {field}\n    requires:\n{requires}"
        ),
    )
    .unwrap();
    let out = alsem(&[
        "policy",
        "check",
        ws.to_str().unwrap(),
        "--policy",
        policy.to_str().unwrap(),
        "--format",
        "json",
    ]);
    let v: Value = serde_json::from_slice(&out).unwrap();
    // One that isn't judged must not look right.
    let summary = &v["ruleSummaries"][0];
    let judged =
        summary["routinesPassed"].as_u64().unwrap() + summary["routinesMatched"].as_u64().unwrap();
    assert_eq!(judged, all as u64, "{v}");
    let mut names: Vec<String> = (v["findings"].as_array().unwrap().iter())
        .map(|f| {
            let cause = f["rootCause"].as_str().unwrap();
            let end = format!(" writes {table}.{field} without the rule this policy pins");
            let name = cause.strip_suffix(&end);
            name.unwrap_or_else(|| panic!("{f}")).to_string()
        })
        .collect();
    names.sort();
    names
}

fn atoms(text: &str) -> String {
    format!("      rule.kind: TestField\n      rule.atoms: \"{text}\"\n")
}

const FILL: (&str, &str) = ("Gate Cask", "Fill");

/// Whether each row passes `requires`, against what `want` says of it.
fn rows_are(ws: &tempfile::TempDir, requires: &str, want: impl Fn(bool, bool) -> bool) {
    let found = without(ws.path(), FILL, requires, ALL);
    let wrong: Vec<_> = (ROWS.iter())
        .filter(|(name, _, linked, short)| {
            want(*linked, *short) == found.contains(&name.to_string())
        })
        .map(|(name, body, ..)| (name, body))
        .collect();
    assert!(wrong.is_empty(), "{requires}: {wrong:#?}");
}

#[test]
fn a_check_that_names_its_record_counts_only_for_the_next_statement() {
    let ws = workspace(true);
    rows_are(&ws, &atoms("seal is empty"), |linked, _| linked);
    let found = without(ws.path(), FILL, &atoms("seal is empty"), ALL);
    let wrong: Vec<_> = (OTHERS.iter())
        .filter(|(name, passes)| *passes == found.contains(&name.to_string()))
        .collect();
    assert!(wrong.is_empty(), "{wrong:?}");
    // With a value only the older text counts. That all others are found shows that they are read as writers.
    for (text, name) in [("seal no. is empty", "No"), ("seal no. <> 5", "")] {
        let found = without(ws.path(), FILL, &atoms(text), ALL);
        for other in ROWS.iter().map(|r| r.0).chain(OTHERS.iter().map(|o| o.0)) {
            let passes = !found.contains(&other.to_string());
            assert_eq!(passes, other == name, "{text}: {other}");
        }
    }
    // The table's own procedure `TestField` runs.
    let tub = ("Gate Tub", "Fill");
    let found = without(ws.path(), tub, &atoms("seal is empty"), ALL);
    assert_eq!(found, ["OwnTestField"]);
    // The assignment calls the procedure, which moves the record.
    let peg = ("Gate Cask", "Peg");
    let found = without(ws.path(), peg, &atoms("seal is empty"), ALL);
    assert_eq!(found, ["SetsPeg"]);
}

/// Not every procedure of another app's table is known here, so the name that is written may be one.
#[test]
fn a_check_on_another_apps_table_counts_as_it_did() {
    let dir = tempfile::tempdir().unwrap();
    let (lib, ws) = (dir.path().join("lib"), dir.path().join("ws"));
    app(&lib, "Lib", 3, "");
    std::fs::write(lib.join("Code.al"), TABLES.to_string() + "}\n").unwrap();
    app(
        &ws,
        "Gate",
        4,
        r#"{"id":"12960000-0000-4000-8000-000000000003","name":"Lib","publisher":"t","version":"1.0.0.0"}"#,
    );
    std::fs::write(
        ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../lib"]}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("Code.al"),
        "codeunit 53929 \"Gate Setters\"\n{\n    procedure Long(var C: Record \"Gate Cask\") begin C.TestField(C.Seal); C.Peg := 1; end;\n    procedure Short(var C: Record \"Gate Cask\") begin C.TestField(Seal); C.Peg := 1; end;\n}\n",
    )
    .unwrap();
    let found = without(&ws, ("Gate Cask", "Peg"), &atoms("seal is empty"), 2);
    assert_eq!(found, ["Long"]);
}

/// The older text, and the short spelling: as before.
#[test]
fn everything_else_stays_as_it_was() {
    let (long, short) = (workspace(true), workspace(false));
    rows_are(&long, &atoms("c.seal is empty"), |_, short| short);
    rows_are(&short, &atoms("seal is empty"), |_, short| short);
    rows_are(&short, &atoms("c.seal is empty"), |_, _| false);
    // "Some check, but not that one": its second text is not another check.
    let other = "      all:\n        - rule.kind: TestField\n        - not:\n            rule.atoms: \"c.seal is empty\"\n";
    let found = without(long.path(), FILL, other, ALL);
    assert!(found.contains(&"Plain".to_string()), "{found:?}");
    assert!(!found.contains(&"No".to_string()), "{found:?}");
}

#[test]
fn explain_prints_the_record_once() {
    let ws = workspace(true);
    for (name, want) in [
        ("No", "C.\"Seal No.\" is empty"),
        ("OfThis", "Held.Seal is empty"),
    ] {
        let out = alsem(&[
            "explain",
            ws.path().to_str().unwrap(),
            "--routine",
            &format!("Gate Setters::{name}"),
            "--format",
            "human",
        ]);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(&format!("when {want}")), "{text}");
    }
}

/// d65 no longer reports a writer whose long check counts, and no majority comes from one: the writers whose
/// long check doesn't count would be reported for a check that they make.
#[test]
fn d65_takes_a_linked_check_only_where_a_majority_stands_without_it() {
    let short = "C.TestField(Seal); C.Fill := 1;";
    let linked = "C.TestField(C.Seal); C.Fill := 1;";
    let open = "C.TestField(C.Seal); C.Get(1); C.Fill := 1;";
    for (bodies, want) in [
        ([short, short, short, linked], 0),
        ([short, short, short, open], 1),
        ([short, short, linked, open], 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut code = TABLES.to_string() + "}\ncodeunit 53929 \"Gate Setters\"\n{\n";
        for (i, body) in bodies.iter().enumerate() {
            code += &format!("    procedure P{i}(var C: Record \"Gate Cask\") begin {body} end;\n");
        }
        std::fs::write(dir.path().join("Code.al"), code + "}\n").unwrap();
        app(dir.path(), "Gate", 2, "");
        let out = alsem(&[
            "analyze",
            dir.path().to_str().unwrap(),
            "--detector",
            "d65-guard-bypass",
            "--format",
            "json",
        ]);
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            v["payload"]["findings"].as_array().unwrap().len(),
            want,
            "{bodies:?}: {v}"
        );
    }
}
