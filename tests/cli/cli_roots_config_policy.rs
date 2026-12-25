//! ENG-1094: `alsem policy check` applies `roots.config.json`. A codeunit procedure published as a web
//! service is an exposed root only there, so without the file no `web-service-exposed` rule can match.

use std::process::Command;

const CODE: &str = r#"codeunit 50100 "Exposed"
{
    procedure Ask()
    begin
        if Confirm('Sure?') then;
    end;

    procedure Dispatch(Id: Integer)
    var
        S: Record "Dispatch Setup";
    begin
        S.Get(Id);
        Codeunit.Run(S."Codeunit Id");
    end;

    procedure Store()
    begin
        IsolatedStorage.Set('key', 'value', DataScope::Module);
    end;

    procedure Post()
    var
        E: Record "Sales Ledger Entry";
    begin
        E.Insert();
    end;

    procedure Quiet()
    begin
        if Confirm('Not exposed') then;
    end;
}
table 50101 "Dispatch Setup"
{
    fields { field(1; "No."; Integer) { } field(2; "Codeunit Id"; Integer) { } }
}
table 50102 "Sales Ledger Entry"
{
    fields { field(1; "Entry No."; Integer) { } }
}
"#;

const APP: &str = "10940000-0000-4000-8000-000000001094";

fn check(ws: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check"])
        .arg(ws)
        .args(["--format", "json", "--deterministic"])
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem")
}

/// `(rule, routine)` of every finding of `policy check`.
fn findings(ws: &std::path::Path) -> Vec<(String, String)> {
    let out = check(ws, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let mut got: Vec<(String, String)> = v["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            let line = f["primaryLocation"]["range"]["startLine"].as_u64().unwrap() as usize;
            let head = CODE.lines().nth(line - 1).unwrap_or_default().trim();
            (
                f["detector"].as_str().unwrap_or("?").to_string(),
                head.to_string(),
            )
        })
        .collect();
    got.sort();
    got
}

fn project(ws: &std::path::Path) {
    let app = format!(
        r#"{{"id": "{APP}", "name": "T1094", "publisher": "probe", "version": "1.0.0.0",
            "runtime": "13.0", "idRanges": [{{"from": 50100, "to": 50149}}]}}"#
    );
    std::fs::write(ws.join("app.json"), app).unwrap();
    std::fs::write(ws.join("Code.al"), CODE).unwrap();
}

#[test]
fn policy_check_applies_the_roots_config_overlay() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    project(ws);
    assert_eq!(findings(ws), [], "without the file nothing is exposed");

    let roots: Vec<_> = ["Ask", "Dispatch", "Store", "Post"]
        .iter()
        .map(|name| {
            serde_json::json!({
                "id": name,
                "target": {"objectId": format!("{APP}/Codeunit/50100"), "routineName": name},
                "kinds": ["web-service-exposed"],
            })
        })
        .collect();
    let config = serde_json::json!({"version": 1, "roots": roots});
    std::fs::write(ws.join("roots.config.json"), config.to_string()).unwrap();
    let want = [
        ("policy-api-no-interactive-ui", "procedure Ask()"),
        (
            "policy-api-no-user-dynamic-dispatch",
            "procedure Dispatch(Id: Integer)",
        ),
        (
            "policy-exposed-root-no-direct-ledger-write",
            "procedure Post()",
        ),
        (
            "policy-exposed-root-no-isolated-storage-write",
            "procedure Store()",
        ),
    ];
    let want = want.map(|(rule, head)| (rule.to_string(), head.to_string()));
    assert_eq!(
        findings(ws),
        want,
        "one per exposed procedure, none for `Quiet`"
    );

    // A second entry for the same routine takes nothing away, in either order.
    let entry = |id: &str, kind: &str| {
        serde_json::json!({
            "id": id,
            "target": {"objectId": format!("{APP}/Codeunit/50100"), "routineName": "Ask"},
            "kinds": [kind],
        })
    };
    let web = entry("web", "web-service-exposed");
    let job = entry("job", "job-queue-entrypoint");
    for roots in [[&web, &job], [&job, &web]] {
        let config = serde_json::json!({"version": 1, "roots": roots});
        std::fs::write(ws.join("roots.config.json"), config.to_string()).unwrap();
        assert_eq!(findings(ws), want[..1], "{config}");
    }
}

/// A file that can't be used at all stops the check, as a broken policy file does. It used to count
/// as no file.
#[test]
fn a_roots_config_that_cannot_be_used_stops_policy_check() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    project(ws);
    let file = ws.join("roots.config.json");
    for (text, why) in [
        ("{ not json", "not valid JSON"),
        ("", "not valid JSON"),
        ("[]", "not a JSON object"),
        (r#"{"version": 2, "roots": []}"#, "\"version\" is not 1"),
        (r#"{"roots": []}"#, "\"version\" is not 1"),
        (r#"{"version": 1}"#, "no \"roots\" list"),
        (r#"{"version": 1, "roots": {}}"#, "no \"roots\" list"),
    ] {
        std::fs::write(&file, text).unwrap();
        stops(ws, why);
    }
    assert_eq!(
        check(ws, &["--no-policy"]).status.code(),
        Some(0),
        "no rule runs, so nothing reads the file"
    );
    // A folder of that name can't be read as a file.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    stops(ws, "can't be read");
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, r#"{"version": 1, "roots": []}"#).unwrap();
    assert_eq!(findings(ws), [], "an empty list is a valid file");
}

fn stops(ws: &std::path::Path, why: &str) {
    let out = check(ws, &[]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{why}: {err}");
    assert!(out.stdout.is_empty(), "{why}: no result to read as clean");
    let want = format!("roots.config.json load error: {why}");
    assert!(err.contains(&want), "want {want}: {err}");
}
