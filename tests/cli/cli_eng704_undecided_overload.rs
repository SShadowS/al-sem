//! ENG-704: `policy check` where a procedure shows nothing that a rule forbids, but reaches a call of which
//! alsem can't decide which overload it runs, and one of the overloads may do it. Such a procedure doesn't
//! pass: it could not be judged, and the reason names the call and the overloads.

use std::path::Path;

use serde_json::{Value, json};

const FAR: &str = "70470470-0000-4000-8000-0000000007fa";

/// `Gone` is a codeunit that no app declares, so the type of `Gone.Weight()` is not known.
const MILL: &str = r#"codeunit 50700 "Mill Work"
{
    var Gone: Codeunit "Not Loaded";
    procedure Grind(Amount: Integer) begin Commit(); end;
    procedure Grind(Label: Text) begin end;
    procedure Sift(Amount: Integer) begin Deeper(); end;
    procedure Sift(Label: Text) begin end;
    local procedure Deeper() begin Commit(); end;
    procedure Sweep(Amount: Integer) begin end;
    procedure Sweep(Label: Text) begin end;
    procedure Nested(Amount: Integer) begin Grind(Gone.Weight()); end;
    procedure Nested(Label: Text) begin end;
    procedure Press(Amount: Integer) begin Commit(); end;
    procedure Press(Label: Text) begin Commit(); end;
    procedure Round(Amount: Integer) begin Round(Gone.Weight()); end;
    procedure Round(Label: Text) begin end;
}
codeunit 50701 "Mill Calls"
{
    var Work: Codeunit "Mill Work"; Gone: Codeunit "Not Loaded";
    procedure Direct() begin Work.Grind(Gone.Weight()); end;
    procedure Deep() begin Work.Sift(Gone.Weight()); end;
    procedure InNested() begin Work.Nested(Gone.Weight()); end;
    procedure Caller() begin Direct(); end;
    procedure AllDoIt() begin Work.Press(Gone.Weight()); end;
    procedure NoneDoes() begin Work.Sweep(Gone.Weight()); end;
    procedure InCircles() begin Work.Round(Gone.Weight()); end;
    procedure CertainText() begin Work.Grind('a'); end;
    procedure CertainNumber() begin Work.Grind(5); end;
}
"#;

/// The same two calls into another app.
const MILL_FAR: &str = r#"codeunit 50711 "Mill Far"
{
    var Far: Codeunit "Far Work"; Gone: Codeunit "Not Loaded";
    procedure Undecided() begin Far.Grind(Gone.Weight()); end;
    procedure Certain() begin Far.Single(); end;
}
"#;

/// `Count()` is a text where `OLD` is set and the platform's number elsewhere, so the build chooses `Sweep`.
const MILL_BUILD: &str = r#"table 50720 "Mill Crate"
{
    fields { field(1; Mark; Integer) { } }
#if OLD
    procedure Count(): Text begin end;
#endif
}
codeunit 50721 "Mill Build"
{
    procedure Chosen() var Far: Codeunit "Far Work"; C: Record "Mill Crate"; begin Far.Sweep(C.Count()); end;
}
"#;

/// `Mixed` has both kinds of open call, the build's first, and each may commit. In `Tally` the build decides
/// whether `TableCaption` is the table's or the platform's.
const MILL_BOTH: &str = r#"table 50730 "Mill Sack"
{
    fields { field(1; Mark; Integer) { } }
#if OLD
    procedure Count(): Text begin end;
    procedure TableCaption(): Text begin Commit(); end;
#endif
}
codeunit 50731 "Mill Both"
{
    var Gone: Codeunit "Not Loaded";
    procedure Mixed() var Far: Codeunit "Far Work"; S: Record "Mill Sack";
    begin
        Far.Grind(S.Count());
        Far.Grind(Gone.Weight());
    end;
    procedure Tally() var S: Record "Mill Sack"; begin S.TableCaption(); end;
    procedure Beyond() var Far: Codeunit "Far Work"; begin Far.Outer(); end;
}
"#;

const FAR_CODE: &str = r#"codeunit 50750 "Far Work"
{
    var Gone: Codeunit "Not Loaded";
    procedure Outer() begin Grind(Gone.Weight()); end;
    procedure Grind(Amount: Integer) begin Commit(); end;
    procedure Grind(Label: Text) begin end;
    procedure Single() begin Commit(); end;
    procedure Sweep(Amount: Integer) begin end;
    procedure Sweep(Label: Text) begin end;
}
"#;

const FAIL_OPEN: &str = "    onUnknown: fail-open\n";

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// The app `Far`: its symbols, and its source where `sources` has it.
fn write_far(ws: &Path, sources: &[(&str, &str)]) {
    let param = |name: &str, ty: &str| json!({"Name": name, "TypeDefinition": {"Name": ty}});
    let symbols = json!({
        "RuntimeVersion": "13.0", "AppId": FAR, "Name": "Far", "Publisher": "probe", "Version": "1.0.0.0",
        "Codeunits": [{"Id": 50750, "Name": "Far Work", "Methods": [
            {"Id": 1, "Name": "Grind", "Parameters": [param("Amount", "Integer")]},
            {"Id": 2, "Name": "Grind", "Parameters": [param("Label", "Text")]},
            {"Id": 3, "Name": "Single"},
            {"Id": 4, "Name": "Sweep", "Parameters": [param("Amount", "Integer")]},
            {"Id": 5, "Name": "Sweep", "Parameters": [param("Label", "Text")]},
            {"Id": 6, "Name": "Outer"},
        ]}],
    });
    let app = ws.join(".alpackages/far.app");
    let symbols = symbols.to_string();
    crate::symbol_app::write_source_app(&app, FAR, "Far", "1.0.0.0", &symbols, sources, "");
}

/// `policy check` with a rule against `op`, as JSON. `more` is further text of the rule.
fn check(code: &str, far: Option<&[(&str, &str)]>, op: &str, more: &str) -> Value {
    check_with(&[], code, far, op, more)
}

fn check_with(
    args: &[&str],
    code: &str,
    far: Option<&[(&str, &str)]>,
    op: &str,
    more: &str,
) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    let dependency = json!({"id": FAR, "name": "Far", "publisher": "probe", "version": "1.0.0.0"});
    let app = json!({
        "id": "70470470-0000-4000-8000-000000000704", "name": "Mill", "publisher": "t", "version": "1.0.0.0",
        "dependencies": if far.is_some() { vec![dependency] } else { vec![] },
    });
    write(&ws.join("app.json"), &app.to_string());
    write(&ws.join("src/Mill.al"), code);
    if let Some(sources) = far {
        write_far(ws, sources);
    }
    let policy = ws.join("own.yaml");
    write(
        &policy,
        &format!(
            "version: 1\nrules:\n  - id: none-of-it\n    severity: high\n{more}    when:\n      capability.op: {op}\n"
        ),
    );
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check", ws.to_str().unwrap(), "--policy"])
        .arg(&policy)
        .args(["--format", "json"])
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// The procedures that could not be judged, each with its reason, by name.
fn open(v: &Value) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> =
        (v["notJudged"]["first"].as_array().into_iter().flatten())
            .map(|n| {
                let text = |k: &str| n[k].as_str().unwrap_or_default().to_string();
                (text("routine"), text("reason"))
            })
            .collect();
    rows.sort();
    rows
}

/// Evaluated, matched, passed and not judged.
fn counts(v: &Value) -> [u64; 4] {
    let s = &v["ruleSummaries"][0];
    [
        "routinesEvaluated",
        "routinesMatched",
        "routinesPassed",
        "routinesSkippedUnknown",
    ]
    .map(|k| s[k].as_u64().unwrap())
}

fn reason(call: &str, line: usize, overloads: &str) -> String {
    format!(
        "alsem can't decide which procedure the call {call} at src/Mill.al:{line} runs, and it may break the rule: {overloads}"
    )
}

fn line_of(code: &str, text: &str) -> usize {
    1 + code.lines().position(|l| l.contains(text)).unwrap()
}

fn both(name: &str) -> String {
    format!(r#"Codeunit "Mill Work"::{name}(Integer); or Codeunit "Mill Work"::{name}(Text)"#)
}

/// `NoneDoes` and `InCircles` pass: no overload commits. `InNested` reaches the open call inside an overload,
/// and `Caller` the one of the procedure that it calls.
#[test]
fn a_call_that_may_run_a_forbidden_overload_is_not_judged() {
    let v = check(MILL, None, "commit", FAIL_OPEN);
    let row = |routine: &str, call: &str, at: &str, name: &str| {
        (
            routine.to_string(),
            reason(call, line_of(MILL, at), &both(name)),
        )
    };
    let direct = "procedure Direct()";
    let want = vec![
        row(
            r#"Codeunit "Mill Calls"::AllDoIt"#,
            "Work.Press",
            "procedure AllDoIt()",
            "Press",
        ),
        row(
            r#"Codeunit "Mill Calls"::Caller"#,
            "Work.Grind",
            direct,
            "Grind",
        ),
        row(
            r#"Codeunit "Mill Calls"::Deep"#,
            "Work.Sift",
            "procedure Deep()",
            "Sift",
        ),
        row(
            r#"Codeunit "Mill Calls"::Direct"#,
            "Work.Grind",
            direct,
            "Grind",
        ),
        row(
            r#"Codeunit "Mill Calls"::InNested"#,
            "Grind",
            "procedure Nested(Amount",
            "Grind",
        ),
        row(
            r#"Codeunit "Mill Work"::Nested"#,
            "Grind",
            "procedure Nested(Amount",
            "Grind",
        ),
    ];
    assert_eq!(open(&v), want, "{v:#}");
    // Matched: Grind, Sift, Deeper, Press twice, and CertainNumber.
    assert_eq!(counts(&v), [22, 6, 10, 6], "{v:#}");
}

/// Nothing to say where no overload does it, nor for a rule that asks for a procedure's own operations.
#[test]
fn an_open_call_alone_opens_no_rule() {
    let v = check(MILL, None, "insert", FAIL_OPEN);
    assert_eq!((open(&v), counts(&v)), (vec![], [22, 0, 22, 0]), "{v:#}");
    let direct = format!("{FAIL_OPEN}    facts: direct\n");
    let v = check(MILL, None, "commit", &direct);
    assert_eq!((open(&v), counts(&v)), (vec![], [22, 4, 18, 0]), "{v:#}");
}

/// `fail-closed` is what a rule without `onUnknown` has.
#[test]
fn a_rule_that_fails_closed_reports_it() {
    let v = check(MILL, None, "commit", "");
    assert_eq!(open(&v), vec![], "{v:#}");
    let want = reason(
        "Work.Sift",
        line_of(MILL, "procedure Deep()"),
        &both("Sift"),
    );
    let hits = (v["findings"].as_array().unwrap().iter())
        .filter(|f| f["rootCause"].as_str().unwrap().contains(&want))
        .count();
    assert_eq!(hits, 1, "{v:#}");
}

/// A known limit: `--single-app` leaves the other app out, and with it what its overloads do.
#[test]
fn the_workspace_alone_passes_an_open_call_into_another_app() {
    let far = [("src/far.al", FAR_CODE)];
    let v = check_with(&["--single-app"], MILL_FAR, Some(&far), "commit", FAIL_OPEN);
    assert_eq!((open(&v), counts(&v)), (vec![], [2, 0, 2, 0]), "{v:#}");
}

/// Where the build chooses the overload, one that alsem can't read may break the rule too; the two that it
/// can read here do nothing.
#[test]
fn an_unread_overload_that_the_build_chooses_is_not_judged() {
    let v = check(MILL_BUILD, Some(&[]), "commit", FAIL_OPEN);
    let why = "in some builds other code runs here, which may break the rule";
    let chosen = r#"Codeunit "Mill Build"::Chosen"#;
    let want = vec![(chosen.to_string(), why.to_string())];
    assert_eq!(open(&v), want, "{v:#}");

    let far = [("src/far.al", FAR_CODE)];
    let v = check(MILL_BUILD, Some(&far), "commit", FAIL_OPEN);
    let [evaluated, _, passed, _] = counts(&v);
    assert_eq!((open(&v), passed), (vec![], evaluated), "{v:#}");
}

/// Into another app: with its source an overload commits; with its symbols alone nobody can tell. The
/// certain call is as before: a violation with source, and passed without (ENG-704's next step).
#[test]
fn an_overload_of_another_app_names_the_app() {
    let line = line_of(MILL_FAR, "procedure Undecided()");
    let undecided = r#"Codeunit "Mill Far"::Undecided"#.to_string();
    for (sources, unread, counted) in [
        (&[("src/far.al", FAR_CODE)][..], "", [2, 1, 0, 1]),
        (&[][..], ", whose code alsem can't read", [2, 0, 1, 1]),
    ] {
        let v = check(MILL_FAR, Some(sources), "commit", FAIL_OPEN);
        let far = |ty: &str| format!(r#"Codeunit "Far Work"::Grind({ty}) of the app Far{unread}"#);
        let overloads = format!("{}; or {}", far("Integer"), far("Text"));
        let want = vec![(undecided.clone(), reason("Far.Grind", line, &overloads))];
        assert_eq!((open(&v), counts(&v)), (want, counted), "{v:#}");
    }
}

/// Of what an unread overload does only the way there is known: that it is inherited, and by which step. A rule
/// that this alone rules out stays shut, and everything else is open, in `when` and in `except`. With the
/// source the same rule has an answer.
#[test]
fn a_rule_is_asked_what_an_unread_overload_may_do() {
    let far = [("src/far.al", FAR_CODE)];
    let commit_and = |more: &str| format!("commit\n      {more}");
    let commit = || "commit".to_string();
    let except = |what: &str| format!("    except:\n      {what}\n");
    let facts = |what: &str| format!("    facts: {what}\n");
    // `op` and what follows it in `when`, more of the rule, and how many are not judged: without the source
    // of the other app, and with it.
    for (op, more, unread, read) in [
        (commit(), String::new(), 1, 1),
        (commit_and("capability.origin: direct"), String::new(), 0, 0),
        (
            commit_and("capability.origin: inherited"),
            String::new(),
            1,
            1,
        ),
        (
            commit_and("capability.via: event-dispatch"),
            String::new(),
            0,
            0,
        ),
        (commit_and("capability.via: call"), String::new(), 1, 1),
        (
            commit_and("capability.confidence: static"),
            String::new(),
            1,
            1,
        ),
        (
            commit_and("capability.resourceKind: transaction"),
            String::new(),
            1,
            1,
        ),
        (
            commit_and("capability.resourceKind: http"),
            String::new(),
            1,
            0,
        ),
        ("insert".to_string(), String::new(), 1, 0),
        (
            "insert\n      capability.resource.table.name: Any*".to_string(),
            String::new(),
            1,
            0,
        ),
        (commit(), facts("inherited"), 1, 1),
        (commit(), facts("direct"), 0, 0),
        (commit(), except("capability.origin: inherited"), 0, 0),
        (commit(), except("capability.origin: direct"), 1, 1),
        (commit(), except("capability.via: call"), 0, 0),
        (commit(), except("capability.via: event-dispatch"), 1, 1),
        (commit(), except("capability.op: commit"), 1, 0),
        (commit(), except("capability.op: insert"), 1, 1),
        (
            commit(),
            except("capability.resourceKind: transaction"),
            1,
            0,
        ),
        (
            commit(),
            except("capability.resource.table.name: Any*"),
            1,
            1,
        ),
    ] {
        for (sources, want) in [(&far[..], read), (&[][..], unread)] {
            let why = format!("{op} {more}, {} files", sources.len());
            let v = check(MILL_FAR, Some(sources), &op, &format!("{FAIL_OPEN}{more}"));
            let rows: Vec<String> = open(&v).into_iter().map(|(routine, _)| routine).collect();
            let undecided = vec![r#"Codeunit "Mill Far"::Undecided"#.to_string(); want];
            assert_eq!(rows, undecided, "{why}: {v:#}");
            // Without `onUnknown` it gets a finding instead, and where it passes none.
            let v = check(MILL_FAR, Some(sources), &op, &more);
            let hits = (v["findings"].as_array().unwrap().iter())
                .filter(|f| {
                    f["rootCause"]
                        .as_str()
                        .unwrap()
                        .contains("the call Far.Grind")
                })
                .count();
            assert_eq!((hits, counts(&v)[3]), (want, want as u64), "{why}: {v:#}");
        }
    }
}

/// Of two open calls the one that can be named; a lone candidate has another beside it; a call in another app
/// names that app, not its id.
#[test]
fn the_reason_names_what_is_open() {
    let far = [("src/far.al", FAR_CODE)];
    let v = check(MILL_BOTH, Some(&far), "commit", FAIL_OPEN);
    let grind = r#"Codeunit "Far Work"::Grind(Integer) of the app Far; or Codeunit "Far Work"::Grind(Text) of the app Far"#;
    let beyond = format!(
        "alsem can't decide which procedure the call Grind at src/far.al:{} of the app Far runs, and it may break the rule: {grind}",
        line_of(FAR_CODE, "procedure Outer()")
    );
    let mixed = reason("Far.Grind", line_of(MILL_BOTH, "Far.Grind(Gone"), grind);
    let tally = reason(
        "S.TableCaption",
        line_of(MILL_BOTH, "procedure Tally()"),
        r#"Table "Mill Sack"::TableCaption(); or another one, such as a method of the platform"#,
    );
    let want = [("Beyond", beyond), ("Mixed", mixed), ("Tally", tally)]
        .map(|(name, why)| (format!(r#"Codeunit "Mill Both"::{name}"#), why));
    assert_eq!(open(&v), want, "{v:#}");
}
