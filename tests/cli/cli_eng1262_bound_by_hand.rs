//! ENG-1262: what a subscriber writes is no sure pending write while nothing shows that its codeunit
//! (`EventSubscriberInstance = Manual`) is bound: `callers-have-pending-writes` says `unknown`.

use crate::clean_env::command;

const TABLES: &str = r#"
table 50830 "Barn Sheaf" { fields { field(1; Line; Integer) { } } keys { key(PK; Line) { } } }
table 50831 "Barn Tally" { fields { field(1; Line; Integer) { } } keys { key(PK; Line) { } } }
page 50832 "Barn Door" { PageType = Card; }
"#;

const TABLE_EVENT: &str = r#"[EventSubscriber(ObjectType::Table, Database::"Barn Sheaf", 'OnAfterInsertEvent', '', false, false)]
    local procedure Heard(var Rec: Record "Barn Sheaf"; RunTrigger: Boolean)"#;
const LICENCE: &str = r#"[EventSubscriber(ObjectType::Table, Database::"Barn Sheaf", 'OnAfterInsertEvent', '', true, false)]
    local procedure Heard(var Rec: Record "Barn Sheaf"; RunTrigger: Boolean)"#;
const CODE_EVENT: &str = r#"[EventSubscriber(ObjectType::Codeunit, Codeunit::"Barn Work", 'Rung', '', false, false)]
    local procedure Heard()"#;
const PAGE_EVENT: &str = r#"[EventSubscriber(ObjectType::Page, Page::"Barn Door", 'OnOpenPageEvent', '', false, false)]
    local procedure Heard()"#;

/// The answer for `Target`, which only `Go` calls.
fn answer(by_hand: bool, by_build: bool, event: &str, heard: &str, go: &str) -> String {
    let manual = if by_hand {
        "EventSubscriberInstance = Manual;"
    } else {
        ""
    };
    let (open, close) = if by_build {
        ("#if OLD\n", "\n#endif")
    } else {
        ("", "")
    };
    ask(&format!(
        r#"{TABLES}
codeunit 50833 "Barn Ears"
{{
    {manual}
{open}
    {event}
    var
        Tally: Record "Barn Tally";
    begin
        {heard}
    end;
{close}
}}
codeunit 50834 "Barn Work"
{{
    Access = Internal;

    procedure Go()
    var
        Sheaf: Record "Barn Sheaf";
        TempSheaf: Record "Barn Sheaf" temporary;
        Ears: Codeunit "Barn Ears";
    begin
        {go}
        Target();
    end;

    local procedure Helper(var TempSheaf: Record "Barn Sheaf" temporary)
    begin
        TempSheaf.Insert(true);
    end;

    [InternalEvent(false)]
    local procedure Rung()
    begin
    end;

    local procedure Target()
    begin
    end;
}}
"#
    ))
}

fn ask(source: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"12621262-0000-4000-8000-000000000001","name":"Barn","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("Barn.al"), source).unwrap();
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", dir.path().to_str().unwrap()])
        .args([
            r#"Codeunit "Barn Work"::Target"#,
            "callers-have-pending-writes",
        ])
        .args(["--no-dependents", "--deterministic", "--format", "json"])
        .output()
        .unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    doc["payload"]["result"]["answer"]
        .as_str()
        .expect("an answer")
        .to_string()
}

#[test]
fn a_write_of_a_subscriber_bound_by_hand_is_not_sure() {
    const PUT: &str = "TempSheaf.Insert(true);";
    const HELP: &str = "Helper(TempSheaf);";
    const WRITE: &str = "Tally.Insert();";
    const OPEN: &str = r#"Page.RunModal(Page::"Barn Door");"#;
    let mut wrong = Vec::new();
    for (name, by_hand, by_build, event, heard, go, want) in [
        ("table", true, false, TABLE_EVENT, WRITE, PUT, "unknown"),
        (
            "table, always",
            false,
            false,
            TABLE_EVENT,
            WRITE,
            PUT,
            "yes",
        ),
        ("helper", true, false, TABLE_EVENT, WRITE, HELP, "unknown"),
        (
            "helper, always",
            false,
            false,
            TABLE_EVENT,
            WRITE,
            HELP,
            "yes",
        ),
        ("code", true, false, CODE_EVENT, WRITE, "Rung();", "unknown"),
        (
            "code, always",
            false,
            false,
            CODE_EVENT,
            WRITE,
            "Rung();",
            "yes",
        ),
        ("page", true, false, PAGE_EVENT, WRITE, OPEN, "unknown"),
        ("page, always", false, false, PAGE_EVENT, WRITE, OPEN, "yes"),
        // Some build has the subscriber, and there it always runs.
        ("some builds", false, true, TABLE_EVENT, WRITE, PUT, "yes"),
        ("licence", false, false, LICENCE, WRITE, PUT, "yes"),
        // Known limit: `yes` would be right here. The binding is not read.
        (
            "bound before",
            true,
            false,
            CODE_EVENT,
            WRITE,
            "BindSubscription(Ears); Rung();",
            "unknown",
        ),
        // The caller's own write is sure.
        (
            "own write",
            true,
            false,
            CODE_EVENT,
            WRITE,
            "Sheaf.Insert(); Rung();",
            "yes",
        ),
        // No subscriber's `Commit` ends a write, bound by hand or not.
        (
            "commit",
            true,
            false,
            CODE_EVENT,
            "Commit();",
            "Sheaf.Insert(); Rung();",
            "yes",
        ),
    ] {
        let got = answer(by_hand, by_build, event, heard, go);
        if got != want {
            wrong.push(format!("{name}: {got}, want {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Two subscribers of one event, or two ways to one of them.
#[test]
fn a_subscriber_bound_by_hand_beside_a_sure_one() {
    const MANUAL: &str = "EventSubscriberInstance = Manual;";
    const ON: &str = r#"[EventSubscriber(ObjectType::Codeunit, Codeunit::"Barn Work", 'Rung', '', false, false)]"#;
    const ASKS: &str = "Work.Target();";
    const WRITES: &str = "Tally.Insert();";
    let same = format!(
        "{ON}\n    local procedure Too()\n    var\n        Work: Codeunit \"Barn Work\";\n    begin\n        {ASKS}\n    end;"
    );
    let mut wrong = Vec::new();
    for (name, manual, also, eyes, go, want) in [
        ("sibling", MANUAL, "", ASKS, "Rung();", "unknown"),
        ("sibling, always", "", "", ASKS, "Rung();", "yes"),
        // Known limit: `yes` would be right. `Too` ran, but another codeunit might have unbound itself since.
        ("same codeunit", MANUAL, &same, "", "Rung();", "unknown"),
        ("same codeunit, always", "", &same, "", "Rung();", "yes"),
        ("both write", MANUAL, "", WRITES, "Rung(); Target();", "yes"),
        ("called too", MANUAL, "", "", "Relay(); Target();", "yes"),
    ] {
        let got = ask(&format!(
            r#"{TABLES}
codeunit 50833 "Barn Ears"
{{
    {manual}

    {ON}
    internal procedure Heard()
    var
        Tally: Record "Barn Tally";
    begin
        Tally.Insert();
    end;

    {also}
}}
codeunit 50835 "Barn Eyes"
{{
    {ON}
    local procedure Seen()
    var
        Tally: Record "Barn Tally";
        Work: Codeunit "Barn Work";
    begin
        {eyes}
    end;
}}
codeunit 50834 "Barn Work"
{{
    Access = Internal;

    procedure Go()
    begin
        {go}
    end;

    local procedure Relay()
    var
        Ears: Codeunit "Barn Ears";
    begin
        Rung();
        Ears.Heard();
    end;

    [InternalEvent(false)]
    local procedure Rung()
    begin
    end;

    internal procedure Target()
    begin
    end;
}}
"#
        ));
        if got != want {
            wrong.push(format!("{name}: {got}, want {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
