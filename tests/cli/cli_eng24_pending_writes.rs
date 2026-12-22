//! ENG-24: d50 (a checked `Codeunit.Run` with a write pending) read only
//! writes to a known physical table, so a write whose table does not resolve,
//! a `LockTable`, unknown code and a sibling subscriber of a raised event were
//! not pending there. Probe: docs/superpowers/notes/2026-11-13-eng24-d50-pending-probe.md.

use std::process::Command;

const D50: &str = "d50-checked-run-implicit-commit";

const SOURCE: &str = r#"
table 53000 "E24 Row"
{
    fields
    {
        field(1; K; Integer) { }
    }
    keys { key(PK; K) { } }
}
codeunit 53001 "E24 Worker"
{
    trigger OnRun()
    begin
    end;
}
codeunit 53004 "E24 Locker"
{
    trigger OnRun()
    var
        R: Record "E24 Row";
    begin
        R.LockTable();
        R.FindFirst();
    end;
}
codeunit 53002 "E24 Ops"
{
    procedure PlainWrite()
    var
        R: Record "E24 Row";
    begin
        R.Get(1);
        R.Modify();
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;

    procedure RecRefParam(var RR: RecordRef)
    begin
        RR.Modify();
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;

    procedure LockThenRead()
    var
        R: Record "E24 Row";
    begin
        R.LockTable();
        R.FindFirst();
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;

    procedure UnknownThenRun()
    var
        Missing: Codeunit "E24 Not Loaded";
    begin
        Missing.DoIt();
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;

    local procedure LockHelper()
    var
        R: Record "E24 Row";
    begin
        R.LockTable();
        R.FindFirst();
    end;

    procedure ViaHelperLock()
    begin
        LockHelper();
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;

    local procedure IsolatedLock()
    begin
        if Codeunit.Run(Codeunit::"E24 Locker") then;
    end;

    procedure ViaIsolated()
    begin
        IsolatedLock();
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;

    procedure Clean()
    begin
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;

    procedure Raise()
    begin
        OnSomething();
    end;

    [IntegrationEvent(false, false)]
    procedure OnSomething()
    begin
    end;
}
codeunit 53003 "E24 Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops", 'OnSomething', '', false, false)]
    local procedure WritesFirst()
    var
        R: Record "E24 Row";
    begin
        R.Get(1);
        R.Modify();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops", 'OnSomething', '', false, false)]
    local procedure RunsCheck()
    begin
        if Codeunit.Run(Codeunit::"E24 Worker") then;
    end;
}
"#;

/// d50's findings: (routine, root cause).
fn d50(source: &str) -> Vec<(String, String)> {
    findings(source, D50)
}

/// `detector`'s findings: (routine, root cause).
fn findings(source: &str, detector: &str) -> Vec<(String, String)> {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e24e24e0-0000-4000-8000-0000000000aa","name":"E24","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "analyze",
            t.path().to_str().unwrap(),
            "--detector",
            detector,
            "--format",
            "json",
            "--deterministic",
            "--scope",
            "all",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["detector"] == detector)
        .map(|f| {
            (
                f["primaryLocation"]["routineName"]
                    .as_str()
                    .unwrap()
                    .to_string(),
                f["rootCause"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn cause<'a>(fs: &'a [(String, String)], routine: &str) -> Option<&'a str> {
    fs.iter()
        .find(|(r, _)| r == routine)
        .map(|(_, c)| c.as_str())
}

/// A write whose table does not resolve, a `LockTable` (direct or in a
/// callee's cone) and unknown code are pending at a checked run, each named;
/// a lock inside the helper's own checked run is not (ENG-22); a run with
/// nothing before it is clean.
/// Breaks (2026-11-13): drop the `lock` arm of
/// `cone_derived::op_may_leave_write_pending` -> `LockThenRead` and
/// `ViaHelperLock` lose their finding HERE, and the trap search's
/// `prove … throws-error` on `LockThenRead` answers `no` (test
/// `the_shared_rule_drives_the_trap_search_too`): one rule, two readers; drop
/// the unresolved-write label (`fact_other`) -> `RecRefParam` loses it; pass
/// no unknown-code sites -> `UnknownThenRun` loses it. Each fails; restored,
/// it passes.
#[test]
fn d50_counts_every_write_the_trap_search_counts() {
    let fs = d50(SOURCE);
    let want = |r: &str, label: &str| {
        let c = cause(&fs, r).unwrap_or_else(|| panic!("{r}: no d50 finding in {fs:?}"));
        assert!(c.contains(label), "{r}: {c}");
    };
    want("PlainWrite", "(E24 Row)");
    want("RecRefParam", "a write to a table that does not resolve");
    want("LockThenRead", "a LockTable");
    want("ViaHelperLock", "a LockTable");
    want("UnknownThenRun", "unknown code at Missing.DoIt");
    assert!(cause(&fs, "ViaIsolated").is_none(), "{fs:?}");
    assert!(cause(&fs, "Clean").is_none(), "{fs:?}");
}

/// Another subscriber of an event raised on the way to the run may run first
/// (their order is not known): pending, labeled so a reader can tell it apart.
/// Break (2026-11-13): skip the sibling loop in `span_template` ->
/// `RunsCheck` has no finding. Fails; restored, it passes.
#[test]
fn a_sibling_subscriber_is_possibly_pending() {
    let fs = d50(SOURCE);
    let c = cause(&fs, "RunsCheck").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(
        c.contains("possibly pending: subscriber WritesFirst of event OnSomething (order unknown)"),
        "{c}"
    );
}

/// `prove <routine> throws-error` on `source`: (answer, the verdicts of the
/// checked runs' own errors among the evidence).
fn prove_checked_runs(source: &str, routine: &str) -> (String, Vec<String>) {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e24e24e0-0000-4000-8000-0000000000aa","name":"E24","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "prove",
            t.path().to_str().unwrap(),
            routine,
            "throws-error",
            "--format",
            "json",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let r = &v["payload"]["result"];
    let verdicts = r["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["trap"]["kind"] == "checked-run-pending-write")
        .map(|e| e["trap"]["verdict"].as_str().unwrap_or("").to_string())
        .collect();
    (r["answer"].as_str().unwrap_or("").to_string(), verdicts)
}

/// The trap search reads the same rule: a `LockTable` then a read leaves a
/// write pending at the checked run, so the run's own error escapes; with
/// nothing before the run, `no`.
/// Break (2026-11-13, review round 1): drop the `lock` arm of
/// `op_may_leave_write_pending` -> `LockThenRead`'s run is no longer
/// `escapes-if-write-pending`. Fails; restored, it passes.
#[test]
fn the_shared_rule_drives_the_trap_search_too() {
    let (_, lock) = prove_checked_runs(SOURCE, "Codeunit \"E24 Ops\"::LockThenRead");
    assert_eq!(lock, ["escapes-if-write-pending"]);
    let (answer, clean) = prove_checked_runs(SOURCE, "Codeunit \"E24 Ops\"::Clean");
    assert_eq!((answer.as_str(), clean.len()), ("no", 0));
}

/// Review round 1 (astra): the cases the first walk answered wrong.
const ROUND2: &str = r#"
table 53010 "E24 T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 53011 "E24 U"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 53012 "E24 V"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 53013 "E24 W"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 53014 "E24 X"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    trigger OnInsert()
    var
        Missing: Codeunit "E24 Not Loaded";
    begin
        Missing.DoIt();
    end;
}
table 53015 "E24 Y"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 53011 "E24 Worker2"
{
    trigger OnRun()
    begin
    end;
}
codeunit 53012 "E24 Writer"
{
    trigger OnRun()
    var
        W: Record "E24 W";
    begin
        W.Get(1);
        W.Modify();
    end;
}
codeunit 53010 "E24 Ops2"
{
    procedure InsertT()
    var
        T: Record "E24 T";
    begin
        T.K := 1;
        T.Insert();
    end;

    procedure InsertU()
    var
        U: Record "E24 U";
    begin
        U.K := 1;
        U.Insert();
    end;

    procedure InsertV()
    var
        V: Record "E24 V";
    begin
        V.K := 1;
        V.Insert();
    end;

    procedure InsertXThenRun(var X: Record "E24 X" temporary)
    begin
        X.K := 1;
        X.Insert(true);
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    procedure InsertY()
    var
        Y: Record "E24 Y";
    begin
        Y.K := 1;
        Y.Insert();
    end;

    procedure DynThenRun(Id: Integer)
    begin
        if Codeunit.Run(Id) then;
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    local procedure CallsMissing()
    var
        Missing: Codeunit "E24 Not Loaded";
    begin
        Missing.DoIt();
    end;

    procedure ViaMissingHelper()
    begin
        CallsMissing();
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    procedure Raise2()
    begin
        OnThing2();
    end;

    procedure Raise3()
    begin
        OnThing3();
    end;

    procedure Check3()
    begin
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    procedure Post4()
    begin
        OnThing4();
    end;

    [IntegrationEvent(false, false)]
    procedure OnThing2()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnThing3()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnThing4()
    begin
    end;

    procedure Post5()
    begin
        OnThing5();
    end;

    [IntegrationEvent(false, false)]
    procedure OnThing5()
    begin
    end;
}
codeunit 53013 "E24 Subs2"
{
    [EventSubscriber(ObjectType::Table, Database::"E24 T", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsT(var Rec: Record "E24 T"; RunTrigger: Boolean)
    begin
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    [EventSubscriber(ObjectType::Table, Database::"E24 U", 'OnBeforeInsertEvent', '', false, false)]
    local procedure BeforeInsU(var Rec: Record "E24 U"; RunTrigger: Boolean)
    begin
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    [EventSubscriber(ObjectType::Table, Database::"E24 V", 'OnBeforeInsertEvent', '', false, false)]
    local procedure BeforeInsVWrites(var Rec: Record "E24 V"; RunTrigger: Boolean)
    var
        W: Record "E24 W";
    begin
        W.Get(1);
        W.Modify();
    end;

    [EventSubscriber(ObjectType::Table, Database::"E24 V", 'OnBeforeInsertEvent', '', false, false)]
    local procedure BeforeInsVRuns(var Rec: Record "E24 V"; RunTrigger: Boolean)
    begin
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    [EventSubscriber(ObjectType::Table, Database::"E24 Y", 'OnBeforeInsertEvent', '', false, false)]
    local procedure BeforeInsYRuns(var Rec: Record "E24 Y"; RunTrigger: Boolean)
    begin
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    [EventSubscriber(ObjectType::Table, Database::"E24 Y", 'OnAfterInsertEvent', '', false, false)]
    local procedure AfterInsYWrites(var Rec: Record "E24 Y"; RunTrigger: Boolean)
    var
        W: Record "E24 W";
    begin
        W.Get(1);
        W.Modify();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing2', '', false, false)]
    local procedure OnlyIsolated()
    begin
        if Codeunit.Run(Codeunit::"E24 Writer") then;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing2', '', false, false)]
    local procedure RunsCheck2()
    begin
        if Codeunit.Run(Codeunit::"E24 Worker2") then;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing3', '', false, false)]
    local procedure SubA()
    var
        W: Record "E24 W";
        Ops: Codeunit "E24 Ops2";
    begin
        Ops.Check3();
        W.Get(1);
        W.Modify();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing3', '', false, false)]
    local procedure SubB()
    var
        Ops: Codeunit "E24 Ops2";
    begin
        Ops.Check3();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing4', '', false, false)]
    local procedure Sub4Writes()
    var
        T: Record "E24 T";
        W: Record "E24 W";
    begin
        T.Get(1);
        T.Modify();
        W.Get(1);
        W.Modify();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing4', '', false, false)]
    local procedure Sub4Commits()
    begin
        Commit();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing5', '', false, false)]
    local procedure Sub5Writes()
    var
        Y: Record "E24 Y";
    begin
        Y.Get(1);
        Y.Modify();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E24 Ops2", 'OnThing5', '', false, false)]
    local procedure Sub5Commits()
    var
        T: Record "E24 T";
        W: Record "E24 W";
    begin
        T.Get(1);
        T.Modify();
        W.Get(1);
        W.Modify();
        Commit();
    end;
}
"#;

/// Table events (astra round 1, finding 1): an OnAfter subscriber runs after
/// its operation's write (pending); an OnBefore one before it (not); another
/// subscriber of the same table event may run first (pending, labeled).
/// Breaks (2026-11-13): no `written` targets in `span_template` -> `AfterInsT`
/// has no finding; `run_phase` reads OnBefore as after the write ->
/// `BeforeInsU` gets one; `add_dispatch_siblings` ignores the phase order
/// (`ph <= m || true`) -> `BeforeInsYRuns` gets one; the "unknown code
/// behind" loop skips a record operation's site -> `InsertXThenRun` has
/// none (Fable round 2). Each fails; restored, it passes.
#[test]
fn table_events_order_the_write_and_their_siblings() {
    let fs = d50(ROUND2);
    let after = cause(&fs, "AfterInsT").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(after.contains("(E24 T)"), "{after}");
    assert!(cause(&fs, "BeforeInsU").is_none(), "{fs:?}");
    let sib = cause(&fs, "BeforeInsVRuns").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(
        sib.contains(
            "E24 W (order unknown), possibly pending: subscriber BeforeInsVWrites of event \
             onbeforeinsertevent (order unknown)"
        ),
        "{sib}"
    );
    // An OnAfter subscriber runs after an OnBefore one: its write is not
    // pending there.
    assert!(cause(&fs, "BeforeInsYRuns").is_none(), "{fs:?}");
    // Unknown code in the table's trigger, behind a temporary record's
    // insert (the insert itself writes nothing).
    let x = cause(&fs, "InsertXThenRun").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(x.contains("unknown code behind X."), "{x}");
}

/// Findings 2, 3, 4, 6: a dynamic checked run is not unknown code; a
/// sibling's write inside its own checked run is not pending; a sibling that
/// is itself in the span (both call `Check3`) counts what it writes after
/// its call; unknown code behind a helper counts.
/// Breaks (2026-11-13): drop `!is_checked_run` from `is_unknown_code_call` ->
/// `DynThenRun` gets a finding (and the trap search answers
/// `escapes-if-write-pending` for its second run); `sibling_pending` reads
/// the whole cone -> `RunsCheck2` gets one; skip siblings in the span ->
/// `Check3` has none; drop the "unknown code behind" loop in `effects` ->
/// `ViaMissingHelper` has none. Each fails; restored, it passes.
#[test]
fn checked_runs_siblings_in_the_span_and_unknown_code_behind_a_call() {
    let fs = d50(ROUND2);
    assert!(cause(&fs, "DynThenRun").is_none(), "{fs:?}");
    assert!(cause(&fs, "RunsCheck2").is_none(), "{fs:?}");
    let c3 = cause(&fs, "Check3").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(
        c3.contains("possibly pending: subscriber SubA of event OnThing3 (order unknown)"),
        "{c3}"
    );
    let m = cause(&fs, "ViaMissingHelper").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(m.contains("unknown code behind CallsMissing"), "{m}");
    // The trap search reads the same rule for the dynamic run.
    let (answer, runs) = prove_checked_runs(ROUND2, "Codeunit \"E24 Ops2\"::DynThenRun");
    assert!(
        !runs.iter().any(|v| v == "escapes-if-write-pending"),
        "{answer} {runs:?}"
    );
}

/// Finding 5, as the orchestrator narrowed it: a sibling's physical tables
/// reach the explicit-commit spans (`pending_order_unknown_tables`), but the
/// default d9 gates on the tables whose order is known. Sibling-only tables
/// make no finding (`Sub4Commits`); next to known ones they are named as
/// possibly also pending (`Sub5Commits`).
/// Breaks (2026-11-13): d9 gates on `pending_physical_tables.len()` ->
/// `Sub4Commits` gets a finding; drop `tables.extend` in
/// `add_dispatch_siblings` -> `Sub5Commits` loses the "possibly also pending"
/// part. Each fails; restored, it passes.
#[test]
fn a_siblings_tables_reach_d9_text_not_its_gate() {
    let fs = findings(ROUND2, "d9-transaction-span-summary");
    assert!(cause(&fs, "Sub4Commits").is_none(), "{fs:?}");
    let c = cause(&fs, "Sub5Commits").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(
        c.contains(
            "writes 2 known table(s) before it (possibly also pending (order unknown): 1 more \
             in another event subscriber or trigger)"
        ),
        "{c}"
    );
}

/// The digest's transaction context of each effect of `routine` (sorted, deduped).
fn digest_contexts(source: &str, routine: &str) -> Vec<String> {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e24e24e0-0000-4000-8000-0000000000aa","name":"E24","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "digest",
            t.path().to_str().unwrap(),
            "--routine",
            routine,
            "--format",
            "json",
        ])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    fn walk(v: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
        match v {
            serde_json::Value::Object(m) => {
                if let Some(s) = m.get("transactionContext").and_then(|s| s.as_str()) {
                    out.insert(s.to_string());
                }
                m.values().for_each(|x| walk(x, out));
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut set = std::collections::BTreeSet::new();
    walk(&v, &mut set);
    set.into_iter().collect()
}

/// The digest's transaction context (orchestrator ruling): a Commit whose only
/// pending tables are another subscriber's is neither "known writes" nor "no
/// known writes" (`Sub4Commits`); one with its own writes keeps "known".
/// Break (2026-11-13): drop the `TX_SPAN_MAY_WRITES` branch in `digest_cli`'s
/// `tx_context_map` -> `Sub4Commits` reads `span-has-no-known-writes`. Fails;
/// restored, it passes.
#[test]
fn the_digest_says_may_have_writes_for_order_unknown_tables() {
    let sib = digest_contexts(ROUND2, "Sub4Commits");
    assert_eq!(sib, ["span-may-have-writes-order-unknown"]);
    let own = digest_contexts(ROUND2, "Sub5Commits");
    assert!(own.iter().any(|c| c == "span-has-known-writes"), "{own:?}");
    assert!(!own.iter().any(|c| c.starts_with("span-may")), "{own:?}");
}

/// Review round 1 (gpt-6.1-sol): checked runs that are no unknown code.
const ROUND3: &str = r#"
codeunit 53020 "E24 EmptyCu"
{
    procedure Foo()
    begin
    end;
}
codeunit 53021 "E24 Worker3"
{
    trigger OnRun()
    begin
    end;
}
codeunit 53022 "E24 MissingRunner"
{
    trigger OnRun()
    var
        Missing: Codeunit "E24 Not Loaded";
    begin
        Missing.DoIt();
    end;
}
codeunit 53023 "E24 Ops3"
{
    procedure VarRunNoOnRun()
    var
        E: Codeunit "E24 EmptyCu";
    begin
        if E.Run() then;
        if Codeunit.Run(Codeunit::"E24 Worker3") then;
    end;

    procedure VarRunSymbolOnly()
    var
        S: Codeunit "E24 Sym Cu";
    begin
        if S.Run() then;
        if Codeunit.Run(Codeunit::"E24 Worker3") then;
    end;

    local procedure IsolatedUnknownHelper()
    begin
        if Codeunit.Run(Codeunit::"E24 MissingRunner") then;
    end;

    procedure ViaIsolatedUnknown()
    begin
        IsolatedUnknownHelper();
        if Codeunit.Run(Codeunit::"E24 Worker3") then;
    end;
}
"#;

/// ROUND3 in a workspace whose `"E24 Sym Cu"` comes from a dependency loaded
/// from symbols only (its `OnRun` is not listed: no edge reaches it).
fn round3_workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e24e24e0-0000-4000-8000-0000000000ab","name":"E24 R3","publisher":"t","version":"1.0.0.0","dependencies":[{"id":"22222222-0000-0000-0000-0000000000e2","name":"E24 Sym","publisher":"t","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), ROUND3).unwrap();
    let symbols = r#"{"RuntimeVersion":"13.0","AppId":"22222222-0000-0000-0000-0000000000e2","Name":"E24 Sym","Publisher":"t","Version":"1.0.0.0","Codeunits":[{"Id":70970,"Name":"E24 Sym Cu","Methods":[{"Name":"Foo","Parameters":[]}]}]}"#;
    crate::symbol_app::write_symbol_app(
        &t.path().join(".alpackages/t_E24 Sym_1.0.0.0.app"),
        "22222222-0000-0000-0000-0000000000e2",
        "E24 Sym",
        "1.0.0.0",
        symbols,
    );
    t
}

/// `alsem <args…> <ws> …` with `--format json`, parsed.
fn run_json(ws: &std::path::Path, args: &[&str]) -> serde_json::Value {
    let mut all: Vec<&str> = vec![args[0], ws.to_str().unwrap()];
    all.extend_from_slice(&args[1..]);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(&all)
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

/// A codeunit variable's checked `Run()` (no `OnRun` declared, or one of a
/// symbol-only dependency, whose run reaches no edge) is a checked run, not
/// unknown code; unknown code reachable only through a helper's checked run
/// ends with that run. None leaves a write pending at the next checked run,
/// for d50 and the trap search alike.
/// Breaks (2026-11-13): drop `cs.checked_run ||` from `traps::is_checked_run`
/// (the one predicate every reader uses, sol round 2) ->
/// `VarRunSymbolOnly` gets a d50 finding ("unknown code at S.Run"; the local
/// `VarRunNoOnRun` stays clean either way, its run resolves); drop the
/// `!is_run_edge` filter in `UnknownCode::build` -> `ViaIsolatedUnknown` gets
/// one ("unknown code behind IsolatedUnknownHelper"). Each fails; restored, it
/// passes.
#[test]
fn checked_runs_end_unknown_code() {
    let t = round3_workspace();
    let v = run_json(
        t.path(),
        &[
            "analyze",
            "--detector",
            D50,
            "--deterministic",
            "--scope",
            "all",
        ],
    );
    let fs: Vec<(String, String)> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["primaryLocation"]["routineName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                f["rootCause"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    for routine in ["VarRunNoOnRun", "VarRunSymbolOnly", "ViaIsolatedUnknown"] {
        assert!(cause(&fs, routine).is_none(), "{routine}: {fs:?}");
        let p = run_json(
            t.path(),
            &[
                "prove",
                &format!("Codeunit \"E24 Ops3\"::{routine}"),
                "throws-error",
            ],
        );
        let escapes = p["payload"]["result"]["evidence"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| {
                e["trap"]["kind"] == "checked-run-pending-write"
                    && e["trap"]["verdict"] == "escapes-if-write-pending"
            });
        assert!(!escapes, "{routine}: {p}");
    }
}

/// ENG-464's dependency: SOURCE, so its routines are model rows with their own call sites.
/// Each procedure states its precondition:
/// - `Builtins` calls platform methods only (`Dictionary`, `Format`): no AL callee, no
///   unknown code.
/// - `D1` runs unknown code only through the dependency's own call to `D2`, whose codeunit
///   variable names an object no app declares.
/// - `RunsChecked` runs `E464 DepWorker` through a checked `Codeunit.Run`; the worker runs
///   unknown code, which ends with the run.
/// - `CallsSymbolOnly` calls `Listed` of the symbol-only app `E464 Sym`: a row with no body.
const E464_DEP: &str = r#"codeunit 70982 "E464 DepWorker"
{
    trigger OnRun()
    var
        Missing: Codeunit "E464 Not Loaded";
    begin
        Missing.DoIt();
    end;
}

codeunit 70980 "E464 Dep"
{
    var
        Dims: Dictionary of [Text, Text];

    procedure Builtins()
    begin
        if not Dims.ContainsKey('k') then
            Dims.Add('k', Format(1));
    end;

    procedure D1()
    begin
        D2();
    end;

    local procedure D2()
    var
        Missing: Codeunit "E464 Not Loaded";
    begin
        Missing.DoIt();
    end;

    procedure RunsChecked()
    begin
        if Codeunit.Run(Codeunit::"E464 DepWorker") then;
    end;

    procedure CallsSymbolOnly()
    var
        S: Codeunit "E464 Sym Cu";
    begin
        S.Listed();
    end;

    procedure F()
    var
        T: Record "E464 DepT";
        RR: RecordRef;
    begin
        RR.GetTable(T);
        if T.Get(RR) then;
    end;

    procedure SaveStore()
    begin
        IsolatedStorage.Set('k', 'v', DataScope::Module);
    end;

    procedure ImportPic()
    var
        R: Record "E464 DepPics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'x');
    end;

    procedure ReadRows()
    var
        R: Record "E464 DepLog";
    begin
        if R.FindSet(false) then;
    end;

    procedure LockTableRows()
    var
        R: Record "E464 DepLog";
    begin
        R.LockTable();
        if R.FindFirst() then;
    end;

    // sol review15: record calls on a call's result (no record operation of their own).
    procedure GetRow(): Record "E464 DepLog"
    var
        R: Record "E464 DepLog";
    begin
        exit(R);
    end;

    procedure TakeLocks()
    begin
        if GetRow().FindSet(true) then;
    end;

    procedure TakeLocksVar(ForUpdate: Boolean)
    begin
        if GetRow().FindSet(ForUpdate) then;
    end;

    procedure ResultLockTable()
    begin
        GetRow().LockTable();
    end;

    procedure ResultReads()
    begin
        if GetRow().FindSet(false) then;
        if GetRow().FindSet() then;
        if GetRow().FindFirst() then;
    end;

    procedure DirectFindSetTrue()
    var
        R: Record "E464 DepLog";
    begin
        if R.FindSet(true) then;
    end;

    procedure UpdLockIsolation()
    var
        R: Record "E464 DepLog";
    begin
        R.ReadIsolation(IsolationLevel::UpdLock);
    end;

    // sol review16: a variable named like the safe level, holding UpdLock.
    procedure UpdLockByName()
    var
        R: Record "E464 DepLog";
        ReadCommitted: IsolationLevel;
    begin
        ReadCommitted := IsolationLevel::UpdLock;
        R.ReadIsolation(ReadCommitted);
    end;

    procedure CommittedIsolation()
    var
        R: Record "E464 DepLog";
    begin
        R.ReadIsolation(IsolationLevel::ReadCommitted);
        if R.FindFirst() then;
    end;

    procedure NotConsistent()
    var
        R: Record "E464 DepLog";
    begin
        R.Consistent(false);
    end;

    procedure MediaSetInsert()
    var
        R: Record "E464 DepPics";
    begin
        R.Pics.Insert(CreateGuid());
    end;

    procedure MediaSetRemove()
    var
        R: Record "E464 DepPics";
    begin
        R.Pics.Remove(CreateGuid());
    end;

    procedure CopyRowFields()
    var
        DT: DataTransfer;
    begin
        DT.SetTables(70983, 70983);
        DT.AddConstantValue('X', 1);
        DT.CopyFields();
    end;

    procedure PureWork()
    var
        TB: TextBuilder;
        J: JsonObject;
        S: Text;
    begin
        TB.Append(Format(1));
        S := CopyStr(StrSubstNo('%1', TB.ToText()), 1, 1);
        J.Add('k', S);
        if J.Contains('k') then
            S := LowerCase(S);
    end;

    procedure TranslateCaption(): Text
    begin
        exit(CaptionClassTranslate('999,x'));
    end;

    procedure AskFirst(): Boolean
    begin
        exit(Confirm('Go on?'));
    end;

    procedure SendRequest(): Boolean
    var
        Client: HttpClient;
        Request: HttpRequestMessage;
        Response: HttpResponseMessage;
    begin
        exit(Client.Send(Request, Response));
    end;
}

table 70985 "E464 DepPics"
{
    fields
    {
        field(1; Id; Integer) { }
        field(2; Pic; Media) { }
        field(3; Pics; MediaSet) { }
    }
    keys
    {
        key(PK; Id) { }
    }
}

table 70983 "E464 DepT"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { }
    }

    // sol review5: `T.Get(RR)` may run this or the platform's `Get` (a `Maybe` method edge,
    // which the typed cone drops). It writes `E464 DepLog`, no Commit.
    procedure Get(X: RecordRef): Boolean
    var
        Log: Record "E464 DepLog";
    begin
        Log.Insert();
    end;

    // A plain call to `Get`: the workspace's call to this makes `Get` a loaded row.
    procedure LoadGet(X: RecordRef)
    begin
        Get(X);
    end;
}

table 70984 "E464 DepLog"
{
    fields
    {
        field(1; Id; Integer) { }
    }
    keys
    {
        key(PK; Id) { }
    }
}
"#;

/// ENG-464 (sol reviews 17-19): dependency code that spells the platform level through a
/// declaration of its own named `IsolationLevel`, one workspace each ([`e464_workspace_with`]).
/// A local Option (member 4 = UpdLock).
const E464_SPOOF_LOCAL: (&str, &str) = (
    r#"codeunit 70987 "E464 DepSpoof"
{
    procedure UpdLockByOption()
    var
        R: Record "E464 DepLog";
        "IsolationLevel": Option A,B,C,D,ReadCommitted;
    begin
        R.ReadIsolation("IsolationLevel"::ReadCommitted);
    end;
}
"#,
    r#"codeunit 50990 "E464 Spoof Callers"
{
    procedure ViaDepUpdLockByOption()
    var
        D: Codeunit "E464 DepSpoof";
    begin
        D.UpdLockByOption();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;
}
"#,
);

/// sol review19: a named return value (member 4 = UpdLock).
const E464_SPOOF_RETURN: (&str, &str) = (
    r#"codeunit 70991 "E464 DepSpoofRet"
{
    procedure UpdLockByReturn() "IsolationLevel": Option A,B,C,D,ReadCommitted
    var
        R: Record "E464 DepLog";
    begin
        R.ReadIsolation("IsolationLevel"::ReadCommitted);
    end;
}
"#,
    r#"codeunit 50990 "E464 Spoof Callers"
{
    procedure ViaDepUpdLockByReturn()
    var
        D: Codeunit "E464 DepSpoofRet";
    begin
        D.UpdLockByReturn();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;
}
"#,
);

/// An Option field of the implicit Rec. A bare `ReadIsolation(..)` reads the same since ENG-492
/// ([`a_bare_record_call_in_dependency_table_code_reads_as_its_rec_form`]).
const E464_SPOOF_FIELD: (&str, &str) = (
    r#"table 70986 "E464 DepLevels"
{
    fields
    {
        field(1; Id; Integer) { }
        field(2; IsolationLevel; Option) { OptionMembers = A,B,C,D,ReadCommitted; }
    }
    keys
    {
        key(PK; Id) { }
    }

    procedure LevelByField()
    begin
        Rec.ReadIsolation(IsolationLevel::ReadCommitted);
    end;
}
"#,
    r#"codeunit 50990 "E464 Spoof Callers"
{
    procedure ViaDepLevelByField()
    var
        L: Record "E464 DepLevels";
    begin
        L.LevelByField();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;
}
"#,
);

/// sol review18: a base table's `protected var`, read from a table extension. The model's
/// label scope does not hold a base object's protected vars (ENG-493).
const E464_SPOOF_PROTECTED: (&str, &str) = (
    r#"table 70988 "E464 DepBase"
{
    fields
    {
        field(1; Id; Integer) { }
    }
    keys
    {
        key(PK; Id) { }
    }

    protected var
        "IsolationLevel": Option A,B,C,D,ReadCommitted;
}

tableextension 70989 "E464 DepBaseExt" extends "E464 DepBase"
{
    procedure ProtectedLevel()
    var
        R: Record "E464 DepLog";
    begin
        R.ReadIsolation("IsolationLevel"::ReadCommitted);
    end;
}
"#,
    r#"codeunit 50990 "E464 Spoof Callers"
{
    procedure ViaDepProtectedLevel()
    var
        B: Record "E464 DepBase";
    begin
        B.ProtectedLevel();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;
}
"#,
);

const E464_WS: &str = r#"codeunit 50980 "E464 Worker"
{
    trigger OnRun()
    begin
    end;
}

codeunit 50981 "E464 Ops"
{
    procedure ViaBuiltins()
    var
        D: Codeunit "E464 Dep";
    begin
        D.Builtins();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepUnknown()
    var
        D: Codeunit "E464 Dep";
    begin
        D.D1();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepCheckedRun()
    var
        D: Codeunit "E464 Dep";
    begin
        D.RunsChecked();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepSymbolOnly()
    var
        D: Codeunit "E464 Dep";
    begin
        D.CallsSymbolOnly();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure DirectSym()
    var
        S: Codeunit "E464 Sym Cu";
    begin
        S.Listed();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaMaybeGet()
    var
        T: Record "E464 T";
        RR: RecordRef;
    begin
        RR.GetTable(T);
        if T.Get(RR) then;
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // sol review5's Root: dependency `D.F` runs `T.Get(RR)`, whose table procedure writes.
    procedure ViaDepMaybeWrite()
    var
        D: Codeunit "E464 Dep";
    begin
        D.F();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // Unrelated: a plain call that makes `E464 DepT.Get` a loaded row.
    procedure LoadsGet()
    var
        T: Record "E464 DepT";
        RR: RecordRef;
    begin
        T.LoadGet(RR);
    end;

    // The workspace twin: the same `Maybe` method call in workspace code.
    procedure ViaMaybeWriteWs()
    var
        T: Record "E464 T2";
        RR: RecordRef;
    begin
        RR.GetTable(T);
        if T.Get(RR) then;
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // sol review6: a workspace wrapper. `WrapHelper` reaches `E464 T2.Get` (it writes
    // `E464 Log2`) through a `Maybe` method edge; `ViaWsWrapper` calls it, then a checked run.
    procedure ViaWsWrapper()
    begin
        WrapHelper();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure WrapHelper()
    var
        D: Codeunit "E464 Dep";
        T: Record "E464 T2";
        RR: RecordRef;
    begin
        D.Builtins();
        RR.GetTable(T);
        if T.Get(RR) then;
    end;

    // sol review10: an IsolatedStorage write in dependency code, then a checked run.
    procedure ViaDepStore()
    var
        D: Codeunit "E464 Dep";
    begin
        D.SaveStore();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // The workspace forms: an IsolatedStorage write or delete right before the run.
    procedure WsStore()
    begin
        IsolatedStorage.Set('k', 'v', DataScope::Module);
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure WsStoreDelete()
    begin
        IsolatedStorage.Delete('k', DataScope::Module);
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // The control: `Session.LogMessage` opens no write transaction (measured).
    procedure WsLogMessage()
    begin
        Session.LogMessage('E464', 'm', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::ExtensionPublisher, 'k', 'v');
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // A Media import in dependency code, then a checked run.
    procedure ViaDepMedia()
    var
        D: Codeunit "E464 Dep";
    begin
        D.ImportPic();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // The workspace forms: each Media / MediaSet import right before the run.
    procedure WsMediaImport()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'x');
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure WsMediaImportFile()
    var
        R: Record "E464 Pics";
    begin
        R.Pic.ImportFile('f.png', 'x');
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure WsMediaSetImport()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pics.ImportStream(IS, 'x');
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure WsMediaSetImportFile()
    var
        R: Record "E464 Pics";
    begin
        R.Pics.ImportFile('f.png', 'x');
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // The control: reading a Media value opens no write transaction.
    procedure WsMediaHasValue()
    var
        R: Record "E464 Pics";
    begin
        if R.Pic.HasValue() then;
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // Dependency code that may open a write transaction, then a checked run:
    // `MediaSet.Insert` / `Remove` (not modelled as a write) and `LockTable` (modelled);
    // `ViaDepReadRows` (`FindSet(false)`) is the control.
    procedure ViaDepReadRows()
    var
        D: Codeunit "E464 Dep";
    begin
        D.ReadRows();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepLockTable()
    var
        D: Codeunit "E464 Dep";
    begin
        D.LockTableRows();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // sol review15: dependency record calls on a call's result, then a checked run.
    procedure ViaDepTakeLocks()
    var
        D: Codeunit "E464 Dep";
    begin
        D.TakeLocks();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepTakeLocksVar()
    var
        D: Codeunit "E464 Dep";
    begin
        D.TakeLocksVar(false);
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepResultLockTable()
    var
        D: Codeunit "E464 Dep";
    begin
        D.ResultLockTable();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepResultReads()
    var
        D: Codeunit "E464 Dep";
    begin
        D.ResultReads();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepDirectFindSetTrue()
    var
        D: Codeunit "E464 Dep";
    begin
        D.DirectFindSetTrue();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepUpdLock()
    var
        D: Codeunit "E464 Dep";
    begin
        D.UpdLockIsolation();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepUpdLockByName()
    var
        D: Codeunit "E464 Dep";
    begin
        D.UpdLockByName();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepCommitted()
    var
        D: Codeunit "E464 Dep";
    begin
        D.CommittedIsolation();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepNotConsistent()
    var
        D: Codeunit "E464 Dep";
    begin
        D.NotConsistent();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // The workspace forms (ENG-61's: master is silent for both).
    procedure WsDirectFindSetTrue()
    var
        R: Record "E464 Log2";
    begin
        if R.FindSet(true) then;
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure WsResultFindSetTrue()
    begin
        if WsGetRow().FindSet(true) then;
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    local procedure WsGetRow(): Record "E464 Log2"
    var
        R: Record "E464 Log2";
    begin
        exit(R);
    end;

    procedure ViaDepMediaSetInsert()
    var
        D: Codeunit "E464 Dep";
    begin
        D.MediaSetInsert();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepMediaSetRemove()
    var
        D: Codeunit "E464 Dep";
    begin
        D.MediaSetRemove();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // sol review11: a `DataTransfer` bulk update in dependency code (unknown code), and
    // dependency builtins with no AL code and no database (the clean control).
    procedure ViaDepCopyFields()
    var
        D: Codeunit "E464 Dep";
    begin
        D.CopyRowFields();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepPureWork()
    var
        D: Codeunit "E464 Dep";
    begin
        D.PureWork();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // sol review12: the platform raises `UI Helper Triggers.CaptionClassTranslate`.
    procedure ViaDepCaptionClass()
    var
        D: Codeunit "E464 Dep";
    begin
        D.TranslateCaption();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    // sol review13: in a test run, `Confirm` runs a `[ConfirmHandler]` and
    // `HttpClient.Send` an `[HttpClientHandler]` (AL that may write).
    procedure ViaDepConfirm()
    var
        D: Codeunit "E464 Dep";
    begin
        D.AskFirst();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaDepHttpSend()
    var
        D: Codeunit "E464 Dep";
    begin
        D.SendRequest();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;
}

table 50985 "E464 Pics"
{
    fields
    {
        field(1; Id; Integer) { }
        field(2; Pic; Media) { }
        field(3; Pics; MediaSet) { }
    }
    keys
    {
        key(PK; Id) { }
    }
}

table 50983 "E464 T2"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { }
    }

    procedure Get(X: RecordRef): Boolean
    var
        Log: Record "E464 Log2";
    begin
        Log.Insert();
    end;
}

table 50984 "E464 Log2"
{
    fields
    {
        field(1; Id; Integer) { }
    }
    keys
    {
        key(PK; Id) { }
    }
}

table 50982 "E464 T"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    keys
    {
        key(PK; "No.") { }
    }

    // `T.Get(RR)` may run this or the platform's `Get` (a `Maybe` method edge, as
    // `cli_table_procedure_overload`'s `BothGet`); this runs unknown code.
    procedure Get(X: RecordRef): Boolean
    var
        Id: Integer;
    begin
        Codeunit.Run(Id);
    end;
}
"#;

/// ENG-464: a workspace with `E464_WS`, `E464_DEP` as a source dependency, and the
/// symbol-only app `E464 Sym` both depend on (its routine `Listed` is a row with no body).
fn e464_workspace() -> tempfile::TempDir {
    e464_workspace_with(("", ""), "", "", "")
}

/// The ENG-464 workspace plus one spoof ([`E464_SPOOF_LOCAL`] and the others): its dependency
/// source, its workspace callers, and its symbols (`codeunits`, `tables`: JSON objects, each
/// with a leading comma, after the plain ones; `table_exts`: the `TableExtensions` entries).
fn e464_workspace_with(
    (dep_extra, ws_extra): (&str, &str),
    codeunits: &str,
    tables: &str,
    table_exts: &str,
) -> tempfile::TempDir {
    let guid = "46400000-0000-4000-8000-000000000001";
    let sym = "46400000-0000-4000-8000-000000000002";
    let t = tempfile::tempdir().unwrap();
    crate::symbol_app::write_symbol_app(
        &t.path().join(".alpackages/t_E464 Sym_1.0.0.0.app"),
        sym,
        "E464 Sym",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"15.0","AppId":"{sym}","Name":"E464 Sym","Publisher":"t","Version":"1.0.0.0","Codeunits":[{{"Id":70990,"Name":"E464 Sym Cu","Methods":[{{"Name":"Listed","Parameters":[]}}]}}]}}"#
        ),
    );
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"e24e24e0-0000-4000-8000-0000000000ac","name":"E464","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}],"dependencies":[{{"id":"{guid}","name":"E464 Dep","publisher":"t","version":"1.0.0.0"}},{{"id":"{sym}","name":"E464 Sym","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), E464_WS).unwrap();
    if !ws_extra.is_empty() {
        std::fs::write(t.path().join("src/spoof.al"), ws_extra).unwrap();
    }
    let symbols = format!(
        r#"{{"RuntimeVersion":"15.0","Codeunits":[{{"Id":70980,"Name":"E464 Dep","Methods":[{{"Name":"Builtins","Parameters":[]}},{{"Name":"D1","Parameters":[]}},{{"Name":"RunsChecked","Parameters":[]}},{{"Name":"CallsSymbolOnly","Parameters":[]}},{{"Name":"F","Parameters":[]}},{{"Name":"SaveStore","Parameters":[]}},{{"Name":"ImportPic","Parameters":[]}},{{"Name":"ReadRows","Parameters":[]}},{{"Name":"LockTableRows","Parameters":[]}},{{"Name":"MediaSetInsert","Parameters":[]}},{{"Name":"MediaSetRemove","Parameters":[]}},{{"Name":"CopyRowFields","Parameters":[]}},{{"Name":"PureWork","Parameters":[]}},{{"Name":"TranslateCaption","Parameters":[],"ReturnTypeDefinition":{{"Name":"Text"}}}},{{"Name":"AskFirst","Parameters":[],"ReturnTypeDefinition":{{"Name":"Boolean"}}}},{{"Name":"SendRequest","Parameters":[],"ReturnTypeDefinition":{{"Name":"Boolean"}}}},{{"Name":"TakeLocks","Parameters":[]}},{{"Name":"TakeLocksVar","Parameters":[{{"Name":"ForUpdate","TypeDefinition":{{"Name":"Boolean"}}}}]}},{{"Name":"ResultLockTable","Parameters":[]}},{{"Name":"ResultReads","Parameters":[]}},{{"Name":"DirectFindSetTrue","Parameters":[]}},{{"Name":"UpdLockIsolation","Parameters":[]}},{{"Name":"UpdLockByName","Parameters":[]}},{{"Name":"CommittedIsolation","Parameters":[]}},{{"Name":"NotConsistent","Parameters":[]}}]}}{codeunits}],"TableExtensions":[{table_exts}],"Tables":[{{"Id":70985,"Name":"E464 DepPics","Fields":[{{"Id":1,"Name":"Id","TypeDefinition":{{"Name":"Integer"}}}},{{"Id":2,"Name":"Pic","TypeDefinition":{{"Name":"Media"}}}},{{"Id":3,"Name":"Pics","TypeDefinition":{{"Name":"MediaSet"}}}}]}},{{"Id":70983,"Name":"E464 DepT","Fields":[{{"Id":1,"Name":"No.","TypeDefinition":{{"Name":"Code"}}}}],"Methods":[{{"Name":"Get","Parameters":[{{"Name":"X","TypeDefinition":{{"Name":"RecordRef"}}}}],"ReturnTypeDefinition":{{"Name":"Boolean"}}}},{{"Name":"LoadGet","Parameters":[{{"Name":"X","TypeDefinition":{{"Name":"RecordRef"}}}}]}}]}},{{"Id":70984,"Name":"E464 DepLog","Fields":[{{"Id":1,"Name":"Id","TypeDefinition":{{"Name":"Integer"}}}}]}}{tables}],"AppId":"{guid}","Name":"E464 Dep","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/t_E464 Dep_1.0.0.0.app"),
        guid,
        "E464 Dep",
        "1.0.0.0",
        &symbols,
        &[("src/Dep.al", E464_DEP), ("src/Spoof.al", dep_extra)],
        &format!(
            r#"<Dependencies><Dependency Id="{sym}" Name="E464 Sym" Publisher="t" MinVersion="1.0.0.0" /></Dependencies>"#
        ),
    );
    t
}

/// The d50 findings of the ENG-464 workspace: (routine, root cause).
fn e464_d50(t: &tempfile::TempDir) -> Vec<(String, String)> {
    let v = run_json(
        t.path(),
        &[
            "analyze",
            "--detector",
            D50,
            "--deterministic",
            "--scope",
            "all",
        ],
    );
    v["payload"]["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .map(|f| {
            (
                f["primaryLocation"]["routineName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                f["rootCause"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Whether `prove throws-error` on `E464 Ops::<routine>` says a checked run there may meet a
/// pending write (the snapshot trap search, `LiteralReach`).
fn e464_run_may_meet_a_write(t: &tempfile::TempDir, routine: &str) -> bool {
    e464_run_may_meet_a_write_in(t, "E464 Ops", routine)
}

/// [`e464_run_may_meet_a_write`] for a routine of codeunit `object`.
fn e464_run_may_meet_a_write_in(t: &tempfile::TempDir, object: &str, routine: &str) -> bool {
    let p = run_json(
        t.path(),
        &["prove", &format!("{object}::{routine}"), "throws-error"],
    );
    let r = &p["payload"]["result"];
    assert!(r["answer"].is_string(), "{routine}: {p}");
    // An answer with no evidence carries no `evidence` key.
    r["evidence"].as_array().into_iter().flatten().any(|e| {
        e["trap"]["kind"] == "checked-run-pending-write"
            && e["trap"]["verdict"] == "escapes-if-write-pending"
    })
}

/// `routine`'s d50 finding names unknown code behind its call `D.<callee>`.
fn assert_unknown_behind(fs: &[(String, String)], routine: &str, callee: &str) {
    let d = cause(fs, routine).unwrap_or_else(|| panic!("{routine}: no finding in {fs:?}"));
    assert!(
        d.contains(&format!("unknown code behind D.{callee}")),
        "{routine}: {d}"
    );
}

/// ENG-464 (the transaction spans, d50): cross-app, a call into dependency code is unknown
/// code only when the dependency's cone reaches some, read from one edge set. Breaks and
/// their outcomes: /work/.al-sem/engine-notes/eng464/red-proofs.md.
/// - `ViaBuiltins`: the cone is platform methods; nothing pending, no finding. Master gave
///   one (every call site in dependency code counted as unknown code).
/// - `ViaDepUnknown`: unknown code two dependency calls down still counts.
#[test]
fn dependency_calls_are_unknown_code_only_when_their_cone_reaches_some() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    assert!(cause(&fs, "ViaBuiltins").is_none(), "{fs:?}");
    assert_unknown_behind(&fs, "ViaDepUnknown", "D1");
}

/// ENG-464 (ENG-466 folded in): a call into a symbol-only routine (a row with no body) is
/// unknown code, from the workspace (`DirectSym`: "unknown code behind S.Listed", which master
/// missed too) and from dependency code (`ViaDepSymbolOnly`: "unknown code behind
/// D.CallsSymbolOnly"). Break: seed only callees with no row -> both lose their finding.
#[test]
fn a_call_into_a_routine_with_no_body_is_unknown_code() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    let d = cause(&fs, "DirectSym").unwrap_or_else(|| panic!("DirectSym: no finding in {fs:?}"));
    assert!(d.contains("unknown code behind S.Listed"), "{d}");
    assert_unknown_behind(&fs, "ViaDepSymbolOnly", "CallsSymbolOnly");
}

/// ENG-464 review (F3): in dependency code, unknown code reached only through a checked
/// `Codeunit.Run` ends with the run: `ViaDepCheckedRun` has no finding. Its control,
/// `ViaDepUnknown`, reaches the same kind of unknown code without the run.
#[test]
fn a_dependency_checked_run_ends_the_unknown_code_behind_it() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    assert!(cause(&fs, "ViaDepCheckedRun").is_none(), "{fs:?}");
    assert_unknown_behind(&fs, "ViaDepUnknown", "D1");
}

/// ENG-464 review (F2): the snapshot trap search (`prove throws-error`, `LiteralReach`) reads
/// platform calls in dependency code as platform calls: `ViaBuiltins`'s checked run meets no
/// pending write; `ViaDepUnknown`'s still may.
#[test]
fn the_snapshot_trap_search_reads_dependency_platform_calls() {
    let t = e464_workspace();
    assert!(!e464_run_may_meet_a_write(&t, "ViaBuiltins"));
    assert!(e464_run_may_meet_a_write(&t, "ViaDepUnknown"));
}

/// ENG-464 (Fable r3, N2): the trap search reads a call into a routine with no body as unknown
/// code too, as d50 does: from the workspace (`DirectSym`) and from dependency code
/// (`ViaDepSymbolOnly`). Break: seed only callees with no row in `build_pending_writes`.
#[test]
fn the_snapshot_trap_search_reads_a_routine_with_no_body_as_unknown_code() {
    let t = e464_workspace();
    assert!(e464_run_may_meet_a_write(&t, "DirectSym"));
    assert!(e464_run_may_meet_a_write(&t, "ViaDepSymbolOnly"));
}

/// ENG-464 (final round, the union): `T.Get(RR)` may run the table's own `Get`, which runs
/// unknown code (a `Maybe` method edge, which the typed graph has no edge for). d50 follows it
/// (its precondition here). The trap search cannot follow it, so it keeps master's own test: a
/// site with no typed edge is unknown code, and the later checked run may meet a pending write,
/// never ruled caught (ENG-468 keeps the coarse label). Break: drop the typed-edge arm of
/// `LiteralReach::unknown_site` (only the shared classification, which calls the site known).
#[test]
fn the_trap_search_keeps_a_site_with_no_typed_edge_unknown() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    let d =
        cause(&fs, "ViaMaybeGet").unwrap_or_else(|| panic!("ViaMaybeGet: no finding in {fs:?}"));
    assert!(d.contains("unknown code behind T.Get"), "precondition: {d}");
    assert!(e464_run_may_meet_a_write(&t, "ViaMaybeGet"));
}

/// ENG-464 (sol review5, the owner's guard): in DEPENDENCY code, a call whose targeted edges
/// include one the typed cone drops (`D.F`'s `T.Get(RR)`: a `Maybe` method edge into a table
/// procedure that writes `E464 DepLog`) is unknown code, as master read it: no cone carries
/// that write, so without the guard d50 ruled the run "no write pending". The trap search
/// agrees. Break: drop the guard's arm in `unknown_code_sites` -> `ViaDepMaybeWrite` loses its
/// finding.
///
/// The workspace twin (`ViaMaybeWriteWs`, the same call in workspace code, right before the
/// run) keeps master's reading: the workspace's combined graph follows the `Maybe` edge, so d50
/// names the table procedure's write itself (`E464 Log2`), with no unknown-code label (the
/// narrowest guard: the workspace site is not unknown code; only its row seeds its callers,
/// see the wrapper row). The trap search keeps the run pending (its typed-edge test).
#[test]
fn a_dependency_call_the_typed_cone_drops_is_unknown_code() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    assert_unknown_behind(&fs, "ViaDepMaybeWrite", "F");
    assert!(e464_run_may_meet_a_write(&t, "ViaDepMaybeWrite"));
    let ws = cause(&fs, "ViaMaybeWriteWs")
        .unwrap_or_else(|| panic!("ViaMaybeWriteWs: no finding in {fs:?}"));
    assert!(
        ws.contains("may be pending (E464 Log2)") && !ws.contains("unknown code"),
        "{ws}"
    );
    assert!(e464_run_may_meet_a_write(&t, "ViaMaybeWriteWs"));
}

/// ENG-464 (sol review10): an IsolatedStorage write leaves a write pending (measured on BC
/// 28.4, `tests/bc-probes/eng232-p1` Wtx06 / Run07: the checked run after it fails), for d50
/// and the trap search alike, from workspace code (`WsStore`, `WsStoreDelete`) and dependency
/// code (`ViaDepStore`). Before: master (36f9dfe7e) said nothing for the workspace forms and
/// flagged `ViaDepStore` only as "unknown code behind D.SaveStore" (every dependency call site
/// was unknown code); this change before the fix said nothing for all three. The control
/// `WsLogMessage` stays clean (`Session.LogMessage` opens no write transaction: Wtx07 / Run08).
/// Breaks: `store_op_may_leave_write_pending` returns false -> `ViaDepStore` has no finding;
/// drop the trap search's IsolatedStorage seeds (`build_pending_writes`) -> its trap row fails.
#[test]
fn an_isolated_storage_write_is_a_pending_write() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    for r in ["ViaDepStore", "WsStore", "WsStoreDelete"] {
        let d = cause(&fs, r).unwrap_or_else(|| panic!("{r}: no finding in {fs:?}"));
        assert!(d.contains("(an IsolatedStorage write)"), "{r}: {d}");
        assert!(e464_run_may_meet_a_write(&t, r), "{r}: the trap search");
    }
    assert!(cause(&fs, "WsLogMessage").is_none(), "{fs:?}");
    assert!(!e464_run_may_meet_a_write(&t, "WsLogMessage"));
}

/// ENG-464 (sol review10): a `Media` / `MediaSet` import inserts into the Tenant Media table
/// (2000000184), so it leaves a write pending (measured on BC 28.4, `tests/bc-probes/eng232-p1`
/// Wtx08 / Run12: the checked run after `Media.ImportStream` fails), for d50 and the trap search
/// alike, from dependency code (`ViaDepMedia`) and workspace code (`ImportStream` and `ImportFile`
/// on a Media and a MediaSet field). Before: master (36f9dfe7e) said nothing for the workspace
/// forms and flagged `ViaDepMedia` only as "unknown code behind D.ImportPic"; this change before
/// the fix said nothing for all five. The control `WsMediaHasValue` stays clean.
/// Breaks: `builtin_imports_media` returns false -> `ViaDepMedia` has no finding; insert the
/// operation's own id in the trap search's write sites (not its call site's) -> `WsMediaImport`'s
/// trap row fails.
/// The import has no "ok" Boolean of its own (it returns a Guid or nothing and writes a fresh
/// media id), so a bare import statement, `D.ImportPic`'s included, raises no G20 implicit
/// error: CDO's System Application `Email Account Impl.ImportLogo` gained a false
/// `ERROR_IMPLICIT` through it. Break: `media_import_operation` copies the call site's
/// `in_statement_position` -> each routine's `throws-error` evidence holds an `ERROR_IMPLICIT`
/// at the import.
#[test]
fn a_media_import_is_a_pending_write() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    for r in [
        "ViaDepMedia",
        "WsMediaImport",
        "WsMediaImportFile",
        "WsMediaSetImport",
        "WsMediaSetImportFile",
    ] {
        let d = cause(&fs, r).unwrap_or_else(|| panic!("{r}: no finding in {fs:?}"));
        assert!(d.contains("/table/2000000184)"), "{r}: {d}");
        assert!(e464_run_may_meet_a_write(&t, r), "{r}: the trap search");
        let p = run_json(
            t.path(),
            &["prove", &format!("E464 Ops::{r}"), "throws-error"],
        );
        let at_import: Vec<&serde_json::Value> = p["payload"]["result"]["evidence"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| {
                e["type"] == "ERROR_IMPLICIT"
                    && e["evidence"]["excerpt"]
                        .as_str()
                        .is_some_and(|x| x.contains("Import"))
            })
            .collect();
        assert!(
            at_import.is_empty(),
            "{r}: an implicit error at the import: {at_import:?}"
        );
    }
    assert!(cause(&fs, "WsMediaHasValue").is_none(), "{fs:?}");
    assert!(!e464_run_may_meet_a_write(&t, "WsMediaHasValue"));
}

/// ENG-464 (the orchestrator's rule, 2026-12-07; sol review11): in dependency code, a builtin
/// whose write-transaction class is not known (`member_catalog::builtin_write_txn_class`:
/// `Unmodelled`, or no class) stays unknown code, as master read it. `MediaSet.Insert` /
/// `Remove` (the Tenant Media Set) and sol's `DataTransfer.CopyFields` (a bulk update): master
/// gave "unknown code behind D.…" (every dependency call was unknown code); this change before
/// the fix said nothing. `LockTable` is modelled (a LockTable, on master and here alike);
/// `FindSet(false)` and `PureWork` (`Format`, `CopyStr`, `StrSubstNo`, `TextBuilder`,
/// `JsonObject`, `LowerCase`: no AL code and no database) are the clean controls.
/// sol review12: a bare `CaptionClassTranslate` makes the platform raise
/// `UI Helper Triggers.CaptionClassTranslate`, whose subscribers run AL that may write, so
/// `ViaDepCaptionClass` is unknown code too, as on master. sol review13: in a test run a bare
/// `Confirm` runs a `[ConfirmHandler]` and `HttpClient.Send` an `[HttpClientHandler]`
/// (`member_catalog::TEST_HANDLERS`), so `ViaDepConfirm` / `ViaDepHttpSend` are unknown code.
/// Breaks: `builtin_may_open_unmodelled_write_txn` returns false -> `ViaDepMediaSetInsert` has
/// no finding; `DataTransfer` classed `NoAlCodeNoDatabase` -> `ViaDepCopyFields` has none;
/// `captionclasstranslate` classed `NoAlCodeNoDatabase` -> `ViaDepCaptionClass` has none;
/// `TEST_HANDLERS` read by no classification -> `ViaDepConfirm` has none.
#[test]
fn a_dependency_builtin_with_an_unmodelled_write_transaction_is_unknown_code() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    assert_unknown_behind(&fs, "ViaDepMediaSetInsert", "MediaSetInsert");
    assert_unknown_behind(&fs, "ViaDepMediaSetRemove", "MediaSetRemove");
    assert_unknown_behind(&fs, "ViaDepCopyFields", "CopyRowFields");
    assert_unknown_behind(&fs, "ViaDepCaptionClass", "TranslateCaption");
    assert_unknown_behind(&fs, "ViaDepConfirm", "AskFirst");
    assert_unknown_behind(&fs, "ViaDepHttpSend", "SendRequest");
    let d = cause(&fs, "ViaDepLockTable").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(d.contains("(a LockTable)"), "{d}");
    for r in [
        "ViaDepMediaSetInsert",
        "ViaDepMediaSetRemove",
        "ViaDepCopyFields",
        "ViaDepCaptionClass",
        "ViaDepConfirm",
        "ViaDepHttpSend",
        "ViaDepLockTable",
    ] {
        assert!(e464_run_may_meet_a_write(&t, r), "{r}: the trap search");
    }
    for r in ["ViaDepReadRows", "ViaDepPureWork"] {
        assert!(cause(&fs, r).is_none(), "{r}: {fs:?}");
        assert!(!e464_run_may_meet_a_write(&t, r), "{r}: the trap search");
    }
}

/// ENG-464 (sol review6): a WORKSPACE wrapper. `ViaWsWrapper` calls `WrapHelper`, whose
/// `T.Get(RR)` may run `E464 T2.Get` (it writes `E464 Log2`) through a `Maybe` method edge the
/// typed cone drops, so `WrapHelper`'s cone, which the pending effects read at Root's call,
/// lacks the write. Master warned here only through the false dependency flag on `D.Builtins`.
/// The run must still meet a pending write: "unknown code behind WrapHelper" (`WrapHelper` is a
/// cone gap, `UnknownFacts::cone_gaps`). Break: seed no cone gap -> no finding.
#[test]
fn a_workspace_wrapper_over_a_dropped_edge_keeps_its_pending_write() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    let d =
        cause(&fs, "ViaWsWrapper").unwrap_or_else(|| panic!("ViaWsWrapper: no finding in {fs:?}"));
    assert!(d.contains("unknown code behind WrapHelper"), "{d}");
}

/// ENG-464 (sol review15): a dependency `Record` call that opens a write transaction by its
/// arguments, on a call's result or a record variable (measured on BC 28.4,
/// `tests/bc-probes/eng232-p1`: `FindSet(true)` Wtx02 / Run03; `ReadIsolation(UpdLock)` Wtx12 /
/// Run14), stays unknown code, as master read every dependency call site:
/// `record_ops::record_call_may_open_unmodelled_write_txn`. `GetRow().FindSet(true)`,
/// `GetRow().FindSet(ForUpdate)` (no literal) and `R.ReadIsolation(IsolationLevel::UpdLock)`:
/// this change before the fix said nothing (each a `Record` builtin read as a read or no
/// access). ENG-480: `R.Consistent(false)` is modelled on its own now (a consistency mark the
/// routine leaves open), so `ViaDepNotConsistent` names the mark, not unknown code. `GetRow().LockTable()` is a modelled lock (a record operation
/// minted on the call's result): d50 named it, and the trap search now reads it too (it had
/// no operation site). Clean: `FindSet(false)`, `FindSet()`, `FindFirst` on a call's result.
/// Direct `R.FindSet(true)` (a record operation, no call site) and both workspace forms are
/// silent here and on master: ENG-61's.
/// Any level set by `ReadIsolation` is unknown code, `R.ReadIsolation(ReadCommitted)` with a
/// variable `ReadCommitted` holding `UpdLock` (`ViaDepUpdLockByName`, sol review16) and the
/// platform's own `IsolationLevel::ReadCommitted` (`ViaDepCommitted`) alike: a level label can
/// name a declaration of the program (sol reviews 17-19, rows of
/// [`a_read_isolation_level_in_dependency_code_is_unknown_code_whatever_it_names`]), and the
/// precision returns with ENG-493.
/// Breaks: `record_call_may_open_unmodelled_write_txn` returns false -> `ViaDepTakeLocks` has
/// no finding; drop the trap search's `LockTable` record-operation seeds ->
/// `ViaDepResultLockTable`'s trap row fails; count a level spelled `ReadCommitted` as safe ->
/// `ViaDepCommitted` has no finding.
#[test]
fn a_dependency_record_call_that_takes_locks_by_its_arguments_is_unknown_code() {
    let t = e464_workspace();
    let fs = e464_d50(&t);
    assert_unknown_behind(&fs, "ViaDepTakeLocks", "TakeLocks");
    assert_unknown_behind(&fs, "ViaDepTakeLocksVar", "TakeLocksVar");
    assert_unknown_behind(&fs, "ViaDepUpdLock", "UpdLockIsolation");
    assert_unknown_behind(&fs, "ViaDepUpdLockByName", "UpdLockByName");
    assert_unknown_behind(&fs, "ViaDepCommitted", "CommittedIsolation");
    let d = cause(&fs, "ViaDepNotConsistent").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(
        d.contains("(a table marked inconsistent by Consistent(false))"),
        "{d}"
    );
    let d = cause(&fs, "ViaDepResultLockTable").unwrap_or_else(|| panic!("{fs:?}"));
    assert!(d.contains("(a LockTable)"), "{d}");
    for r in [
        "ViaDepTakeLocks",
        "ViaDepTakeLocksVar",
        "ViaDepUpdLock",
        "ViaDepUpdLockByName",
        "ViaDepCommitted",
        "ViaDepNotConsistent",
        "ViaDepResultLockTable",
    ] {
        assert!(e464_run_may_meet_a_write(&t, r), "{r}: the trap search");
    }
    let r = "ViaDepResultReads";
    assert!(cause(&fs, r).is_none(), "{r}: {fs:?}");
    assert!(!e464_run_may_meet_a_write(&t, r), "{r}: the trap search");
    // ENG-61's: silent here and on master.
    for r in [
        "ViaDepDirectFindSetTrue",
        "WsDirectFindSetTrue",
        "WsResultFindSetTrue",
    ] {
        assert!(cause(&fs, r).is_none(), "{r}: {fs:?}");
    }
}

/// ENG-464 (sol reviews 17-19): in dependency code, a `ReadIsolation` that sets a level is
/// unknown code whatever the level names: `IsolationLevel::ReadCommitted` can name a
/// declaration of the program, and the model has no one scope source to tell (ENG-493). The
/// spoofs, one workspace each, are unknown code in d50 and the trap search:
/// - a local Option `"IsolationLevel"` (`ViaDepUpdLockByOption`);
/// - a named return value `"IsolationLevel": Option` (`ViaDepUpdLockByReturn`, review19);
/// - an implicit-`Rec` Option field (`ViaDepLevelByField`);
/// - a base table's `protected var`, read from a table extension (`ViaDepProtectedLevel`,
///   review18);
/// - an enum object named `IsolationLevel` in the workspace (`ViaDepCommitted`).
///
/// The break is the platform level's row in
/// [`a_dependency_record_call_that_takes_locks_by_its_arguments_is_unknown_code`].
#[test]
fn a_read_isolation_level_in_dependency_code_is_unknown_code_whatever_it_names() {
    let base = r#",{"Id":70988,"Name":"E464 DepBase","Fields":[{"Id":1,"Name":"Id","TypeDefinition":{"Name":"Integer"}}],"Variables":[{"Name":"IsolationLevel","TypeDefinition":{"Name":"Option"},"Protected":true}]}"#;
    let ext = r#"{"Id":70989,"Name":"E464 DepBaseExt","TargetObject":"E464 DepBase","Methods":[{"Name":"ProtectedLevel","Parameters":[]}]}"#;
    let levels = r#",{"Id":70986,"Name":"E464 DepLevels","Fields":[{"Id":1,"Name":"Id","TypeDefinition":{"Name":"Integer"}},{"Id":2,"Name":"IsolationLevel","TypeDefinition":{"Name":"Option"}}],"Methods":[{"Name":"LevelByField","Parameters":[]}]}"#;
    let spoof_cu = r#",{"Id":70987,"Name":"E464 DepSpoof","Methods":[{"Name":"UpdLockByOption","Parameters":[]}]}"#;
    let spoof_ret = r#",{"Id":70991,"Name":"E464 DepSpoofRet","Methods":[{"Name":"UpdLockByReturn","Parameters":[],"ReturnTypeDefinition":{"Name":"Option"}}]}"#;
    let rows: [(&str, tempfile::TempDir, &str); 4] = [
        (
            "ViaDepUpdLockByReturn",
            e464_workspace_with(E464_SPOOF_RETURN, spoof_ret, "", ""),
            "unknown code behind D.UpdLockByReturn",
        ),
        (
            "ViaDepProtectedLevel",
            e464_workspace_with(E464_SPOOF_PROTECTED, "", base, ext),
            "unknown code behind B.ProtectedLevel",
        ),
        (
            "ViaDepUpdLockByOption",
            e464_workspace_with(E464_SPOOF_LOCAL, spoof_cu, "", ""),
            "unknown code behind D.UpdLockByOption",
        ),
        (
            "ViaDepLevelByField",
            e464_workspace_with(E464_SPOOF_FIELD, "", levels, ""),
            "unknown code behind L.LevelByField",
        ),
    ];
    for (caller, t, want) in &rows {
        let fs = e464_d50(t);
        let d = cause(&fs, caller).unwrap_or_else(|| panic!("{caller}: {fs:?}"));
        assert!(d.contains(want), "{caller}: {d}");
        assert!(
            e464_run_may_meet_a_write_in(t, "E464 Spoof Callers", caller),
            "{caller}: the trap search"
        );
    }
    let t = e464_workspace();
    std::fs::write(
        t.path().join("src/iso.al"),
        "enum 50999 IsolationLevel\n{\n    value(0; ReadCommitted) { }\n}\n",
    )
    .unwrap();
    let fs = e464_d50(&t);
    assert_unknown_behind(&fs, "ViaDepCommitted", "CommittedIsolation");
}

/// ENG-492: a dependency table's record calls, each written bare (implicit Rec) and as
/// `Rec.<call>`, one procedure per form, each called from the workspace before a checked run.
const E492_ROWS: (&str, &str) = (
    r#"table 70992 "E492 DepRows"
{
    fields
    {
        field(1; Id; Integer) { }
    }
    keys
    {
        key(PK; Id) { }
    }

    procedure BareGetter()
    var
        Level: IsolationLevel;
    begin
        Level := ReadIsolation();
    end;

    procedure RecGetter()
    var
        Level: IsolationLevel;
    begin
        Level := Rec.ReadIsolation();
    end;

    procedure BareConsistent()
    begin
        Consistent(true);
    end;

    procedure RecConsistent()
    begin
        Rec.Consistent(true);
    end;

    procedure BareCommitted()
    begin
        ReadIsolation(IsolationLevel::ReadCommitted);
    end;

    procedure RecCommitted()
    begin
        Rec.ReadIsolation(IsolationLevel::ReadCommitted);
    end;

    procedure BareUpdLock()
    begin
        ReadIsolation(IsolationLevel::UpdLock);
    end;

    procedure RecUpdLock()
    begin
        Rec.ReadIsolation(IsolationLevel::UpdLock);
    end;

    procedure BareFindSetTrue()
    begin
        if FindSet(true) then;
    end;

    procedure RecFindSetTrue()
    begin
        if Rec.FindSet(true) then;
    end;

    procedure BareLockTable()
    begin
        LockTable();
    end;

    procedure RecLockTable()
    begin
        Rec.LockTable();
    end;
}
"#,
    r#"codeunit 50990 "E492 Callers"
{
    procedure ViaBareGetter()
    var
        L: Record "E492 DepRows";
    begin
        L.BareGetter();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaRecGetter()
    var
        L: Record "E492 DepRows";
    begin
        L.RecGetter();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaBareConsistent()
    var
        L: Record "E492 DepRows";
    begin
        L.BareConsistent();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaRecConsistent()
    var
        L: Record "E492 DepRows";
    begin
        L.RecConsistent();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaBareCommitted()
    var
        L: Record "E492 DepRows";
    begin
        L.BareCommitted();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaRecCommitted()
    var
        L: Record "E492 DepRows";
    begin
        L.RecCommitted();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaBareUpdLock()
    var
        L: Record "E492 DepRows";
    begin
        L.BareUpdLock();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaRecUpdLock()
    var
        L: Record "E492 DepRows";
    begin
        L.RecUpdLock();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaBareFindSetTrue()
    var
        L: Record "E492 DepRows";
    begin
        L.BareFindSetTrue();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaRecFindSetTrue()
    var
        L: Record "E492 DepRows";
    begin
        L.RecFindSetTrue();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaBareLockTable()
    var
        L: Record "E492 DepRows";
    begin
        L.BareLockTable();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;

    procedure ViaRecLockTable()
    var
        L: Record "E492 DepRows";
    begin
        L.RecLockTable();
        if Codeunit.Run(Codeunit::"E464 Worker") then;
    end;
}
"#,
);

/// ENG-492: in dependency table code, a bare implicit-`Rec` record call reads exactly as its
/// `Rec.` form, in d50 and the trap search. The bare `ReadIsolation` / `Consistent` bound to
/// a kindless global builtin (`readisolation`), which `builtin_write_txn_class` classed as
/// unmodelled whatever its argument, so the getter and `Consistent(true)` were unknown code
/// beside clean `Rec.` forms. Each pair (`D` the d50 cause, `T` the trap search):
/// - `ReadIsolation()` (getter) and `Consistent(true)`: clean;
/// - `ReadIsolation(ReadCommitted)` and `(UpdLock)`: unknown code (any level, ENG-464 r22);
/// - `FindSet(true)`: silent (ENG-61's, as `ViaDepDirectFindSetTrue`);
/// - `LockTable()`: a pending LockTable.
///
/// Only the getter and `Consistent` rows tell the fix from master in d50 and the trap search:
/// a kindless `readisolation` with a level is unknown code too, and a record operation never
/// reached the resolver. So each routine's resolution is asserted apart (sol r1 P3): its call
/// edges' builtin ids (`Record::readisolation`, none for a record operation) and its record
/// operations (`FindSet`, `LockTable`, none for a call).
#[test]
fn a_bare_record_call_in_dependency_table_code_reads_as_its_rec_form() {
    let rows = r#",{"Id":70992,"Name":"E492 DepRows","Fields":[{"Id":1,"Name":"Id","TypeDefinition":{"Name":"Integer"}}],"Methods":[{"Name":"BareGetter","Parameters":[]},{"Name":"RecGetter","Parameters":[]},{"Name":"BareConsistent","Parameters":[]},{"Name":"RecConsistent","Parameters":[]},{"Name":"BareCommitted","Parameters":[]},{"Name":"RecCommitted","Parameters":[]},{"Name":"BareUpdLock","Parameters":[]},{"Name":"RecUpdLock","Parameters":[]},{"Name":"BareFindSetTrue","Parameters":[]},{"Name":"RecFindSetTrue","Parameters":[]},{"Name":"BareLockTable","Parameters":[]},{"Name":"RecLockTable","Parameters":[]}]}"#;
    let t = e464_workspace_with(E492_ROWS, "", rows, "");
    // The routes: (routine, builtin id of each call edge; `None`: no call edge). The rows are
    // dependency code, so the dependency bodies' resolution, not the workspace report's.
    let ctx = al_sem::program::resolve::full::build_context(t.path()).expect("context");
    let deps = ctx.resolve_dependency_bodies();
    let builtins = |routine: &str| -> Vec<String> {
        deps.edges
            .iter()
            .filter(|ce| ce.edge.from.name_lc.eq_ignore_ascii_case(routine))
            .flat_map(|ce| ce.edge.routes.iter())
            .map(|r| match &r.target {
                al_sem::program::resolve::edge::RouteTarget::Builtin(b) => b.0.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    };
    // The record operations of the cross-app model (`alsem analyze`'s).
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(t.path(), &Default::default());
    let cross = al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .unwrap_or_else(|_| panic!("cross-app model"));
    let ops = |routine: &str| -> Vec<String> {
        let rs: Vec<_> = cross
            .resolved
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == routine)
            .collect();
        assert_eq!(rs.len(), 1, "one routine {routine}");
        rs[0]
            .record_operations
            .iter()
            .map(|o| o.op.to_ascii_lowercase())
            .collect()
    };
    // (call, its builtin id, its record operation): one of the two, in both forms.
    let resolved: [(&str, Option<&str>, Option<&str>); 6] = [
        ("Getter", Some("Record::readisolation"), None),
        ("Consistent", Some("Record::consistent"), None),
        ("Committed", Some("Record::readisolation"), None),
        ("UpdLock", Some("Record::readisolation"), None),
        ("FindSetTrue", None, Some("findset")),
        ("LockTable", None, Some("locktable")),
    ];
    for (call, id, op) in resolved {
        for form in ["Bare", "Rec"] {
            let routine = format!("{form}{call}");
            let want: Vec<String> = id.into_iter().map(str::to_string).collect();
            assert_eq!(builtins(&routine), want, "{routine}: call edges");
            let want: Vec<String> = op.into_iter().map(str::to_string).collect();
            assert_eq!(ops(&routine), want, "{routine}: record operations");
        }
    }
    let fs = e464_d50(&t);
    // (call, d50 cause contains, the trap search meets a write); `None`: no finding.
    let want: [(&str, Option<&str>, bool); 6] = [
        ("Getter", None, false),
        ("Consistent", None, false),
        ("Committed", Some("unknown code behind L."), true),
        ("UpdLock", Some("unknown code behind L."), true),
        ("FindSetTrue", None, false),
        ("LockTable", Some("(a LockTable)"), true),
    ];
    for (call, cause_has, trap) in want {
        for form in ["Bare", "Rec"] {
            let caller = format!("Via{form}{call}");
            let d = cause(&fs, &caller);
            match cause_has {
                None => assert!(d.is_none(), "{caller}: {d:?}"),
                Some(s) => {
                    let d = d.unwrap_or_else(|| panic!("{caller}: no finding in {fs:?}"));
                    assert!(d.contains(s), "{caller}: {d}");
                }
            }
            assert_eq!(
                e464_run_may_meet_a_write_in(&t, "E492 Callers", &caller),
                trap,
                "{caller}: the trap search"
            );
        }
    }
}

const E464_D44_SOURCE: &str = r#"
table 50970 "E464 Pics"
{
    fields
    {
        field(1; Id; Integer) { }
        field(2; Pic; Media) { }
    }
    keys { key(PK; Id) { } }
}
table 50971 "E464 Log"
{
    fields
    {
        field(1; Id; Integer) { }
    }
    keys { key(PK; Id) { } }
}
codeunit 50972 "E464 Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnTwoImports()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnImportAndRead()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnTwoWrites()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnImportAndCount()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnImportAndDeleteAll()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnImportAndMixed()
    begin
    end;
}
codeunit 50974 "E464 Helpers"
{
    procedure Hub()
    begin
        ImportNear();
        InsertFar();
    end;

    local procedure ImportNear()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'h');
    end;

    local procedure InsertFar()
    begin
        InsertTenantMedia();
    end;

    local procedure InsertTenantMedia()
    var
        TM: Record "Tenant Media";
    begin
        TM.Insert();
    end;
}
codeunit 50973 "E464 Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnTwoImports', '', false, false)]
    local procedure ImportA()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'a');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnTwoImports', '', false, false)]
    local procedure ImportB()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'b');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndRead', '', false, false)]
    local procedure ImportC()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'c');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndRead', '', false, false)]
    local procedure ReadMedia()
    var
        TM: Record "Tenant Media";
    begin
        if TM.FindFirst() then;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnTwoWrites', '', false, false)]
    local procedure WriteA()
    var
        L: Record "E464 Log";
    begin
        L.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnTwoWrites', '', false, false)]
    local procedure WriteB()
    var
        L: Record "E464 Log";
    begin
        L.Get(1);
        L.Modify();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndCount', '', false, false)]
    local procedure ImportD()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'd');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndCount', '', false, false)]
    local procedure CountMedia()
    var
        TM: Record "Tenant Media";
    begin
        if TM.Count() > 0 then;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndDeleteAll', '', false, false)]
    local procedure ImportE()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'e');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndDeleteAll', '', false, false)]
    local procedure DeleteAllMedia()
    var
        TM: Record "Tenant Media";
    begin
        TM.DeleteAll();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndMixed', '', false, false)]
    local procedure ImportF()
    var
        R: Record "E464 Pics";
        IS: InStream;
    begin
        R.Pic.ImportStream(IS, 'f');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"E464 Pub", 'OnImportAndMixed', '', false, false)]
    local procedure Mixed()
    var
        H: Codeunit "E464 Helpers";
    begin
        H.Hub();
    end;
}
"#;

/// ENG-464: a Media import's Tenant Media insert takes a key the platform generates fresh
/// (`workspace::op_inserts_fresh_platform_key`), so two such inserts never collide: d44 skips
/// a write/write group made only of them. Everything else still pairs with the import: a
/// reader (a `FindFirst` or `Count` scan sees the new row, and d44's reads carry no op kind
/// to tell a keyed `Get` apart), a `DeleteAll` on Tenant Media, and a subscriber whose cone
/// holds an ordinary Tenant Media insert beside a nearer import (`Mixed` via `Hub`: the
/// merged fact is fresh only when every merged witness is). Two subscribers that insert and
/// modify the same ordinary table stay a finding. Breaks: d44 ignores
/// `TableUse::ordinary` -> `OnTwoImports` has a write/write finding; the cone merge
/// (`reduce_candidates`) stops preferring a non-fresh witness -> `OnImportAndMixed` loses its.
#[test]
fn d44_leaves_out_a_media_imports_fresh_key_insert() {
    let t = tempfile::tempdir().unwrap();
    crate::symbol_app::write_symbol_app(
        &t.path().join(".alpackages/Microsoft_System_1.0.0.0.app"),
        "8874ed3a-0643-4247-9ced-7a7002f7135d",
        "System",
        "1.0.0.0",
        r#"{"RuntimeVersion":"15.0","AppId":"8874ed3a-0643-4247-9ced-7a7002f7135d","Name":"System","Publisher":"Microsoft","Version":"1.0.0.0","Tables":[{"Id":2000000184,"Name":"Tenant Media","Fields":[{"Id":1,"Name":"ID","TypeDefinition":{"Name":"Guid"}}]}]}"#,
    );
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e24e24e0-0000-4000-8000-0000000000ad","name":"E464 D44","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{"from":50000,"to":59999}],"dependencies":[{"id":"8874ed3a-0643-4247-9ced-7a7002f7135d","name":"System","publisher":"Microsoft","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), E464_D44_SOURCE).unwrap();
    let v = run_json(
        t.path(),
        &[
            "analyze",
            "--detector",
            "d44-event-multi-subscriber-overlap",
            "--deterministic",
            "--scope",
            "all",
        ],
    );
    let ids: Vec<&str> = v["payload"]["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .map(|f| f["id"].as_str().unwrap_or_default())
        .collect();
    // `d44/` = write/write, `d44-rw/` = read-after-write; the key holds `/event/<name>|`. Each
    // overlap has a finding at both of its subscribers (ENG-757).
    let on = |family: &str, event: &str| {
        let n = ids
            .iter()
            .filter(|id| {
                id.starts_with(family)
                    && id
                        .to_ascii_lowercase()
                        .contains(&format!("/event/{event}|"))
            })
            .count();
        assert_eq!(n % 2, 0, "{family}{event}: {ids:?}");
        n / 2
    };
    for event in [
        "ontwoimports",
        "onimportandread",
        "onimportandcount",
        "onimportanddeleteall",
    ] {
        let want_ww = usize::from(event == "onimportanddeleteall");
        assert_eq!(on("d44/", event), want_ww, "{event}: {ids:?}");
    }
    assert_eq!(on("d44-rw/", "ontwoimports"), 0, "{ids:?}");
    assert_eq!(on("d44-rw/", "onimportandread"), 1, "{ids:?}");
    assert_eq!(on("d44-rw/", "onimportandcount"), 1, "{ids:?}");
    assert_eq!(on("d44/", "onimportandmixed"), 1, "{ids:?}");
    assert_eq!(on("d44/", "ontwowrites"), 1, "{ids:?}");
}

/// ENG-949: every operation that may open a write transaction, against the two readers of the
/// shared rule: `callers-have-pending-writes` (asks for WRITES: a lock and a consistency mark are
/// `no` on purpose, the lock hint is ENG-41) and d50 (asks whether a checked run is refused).
/// `BC`: what BC 28 did (`tests/bc-probes`; ENG-949 on Linux and Windows, `SetEncrypted` on Linux
/// only), `?` where nobody measured. A row whose answer is
/// wrong today names the card that must change it. No row for `DataTransfer`: BC raises an error
/// outside install and upgrade code, and install code always has a transaction open.
const OPERATIONS: &[(&str, &str, &str, bool)] = &[
    // (statement, BC, callers' answer, d50)
    ("", "no", "no", false),
    ("Two.Insert();", "yes", "yes", true),
    ("Two.Modify();", "yes", "yes", true),
    ("Two.ModifyAll(Amount, 1);", "yes", "yes", true),
    ("Two.Delete();", "yes", "yes", true),
    ("Two.DeleteAll();", "yes", "yes", true),
    ("Two.Truncate();", "yes", "yes", true),
    ("Two.Rename('X');", "yes", "yes", true),
    ("Two.AddLink('u');", "?", "yes", true),
    ("Two.DeleteLinks();", "?", "yes", true),
    ("Two.CopyLinks(Two);", "?", "yes", true),
    ("Tmp.Insert();", "no", "no", false),
    ("Tmp.Rename('X');", "no", "no", false),
    ("Two.LockTable();", "yes", "no", true),
    // ENG-61: a temporary record's lock opens none.
    ("Tmp.LockTable();", "no", "no", true),
    // ENG-61: the locking reads.
    ("if Two.FindSet(true) then;", "yes", "no", false),
    (
        "Two.ReadIsolation := IsolationLevel::UpdLock;",
        "yes",
        "no",
        false,
    ),
    (
        "Two.ReadIsolation := IsolationLevel::RepeatableRead;",
        "yes",
        "no",
        false,
    ),
    (
        "Two.ReadIsolation := IsolationLevel::ReadCommitted;",
        "no",
        "no",
        false,
    ),
    ("if Two.FindSet() then;", "no", "no", false),
    ("Ref.Open(50100); Ref.Modify();", "yes", "yes", true),
    ("Ref.Open(N); Ref.Modify();", "yes", "yes", true),
    ("Ref.Open(N); Ref.Rename('X');", "yes", "yes", true),
    ("Ref.Open(N, true); Ref.Modify();", "no", "no", false),
    // Its record may be temporary.
    ("Ref.Open(N, B); Ref.Modify();", "?", "unknown", true),
    ("Ref.Open(N); Ref.LockTable();", "yes", "no", true),
    ("IsolatedStorage.Set('k', 'v');", "yes", "yes", true),
    (
        "IsolatedStorage.SetEncrypted('k', 'v');",
        "yes",
        "yes",
        true,
    ),
    ("IsolatedStorage.Delete('k');", "yes", "yes", true),
    ("if IsolatedStorage.Contains('k') then;", "no", "no", false),
    ("Two.Pic.ImportStream(InS, 'p');", "yes", "yes", true),
    ("Xmlport.Import(Xmlport::\"Op In\", InS);", "?", "yes", true),
    ("Two.Consistent(false);", "?", "no", true),
    // ENG-956: the task's own row.
    (
        "TaskScheduler.CreateTask(Codeunit::\"T0\", 0);",
        "yes",
        "no",
        false,
    ),
    ("NumberSequence.Insert('N');", "no", "no", false),
    ("if NumberSequence.Next('N') = 1 then;", "no", "no", false),
    (
        "Session.LogMessage('1', 'm', Verbosity::Normal, DataClassification::SystemMetadata, \
         TelemetryScope::All, 'a', 'b');",
        "no",
        "no",
        false,
    ),
];

/// Breaks (2026-12-22, ENG-949): see the CHANGELOG entry's card; each fails here.
#[test]
fn every_operation_that_may_open_a_write_transaction_against_both_readers() {
    let vars = "Two: Record \"Op Two\"; Tmp: Record \"Op Two\" temporary; Ref: RecordRef; \
                InS: InStream;";
    let mut al = String::from(
        "table 50100 \"Op Two\" { Access = Internal; fields { field(1; Key; Code[20]) { } \
         field(2; Amount; Decimal) { } field(3; Pic; Media) { } } keys { key(PK; Key) { } } }\n\
         xmlport 50101 \"Op In\" { schema { textelement(Root) { tableelement(L; \"Op Two\") { \
         fieldelement(K; L.Key) { } } } } }\n",
    );
    for (i, (op, ..)) in OPERATIONS.iter().enumerate() {
        al += &format!(
            "codeunit {} \"T{i}\" {{ Access = Internal; procedure R() begin end; }}\n\
             codeunit {} \"C{i}\" {{ Access = Internal;\n\
             procedure P{i}(N: Integer; B: Boolean) var {vars} T: Codeunit \"T{i}\"; begin\n{op}\nT.R(); end;\n\
             local procedure H(N: Integer; B: Boolean) var {vars} begin {op} end;\n\
             procedure Q{i}(N: Integer; B: Boolean) var {vars} begin\n{op}\n\
             if Codeunit.Run(Codeunit::\"T{i}\") then; end; }}\n\
             codeunit {} \"U{i}\" {{ Access = Internal; procedure R() begin end; }}\n\
             codeunit {} \"D{i}\" {{ Access = Internal;\n\
             local procedure H(N: Integer; B: Boolean) var {vars} begin {op} end;\n\
             procedure P(N: Integer; B: Boolean) var U: Codeunit \"U{i}\"; begin H(N, B); U.R(); end; }}\n",
            51000 + i,
            52000 + i,
            53000 + i,
            54000 + i,
        );
    }
    let fs = d50(&al);
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e24e24e0-0000-4000-8000-0000000000ab","name":"Ops","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), &al).unwrap();
    let ask = |routine: String| {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", t.path().to_str().unwrap(), &routine])
            .args(["callers-have-pending-writes", "--format", "json"])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        v["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let mut wrong = Vec::new();
    for (i, &(op, bc, callers, refused)) in OPERATIONS.iter().enumerate() {
        // The operation in the caller itself, and one call deeper.
        let got = (
            ask(format!("Codeunit \"T{i}\"::R")),
            ask(format!("Codeunit \"U{i}\"::R")),
            cause(&fs, &format!("Q{i}")).is_some(),
        );
        if (got.0.as_str(), got.1.as_str(), got.2) != (callers, callers, refused) {
            wrong.push(format!(
                "{op} (BC {bc}): got {got:?}, want ({callers}, {callers}, {refused})"
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
