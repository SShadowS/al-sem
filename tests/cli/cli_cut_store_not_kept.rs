//! ENG-835: in a cross-app model the call store keeps only the workspace callers' calls. A
//! dependency routine's calls are NOT KEPT, and every reader must take that as unknown, never as
//! "calls nothing". Driven through the shipped binary at `--scope all`, on a two-app workspace whose
//! dependency is source (a source folder named in `al-sem.dependencies.json`). Expectations are
//! hand-stated from the fixture text.

use std::path::Path;
use std::process::Command;

const WS_GUID: &str = "aaaa835c-0000-0000-0000-00000000000a";
const DEP_GUID: &str = "bbbb835c-0000-0000-0000-00000000000b";

/// The dependency: a table with an `OnModify` trigger, a field whose `OnValidate` writes the
/// record, and a table procedure; a codeunit whose routines write the table.
const DEP_TABLE: &str = r#"table 50000 "Q Dep Entry"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Amount; Decimal) { }
        field(3; Code2; Code[20])
        {
            trigger OnValidate()
            begin
                Rec.Modify();
            end;
        }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }

    trigger OnModify()
    begin
        Amount := 0;
    end;

    procedure Touch()
    begin
        Amount := 5;
    end;
}
"#;

const DEP_HELPER: &str = r#"codeunit 50001 "Q Dep Helper"
{
    procedure DepSave(var R: Record "Q Dep Entry")
    begin
        R.Touch();
        R.Modify();
    end;

    procedure WriteIt()
    var
        E: Record "Q Dep Entry";
    begin
        E.Get('X');
        E.Amount := 2;
        E.Modify(true);
    end;

    procedure ValidateIt()
    var
        E: Record "Q Dep Entry";
    begin
        E.Validate(Code2, 'x');
    end;
}
"#;

/// The workspace: `Caller` leaves a record dirty through `SetIt` and hands it to the dependency's
/// `DepSave`; `Writer` runs the dependency's `WriteIt`, whose `Modify(true)` runs the dependency
/// table's `OnModify` and the workspace extension's `OnAfterModify`.
const WS_SRC: &str = r#"codeunit 60000 "Q Ws"
{
    procedure SetIt(var C: Record "Q Dep Entry")
    begin
        C.Validate(Amount, 1);
    end;

    procedure Caller()
    var
        C: Record "Q Dep Entry";
        Dep: Codeunit "Q Dep Helper";
    begin
        C.Get('X');
        SetIt(C);
        Dep.DepSave(C);
    end;

    procedure Writer()
    var
        Dep: Codeunit "Q Dep Helper";
    begin
        Dep.WriteIt();
    end;
}

tableextension 60001 "Q Ws Entry Ext" extends "Q Dep Entry"
{
    trigger OnAfterModify()
    begin
    end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// The two apps under `root`; returns the workspace folder.
pub(crate) fn fixture(root: &Path) -> std::path::PathBuf {
    two_apps(
        root,
        &[("Entry.al", DEP_TABLE), ("Helper.al", DEP_HELPER)],
        WS_SRC,
    )
}

/// A dependency app (source files `dep`) and a workspace (`ws_src`) under `root`; returns the
/// workspace folder.
fn two_apps(root: &Path, dep: &[(&str, &str)], ws_src: &str) -> std::path::PathBuf {
    let app = |guid: &str, name: &str, from: u32, deps: &str| {
        format!(
            r#"{{"id":"{guid}","name":"{name}","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":{from},"to":{}}}],"dependencies":[{deps}]}}"#,
            from + 99
        )
    };
    let dep_ref =
        format!(r#"{{"id":"{DEP_GUID}","name":"QDep","publisher":"probe","version":"1.0.0.0"}}"#);
    write(
        &root.join("dep/app.json"),
        &app(DEP_GUID, "QDep", 50000, ""),
    );
    for (name, text) in dep {
        write(&root.join("dep/src").join(name), text);
    }
    let ws = root.join("ws");
    write(&ws.join("app.json"), &app(WS_GUID, "QWs", 60000, &dep_ref));
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../dep"]}"#,
    );
    write(&ws.join("src/Ws.al"), ws_src);
    ws
}

/// d33 in dependency code: `Cleared` sets a filter (a record operation) and then calls
/// `SetView('')`, a call the store does not keep, before its `DeleteAll`. An unknown callee may
/// clear the filter, so the delete is not proven filtered: d33 fires. `Kept` sets the filter with
/// no call after it: filtered, no finding.
#[test]
fn d33_keeps_a_not_kept_clearing_call() {
    const DEP: &str = r#"table 50020 "F Dep Tab"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}

codeunit 50021 "F Dep"
{
    procedure Cleared()
    var
        E: Record "F Dep Tab";
    begin
        E.SetRange("No.", 'X');
        E.SetView('');
        E.DeleteAll();
    end;

    procedure Kept()
    var
        E: Record "F Dep Tab";
    begin
        E.SetRange("No.", 'X');
        E.DeleteAll();
    end;
}
"#;
    const WS: &str = r#"codeunit 60020 "F Ws"
{
    procedure Go()
    var
        D: Codeunit "F Dep";
    begin
        D.Cleared();
        D.Kept();
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = two_apps(dir.path(), &[("Dep.al", DEP)], WS);
    assert_eq!(
        flagged(&ws, "d33-unfiltered-bulk-write"),
        vec!["Cleared".to_string()]
    );
}

/// d33 and calls the store does not keep. In dependency code, each routine `SetRange` then one
/// such call, then `DeleteAll`. May clear (fires): `SetView(V)` with a variable `V`,
/// `SetView('SORTING(No.)')` (a literal with no `WHERE`: no filter after it), a table method
/// (`E.Touch()`, not the platform's). Sets or leaves the filter (no finding):
/// `SetView('WHERE(..)')` (a literal filter), `TableCaption()` (a platform method that touches no
/// filter; not a record operation, so it reaches the model as a call site). The bare self-call
/// rows: the workspace's `SelfGo` and `SelfViewGo` call the dependency table methods `SelfFilter`
/// and `SelfView` (G-3's one-hop helper), whose `SetRange` is followed by a bare call on the
/// implicit self that may clear (`Touch()`, whose body resets; `SetView(V)`): not filtered, both
/// fire. A table method read whole decides for itself: `SrcFiltered` does `Reset`, then the table
/// method `SetSrc` (a `SetRange`, then its integration event, whose body is empty), then
/// `DeleteAll`: filtered, quiet (Base App's `Reset; SetSourceFilter(..); DeleteAll` shape).
#[test]
fn d33_reads_not_kept_filter_calls_by_what_they_may_do() {
    const DEP: &str = r#"table 50050 "V Dep Tab"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }

    procedure Touch()
    begin
        Reset();
    end;

    procedure SetSrc(V: Code[20])
    begin
        SetRange("No.", V);
        OnAfterSetSrc(Rec);
    end;

    [IntegrationEvent(false, false)]
    local procedure OnAfterSetSrc(var R: Record "V Dep Tab")
    begin
    end;

    procedure SelfFilter()
    begin
        SetRange("No.", 'X');
        Touch();
    end;

    procedure SelfView(V: Text)
    begin
        SetRange("No.", 'X');
        SetView(V);
    end;
}

codeunit 50051 "V Dep"
{
    procedure ViewVar(V: Text)
    var
        E: Record "V Dep Tab";
    begin
        E.SetRange("No.", 'X');
        E.SetView(V);
        E.DeleteAll();
    end;

    procedure ViewLit()
    var
        E: Record "V Dep Tab";
    begin
        E.SetRange("No.", 'X');
        E.SetView('WHERE(No.=CONST(X))');
        E.DeleteAll();
    end;

    procedure SrcFiltered()
    var
        E: Record "V Dep Tab";
    begin
        E.Reset();
        E.SetSrc('X');
        E.DeleteAll();
    end;

    procedure ViewSorting()
    var
        E: Record "V Dep Tab";
    begin
        E.SetRange("No.", 'X');
        E.SetView('SORTING(No.)');
        E.DeleteAll();
    end;

    procedure TableMethod()
    var
        E: Record "V Dep Tab";
    begin
        E.SetRange("No.", 'X');
        E.Touch();
        E.DeleteAll();
    end;

    procedure Captioned()
    var
        E: Record "V Dep Tab";
    begin
        E.SetRange("No.", 'X');
        if E.TableCaption() <> '' then
            E.DeleteAll();
    end;
}
"#;
    const WS: &str = r#"codeunit 60050 "V Ws"
{
    procedure Go()
    var
        D: Codeunit "V Dep";
    begin
        D.ViewVar('');
        D.ViewLit();
        D.ViewSorting();
        D.SrcFiltered();
        D.TableMethod();
        D.Captioned();
    end;

    procedure SelfGo()
    var
        T: Record "V Dep Tab";
    begin
        T.SelfFilter();
        T.DeleteAll();
    end;

    procedure SelfViewGo()
    var
        T: Record "V Dep Tab";
    begin
        T.SelfView('');
        T.DeleteAll();
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = two_apps(dir.path(), &[("Dep.al", DEP)], WS);
    assert_eq!(
        flagged(&ws, "d33-unfiltered-bulk-write"),
        vec![
            "SelfGo".to_string(),
            "SelfViewGo".to_string(),
            "TableMethod".to_string(),
            "ViewSorting".to_string(),
            "ViewVar".to_string()
        ]
    );
}

/// Cross rules' caller side: a routine dependency code may run (here a table-extension trigger,
/// run by any `Modify(true)` in the dependency too) has callers the cut model does not read, so
/// no rule counts as applied by every caller. Without that, its two workspace callers (each
/// `TestField(Blocked, false)` before `Modify(true)`) made it a writer that applies the rule. No
/// caller is known to leave the check out either, so it is no violation (ENG-1259): d65 says
/// nothing, and `policy check` says that it can't judge it.
#[test]
fn caller_rules_are_not_claimed_where_dependency_code_may_call() {
    const DEP: &str = r#"table 50060 "K Dep Tab"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Status; Integer) { }
        field(3; Blocked; Boolean) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
"#;
    const WS: &str = r#"tableextension 60060 "K Ext" extends "K Dep Tab"
{
    trigger OnBeforeModify()
    begin
        Rec.Status := 1;
    end;
}

codeunit 60061 "K Ws"
{
    procedure W1()
    var
        R: Record "K Dep Tab";
    begin
        R.Get('A');
        R.TestField(Blocked, false);
        R.Status := 2;
        R.Modify();
    end;

    procedure W2()
    var
        R: Record "K Dep Tab";
    begin
        R.Get('B');
        R.TestField(Blocked, false);
        R.Status := 3;
        R.Modify();
    end;

    procedure W3()
    var
        R: Record "K Dep Tab";
    begin
        R.Get('C');
        R.TestField(Blocked, false);
        R.Status := 4;
        R.Modify();
    end;

    procedure Go1()
    var
        R: Record "K Dep Tab";
    begin
        R.Get('D');
        R.TestField(Blocked, false);
        R.Modify(true);
    end;

    procedure Go2()
    var
        R: Record "K Dep Tab";
    begin
        R.Get('E');
        R.TestField(Blocked, false);
        R.Modify(true);
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = two_apps(dir.path(), &[("Dep.al", DEP)], WS);
    // W1-W3 apply the rule themselves; the trigger only through its two workspace callers.
    assert_eq!(flagged(&ws, "d65-guard-bypass"), Vec::<String>::new());
    let policy = dir.path().join("p.yaml");
    let rule = |name: &str| {
        format!(
            "  - id: at-{}\n    severity: medium\n    onUnknown: fail-open\n    when:\n      routine.name: {name}\n      \
             write.field: Status\n    requires:\n      rule.kind: TestField\n",
            name.to_ascii_lowercase()
        )
    };
    let rules = rule("OnBeforeModify") + &rule("W1");
    write(&policy, &format!("version: 2\nrules:\n{rules}"));
    let (w, p) = (ws.to_str().unwrap(), policy.to_str().unwrap());
    let text = alsem(&["policy", "check", w, "--policy", p, "--format", "json"]);
    let doc: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_eq!(doc["findings"], serde_json::json!([]), "{doc}");
    let open = doc["notJudged"]["first"].as_array().expect("notJudged");
    let open: Vec<_> = open.iter().map(|n| &n["ruleId"]).collect();
    assert_eq!(open, ["at-onbeforemodify"], "{doc}");
}

/// d5 in dependency code: the loop's only call is `Today()`, which the store does not keep. The
/// resolver's platform sites still say it is the platform's, so the loop does the same work per
/// row and d5 fires.
#[test]
fn d5_reads_a_not_kept_platform_call_from_the_platform_sites() {
    const DEP: &str = r#"table 50040 "S Dep Row"
{
    fields
    {
        field(1; "No."; Code[20]) { }
        field(2; Stamp; Date) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}

codeunit 50041 "S Dep"
{
    procedure StampAll()
    var
        R: Record "S Dep Row";
    begin
        if R.FindSet() then
            repeat
                R.Stamp := Today();
                R.Modify();
            until R.Next() = 0;
    end;
}
"#;
    const WS: &str = r#"codeunit 60040 "S Ws"
{
    procedure Go()
    var
        D: Codeunit "S Dep";
    begin
        D.StampAll();
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = two_apps(dir.path(), &[("Dep.al", DEP)], WS);
    assert_eq!(
        flagged(&ws, "d5-set-based-opportunity"),
        vec!["StampAll".to_string()]
    );
}

fn alsem(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("run alsem");
    assert!(
        out.status.success(),
        "alsem {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf8")
}

/// The routines `alsem analyze --scope all --detector <d>` reports findings in.
fn flagged(ws: &Path, detector: &str) -> Vec<String> {
    let w = ws.to_str().unwrap();
    let text = alsem(&[
        "analyze",
        w,
        "--scope",
        "all",
        "--detector",
        detector,
        "--format",
        "json",
    ]);
    let doc: serde_json::Value = serde_json::from_str(&text).expect("json");
    let mut out: Vec<String> = doc["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| {
            f["primaryLocation"]["routineName"]
                .as_str()
                .unwrap_or("?")
                .to_string()
        })
        .collect();
    out.sort();
    out
}

/// d39: `Caller`'s record, dirty after `SetIt`, is handed to the dependency's `DepSave`, whose
/// `R.Touch()` has no kept edge. "No edge" there is no builtin: `DepSave` is not proven to persist
/// the record, so the finding stays.
#[test]
fn d39_does_not_read_a_dependency_site_as_builtin() {
    let dir = tempfile::tempdir().unwrap();
    let ws = fixture(dir.path());
    assert_eq!(
        flagged(&ws, "d39-record-left-dirty-across-chain"),
        vec!["Caller".to_string()]
    );
}

/// d11: the dependency's `ValidateIt` validates a field whose `OnValidate` modifies the record,
/// but the store keeps no route of a dependency operation: d11 proves nothing there, no finding.
#[test]
fn d11_proves_nothing_at_a_dependency_validate() {
    let dir = tempfile::tempdir().unwrap();
    let ws = fixture(dir.path());
    assert!(
        !flagged(&ws, "d11-modify-without-get").contains(&"ValidateIt".to_string()),
        "no d11 finding at the dependency's Validate"
    );
}

/// Rollup: `Writer`'s table write is the dependency's `Modify(true)`, whose trigger routes (the
/// dependency's `OnModify`, the workspace extension's `OnAfterModify`) the store does not keep.
/// Explain lists it under the dependency writes, which carry no `runs:` line, so it never claims
/// "no trigger run" for it. (The rollup's "runs: not read" text is for a workspace-code write
/// whose operation sits in dependency code, which explain's sections do not produce today.)
#[test]
fn rollup_claims_no_trigger_fact_for_a_dependency_write() {
    let dir = tempfile::tempdir().unwrap();
    let ws = fixture(dir.path());
    let text = alsem(&[
        "explain",
        ws.to_str().unwrap(),
        "--routine",
        "Q Ws::Writer",
        "--format",
        "human",
    ]);
    assert!(
        text.contains("writes beyond dependency calls") && text.contains("Q Dep Entry"),
        "the dependency write is listed: {text}"
    );
    assert!(!text.contains("runs: no"), "no trigger claim: {text}");
}

/// The human card lists both unread-code gaps under "gaps from code not read", never under "gaps
/// in workspace code": `Writer`'s rules walk (callees before its first write) enters the
/// dependency's `WriteIt`, whose calls are not kept; the extension trigger may be run by a
/// dependency `Modify`.
#[test]
fn unread_code_gaps_print_under_their_own_heading() {
    let dir = tempfile::tempdir().unwrap();
    let ws = fixture(dir.path());
    for (routine, kind) in [
        ("Q Ws::Writer", "cross-call-rules-dependency-calls-not-read"),
        (
            "Q Ws Entry Ext::OnAfterModify",
            "dependency-callers-not-read",
        ),
    ] {
        let text = alsem(&[
            "explain",
            ws.to_str().unwrap(),
            "--routine",
            routine,
            "--format",
            "human",
        ]);
        let gap = format!("  gap: {kind}\n");
        let heading = text
            .find("gaps from code not read (")
            .unwrap_or_else(|| panic!("{routine}: no unread-code heading: {text}"));
        let block: String = text[heading..]
            .lines()
            .skip(1)
            .take_while(|l| l.starts_with("  "))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(
            block.contains(&gap),
            "{routine}: {kind} under the heading: {text}"
        );
        assert_eq!(
            text.matches(&gap).count(),
            1,
            "{routine}: listed once: {text}"
        );
    }
}

/// commit-between: dependency code's `Insert(true)` raises the table event a workspace subscriber
/// handles (static and automatic: nothing binds it, so only the dependency raise can make it
/// repeat). Dependency code the cut model does not read may bind it as several instances or raise
/// it again, so one subscriber run's A and `Commit` may come before another's B: the step blocks
/// the "no" (`repeated-subscriber-on-route`).
#[test]
fn commit_between_blocks_on_a_table_event_raised_in_dependency_code() {
    const DEP: &str = r#"table 50030 "C Dep Doc"
{
    fields { field(1; "No."; Integer) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}

codeunit 50031 "C Dep"
{
    procedure InsertIt()
    var
        D: Record "C Dep Doc";
    begin
        D."No." := 1;
        D.Insert(true);
    end;
}
"#;
    const WS: &str = r#"table 60030 "C Log"
{
    fields { field(1; "No."; Integer) { } }
    keys { key(PK; "No.") { Clustered = true; } }
}

codeunit 60031 "C Root"
{
    procedure Go()
    var
        Dep: Codeunit "C Dep";
    begin
        Dep.InsertIt();
    end;

    procedure Transmit()
    begin
    end;
}

codeunit 60032 "C Subscriber"
{
    // A static, automatic subscriber: only the raise in dependency code makes it repeatable.
    [EventSubscriber(ObjectType::Table, Database::"C Dep Doc", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsert(var Rec: Record "C Dep Doc"; RunTrigger: Boolean)
    var
        R: Codeunit "C Root";
        L: Record "C Log";
    begin
        L.Insert(); // B
        R.Transmit(); // A
        Commit();
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let ws = two_apps(dir.path(), &[("Dep.al", DEP)], WS);
    let at = |tag: &str| {
        let i = WS
            .lines()
            .position(|l| l.trim_end().ends_with(&format!("// {tag}")))
            .expect("marked line");
        format!("Ws.al:{}", i + 1)
    };
    let text = alsem(&[
        "prove",
        ws.to_str().unwrap(),
        "C Root::Go",
        "commit-between",
        "--after",
        &at("A"),
        "--before",
        &at("B"),
    ]);
    let v: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert_ne!(v["payload"]["result"]["answer"], "no", "{text}");
    assert!(text.contains("repeated-subscriber-on-route"), "{text}");
}

const RULE_DEP: &str = r#"codeunit 50010 "R Dep Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnSomething()
    begin
    end;

    procedure Raise()
    begin
        OnSomething();
    end;
}

interface "R Dep Iface"
{
    procedure DoIt();
}

table 50011 "R Dep Tab"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
"#;

const RULE_WS: &str = r#"tableextension 60010 "R Tab Ext" extends "R Dep Tab"
{
    trigger OnAfterModify()
    begin
    end;
}

codeunit 60011 "R Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"R Dep Pub", 'OnSomething', '', false, false)]
    local procedure HandleIt()
    begin
    end;
}

codeunit 60012 "R Impl" implements "R Dep Iface"
{
    procedure DoIt()
    begin
    end;

    procedure Plain()
    begin
    end;
}

codeunit 60013 "R Runner"
{
    trigger OnRun()
    begin
    end;
}

codeunit 60014 "R Unknown" implements "R Missing Iface"
{
    procedure Maybe()
    begin
    end;
}
"#;

/// Whether `alsem explain`'s card for `routine` carries the `dependency-callers-not-read` gap.
fn has_unread_callers_gap(ws: &Path, routine: &str) -> bool {
    let text = alsem(&[
        "explain",
        ws.to_str().unwrap(),
        "--routine",
        routine,
        "--format",
        "json",
    ]);
    let doc: serde_json::Value = serde_json::from_str(&text).expect("json");
    let cards = doc["cards"].as_array().expect("cards");
    assert_eq!(cards.len(), 1, "one card for {routine}");
    cards[0]["gaps"]
        .as_array()
        .expect("gaps")
        .iter()
        .any(|g| g["kind"] == "dependency-callers-not-read")
}

/// The `dependency-callers-not-read` gap is on a card only when code in another app may run its
/// routine: a trigger (here an extension's), an event subscriber, an interface member, an entry
/// trigger (`OnRun`), or a routine the engine cannot place (an interface not in the model). A
/// procedure only the workspace can name gets none.
#[test]
fn the_unread_callers_gap_is_only_on_routines_dependency_code_may_run() {
    let dir = tempfile::tempdir().unwrap();
    let ws = two_apps(dir.path(), &[("Rule.al", RULE_DEP)], RULE_WS);
    for (routine, want, kind) in [
        ("R Tab Ext::OnAfterModify", true, "(a) a trigger"),
        ("R Sub::HandleIt", true, "(b) an event subscriber"),
        ("R Impl::DoIt", true, "(c) an interface member"),
        ("R Runner::OnRun", true, "(d) an entry trigger"),
        ("R Unknown::Maybe", true, "(e) cannot tell"),
        ("R Impl::Plain", false, "a plain procedure"),
    ] {
        assert_eq!(
            has_unread_callers_gap(&ws, routine),
            want,
            "{kind}: {routine}"
        );
    }
}
