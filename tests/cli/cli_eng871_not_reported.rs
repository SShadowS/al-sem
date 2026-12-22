//! ENG-871: a run says, in every output format, how many writes default d10 left to its opt-in ids, so
//! that its output never looks complete when it is not. The count follows `--scope`.

use std::process::Command;

const ONE: &str = "d10-self-modifying-loop: 1 write to a loop's own record not reported";
const TWO: &str = "d10-self-modifying-loop: 2 writes to a loop's own record not reported";
const ANY: &str = "own record not reported";

const DEP: &str = r#"table 70010 "E871 Dep Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Note; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
codeunit 70011 "E871 Dep Loops"
{
    procedure WalkDep(var D: Record "E871 Dep Row")
    begin
        if D.FindSet() then
            repeat
                D.Note := 'x';
                D.Modify();
            until D.Next() = 0;
    end;
}
"#;

const DEP_SYMBOLS: &str = r#"{"AppId":"e8040871-0000-4000-8000-0000000000bb","Name":"E871 Dep","Publisher":"t","Version":"1.0.0.0",
"Tables":[{"Id":70010,"Name":"E871 Dep Row","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code[20]"}},{"Id":2,"Name":"Note","TypeDefinition":{"Name":"Text[50]"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]}],
"Codeunits":[{"Id":70011,"Name":"E871 Dep Loops","Methods":[{"Id":1,"Name":"WalkDep","Parameters":[{"Name":"D","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Id":70010,"Name":"E871 Dep Row"}}}]}]}]}"#;

/// A workspace whose one loop walks a key only the caller knows (`own`), and which calls a dependency
/// procedure with such a loop.
fn workspace(own: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e8040871-0000-4000-8000-0000000000aa","name":"E871","publisher":"t","version":"1.0.0.0",
            "dependencies":[{"id":"e8040871-0000-4000-8000-0000000000bb","name":"E871 Dep","publisher":"t","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    let modify = if own { "R.Modify();" } else { "" };
    let source = format!(
        r#"table 50870 "E871 Row"
{{
    fields
    {{
        field(1; "No."; Code[20]) {{ }}
        field(2; Note; Text[50]) {{ }}
    }}
    keys
    {{
        key(PK; "No.") {{ Clustered = true; }}
    }}
}}
codeunit 50871 "E871 Loops"
{{
    procedure Walk(var R: Record "E871 Row")
    begin
        if R.FindSet() then
            repeat
                R.Note := 'x';
                {modify}
            until R.Next() = 0;
    end;

    procedure CallDep(var D: Record "E871 Dep Row")
    var
        L: Codeunit "E871 Dep Loops";
    begin
        L.WalkDep(D);
    end;
}}
"#
    );
    std::fs::write(dir.path().join("E871.al"), source).unwrap();
    crate::symbol_app::write_source_app(
        &dir.path().join(".alpackages/t_E871 Dep_1.0.0.0.app"),
        "e8040871-0000-4000-8000-0000000000bb",
        "E871 Dep",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/Dep.al", DEP)],
        "",
    );
    dir
}

/// Stdout of a clean `alsem analyze`: no finding, so exit 0 also with `--fail-on`.
fn analyze(ws: &tempfile::TempDir, detectors: &str, extra: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "--detector", detectors, "--fail-on", "high"])
        .args(extra)
        .arg(ws.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{extra:?} {err}");
    assert!(!err.contains(ANY), "{extra:?} {err}");
    String::from_utf8(out.stdout).unwrap()
}

const D10: &str = "d10-self-modifying-loop";

const FORMATS: &[&[&str]] = &[
    &["--format", "json"],
    &["--format", "terminal"],
    &["--format", "terminal", "--group-by", "detector"],
    &["--format", "sarif"],
    // The page writes the apostrophe as an entity.
    &["--format", "html"],
    &["--format", "pr-summary"],
];

#[test]
fn every_format_says_once_what_was_left_out() {
    let ws = workspace(true);
    for args in FORMATS {
        let html = args[1] == "html";
        let out = analyze(&ws, D10, args);
        let out = if html { out.replace("&#39;", "'") } else { out };
        assert_eq!(out.matches(ONE).count(), 1, "{args:?}\n{out}");
    }
}

#[test]
fn the_formats_carry_it_as_a_note_beside_an_empty_result() {
    let ws = workspace(true);
    let sarif: serde_json::Value =
        serde_json::from_str(&analyze(&ws, D10, &["--format", "sarif"])).unwrap();
    let run = &sarif["runs"][0];
    assert_eq!(run["results"], serde_json::json!([]));
    let call = &run["invocations"][0];
    assert_eq!(call["executionSuccessful"], true);
    let note = &call["toolExecutionNotifications"][0];
    assert_eq!(note["level"], "note");
    assert!(note["message"]["text"].as_str().unwrap().starts_with(ONE));

    let json: serde_json::Value =
        serde_json::from_str(&analyze(&ws, D10, &["--format", "json"])).unwrap();
    assert_eq!(json["payload"]["findings"], serde_json::json!([]));
    let terminal = analyze(&ws, D10, &["--format", "terminal"]);
    assert!(terminal.contains("No findings."), "{terminal}");
    let pr = analyze(&ws, D10, &["--format", "pr-summary"]);
    assert!(pr.contains("No transaction-integrity findings"), "{pr}");
}

#[test]
fn the_count_follows_the_scope() {
    let ws = workspace(true);
    for (scope, line) in [("primary", ONE), ("all", TWO)] {
        let out = analyze(&ws, D10, &["--format", "terminal", "--scope", scope]);
        assert!(out.contains(line), "{scope}\n{out}");
    }
    // Only the dependency's loop is left out: nothing to say about the workspace.
    let ws = workspace(false);
    let out = analyze(&ws, D10, &["--format", "terminal", "--scope", "primary"]);
    assert!(!out.contains(ANY), "{out}");
    let out = analyze(&ws, D10, &["--format", "terminal", "--scope", "all"]);
    assert!(out.contains(ONE), "{out}");
}

#[test]
fn what_an_opt_in_detector_reports_is_not_left_out() {
    let ws = workspace(true);
    for args in FORMATS {
        // A severity nothing has: the findings are there, only `--fail-on` must not see them.
        let both = format!("{D10},d10-key-unknown");
        let out = analyze(
            &ws,
            &both,
            &[*args, &["--min-severity", "critical"][..]].concat(),
        );
        assert!(!out.contains(ANY), "{args:?}\n{out}");
    }
}

#[test]
fn a_run_that_left_nothing_out_says_nothing() {
    let ws = workspace(false);
    for args in FORMATS {
        let out = analyze(&ws, D10, args);
        assert!(!out.contains(ANY), "{args:?}\n{out}");
        assert!(!out.contains("invocations"), "{args:?}\n{out}");
    }
}
