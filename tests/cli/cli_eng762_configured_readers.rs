//! ENG-762: the readers of the written facts (policy, the snapshot file, diff, the raise view)
//! where a configured dispatch is the only way to an effect. The capability cone leaves the
//! dispatcher's arms out, so each of these has to ask for them: an effect behind an arm is
//! never "not there", and the text says when only an arm has it.
//!
//! The workspace is `tests/fixtures/configured-detectors/ws`: `ArmRoot` commits, calls HTTP,
//! writes "WF Deep Log" and reads "WF Side Log" only through the arm; `BothRoot` also writes
//! "WF Deep Log" by code. `master-v5.cbor.gz` there is that workspace's snapshot, written by
//! the engine before the arms were told apart (schema version 5, commit 7b4b6f23f:
//! `alsem fingerprint ws --format cbor.gz --deterministic`). It can't be written again by a
//! newer build: after a change to the fixture's AL, make it from that commit.
//!
//! Every test runs the shipped binary.

use std::path::{Path, PathBuf};
use std::process::Command;

use al_sem::engine::gate::snapshot_deserialize::deserialize_snapshot;
use al_sem::engine::l5::snapshot_full::to_sorted_json;
use serde_json::Value;

use crate::copy_dir;

const ONLY: &str = "only through a configured workflow (Workflow Response Handling)";
pub(crate) const TWO_CALLS: &str =
    "        Handling.ExecuteResponse(V, StepInstance, V);\n        Deep.Work();\n";
pub(crate) const ARM_CALL: &str = "        Handling.ExecuteResponse(V, StepInstance, V);\n";
/// `BothRoot` without its own write: only the arm still reaches it.
const NO_DIRECT_CALL: (&str, &str) = (TWO_CALLS, ARM_CALL);
/// The arm's routine without the write.
const NO_ARM_WRITE: (&str, &str) = (
    "        Deep.Work();\n        Deep.CommitIt();\n",
    "        Deep.CommitIt();\n",
);

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/configured-detectors")
}

fn v5() -> String {
    path(&fixture().join("master-v5.cbor.gz"))
}

fn path(p: &Path) -> String {
    p.to_str().unwrap().to_string()
}

/// A copy of the fixture with each `(from, to)` applied to its AL (asserted to apply once),
/// and the workspace's path.
pub(crate) fn edited(edits: &[(&str, &str)]) -> (tempfile::TempDir, String) {
    let t = tempfile::tempdir().unwrap();
    copy_dir(&fixture(), t.path());
    let ws = t.path().join("ws");
    let al = ws.join("src/Workflow.al");
    let mut text = std::fs::read_to_string(&al).unwrap();
    for (from, to) in edits {
        assert_eq!(text.matches(from).count(), 1, "{from:?} applies once");
        text = text.replacen(from, to, 1);
    }
    std::fs::write(&al, text).unwrap();
    (t, path(&ws))
}

pub(crate) fn alsem(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// `alsem diff old new`: each finding as (kind, subject, op, whether it carries the
/// configured-dispatch condition), sorted.
fn diff(old: &str, new: &str) -> Vec<(String, String, String, bool)> {
    let out = alsem(&["diff", old, new, "--format", "json", "--deterministic"]);
    let doc: Value = serde_json::from_str(&out).unwrap();
    let payload = &doc["payload"];
    // The version 5 file was written by alsem 3.1.0: a warning after the next release.
    let diagnostics = payload["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .all(|d| d["kind"] == "alsem-version-mismatch"),
        "{diagnostics:?}"
    );
    let mut got: Vec<_> = payload["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let text = |v: &Value| v.as_str().unwrap_or("-").to_string();
            let condition = &f["details"]["condition"];
            if !condition.is_null() {
                assert_eq!(condition, "configuredDispatch", "{f}");
            }
            (
                text(&f["kind"]),
                text(&f["subject"]["displayName"]),
                text(&f["details"]["op"]),
                !condition.is_null(),
            )
        })
        .collect();
    got.sort();
    got
}

/// A snapshot file as JSON.
fn snapshot(file: &str) -> Value {
    let tree = deserialize_snapshot(&std::fs::read(file).unwrap(), None).expect("loads");
    serde_json::from_str(&to_sorted_json(&tree)).unwrap()
}

// ---------------------------------------------------------------------------
// Policy
// ---------------------------------------------------------------------------

const POLICY: &str = r#"version: 1
rules:
  - { id: no-commit, title: t, severity: high, facts: any, when: { routine.name: "*Root", capability.op: commit } }
  - { id: no-http, title: t, severity: high, facts: any, when: { routine.name: "*Root", capability.resourceKind: http } }
  - { id: no-insert, title: t, severity: high, facts: any, when: { routine.name: "*Root", capability.op: insert } }
  - { id: no-either, title: t, severity: high, facts: any, when: { routine.name: "*Root", capability.op: [insert, commit] } }
  - { id: own-code, title: t, severity: high, facts: direct, when: { routine.name: "*Root", capability.op: [insert, commit] } }
"#;

/// The first three rules: 6 violations, as before the arms were told apart (the cone alone
/// gave 1). The text says when no code path breaks the rule; where one does it is as before,
/// also when an arm fact matched too (`no-either` on `BothRoot`). `facts: direct` asks for the
/// routine's own code and gets no arm.
#[test]
fn policy_judges_a_forbidden_effect_on_code_and_arms() {
    let (t, ws) = edited(&[]);
    let policy = t.path().join("policy.yaml");
    std::fs::write(&policy, POLICY).unwrap();
    let out = alsem(&[
        "policy",
        "check",
        &ws,
        "--policy",
        &path(&policy),
        "--format",
        "json",
        "--deterministic",
    ]);
    let doc: Value = serde_json::from_str(&out).unwrap();
    let al = std::fs::read_to_string(fixture().join("ws/src/Workflow.al")).unwrap();
    let line_of = |name: &str| {
        let at = al
            .lines()
            .position(|l| l.contains(&format!("procedure {name}(")));
        at.unwrap() as u64 + 1
    };
    let mut got: Vec<(String, &str, u64, bool)> = Vec::new();
    for f in doc["findings"].as_array().unwrap() {
        let line = f["primaryLocation"]["range"]["startLine"].as_u64().unwrap();
        let name = ["ArmRoot", "BothRoot"]
            .into_iter()
            .find(|n| line_of(n) == line)
            .expect("one of the two roots");
        let root = f["rootCause"].as_str().unwrap();
        // "Policy <id> matched <n> fact(s) on routine <routine>." and, for an arm, the suffix.
        let (head, tail) = root.split_once(" on routine ").expect(root);
        let n = head.split("matched ").nth(1).unwrap();
        let n: u64 = n.split(' ').next().unwrap().parse().unwrap();
        let only_arm = tail.ends_with(&format!(". [reached {ONLY}]"));
        assert!(only_arm || !root.contains("configured workflow"), "{root}");
        let arm_notes = f["evidencePath"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| {
                let note = s["note"].as_str().unwrap();
                note.ends_with(&format!(", reached {ONLY}"))
            })
            .count() as u64;
        assert_eq!(only_arm, arm_notes == n, "the notes name each arm fact");
        got.push((
            f["detector"].as_str().unwrap().to_string(),
            name,
            n,
            only_arm,
        ));
    }
    got.sort();
    let want = [
        ("policy-no-commit", "ArmRoot", 1, true),
        ("policy-no-commit", "BothRoot", 1, true),
        ("policy-no-either", "ArmRoot", 2, true),
        ("policy-no-either", "BothRoot", 2, false),
        ("policy-no-http", "ArmRoot", 1, true),
        ("policy-no-http", "BothRoot", 1, true),
        ("policy-no-insert", "ArmRoot", 1, true),
        ("policy-no-insert", "BothRoot", 1, false),
    ]
    .map(|(d, r, n, a)| (d.to_string(), r, n, a));
    assert_eq!(got, want);
}

/// A policy may forbid one HTTP method, so an arm's POST is told from code's GET in the same
/// root: the GET does not stand in for it. The control: without the arm's POST the rule holds.
#[test]
fn policy_finds_an_arms_post_beside_codes_get() {
    const GET: &str = "        Client.Get('https://example.com', Response);\n";
    const LOOK: &str = "    procedure Look()\n";
    const VARS: &str = "        Response: HttpResponseMessage;\n";
    let fetch = format!(
        "    procedure Fetch()\n    var\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n    begin\n{GET}    end;\n\n{LOOK}"
    );
    let vars = format!("{VARS}        Content: HttpContent;\n");
    let both = format!("{TWO_CALLS}        Deep.Fetch();\n");
    let post = "        Client.Post('https://example.com', Content, Response);\n";
    let found = |post: &str| -> Vec<(String, bool)> {
        let (t, ws) = edited(&[
            (VARS, &vars),
            (GET, post),
            (LOOK, &fetch),
            (TWO_CALLS, &both),
        ]);
        let policy = t.path().join("policy.yaml");
        // `resourceKind` first: a fact of another kind has no method, which is unknown, and an
        // unknown with no match is a fail-closed finding of its own.
        let rule = |method: &str| {
            format!(
                "  - {{ id: no-{}, title: t, severity: high, facts: any, when: {{ routine.name: \"BothRoot\", capability.resourceKind: http, capability.resource.http.method: {method} }} }}\n",
                method.to_lowercase()
            )
        };
        let rules = format!("version: 1\nrules:\n{}{}", rule("Get"), rule("Post"));
        std::fs::write(&policy, rules).unwrap();
        let out = alsem(&[
            "policy",
            "check",
            &ws,
            "--policy",
            &path(&policy),
            "--format",
            "json",
            "--deterministic",
        ]);
        let doc: Value = serde_json::from_str(&out).unwrap();
        let mut got: Vec<_> = doc["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let only_arm = f["rootCause"].as_str().unwrap().contains(ONLY);
                (f["detector"].as_str().unwrap().to_string(), only_arm)
            })
            .collect();
        got.sort();
        got
    };
    let get = ("policy-no-get".to_string(), false);
    assert_eq!(found(post), [get.clone(), ("policy-no-post".into(), true)]);
    assert_eq!(found(GET), [get]);
}

/// sol r2 #2: a POST is found whether an arm makes it or code does, behind a nearer GET. The
/// root's nearest HTTP call is a GET (`Fetch`) and a farther one a POST (`Relay` ->
/// `PostFromCode`). Since ENG-809 code keeps a row for each method, so with the arm's call a GET
/// the code POST is found too. The control: with neither, none is.
#[test]
fn policy_finds_an_arms_post_beside_a_code_post_behind_a_get() {
    const GET: &str = "        Client.Get('https://example.com', Response);\n";
    const LOOK: &str = "    procedure Look()\n";
    const VARS: &str = "        Response: HttpResponseMessage;\n";
    let post = "        Client.Post('https://example.com', Content, Response);\n";
    let procs = format!(
        "    procedure Fetch()\n    var\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n    begin\n{GET}    end;\n\n    procedure Relay()\n    begin\n        PostFromCode();\n    end;\n\n    procedure PostFromCode()\n    var\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n        Content: HttpContent;\n    begin\n{post}    end;\n\n{LOOK}"
    );
    let vars = format!("{VARS}        Content: HttpContent;\n");
    let calls = format!("{TWO_CALLS}        Deep.Fetch();\n        Deep.Relay();\n");
    let found = |arm: &str, root_calls: &str| -> Vec<String> {
        let (t, ws) = edited(&[
            (VARS, &vars),
            (GET, arm),
            (LOOK, &procs),
            (TWO_CALLS, root_calls),
        ]);
        let policy = t.path().join("policy.yaml");
        std::fs::write(
            &policy,
            "version: 1\nrules:\n  - { id: no-post, title: t, severity: high, facts: inherited, when: { routine.name: \"BothRoot\", capability.resourceKind: http, capability.resource.http.method: Post } }\n",
        )
        .unwrap();
        let out = alsem(&[
            "policy",
            "check",
            &ws,
            "--policy",
            &path(&policy),
            "--format",
            "json",
            "--deterministic",
        ]);
        let doc: Value = serde_json::from_str(&out).unwrap();
        doc["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["detector"].as_str().unwrap().to_string())
            .collect()
    };
    let fetch_only = format!("{TWO_CALLS}        Deep.Fetch();\n");
    assert_eq!(found(post, &calls), ["policy-no-post"], "both POST");
    assert_eq!(found(post, &fetch_only), ["policy-no-post"], "the arm's");
    assert_eq!(found(GET, &calls), ["policy-no-post"], "code's");
    assert!(found(GET, &fetch_only).is_empty(), "no POST");
}

/// A copy of the fixture whose arm runs `arm` and then `also`, and whose `BothRoot` also runs `code`.
fn sending(arm: &str, also: &str, code: &str) -> (tempfile::TempDir, String) {
    const GET: &str = "        Client.Get('https://example.com', Response);\n";
    const LOOK: &str = "    procedure Look()\n";
    const VARS: &str = "        Response: HttpResponseMessage;\n";
    let vars = format!("{VARS}        Content: HttpContent;\n        Kind: Integer;\n");
    let body = |name: &str, body: &str| {
        format!(
            "    procedure {name}\n    var\n        Client: HttpClient;\n{VARS}        Content: HttpContent;\n    begin\n        {body}\n    end;\n\n"
        )
    };
    let procs = [
        &body("Store(Kind: Integer)", code),
        &body("Also(Kind: Integer)", also),
        LOOK,
    ];
    edited(&[
        (VARS, &vars),
        (GET, &format!("        {arm}\n")),
        (LOOK, &procs.map(ToString::to_string).concat()),
        (
            "        Deep.Send();\n",
            // A value that alsem doesn't know: a fixed one would decide (ENG-1303).
            "        Deep.Send();\n        Deep.Also(Random(2));\n",
        ),
        (
            TWO_CALLS,
            &format!("{TWO_CALLS}        Deep.Store(Random(2));\n"),
        ),
    ])
}

/// ENG-1303: the value that a workflow's arm passes decides which method it sends with.
/// Discrimination: with no method chosen, each value gives what `Random(2)` gives.
#[test]
fn policy_reads_the_value_that_a_workflows_arm_passes() {
    const BY_KIND: &str = "case Kind of\n            1: Client.Get('https://example.com', Response);\n            2: Client.Post('https://example.com', Content, Response);\n        end;";
    const PASSED: &str = "Deep.Also(Random(2));";
    for (value, sends, may) in [
        ("1", &["Get"][..], &[][..]),
        ("2", &["Post"], &[]),
        ("3", &[], &[]),
        ("Random(2)", &[], &["Get", "Post"]),
    ] {
        let (t, ws) = sending("", BY_KIND, "");
        let al = Path::new(&ws).join("src/Workflow.al");
        let text = std::fs::read_to_string(&al).unwrap();
        assert_eq!(text.matches(PASSED).count(), 1);
        std::fs::write(&al, text.replace(PASSED, &format!("Deep.Also({value});"))).unwrap();
        let policy = t.path().join("policy.yaml");
        let rule = "version: 1\nrules:\n  - { id: no-send, title: t, severity: high, facts: any, when: { routine.name: \"BothRoot\", capability.resourceKind: http, capability.resource.http.method: [Get, Post] } }\n";
        std::fs::write(&policy, rule).unwrap();
        let policy = path(&policy);
        let doc = alsem(&[
            "policy",
            "check",
            &ws,
            "--policy",
            &policy,
            "--format",
            "json",
            "--deterministic",
        ]);
        let doc: Value = serde_json::from_str(&doc).unwrap();
        let found = doc["findings"].as_array().unwrap();
        let names = |key: &str| -> Vec<&str> {
            let list = found.iter().flat_map(|f| {
                let field = f["configuredWorkflow"][key].as_array();
                field.into_iter().flatten()
            });
            list.map(|m| m.as_str().unwrap()).collect()
        };
        assert_eq!(
            (names("sends"), names("maySend")),
            (sends.to_vec(), may.to_vec()),
            "{value}: {doc:#}"
        );
        assert_eq!(found.len(), usize::from(value != "3"), "{value}: {doc:#}");
    }
}

/// ENG-809: a workflow's arm and code both send, and one rule forbids their methods. The report is one,
/// says "possible" when code only may send, and names the arm's method and its condition in the JSON's
/// text, a field of its own, the text output and SARIF.
#[test]
fn policy_names_the_arms_method_beside_codes() {
    const GET: &str = "Client.Get('https://example.com', Response);";
    const MAYBE_GET: &str = "if Kind = 1 then Client.Get('https://example.com', Response);";
    const POST: &str = "Client.Post('https://example.com', Content, Response);";
    const PUT: &str = "Client.Put('https://example.com', Content, Response);";
    const MAYBE_PUT: &str =
        "if Kind = 1 then Client.Put('https://example.com', Content, Response);";
    const MAY: &str = "alsem can't prove which method is sent, or whether it is sent";
    const DISPATCHER: &str = "Workflow Response Handling";
    let beside = |code: &str, arm: &str| {
        format!(
            "[may send {code}: {MAY}; a configured workflow ({DISPATCHER}) sends {arm}, but only if such a workflow is set up]"
        )
    };
    let only =
        |arm: &str| format!("[sends {arm} only if such a workflow is set up: reached {ONLY}]");
    let field = |sends: &[&str]| serde_json::json!({ "name": DISPATCHER, "sends": sends });
    // A URL that isn't written out makes a row of its own.
    const GET_ANY: &str = "Client.Get(Format(Kind), Response);";
    const MAYBE_GET_ANY: &str = "if Kind = 1 then Client.Get(Format(Kind), Response);";
    let both_ways = format!(
        "{MAYBE_GET}\n        Surely(Kind);\n    end;\n\n    procedure Surely(Kind: Integer)\n    var\n        Client: HttpClient;\n        Response: HttpResponseMessage;\n    begin\n        {GET_ANY}"
    );
    // (what, the arm's two bodies, code's, the level, the text, the field, how many calls match, also
    // for a rule that names no method: there an arm's call beside code's of its kind doesn't count)
    let rows = [
        (
            "the same method",
            [GET, ""],
            MAYBE_GET,
            "possible",
            beside("Get", "Get"),
            field(&["Get"]),
            [2, 1],
        ),
        (
            "another one",
            [POST, ""],
            MAYBE_PUT,
            "possible",
            beside("Put", "Post"),
            field(&["Post"]),
            [2, 2],
        ),
        (
            "two in the arm, one method",
            [GET, GET],
            MAYBE_GET,
            "possible",
            beside("Get", "Get"),
            field(&["Get"]),
            [2, 1],
        ),
        (
            "two in the arm",
            [GET, POST],
            MAYBE_GET,
            "possible",
            beside("Get", "Get, Post"),
            field(&["Get", "Post"]),
            [3, 2],
        ),
        (
            "only the arm",
            [GET, ""],
            "",
            "likely",
            only("Get"),
            field(&["Get"]),
            [1, 1],
        ),
        (
            "only the arm, and only may",
            [MAYBE_GET, ""],
            "",
            "possible",
            format!("[may send Get: {MAY}; reached {ONLY}, only if such a workflow is set up]"),
            serde_json::json!({ "name": DISPATCHER, "sends": [], "maySend": ["Get"] }),
            [1, 1],
        ),
        (
            "both only may",
            [MAYBE_GET, ""],
            MAYBE_GET,
            "possible",
            format!("[may send Get: {MAY}]"),
            Value::Null,
            [1, 1],
        ),
        (
            "both only may, by another URL",
            [MAYBE_GET, ""],
            MAYBE_GET_ANY,
            "possible",
            format!("[may send Get: {MAY}]"),
            Value::Null,
            [2, 2],
        ),
        (
            "code surely, the same",
            [GET, ""],
            GET,
            "likely",
            String::new(),
            Value::Null,
            [1, 1],
        ),
        (
            "code surely, by another URL",
            [GET, ""],
            GET_ANY,
            "likely",
            String::new(),
            Value::Null,
            [2, 2],
        ),
        (
            "code surely, and may by the arm's URL",
            [GET, ""],
            &both_ways,
            "likely",
            String::new(),
            Value::Null,
            [2, 2],
        ),
        (
            "code surely, the arm may",
            [MAYBE_GET, ""],
            GET,
            "likely",
            String::new(),
            Value::Null,
            [1, 1],
        ),
        (
            "code surely, another",
            [POST, ""],
            PUT,
            "likely",
            String::new(),
            field(&["Post"]),
            [2, 2],
        ),
    ];
    for (what, [arm, also], code, level, note, field, matches) in rows {
        let (t, ws) = sending(arm, also, code);
        let policy = t.path().join("policy.yaml");
        std::fs::write(
            &policy,
            "version: 1\nrules:\n  - { id: no-send, title: t, severity: high, facts: any, when: { routine.name: \"BothRoot\", capability.resourceKind: http, capability.resource.http.method: [Get, Post, Put] } }\n  - { id: s-any, title: t, severity: high, facts: any, when: { routine.name: \"BothRoot\", capability.resourceKind: http } }\n",
        )
        .unwrap();
        let policy = path(&policy);
        let check = |format: &str| {
            alsem(&[
                "policy",
                "check",
                &ws,
                "--policy",
                &policy,
                "--format",
                format,
                "--deterministic",
            ])
        };
        let doc: Value = serde_json::from_str(&check("json")).unwrap();
        // (The first step of a report is the routine.)
        let reports: Vec<(&str, usize)> = (doc["findings"].as_array().unwrap().iter())
            .map(|f| {
                let steps = f["evidencePath"].as_array().unwrap().len();
                (f["detector"].as_str().unwrap(), steps - 1)
            })
            .collect();
        let want = [("policy-no-send", matches[0]), ("policy-s-any", matches[1])];
        assert_eq!(reports, want, "{what}: {doc:#}");
        let f = &doc["findings"][0];
        let counted = if level == "possible" {
            1.into()
        } else {
            Value::Null
        };
        assert_eq!(f["confidence"]["level"], level, "{what}: {doc:#}");
        assert_eq!(
            doc["ruleSummaries"][0]["routinesMatchedPossible"], counted,
            "{what}"
        );
        assert_eq!(f["configuredWorkflow"], field, "{what}: {doc:#}");
        let (human, sarif) = (check("human"), check("sarif"));
        let sarif: Value = serde_json::from_str(&sarif).unwrap();
        let message = &sarif["runs"][0]["results"][0]["message"]["text"];
        for (out, text) in [
            ("JSON", f["rootCause"].as_str().unwrap()),
            ("SARIF", message.as_str().unwrap()),
            ("text", &human),
        ] {
            assert!(text.contains(&note), "{what}, {out}: {text}");
            let silent = !["may send", "sends ", "workflow"]
                .iter()
                .any(|w| text.contains(w));
            assert_eq!(silent, note.is_empty(), "{what}, {out}: {text}");
        }
    }
}

/// ENG-809: only the policy report names an arm's certain call beside code's possible one with the same
/// method. The written file keeps code's row alone, so `alsem diff` gets no entry by it.
#[test]
fn a_written_snapshot_has_no_second_row_for_the_arms_method() {
    const GET: &str = "Client.Get('https://example.com', Response);";
    let rows = |code: &str| -> Vec<(Value, Value)> {
        let (t, ws) = sending(GET, "", code);
        let file = path(&t.path().join("new.cbor.gz"));
        alsem(&[
            "fingerprint",
            &ws,
            "--format",
            "cbor.gz",
            "--deterministic",
            "--out",
            &file,
        ]);
        let doc = snapshot(&file);
        let at = |list: &str, i: usize| doc["identities"][list][i].as_str().unwrap().to_string();
        let names = doc["identities"]["displayNames"].as_array().unwrap();
        let root = (0..names.len())
            .find(|&i| at("displayNames", i).contains("BothRoot"))
            .map(|i| at("stableIds", i))
            .unwrap();
        (doc["capabilityFacts"].as_array().unwrap().iter())
            .filter(|f| f["subject"] == *root && f["resourceKind"] == "http")
            .map(|f| (f["extra"]["possible"].clone(), f["condition"].clone()))
            .collect()
    };
    let maybe = format!("if Kind = 1 then {GET}");
    assert_eq!(rows(&maybe), [(true.into(), Value::Null)]);
    assert_eq!(rows(""), [(Value::Null, "configuredDispatch".into())]);
}

// ---------------------------------------------------------------------------
// The written snapshot
// ---------------------------------------------------------------------------

/// The written file holds every fact and permission row the version 5 file holds, field by
/// field, and marks those only an arm gives.
#[test]
fn a_written_snapshot_holds_the_arm_facts_marked_and_the_permissions() {
    let (t, ws) = edited(&[]);
    let file = path(&t.path().join("new.cbor.gz"));
    alsem(&[
        "fingerprint",
        &ws,
        "--format",
        "cbor.gz",
        "--deterministic",
        "--out",
        &file,
    ]);
    let (old, new) = (snapshot(&v5()), snapshot(&file));
    assert_eq!(old["schemaVersion"], 5);
    assert_eq!(new["schemaVersion"], 6);

    let names = new["identities"]["displayNames"].as_array().unwrap();
    let ids = new["identities"]["stableIds"].as_array().unwrap();
    let name_of = |id: &Value| names[ids.iter().position(|i| i == id).unwrap()].clone();
    // (subject, op or "right", resource or target) of the marked rows.
    let mut marked: Vec<(String, String, String)> = Vec::new();
    for key in ["capabilityFacts", "permissionFacts"] {
        let mut rows = [Vec::new(), Vec::new()];
        for (side, doc) in [&old, &new].into_iter().enumerate() {
            for row in doc[key].as_array().unwrap() {
                let mut row = row.clone();
                if let Some(c) = row.as_object_mut().unwrap().remove("condition") {
                    assert_eq!(side, 1, "version 5 has no mark");
                    assert_eq!(c, "configuredDispatch");
                    let text = |k: &str| row[k].as_str().unwrap_or("-");
                    let last = |s: &str| s.rsplit(['/', ':']).next().unwrap().to_string();
                    marked.push((
                        name_of(&row["subject"]).as_str().unwrap().to_string(),
                        row["op"].as_str().unwrap_or("right").to_string(),
                        last(if key == "capabilityFacts" {
                            text("resourceId")
                        } else {
                            text("target")
                        }),
                    ));
                }
                rows[side].push(row.to_string());
            }
            rows[side].sort();
        }
        assert!(!rows[0].is_empty());
        // ENG-345: one row more, the error of `Send`'s `HttpClient.Get`, which the old file's
        // program did not know.
        let [old_rows, new_rows] = &mut rows;
        let more: Vec<String> = new_rows
            .extract_if(.., |r| old_rows.binary_search(r).is_err())
            .collect();
        assert_eq!(old_rows, new_rows, "{key}");
        let more: Vec<(Value, Value)> = more
            .iter()
            .map(|r| serde_json::from_str::<Value>(r).unwrap())
            .map(|r| (name_of(&r["subject"]), r["op"].clone()))
            .collect();
        if key == "capabilityFacts" {
            assert_eq!(more, [("Send".into(), "error-implicit".into())]);
        } else {
            assert!(more.is_empty(), "{more:?}");
        }
    }

    marked.sort();
    let of = |subject: &str| -> Vec<(&str, &str)> {
        marked
            .iter()
            .filter(|(s, _, _)| s == subject)
            .map(|(_, op, r)| (op.as_str(), r.as_str()))
            .collect()
    };
    // Not the dispatcher's own read of "Workflow Response" (52903): code does that.
    let by_arm = [
        ("commit", "-"),
        ("error-implicit", "-"),
        ("insert", "52908"),
        ("read", "52907"),
        ("right", "52907"),
        ("right", "52908"),
        ("send", "-"),
    ];
    assert_eq!(of("ArmRoot"), by_arm);
    assert_eq!(of("ExecuteResponse"), by_arm);
    // `BothRoot` inserts by code, and needs that right by code.
    let both = [
        ("commit", "-"),
        ("read", "52907"),
        ("right", "52907"),
        ("send", "-"),
    ];
    assert_eq!(of("BothRoot"), both);
    for by_code in ["PostIt", "Work", "CommitIt"] {
        assert!(of(by_code).is_empty(), "{by_code}: {marked:?}");
    }
}

/// The dispatcher inserts "WF Deep Log" itself in the arm, and calls `Deep.Work` (the same
/// insert) before the case. The arm's fact is its own, so it is read first; the right is still
/// needed by code, and its one row carries no mark. Control: without the code call it does.
#[test]
fn a_right_code_needs_too_carries_no_mark() {
    let vars = "        WorkflowResponse: Record \"Workflow Response\";\n";
    let more = format!(
        "{vars}        ArmLog: Record \"WF Deep Log\";\n        Deep: Codeunit \"WF Deep\";\n"
    );
    let arm = (
        "                PostIt(Variant);\n",
        "                begin\n                    ArmLog.Insert();\n                    PostIt(Variant);\n                end;\n",
    );
    let get = "        if not WorkflowResponse.Get(";
    let by_code = format!("        Deep.Work();\n{get}");
    let marks = |edits: &[(&str, &str)]| -> Vec<bool> {
        let (t, ws) = edited(edits);
        let file = path(&t.path().join("new.cbor.gz"));
        alsem(&["fingerprint", &ws, "--format", "cbor.gz", "--out", &file]);
        let doc = snapshot(&file);
        let ids = doc["identities"]["stableIds"].as_array().unwrap();
        let names = doc["identities"]["displayNames"].as_array().unwrap();
        let at = names.iter().position(|n| n == "ExecuteResponse").unwrap();
        doc["permissionFacts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["subject"] == ids[at])
            .filter(|p| p["target"].as_str().unwrap().ends_with("52908"))
            .map(|p| p["condition"] == "configuredDispatch")
            .collect()
    };
    let vars = (vars, more.as_str());
    assert_eq!(marks(&[vars, arm, (get, by_code.as_str())]), [false]);
    assert_eq!(marks(&[vars, arm]), [true]);
}

// ---------------------------------------------------------------------------
// Diff
// ---------------------------------------------------------------------------

/// The guarantee: a version 5 file, as the old side, against the same AL finds nothing (the cone
/// alone gave 51 findings: 36 effects and 14 rights lost, and one effect a subscriber adds).
/// The other order (an old program's file as the new side) only records what happens: an error
/// that program did not know counts as lost.
#[test]
fn diff_of_a_version_5_file_with_the_same_code_finds_nothing() {
    let (t, ws) = edited(&[]);
    let nothing: Vec<(String, String, String, bool)> = Vec::new();
    assert_eq!(diff(&v5(), &ws), nothing);
    let file = path(&t.path().join("new.cbor.gz"));
    alsem(&["fingerprint", &ws, "--format", "cbor.gz", "--out", &file]);
    // No guarantee: `Send`'s `HttpClient.Get` raises an error (ENG-345).
    let http = ("capability-lost", "Send", "error-implicit");
    let http = (http.0.to_string(), http.1.to_string(), http.2.to_string());
    assert_eq!(diff(&file, &v5()), [(http.0, http.1, http.2, false)]);
}

/// A direct call goes away while the arm still reaches its effects: moved, never lost, and no
/// right is removed (the cone alone gave 4 `capability-lost` and 2
/// `permission-target-removed`). The other way round it moves back to code.
#[test]
fn an_effect_the_arm_still_reaches_moves_and_is_never_lost() {
    let (_old, old) = edited(&[]);
    let (_new, new) = edited(&[NO_DIRECT_CALL]);
    let moved = |kind: &str| -> Vec<(String, String, String, bool)> {
        [
            ("BothRoot", "error-implicit"),
            ("BothRoot", "insert"),
            ("LoopBoth", "error-implicit"),
            ("LoopBoth", "insert"),
        ]
        .map(|(s, op)| (kind.to_string(), s.to_string(), op.to_string(), false))
        .to_vec()
    };
    assert_eq!(
        diff(&old, &new),
        moved("capability-moved-to-configured-dispatch")
    );
    assert_eq!(diff(&new, &old), moved("capability-moved-to-code"));
    // Version 5 does not say which side an effect was on: no word about it.
    let against_v5 = diff(&v5(), &new);
    assert!(against_v5.is_empty(), "{against_v5:?}");
}

/// The arm loses its write: lost for everyone who had it, and said to be an arm's where only an
/// arm gave it. `PostIt`, the arm's routine, had it by code. Against a version 5 file the same
/// findings, with nothing about sides.
#[test]
fn a_loss_says_when_only_an_arm_had_the_effect() {
    let (_old, old) = edited(&[]);
    let (_new, new) = edited(&[NO_ARM_WRITE]);
    let got = diff(&old, &new);
    let by_arm = ["ArmRoot", "ExecuteResponse", "HandleStep", "LoopArm"];
    let by_arm = by_arm.into_iter().chain(["LoopEvent", "OnStep"]);
    let mut want: Vec<(String, String, String, bool)> = by_arm
        .map(|s| (s, true))
        .chain([("PostIt", false)])
        .flat_map(|(s, arm)| {
            // No `error-implicit`: the arm still sends (ENG-345), and that may fail too.
            [
                ("capability-lost", "insert"),
                ("permission-target-removed", "-"),
            ]
            .map(|(k, op)| (k.to_string(), s.to_string(), op.to_string(), arm))
        })
        .collect();
    want.push((
        "event-subscriber-induced-capability-lost".to_string(),
        "OnStep".to_string(),
        "-".to_string(),
        true,
    ));
    want.sort();
    assert_eq!(got, want);

    let unmarked: Vec<_> = want
        .iter()
        .map(|(k, s, op, _)| (k.clone(), s.clone(), op.clone(), false))
        .collect();
    assert_eq!(diff(&v5(), &new), unmarked);

    // The words, in the two forms that print no details.
    let human = alsem(&["diff", &old, &new]);
    let line = |s: &str| {
        let l = human
            .lines()
            .find(|l| l.contains(&format!("capability-lost: {s}")));
        l.unwrap_or_else(|| panic!("{s}: {human}")).to_string()
    };
    assert!(line("ArmRoot").ends_with(&format!(" [{ONLY}]")));
    assert!(line("PostIt").ends_with("capability-lost: PostIt"));
    let sarif = alsem(&["diff", &old, &new, "--format", "sarif"]);
    assert_eq!(sarif.matches(ONLY).count(), 13, "15 findings, 2 of PostIt");
}

/// The raise view: `BothRoot` stops raising `OnTold` itself while the arm still does. Nothing is
/// dropped (the cone alone said so). Control: the arm stops too, and then it is.
#[test]
fn a_raise_the_arm_still_makes_is_not_dropped() {
    let event = (
        "    procedure CommitIt()\n",
        "    procedure Tell()\n    begin\n        OnTold();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnTold()\n    begin\n    end;\n\n    procedure CommitIt()\n",
    );
    let arm_tells = (
        "        Deep.Look();\n",
        "        Deep.Look();\n        Deep.Tell();\n",
    );
    let both = format!("{TWO_CALLS}        Deep.Tell();\n");
    let (_old, old) = edited(&[event, arm_tells, (TWO_CALLS, both.as_str())]);
    let states = |new: &str| -> Vec<String> {
        let out = alsem(&["diff", &old, new, "--entry", "BothRoot", "--format", "json"]);
        let doc: Value = serde_json::from_str(&out).unwrap();
        let entries = doc["payload"]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0]["status"], "present");
        entries[0]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["state"].as_str().unwrap().to_string())
            .collect()
    };
    let (_arm, arm) = edited(&[event, arm_tells]);
    assert_eq!(states(&arm), Vec::<String>::new());
    let (_none, none) = edited(&[event]);
    assert_eq!(states(&none), ["dropped"]);
}
