//! ENG-1160: the guards that tell a temporary record from a stored one, at a table event's subscriber
//! (`if Rec.IsTemporary() then exit;`) and at the start of any procedure (`if not R.IsTemporary() then
//! exit;`). With an `#if` inside the condition neither rules a write out: another build may ask less of
//! the record. Without one, each answer is pinned, so a fix can't make them more careful unnoticed.

use std::fmt::Write as _;
use std::process::Command;

const FIELDS: &str =
    "fields { field(1; K; Integer) { } field(2; V; Integer) { } } keys { key(PK; K) { } }";

/// A subscriber's guard, the statements it runs, and the answers for "GT Log" when the asked procedure
/// deletes: its own temporary record, one it hands over, a stored one it hands over, both handed over.
/// `Flag` is a global nobody sets.
const SUBSCRIBERS: &[(&str, &str, &str)] = &[
    ("Plain", "if Rec.IsTemporary() then exit; WORK", "nnyy"),
    (
        "Rebound",
        "if Rec.IsTemporary() then exit; Rec := Other; WORK",
        "nnyy",
    ),
    // ENG-1156: beside a second condition, or after another exit.
    (
        "OrFlag",
        "if Rec.IsTemporary() or Flag then exit; WORK",
        "nnyy",
    ),
    (
        "Second",
        "if Flag then exit; if Rec.IsTemporary() then exit; WORK",
        "nnyy",
    ),
    // The write stands in a guard's condition, where every operand runs, or before the guard.
    (
        "OrTell",
        "if Rec.IsTemporary() or Work.Tell() then exit;",
        "yyyy",
    ),
    (
        "TellFirst",
        "if Work.Tell() then exit; if Rec.IsTemporary() then exit;",
        "yyyy",
    ),
    (
        "ElseExit",
        "if Flag then begin WORK end else exit; if Rec.IsTemporary() then exit;",
        "yyyy",
    ),
    // The temporary record gets to the write.
    (
        "AndFlag",
        "if Rec.IsTemporary() and Flag then exit; WORK",
        "yyyy",
    ),
    (
        "Before",
        "WORK if Rec.IsTemporary() then exit; WORK",
        "yyyy",
    ),
    (
        "OtherRec",
        "if Stored.IsTemporary() then exit; WORK",
        "yyyy",
    ),
    (
        "InIf",
        "if Flag then if Rec.IsTemporary() then exit; WORK",
        "yyyy",
    ),
    // It doesn't, and the answer is more careful than it need be.
    (
        "InLoop",
        "repeat if Rec.IsTemporary() then exit; WORK until true;",
        "yyyy",
    ),
    ("Around", "if not Rec.IsTemporary() then WORK", "yyyy"),
    (
        "ElseArm",
        "if Rec.IsTemporary() then exit else WORK",
        "yyyy",
    ),
    (
        "OrElseArm",
        "if Rec.IsTemporary() or Flag then exit else WORK",
        "yyyy",
    ),
    ("IsFalse", "if Rec.IsTemporary() = false then WORK", "yyyy"),
    // An `#if` around the whole guard.
    (
        "IfAround",
        "#if X\nif Rec.IsTemporary() then exit;\n#else\nif Flag then exit;\n#endif\nWORK",
        "yyyy",
    ),
    // One inside its condition.
    (
        "IfNot",
        "if\n#if X\nnot\n#endif\nRec.IsTemporary() then exit; WORK",
        "yyyy",
    ),
    (
        "IfTail",
        "if (Rec.IsTemporary()\n#if X\nand Flag\n#endif\n) then exit; WORK",
        "yyyy",
    ),
    (
        "IfArm",
        "if\n#if X\nRec.IsTemporary()\n#else\nFlag\n#endif\nthen exit; WORK",
        "yyyy",
    ),
];

/// A procedure's guard, and the answers for the record's own table when the procedure gets: a temporary
/// record, a stored one, a stored one by value. The write to "GT Log" that follows stays for each.
const PROCEDURES: &[(&str, &str, &str)] = &[
    ("Plain", "if not R.IsTemporary() then exit;", "nnn"),
    ("ExitFalse", "if R.IsTemporary() = false then exit;", "nnn"),
    ("FalseExit", "if false = R.IsTemporary() then exit;", "nnn"),
    ("NoParens", "if not R.IsTemporary then exit;", "nnn"),
    ("Err", "if not R.IsTemporary() then Error('x');", "nnn"),
    (
        "InBegin",
        "if (not R.IsTemporary()) then begin exit; end;",
        "nnn",
    ),
    (
        "Rebound",
        "if not R.IsTemporary() then exit; R := Other;",
        "nnn",
    ),
    (
        "Copied",
        "if not R.IsTemporary() then exit; R.Copy(OtherTemp, true);",
        "nnn",
    ),
    // The stored record gets to the write.
    (
        "AndFlag",
        "if not R.IsTemporary() and Flag then exit;",
        "nyy",
    ),
    (
        "AndErr",
        "if not R.IsTemporary() and Flag then Error('x');",
        "nyy",
    ),
    (
        "Before",
        "R.Modify(); if not R.IsTemporary() then exit;",
        "nyy",
    ),
    (
        "OtherRec",
        "if not OtherTemp.IsTemporary() then exit;",
        "nyy",
    ),
    (
        "InIf",
        "if Flag then if not R.IsTemporary() then exit;",
        "nyy",
    ),
    // Another stored record of the same table is written.
    (
        "OtherWritten",
        "if not R.IsTemporary() then exit; Other.Modify();",
        "yyy",
    ),
    // It doesn't, and the answer is more careful than it need be.
    ("OrFlag", "if not R.IsTemporary() or Flag then exit;", "nyy"),
    // An `#if` around the whole guard.
    (
        "IfAround",
        "#if X\nif not R.IsTemporary() then exit;\n#endif\n",
        "nyy",
    ),
    // One inside its condition. `unknown` for the temporary record too: the condition may call something in
    // the arm that is not read (ENG-78).
    (
        "IfTail",
        "if (not R.IsTemporary()\n#if X\nand Flag\n#endif\n) then exit;",
        "uyy",
    ),
    (
        "IfArm",
        "if\n#if X\nnot R.IsTemporary()\n#else\nFlag\n#endif\nthen exit;",
        "uyy",
    ),
    (
        "IfErrArm",
        "if\n#if X\nnot R.IsTemporary()\n#else\nFlag\n#endif\nthen Error('x');",
        "uyy",
    ),
];

/// ENG-78: the parameters of a procedure, what its caller hands over, its body, and the answers for
/// `writes-table` and `may-commit`. `Work.Change()` and `Works()` write and commit, `Idle()` does nothing,
/// `Other` is a global nobody sets.
const STATEMENTS: &[(&str, &str, &str, &str, &str)] = &[
    // No `#if`: the value handed over decides.
    (
        "Exit",
        "Flag: Boolean",
        "true",
        "if Flag then exit; Work.Change();",
        "no",
    ),
    (
        "Run",
        "Flag: Boolean",
        "false",
        "if Flag then Work.Change();",
        "no",
    ),
    (
        "Num",
        "N: Integer",
        "1",
        "if N = 1 then exit; Work.Change();",
        "no",
    ),
    (
        "Text",
        "S: Text",
        "'a'",
        "if S = 'a' then exit; Work.Change();",
        "no",
    ),
    ("None", "Flag: Boolean", "true", "if Idle() then;", "no"),
    ("Calls", "Flag: Boolean", "true", "if Works() then;", "yes"),
    // An `#if` that is not inside a statement, so every arm is read.
    (
        "WholeStmt",
        "Flag: Boolean",
        "true",
        "\n#if X\nif Idle() then;\n#else\nOther := Idle();\n#endif\nif Flag then exit; Work.Change();",
        "no",
    ),
    (
        "WholeGuard",
        "Flag: Boolean",
        "true",
        "\n#if X\nif Flag then exit;\n#endif\nWork.Change();",
        "yes",
    ),
    (
        "InBlock",
        "Flag: Boolean",
        "true",
        "if not Flag then begin\n#if X\nWork.Change();\n#endif\nend;",
        "no",
    ),
    (
        "InExit",
        "Flag: Boolean",
        "true",
        "if Flag then begin\n#if X\nif Idle() then;\n#endif\nexit; end; Work.Change();",
        "no",
    ),
    (
        "InElse",
        "Flag: Boolean",
        "true",
        "if Flag then Other := true else begin\n#if X\nWork.Change();\n#endif\nend;",
        "no",
    ),
    (
        "InWhile",
        "Flag: Boolean",
        "false",
        "while Flag do begin\n#if X\nWork.Change();\n#endif\nend;",
        "no",
    ),
    (
        "InRepeat",
        "Flag: Boolean",
        "true",
        "repeat\n#if X\nif Idle() then;\n#endif\nuntil true;",
        "no",
    ),
    (
        "CaseArms",
        "N: Integer",
        "1",
        "case N of\n#if X\n1: if Idle() then;\n#endif\n2: exit; end;",
        "no",
    ),
    (
        "CaseLabels",
        "N: Integer",
        "1",
        "case N of\n#if X\n1,\n#endif\n2: exit; end;",
        "no",
    ),
    (
        "CaseBody",
        "N: Integer",
        "1",
        "case N of 1: begin\n#if X\nif Idle() then;\n#endif\nend; end;",
        "no",
    ),
    (
        "Pragma",
        "Flag: Boolean",
        "true",
        "Take(\n#pragma warning disable AA0001\nIdle()\n#pragma warning restore AA0001\n);",
        "no",
    ),
    // One that splits an `if` from its branch: read whole, and no guard is trusted (ENG-14).
    (
        "SplitIf",
        "Flag: Boolean",
        "true",
        "\n#if X\nif Flag then\n#endif\nif Idle() then;",
        "no",
    ),
    (
        "SplitBegin",
        "Flag: Boolean",
        "true",
        "\n#if X\nif Flag then begin\n#else\nif not Flag then begin\n#endif\nif Idle() then; end;",
        "no",
    ),
    // One inside a guard on the value handed over: some build writes.
    (
        "IExit",
        "Flag: Boolean",
        "true",
        "if (Flag\n#if X\nand Other\n#endif\n) then exit; Work.Change();",
        "unknown",
    ),
    (
        "IExitNot",
        "Flag: Boolean",
        "true",
        "if\n#if X\nnot\n#endif\nFlag then exit; Work.Change();",
        "unknown",
    ),
    (
        "IExitArm",
        "Flag: Boolean",
        "true",
        "if\n#if X\nFlag\n#else\nOther\n#endif\nthen exit; Work.Change();",
        "unknown",
    ),
    (
        "INotExit",
        "Flag: Boolean",
        "false",
        "if (not Flag\n#if X\nand Other\n#endif\n) then exit; Work.Change();",
        "unknown",
    ),
    (
        "IRun",
        "Flag: Boolean",
        "false",
        "if (Flag\n#if X\nor not Other\n#endif\n) then Work.Change();",
        "unknown",
    ),
    (
        "IRunNot",
        "Flag: Boolean",
        "false",
        "if\n#if X\nnot\n#endif\nFlag then Work.Change();",
        "unknown",
    ),
    (
        "IRunArm",
        "Flag: Boolean",
        "false",
        "if\n#if X\nFlag\n#else\nnot Other\n#endif\nthen Work.Change();",
        "unknown",
    ),
    (
        "INum",
        "N: Integer",
        "1",
        "if ((N = 1)\n#if X\nand Other\n#endif\n) then exit; Work.Change();",
        "unknown",
    ),
    (
        "INumLit",
        "N: Integer",
        "1",
        "if N =\n#if X\n1\n#else\n2\n#endif\nthen exit; Work.Change();",
        "unknown",
    ),
    (
        "IText",
        "S: Text",
        "'a'",
        "if ((S = 'a')\n#if X\nand Other\n#endif\n) then exit; Work.Change();",
        "unknown",
    ),
    (
        "IErr",
        "Flag: Boolean",
        "true",
        "if (Flag\n#if X\nand Other\n#endif\n) then Error('x'); Work.Change();",
        "unknown",
    ),
    (
        "IElse",
        "Flag: Boolean",
        "true",
        "if (Flag\n#if X\nand Other\n#endif\n) then exit else Work.Change();",
        "unknown",
    ),
    (
        "IWhile",
        "Flag: Boolean",
        "false",
        "while (Flag\n#if X\nor not Other\n#endif\n) do begin Work.Change(); exit; end;",
        "unknown",
    ),
    (
        "IAssign",
        "Flag: Boolean",
        "true",
        "Flag := (Flag\n#if X\nand Other\n#endif\n); if Flag then exit; Work.Change();",
        "unknown",
    ),
    (
        "IInner",
        "Flag: Boolean",
        "true",
        "if Idle() then begin if (Flag\n#if X\nand Other\n#endif\n) then exit; Work.Change(); end;",
        "unknown",
    ),
    (
        "IInArm",
        "Flag: Boolean",
        "true",
        "\n#if Y\nif (Flag\n#if X\nand Other\n#endif\n) then exit;\n#else\nexit;\n#endif\nWork.Change();",
        "unknown",
    ),
    (
        "IBare",
        "Flag: Boolean",
        "true",
        "if Flag\n#if X\nand Other\n#endif\nthen exit; Work.Change();",
        "unknown",
    ),
    // A call in the arm that is not read.
    (
        "CBare",
        "Flag: Boolean",
        "true",
        "if Idle()\n#if X\nor Works()\n#endif\nthen;",
        "unknown",
    ),
    (
        "CCondElse",
        "Flag: Boolean",
        "true",
        "if\n#if X\nIdle()\n#else\nWorks()\n#endif\nthen;",
        "unknown",
    ),
    (
        "CCondTail",
        "Flag: Boolean",
        "true",
        "if (Idle()\n#if X\nor Works()\n#endif\n) then;",
        "unknown",
    ),
    (
        "CWhile",
        "Flag: Boolean",
        "true",
        "while\n#if X\nIdle()\n#else\nWorks()\n#endif\ndo exit;",
        "unknown",
    ),
    (
        "CUntil",
        "Flag: Boolean",
        "true",
        "repeat Other := true; until (Other\n#if X\nor Works()\n#endif\n);",
        "unknown",
    ),
    (
        "CCase",
        "Flag: Boolean",
        "true",
        "case\n#if X\nIdle()\n#else\nWorks()\n#endif\nof true: exit; end;",
        "unknown",
    ),
    (
        "CCaseTail",
        "Flag: Boolean",
        "true",
        "case (Idle()\n#if X\nor Works()\n#endif\n) of true: exit; end;",
        "unknown",
    ),
    (
        "CAssign",
        "Flag: Boolean",
        "true",
        "Other :=\n#if X\nIdle()\n#else\nWorks()\n#endif\n;",
        "unknown",
    ),
    (
        "CAssignTail",
        "Flag: Boolean",
        "true",
        "Other := (1 = 1)\n#if X\n#else\nand Works()\n#endif\n;",
        "unknown",
    ),
    (
        "CInCase",
        "N: Integer",
        "1",
        "case N of 1: Other :=\n#if X\nIdle()\n#else\nWorks()\n#endif\n; end;",
        "unknown",
    ),
    (
        "CLabel",
        "Flag: Boolean",
        "true",
        "case true of (Idle()\n#if X\nor Works()\n#endif\n): exit; end;",
        "unknown",
    ),
    (
        "CLabelMid",
        "Flag: Boolean",
        "true",
        "case true of Idle(),\n#if X\nWorks(),\n#endif\nOther: exit; end;",
        "unknown",
    ),
    (
        "CLabelPart",
        "Flag: Boolean",
        "true",
        "case true of\n#if X\nWorks() or\n#endif\nIdle(): exit; end;",
        "unknown",
    ),
    (
        "CField",
        "Flag: Boolean",
        "true",
        "Fields.Validate(V, 1);",
        "unknown",
    ),
];

const HANDED: [&str; 4] = ["Direct", "Passed", "PassedStored", "Both"];
const GIVEN: [&str; 3] = ["Temp", "Stored", "ByValue"];

fn source() -> String {
    let mut s = format!(
        "table 50100 \"GT Log\" {{ {FIELDS} }}
codeunit 50100 \"GT Work\"
{{
    procedure Change() var L: Record \"GT Log\"; begin L.ModifyAll(V, 1); end;
    procedure Tell(): Boolean begin Change(); exit(false); end;
}}
table 50101 \"GT Own\" {{ {FIELDS} }}
"
    );
    for (i, (name, body, _)) in SUBSCRIBERS.iter().enumerate() {
        let id = 50110 + i;
        let body = body.replace("WORK", "Work.Change();");
        let rec = format!("Record \"GT {name}\"");
        write!(
            s,
            "table {id} \"GT {name}\" {{ {FIELDS} }}
codeunit {id} \"GT Sub {name}\"
{{
    var Work: Codeunit \"GT Work\"; Flag: Boolean; Stored: Record \"GT Log\";
    procedure Direct() var T: {rec} temporary; begin T.Delete(); end;
    procedure Passed() var T: {rec} temporary; begin Empty(T); end;
    procedure PassedStored() var S: {rec}; begin Empty(S); end;
    procedure Both() var S: {rec}; T: {rec} temporary; begin Empty(T); Empty(S); end;
    local procedure Empty(var R: {rec}) begin R.Delete(); end;
    [EventSubscriber(ObjectType::Table, Database::\"GT {name}\", 'OnAfterDeleteEvent', '', false, false)]
    local procedure Deleted(var Rec: {rec}) var Other: {rec};
    begin
{body}
    end;
}}
"
        )
        .unwrap();
    }
    let rec = "Record \"GT Own\"";
    s.push_str(
        "codeunit 50102 \"GT Guard\"\n{\n    var Work: Codeunit \"GT Work\"; Flag: Boolean;\n",
    );
    for (name, guard, _) in PROCEDURES {
        // `OtherWritten` writes the other record only.
        let write = if *name == "OtherWritten" {
            ""
        } else {
            "R.Modify();"
        };
        let body = format!(
            "var Other: {rec}; OtherTemp: {rec} temporary;\n    begin\n{guard}\n        {write} \
             Work.Change();\n    end;"
        );
        write!(
            s,
            "    procedure {name}Temp() var T: {rec} temporary; begin {name}(T); end;
    procedure {name}Stored() var S: {rec}; begin {name}(S); end;
    procedure {name}ByValue() var S: {rec}; begin {name}Copy(S); end;
    procedure {name}(var R: {rec}) {body}
    procedure {name}Copy(R: {rec}) {body}
"
        )
        .unwrap();
    }
    s.push_str("}\n");
    s
}

/// The payload of each job's JSON answer, from one `alsem batch` on a project holding `source`. `WS` in a
/// job stands for the project's folder.
fn answers(source: &str, jobs: &[Vec<&str>]) -> Vec<serde_json::Value> {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"37373737-0000-4000-8000-000000001160","name":"GT","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("a.al"), source).unwrap();
    // Without it no question about sessions gets a `no`.
    std::fs::write(ws.join("roots.config.json"), r#"{"version":1,"roots":[]}"#).unwrap();
    let ws = ws.to_str().unwrap();
    let argv = |job: &Vec<&str>| {
        let words: Vec<_> = job
            .iter()
            .map(|w| if *w == "WS" { ws } else { w })
            .chain(["--format", "json"])
            .collect();
        serde_json::json!({ "argv": words })
    };
    let jobs = serde_json::json!({ "jobs": jobs.iter().map(argv).collect::<Vec<_>>() });
    let manifest = dir.path().join("jobs.json");
    std::fs::write(&manifest, jobs.to_string()).unwrap();
    let out_dir = dir.path().join("out");
    std::fs::create_dir(&out_dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("batch")
        .arg(&manifest)
        .arg("--out-dir")
        .arg(&out_dir)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (0..jobs["jobs"].as_array().unwrap().len())
        .map(|i| {
            let text = std::fs::read_to_string(out_dir.join(format!("0.{i}.stdout"))).unwrap();
            serde_json::from_str::<serde_json::Value>(&text).unwrap()["payload"].take()
        })
        .collect()
}

/// ENG-78: an `#if` inside a statement makes a `no` `unknown` and names the statement; one around whole
/// statements, in an inner block, around a `case`'s branches or among their labels takes no `no` away.
/// `query effects` and `digest` say so too where a call is missed.
#[test]
fn an_if_inside_a_statement_takes_the_no_away_and_is_named() {
    let mut s = format!(
        "table 50100 \"GT Log\" {{ {FIELDS} }}
codeunit 50100 \"GT Work\"
{{
    procedure Change() var L: Record \"GT Log\"; begin L.ModifyAll(V, 1); Commit(); end;
}}
table 50101 \"GT Fields\"
{{
    fields
    {{
        field(1; K; Integer) {{ }}
        field(2; V; Integer)
        {{
            trigger OnValidate() var Calls: Codeunit \"GT Calls\"; Other: Boolean;
            begin
                Other :=\n#if X\nCalls.Idle()\n#else\nCalls.Works()\n#endif\n;
            end;
        }}
    }}
    keys {{ key(PK; K) {{ }} }}
}}
codeunit 50101 \"GT Calls\"
{{
    var Work: Codeunit \"GT Work\"; Other: Boolean; Fields: Record \"GT Fields\";
    procedure Works(): Boolean begin Work.Change(); exit(true); end;
    procedure Idle(): Boolean begin exit(false); end;
    procedure Take(B: Boolean) begin end;
"
    );
    for (name, param, value, body, _) in STATEMENTS {
        write!(
            s,
            "    procedure Ask{name}() begin Do{name}({value}); end;
    local procedure Do{name}({param})
    begin
{body}
    end;
"
        )
        .unwrap();
    }
    s.push_str("}\n");

    let routines: Vec<String> = (STATEMENTS.iter())
        .map(|(name, ..)| format!("GT Calls::Ask{name}"))
        .collect();
    let jobs: Vec<Vec<&str>> = (routines.iter())
        .flat_map(|r| {
            [
                vec!["prove", "WS", r, "writes-table:GT Log"],
                vec!["prove", "WS", r, "may-commit"],
                vec!["query", "effects", "WS", "--routine", r],
                vec!["digest", "WS", "--routine", r],
            ]
        })
        .collect();
    let answers = answers(&s, &jobs);

    let mut wrong = Vec::new();
    for ((name, .., want), got) in STATEMENTS.iter().zip(answers.chunks(4)) {
        for (question, got) in ["writes-table", "may-commit"].iter().zip(got) {
            let answer = got["result"]["answer"].as_str().unwrap_or("no answer");
            if answer != *want {
                wrong.push(format!("{name} {question}: {answer}, want {want}"));
            }
        }
        // The statement's line, where the reason is due.
        for (command, got) in ["writes-table", "may-commit", "query effects", "digest"]
            .iter()
            .zip(got)
        {
            let text = got.to_string();
            let named = text.contains("an #if stands inside a statement at ws:a.al:");
            if named != (*want == "unknown") {
                wrong.push(format!("{name} {command}: names the #if: {named}"));
            }
            // Its line is the one after `begin` for this row.
            let head = s.find("local procedure DoIExit(").unwrap();
            let line = s[..head].matches('\n').count() + 3;
            if *name == "IExit" && !text.contains(&format!("at ws:a.al:{line},")) {
                wrong.push(format!("{name} {command}: another line than {line}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-78: a call the engine didn't read has no site to place, so it may commit between A and B.
#[test]
fn an_if_inside_a_statement_may_commit_between_two_sites() {
    for (tail, want) in [("", "no"), ("\n#if X\nor Works()\n#endif\n", "unknown")] {
        let s = format!(
            "table 50100 \"GT Log\" {{ {FIELDS} }}
codeunit 50101 \"GT Two\"
{{
    procedure Works(): Boolean begin Commit(); end;
    procedure Idle(): Boolean begin exit(false); end;
    procedure Both() var L: Record \"GT Log\"; Other: Boolean;
    begin
L.Insert();
Other := (Idle(){tail});
L.Modify();
    end;
}}
"
        );
        let line = |call: &str| {
            let at = s.find(call).unwrap();
            format!("a.al:{}", s[..at].matches('\n').count() + 1)
        };
        let (a, b) = (line("L.Insert()"), line("L.Modify()"));
        let job = vec![
            "prove",
            "WS",
            "GT Two::Both",
            "commit-between",
            "--after",
            &a,
            "--before",
            &b,
        ];
        let got = &answers(&s, &[job])[0];
        assert_eq!(got["result"]["answer"], want, "{got:#}");
    }
}

/// ENG-78: the two questions about callers that read no coverage. A caller's own statement, or one of what
/// it called first, may write in another build; one after the call does not matter. A `GuiAllowed` guard
/// with an `#if` in its condition stops no path.
#[test]
fn an_if_inside_a_callers_statement_keeps_its_answers_open() {
    const WRITES: &str = "\n#if X\nor Works()\n#endif\n";
    const OR: &str = "\n#if X\nor Other\n#endif\n";
    const SALES: &str = "((StrLen(CompanyName()) = 1) or (StrLen(CompanyName()) = 2))";
    const OWN: &str = "Inner();\nend;\nlocal procedure Inner() var T: Record \"GT Own\"; begin\n\
                       if GuiAllowed() then;\nwith T do\nif not Idle() andGAPGuiAllowed() then NAME();";
    let pending = "callers-have-pending-writes";
    let session = "callers-may-run-noninteractive";
    let rows = [
        (
            pending,
            "Plain",
            "Other := (Idle()); Plain();".to_string(),
            "no",
        ),
        (
            pending,
            "Own",
            format!("Other := (Idle(){WRITES}); Own();"),
            "unknown",
        ),
        (
            pending,
            "InCall",
            format!("if (Idle(){WRITES}) then InCall();"),
            "unknown",
        ),
        (pending, "Callee", "Hides(); Callee();".into(), "unknown"),
        (
            pending,
            "After",
            format!("After();\nOther := (Idle(){WRITES});"),
            "no",
        ),
        (
            pending,
            "InLoop",
            format!("repeat InLoop();\nOther := (Idle(){WRITES}); until Other;"),
            "unknown",
        ),
        (session, "Gui", "if GuiAllowed() then Gui();".into(), "no"),
        (
            session,
            "GuiBare",
            format!("if GuiAllowed(){OR}then GuiBare();"),
            "not no",
        ),
        (
            session,
            "GuiParen",
            format!("if (GuiAllowed(){OR}) then GuiParen();"),
            "not no",
        ),
        (
            session,
            "GuiNot",
            "if\n#if X\nnot\n#endif\nGuiAllowed() then GuiNot();".into(),
            "not no",
        ),
        (
            session,
            "GuiAnd",
            "if (Other\n#if X\n and GuiAllowed() and Other\n#endif\n) then GuiAnd();".into(),
            "not no",
        ),
        (
            session,
            "GuiElse",
            format!("if not GuiAllowed(){OR}then exit else GuiElse();"),
            "not no",
        ),
        // No `#if`: only a chain of `and` is sure.
        (
            session,
            "GuiOrLine",
            "if GuiAllowed() and Idle() or\nOther then GuiOrLine();".into(),
            "not no",
        ),
        (
            session,
            "GuiXor",
            "if GuiAllowed() and Idle() xor Other then GuiXor();".into(),
            "not no",
        ),
        (
            session,
            "GuiMixed",
            "if (GuiAllowed() and Idle()) or (Other and GuiAllowed()) then GuiMixed();".into(),
            "not no",
        ),
        (
            session,
            "GuiEqual",
            "if GuiAllowed() and Other = false then GuiEqual();".into(),
            "not no",
        ),
        (
            session,
            "GuiChain",
            "if (Idle() and\n(GuiAllowed)) and (Other or Idle()) then GuiChain();".into(),
            "no",
        ),
        // An `or` in its own parentheses leaves the chain sure (as in the Base App's sales line).
        (
            session,
            "GuiSales",
            format!("if {SALES} and GuiAllowed and not Idle() then GuiSales();"),
            "no",
        ),
        (
            session,
            "NoGuiSales",
            format!("if {SALES} and not Idle() then NoGuiSales();"),
            "not no",
        ),
        // The record's own `GuiAllowed()`, on a later line than the `if`.
        (
            session,
            "GuiOwn",
            OWN.replace("NAME", "GuiOwn").replace("GAP", "\n"),
            "not no",
        ),
        (
            session,
            "GuiOwnLine",
            OWN.replace("NAME", "GuiOwnLine").replace("GAP", " "),
            "not no",
        ),
        (
            session,
            "GuiLater",
            "if GuiAllowed() then;\nif not Idle() and\nGuiAllowed() then GuiLater();".into(),
            "no",
        ),
        (
            session,
            "GuiNotElse",
            "if not (GuiAllowed()) then exit else GuiNotElse();".into(),
            "no",
        ),
        // The `#if` splits the guard from what it guards.
        (
            session,
            "GuiSplit",
            "#if X\nif GuiAllowed() then begin\n#else\nif Other then begin\n#endif\nGuiSplit();\nend;"
                .into(),
            "not no",
        ),
        (
            session,
            "GuiArm",
            "if GuiAllowed() then\n#if X\nIdle();\nGuiArm();\n#else\nGuiArm();\n#endif".into(),
            "not no",
        ),
        // A loop further up runs the caller again.
        (
            pending,
            "InOuter",
            format!(
                "repeat Again(); until Other;\nend;\nlocal procedure Again() var Other: Boolean; \
                 begin\nInOuter();\nOther := (Idle(){WRITES});"
            ),
            "unknown",
        ),
    ];
    let mut s = format!(
        "table 50100 \"GT Log\" {{ {FIELDS} }}\ntable 50099 \"GT Own\" {{ {FIELDS} \
         procedure GuiAllowed(): Boolean begin exit(true); end; }}\n"
    );
    let mut jobs: Vec<(String, &str, &str)> = Vec::new();
    for (n, (question, name, body, want)) in rows.iter().enumerate() {
        write!(
            s,
            "codeunit {} \"GT {name}\"
{{
    Subtype = Install;
    Access = Internal;
    trigger OnInstallAppPerCompany() var Other: Boolean; begin
{body}
    end;
    local procedure {name}() begin end;
    local procedure Works(): Boolean var L: Record \"GT Log\"; begin L.Insert(); end;
    local procedure Idle(): Boolean begin exit(false); end;
    local procedure Hides() var Other: Boolean; begin Other := (Idle(){WRITES}); end;
}}
",
            50101 + n
        )
        .unwrap();
        jobs.push((format!("GT {name}::{name}"), *question, *want));
    }
    let asked: Vec<Vec<&str>> = (jobs.iter())
        .map(|(routine, question, _)| vec!["prove", "WS", routine, question, "--no-dependents"])
        .collect();
    let mut wrong = Vec::new();
    for ((routine, _, want), got) in jobs.iter().zip(answers(&s, &asked)) {
        let answer = got["result"]["answer"].as_str().unwrap_or("no answer");
        let right = match *want {
            "not no" => ["yes", "unknown"].contains(&answer),
            want => answer == want,
        };
        if !right {
            wrong.push(format!("{routine}: {answer}, want {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-432: an install trigger's body, which calls the procedure of the row's name, and the answer to
/// whether that procedure may run without a user. `Flag` is a variable nobody sets.
const PAST_A_GUI_CHECK: &[(&str, &str, &str)] = &[
    // Without a user the call is never reached.
    ("Bare", "if not GuiAllowed then exit; Bare();", "unknown"),
    (
        "Called",
        "if not GuiAllowed() then exit; Called();",
        "unknown",
    ),
    (
        "InBlock",
        "if not GuiAllowed() then begin Idle(); exit; end; InBlock();",
        "unknown",
    ),
    (
        "OrFlag",
        "if Flag or not GuiAllowed() then exit; OrFlag();",
        "unknown",
    ),
    (
        "ElseExit",
        "if GuiAllowed() then Idle() else exit; ElseExit();",
        "unknown",
    ),
    (
        "Raises",
        "if not GuiAllowed() then Error('x'); Raises();",
        "unknown",
    ),
    (
        "BothLeave",
        "if not GuiAllowed() then if Flag then exit else Error('x'); BothLeave();",
        "unknown",
    ),
    (
        "Breaks",
        "repeat if not GuiAllowed() then break; Breaks(); until Flag;",
        "unknown",
    ),
    (
        "Continues",
        "repeat if not GuiAllowed() then continue; Continues(); until Flag;",
        "unknown",
    ),
    (
        "Deeper",
        "if not GuiAllowed() then exit; if Flag then repeat Deeper(); until Flag;",
        "unknown",
    ),
    (
        "Equals",
        "if GuiAllowed() = false then exit; Equals();",
        "unknown",
    ),
    (
        "Differs",
        "if GuiAllowed() <> true then exit; Differs();",
        "unknown",
    ),
    (
        "OrElse",
        "if Flag or not GuiAllowed() then Idle() else OrElse();",
        "unknown",
    ),
    (
        "EachAnd",
        "if (Flag and GuiAllowed()) or (GuiAllowed() and not Flag) then EachAnd();",
        "unknown",
    ),
    ("InWhile", "while GuiAllowed() do InWhile();", "unknown"),
    (
        "ArmsLeave",
        "if not GuiAllowed() then\n#if X\nexit;\n#else\nError('x');\n#endif\nArmsLeave();",
        "unknown",
    ),
    (
        "InArm",
        "#if X\nif not GuiAllowed() then exit;\nInArm();\n#endif",
        "unknown",
    ),
    // Without a user the call may run, in some build at least.
    ("First", "First(); if not GuiAllowed() then exit;", "yes"),
    (
        "FirstPass",
        "repeat FirstPass(); if not GuiAllowed() then exit; until Flag;",
        "yes",
    ),
    (
        "TwoWays",
        "TwoWays(); if not GuiAllowed() then exit; TwoWays();",
        "yes",
    ),
    (
        "AndFlag",
        "if not GuiAllowed() and Flag then exit; AndFlag();",
        "yes",
    ),
    ("Stays", "if not GuiAllowed() then Idle(); Stays();", "yes"),
    (
        "NoElse",
        "if not GuiAllowed() then if Flag then exit; NoElse();",
        "yes",
    ),
    (
        "UserLeaves",
        "if GuiAllowed() then exit; UserLeaves();",
        "yes",
    ),
    (
        "InnerLoop",
        "repeat if not GuiAllowed() then break; until Flag; InnerLoop();",
        "yes",
    ),
    (
        "LoopInArm",
        "if not GuiAllowed() then repeat break; until Flag; LoopInArm();",
        "yes",
    ),
    (
        "InIf",
        "if Flag then begin if not GuiAllowed() then exit; end; InIf();",
        "yes",
    ),
    (
        "InCase",
        "case Flag of true: if not GuiAllowed() then exit; end; InCase();",
        "yes",
    ),
    (
        "OneBuild",
        "#if X\nif not GuiAllowed() then exit;\n#endif\nOneBuild();",
        "yes",
    ),
    (
        "OneBuildLeaves",
        "if not GuiAllowed() then begin\n#if X\nexit;\n#endif\nend;\nOneBuildLeaves();",
        "yes",
    ),
    (
        "OneBuildAsks",
        "if not GuiAllowed()\n#if X\nand Flag\n#endif\nthen exit;\nOneBuildAsks();",
        "yes",
    ),
    (
        "InCondition",
        "if not GuiAllowed() or Ask() then exit; end; local procedure Ask(): Boolean begin InCondition();",
        "yes",
    ),
    ("OrGui", "if Flag or GuiAllowed() then OrGui();", "yes"),
    (
        "OnlyWithout",
        "if not GuiAllowed() then OnlyWithout();",
        "yes",
    ),
    ("Tried", "if TryUser() then; Tried();", "yes"),
    (
        "OwnName",
        "Own(true); end; local procedure Own(GuiAllowed: Boolean) begin if not GuiAllowed then exit; OwnName();",
        "yes",
    ),
    ("NoCheck", "if Flag then exit; NoCheck();", "yes"),
    // Further up, and where the check stands below an unguarded call of the same procedure.
    (
        "Above",
        "if not GuiAllowed() then exit; Mid(); end; local procedure Mid() begin Above();",
        "unknown",
    ),
    (
        "Again",
        "Mid(); end; local procedure Mid() begin Again(); if not GuiAllowed() then exit; Mid();",
        "yes",
    ),
    (
        "Raised",
        "if not GuiAllowed() then exit; OnRaised(); end; [IntegrationEvent(false, false)] local \
         procedure OnRaised() begin",
        "unknown",
    ),
];

/// ENG-432: an entry that no user answers and that lies above such a check makes no `yes`, and is no
/// `no` either; the answer names the check. A page's action is no such entry, so there a `no` stays.
///
/// DISCRIMINATION: in `callers_context::eval_gui`, take 0 for `past`: every `unknown` row says `yes`.
#[test]
fn a_call_past_a_gui_check_is_no_witness() {
    let mut s = String::from(
        "page 50100 \"GT Page\" { actions { area(Processing) { action(Go) { trigger OnAction() var \
         W: Codeunit \"GT Shown\"; begin if not GuiAllowed() then exit; W.Shown(); end; } } } }\n\
         codeunit 50100 \"GT Shown\" { Access = Internal; procedure Shown() begin end; }\n",
    );
    let mut rows = vec![("GT Shown::Shown".to_string(), "no", 0)];
    for (n, (name, body, want)) in PAST_A_GUI_CHECK.iter().enumerate() {
        let subscriber = match *name {
            "Raised" => {
                "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"GT Raised\", 'OnRaised', '', false, false)]"
            }
            _ => "",
        };
        // The line the body starts on.
        let line = s.matches('\n').count() + 6;
        write!(
            s,
            "codeunit {} \"GT {name}\"
{{
    Subtype = Install;
    Access = Internal;
    trigger OnInstallAppPerCompany() var Flag: Boolean; begin
{body}
    end;
    {subscriber}
    local procedure {name}() begin end;
    local procedure Idle() begin end;
    [TryFunction]
    local procedure TryUser() begin if not GuiAllowed() then Error('x'); end;
}}
",
            50101 + n
        )
        .unwrap();
        rows.push((format!("GT {name}::{name}"), *want, line));
    }
    let question = "callers-may-run-noninteractive";
    let asked: Vec<Vec<&str>> = (rows.iter())
        .map(|(routine, ..)| vec!["prove", "WS", routine, question, "--no-dependents"])
        .collect();
    let mut wrong = Vec::new();
    for ((routine, want, line), got) in rows.iter().zip(answers(&s, &asked)) {
        let got = &got["result"];
        let answer = got["answer"].as_str().unwrap_or("no answer");
        if answer != *want {
            wrong.push(format!("{routine}: {answer}, want {want}"));
        }
        // An `unknown` says where the check is: on the body's first line, or the next in `#if X`.
        if *want == "unknown" {
            let named = got["unrecognizedGuards"][0].as_str().unwrap_or("none");
            let at = [line, &(line + 1)].map(|l| format!("a.al:{l}"));
            if !at.iter().any(|at| named.ends_with(at))
                || got["blockedByCounts"]["unrecognized-guard"] != 1
            {
                wrong.push(format!("{routine}: names {named}, want {at:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// ENG-432: checks that a run without a user gets past, because `Error` is a procedure of the program or
/// may be collected, or `GuiAllowed` is the program's own (in some build at least).
const PAST_NO_CHECK: &str = r#"
table 50100 "GO Field" { fields { field(1; K; Integer) { } field(2; GuiAllowed; Boolean) { } } }
table 50101 "GO Plain" { fields { field(1; K; Integer) { } } }
table 50102 "GO Own"
{
    fields { field(1; K; Integer) { } }
    procedure GuiAllowed(): Boolean begin exit(true); end;
}
table 50103 "GO Logs"
{
    fields { field(1; K; Integer) { } }
    var T: Codeunit "GO Target";
    procedure Error(Msg: Text) begin K += 1; end;
    procedure Go() begin if not GuiAllowed() then Error('x'); T.TableError(); end;
}
codeunit 50100 "GO Install"
{
    Subtype = Install;
    trigger OnInstallAppPerCompany()
    var
        Logs: Record "GO Logs"; E: Codeunit "GO Error"; B: Codeunit "GO One Build"; W: Codeunit "GO Way";
    begin
        Logs.Go(); E.Go(); E.InElse(); B.Go(); B.Asks();
        W.Collects(); W.CollectsBelow(); W.InWith(); W.WithField(); W.Nested(); W.Label(); W.Text(''); W.Plain();
    end;
}
codeunit 50101 "GO Error"
{
    var T: Codeunit "GO Target";
    procedure Go() begin if not GuiAllowed() then Error('x'); T.OwnError(); end;
    procedure InElse() begin if GuiAllowed() then T.Idle() else Error('x'); T.OwnErrorInElse(); end;
    local procedure Error(Msg: Text): Boolean begin exit(Msg <> ''); end;
}
codeunit 50102 "GO One Build"
{
    var T: Codeunit "GO Target";
#if X
    local procedure GuiAllowed(): Boolean begin exit(true); end;
    local procedure Error(Msg: Text) begin T.Idle(); end;
#endif
    procedure Go() begin if not GuiAllowed() then exit; T.OneBuildGui(); end;
    procedure Asks() begin if not GuiAllowed() then Error('x'); T.OneBuildError(); end;
}
codeunit 50103 "GO Way"
{
    var
        T: Codeunit "GO Target";
        NoUserErr: Label 'No user for %1';

    [ErrorBehavior(ErrorBehavior::Collect)]
    procedure Collects() begin if not GuiAllowed() then Error(ErrorInfo.Create('x', true)); T.Collected(); end;

    [ErrorBehavior(ErrorBehavior::Collect)]
    procedure CollectsBelow() begin Raise(); end;

    local procedure Raise() var E: ErrorInfo;
    begin
        E.Collectible := true;
        if not GuiAllowed() then begin T.Idle(); Error(E); end;
        T.CollectedAbove();
    end;

    procedure InWith() var R: Record "GO Own"; L: Record "GO Logs";
    begin
        with R do begin if not GuiAllowed() then exit; T.WithProcedure(); end;
        with L do begin if not GuiAllowed() then Error('x'); T.WithError(); end;
    end;

    procedure WithField() var R: Record "GO Field";
    begin
        R.GuiAllowed := true;
        with R do begin if not GuiAllowed then exit; T.WithField(); end;
        with R do if GuiAllowed then T.WithFieldAround();
    end;

    procedure Nested() var R: Record "GO Field"; P: Record "GO Plain";
    begin
        R.GuiAllowed := true;
        with R do with P do begin if not GuiAllowed then exit; T.NestedWith(); end;
    end;

    procedure Label() begin if not GuiAllowed() then Error(NoUserErr, 1); T.LabelError(); end;
    procedure Text(Msg: Text) begin if not GuiAllowed() then Error(Msg); T.TextError(); end;
    procedure Plain() var P: Record "GO Plain"; begin with P do begin if not GuiAllowed() then exit; T.WithPlain(); end; end;
}
codeunit 50104 "GO Target"
{
    Access = Internal;
    procedure Idle() begin end;
    procedure TableError() begin end;
    procedure OwnError() begin end;
    procedure OwnErrorInElse() begin end;
    procedure OneBuildGui() begin end;
    procedure OneBuildError() begin end;
    procedure Collected() begin end;
    procedure CollectedAbove() begin end;
    procedure WithProcedure() begin end;
    procedure WithError() begin end;
    procedure WithField() begin end;
    procedure WithFieldAround() begin end;
    procedure NestedWith() begin end;
    procedure LabelError() begin end;
    procedure TextError() begin end;
    procedure WithPlain() begin end;
}
"#;

/// ENG-432: past such a check the entry above stays a witness. The last three are the session's own check
/// and the platform's `Error` with a text, in the same program.
///
/// DISCRIMINATION, in `callers_gui_checks`: let `raises` take each call named `Error`: the `…Error…` and
/// `Collected…` rows say `unknown`. Let `own` be false: `OneBuildGui`, the `With…` rows but `WithError`,
/// and `NestedWith` do.
#[test]
fn a_check_that_a_run_without_a_user_gets_past_leaves_the_witness() {
    let yes = [
        "TableError",
        "OwnError",
        "OwnErrorInElse",
        "OneBuildGui",
        "OneBuildError",
        "Collected",
        "CollectedAbove",
        "WithProcedure",
        "WithError",
        "WithField",
        "WithFieldAround",
        "NestedWith",
    ];
    let unknown = ["LabelError", "TextError", "WithPlain"];
    let rows: Vec<(String, &str)> = (yes.iter().map(|n| (n, "yes")))
        .chain(unknown.iter().map(|n| (n, "unknown")))
        .map(|(n, want)| (format!("GO Target::{n}"), want))
        .collect();
    let question = "callers-may-run-noninteractive";
    let asked: Vec<Vec<&str>> = (rows.iter())
        .map(|(routine, _)| vec!["prove", "WS", routine, question, "--no-dependents"])
        .collect();
    let wrong: Vec<String> = (rows.iter().zip(answers(PAST_NO_CHECK, &asked)))
        .filter(|((_, want), got)| got["result"]["answer"] != *want)
        .map(|((routine, want), got)| {
            format!("{routine}: {}, want {want}", got["result"]["answer"])
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `prove … writes-table` gives each row's answer, and `query effects` lists the table as written unless
/// that answer is `no`.
///
/// DISCRIMINATION: see the ENG-1160 card; `varies_by_build` always false fails the three `If…` rows of
/// each table whose `#if` stands inside the condition.
#[test]
fn a_temporary_guard_holds_unless_an_if_stands_in_its_condition() {
    let mut asked: Vec<(String, &str, char)> = Vec::new();
    for (name, _, want) in SUBSCRIBERS {
        for (caller, want) in HANDED.iter().zip(want.chars()) {
            asked.push((format!("GT Sub {name}::{caller}"), "GT Log", want));
        }
    }
    for (name, _, want) in PROCEDURES {
        for (caller, want) in GIVEN.iter().zip(want.chars()) {
            asked.push((format!("GT Guard::{name}{caller}"), "GT Own", want));
        }
        asked.push((format!("GT Guard::{name}Temp"), "GT Log", 'y'));
    }

    let questions: Vec<String> = (asked.iter())
        .map(|(_, table, _)| format!("writes-table:{table}"))
        .collect();
    let jobs: Vec<Vec<&str>> = (asked.iter().zip(&questions))
        .flat_map(|((routine, ..), question)| {
            [
                vec!["prove", "WS", routine, question],
                vec!["query", "effects", "WS", "--routine", routine],
            ]
        })
        .collect();
    let answers = answers(&source(), &jobs);

    let mut wrong = Vec::new();
    for ((routine, table, want), got) in asked.iter().zip(answers.chunks(2)) {
        let want = match want {
            'n' => "no",
            'u' => "unknown",
            _ => "yes",
        };
        let (prove, query) = (&got[0], &got[1]);
        let got = prove["result"]["answer"].as_str().unwrap_or("no answer");
        if got != want {
            wrong.push(format!("{routine} {table}: prove {got}, want {want}"));
        }
        let tables = query["summary"]["byTable"]
            .as_array()
            .unwrap_or_else(|| panic!("{routine}: no tables: {query}"));
        let written = tables
            .iter()
            .any(|t| t["table"] == *table && t["first"]["literalRoute"]["status"] != "ruledOut");
        if written != (want == "yes") {
            wrong.push(format!(
                "{routine} {table}: query lists it as written: {written}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
