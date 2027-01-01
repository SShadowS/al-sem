//! ENG-1384: an error that a call raises only for some values isn't worded as a certain one by
//! `policy check`. No rule can name such an error, so these leave the kind of effect open.
//!
//! DISCRIMINATION: with `CallMayRaise` out of `ErrorMarker::only_may_raise`, `Opens` reads `likely` in
//! [`what_only_may_raise_is_possible`]; with `TruncateMayBeTemporary` out of it, `Clears` does.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::cli_eng762_configured_readers::{ARM_CALL, TWO_CALLS, edited};

/// `Checked` can't fail, and alsem doesn't read the check.
const SHELF: &str = r#"table 50984 "Seed"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
codeunit 50985 "Seed Work"
{
}
codeunit 50986 "Seed Shelf"
{
    procedure Opens(T: JsonToken; var O: JsonObject) begin O := T.AsObject(); end;
    procedure Checked(T: JsonToken; var O: JsonObject) begin if not T.IsObject() then exit; O := T.AsObject(); end;
    procedure Shares(Whole: Decimal; Parts: Decimal): Decimal begin exit(Whole / Parts); end;
    procedure Above(T: JsonToken; var O: JsonObject) begin Opens(T, O); end;
    procedure Refuses(T: JsonToken; var O: JsonObject) begin O := T.AsObject(); Error('No seed'); end;
    procedure Looks(var S: Record "Seed") begin S.TestField(Mark); end;
    procedure Clears(var S: Record "Seed") begin S.Truncate(); end;
    procedure ClearsOwn() var S: Record "Seed" temporary; begin S.Truncate(); end;
    procedure Runs() begin if Codeunit.Run(Codeunit::"Seed Work") then; end;
    procedure Sends(Kind: Integer; T: JsonToken; var O: JsonObject) var Client: HttpClient; Body: HttpContent; Answer: HttpResponseMessage; begin if Kind = 1 then if Client.Post('https://example.com/seed', Body, Answer) then; O := T.AsObject(); end;
    procedure Counts(N: Integer): Integer begin exit(N + 1); end;
}
"#;

/// The rules: everything the object does, what a procedure does itself, the errors alone, and one that
/// also asks for the HTTP method.
const RULES: [(&str, &str); 4] = [
    ("all", "when: { object.name: [\"Seed Shelf\"] }"),
    ("own", "when: { capability.via: self }"),
    (
        "errors",
        "when: { object.name: [\"Seed Shelf\"] }, except: { capability.resourceKind: [table, codeunit, transaction, http, ui] }",
    ),
    (
        "either",
        "when: { any: [ { capability.resource.http.method: Post }, { capability.via: self } ] }",
    ),
];

const MAY: &str = "may raise an error: that depends on a value or a record that alsem doesn't know";

/// What `alsem policy check` prints for [`SHELF`] and [`RULES`].
fn check(format: &str) -> String {
    let t = tempfile::tempdir().unwrap();
    let app = r#"{"id":"50980000-0000-0000-0000-000000001384","name":"Seeds","publisher":"T","version":"1.0.0.0"}"#;
    let rules: String = (RULES.iter())
        .map(|(id, more)| {
            format!(
                "  - {{ id: {id}, title: {id}, severity: high, facts: any, onUnknown: fail-open, requireCoverage: any, {more} }}\n"
            )
        })
        .collect();
    let policy = format!("version: 1\nrules:\n{rules}");
    for (name, text) in [("app.json", app), ("Shelf.al", SHELF)] {
        std::fs::write(t.path().join(name), text).unwrap();
    }
    said(t.path(), &policy, format)
}

/// What `alsem policy check` prints in the workspace `ws` for `policy`.
fn said(ws: &Path, policy: &str, format: &str) -> String {
    std::fs::write(ws.join("policy.yaml"), policy).unwrap();
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .current_dir(ws)
        .args(["policy", "check", ".", "--policy", "policy.yaml"])
        .args(["--format", format, "--deterministic"])
        .output()
        .expect("spawn alsem");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    String::from_utf8(out.stdout).unwrap()
}

/// `(rule, procedure)` of every finding, and the finding.
fn findings(doc: &Value) -> BTreeMap<(String, String), Value> {
    let found = doc["findings"].as_array().unwrap();
    let all: BTreeMap<_, _> = (found.iter())
        .map(|f| {
            let line = f["primaryLocation"]["range"]["startLine"].as_u64().unwrap();
            let text = SHELF.lines().nth(usize::try_from(line).unwrap() - 1);
            let name = text.and_then(|t| t.split("procedure ").nth(1));
            let name = name.expect("a procedure's line").split('(').next().unwrap();
            let rule = f["detector"].as_str().unwrap();
            let rule = rule.strip_prefix("policy-").unwrap();
            ((rule.to_string(), name.to_string()), f.clone())
        })
        .collect();
    assert_eq!(
        all.len(),
        found.len(),
        "a procedure is reported once per rule"
    );
    all
}

/// Each row: a procedure, and its confidence by each of [`RULES`] (`-`: no report).
#[test]
fn what_only_may_raise_is_possible() {
    let doc: Value = serde_json::from_str(&check("json")).unwrap();
    let found = findings(&doc);
    let rows = [
        ("Opens", ["possible", "possible", "possible", "possible"]),
        ("Checked", ["possible", "possible", "possible", "possible"]),
        ("Shares", ["possible", "possible", "possible", "possible"]),
        ("Above", ["possible", "-", "possible", "-"]),
        // `Error` is certain, and an error too.
        ("Refuses", ["likely", "likely", "likely", "likely"]),
        ("Looks", ["likely", "likely", "likely", "likely"]),
        // The delete is certain, and whether the record is temporary isn't known.
        ("Clears", ["likely", "likely", "possible", "likely"]),
        ("ClearsOwn", ["likely", "likely", "likely", "likely"]),
        ("Runs", ["likely", "likely", "likely", "likely"]),
        // The `Post` is only possible, which counts only for a rule that asks for the method.
        ("Sends", ["likely", "likely", "possible", "possible"]),
        ("Counts", ["-", "-", "-", "-"]),
    ];
    let mut wrong = Vec::new();
    for (name, want) in rows {
        for ((rule, _), want) in RULES.iter().zip(want) {
            let f = found.get(&(rule.to_string(), name.to_string()));
            let level = f.map_or("-", |f| f["confidence"]["level"].as_str().unwrap());
            if level != want {
                wrong.push(format!("{rule} {name}: {level}, not {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    for (rule, (matched, possible)) in [
        ("all", (10, 4)),
        ("own", (9, 3)),
        ("errors", (10, 6)),
        ("either", (9, 4)),
    ] {
        let sums = doc["ruleSummaries"].as_array().unwrap();
        let sum = sums.iter().find(|s| s["ruleId"] == rule).unwrap();
        assert_eq!(sum["routinesMatched"], matched, "{rule}");
        assert_eq!(sum["routinesMatchedPossible"], possible, "{rule}");
    }
}

/// `BothRoot` divides by itself, and only a configured workflow's arm sends and commits. `direct` gets no
/// arm. Discrimination: with `judged` alone in `match_note`, `any` reads `possible`, as if nothing certain
/// stood beside the division.
#[test]
fn a_workflows_certain_effect_beside_it_keeps_the_report_certain() {
    let divides = format!("{ARM_CALL}        if 7 / Random(2) > 1 then;\n");
    let (_t, ws) = edited(&[(TWO_CALLS, &divides)]);
    let levels = ["any", "direct"].map(|facts| {
        let policy = format!(
            "version: 1\nrules:\n  - {{ id: both, title: t, severity: high, facts: {facts}, onUnknown: fail-open, requireCoverage: any, when: {{ routine.name: BothRoot }}, except: {{ capability.resourceKind: [table, codeunit, event, ui] }} }}\n"
        );
        let doc: Value = serde_json::from_str(&said(Path::new(&ws), &policy, "json")).unwrap();
        let found = doc["findings"].as_array().unwrap();
        assert_eq!(found.len(), 1, "{facts}: {found:#?}");
        assert!(found[0].to_string().contains(MAY), "{facts}: {found:#?}");
        found[0]["confidence"]["level"].as_str().unwrap().to_string()
    });
    assert_eq!(levels, ["likely", "possible"]);
}

/// `BothRoot` may send a `Get`, and only a workflow's arm commits. ENG-809 calls that possible: the code's
/// own request decides. With an error that may come beside it, the certain commit counts too.
/// Discrimination: with `judged` alone in `match_note`, both read `possible`.
#[test]
fn beside_a_possible_request_and_such_an_error_a_workflows_certain_effect_decides() {
    let levels = ["", "        if 7 / Random(2) > 1 then;\n"].map(|divides| {
        let calls = format!("{ARM_CALL}        Deep.Send();\n{divides}");
        let (_t, ws) = edited(&[
            (TWO_CALLS, &calls),
            // The arm's insert may fail, which is certain too: only its commit is to decide.
            (
                "        Deep.Work();\n        Deep.CommitIt();\n",
                "        Deep.CommitIt();\n",
            ),
            (
                "        Client.Get('https://example.com', Response);\n",
                "        if Random(2) > 1 then if Client.Get('https://example.com', Response) then;\n",
            ),
        ]);
        let policy = "version: 1\nrules:\n  - { id: mixed, title: t, severity: high, facts: any, onUnknown: fail-open, requireCoverage: any, when: { routine.name: BothRoot, any: [ { capability.resource.http.method: Get }, { capability.via: [self, call] } ] }, except: { capability.resourceKind: [table, codeunit, event, ui] } }\n";
        let doc: Value = serde_json::from_str(&said(Path::new(&ws), policy, "json")).unwrap();
        let found = doc["findings"].as_array().unwrap();
        assert_eq!(found.len(), 1, "{divides}: {found:#?}");
        found[0]["confidence"]["level"].as_str().unwrap().to_string()
    });
    assert_eq!(levels, ["possible", "likely"]);
}

/// Only a configured workflow's arm divides: the report names the error and the workflow.
#[test]
fn an_error_only_a_workflow_reaches_says_so_too() {
    let (_t, ws) = edited(&[
        (
            "        Deep.Work();\n        Deep.CommitIt();\n",
            "        Deep.CommitIt();\n",
        ),
        (
            "        Client.Get('https://example.com', Response);\n",
            "        if 7 / Random(2) > 1 then;\n",
        ),
    ]);
    let policy = "version: 1\nrules:\n  - { id: arm, title: t, severity: high, facts: any, onUnknown: fail-open, requireCoverage: any, when: { routine.name: ArmRoot }, except: { capability.resourceKind: [table, codeunit, transaction, event, ui] } }\n";
    let doc: Value = serde_json::from_str(&said(Path::new(&ws), policy, "json")).unwrap();
    let found = doc["findings"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["confidence"]["level"], "possible");
    let cause = found[0]["rootCause"].as_str().unwrap();
    let workflow = "reached only through a configured workflow (Workflow Response Handling), only if such a workflow is set up";
    assert!(cause.ends_with(&format!(" [{MAY}; {workflow}]")), "{cause}");
}

/// Errors that no value decides stay certain: a `Truncate` on a table whose delete event has a
/// subscriber, and a try call, which the server's setting may refuse.
#[test]
fn an_error_no_value_decides_stays_certain() {
    const POD: &str = r#"table 50987 "Pod"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
codeunit 50988 "Pod Watch"
{
    [EventSubscriber(ObjectType::Table, Database::"Pod", 'OnAfterDeleteEvent', '', false, false)]
    local procedure Watch() begin end;
}
codeunit 50989 "Pod Work"
{
    procedure Clears(var P: Record "Pod") begin P.Truncate(); end;
    procedure Tries() begin if Trial() then; end;
    [TryFunction]
    local procedure Trial() begin end;
}
"#;
    let t = tempfile::tempdir().unwrap();
    let app = r#"{"id":"50980000-0000-0000-0000-000000001385","name":"Pods","publisher":"T","version":"1.0.0.0"}"#;
    std::fs::write(t.path().join("app.json"), app).unwrap();
    std::fs::write(t.path().join("Pod.al"), POD).unwrap();
    let policy = "version: 1\nrules:\n  - { id: errors, title: t, severity: high, facts: any, onUnknown: fail-open, requireCoverage: any, when: { object.name: [\"Pod Work\"] }, except: { capability.resourceKind: [table, codeunit, event, ui] } }\n";
    let doc: Value = serde_json::from_str(&said(t.path(), policy, "json")).unwrap();
    let found = doc["findings"].as_array().unwrap();
    let levels: Vec<_> = (found.iter())
        .map(|f| f["confidence"]["level"].as_str().unwrap())
        .collect();
    assert_eq!(levels, ["likely", "likely"], "{found:#?}");
    let text = doc.to_string();
    for marker in ["truncate-subscribed", "write-in-try"] {
        assert!(text.contains(marker), "{marker}: {text}");
    }
}

/// The words stand on the error's own line also where the report is certain for another reason.
#[test]
fn every_format_says_may_raise() {
    let doc: Value = serde_json::from_str(&check("json")).unwrap();
    let found = findings(&doc);
    let finding = |rule: &str, name: &str| &found[&(rule.to_string(), name.to_string())];
    let marked = |rule: &str, name: &str| {
        let path = finding(rule, name)["evidencePath"].as_array().unwrap();
        let notes = path.iter().map(|e| e["note"].as_str().unwrap());
        notes.filter(|n| n.ends_with(&format!(", {MAY}"))).count()
    };
    let cause = |rule: &str, name: &str| finding(rule, name)["rootCause"].as_str().unwrap();
    for name in ["Opens", "Refuses", "Clears", "Sends"] {
        assert_eq!(marked("all", name), 1, "{name}");
    }
    for name in ["Looks", "ClearsOwn", "Runs"] {
        assert_eq!(marked("all", name), 0, "{name}");
    }
    assert!(cause("all", "Opens").ends_with(&format!(" [{MAY}]")));
    assert!(!cause("all", "Refuses").contains("may raise"));
    let both = cause("either", "Sends");
    assert!(both.contains("[may send Post: "), "{both}");
    assert!(both.ends_with(&format!("; {MAY}]")), "{both}");

    let text = check("human");
    // Four in `all`, three in `own`, six in `errors`, four in `either`.
    assert_eq!(text.matches(MAY).count(), 17, "{text}");
    assert!(text.contains("matched=10 (4 only possible)"), "{text}");
    assert!(check("sarif").contains(MAY));
}
