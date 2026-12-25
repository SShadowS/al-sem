//! ENG-871: a run says, in every output format, how many writes default d10 left to its opt-in ids, so
//! that its output never looks complete when it is not. The count follows `--scope`.

use std::process::Command;

const ONE: &str = "d10-self-modifying-loop: 1 write to the row a loop stands on not reported";
const TWO: &str = "d10-self-modifying-loop: 2 writes to the row a loop stands on not reported";
const ANY: &str = "a loop stands on not reported";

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
table 70012 "E871 Dep Buffer"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }

    trigger OnInsert()
    var
        D: Record "E871 Dep Row";
    begin
        D.Insert();
    end;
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

    procedure FillTemporary()
    var
        T: Record "E871 Dep Row" temporary;
    begin
        T.Insert();
    end;
}
"#;

const DEP_SYMBOLS: &str = r#"{"AppId":"e8040871-0000-4000-8000-0000000000bb","Name":"E871 Dep","Publisher":"t","Version":"1.0.0.0",
"Tables":[{"Id":70010,"Name":"E871 Dep Row","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code[20]"}},{"Id":2,"Name":"Note","TypeDefinition":{"Name":"Text[50]"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]},{"Id":70012,"Name":"E871 Dep Buffer","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code[20]"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]}],
"Codeunits":[{"Id":70011,"Name":"E871 Dep Loops","Methods":[{"Id":1,"Name":"WalkDep","Parameters":[{"Name":"D","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Id":70010,"Name":"E871 Dep Row"}}}]},{"Id":2,"Name":"FillTemporary","Parameters":[]}]}]}"#;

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

    procedure LoopFill()
    var
        L: Codeunit "E871 Dep Loops";
        i: Integer;
    begin
        for i := 1 to 10 do
            L.FillTemporary();
    end;

    procedure LoopBuffer()
    var
        T: Record "E871 Dep Buffer" temporary;
        i: Integer;
    begin
        for i := 1 to 10 do
            T.Insert(true);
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
        .args(["analyze", "--detector", detectors, "--fail-on", "medium"])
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
    &["--format", "html"],
    &["--format", "pr-summary"],
];

#[test]
fn every_format_says_once_what_was_left_out() {
    let ws = workspace(true);
    for args in FORMATS {
        let out = analyze(&ws, D10, args);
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
    assert!(
        pr.contains("No findings to report from the detectors that ran."),
        "{pr}"
    );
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

/// ENG-754: d1 counts where the loop is, as `--scope` keeps its findings: a workspace loop over a
/// dependency's temporary record is the workspace's.
#[test]
fn d1_counts_a_dependencys_temporary_record_where_the_loop_is() {
    let ws = workspace(false);
    let out = analyze(
        &ws,
        "d1-db-op-in-loop",
        &["--format", "terminal", "--scope", "primary"],
    );
    let line = "d1-db-op-in-loop: 1 operation on temporary records in loops is not reported";
    assert!(out.contains(line), "{out}");
}

/// ENG-754: `LoopBuffer`'s insert runs a dependency's trigger, which writes a physical table. It keeps
/// its finding, also where the model does not hold that trigger (`--single-app`).
#[test]
fn d1_keeps_a_temporary_operation_whose_trigger_is_a_dependencys() {
    let ws = workspace(false);
    for mode in [&[][..], &["--single-app"][..]] {
        let args = [&["--format", "json", "--scope", "primary"], mode].concat();
        let json: serde_json::Value =
            serde_json::from_str(&analyze(&ws, "d1-db-op-in-loop", &args)).unwrap();
        let findings = json["payload"]["findings"].as_array().unwrap();
        let info: Vec<&str> = findings
            .iter()
            .filter(|f| f["severity"] == "info")
            .map(|f| f["rootCause"].as_str().unwrap())
            .collect();
        assert_eq!(info.len(), 1, "{mode:?} {findings:#?}");
        assert!(info[0].contains("LoopBuffer"), "{mode:?} {info:?}");
    }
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

/// ENG-754: the callers of a dependency's `var ... temporary` parameter count wherever they are: in the
/// workspace, or in the dependency itself.
#[test]
fn d1_keeps_a_dependencys_temporary_parameter_that_gets_a_physical_record() {
    let dep = r#"table 70020 "E754 Row"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}
codeunit 70021 "E754 Dep"
{
    procedure Fill(var TempR: Record "E754 Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            TempR.Insert();
    end;

    procedure FillPhysical()
    var
        R: Record "E754 Row";
    begin
        Fill(R);
    end;

    procedure Put(var TempR: Record "E754 Row" temporary; A: Integer)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            TempR.Insert();
    end;

    procedure Put(var TempR: Record "E754 Row" temporary; A: Text)
    begin
    end;

    procedure PutUnresolved()
    var
        R: Record "E754 Row";
    begin
        Put(R, NotDeclared);
    end;

    procedure Raise()
    var
        TempR: Record "E754 Row" temporary;
    begin
        OnRaise(TempR);
    end;

    procedure RaisePhysical()
    begin
        RaiseWith();
    end;

    local procedure RaiseWith()
    var
        R: Record "E754 Row";
    begin
        OnRaise(R);
    end;

    [IntegrationEvent(false, false)]
    procedure OnRaise(var TempR: Record "E754 Row" temporary)
    begin
    end;
}
"#;
    let symbols = r#"{"AppId":"e8040754-0000-4000-8000-0000000000bb","Name":"E754 Dep","Publisher":"t","Version":"1.0.0.0",
"Tables":[{"Id":70020,"Name":"E754 Row","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code[20]"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]}],
"Codeunits":[{"Id":70021,"Name":"E754 Dep","Methods":[{"Id":1,"Name":"Fill","Parameters":[{"Name":"TempR","IsVar":true,"TypeDefinition":{"Name":"Record","Temporary":true,"Subtype":{"Id":70020,"Name":"E754 Row"}}}]},{"Id":2,"Name":"FillPhysical","Parameters":[]},
{"Id":3,"Name":"Put","Parameters":[{"Name":"TempR","IsVar":true,"TypeDefinition":{"Name":"Record","Temporary":true,"Subtype":{"Id":70020,"Name":"E754 Row"}}},{"Name":"A","TypeDefinition":{"Name":"Integer"}}]},
{"Id":4,"Name":"Put","Parameters":[{"Name":"TempR","IsVar":true,"TypeDefinition":{"Name":"Record","Temporary":true,"Subtype":{"Id":70020,"Name":"E754 Row"}}},{"Name":"A","TypeDefinition":{"Name":"Text"}}]},
{"Id":5,"Name":"PutUnresolved","Parameters":[]},{"Id":6,"Name":"Raise","Parameters":[]},{"Id":7,"Name":"RaisePhysical","Parameters":[]},
{"Id":8,"Name":"OnRaise","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}],"Parameters":[{"Name":"TempR","IsVar":true,"TypeDefinition":{"Name":"Record","Temporary":true,"Subtype":{"Id":70020,"Name":"E754 Row"}}}]}]}]}"#;
    let handler = r#"
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E754 Dep", 'OnRaise', '', false, false)]
    local procedure Handle(var TempR: Record "E754 Row" temporary)
    var
        i: Integer;
    begin
        for i := 1 to 10 do
            TempR.Insert();
    end;
"#;
    let kept = |calls: &str| {
        let handler = if calls.contains("Raise") { handler } else { "" };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"e8040754-0000-4000-8000-0000000000aa","name":"E754","publisher":"t","version":"1.0.0.0",
                "dependencies":[{"id":"e8040754-0000-4000-8000-0000000000bb","name":"E754 Dep","publisher":"t","version":"1.0.0.0"}]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("E754.al"),
            format!(
                "codeunit 50754 \"E754 Start\"\n{{\n    procedure Start()\n    var\n        D: Codeunit \"E754 Dep\";\n        R: Record \"E754 Row\";\n        TempR: Record \"E754 Row\" temporary;\n    begin\n        {calls}\n    end;\n{handler}}}\n"
            ),
        )
        .unwrap();
        crate::symbol_app::write_source_app(
            &dir.path().join(".alpackages/t_E754 Dep_1.0.0.0.app"),
            "e8040754-0000-4000-8000-0000000000bb",
            "E754 Dep",
            "1.0.0.0",
            symbols,
            &[("src/Dep.al", dep)],
            "",
        );
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["analyze", "--detector", "d1-db-op-in-loop"])
            .args(["--format", "json", "--scope", "all"])
            .arg(dir.path())
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let findings = json["payload"]["findings"].as_array().unwrap();
        let severity = |f: &serde_json::Value| {
            let severity = f["severity"].as_str().unwrap().to_string();
            let text = f["rootCause"].as_str().unwrap();
            let doubts = text.contains("may come from a caller that passes a physical one");
            assert_eq!(doubts, severity == "info", "{text}");
            severity
        };
        findings.iter().map(severity).collect::<Vec<_>>()
    };
    let none: [&str; 0] = [];
    assert_eq!(kept("D.Fill(TempR);"), none, "a temporary record");
    // ENG-1026: known to be physical, so as loud as without the keyword.
    assert_eq!(kept("D.Fill(R);"), ["medium"], "from the workspace");
    assert_eq!(
        kept("D.Fill(TempR); D.FillPhysical();"),
        ["medium"],
        "the dependency passes a physical one"
    );
    assert_eq!(kept("D.Put(TempR, 1);"), none, "a temporary record");
    assert_eq!(
        kept("D.Put(TempR, 1); D.PutUnresolved();"),
        ["info"],
        "a dependency's call that does not resolve"
    );
    // The client can run `RaisePhysical`, which the workspace never calls.
    assert_eq!(
        kept("D.Raise();"),
        ["info"],
        "an event the dependency raises"
    );
}
