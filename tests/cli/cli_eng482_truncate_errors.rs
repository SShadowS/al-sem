//! ENG-482: BC refuses a `Truncate` with an error in two cases measured on BC
//! 28.4 (ENG-479 probe r1): the table has a loaded `OnBeforeDeleteEvent` /
//! `OnAfterDeleteEvent` subscriber, or the record is temporary. `prove …
//! throws-error` and explain's errors line now see both; a `var` parameter,
//! whose temporary state the caller decides, may raise the second. A physical
//! record of a table nobody subscribes the delete events of stays as before.

use std::path::Path;
use std::process::Command;

const SOURCE: &str = r#"
table 54820 "E482 Sub"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 54821 "E482 Plain"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54822 "E482 Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"E482 Sub", 'OnAfterDeleteEvent', '', false, false)]
    local procedure SubAfterDelete(var Rec: Record "E482 Sub"; RunTrigger: Boolean)
    begin
    end;
}
codeunit 54823 "E482 Ops"
{
    procedure SubscribedTruncate()
    var
        R: Record "E482 Sub";
    begin
        R.Truncate();
    end;

    procedure OtherTableTruncate()
    var
        R: Record "E482 Plain";
    begin
        R.Truncate();
    end;

    procedure TempTruncate()
    var
        T: Record "E482 Plain" temporary;
    begin
        T.Truncate();
    end;

    procedure ParamTruncate(var R: Record "E482 Plain")
    begin
        R.Truncate();
    end;
}
"#;

/// No delete-event subscriber anywhere.
const NO_SUBSCRIBER: &str = r#"
table 54825 "E482N Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 54826 "E482N Ops"
{
    procedure PlainTruncate()
    var
        R: Record "E482N Row";
    begin
        R.Truncate();
    end;
}
"#;

const DEP_GUID: &str = "e482e482-0000-4000-8000-0000000004d0";

const DEP_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Tables":[{"Id":70482,"Name":"E482D Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}],"Codeunits":[{"Id":70483,"Name":"E482D Subs","Methods":[]}],"AppId":"e482e482-0000-4000-8000-0000000004d0","Name":"E482Dep","Publisher":"probe","Version":"1.0.0.0"}"#;

/// The dependency subscribes its own table's delete event.
const DEP_SOURCE: &str = r#"table 70482 "E482D Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 70483 "E482D Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"E482D Row", 'OnAfterDeleteEvent', '', false, false)]
    local procedure RowAfterDelete(var Rec: Record "E482D Row"; RunTrigger: Boolean)
    begin
    end;
}
"#;

const DEP_WS: &str = r#"codeunit 54827 "E482 Dep Ops"
{
    procedure DepTableTruncate()
    var
        R: Record "E482D Row";
    begin
        R.Truncate();
    end;
}
"#;

fn workspace(source: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e482e482-0000-4000-8000-0000000004a9","name":"E482","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), source).unwrap();
    t
}

fn dependency_workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"e482e482-0000-4000-8000-0000000004aa","name":"E482Ws","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"E482Dep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), DEP_WS).unwrap();
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/probe_E482Dep_1.0.0.0.app"),
        DEP_GUID,
        "E482Dep",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/Dep.al", DEP_SOURCE)],
        "",
    );
    t
}

/// `prove <routine> throws-error`'s JSON result.
fn prove_json(ws: &Path, routine: &str) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(ws)
        .args([
            routine,
            "throws-error",
            "--format",
            "json",
            "--deterministic",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"].clone()
}

/// `prove <routine> throws-error`'s answer.
fn throws(ws: &Path, routine: &str) -> String {
    prove_json(ws, routine)["answer"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// `prove <routine> throws-error --detail`'s human answer (every row named).
fn prove_human(ws: &Path, routine: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("prove")
        .arg(ws)
        .args([routine, "throws-error", "--detail", "--format", "human"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "prove {routine}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Explain's errors line for `routine`, if any. Explain must succeed: a failed
/// explain prints no errors line either.
fn errors_line(ws: &Path, routine: &str) -> Option<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("explain")
        .arg(ws)
        .args(["--routine", routine, "--format", "human"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "explain {routine}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("errors at"))
        .map(str::to_string)
}

/// Rows: a subscribed table's `Truncate` and a temporary record's raise, a
/// `var` parameter's may; another table's delete subscriber changes nothing.
#[test]
fn truncate_raises_where_bc_refuses_it() {
    let t = workspace(SOURCE);
    let ws = t.path();
    for (routine, label) in [
        (
            "E482 Ops::SubscribedTruncate",
            "ERROR (Truncate on a table with an OnBeforeDelete/OnAfterDelete event subscriber",
        ),
        (
            "E482 Ops::TempTruncate",
            "ERROR (Truncate on a temporary record",
        ),
        (
            "E482 Ops::ParamTruncate",
            "ERROR (Truncate on a record that may be temporary",
        ),
    ] {
        assert_eq!(throws(ws, routine), "yes", "{routine}");
        let line = errors_line(ws, routine).unwrap_or_else(|| panic!("{routine}: no errors line"));
        assert!(line.contains(label), "{routine}: {line}");
        // prove names the error too (`what_of`).
        let human = prove_human(ws, routine);
        assert!(human.contains(label), "{routine}: {human}");
    }
    assert_eq!(throws(ws, "E482 Ops::OtherTableTruncate"), "no");
    assert_eq!(errors_line(ws, "E482 Ops::OtherTableTruncate"), None);
}

/// With no delete subscriber loaded, a physical record's `Truncate` raises
/// nothing, as before ENG-482.
#[test]
fn an_unsubscribed_physical_truncate_raises_nothing() {
    let t = workspace(NO_SUBSCRIBER);
    assert_eq!(throws(t.path(), "E482N Ops::PlainTruncate"), "no");
    assert_eq!(errors_line(t.path(), "E482N Ops::PlainTruncate"), None);
}

/// A dependency's subscriber to its own table's delete event (read from its
/// source) makes the workspace's `Truncate` of that table raise.
#[test]
fn a_dependency_subscriber_makes_truncate_raise() {
    let t = dependency_workspace();
    assert_eq!(throws(t.path(), "E482 Dep Ops::DepTableTruncate"), "yes");
}

const LIB_GUID: &str = "e482e482-0000-4000-8000-0000000004d1";

const LIB_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Tables":[{"Id":70484,"Name":"E482L Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}],"Codeunits":[{"Id":70485,"Name":"E482L Lib","Methods":[{"Name":"Wipe","Parameters":[]}]}],"AppId":"e482e482-0000-4000-8000-0000000004d1","Name":"E482Lib","Publisher":"probe","Version":"1.0.0.0"}"#;

/// The dependency subscribes its own table's delete event; its `Wipe` raises
/// an ordinary implicit error (`Get`) and the subscribed `Truncate`.
const LIB_SOURCE: &str = r#"table 70484 "E482L Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 70485 "E482L Lib"
{
    [EventSubscriber(ObjectType::Table, Database::"E482L Row", 'OnAfterDeleteEvent', '', false, false)]
    local procedure RowAfterDelete(var Rec: Record "E482L Row"; RunTrigger: Boolean)
    begin
    end;

    procedure Wipe()
    var
        R: Record "E482L Row";
    begin
        R.Get(1);
        R.Truncate();
    end;
}
"#;

/// Calls the dependency's `Wipe`.
const LIB_WS: &str = r#"codeunit 54828 "E482 Lib Caller"
{
    procedure CallWipe()
    var
        L: Codeunit "E482L Lib";
    begin
        L.Wipe();
    end;
}
"#;

/// P2-1 (Fable r1): a `Truncate` INSIDE a dependency routine reaches the root
/// as a group behind the crossing into `E482L Lib::Wipe`. Its error is a group
/// of its own: the marker stays in the group's detail (`resourceId`, so the
/// impact cone key is `ERROR_IMPLICIT|truncate-subscribed`) and is no resource
/// of it (no `resources`); the ordinary implicit error (`Get`) behind the same
/// crossing is another group with no marker and no resource (cone key
/// `ERROR_IMPLICIT|`, as before ENG-482). prove names the Truncate group's error.
/// Fable r2 P2-1: the Truncate group's witness ends at the Truncate (line 18
/// of Lib.al), not at the `Get` (line 17) the plain error group ends at.
#[test]
fn a_truncate_inside_a_dependency_is_a_group_of_its_own() {
    let t = lib_workspace(LIB_SOURCE);
    let ws = t.path();
    let r = prove_json(ws, "E482 Lib Caller::CallWipe");
    assert_eq!(r["answer"], "yes", "{r}");
    let groups = wipe_groups(&r);
    let (truncate, plain): (Vec<_>, Vec<_>) = groups
        .iter()
        .partition(|e| e["detail"]["resourceId"] == "truncate-subscribed");
    assert_eq!(truncate.len(), 1, "one Truncate group: {r}");
    assert_eq!(plain.len(), 1, "one plain error group: {r}");
    for g in truncate.iter().chain(&plain) {
        assert!(g.get("resources").is_none(), "no resource: {g}");
    }
    // Identity: the two groups share the crossing's terminal, yet keep ids of
    // their own (the occurrence key carries the marker).
    assert!(truncate[0]["factId"].is_string(), "{}", truncate[0]);
    assert_ne!(
        truncate[0]["factId"], plain[0]["factId"],
        "two groups, two ids: {r}"
    );
    assert!(
        plain[0]["detail"].get("resourceId").is_none(),
        "{}",
        plain[0]
    );
    assert_eq!(
        witness_line(truncate[0]),
        Some(18),
        "the Truncate: {}",
        truncate[0]
    );
    let human = prove_human(ws, "E482 Lib Caller::CallWipe");
    assert!(
        human.contains(
            "ERROR (Truncate on a table with an OnBeforeDelete/OnAfterDelete event subscriber"
        ),
        "{human}"
    );
}

/// Fable r2 P2-1, input B: `Wipe` holds only the subscribed `Truncate` (line
/// 17 once the `Get` is gone), so no plain implicit error is live behind the
/// crossing: the Truncate group still has a witness, ending at it.
#[test]
fn a_lone_truncate_inside_a_dependency_has_a_witness() {
    let get = "        R.Get(1);\n";
    assert_eq!(LIB_SOURCE.matches(get).count(), 1, "the Get line");
    let t = lib_workspace(&LIB_SOURCE.replace(get, ""));
    let r = prove_json(t.path(), "E482 Lib Caller::CallWipe");
    assert_eq!(r["answer"], "yes", "{r}");
    let groups = wipe_groups(&r);
    assert_eq!(groups.len(), 1, "the Truncate group only: {r}");
    let g = &groups[0];
    assert_eq!(g["detail"]["resourceId"], "truncate-subscribed", "{g}");
    assert!(g.get("groupPathUnavailable").is_none(), "{g}");
    assert!(g.get("pathUnavailable").is_none(), "{g}");
    assert_eq!(witness_line(g), Some(17), "the Truncate: {g}");
}

/// sol r1 P2 3+4: the dependency's routines hold a temporary local's
/// `Truncate` (`TempWipe`, `TempWipeIf`) or, its sibling as master models it,
/// an unguarded `Get` (`GetWipe`, `GetWipeIf`): same shape, other error.
const TRAP_LIB_SOURCE: &str = r#"table 70484 "E482L Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 70485 "E482L Lib"
{
    procedure TempWipe()
    var
        T: Record "E482L Row" temporary;
    begin
        T.Truncate();
    end;

    procedure GetWipe()
    var
        R: Record "E482L Row";
    begin
        R.Get(1);
    end;

    procedure TempWipeIf(DoIt: Boolean)
    var
        T: Record "E482L Row" temporary;
    begin
        if DoIt then
            T.Truncate();
    end;

    procedure GetWipeIf(DoIt: Boolean)
    var
        R: Record "E482L Row";
    begin
        if DoIt then
            R.Get(1);
    end;
}
"#;

const TRAP_LIB_SYMBOLS: &str = r#"{"RuntimeVersion":"13.0","Tables":[{"Id":70484,"Name":"E482L Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}],"Codeunits":[{"Id":70485,"Name":"E482L Lib","Methods":[{"Name":"TempWipe","Parameters":[]},{"Name":"GetWipe","Parameters":[]},{"Name":"TempWipeIf","Parameters":[{"Name":"DoIt","TypeDefinition":{"Name":"Boolean"}}]},{"Name":"GetWipeIf","Parameters":[{"Name":"DoIt","TypeDefinition":{"Name":"Boolean"}}]}]}],"AppId":"e482e482-0000-4000-8000-0000000004d1","Name":"E482Lib","Publisher":"probe","Version":"1.0.0.0"}"#;

/// The workspace: each crossing plain (the precondition), inside `asserterror`
/// (sol P2 3) and with a literal `false` (sol P2 4).
const TRAP_WS: &str = r#"codeunit 54829 "E482 Trap"
{
    Subtype = Test;

    procedure CallTemp()
    var
        L: Codeunit "E482L Lib";
    begin
        L.TempWipe();
    end;

    procedure CallGet()
    var
        L: Codeunit "E482L Lib";
    begin
        L.GetWipe();
    end;

    [Test]
    procedure TrapTemp()
    var
        L: Codeunit "E482L Lib";
    begin
        asserterror L.TempWipe();
    end;

    [Test]
    procedure TrapGet()
    var
        L: Codeunit "E482L Lib";
    begin
        asserterror L.GetWipe();
    end;

    procedure DeadTemp()
    var
        L: Codeunit "E482L Lib";
    begin
        L.TempWipeIf(false);
    end;

    procedure DeadGet()
    var
        L: Codeunit "E482L Lib";
    begin
        L.GetWipeIf(false);
    end;
}
"#;

/// sol r1 P2 3+4: a Truncate group behind a crossing is trapped and ruled as
/// master rules its sibling, an unguarded `Get`'s group, in the same shape: an
/// `asserterror` around the crossing, and a crossing whose literal argument
/// leaves the error dead inside the dependency. The sibling's answer is the
/// reference (printed; master's gap, if any, is carded on its own).
#[test]
fn a_truncate_group_is_ruled_as_its_sibling() {
    let t = lib_workspace_with(TRAP_LIB_SYMBOLS, TRAP_LIB_SOURCE, TRAP_WS);
    let ws = t.path();
    assert_eq!(throws(ws, "E482 Trap::CallTemp"), "yes", "precondition");
    assert_eq!(throws(ws, "E482 Trap::CallGet"), "yes", "precondition");
    for (temp, get) in [("TrapTemp", "TrapGet"), ("DeadTemp", "DeadGet")] {
        let (a, b) = (
            prove_json(ws, &format!("E482 Trap::{temp}")),
            prove_json(ws, &format!("E482 Trap::{get}")),
        );
        eprintln!("{temp}: {a}\n{get}: {b}");
        assert_eq!(a["answer"], b["answer"], "{temp} vs {get}");
    }
}

/// The ERROR_IMPLICIT groups behind the crossing into `E482L Lib::Wipe`.
fn wipe_groups(r: &serde_json::Value) -> Vec<serde_json::Value> {
    r["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| {
            e["type"] == "ERROR_IMPLICIT" && e["detail"]["boundary"] == "Codeunit E482L Lib::Wipe"
        })
        .cloned()
        .collect()
}

/// The line in the dependency's Lib.al a group's witness ends at.
fn witness_line(g: &serde_json::Value) -> Option<u64> {
    let t = &g["groupWitness"]["terminal"];
    assert!(
        t["file"]
            .as_str()
            .is_some_and(|f| f.ends_with("src/Lib.al")),
        "{g}"
    );
    t["line"].as_u64()
}

/// A workspace calling `E482L Lib::Wipe` of the source dependency `lib`.
fn lib_workspace(lib: &str) -> tempfile::TempDir {
    lib_workspace_with(LIB_SYMBOLS, lib, LIB_WS)
}

/// [`lib_workspace`] with the dependency's symbols and the workspace's source.
fn lib_workspace_with(symbols: &str, lib: &str, ws_source: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e482e482-0000-4000-8000-0000000004ab","name":"E482LWs","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{LIB_GUID}","name":"E482Lib","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), ws_source).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_E482Lib_1.0.0.0.app"),
        LIB_GUID,
        "E482Lib",
        "1.0.0.0",
        symbols,
        &[("src/Lib.al", lib)],
        "",
    );
    t
}
