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

/// The same for each way to spell the fields' names; Microsoft has a field whose name ends in a space.
/// Findings, a pin and `query touches`, with one table and with two. What is still wrong isn't of ENG-1201
/// but ENG-1297: a row gives it as findings missing (`lost`) or false (`wrong`).
///
/// DISCRIMINATION: with the spaces of the field's own name kept in `ModelTable::field_of`, both outer spaces
/// lose `d3 ReadOne` and `SetPlain` passes the pin; with its `""` kept, both quotes lose `d10 LoopKey`; with
/// `field_of` in `d42`, the name in quotes gets a false `d42 SumNarrow`.
#[test]
fn a_field_is_found_however_its_name_is_spelled() {
    struct Spelling {
        what: &'static str,
        /// `N` stands for the name.
        written: &'static str,
        /// `Flag` as a policy and `--field` give it.
        asked: &'static str,
        lost: &'static [&'static str],
        wrong: &'static [&'static str],
        /// Right is "violated".
        pin: &'static str,
    }
    let outer = |what, written, asked| Spelling {
        what,
        written,
        asked,
        lost: &["d10 LoopKey", "d66 FilterGrade"],
        wrong: &["d3 ReadLoaded", "d42 ReadLoaded", "d3 LoopAll"],
        pin: "violated",
    };
    let right = |what, written, asked| Spelling {
        lost: &[],
        wrong: &[],
        ..outer(what, written, asked)
    };
    let plain = EXTENSION.replace("CLASH", "");
    let mut bad = Vec::new();
    for s in [
        outer("ends in a space", "\"N \"", "Flag "),
        outer("starts with a space", "\" N\"", " Flag"),
        right("two spaces inside", "\"N  X\"", "Flag  X"),
        right("another case", "N", "FLAG"),
        Spelling {
            lost: &["d5 LoopAll"],
            pin: "passed",
            ..right("a quote", "\"N \"\"X\"\"\"", "Flag \"X\"")
        },
        Spelling {
            lost: &["d3 LoopKey", "d3 ReadOne", "d5 LoopAll"],
            pin: "passed",
            ..right("in quotes", "\"\"\"N\"\"\"", "\"\"\"Flag\"\"\"")
        },
    ] {
        let mut extension = plain.clone();
        let mut code = USE.to_string();
        for name in ["Flag", "Total", "Grade", "Note"] {
            let declared = s.written.replace('N', name);
            let used = if s.what == "another case" {
                name.to_lowercase()
            } else {
                declared.clone()
            };
            extension = extension.replace(&format!("; {name};"), &format!("; {declared};"));
            code = code
                .replace(&format!("T.{name}"), &format!("T.{used}"))
                .replace(&format!("({name}"), &format!("({used}"));
        }
        for second in ["namespace Two;\n", SECOND] {
            let right = findings(&workspace(second, &[&plain, USE]).path().join("ws"));
            let mut right = short(&right);
            right.retain(|f| !s.lost.contains(f));
            right.extend(s.wrong);
            let t = workspace(second, &[&extension, &code]);
            let found = findings(&t.path().join("ws"));
            if short(&found) != right {
                bad.push(format!("{}: {found:#?}", s.what));
            }
            let pin = pins(&t, &[("SetPlain", &format!("'{}'", s.asked))], "");
            if pin != [s.pin] {
                bad.push(format!("{}: the pin {pin:?}", s.what));
            }
            let ws = t.path().join("ws");
            let mut args = vec!["query", "touches", ws.to_str().unwrap(), "--table", "50107"];
            args.extend(["--field", s.asked, "--format", "json"]);
            let touches = alsem(&args).to_string();
            for name in ["ReadOne", "LoopAll", "SetPlain", "SetChecked", "Below"] {
                if !touches.contains(name) {
                    bad.push(format!("{}: query touches lacks {name}", s.what));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// `d5` gives no advice on a field that is no stored one, or a Blob, in some build: `ModifyAll` can't write
/// it there. Which `#if` arm declares it first doesn't matter.
///
/// DISCRIMINATION: with only the first field of the name in `JudgeCx::field`, `Size` and `Lid` get advice.
#[test]
fn a_field_that_two_arms_declare_differently_gets_no_advice() {
    let code = r#"namespace One;
table 50130 "Tin"
{
    fields
    {
        field(1; No; Code[20]) { }
#if A
        field(2; Size; Integer) { }
#else
        field(2; Size; Blob) { }
#endif
#if A
        field(3; Lid; Integer) { }
#else
        field(4; Lid; Integer) { FieldClass = FlowField; CalcFormula = count(Tin); }
#endif
        field(5; Ring; Integer) { }
    }
    keys { key(PK; No) { } }
}
codeunit 50131 "Tins"
{
    procedure LoopSize()
    var
        T: Record Tin;
    begin
        if T.FindSet(true) then
            repeat
                T.Size := 1;
                T.Modify();
            until T.Next() = 0;
    end;
"#;
    let from = code.find("    procedure LoopSize").unwrap();
    let of = |name: &str| code[from..].replace("Size", name);
    let code = format!("{code}{}{}}}\n", of("Lid"), of("Ring"));
    let t = workspace("namespace Two;\n", &[&code]);
    let found = findings(&t.path().join("ws"));
    let d5: Vec<_> = (short(&found).into_iter())
        .filter(|f| f.starts_with("d5 "))
        .collect();
    assert_eq!(d5, ["d5 LoopRing"], "{found:#?}");
}

/// A field that two `#if` arms declare differently, whichever comes first: a FlowField in one arm (`d22`),
/// an enum's value in one arm (`prove`), another name in one arm (a pin). Right is one answer for both
/// orders: the finding, `yes`, and for the write of `Lid` "violated" for that name and "passed" for `"Lid "`,
/// which alc 18.0.41 doesn't take for the same. The second order is wrong, and not of ENG-1201 but ENG-1297:
/// `d22` reads the first arm only, and a write counts for the last arm's name only.
///
/// DISCRIMINATION: with the first declaration of a name in `field_writes`, the pins fail.
#[test]
fn a_field_that_two_arms_declare_differently_answers_as_before() {
    let code = "namespace One;\nenum 50140 \"P1\" { value(0; Slow) { } value(1; Mid) { } }\nenum 50141 \
                \"P2\" { value(0; Slow) { } value(1; Fast) { } }\ntableextension 50142 \"Arms\" extends \
                \"Batch\"\n{\n    fields\n    {\nARMS    }\n}\ncodeunit 50143 \"Uses\"\n{\n    procedure \
                ReadSum(): Integer\n    var\n        T: Record 50107;\n    begin\n        \
                T.Get('A');\n        exit(T.Sum);\n    end;\n\n    procedure SetLid()\n    var\n        \
                T: Record 50107;\n    begin\n        T.Lid := 1;\n        T.Modify();\n    end;\n\n    \
                procedure Fast(var T: Record 50107)\n    begin\n        Act(T.Pace::Fast);\n    end;\n\n    \
                procedure Slow()\n    begin\n        Act(Enum::\"P2\"::Slow);\n    end;\n\n    local \
                procedure Act(P: Enum \"P2\")\n    begin\n        case P of\n            \
                Enum::\"P2\"::Fast:\n                Work();\n        end;\n    end;\n\n    local \
                procedure Work()\n    var\n        L: Record \"Batch Line\";\n    begin\n        \
                L.Insert();\n    end;\n}\n";
    let first = [
        "Sum; Integer) { FieldClass = FlowField; CalcFormula = count(\"Batch Line\"); }",
        "Pace; Enum \"P1\") { }",
        "\"Lid \"; Integer) { }",
    ];
    let second = [
        "Sum; Integer) { }",
        "Pace; Enum \"P2\") { }",
        "Lid; Integer) { }",
    ];
    for (a, b, d22, pin) in [
        (first, second, true, ["violated", "passed"]),
        (second, first, false, ["passed", "violated"]),
    ] {
        let arms: String = (a.iter().zip(b).enumerate())
            .map(|(i, (a, b))| {
                let (m, n) = (50120 + 2 * i, 50121 + 2 * i);
                let own = ["SUM", "PACE", "LID"][i];
                format!(
                    "#if {own}\n        field({m}; {a}\n#else\n        field({n}; {b}\n#endif\n"
                )
            })
            .collect();
        let t = workspace("namespace Two;\n", &[&code.replace("ARMS", &arms)]);
        let ws = t.path().join("ws");
        let found = findings(&ws);
        assert_eq!(short(&found).contains("d22 ReadSum"), d22, "{found:#?}");
        let pin_of = |field: &str| pins(&t, &[("SetLid", &format!("'{field}'"))], "")[0];
        assert_eq!([pin_of("Lid"), pin_of("Lid ")], pin, "{arms}");
        for (routine, right) in [("Fast", "yes"), ("Slow", "no")] {
            let routine = format!("Codeunit \"Uses\"::{routine}");
            let ws = ws.to_str().unwrap();
            let r = alsem(&[
                "prove",
                ws,
                &routine,
                "writes-table:Batch Line",
                "--format",
                "json",
            ]);
            let answer = &r["payload"]["result"]["answer"];
            assert_eq!(answer, right, "{routine}, {arms}: {r}");
        }
    }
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

/// Each schema finding of `alsem diff` as `<kind> <object number>#<part>`, and what its note names.
fn schema_diff(what: &[&Path]) -> (Vec<String>, Vec<String>) {
    let mut args = vec!["diff", "--format", "json"];
    args.extend(what.iter().map(|p| p.to_str().unwrap()));
    let v = alsem(&args);
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let mut said: Vec<String> = (list(&v["payload"]["findings"]).iter())
        .filter(|f| f["category"] == "schema")
        .map(|f| {
            let id = f["subject"]["normalizedStableId"].as_str().unwrap();
            let (_, at) = id.split_once(":Table:").unwrap();
            format!("{} {at}", f["kind"].as_str().unwrap())
        })
        .collect();
    said.sort();
    let note = (list(&v["payload"]["diagnostics"]).iter())
        .filter(|d| d["kind"] == "extension-base-undecided")
        .flat_map(|d| list(&d["objects"]))
        .map(|o| o.as_str().unwrap().to_string())
        .collect();
    (said, note)
}

/// A second table of the name that comes in with another app, or goes, changes no field and no key; a
/// change of the extension itself is still reported, on the extension.
///
/// DISCRIMINATION: without `uncompared` for removals, each field and key of the extension is reported as
/// removed from the table, without it for additions as added, without it for a row of both sides, `Flag`
/// as changed next to `L`; without its test for an open side, the field of `same` isn't reported, and
/// without its test that both sides have the row, the field that moves; with the mark on a table's rows
/// too, the field of `log`; without the renames, the renumbered table reports the extension's; without the
/// cut at `/alt`, the key of the later `#if` copy is reported. Without `hides_key`, `ByKind`, which names a
/// field of the table, is reported as changed; with it for two open sides, the change of `ByKind` isn't
/// reported in `both`, with it for every key, `ByFlag`. Without `undecided_bases` the note is missing,
/// without `mayExtend` from fields or from keys alone, in the last rows.
#[test]
fn a_second_table_of_the_name_changes_no_field_and_no_key() {
    let extension = |keys: &str| {
        let e = EXTENSION.replace("CLASH", "");
        format!(
            "{}    keys {{ {keys} }}\n}}\n",
            e.strip_suffix("}\n").unwrap()
        )
    };
    let was = extension("key(ByFlag; Flag) { } key(ByKind; Kind, Grade) { }");
    let alone = "namespace Two;\n";
    let one = workspace(alone, &[&was, USE]);
    let two = workspace(SECOND, &[&was, USE]);
    let diff = |old: &tempfile::TempDir, new: &tempfile::TempDir| {
        schema_diff(&[&old.path().join("ws"), &new.path().join("ws")])
    };
    let (none, note) = (Vec::<String>::new, || vec!["E".to_string()]);
    assert_eq!(diff(&one, &one), (none(), none()));
    assert_eq!(diff(&one, &two), (none(), note()));
    assert_eq!(diff(&two, &one), (none(), note()));
    assert_eq!(diff(&two, &two), (none(), note()));

    // Snapshots of the same two programs that the released 3.1.0 and master before ENG-1201 wrote.
    let stored = "tests/fixtures/eng1201-snapshots";
    let stored = Path::new(env!("CARGO_MANIFEST_DIR")).join(stored);
    for file in ["v3.1.0", "a34587844"] {
        let [old_one, old_two] = ["one", "two"].map(|n| stored.join(format!("{file}-{n}.cbor.gz")));
        let (now_one, now_two) = (one.path().join("ws.json"), two.path().join("ws.json"));
        for (t, at) in [(&one, &now_one), (&two, &now_two)] {
            let ws = t.path().join("ws");
            let (ws, at) = (ws.to_str().unwrap(), at.to_str().unwrap());
            let out = command(env!("CARGO_BIN_EXE_alsem"))
                .args(["fingerprint", ws, "--format", "json", "--out", at])
                .status()
                .unwrap();
            assert!(out.success());
        }
        for (old, new, noted) in [
            (&old_one, &now_one, none()),
            (&old_one, &now_two, note()),
            (&old_two, &now_two, note()),
        ] {
            let said = schema_diff(&[old, new]);
            assert_eq!(said, (none(), noted.clone()), "{file}");
            assert_eq!(
                schema_diff(&[new, old]),
                (none(), noted),
                "{file} as the new one"
            );
        }
    }

    // What the extension itself loses or gets shows on the table too, also when the other side leaves the
    // table open: it surely had it.
    let own = |kind: &str, parts: &[&str], certain: bool| {
        let on_table = |p: &&str| match p.strip_prefix('K') {
            Some(i) => {
                format!("{kind} 50107#Kext/12011201-0000-4000-8000-000000001203/50110/{i}")
            }
            None => format!("{kind} 50107#{p}"),
        };
        let mut all: Vec<String> = (parts.iter().filter(|_| certain)).map(on_table).collect();
        all.extend(parts.iter().map(|p| format!("{kind} 50110#{p}")));
        all
    };
    let other = extension("key(ByFlag; Flag) { } key(ByKind; No, Grade) { }");
    let less = was
        .replace("field(50112; Grade; Option) { OptionMembers = A,B; }", "")
        .replace("key(ByKind; Kind, Grade) { }", "");
    for (second, certain) in [(alone, true), (SECOND, false)] {
        let noted = || if certain { none() } else { note() };
        let gone = workspace(second, &[USE]);
        let fields = ["50110", "50111", "50112", "50113"];
        let mut all = own("table-field-removed", &fields, true);
        all.extend(own("table-key-removed", &["K0", "K1"], true));
        assert_eq!(diff(&one, &gone), (all, none()));
        // `ByKind` names a field of the table, so its change shows only where both sides know the table.
        let other = workspace(second, &[&other, USE]);
        let changed = own("table-key-fields-changed", &["K1"], true);
        let changed = if certain { changed } else { none() };
        assert_eq!(diff(&one, &other), (changed.clone(), noted()));
        assert_eq!(diff(&other, &one), (changed, noted()));
        let less = workspace(second, &[&less, USE]);
        let mut gone = own("table-field-removed", &["50112"], true);
        gone.extend(own("table-key-removed", &["K1"], true));
        assert_eq!(diff(&one, &less), (gone, noted()));
        let mut come = own("table-field-added", &["50112"], true);
        come.extend(own("table-key-added", &["K1"], true));
        assert_eq!(diff(&less, &one), (come, noted()));
        // `ByFlag` names only the extension's own fields, so its change always shows.
        let flag = was.replace("key(ByFlag; Flag)", "key(ByFlag; Note)");
        let flag = workspace(second, &[&flag, USE]);
        let changed = own("table-key-fields-changed", &["K0"], true);
        let shown = changed[usize::from(!certain)..].to_vec();
        assert_eq!(diff(&one, &flag), (shown, noted()));
    }
    // A field of the table itself is reported: also when another table of the app has the extension's
    // number (`Log`), when the table has the number of the extension, and, while both sides leave the
    // table open, when it has the number of the extension's field.
    let log = "table 50110 \"Log\"\n{\n    fields { field(1; Id; Integer) { } field(3; Mark; Integer) { } }\n}\n";
    let with_log = format!("{TABLES}{log}");
    let same_number = TABLES.replace("50107", "50110");
    for (what, tables, field, sides) in [
        ("log", &with_log, "3; Mark; Integer", [alone, SECOND]),
        ("log", &with_log, "3; Mark; Integer", [SECOND, SECOND]),
        (
            "same",
            &TABLES.to_string(),
            "50110; Flag; Boolean",
            [SECOND, SECOND],
        ),
        ("number", &same_number, "3; Mark; Integer", [alone, SECOND]),
        ("number", &same_number, "3; Mark; Integer", [SECOND, SECOND]),
    ] {
        let kind = "field(2; Kind; Integer) { }";
        let more = tables.replacen(kind, &format!("{kind} field({field}) {{ }}"), 1);
        let [with, without] = [(sides[0], &more), (sides[1], tables)].map(|(second, tables)| {
            let t = workspace(second, &[&EXTENSION.replace("CLASH", "")]);
            std::fs::write(t.path().join("ws/tables.al"), tables).unwrap();
            t
        });
        let table = if what == "number" { 50110 } else { 50107 };
        let at = format!("{table}#{}", field.split(';').next().unwrap());
        let removed = vec![format!("table-field-removed {at}")];
        assert_eq!(diff(&with, &without), (removed, note()), "{what}");
        let added = vec![format!("table-field-added {at}")];
        assert_eq!(diff(&without, &with), (added, note()), "{what}");
    }
    // A field moves from the table into the extension: the table surely had it itself.
    let had = workspace(alone, &[&less, USE]);
    let kind = "field(2; Kind; Integer) { }";
    let grade = format!("{kind} field(50112; Grade; Option) {{ OptionMembers = A,B; }}");
    std::fs::write(
        had.path().join("ws/tables.al"),
        TABLES.replacen(kind, &grade, 1),
    )
    .unwrap();
    let mut moved = own("table-field-added", &["50112"], false);
    moved.extend(own("table-key-added", &["K1"], false));
    moved.push("table-field-removed 50107#50112".into());
    moved.sort();
    assert_eq!(diff(&had, &two), (moved, note()));
    // An extension of another table has the number of the table, and a field with the number of `Flag`: the
    // rows of both have one id.
    let line = "tableextension 50107 \"L\" extends \"Batch Line\"\n{\n    \
                fields { field(50110; X; Integer) { } }\n}\n";
    let [certain, open] = [alone, SECOND].map(|second| {
        let t = workspace(second, &[]);
        let tables = format!("{TABLES}{line}{}", EXTENSION.replace("CLASH", ""));
        std::fs::write(t.path().join("ws/tables.al"), tables).unwrap();
        t
    });
    assert_eq!(diff(&certain, &open), (vec![], note()));
    assert_eq!(diff(&open, &certain), (vec![], note()));
    // The table got another number, and the older side is the one that leaves it open.
    let moved = workspace(alone, &[&was]);
    let tables = TABLES.replace("50107", "50117");
    std::fs::write(moved.path().join("ws/tables.al"), tables).unwrap();
    let renames = moved.path().join("renames.json");
    let id = "12011201-0000-4000-8000-000000001203:Table:501";
    std::fs::write(&renames, format!(r#"{{"{id}07":"{id}17"}}"#)).unwrap();
    let (old, new) = (two.path().join("ws"), moved.path().join("ws"));
    let (said, noted) = schema_diff(&[&old, &new, Path::new("--renames"), &renames]);
    let placed = |s: &String| s.contains("#501") || s.contains("Kext");
    assert!(!said.iter().any(placed), "{said:?}");
    assert_eq!(noted, note());

    // Both sides leave the table open: the names say what changed.
    let both = workspace(SECOND, &[&other, USE]);
    let changed = own("table-key-fields-changed", &["K1"], false);
    assert_eq!(diff(&two, &both), (changed.clone(), note()));

    // The extension stands in both arms of an `#if`, the second key only in one.
    let copies = format!(
        "#if X\n{}#else\n{was}#endif\n",
        was.replace("key(ByKind; Kind, Grade) { }", "")
    );
    let copies = [alone, SECOND].map(|second| workspace(second, &[&copies, USE]));
    assert_eq!(diff(&copies[0], &copies[1]), (none(), note()));
    assert_eq!(diff(&copies[1], &copies[0]), (none(), note()));

    // The other table is ours and comes in: its own fields and key are new, the extension's aren't.
    let theirs = [workspace(SECOND, &[&was]), workspace(SECOND, &[&was])];
    std::fs::remove_file(theirs[0].path().join("ws/tables.al")).unwrap();
    let (said, noted) = diff(&theirs[0], &theirs[1]);
    assert_eq!(noted, note());
    assert!(said.contains(&"table-field-added 50107#2".to_string()));
    assert!(!said.iter().any(placed), "{said:?}");

    // Every table of the name is a dependency's, so no table has a row that could say anything. `diff`
    // reads the workspace alone; `impact` loads the dependencies.
    let far = workspace(SECOND, &[&was]);
    let (top, ws) = (far.path(), far.path().join("ws"));
    std::fs::remove_file(ws.join("tables.al")).unwrap();
    let dep = DEP.replace("1204", "1205").replace("D1201F", "D1201G");
    std::fs::create_dir(top.join("dep2")).unwrap();
    let app = format!(r#"{{{dep},"runtime":"15.0","dependencies":[]}}"#);
    std::fs::write(top.join("dep2/app.json"), app).unwrap();
    std::fs::write(top.join("dep2/one.al"), TABLES).unwrap();
    let sources = r#"{"sources":["../dep","../dep2"]}"#;
    std::fs::write(ws.join("al-sem.dependencies.json"), sources).unwrap();
    let app = std::fs::read_to_string(ws.join("app.json")).unwrap();
    let app = app.replace("}]}", &format!("}},{{{dep}}}]}}"));
    assert!(app.contains("D1201G"));
    std::fs::write(ws.join("app.json"), app).unwrap();
    crate::git::run(top, &["init", "-q"]);
    crate::git::run(top, &["add", "."]);
    crate::git::run(top, &["commit", "-qm", "base"]);
    std::fs::write(ws.join("f0.al"), &other).unwrap();
    let at = ws.to_str().unwrap();
    let v = alsem(&[
        "impact",
        at,
        "--base",
        "HEAD",
        "--no-tests",
        "--format",
        "json",
    ]);
    let v = v.to_string();
    for says in [
        "extension-base-undecided",
        "table-key-fields-changed",
        ":Table:50110#K1",
    ] {
        assert!(v.contains(says), "{says}: {v}");
    }

    // Without a field or key of such an extension there is nothing to note; one of either is enough.
    for (body, noted) in [
        ("", none()),
        ("fields { field(50110; Flag; Boolean) { } }", note()),
        ("keys { key(ByKind; Kind) { } }", note()),
    ] {
        let e = format!(
            "namespace Ext;\nusing One;\ntableextension 50110 \"E\" extends \"Batch\" {{ {body} }}\n"
        );
        let [one, two] = [alone, SECOND].map(|second| workspace(second, &[&e, USE]));
        assert_eq!(diff(&one, &two), (none(), noted), "{body}");
    }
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
    let writers = [
        ("SetPlain", "Flag"),
        ("SetChecked", "Flag"),
        ("SetRate", "Rate"),
        ("SetOwn", "Kind"),
    ];
    // The other table was in another namespace, so the extension's base stays open.
    let gone = SECOND.replacen('{', "{\n    ObsoleteState = Removed;", 1);
    let by_name = |code: &str| code.replace("Record 50107", "Record \"Batch\"");
    let (named, named_rate) = (by_name(USE), by_name(SET_RATE));
    for (what, second, code, set_rate) in [
        (
            "one table, by name",
            "namespace Two;\n",
            &*named,
            &*named_rate,
        ),
        ("one table", "namespace Two;\n", USE, SET_RATE),
        ("two tables", SECOND, USE, SET_RATE),
        ("two tables, one gone", &gone, &named, &named_rate),
    ] {
        // One table can't have the field and the procedure.
        let rate = if what.starts_with("one table") {
            String::new()
        } else {
            RATE.replace("One", "Two")
        };
        let t = workspace(second, &[&extension, code, set_rate, &rate]);
        // By number the check is not surely this table's.
        let checked = if code == USE { "unknown" } else { "passed" };
        let right = ["violated", checked, "violated", "violated"];
        assert_eq!(pins(&t, &writers, ""), right, "{what}");
    }
}

/// A check on a record that is declared by a table's number may be the one a pin asks for, never surely:
/// the digits may be another table's quoted name, and the record may be temporary. Right for `SetChecked`
/// is "passed"; `alsem` says "unknown" (ENG-1288). A check that can't be the one leaves the writer violated.
/// alc compiles neither a number that no table has nor one that two have (AL0264).
///
/// DISCRIMINATION: with the number read as the table's own in `TableKey::of`, every "unknown" passes; without
/// `checked_by_number` in `surely_without`, each is violated, and with the table's name alone below it
/// `CheckPartly`; with every number read as the table's own in `TableKey::is`, `CheckOther` and
/// `CheckNowhere` aren't violated.
#[test]
fn a_check_by_a_number_lets_nothing_pass() {
    let extension = EXTENSION.replace("CLASH", "");
    let check = |name: &str, record: &str, value: i32| {
        format!(
            "    procedure {name}(var T: Record 50107; var Other: Record {record})\n    begin\n        \
             Other.TestField(Kind, {value});\n        T.Flag := true;\n        T.Modify();\n    end;\n"
        )
    };
    let code = [
        "namespace One;\ncodeunit 50319 \"Check\"\n{\n",
        &check("CheckOther", "50109", 1),
        &check("CheckNowhere", "59999", 1),
        &check("CheckValue", "50107", 2),
        "    procedure CheckLater(var T: Record 50107)\n    begin\n        T.Flag := true;\n        \
         T.TestField(Kind, 1);\n        T.Modify();\n    end;\n",
        &check("CheckSame", "50107", 1),
        // alc 18.0.41 refuses the quoted number (AL0806).
        &check("CheckQuoted", "\"50107\"", 1),
        &check("CheckTemporary", "50107 temporary", 1),
        // Of its two writes one has the check by number, the other an undecided call.
        "    procedure CheckPartly(var T: Record 50107)\n    begin\n        case T.No of\n            'A':\n                \
         begin\n                    Sure(T);\n                    T.Flag := true;\n                \
         end;\n            'B':\n                begin\n                    Guard(T, T.Kind * 2);\n                    \
         T.Flag := true;\n                end;\n        end;\n    end;\n\n    procedure Sure(var T: Record \
         50107)\n    begin\n        T.TestField(Kind, 1);\n    end;\n\n    procedure Guard(var T: Record 50107; X: \
         Text)\n    begin\n        T.TestField(Kind, 1);\n    end;\n\n    procedure Guard(var T: Record 50107; X: \
         Integer)\n    begin\n        T.TestField(Kind, 1);\n    end;\n",
        "}\n",
    ]
    .concat();
    let other = "namespace One;\ntable 50109 \"Other\"\n{\n    fields { field(1; No; Code[20]) { } field(2; Kind; \
                 Integer) { } }\n    keys { key(PK; No) { } }\n}\n";
    let right = [
        ("CheckOther", "violated"),
        ("CheckNowhere", "violated"),
        ("CheckValue", "violated"),
        ("CheckLater", "violated"),
        ("SetPlain", "violated"),
        ("CheckSame", "unknown"),
        ("CheckQuoted", "unknown"),
        ("CheckTemporary", "unknown"),
        ("CheckPartly", "unknown"),
        ("SetChecked", "unknown"),
    ];
    let of_number = SECOND.replace("50207 \"Batch\"", "50107 \"Else\"");
    let of_digits = SECOND.replace("50207 \"Batch\"", "50207 \"50107\"");
    assert_ne!(of_number, SECOND);
    assert_ne!(of_digits, SECOND);
    let mut wrong = Vec::new();
    for (what, second) in [
        ("one table", "namespace Two;\n"),
        ("a package that isn't loaded", "namespace Two;\n"),
        ("two tables", SECOND),
        ("two of the number", &*of_number),
        ("a table named by the digits", &*of_digits),
    ] {
        let t = workspace(second, &[&extension, USE, &code, other]);
        if what == "a package that isn't loaded" {
            let at = t.path().join("ws/app.json");
            let app = std::fs::read_to_string(&at).unwrap();
            let more = "\"dependencies\":[{\"id\":\"12011201-0000-4000-8000-000000001205\",\"name\":\
                        \"Missing\",\"publisher\":\"t\",\"version\":\"1.0.0.0\"},";
            let with = app.replace("\"dependencies\":[", more);
            assert_ne!(with, app);
            std::fs::write(at, with).unwrap();
        }
        let got = pins(&t, &right.map(|(r, _)| (r, "Flag")), "kind <> 1");
        for ((routine, right), got) in right.iter().zip(got) {
            if *right != got {
                wrong.push(format!("{what}: {routine}: {got}, not {right}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What `policy check` says of each routine for a pin on the field: a write only after a `TestField`, the
/// one with `atoms` when they are given.
fn pins(t: &tempfile::TempDir, writers: &[(&str, &str)], atoms: &str) -> Vec<&'static str> {
    let mut policy = String::from("version: 2\nrules:\n");
    for (routine, field) in writers {
        policy.push_str(&format!(
            "  - id: pin-{}\n    severity: medium\n    onUnknown: fail-open\n    when:\n      routine.name: \
             {routine}\n      write.table: Batch\n      write.field: {field}\n    requires:\n      rule.kind: \
             TestField\n",
            routine.to_ascii_lowercase()
        ));
        if !atoms.is_empty() {
            policy.push_str(&format!("      rule.atoms: \"{atoms}\"\n"));
        }
    }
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
    let rules = v["ruleSummaries"].as_array().unwrap();
    let said = |(routine, _): &(&str, &str)| {
        let id = format!("pin-{}", routine.to_ascii_lowercase());
        let s = rules.iter().find(|s| s["ruleId"] == id).unwrap();
        match (&s["routinesMatched"], &s["routinesSkippedUnknown"]) {
            (m, _) if *m != 0 => "violated",
            (_, u) if *u != 0 => "unknown",
            _ => "passed",
        }
    };
    writers.iter().map(said).collect()
}

/// A key that the table may have: `d5` gives no advice, as with one table, and `query touches` names the
/// key as a possible one.
///
/// DISCRIMINATION: without `possible_keys` in `d5`, it advises with two tables; without them in
/// `table_keys_line` and in the field answer, the texts and `possibleKeys` lack the key.
#[test]
fn a_key_that_the_table_may_have_counts_and_is_named() {
    let extension = EXTENSION.replace("CLASH", "");
    // The extension's last brace.
    let end = extension.rfind('}').unwrap();
    let mut keyed = extension.clone();
    keyed.insert_str(end, "    keys { key(ByFlag; Flag, Grade) { } }\n");
    assert_ne!(keyed, extension);
    let both = "namespace One;\ncodeunit 50320 \"Both\"\n{\n    procedure SetBoth()\n    var\n        T: Record \
                50107;\n    begin\n        if T.FindSet(true) then\n            repeat\n                T.Flag := \
                true;\n                T.Grade := T.Grade::B;\n                T.Modify();\n            until \
                T.Next() = 0;\n    end;\n}\n";
    let possible = "possible keys, of an extension that may extend another table of the name: (\"Flag\", \
                    \"Grade\"; from tableextension \"E\")";
    let table = "12011201-0000-4000-8000-000000001203/table/50107";
    for (second, open) in [("namespace Two;\n", false), (SECOND, true)] {
        let plain = workspace(second, &[&extension, both]);
        let advised = findings(&plain.path().join("ws"));
        assert!(short(&advised).contains("d5 SetBoth"), "{advised:#?}");
        let t = workspace(second, &[&keyed, both]);
        let got = findings(&t.path().join("ws"));
        assert!(!short(&got).contains("d5 SetBoth"), "{got:#?}");

        let ws = t.path().join("ws");
        let ws = ws.to_str().unwrap();
        let field = ["query", "touches", ws, "--table", table, "--field", "Grade"];
        let whole = ["query", "touches", ws, "--table", table];
        for args in [&field[..], &whole[..]] {
            let text = text(args);
            assert_eq!(text.contains(possible), open, "{args:?}: {text}");
            assert!(!text.contains("holding the field: none\n"), "{text}");
        }
        let v = alsem(&[&field[..], &["--format", "json"]].concat());
        let (own, may) = (&v["payload"]["declaredKeys"], &v["payload"]["possibleKeys"]);
        let key = serde_json::json!([{"fields": ["Flag", "Grade"], "declaredBy": "E"}]);
        assert_eq!(own.as_array().unwrap().is_empty(), open, "{own}");
        assert_eq!(*may, if open { key } else { serde_json::Value::Null });
    }
}

fn text(args: &[&str]) -> String {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()
}

/// Two extensions, one of each table, declare a field of one name, or give one number to two names. An
/// answer about the field counts both, and shows that the other one is there.
///
/// DISCRIMINATION: with `is_number` in `field_touches` asking the first field's number only, `ByNumber` is
/// missing; without its test of the table's own numbers, `ByNumber` stays with `Amount`; without `others`
/// there, nothing names field 50130; with the writers' name compared exactly in `explain::resolve_field` or
/// in `emit_policy`, the question by number 50130 shows no writer, in `RulesIndex::field` no rule; without
/// the question in `explain::find_field` whose number it is, `explain` answers for `Flag` alone.
#[test]
fn a_field_that_two_extensions_may_add_is_answered_for_both() {
    let extension = EXTENSION.replace("CLASH", "");
    let other = |field: &str| {
        format!(
            "namespace Ext;\nusing Two;\ntableextension 50130 \"E3\" extends \"Batch\"\n{{\n    fields {{ {field} \
             }}\n}}\n"
        )
    };
    let code = "namespace One;\ncodeunit 50321 \"Numbers\"\n{\n    procedure ByNumber()\n    var\n        R: \
                RecordRef;\n        F: FieldRef;\n    begin\n        R.Open(50107);\n        F := \
                R.Field(50130);\n        F.Value := 1;\n        R.Modify();\n    end;\n\n    procedure \
                SetSpelled(var T: Record 50107)\n    begin\n        T.FLAG := true;\n        T.Modify();\n    \
                end;\n}\n";
    let table = "12011201-0000-4000-8000-000000001203/table/50107";
    let t = workspace(
        SECOND,
        &[
            &extension,
            USE,
            code,
            &other("field(50130; FLAG; Integer) { }"),
        ],
    );
    let ws = t.path().join("ws");
    let ws = ws.to_str().unwrap();
    let also = "another extension declares a field of the name too, as 50130 Integer (Normal)";
    let touches = text(&["query", "touches", ws, "--table", table, "--field", "Flag"]);
    for part in ["ByNumber", "SetSpelled", "SetPlain", also] {
        assert!(touches.contains(part), "{part} is missing: {touches}");
    }
    let explain = text(&["explain", ws, "--table", table, "--field", "Flag"]);
    for part in ["SetSpelled", "SetPlain", also] {
        assert!(explain.contains(part), "{part} is missing: {explain}");
    }
    // The other extension spells the name `FLAG`: asked by its number, the same writers.
    let by_number = ["explain", ws, "--table", table, "--field", "50130"];
    let explain = text(&by_number);
    for part in ["SetSpelled", "SetPlain", "as 50110 Boolean (Normal)"] {
        assert!(explain.contains(part), "{part} is missing: {explain}");
    }

    // A check counts for a rule only on a record declared by the table's name (ENG-1288), and the name
    // decides only with the other table `Removed`.
    let gone = SECOND.replacen('{', "{\n    ObsoleteState = Removed;", 1);
    let named = USE.replace("Record 50107", "Record \"Batch\"");
    let flag = other("field(50130; FLAG; Integer) { }");
    let named = workspace(&gone, &[&extension, &named, &flag]);
    let named = named.path().join("ws");
    let named = named.to_str().unwrap();
    let by_number = ["explain", named, "--table", table, "--field", "50130"];
    let rules = text(&[&by_number[..], &["--emit-policy"]].concat());
    assert!(rules.contains("SetChecked"), "{rules}");
    let v = alsem(&[&by_number[..], &["--format", "json"]].concat());
    let writers = v["field"]["writers"].as_array().unwrap();
    let checked = writers
        .iter()
        .find(|w| w["routine"].as_str().unwrap().contains("SetChecked"));
    let rules = &checked.unwrap()["sites"][0]["rules"];
    assert_eq!(rules.as_array().unwrap().len(), 1, "{v}");

    // The number is another field of the table itself, so `ByNumber` doesn't write `Flag`.
    let own = TABLES.replacen(
        "field(2; Kind; Integer) { }",
        "field(2; Kind; Integer) { } field(50130; Amount; Integer) { }",
        1,
    );
    assert_ne!(own, TABLES);
    std::fs::write(t.path().join("ws/tables.al"), own).unwrap();
    let touches = text(&["query", "touches", ws, "--table", table, "--field", "Flag"]);
    assert!(touches.contains("SetSpelled"), "{touches}");
    assert!(!touches.contains("ByNumber"), "{touches}");
    // Its own only in some builds, under another name in each: it may write any of the three.
    let some = TABLES.replacen(
        "field(2; Kind; Integer) { }",
        "field(2; Kind; Integer) { }\n#if X\n    field(50130; Amount; Integer) { }\n#else\n    \
         field(50130; Total; Integer) { }\n#endif\n   ",
        1,
    );
    std::fs::write(t.path().join("ws/tables.al"), some).unwrap();
    for field in ["Flag", "Amount", "Total"] {
        let touches = text(&["query", "touches", ws, "--table", table, "--field", field]);
        assert!(touches.contains("ByNumber"), "{field}: {touches}");
    }

    let t = workspace(
        SECOND,
        &[&extension, USE, &other("field(50110; Colour; Integer) { }")],
    );
    let ws = t.path().join("ws");
    let ws = ws.to_str().unwrap();
    for (args, right) in [
        (&["explain", ws][..], "may be Flag or Colour; pass its name"),
        (&["query", "touches", ws][..], "50110 \"Colour\""),
    ] {
        let text = text(&[args, &["--table", table, "--field", "50110"]].concat());
        assert!(text.contains(right), "{args:?}: {text}");
    }
}

/// The second app has its own extension, and a formula there names that one's field: the app doesn't see the
/// first app's extension. The question about the field lists the formula all the same.
///
/// DISCRIMINATION: with the first declaration of the name alone in `declared_refs::judge`, it is missing.
#[test]
fn a_formula_that_names_the_other_extensions_field_is_listed() {
    let extension = EXTENSION.replace("CLASH", "");
    let second = format!(
        "{SECOND}tableextension 50230 \"D3\" extends \"Batch\"\n{{\n    fields {{ field(50230; FLAG; Integer) {{ }} \
         }}\n}}\ntable 50208 \"Batch Sum\"\n{{\n    fields\n    {{\n        field(1; No; Code[20]) {{ }}\n        \
         field(2; Got; Integer) {{ FieldClass = FlowField; CalcFormula = lookup(\"Batch\".FLAG where(No = \
         field(No))); }}\n    }}\n    keys {{ key(PK; No) {{ }} }}\n}}\n"
    );
    let t = workspace(&second, &[&extension, USE]);
    let ws = t.path().join("ws");
    let ws = ws.to_str().unwrap();
    let table = "12011201-0000-4000-8000-000000001204/table/50207";
    for args in [
        &["query", "touches", ws][..],
        &["explain", ws, "--detail"][..],
    ] {
        let text = text(&[args, &["--table", table, "--field", "Flag"]].concat());
        assert!(text.contains("Batch Sum"), "{args:?}: {text}");
    }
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
