//! ENG-1026: every reader of "what may be written here", asked over every way to combine
//! - the record a routine is handed ([`RECORDS`]): declared `temporary` and temporary, temporary
//!   without the word, stored, not known (nobody is seen to call);
//! - who writes ([`WRITERS`]): the routine's code on that record, only a configured workflow's arm on
//!   a stored record of "MX Log", both, or both and the code's modify of a stored "MX Log" of its own;
//! - whether that record's table is the arm's.
//!
//! [`truth`] is read off the AL, not off the engine. Each answer has to be the one [`said`] pins,
//! which starts from the truth and names every place that says something else.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

const RECORDS: [char; 4] = ['T', 'V', 'S', 'U'];
const WRITERS: [char; 4] = ['C', 'A', 'B', 'O'];
const DETECTORS: [&str; 6] = [
    "d8-commit-in-transaction",
    "d9-transaction-span-summary",
    "d43-event-ishandled-skip",
    "d44-event-multi-subscriber-overlap",
    "d45-event-transitive-table-exposure",
    "d50-checked-run-implicit-commit",
];

#[derive(Clone, Copy)]
struct Cell {
    record: char,
    writer: char,
    /// The record is of "MX Log", the table the arm writes; else of "MX Side".
    same: bool,
}

impl Cell {
    fn all() -> impl Iterator<Item = Cell> {
        RECORDS.into_iter().flat_map(|record| {
            WRITERS.into_iter().flat_map(move |writer| {
                [true, false].map(|same| Cell {
                    record,
                    writer,
                    same,
                })
            })
        })
    }
    fn name(self) -> String {
        let table = if self.same { 'S' } else { 'O' };
        format!("{}{}{table}", self.record, self.writer)
    }
    fn code(self) -> bool {
        self.writer != 'A'
    }
    fn arm(self) -> bool {
        self.writer != 'C'
    }
    fn own(self) -> bool {
        self.writer == 'O'
    }
}

/// What the AL says of `ask` in `c`: "yes", "no", or "?" (a caller nobody sees, or whether the
/// workflow is configured, decides).
fn truth(ask: &str, c: Cell) -> &'static str {
    let handed = match c.record {
        'S' => "yes",
        'U' => "?",
        _ => "no",
    };
    let by_code = |on: bool| if c.code() && on { handed } else { "no" };
    // ... or another write of "MX Log": the arm's, or the code's own.
    let or_arm = |code: &'static str| match code {
        _ if c.own() => "yes",
        "no" if c.arm() => "?",
        _ => code,
    };
    match ask {
        // Any table at all, before the target runs.
        "caller" | "sibling" => or_arm(by_code(true)),
        // The target runs in the modify's own trigger: that is inside the write of a stored record.
        "table event" if c.record == 'S' => "yes",
        "table event" => or_arm(by_code(true)),
        // "MX Log"; d50 can say "?" too (a count beside its list).
        "writes log" | "d50" => or_arm(by_code(c.same)),
        // The arm never writes "MX Side".
        "writes side" => by_code(!c.same),
        // A row "only through a configured workflow" for "MX Log": in the routine itself the code
        // inserts only a record it is handed; its caller knows which. The arm's is an insert too, so
        // the code's own modify hides no row.
        "digest" | "explain" | "fingerprint" => ["no", "yes"][usize::from(c.arm())],
        "digest caller" | "explain caller" | "fingerprint caller" => {
            let by_code_too = c.same && c.code() && c.record == 'S';
            ["no", "yes"][usize::from(c.arm() && !by_code_too)]
        }
        // Three tables before a Commit in another routine: two of its own, and one more.
        "d8" => or_arm(by_code(true)),
        // "MX Log" is in the transaction / a second subscriber writes it.
        "d9" | "d44" | "d45" => or_arm(by_code(c.same)),
        // `IsHandled` skips a write that the subscriber does not make itself.
        "d43" => match or_arm(by_code(c.same)) {
            "yes" => "no",
            "no" => "yes",
            maybe => maybe,
        },
        other => panic!("{other}"),
    }
}

/// What the engine says where [`truth`] is not what it says.
fn said(ask: &str, c: Cell) -> &'static str {
    let truth = truth(ask, c);
    // Whether the code's write on the handed record is one of those asked about.
    let asked = c.code()
        && match ask {
            "caller" | "sibling" | "table event" | "d8" => true,
            "writes side" => !c.same,
            _ => c.same,
        };
    match ask {
        // Asked of the routine, whoever calls it.
        "writes log" | "writes side" if asked && truth == "no" => "?",
        // A firm "no" needs the word `temporary` too, and an event's record is never settled as one.
        "caller" if asked && truth == "no" && c.record == 'V' => "?",
        "sibling" | "table event" if truth == "no" => "?",
        // The detectors count a record not known as a stored one ...
        "d8" | "d9" | "d44" | "d45" | "d50" if asked && c.record == 'U' => "yes",
        // ... and so an `internal` event's without the word: only a `local` event's is ever proven
        // temporary (`event_param_temp`). WRONG, as before ENG-1026.
        "d44" | "d45" if asked && c.record == 'V' => "yes",
        "d43" if asked && c.record == 'V' => "no",
        // A finding is by code; what an arm adds is only counted, in the statistics.
        "d8" | "d9" | "d43" | "d44" | "d45" if truth == "?" => "no",
        _ => truth,
    }
}

/// The project: a dispatcher whose arm writes "MX Log" (and the tables of `events`' cells), and per
/// cell one codeunit, or with `events` one table whose event a subscriber takes.
fn project(dir: &Path, events: bool) {
    let mut al = String::from(
        r#"table 52902 "Workflow Step Instance" { fields { field(1; ID; Guid) { } field(2; "Function Name"; Code[128]) { } } }
table 52903 "Workflow Response" { fields { field(1; "Function Name"; Code[128]) { } } }
table 52910 "MX Log" { fields { field(1; K; Integer) { } } }
table 52911 "MX Side" { fields { field(1; K; Integer) { } } }
table 52912 "MX One" { fields { field(1; K; Integer) { } } }
table 52913 "MX Two" { fields { field(1; K; Integer) { } } }
codeunit 52914 "MX Nothing"
{
    trigger OnRun()
    begin
    end;
}
codeunit 52904 "Workflow Response Handling"
{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
    begin
        if not WorkflowResponse.Get(ResponseWorkflowStepInstance."Function Name") then
            exit;
        case WorkflowResponse."Function Name" of
            PostCode():
                PostIt();
        end;
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;
"#,
    );
    let cells: Vec<Cell> = Cell::all().collect();
    let (mut vars, mut writes) = (String::new(), String::new());
    for c in cells.iter().filter(|c| events && c.same) {
        let n = c.name();
        vars += &format!("        L{n}: Record \"MX {n}\";\n");
        writes += &format!("        L{n}.Insert();\n");
    }
    al += &format!(
        r#"
    local procedure PostIt()
    var
        Log: Record "MX Log";
{vars}    begin
        Log.Insert();
{writes}    end;
}}
codeunit 52905 "MX Roots"
{{
    procedure ArmRoot()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;

    procedure Own()
    var
        Log: Record "MX Log";
    begin
        Log.Modify();
    end;
}}
"#
    );
    for (i, c) in cells.into_iter().enumerate() {
        let (n, id) = (c.name(), 53000 + 10 * i);
        let table = match (events, c.same) {
            (true, _) => format!("MX {n}"),
            (_, true) => "MX Log".to_string(),
            _ => "MX Side".to_string(),
        };
        let word = if c.record == 'T' { " temporary" } else { "" };
        let rec = format!("var Rec: Record \"{table}\"{word}");
        // Who holds the record: its own variable, or a caller nobody sees (another app's).
        let access = if c.record == 'U' { "" } else { "internal " };
        let (takes, holds) = match c.record {
            'U' => (format!("var Buf: Record \"{table}\""), String::new()),
            'S' => (String::new(), format!("        Buf: Record \"{table}\";\n")),
            _ => (
                String::new(),
                format!("        Buf: Record \"{table}\" temporary;\n"),
            ),
        };
        let mut body = String::new();
        if c.code() {
            // In a table event's subscriber `Rec` is there already.
            body += if events {
                "        Rec.Delete();\n"
            } else {
                "        Rec.Insert();\n"
            };
        }
        if c.own() {
            body += "        Roots.Own();\n";
        }
        if c.arm() {
            body += "        Roots.ArmRoot();\n";
        }
        let body =
            format!("    var\n        Roots: Codeunit \"MX Roots\";\n    begin\n{body}    end;\n");
        let on = |event: &str| {
            format!(
                "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"MX {n}\", '{event}', '', false, false)]\n    local procedure"
            )
        };
        let goal = |k: usize| {
            format!(
                "codeunit {} \"MX Goal {n}{k}\"\n{{\n    internal procedure R()\n    begin\n    end;\n}}\n",
                id + k
            )
        };
        if events {
            al += &format!(
                r#"table {id} "{table}"
{{
    fields {{ field(1; K; Integer) {{ }} }}

    trigger OnModify()
    var
        Goal: Codeunit "MX Goal {n}1";
    begin
        Goal.R();
    end;
}}
codeunit {id} "MX Change {n}"
{{
    {access}procedure Change({takes})
    var
        N: Integer;
{holds}    begin
        Buf.Modify(true);
    end;

    [EventSubscriber(ObjectType::Table, Database::"{table}", 'OnBeforeModifyEvent', '', false, false)]
    local procedure Takes({rec})
{body}}}
{}"#,
                goal(1)
            );
            continue;
        }
        let (fill, next, before) = (on("OnFill"), on("OnNext"), on("OnBefore"));
        al += &format!(
            r#"codeunit {id} "MX {n}"
{{
    local procedure Save({rec})
{body}
    {access}procedure Caller({takes})
    var
        Goal: Codeunit "MX Goal {n}1";
{holds}    begin
        Save(Buf);
        Goal.R();
    end;

    procedure Checked({takes})
    var
        One: Record "MX One";
{holds}    begin
        One.Insert();
        Save(Buf);
        if Codeunit.Run(Codeunit::"MX Nothing") then;
    end;

    procedure Ends({takes})
    var
        One: Record "MX One";
        Two: Record "MX Two";
{holds}    begin
        One.Insert();
        Two.Insert();
        Save(Buf);
        Finish();
    end;

    local procedure Finish()
    begin
        Commit();
    end;

    procedure Raise({takes})
    var
        N: Integer;
{holds}    begin
        OnFill(Buf);
    end;

    {access}procedure RaiseNext({takes})
    var
        N: Integer;
{holds}    begin
        OnNext(Buf);
    end;

    procedure Guarded({takes})
    var
        Log: Record "MX Log";
        IsHandled: Boolean;
{holds}    begin
        OnBefore(Buf, IsHandled);
        if IsHandled then
            exit;
        Log.Insert();
    end;

    [IntegrationEvent(false, false)]
    internal procedure OnFill({rec})
    begin
    end;

    [IntegrationEvent(false, false)]
    internal procedure OnNext({rec})
    begin
    end;

    [IntegrationEvent(false, false)]
    internal procedure OnBefore({rec}; var IsHandled: Boolean)
    begin
    end;

{fill} Fill({rec})
{body}
{fill} WritesLog()
    var
        Log: Record "MX Log";
    begin
        Log.Insert();
    end;

{next} FillNext({rec})
{body}
{next} Goes()
    var
        Goal: Codeunit "MX Goal {n}2";
    begin
        Goal.R();
    end;

{before} Handles({rec}; var IsHandled: Boolean)
    var
        Roots: Codeunit "MX Roots";
    begin
        IsHandled := true;
{}
}}
{}{}"#,
            body.split_once("begin\n").expect("a body").1,
            goal(1),
            goal(2)
        );
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/Matrix.al"), al).unwrap();
    // The dispatcher is known by its app.
    let app = json!({
        "id": "437dbf0e-84ff-417a-965d-ed2bb9650972", "name": "Base Application",
        "publisher": "Microsoft", "version": "1.0.0.0", "runtime": "13.0",
        "idRanges": [{ "from": 52900, "to": 53999 }], "dependencies": [],
    });
    std::fs::write(dir.join("app.json"), app.to_string()).unwrap();
}

/// Each job's stdout as JSON, all of one `alsem batch` whose files stay in `dir`.
fn answers(jobs: &[Vec<String>], dir: &Path) -> Vec<Value> {
    std::fs::create_dir_all(dir).unwrap();
    let argv: Vec<Value> = jobs.iter().map(|a| json!({ "argv": a })).collect();
    let manifest = dir.join("m.json");
    std::fs::write(&manifest, json!({ "jobs": argv }).to_string()).unwrap();
    let mut alsem = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"));
    let out = crate::clean_env::clean_env(&mut alsem)
        .env("RUST_LOG", "off")
        .arg("batch")
        .arg(&manifest)
        .output()
        .unwrap();
    let read = |i: usize, ext: &str| {
        std::fs::read_to_string(dir.join(format!("0.{i}.{ext}"))).unwrap_or_default()
    };
    (0..jobs.len())
        .map(|i| {
            serde_json::from_str(&read(i, "stdout")).unwrap_or_else(|e| {
                let err = String::from_utf8_lossy(&out.stderr);
                panic!("{:?}: {e}\n{}\n{err}", jobs[i], read(i, "stderr"))
            })
        })
        .collect()
}

/// Whether some `conditional` list below `v` has a row for "MX Log".
fn has_row(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.iter().any(|(k, v)| {
            let rows = v.as_array().filter(|_| k == "conditional");
            rows.is_some_and(|r| r.iter().any(|r| r["resourceDisplay"] == "MX Log")) || has_row(v)
        }),
        Value::Array(a) => a.iter().any(has_row),
        _ => false,
    }
}

#[test]
fn no_reader_contradicts_the_al_for_any_record_and_writer() {
    // Kept, so that a wrong answer can be asked again.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("record-writer-matrix");
    let _ = std::fs::remove_dir_all(&dir);
    project(&dir.join("main"), false);
    project(&dir.join("events"), true);
    let path = |d: &str| dir.join(d).to_string_lossy().into_owned();
    let (ws, ws_events) = (path("main"), path("events"));
    let owned = |a: &[&str]| a.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let mut asked: Vec<(&str, Cell)> = Vec::new();
    let (mut jobs, mut event_jobs) = (Vec::new(), Vec::new());
    for c in Cell::all() {
        let n = c.name();
        let pending = |ws: &str, k: u8| {
            let goal = format!("MX Goal {n}{k}.R");
            owned(&[
                "prove",
                ws,
                &goal,
                "callers-have-pending-writes",
                "--format",
                "json",
            ])
        };
        event_jobs.push(pending(&ws_events, 1));
        let save = format!("MX {n}.Save");
        let mut ask = |what, job| {
            asked.push((what, c));
            jobs.push(job);
        };
        ask("caller", pending(&ws, 1));
        ask("sibling", pending(&ws, 2));
        for (what, table) in [
            ("writes log", "writes-table:MX Log"),
            ("writes side", "writes-table:MX Side"),
        ] {
            ask(
                what,
                owned(&["prove", &ws, &save, table, "--format", "json"]),
            );
        }
        for (what, cmd, routine) in [
            ("digest", "digest", "Save"),
            ("digest caller", "digest", "Caller"),
            ("explain", "explain", "Save"),
            ("explain caller", "explain", "Caller"),
            // A fingerprint is of a root, so it asks the subscriber with `Save`'s body, and the public
            // caller.
            ("fingerprint", "fingerprint", "Fill"),
            ("fingerprint caller", "fingerprint", "Checked"),
        ] {
            let routine = format!("MX {n}.{routine}");
            ask(
                what,
                owned(&[cmd, &ws, "--routine", &routine, "--format", "json"]),
            );
        }
    }
    let all = DETECTORS.join(",");
    jobs.push(owned(&[
        "analyze",
        &ws,
        "--detector",
        &all,
        "--format",
        "json",
    ]));
    let mut docs = answers(&jobs, &dir.join("main-answers"));
    let findings = docs.pop().unwrap()["payload"]["findings"].clone();
    let findings = findings.as_array().expect("findings");

    let prove = |v: &Value| match v["payload"]["result"]["answer"].as_str() {
        Some("yes") => "yes",
        Some("no") => "no",
        Some("unknown") => "?",
        other => panic!("{other:?}: {v:#}"),
    };
    let yes_no = |yes: bool| if yes { "yes" } else { "no" };
    let mut got: BTreeMap<(String, &str), &str> = BTreeMap::new();
    for ((what, c), v) in asked.into_iter().zip(&docs) {
        let is_row = what.starts_with(['d', 'e', 'f']);
        let answer = if is_row { yes_no(has_row(v)) } else { prove(v) };
        got.insert((c.name(), what), answer);
        // A subscriber whose code may write, and whose workflow may, is doubted for both.
        if what == "sibling" && c.writer == 'B' && answer == "?" {
            let why = v["payload"]["result"]["blockedBy"].to_string();
            for kind in ["configured-dispatch", "effects-incomplete"] {
                assert!(why.contains(kind), "{}: {kind}: {why}", c.name());
            }
        }
    }
    for (c, v) in Cell::all().zip(&answers(&event_jobs, &dir.join("event-answers"))) {
        got.insert((c.name(), "table event"), prove(v));
    }
    for c in Cell::all() {
        let of = |d: &str| {
            let object = format!("MX {}", c.name());
            let is = move |f: &&Value| {
                f["detector"]
                    .as_str()
                    .is_some_and(|x| x.starts_with(&format!("{d}-")))
                    && f["primaryLocation"]["objectName"] == object.as_str()
            };
            findings.iter().filter(is).collect::<Vec<_>>()
        };
        let names_log = |f: &&Value| {
            let tables = f["affectedTables"].as_array();
            tables.is_some_and(|t| t.iter().any(|t| t.as_str().unwrap().ends_with("/52910")))
        };
        let (d9, d45, d50) = (of("d9"), of("d45"), of("d50"));
        assert_eq!((d9.len(), d50.len()), (1, 1), "{}: {findings:#?}", c.name());
        let root_cause = |f: &Value| f["rootCause"].as_str().unwrap().to_string();
        let counted = root_cause(d50[0]).contains("up to 1 more table");
        let two = |f: &&Value| names_log(f) && root_cause(f).contains("to 2 subscriber(s)");
        for (what, answer) in [
            ("d8", yes_no(!of("d8").is_empty())),
            ("d9", yes_no(names_log(&d9[0]))),
            ("d43", yes_no(!of("d43").is_empty())),
            ("d44", yes_no(of("d44").iter().any(names_log))),
            ("d45", yes_no(d45.iter().any(two))),
            (
                "d50",
                if names_log(&d50[0]) {
                    "yes"
                } else if counted {
                    "?"
                } else {
                    "no"
                },
            ),
        ] {
            got.insert((c.name(), what), answer);
        }
    }

    let mut wrong = Vec::new();
    for c in Cell::all() {
        for ((_, what), answer) in got.iter().filter(|((n, _), _)| *n == c.name()) {
            let (truth, said) = (truth(what, c), said(what, c));
            if *answer != said {
                let name = c.name();
                wrong.push(format!(
                    "{name} {what}: {answer}, not {said} (the AL: {truth})"
                ));
            }
        }
    }
    assert_eq!(got.len(), 32 * 17, "every question of every cell");
    assert!(
        wrong.is_empty(),
        "{} of {}:\n{}",
        wrong.len(),
        got.len(),
        wrong.join("\n")
    );
}
