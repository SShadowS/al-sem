//! ENG-1091: a `local` event counts as raised only with temporary records when every raise passes one. A
//! raise in a dependency routine the workspace never reaches is not in the model, and it may pass a stored
//! record: the subscriber's write is then no temporary one.

use std::process::Command;

const GUID: &str = "10910000-0000-4000-8000-000000000001";

/// `Raiser.OnRow` is raised by `Temporary` and by `other`; its subscriber commits, writes the record it
/// got and raises `OnDone`, which the workspace's `Watch.Done` subscribes to.
pub(crate) fn lib(other: &str) -> String {
    format!(
        r#"table 70100 "Row"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}
codeunit 70101 "Raiser"
{{
    procedure Temporary()
    var
        TempRow: Record "Row" temporary;
    begin
        OnRow(TempRow, 1);
    end;

{other}

    [IntegrationEvent(false, false)]
    local procedure OnRow(var Row: Record "Row"; A: Integer)
    begin
    end;
}}
codeunit 70102 "Writer"
{{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Raiser", 'OnRow', '', false, false)]
    local procedure WriteRow(var Row: Record "Row")
    begin
        Commit();
        Row.Modify();
        OnDone();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnDone()
    begin
    end;
}}
"#
    )
}

/// `prove Watch::Done callers-have-pending-writes`, where the workspace runs `calls`.
pub(crate) fn answer(lib: &str, calls: &str) -> String {
    let t = tempfile::tempdir().unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70100,"Name":"Row","Fields":[{{"Id":1,"Name":"No.","TypeDefinition":{{"Name":"Code"}}}}]}}],"Codeunits":[{{"Id":70101,"Name":"Raiser","Methods":[{{"Name":"Temporary","Parameters":[]}},{{"Name":"Other","Parameters":[]}}]}},{{"Id":70102,"Name":"Writer","Methods":[]}}],"AppId":"{GUID}","Name":"Lib","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/probe_Lib_1.0.0.0.app"),
        GUID,
        "Lib",
        "1.0.0.0",
        &symbols,
        &[("src/Lib.al", lib)],
        "",
    );
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"10910000-0000-4000-8000-0000000000aa","name":"Ws","publisher":"probe","version":"1.0.0.0","runtime":"13.0","dependencies":[{{"id":"{GUID}","name":"Lib","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let ws = format!(
        r#"codeunit 50100 "Watch"
{{
    procedure Go()
    var
        R: Codeunit "Raiser";
    begin
        {calls}
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Writer", 'OnDone', '', false, false)]
    local procedure Done()
    begin
    end;
}}
"#
    );
    std::fs::write(t.path().join("Ws.al"), ws).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(t.path())
        .args(["Watch::Done", "callers-have-pending-writes"])
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    let r = &v["payload"]["result"];
    r["answer"].as_str().unwrap_or_else(|| panic!("{v}")).into()
}

/// `Raiser.Other`, with this body.
fn other(body: &str) -> String {
    format!(
        "    procedure Other()\n    var\n        Row: Record \"Row\";\n        TempRow: Record \"Row\" temporary;\n    begin\n{body}\n    end;\n\n    local procedure Quiet(var Row: Record \"Row\"; A: Integer)\n    begin\n    end;"
    )
}

/// Breaks (each fails the named rows, the others pass): `callers_left_out` always empty fails every
/// "nobody calls it" row but the two that say `no`; without the callers an edge shows, "stored" fails;
/// without the calls that do not resolve in `may_call`, "a call to the event that does not resolve"; without
/// the calls that hold an `#if`, all three `#if` rows but those the call read names itself; without the name
/// asked for, "a call to something else that does not resolve".
#[test]
fn a_raise_the_model_leaves_out_may_pass_a_stored_record() {
    let both = "R.Temporary(); R.Other();";
    let one = "R.Temporary();";
    let picks = |first: &str, second: &str| {
        other(&format!(
            "#if CLEAN\n{first}(Row,\n#else\n{second}(Row,\n#endif\n1);"
        ))
    };
    let rows = [
        ("no other raise", String::new(), one, "no"),
        ("temporary, called", other("OnRow(TempRow, 1);"), both, "no"),
        ("stored, called", other("OnRow(Row, 1);"), both, "unknown"),
        (
            "nobody calls it: no raise",
            other("Quiet(Row, 1);"),
            one,
            "no",
        ),
        (
            "nobody calls it: stored",
            other("OnRow(Row, 1);"),
            one,
            "unknown",
        ),
        (
            "nobody calls it: a call to the event that does not resolve",
            other("OnRow(Row);"),
            one,
            "unknown",
        ),
        (
            "nobody calls it: the same, its name in quotes and other case",
            other("\"ONROW\"(Row);"),
            one,
            "unknown",
        ),
        (
            "nobody calls it: a call to something else that does not resolve",
            other("Nowhere(Row);"),
            one,
            "no",
        ),
        (
            "nobody calls it: an `#if` picks the callee, the raise first",
            picks("OnRow", "Quiet"),
            one,
            "unknown",
        ),
        (
            "nobody calls it: an `#if` picks the callee, the raise last",
            picks("Quiet", "OnRow"),
            one,
            "unknown",
        ),
        (
            "nobody calls it: an `#if` picks the callee, and the one read resolves",
            other("#if CLEAN\nQuiet\n#else\nOnRow\n#endif\n(Row, 1);"),
            one,
            "unknown",
        ),
    ];
    let wrong: Vec<_> = rows
        .iter()
        .map(|(name, other, calls, want)| (name, answer(&lib(other), calls), *want))
        .filter(|(_, got, want)| got != want)
        .collect();
    assert!(wrong.is_empty(), "(row, got, want): {wrong:#?}");
}
