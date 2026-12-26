//! ENG-1113: a runtime package (symbols and transpiled C#, no AL) keeps the attributes of a routine its
//! symbols list: a public `[EventSubscriber]` is linked to its event, and `[CommitBehavior]` and
//! `[ErrorBehavior]` count. Every question is asked of the same dependency shipped with AL source too.

use std::process::Command;

const GUID: &str = "11130000-0000-4000-8000-000000000051";

const CORE_AL: &str = r#"table 50491 "Core Row"
{
    fields
    {
        field(1; "Cust's No."; Integer) { }
        field(2; Other; Integer) { }
    }
}
codeunit 50490 Core
{
    [IntegrationEvent(false, false)]
    procedure OnRaised() begin end;
    [IntegrationEvent(false, false)]
    procedure OnInside() begin end;
    [IntegrationEvent(false, false)]
    procedure OnListed() begin end;
    [IntegrationEvent(false, false)]
    procedure OnOdd() begin end;
    [IntegrationEvent(false, false)]
    procedure OnQuiet() begin end;
    [IntegrationEvent(false, false)]
    procedure OnCollected() begin end;

    [CommitBehavior(CommitBehavior::Ignore)]
    procedure Quiet() begin Commit(); end;
    procedure Loud() begin Commit(); end;
    [CommitBehavior(CommitBehavior::Ignore)]
    procedure QuietRaise() begin OnQuiet(); end;
    [ErrorBehavior(ErrorBehavior::Collect)]
    procedure Collects() begin OnCollected(); end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Core, 'OnRaised', '', false, false)]
    procedure Handle() begin Commit(); end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Core, 'OnInside', '', false, false)]
    local procedure HandleInside() begin Commit(); end;
    [EventSubscriber(ObjectType::Codeunit, Codeunit::Core, 'OnListed', '', false, false)]
    procedure HandleListed() begin Commit(); end;
    [EventSubscriber(ObjectType::Strange, 50490, 'OnOdd', '', false, false)]
    procedure HandleOdd() begin Commit(); end;
    [EventSubscriber(ObjectType::Table, Database::"Core Row", 'OnAfterValidateEvent', 'Cust''s No.', false, false)]
    procedure HandleField() begin Commit(); end;
}
"#;

/// The symbols of `CORE_AL` as alc 18.0.41 writes them: an argument is a bare text, and a `local`
/// routine (`HandleInside`) is missing.
const SYMBOLS: &str = r#"{"RuntimeVersion":"13.0",
"Tables":[{"Id":50491,"Name":"Core Row","Fields":[
{"Id":1,"Name":"Cust's No.","TypeDefinition":{"Name":"Integer"}},{"Id":2,"Name":"Other","TypeDefinition":{"Name":"Integer"}}]}],
"Codeunits":[{"Id":50490,"Name":"Core","Methods":[
{"Id":1,"Name":"OnRaised","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]},
{"Id":2,"Name":"OnInside","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]},
{"Id":3,"Name":"OnListed","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]},
{"Id":4,"Name":"OnOdd","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]},
{"Id":5,"Name":"OnQuiet","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]},
{"Id":6,"Name":"OnCollected","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}]},
{"Id":11,"Name":"Quiet","Attributes":[{"Name":"CommitBehavior","Arguments":[{"Value":"Ignore"}]}]},
{"Id":12,"Name":"Loud"},
{"Id":13,"Name":"QuietRaise","Attributes":[{"Name":"CommitBehavior","Arguments":[{"Value":"Ignore"}]}]},
{"Id":14,"Name":"Collects","Attributes":[{"Name":"ErrorBehavior","Arguments":[{"Value":"Collect"}]}]},
{"Id":21,"Name":"Handle","Attributes":[{"Name":"EventSubscriber","Arguments":[{"Value":"Codeunit"},{"Value":"50490"},{"Value":"OnRaised"},{"Value":""},{"Value":"False"},{"Value":"False"}]}]},
{"Id":23,"Name":"HandleListed","Attributes":[{"Name":"EventSubscriber","Arguments":[{"Value":"Codeunit"},{"Value":"50490"},{"Value":"OnListed"},{"Value":""},{"Value":"False"},{"Value":"False"}]}]},
{"Id":24,"Name":"HandleOdd","Attributes":[{"Name":"EventSubscriber","Arguments":[{"Value":"Strange"},{"Value":"50490"},{"Value":"OnOdd"},{"Value":""},{"Value":"False"},{"Value":"False"}]}]},
{"Id":25,"Name":"HandleField","Attributes":[{"Name":"EventSubscriber","Arguments":[{"Value":"Table"},{"Value":"50491"},{"Value":"OnAfterValidateEvent"},{"Value":"Cust's No."},{"Value":"False"},{"Value":"False"}]}]}
]}],"AppId":"11130000-0000-4000-8000-000000000051","Name":"Core","Publisher":"probe","Version":"1.0.0.0"}"#;

/// The transpiled C# of `Core`: `(id, name, attribute, statement)` per routine.
fn core_cs() -> String {
    let commit = "ALDatabase.ALCommit();";
    let event = "[NavEvent(EventType.Integration, false)]";
    let routines = [
        (1, "OnRaised", event, ""),
        (2, "OnInside", event, ""),
        (3, "OnListed", event, ""),
        (4, "OnOdd", event, ""),
        (5, "OnQuiet", event, ""),
        (6, "OnCollected", event, ""),
        (11, "Quiet", "", commit),
        (12, "Loud", "", commit),
        (13, "QuietRaise", "", "await this.OnQuiet();"),
        (14, "Collects", "", "await this.OnCollected();"),
        (
            21,
            "Handle",
            r#"[NavEventSubscriber(ObjectType.CodeUnit, 50490, "OnRaised", 1, "", EventSubscriberCallOptions.Default)]"#,
            commit,
        ),
        (
            22,
            "HandleInside",
            r#"[NavEventSubscriber(ObjectType.CodeUnit, 50490, "OnInside", 2, "", EventSubscriberCallOptions.Default)]"#,
            commit,
        ),
        // Only the symbols name this one's event.
        (23, "HandleListed", "", commit),
        (
            24,
            "HandleOdd",
            r#"[NavEventSubscriber(ObjectType.Strange, 50490, "OnOdd", 4, "", EventSubscriberCallOptions.Default)]"#,
            commit,
        ),
        (
            25,
            "HandleField",
            r#"[NavEventSubscriber(ObjectType.Table, 50491, "OnAfterValidateEvent", 1, "Cust's No.", EventSubscriberCallOptions.Default)]"#,
            commit,
        ),
    ];
    let body: String = routines
        .iter()
        .map(|(id, name, attribute, statement)| {
            format!(
                r#"
    [NavName("{name}")]
    [MethodId({id})]
    {attribute}
    public async ValueTask {name}()
    {{
        ALMethodScope<(bool a, bool γfiller)> γscope = default;
        try
        {{
            γscope = new ALMethodScope<(bool a, bool γfiller)>(this, "{name}", MethodScopeFlags.None, {id});
            γscope.ALStart();
            {{
                γscope.StmtHit(0);
                {statement}
            }}
        }}
        finally
        {{
            ALMethodScope.ALFinally(γscope);
        }}
    }}
"#
            )
        })
        .collect();
    format!("public sealed class Codeunit50490 : NavCodeunit\n{{{body}}}\n")
}

const WS_AL: &str = r#"codeunit 50101 Caller
{
    var
        C: Codeunit Core;
        R: Record "Core Row";

    procedure Raise() begin C.OnRaised(); end;
    procedure RaiseInside() begin C.OnInside(); end;
    procedure RaiseListed() begin C.OnListed(); end;
    procedure RaiseOdd() begin C.OnOdd(); end;
    procedure CallQuiet() begin C.Quiet(); end;
    procedure CallLoud() begin C.Loud(); end;
    procedure ValidateCust() begin R.Validate("Cust's No.", 1); end;
    procedure ValidateOther() begin R.Validate(Other, 1); end;
}
codeunit 50102 Sub
{
    var
        R: Record "Core Row";

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Core, 'OnQuiet', '', false, false)]
    local procedure Hears() begin R.Insert(); Middle(); end;
    local procedure Middle() begin Commit(); Asked(); end;
    local procedure Asked() begin end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::Core, 'OnCollected', '', false, false)]
    local procedure Fails() begin Error('x'); end;
}
"#;

/// The questions, and the right answer to each.
const ROWS: &[(&str, &str, &str)] = &[
    ("Caller.Raise", "may-commit", "yes"),
    ("Caller.RaiseInside", "may-commit", "yes"),
    ("Caller.RaiseListed", "may-commit", "yes"),
    // The subscriber's object type can't be read: it may be for this event.
    ("Caller.RaiseOdd", "may-commit", "unknown"),
    ("Caller.CallQuiet", "may-commit", "no"),
    ("Caller.CallLoud", "may-commit", "yes"),
    ("Caller.ValidateCust", "may-commit", "yes"),
    ("Caller.ValidateOther", "may-commit", "no"),
    // `QuietRaise` switches off the Commit between the write and `Asked`.
    ("Sub.Asked", "callers-have-pending-writes", "unknown"),
    ("Sub.Fails", "callers-intercept-errors", "yes"),
];

/// The answers to [`ROWS`] where `Core` ships as `entry` holding `text`.
fn answers(entry: &str, text: &str) -> Vec<(&'static str, &'static str, String)> {
    let t = tempfile::tempdir().unwrap();
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/probe_Core_1.0.0.0.app"),
        GUID,
        "Core",
        "1.0.0.0",
        SYMBOLS,
        &[(entry, text)],
        "",
    );
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"11130000-0000-4000-8000-0000000000aa","name":"Ws","publisher":"probe","version":"1.0.0.0","runtime":"13.0","dependencies":[{{"id":"{GUID}","name":"Core","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("Ws.al"), WS_AL).unwrap();
    ROWS.iter()
        .map(|&(routine, question, _)| {
            let mut args = vec!["prove", ".", routine, question, "--format", "json"];
            if question.starts_with("callers-") {
                args.push("--no-dependents");
            }
            let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
                .args(&args)
                .current_dir(t.path())
                .env("RUST_LOG", "off")
                .output()
                .unwrap();
            let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
                panic!("{args:?}: {e}: {}", String::from_utf8_lossy(&out.stderr))
            });
            let answer = doc["payload"]["result"]["answer"].as_str();
            (routine, question, answer.unwrap_or("none").to_string())
        })
        .collect()
}

/// Red on 2026-12-26 before the fix, and again with it taken out: the six rows `Raise`, `RaiseListed`,
/// `RaiseOdd`, `ValidateCust`, `Asked` and `Fails` said `no`, `CallQuiet` said `yes`.
#[test]
fn a_runtime_package_answers_as_its_source_does() {
    let right: Vec<_> = ROWS
        .iter()
        .map(|&(routine, question, answer)| (routine, question, answer.to_string()))
        .collect();
    assert_eq!(answers("src/Core.al", CORE_AL), right, "with AL source");
    assert_eq!(
        answers("bin/COD50490.cs", &core_cs()),
        right,
        "as a runtime package"
    );
}
