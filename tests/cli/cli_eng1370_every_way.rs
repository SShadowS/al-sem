//! ENG-1370: a procedure can reach one effect by several first steps: it calls a helper that does it, and it
//! runs a codeunit that does it too. A rule on `capability.via` is asked about each kind of step. `when` needs
//! one that fits; `except` lets the procedure pass only when it allows every one. A rule without
//! `capability.via` reads one row per effect, as before.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::cli_batch_plan::{argv, assert_each_standalone, batch, is_view, spans};
use crate::cli_eng762_configured_readers::{TWO_CALLS, edited};

/// `Near` may send, `NearSure` and what "Quill Sure" runs do.
const SENDS: &str = r#"codeunit 50900 "Quill Loft"
{
    procedure Near(Kind: Integer) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin if Kind = 1 then exit; Client.Put('https://example.com/near', Body, Answer); end;
    procedure NearSure() var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin Client.Put('https://example.com/near', Body, Answer); end;
    procedure NearAlone(Kind: Integer) begin Near(Kind); end;
    procedure NearThenSure(Kind: Integer) begin Near(Kind); Codeunit.Run(Codeunit::"Quill Sure"); end;
    procedure SureAlone() begin Codeunit.Run(Codeunit::"Quill Sure"); end;
    procedure BothSure() begin NearSure(); Codeunit.Run(Codeunit::"Quill Sure"); end;
}
codeunit 50901 "Quill Sure"
{
    trigger OnRun() begin Helper(); end;
    procedure Helper() var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin Client.Put('https://example.com/sure', Body, Answer); end;
}
"#;

/// Each `...And...` reaches the insert into "Quill Slip" by two kinds of step. What `Keep` inserts into
/// depends on its caller, so the producer solve has its rows and not the shared cones.
const INSERTS: &str = r#"table 50910 "Quill Slip" { fields { field(1; Number; Integer) { } } keys { key(PK; Number) { } } }
table 50911 "Quill Tag"
{
    fields { field(1; Number; Integer) { } }
    trigger OnInsert() var S: Record "Quill Slip"; begin S.Insert(); end;
}
table 50912 "Quill Note" { fields { field(1; Number; Integer) { } } }
codeunit 50913 "Quill Desk"
{
    procedure Far() var S: Record "Quill Slip"; begin S.Insert(); end;
    procedure DirectAndCall() var S: Record "Quill Slip"; begin S.Insert(); Far(); end;
    procedure DirectAlone() var S: Record "Quill Slip"; begin S.Insert(); end;
    procedure CallAndRun() begin Far(); Codeunit.Run(Codeunit::"Quill Run"); end;
    procedure RunAlone() begin Codeunit.Run(Codeunit::"Quill Run"); end;
    procedure CallAndTrigger() var T: Record "Quill Tag"; begin Far(); T.Insert(true); end;
    procedure CallAndEvent() var N: Record "Quill Note"; begin Far(); N.Insert(); end;
    procedure Keep(var S: Record "Quill Slip") begin S.Insert(); end;
    procedure KeepAndRun() var S: Record "Quill Slip"; begin Keep(S); Codeunit.Run(Codeunit::"Quill Keep"); end;
    [EventSubscriber(ObjectType::Table, Database::"Quill Note", 'OnAfterInsertEvent', '', false, false)]
    local procedure Hears(var Rec: Record "Quill Note") var S: Record "Quill Slip"; begin S.Insert(); end;
}
codeunit 50914 "Quill Run"
{
    trigger OnRun() var S: Record "Quill Slip"; begin S.Insert(); end;
}
codeunit 50915 "Quill Keep"
{
    trigger OnRun() var S: Record "Quill Slip"; Desk: Codeunit "Quill Desk"; begin Desk.Keep(S); end;
}
"#;

/// Circles of calls. `Alone` (it calls itself) and `Lone` reach the insert by their run, and by a call only
/// once round the circle. What `Mark` does itself counts as `self` alone, though `MarkBack` leads back to it
/// (its run of an idle codeunit makes it a procedure with two kinds of step, which alone get a walk for each).
/// `Pair` has it behind the call too, and `Held` the one that depends on the caller.
const CIRCLES: &str = r#"codeunit 50920 "Quill Round"
{
    var Desk: Codeunit "Quill Desk";
    procedure Alone(N: Integer) begin if N = 0 then exit; Alone(N - 1); Codeunit.Run(Codeunit::"Quill Run"); end;
    procedure Lone(N: Integer) begin if N = 0 then exit; LoneBack(N - 1); Codeunit.Run(Codeunit::"Quill Run"); end;
    procedure LoneBack(N: Integer) begin Lone(N); end;
    procedure Pair(N: Integer) begin if N = 0 then exit; PairBack(N - 1); Codeunit.Run(Codeunit::"Quill Run"); end;
    procedure PairBack(N: Integer) begin Pair(N); Desk.Far(); end;
    procedure Held(N: Integer) var S: Record "Quill Slip"; begin if N = 0 then exit; HeldBack(N - 1); Desk.Keep(S); Codeunit.Run(Codeunit::"Quill Keep"); end;
    procedure HeldBack(N: Integer) begin Held(N); end;
    procedure Mark(N: Integer) var S: Record "Quill Slip"; begin if N = 0 then exit; S.Insert(); MarkBack(N - 1); Codeunit.Run(Codeunit::"Quill Idle"); end;
    procedure MarkBack(N: Integer) begin Mark(N); end;
}
codeunit 50921 "Quill Idle"
{
    trigger OnRun() begin end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// What `policy check` says of each of `rules` (id, and the rest of the rule).
fn check(ws: &Path, rules: &[(&str, &str)]) -> Value {
    let policy = tempfile::tempdir().unwrap();
    let file = policy.path().join("own.yaml");
    let text: String = (rules.iter())
        .map(|(id, rest)| format!("  - {{ id: {id}, title: t, severity: high, {rest} }}\n"))
        .collect();
    write(&file, &format!("version: 1\nrules:\n{text}"));
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check", ws.to_str().unwrap(), "--policy"])
        .arg(&file)
        .args(["--format", "json", "--deterministic"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn findings<'v>(v: &'v Value, rule: &str) -> Vec<&'v Value> {
    let detector = format!("policy-{rule}");
    (v["findings"].as_array().unwrap().iter())
        .filter(|f| f["detector"] == detector.as_str())
        .collect()
}

/// The procedure or trigger that `finding` is on, from its line in the source.
fn name(ws: &Path, finding: &Value) -> String {
    let at = &finding["primaryLocation"];
    let file = at["sourceUnitId"].as_str().unwrap();
    let text = std::fs::read_to_string(ws.join(file.strip_prefix("ws:").unwrap())).unwrap();
    let line = at["range"]["startLine"].as_u64().unwrap() as usize;
    // An attribute may stand above.
    let head = (text.lines().skip(line - 1))
        .find_map(|l| l.split_once("procedure ").or(l.split_once("trigger ")))
        .unwrap();
    head.1.split('(').next().unwrap().to_string()
}

/// Each rule's reported procedures, sorted. Every procedure is counted once in every rule, and a report is
/// one per procedure.
fn reported(ws: &Path, v: &Value, procedures: u64) -> BTreeMap<String, String> {
    (v["ruleSummaries"].as_array().unwrap().iter())
        .map(|s| {
            let id = s["ruleId"].as_str().unwrap();
            let mut names: Vec<String> = (findings(v, id).iter()).map(|f| name(ws, f)).collect();
            names.sort();
            let n = |k: &str| s[k].as_u64().unwrap();
            assert_eq!(n("routinesMatched"), names.len() as u64, "{id}: {s:#}");
            assert_eq!(n("routinesSkippedUnknown"), 0, "{id}: {s:#}");
            assert_eq!(n("routinesEvaluated"), procedures, "{id}: {s:#}");
            let sum = n("routinesMatched") + n("routinesPassed");
            assert_eq!(sum, procedures, "{id}: {s:#}");
            (id.to_string(), names.join(" "))
        })
        .collect()
}

fn workspace(files: &[&str]) -> (tempfile::TempDir, u64) {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("app.json"),
        r#"{"id": "50900000-0000-4000-8000-000000001370", "name": "Quill", "publisher": "t", "version": "1.0.0.0"}"#,
    );
    for (n, text) in files.iter().enumerate() {
        write(&dir.path().join(format!("src/Quill{n}.al")), text);
    }
    let heads = |t: &str| t.matches("procedure ").count() + t.matches("trigger ").count();
    let procedures = files.iter().map(|t| heads(t) as u64).sum();
    (dir, procedures)
}

/// Runs `rules` (id, text, the procedures reported) together, and each `plain` one also alone: a rule on the
/// first step beside it changes nothing of its reports.
fn expect(files: &[&str], rules: &[(&str, String, &str)], plain: &str) {
    let (ws, procedures) = workspace(files);
    let texts: Vec<(&str, &str)> = rules.iter().map(|(id, t, _)| (*id, t.as_str())).collect();
    let v = check(ws.path(), &texts);
    let found = reported(ws.path(), &v, procedures);
    let want: BTreeMap<String, String> = (rules.iter())
        .map(|(id, _, names)| (id.to_string(), names.to_string()))
        .collect();
    assert_eq!(found, want);
    let only: Vec<(&str, &str)> = (texts.into_iter()).filter(|(id, _)| *id == plain).collect();
    assert_eq!(only.len(), 1);
    let alone = check(ws.path(), &only);
    assert_eq!(findings(&v, plain), findings(&alone, plain));
}

#[test]
fn a_rule_on_the_first_step_sees_every_kind_of_step_to_a_request() {
    let on = |more: &str| format!("when: {{ capability.resourceKind: http{more} }}");
    let rows = [
        (
            "plain",
            on(""),
            "BothSure Helper Near NearAlone NearSure NearThenSure OnRun SureAlone",
        ),
        (
            "by-call",
            on(", capability.via: call"),
            "BothSure NearAlone NearThenSure OnRun",
        ),
        (
            "by-run",
            on(", capability.via: object-run"),
            "BothSure NearThenSure SureAlone",
        ),
        (
            "by-self",
            on(", capability.via: self"),
            "Helper Near NearSure",
        ),
        (
            "but-by-call",
            on("") + ", except: { capability.via: call }",
            "BothSure Helper Near NearSure NearThenSure SureAlone",
        ),
        (
            "but-by-run",
            on("") + ", except: { capability.via: object-run }",
            "BothSure Helper Near NearAlone NearSure NearThenSure OnRun",
        ),
        (
            "but-by-both",
            on("") + ", except: { capability.via: [call, object-run] }",
            "Helper Near NearSure",
        ),
    ];
    expect(&[SENDS], &rows, "plain");
}

/// The rule reads the row of the step that it asks for: `NearThenSure` calls what only may send, and runs
/// what surely does. `MayRunSure` has two calls beside its run: the second surely sends, so its row counts for
/// the calls, although the first is nearer.
#[test]
fn the_report_is_about_the_step_that_the_rule_asks_for() {
    const TWO_CALLS_AND_A_RUN: &str = r#"codeunit 50902 "Quill Shelf"
{
    procedure FarSure() var Loft: Codeunit "Quill Loft"; begin Loft.NearSure(); end;
}
codeunit 50903 "Quill Again"
{
    var Heavy: Boolean;
    procedure MayRunSure() var Shelf: Codeunit "Quill Shelf"; begin May(); Codeunit.Run(Codeunit::"Quill Sure"); Shelf.FarSure(); end;
    procedure May() var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin if Heavy then exit; Client.Put('https://example.com/may', Body, Answer); end;
}
"#;
    let (ws, _) = workspace(&[SENDS, TWO_CALLS_AND_A_RUN]);
    let rule = |via: &str| {
        format!("when: {{ capability.resource.http.method: Put, capability.via: {via} }}")
    };
    let v = check(
        ws.path(),
        &[("by-call", &rule("call")), ("by-run", &rule("object-run"))],
    );
    let levels = |id: &str| -> BTreeMap<String, String> {
        (findings(&v, id).iter())
            .map(|f| {
                let level = f["confidence"]["level"].as_str().unwrap();
                (name(ws.path(), f), level.to_string())
            })
            .collect()
    };
    let want = |rows: &[(&str, &str)]| -> BTreeMap<String, String> {
        (rows.iter())
            .map(|(n, l)| (n.to_string(), l.to_string()))
            .collect()
    };
    assert_eq!(
        levels("by-call"),
        want(&[
            ("BothSure", "likely"),
            ("FarSure", "likely"),
            ("MayRunSure", "likely"),
            ("NearAlone", "possible"),
            ("NearThenSure", "possible"),
            ("OnRun", "likely"),
        ])
    );
    assert_eq!(
        levels("by-run"),
        want(&[
            ("BothSure", "likely"),
            ("MayRunSure", "likely"),
            ("NearThenSure", "likely"),
            ("SureAlone", "likely"),
        ])
    );
}

#[test]
fn a_rule_on_the_first_step_sees_every_kind_of_step_to_an_insert() {
    let on = |facts: &str, more: &str| {
        format!(
            "facts: {facts}, when: {{ capability.op: insert, capability.resource.table.name: \"Quill Slip\"{more} }}"
        )
    };
    let by = |via: &str| on("any", &format!(", capability.via: {via}"));
    let rows = [
        (
            "plain",
            on("inherited", ""),
            "Alone CallAndEvent CallAndRun CallAndTrigger DirectAndCall Held HeldBack KeepAndRun Lone LoneBack MarkBack OnRun Pair PairBack RunAlone",
        ),
        (
            "by-call",
            by("call"),
            "Alone CallAndEvent CallAndRun CallAndTrigger DirectAndCall Held HeldBack KeepAndRun Lone LoneBack MarkBack OnRun Pair PairBack",
        ),
        (
            "by-run",
            by("object-run"),
            "Alone CallAndRun Held KeepAndRun Lone Pair RunAlone",
        ),
        ("by-trigger", by("implicit-trigger"), "CallAndTrigger"),
        ("by-event", by("event-dispatch"), "CallAndEvent"),
        (
            "but-by-call",
            on("inherited", "") + ", except: { capability.via: call }",
            "Alone CallAndEvent CallAndRun CallAndTrigger Held KeepAndRun Lone Pair RunAlone",
        ),
        (
            "but-by-run",
            on("inherited", "") + ", except: { capability.via: object-run }",
            "Alone CallAndEvent CallAndRun CallAndTrigger DirectAndCall Held HeldBack KeepAndRun Lone LoneBack MarkBack OnRun Pair PairBack",
        ),
        ("direct-only", on("direct", ", capability.via: call"), ""),
    ];
    expect(&[INSERTS, CIRCLES], &rows, "plain");
}

/// A report names each kind of step once: also for `Pair`, which is in a circle of calls.
#[test]
fn a_report_has_one_line_for_each_kind_of_step() {
    let (ws, _) = workspace(&[INSERTS, CIRCLES]);
    let rule = "facts: inherited, when: { capability.op: insert, capability.resource.table.name: \"Quill Slip\", capability.via: [call, object-run] }";
    let v = check(ws.path(), &[("both", rule)]);
    let lines: BTreeMap<String, usize> = (findings(&v, "both").iter())
        .map(|f| {
            let path = f["evidencePath"].as_array().unwrap();
            (name(ws.path(), f), path.len() - 1)
        })
        .collect();
    for (procedure, want) in [
        ("DirectAndCall", 1),
        ("RunAlone", 1),
        ("LoneBack", 1),
        ("CallAndRun", 2),
        ("KeepAndRun", 2),
        ("Pair", 2),
        ("Held", 2),
    ] {
        assert_eq!(lines[procedure], want, "{procedure}: {lines:?}");
    }
}

/// The order in which the ways are met doesn't matter, nor which is nearer. al-sem meets a plain call first, then the
/// run, then a call through a variable. In `CallNear` the run comes second and is farther; in `RunNear` it is nearer
/// and takes the call's place. In `CallTwice` the run takes the first call's place and the second call the run's: the
/// report names the run and the nearer call, and not the first call too.
#[test]
fn the_order_of_the_ways_does_not_matter() {
    const TURNS: &str = r#"table 50940 "Quill Slip" { fields { field(1; Number; Integer) { } } }
codeunit 50941 "Quill Near"
{
    trigger OnRun() begin Put1(); end;
    procedure Put1() var S: Record "Quill Slip"; begin S.Insert(); end;
}
codeunit 50942 "Quill Far"
{
    trigger OnRun() begin Put3(); end;
    procedure Put3() begin Put2(); end;
    procedure Put2() begin Put1(); end;
    procedure Put1() var S: Record "Quill Slip"; begin S.Insert(); end;
}
codeunit 50943 "Quill Turns"
{
    procedure CallNear() begin Here1(); Codeunit.Run(Codeunit::"Quill Far"); end;
    procedure RunNear() begin Here3(); Codeunit.Run(Codeunit::"Quill Near"); end;
    procedure CallTwice() var Near: Codeunit "Quill Near"; begin Here3(); Codeunit.Run(Codeunit::"Quill Near"); Near.Put1(); end;
    procedure Three() var B: Record "Quill Bell"; begin Here1(); Codeunit.Run(Codeunit::"Quill Near"); B.Insert(true); end;
    procedure RoundThree(N: Integer) var B: Record "Quill Bell"; begin if N = 0 then exit; RoundThree(N - 1); Here1(); Codeunit.Run(Codeunit::"Quill Near"); B.Insert(true); end;
    procedure Here3() begin Here2(); end;
    procedure Here2() begin Here1(); end;
    procedure Here1() var S: Record "Quill Slip"; begin S.Insert(); end;
    procedure TieAlone() begin Mid(); end;
    procedure Tie1() begin Codeunit.Run(Codeunit::"Quill Lent1"); Mid(); end;
    procedure Tie2() begin Codeunit.Run(Codeunit::"Quill Lent2"); Mid(); end;
    procedure Mid() begin Deep1(); Deep2(); end;
    procedure Deep1() var S: Record "Quill Slip"; begin Lent1(S); end;
    procedure Deep2() var S: Record "Quill Slip"; begin Lent2(S); end;
    procedure Lent1(var S: Record "Quill Slip") begin S.Insert(); end;
    procedure Lent2(var S: Record "Quill Slip") begin S.Insert(); end;
}
codeunit 50944 "Quill Lent1"
{
    trigger OnRun() var S: Record "Quill Slip"; Turns: Codeunit "Quill Turns"; begin Turns.Lent1(S); end;
}
codeunit 50945 "Quill Lent2"
{
    trigger OnRun() var S: Record "Quill Slip"; Turns: Codeunit "Quill Turns"; begin Turns.Lent2(S); end;
}
table 50946 "Quill Bell"
{
    fields { field(1; Number; Integer) { } }
    trigger OnInsert() var S: Record "Quill Slip"; begin S.Insert(); end;
}
"#;
    let (ws, _) = workspace(&[TURNS]);
    let on = |via: &str| {
        format!("when: {{ capability.op: insert, capability.via: [{via}] }}, facts: inherited")
    };
    let (call, run, both) = (on("call"), on("object-run"), on("call, object-run"));
    let trigger = on("implicit-trigger");
    let v = check(
        ws.path(),
        &[
            ("by-call", &call),
            ("by-run", &run),
            ("both", &both),
            ("by-trigger", &trigger),
        ],
    );
    // The call or run that each line of evidence names.
    let steps = |rule: &str, procedure: &str| -> Vec<Value> {
        (findings(&v, rule).iter())
            .filter(|f| name(ws.path(), f) == procedure)
            .flat_map(|f| f["evidencePath"].as_array().unwrap())
            .filter(|e| !e["callsiteId"].is_null())
            .map(|e| e["callsiteId"].clone())
            .collect()
    };
    for procedure in ["CallNear", "RunNear", "CallTwice"] {
        let (call, run) = (steps("by-call", procedure), steps("by-run", procedure));
        assert_eq!((call.len(), run.len()), (1, 1), "{procedure}: {v:#}");
        let mut each = [call, run].concat();
        let mut both = steps("both", procedure);
        each.sort_by_key(Value::to_string);
        both.sort_by_key(Value::to_string);
        assert_eq!(both, each, "{procedure}: {v:#}");
    }
    // `cs0` is the first call, `cs2` the one through the variable.
    let shown = steps("by-call", "CallTwice")[0].to_string();
    assert!(shown.ends_with("cs2\""), "{shown}");
    // Three kinds of step to one insert: each is kept, not only the best of the others. `RoundThree` also calls
    // itself: a circle of calls gets a walk for each kind.
    for rule in ["by-call", "by-run", "by-trigger"] {
        let found: Vec<String> = (findings(&v, rule).iter())
            .map(|f| name(ws.path(), f))
            .collect();
        for procedure in ["Three", "RoundThree"] {
            let reports = found.iter().filter(|n| *n == procedure).count();
            assert_eq!(reports, 1, "{rule}, {procedure}: {found:?}");
        }
    }
    // `Mid` leads to two inserts that are equally far. Which one the line names doesn't depend on the run beside it,
    // whichever of the two that reaches.
    let insert = |procedure: &str| -> Vec<Value> {
        (findings(&v, "by-call").iter())
            .filter(|f| name(ws.path(), f) == procedure)
            .map(|f| f["evidencePath"][1]["operationId"].clone())
            .collect()
    };
    let alone = insert("TieAlone");
    assert!(alone.len() == 1 && alone[0].is_string(), "{alone:?}");
    assert_eq!([insert("Tie1"), insert("Tie2")], [alone.clone(), alone]);
}

/// A known limit (ENG-1371): `Mid(false)` never inserts, and `Straight` isn't reported for its call. In a circle
/// of calls the fixed value isn't looked at, so `Again` (which also runs what inserts) and `AgainAlone` are,
/// wrongly: the second also by a rule that doesn't name the step.
#[test]
fn a_circle_of_calls_does_not_look_at_a_fixed_value() {
    const FIXED: &str = r#"table 50930 "Quill Slip" { fields { field(1; Number; Integer) { } } }
codeunit 50931 "Quill Run"
{
    trigger OnRun() var S: Record "Quill Slip"; begin S.Insert(); end;
}
codeunit 50932 "Quill Fixed"
{
    procedure Straight() begin Mid(false); Codeunit.Run(Codeunit::"Quill Run"); end;
    procedure StraightAlone() begin Mid(false); end;
    procedure Again(N: Integer) begin if N = 0 then exit; Again(N - 1); Mid(false); Codeunit.Run(Codeunit::"Quill Run"); end;
    procedure AgainAlone(N: Integer) begin if N = 0 then exit; AgainAlone(N - 1); Mid(false); end;
    local procedure Mid(Store: Boolean) begin Leaf(Store); end;
    local procedure Leaf(Store: Boolean) var S: Record "Quill Slip"; begin if Store then S.Insert(); end;
}
"#;
    let on = |more: &str| format!("when: {{ capability.op: insert{more} }}");
    let rows = [
        ("plain", on(""), "Again AgainAlone Leaf Mid OnRun Straight"),
        (
            "by-call",
            on(", capability.via: call"),
            "Again AgainAlone Mid",
        ),
        (
            "by-run",
            on(", capability.via: object-run"),
            "Again Straight",
        ),
    ];
    expect(&[FIXED], &rows, "plain");
}

/// In a batch the jobs share one model, and the other steps are built once for the job that asks. Each answers
/// what it answers alone: a digest, a policy without a rule on the step, and two with one.
#[test]
fn jobs_beside_a_rule_on_the_first_step_answer_as_alone() {
    let (ws, _) = workspace(&[SENDS]);
    let path = ws.path().to_str().unwrap();
    let mut jobs = vec![argv(&[
        "digest",
        path,
        "--routine",
        "Quill Loft::BothSure",
        "--deterministic",
    ])];
    let dir = tempfile::tempdir().unwrap();
    for (n, via) in ["", ", capability.via: call", ", capability.via: object-run"]
        .into_iter()
        .enumerate()
    {
        let file = dir.path().join(format!("p{n}.yaml"));
        let when = format!("{{ capability.resourceKind: http{via} }}");
        write(
            &file,
            &format!(
                "version: 1\nrules:\n  - {{ id: r{n}, title: t, severity: high, when: {when} }}\n"
            ),
        );
        let file = file.to_str().unwrap();
        let ask = [
            "policy",
            "check",
            path,
            "--policy",
            file,
            "--format",
            "json",
            "--deterministic",
        ];
        jobs.push(argv(&ask));
    }
    let run = batch(&jobs);
    assert_eq!(spans(&run.events, is_view).len(), 1, "one shared view");
    assert_each_standalone(&run, &jobs, None);
}

/// `BothRoot` inserts by a call of code, and by an object run only through a configured workflow. Without a
/// rule on the step the workflow adds nothing: code does it already. So too when the workflow is the nearer way.
#[test]
fn a_configured_workflow_is_a_step_of_its_own_beside_codes() {
    const HEAD: &str = "    procedure BothRoot()\n    var\n";
    const RUN: &str = "        Codeunit.Run(Codeunit::\"WF Start\");\n";
    let near = format!("{RUN}        Deep.Work();\n");
    beside_codes(&[(TWO_CALLS, &near)], "");
    let var = format!("{HEAD}        Long: Codeunit \"WF Long\";\n");
    let far = format!("{RUN}        Long.Go1();\n");
    let steps: String = (1..9)
        .map(|n| format!("    procedure Go{n}() begin Go{}(); end;\n", n + 1))
        .collect();
    let long = format!(
        "\ncodeunit 52921 \"WF Long\"\n{{\n    var Deep: Codeunit \"WF Deep\";\n{steps}    procedure Go9() begin Deep.Work(); end;\n}}\n"
    );
    beside_codes(&[(HEAD, &var), (TWO_CALLS, &far)], &long);
}

fn beside_codes(edits: &[(&str, &str)], more_code: &str) {
    // ENG-1373: in the rows `by-run` and `but-by-call` "only" is wrong, since code's call inserts too. They
    // change with that card.
    const ONLY: &str = "only through a configured workflow (Workflow Response Handling)";
    let (_dir, ws) = edited(edits);
    let al = Path::new(&ws).join("src/Workflow.al");
    let start = r#"
codeunit 52920 "WF Start"
{
    trigger OnRun()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Handling.ExecuteResponse(V, StepInstance, V);
    end;
}
"#;
    let text = std::fs::read_to_string(&al).unwrap();
    std::fs::write(&al, text + start + more_code).unwrap();
    let on = |more: &str| {
        format!(
            "facts: inherited, when: {{ routine.name: BothRoot, capability.op: insert, capability.resource.table.name: \"WF Deep Log\"{more} }}"
        )
    };
    let v = check(
        Path::new(&ws),
        &[
            ("plain", &on("")),
            ("by-call", &on(", capability.via: call")),
            ("by-run", &on(", capability.via: object-run")),
            ("both", &on(", capability.via: [call, object-run]")),
            (
                "but-by-call",
                &(on("") + ", except: { capability.via: call }"),
            ),
            (
                "but-by-run",
                &(on("") + ", except: { capability.via: object-run }"),
            ),
        ],
    );
    let found: BTreeMap<&str, Vec<bool>> =
        ["plain", "by-call", "by-run", "but-by-call", "but-by-run"]
            .into_iter()
            .map(|id| {
                let only = |f: &&Value| f["rootCause"].as_str().unwrap().contains(ONLY);
                (id, findings(&v, id).iter().map(only).collect())
            })
            .collect();
    let want = BTreeMap::from([
        ("plain", vec![false]),
        ("by-call", vec![false]),
        ("by-run", vec![true]),
        ("but-by-call", vec![true]),
        ("but-by-run", vec![false]),
    ]);
    assert_eq!(found, want, "{v:#}");
    // Code's call, and the workflow behind the run: one line each.
    let both = findings(&v, "both");
    let lines: Vec<bool> = (both[0]["evidencePath"].as_array().unwrap()[1..].iter())
        .map(|e| e["note"].as_str().unwrap().contains(ONLY))
        .collect();
    assert_eq!(
        (lines.len(), lines.iter().filter(|only| **only).count()),
        (2, 1),
        "{v:#}"
    );
}
