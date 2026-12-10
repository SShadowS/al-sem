//! ENG-480: `Consistent(false)` marks a table inconsistent in the transaction, and a checked
//! `Codeunit.Run` while it is marked raises "The transaction cannot be completed because it will
//! cause inconsistencies in the <T> table." Measured on BC 28.4, the rows of
//! /work/.al-sem/engine-notes/eng480/probe/RESULTS.md; each `Row*` routine below mirrors one.
//! d50 reports the mark as pending ("a table marked inconsistent by Consistent(false)") and the
//! trap search (`prove … throws-error`) rules the run's own error `escapes-if-write-pending`.

use std::process::Command;

const D50: &str = "d50-checked-run-implicit-commit";
const LABEL: &str = "a table marked inconsistent by Consistent(false)";

const WS: &str = r#"
table 54800 "E480 Row"
{
    fields
    {
        field(1; Id; Integer) { }
    }
}

codeunit 54800 "E480 Worker"
{
    trigger OnRun()
    begin
    end;
}

codeunit 54801 "E480 Marker"
{
    trigger OnRun()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
    end;
}

codeunit 54802 "E480 Restorer"
{
    trigger OnRun()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        R.Consistent(true);
    end;
}

codeunit 54804 "E480 ExitEarly"
{
    trigger OnRun()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        if R.IsEmpty() then
            exit;
        R.Consistent(true);
    end;
}

codeunit 54805 "E480 Wrapper"
{
    trigger OnRun()
    begin
        if Codeunit.Run(Codeunit::"E480 Marker") then;
    end;
}

codeunit 54806 "E480 MarkThenError"
{
    trigger OnRun()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        if R.IsEmpty() then
            Error('inner');
    end;
}

codeunit 54807 "E480 ErrorOnly"
{
    trigger OnRun()
    var
        R: Record "E480 Row";
    begin
        if R.IsEmpty() then
            Error('inner');
    end;
}

codeunit 54808 "E480 AssertWrap"
{
    trigger OnRun()
    begin
        asserterror if Codeunit.Run(Codeunit::"E480 Marker") then;
    end;
}

codeunit 54809 "E480 ExprMarker"
{
    trigger OnRun()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(R.Id = 0);
    end;
}

codeunit 54803 "E480 Ops"
{
    var
        G: Record "E480 Row";

    procedure RowExprI()
    begin
        if Codeunit.Run(Codeunit::"E480 ExprMarker") then;
    end;

    procedure RowExprPending()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(R.Id = 0);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowGuardCallee()
    begin
        MarkLocal();
        if IsInWriteTransaction() then
            Commit();
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowBlockClear()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        begin
            R.Consistent(true);
        end;
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowThisSame()
    begin
        this.G.Consistent(false);
        G.Consistent(true);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowQuoted()
    var
        G: Record "E480 Row";
        "this.G": Record "E480 Row";
    begin
        this.G.Consistent(false);
        "this.G".Consistent(true);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowMarkErr()
    begin
        if Codeunit.Run(Codeunit::"E480 MarkThenError") then;
    end;

    procedure RowErrOnly()
    begin
        if Codeunit.Run(Codeunit::"E480 ErrorOnly") then;
    end;

    procedure RowAssertWrap()
    begin
        if Codeunit.Run(Codeunit::"E480 AssertWrap") then;
    end;

    procedure RowAErr()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        if Codeunit.Run(Codeunit::"E480 ErrorOnly") then;
    end;

    procedure RowGuardErr()
    begin
        MarkLocal();
        if IsInWriteTransaction() then
            Commit();
        if Codeunit.Run(Codeunit::"E480 ErrorOnly") then;
    end;

    procedure RowTwoRoutes(Flag: Boolean)
    begin
        if Flag then begin
            MarkLocal();
            if IsInWriteTransaction() then
                Commit();
            RunTwo();
        end else begin
            Commit();
            RunTwo();
        end;
    end;

    procedure RowAssertThenRun()
    begin
        asserterror if Codeunit.Run(Codeunit::"E480 Marker") then;
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    local procedure RunTwo()
    begin
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowCommit()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        Commit();
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowWrap()
    begin
        if Codeunit.Run(Codeunit::"E480 Wrapper") then;
    end;

    procedure RowThis()
    var
        G: Record "E480 Row";
    begin
        this.G.Consistent(false);
        G.Consistent(true);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowA()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowB()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        R.Consistent(true);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowC()
    var
        R1: Record "E480 Row";
        R2: Record "E480 Row";
    begin
        R1.Consistent(false);
        R2.Consistent(true);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowG()
    var
        T: Record "E480 Row" temporary;
    begin
        T.Consistent(false);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowH()
    begin
        MarkLocal();
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    local procedure MarkLocal()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
    end;

    procedure RowI()
    begin
        if Codeunit.Run(Codeunit::"E480 Marker") then;
    end;

    procedure RowJ()
    begin
        if Codeunit.Run(Codeunit::"E480 Restorer") then;
    end;

    procedure RowExit()
    begin
        if Codeunit.Run(Codeunit::"E480 ExitEarly") then;
    end;

    procedure RowK()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        Codeunit.Run(Codeunit::"E480 Worker");
    end;

    procedure RowM()
    begin
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure RowN()
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        if IsInWriteTransaction() then
            Commit();
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure LoopRow(N: Integer)
    var
        R: Record "E480 Row";
        I: Integer;
    begin
        for I := 1 to N do begin
            R.Consistent(true);
            R.Consistent(false);
        end;
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure BranchClear(X: Boolean)
    var
        R: Record "E480 Row";
    begin
        R.Consistent(false);
        if X then
            R.Consistent(true);
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure ViaDep()
    var
        D: Codeunit "E480 Dep";
    begin
        D.Mark();
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure ViaDepExpr()
    var
        D: Codeunit "E480 Dep";
    begin
        D.MarkExpr();
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;

    procedure ViaDepCleared()
    var
        D: Codeunit "E480 Dep";
    begin
        D.MarkClear();
        if Codeunit.Run(Codeunit::"E480 Worker") then;
    end;
}
"#;

const DEP: &str = r#"
table 70481 "E480 DepRow"
{
    fields
    {
        field(1; Id; Integer) { }
    }
}

codeunit 70480 "E480 Dep"
{
    procedure Mark()
    var
        R: Record "E480 DepRow";
    begin
        R.Consistent(false);
    end;

    procedure MarkClear()
    var
        R: Record "E480 DepRow";
    begin
        R.Consistent(false);
        R.Consistent(true);
    end;

    procedure MarkExpr()
    var
        R: Record "E480 DepRow";
    begin
        R.Consistent(R.Id = 0);
    end;
}
"#;

/// The workspace, with the dependency app `E480 Dep` (source included: cross-app).
fn workspace() -> tempfile::TempDir {
    let guid = "48000000-0000-4000-8000-000000000001";
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"48000000-0000-4000-8000-0000000000aa","name":"E480","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}],"dependencies":[{{"id":"{guid}","name":"E480 Dep","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("src/a.al"), WS).unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"15.0","Codeunits":[{{"Id":70480,"Name":"E480 Dep","Methods":[{{"Name":"Mark","Parameters":[]}},{{"Name":"MarkClear","Parameters":[]}},{{"Name":"MarkExpr","Parameters":[]}}]}}],"Tables":[{{"Id":70481,"Name":"E480 DepRow","Fields":[{{"Id":1,"Name":"Id","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{guid}","Name":"E480 Dep","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &t.path().join(".alpackages/t_E480 Dep_1.0.0.0.app"),
        guid,
        "E480 Dep",
        "1.0.0.0",
        &symbols,
        &[("src/Dep.al", DEP)],
        "",
    );
    t
}

/// `alsem <args[0]> <ws> <args[1..]> --format json`, parsed.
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

/// d50's findings: (id, routine, root cause).
fn d50(t: &tempfile::TempDir) -> Vec<(String, String, String)> {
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
            let s = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
            (
                s(&f["id"]),
                s(&f["primaryLocation"]["routineName"]),
                s(&f["rootCause"]),
            )
        })
        .collect()
}

/// The `pending-write` finding of `routine`, if any: its root cause.
fn pending<'a>(fs: &'a [(String, String, String)], routine: &str) -> Option<&'a str> {
    fs.iter()
        .find(|(id, r, _)| r == routine && id.starts_with("d50/pending-write/"))
        .map(|(_, _, c)| c.as_str())
}

/// `prove throws-error` on `E480 Ops::<routine>`: its evidence rows.
fn prove_evidence(t: &tempfile::TempDir, routine: &str) -> Vec<serde_json::Value> {
    let p = run_json(
        t.path(),
        &["prove", &format!("E480 Ops::{routine}"), "throws-error"],
    );
    let r = &p["payload"]["result"];
    assert!(r["answer"].is_string(), "{routine}: {p}");
    r["evidence"].as_array().cloned().unwrap_or_default()
}

/// The line of the first checked `Codeunit.Run` in `E480 Ops::<routine>`, 1-based as `prove`
/// prints a trap's line (sol r1 P3: a positive trap check names the run itself, not any run in
/// reach). `WS` is the file's text, so its line index is the 0-based line.
fn run_line(routine: &str) -> u64 {
    let lines: Vec<&str> = WS.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.contains(&format!("procedure {routine}(")))
        .unwrap_or_else(|| panic!("{routine}: not in WS"));
    (start
        + lines[start..]
            .iter()
            .position(|l| l.contains("Codeunit.Run("))
            .unwrap()
        + 1) as u64
}

/// Whether `prove throws-error` on `E480 Ops::<routine>` says a checked run in reach may raise
/// its own error (the trap search, `LiteralReach`); with `pinned`, the routine's own run.
fn run_raises(t: &tempfile::TempDir, routine: &str, pinned: bool) -> bool {
    let line = run_line(routine);
    prove_evidence(t, routine).iter().any(|e| {
        e["trap"]["kind"] == "checked-run-pending-write"
            && e["trap"]["verdict"] == "escapes-if-write-pending"
            && (!pinned || e["trap"]["line"] == line)
    })
}

/// [`run_raises`] pinned to the routine's own run.
fn run_may_raise(t: &tempfile::TempDir, routine: &str) -> bool {
    run_raises(t, routine, true)
}

/// No checked run in `routine`'s reach may raise its own error.
fn no_run_raises(t: &tempfile::TempDir, routine: &str) -> bool {
    !run_raises(t, routine, false)
}

/// Rows A, C, G, H, N, a loop and a branch: a mark is open at the checked run, so d50 names it
/// and the trap search says the run may raise. Rows B (cleared on the same variable) and M
/// (nothing before the run) are silent; row K (an unchecked run) is no checked run at all.
/// A loop where the clear and the mark may each run before the other keeps the mark open, and a
/// clear in a branch may not run, so it clears nothing.
/// Proofs (/work/.al-sem/engine-notes/eng480/proofs.md): `record_consistent_site` returns
/// `None` (the mark helper) -> RowA has no finding; `mark_open_at` reads no clear (the clear
/// rule) -> RowB is reported; the cone flag never set (`set_reach_flag` given an empty reach)
/// -> RowH has no finding; the trap search's mark seeds dropped (LiteralReach's seed) -> RowH's
/// run is ruled clean; a clear in a branch counted as a clear (a clear must definitely run on
/// the path, orchestrator 2026-12-09) -> BranchClear has no finding; `this.G` keyed as `G`
/// again (Fable r1 P2-3: the shadowing local's clear ended the global's mark) -> RowThis has
/// no finding.
/// sol r1: RowGuardCallee (a callee's mark, rows H + N: a guarded commit does not run with only
/// a mark set) is reported; RowQuoted (a local named `"this.G"`) does not clear `this.G`'s mark;
/// RowBlockClear (a clear in a plain `begin ... end`) and RowThisSame (`this.G` and `G` one
/// global) clear it. Proofs 10-13: the mark re-read over the guarded commit dropped ->
/// RowGuardCallee silent; `this.` keyed by `this_key` again -> RowQuoted silent; blocks not
/// descended -> RowBlockClear reported; the unshadowed test dropped -> RowThisSame reported.
#[test]
fn a_mark_open_at_a_checked_run_is_pending() {
    let t = workspace();
    let fs = d50(&t);
    for r in [
        "RowA",
        "RowC",
        "RowG",
        "RowH",
        "RowN",
        "LoopRow",
        "BranchClear",
        "RowThis",
        "RowGuardCallee",
        "RowQuoted",
    ] {
        let c = pending(&fs, r).unwrap_or_else(|| panic!("{r}: no finding in {fs:?}"));
        assert!(c.contains(LABEL), "{r}: {c}");
        assert!(run_may_raise(&t, r), "{r}: the trap search");
    }
    // RowCommit pins ENG-480's boundary: a plain Commit() ends the span, so the run after it
    // is clean here. BC raises at that Commit itself (probe row E): ENG-524 reports it.
    for r in [
        "RowB",
        "RowK",
        "RowM",
        "RowCommit",
        "RowBlockClear",
        "RowThisSame",
    ] {
        assert!(fs.iter().all(|(_, routine, _)| routine != r), "{r}: {fs:?}");
    }
    for r in ["RowB", "RowM", "RowCommit", "RowBlockClear", "RowThisSame"] {
        assert!(no_run_raises(&t, r), "{r}: the trap search");
    }
}

/// sol r1 P1-5: a run with only a mark open quotes the consistency error (probe row A), not the
/// write error, and does not suggest a Commit() (row E: it raises too). Wording only, no proof.
#[test]
fn a_mark_only_finding_names_the_consistency_error() {
    let t = workspace();
    let fs = d50(&t);
    let c = pending(&fs, "RowA").unwrap();
    assert!(c.contains("will cause inconsistencies"), "{c}");
    assert!(
        !c.contains("An error occurred and the transaction is stopped"),
        "{c}"
    );
}

/// sol r1 P3 (and the id-shape audit): every checked-run span d50 considers is either reported
/// or skipped as clean, never both; rule 6's spans (nothing pending before them) are reported,
/// not clean skips. No span of this fixture reports both a pending write and a target mark.
/// Proof 14: count a rule-6 span as a clean skip again -> the sum is off.
#[test]
fn d50_counts_each_span_once() {
    let t = workspace();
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
    // d50's stats row, wherever the summary nests it.
    fn find(v: &serde_json::Value) -> Option<&serde_json::Value> {
        if v["detector"] == D50 && v.get("candidatesConsidered").is_some() {
            return Some(v);
        }
        match v {
            serde_json::Value::Object(m) => m.values().find_map(find),
            serde_json::Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    let s = find(&v).unwrap_or_else(|| panic!("no d50 stats: {v}"));
    let n = |k: &str| s[k].as_u64().unwrap_or_else(|| panic!("{k}: {s}"));
    let skipped = s["skipped"]["no-write-pending"].as_u64().unwrap_or(0);
    assert_eq!(
        n("candidatesConsidered"),
        n("findingsEmitted") + skipped,
        "{s}"
    );
}

/// Row I (a checked run of a codeunit that may END with a table marked raises at the run,
/// measured on BC 28.4) is NOT reported: it reads as on master (orchestrator 2026-12-10). The
/// mark's reach does not follow an argument's value into the callee's branch (ENG-564: Sequence
/// No. Mgt.'s `SetPreviewMode(PreviewMode)`), which gave false findings on CDO and DO; row I comes
/// back on top of that fix (ENG-562). So neither
/// d50 nor the trap search says anything of these runs, whose targets end marked (RowI, RowExit,
/// RowMarkErr), clear (RowJ) or only checked-run the marker (RowWrap, RowAssertWrap): master
/// reads a workspace `Consistent(false)` as nothing. RowMarkErr's inner error stays caught, as
/// RowErrOnly's (the control).
#[test]
fn a_target_that_ends_marked_reads_as_on_master() {
    let t = workspace();
    let fs = d50(&t);
    for r in [
        "RowI",
        "RowJ",
        "RowExit",
        "RowWrap",
        "RowAssertWrap",
        "RowMarkErr",
    ] {
        assert!(fs.iter().all(|(_, f, _)| f != r), "{r}: {fs:?}");
        assert!(no_run_raises(&t, r), "{r}: the trap search");
    }
    assert!(
        fs.iter()
            .all(|(id, _, _)| !id.starts_with("d50/target-inconsistent/")),
        "{fs:?}"
    );
    assert!(prove_evidence(&t, "RowErrOnly").is_empty());
    assert!(prove_evidence(&t, "RowMarkErr").is_empty());
}

/// d50's findings of `E480 Ops::<routine>`, whole.
fn d50_of(v: &serde_json::Value, routine: &str) -> Vec<serde_json::Value> {
    v["payload"]["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .filter(|f| f["primaryLocation"]["routineName"] == routine)
        .cloned()
        .collect()
}

/// master (`ca89a8c1b`)'s d50 findings of ViaDepExpr and RowExprPending (in that order) on this
/// workspace, from its `alsem analyze --detector d50-checked-run-implicit-commit --deterministic
/// --scope all --format json` (whole findings, so a line moved in `WS` above needs a new capture).
const MASTER_EXPR: &str = r#"[{"affectedObjects":["48000000-0000-4000-8000-0000000000aa/Codeunit/54803"],"affectedTables":[],"confidence":{"level":"possible"},"detector":"d50-checked-run-implicit-commit","fingerprint":"d0d7b6a491a9100d","fixHint":{"description":"Commit() before the checked run when the writes before it may be committed, or move the writes after the run.","safety":"low"},"id":"d50/pending-write/f0151e72e9e4bee1/d6f03c5fc06c90289e35bc0a16326aa22d9197b5bf6c4734003708922c1e6bd4/cs1","looseFingerprint":"31934142bacb95df","pathCount":1,"primaryLocation":{"column":12,"file":"ws:src/a.al","line":353,"objectId":"48000000-0000-4000-8000-0000000000aa/Codeunit/54803","objectName":"E480 Ops","routineId":"f0151e72e9e4bee1/d6f03c5fc06c90289e35bc0a16326aa22d9197b5bf6c4734003708922c1e6bd4","routineName":"ViaDepExpr"},"rootCause":"A Codeunit.Run whose Boolean result is used in ViaDepExpr runs while a database write may be pending (unknown code behind D.MarkExpr). A checked run needs a clean transaction: with a write pending, BC raises \"An error occurred and the transaction is stopped.\" at the run itself, the checked form does not catch it (the run does not return false), and nothing of the caller's is committed (measured on BC 28). Routine-level approximation: the writes may be pending on some callers' routes only.","severity":"medium","title":"Checked Codeunit.Run with a write pending raises an error"}]"#;

/// ENG-480 (orchestrator 2026-12-10): only a LITERAL `Consistent(false)` is a mark. A
/// `Consistent(<expr>)` may well clear (Gen. Jnl.-Post Line's `Consistent(IsTransactionConsistent)`
/// is true whenever posting balances), so it reads exactly as on master: "unknown code" in
/// dependency code (ENG-464), nothing in workspace code, never a mark. The runs after one give
/// master's d50 output exactly (ViaDepExpr: master's unknown-code finding; RowExprPending: none),
/// and so does a run of a target that ends after one (RowExprI: none). A labelled "may end
/// marked" class is ENG-561.
/// Proofs: 22: a non-literal argument read as a mark -> RowExprPending gets a mark finding, unlike
/// master; 23: master's `"consistent"` arm dropped from
/// `record_call_may_open_unmodelled_write_txn` -> ViaDepExpr differs from master.
#[test]
fn a_non_literal_consistent_reads_as_on_master() {
    let t = workspace();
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
    assert!(d50_of(&v, "RowExprI").is_empty(), "RowExprI: {v}");
    let master: serde_json::Value = serde_json::from_str(MASTER_EXPR).unwrap();
    let mut head = d50_of(&v, "ViaDepExpr");
    head.extend(d50_of(&v, "RowExprPending"));
    assert_eq!(
        serde_json::Value::Array(head),
        master,
        "ViaDepExpr, RowExprPending against master"
    );
}

/// sol r2 2: a mark open at a checked run refuses the run before its target starts, so the
/// target's own `Error('inner')` never runs and stays caught, as on master; only the run's own
/// error escapes. RowAErr (the routine's own mark, row A) and RowGuardErr (a callee's mark over
/// a guarded commit, rows H + N) run the target that errors; RowErrOnly is the control.
/// Proof 18: the marks fed into the write pass again (`soft_under(.., true)` for `soft`) ->
/// "an inner error escapes" for both.
#[test]
fn a_mark_at_a_checked_run_leaves_the_targets_errors_caught() {
    let t = workspace();
    let fs = d50(&t);
    for r in ["RowAErr", "RowGuardErr"] {
        let c = pending(&fs, r).unwrap_or_else(|| panic!("{r}: no finding in {fs:?}"));
        assert!(c.contains(LABEL), "{r}: {c}");
        assert!(run_may_raise(&t, r), "{r}: the trap search");
        let ev = prove_evidence(&t, r);
        assert!(
            ev.iter()
                .all(|e| e["trap"]["kind"] == "checked-run-pending-write"),
            "{r}: an inner error escapes: {ev:?}"
        );
    }
}

/// ENG-557: a mark made inside a checked run under `asserterror` ends with that run, so the
/// next checked run (the line after it) has nothing pending. The first run's own error is
/// row I's (its target ends marked).
/// Proof 20: `site_may_mark` cut by the trap kind again (`is_checked_run_edge`) -> the second
/// run raises.
#[test]
fn a_mark_does_not_cross_a_checked_run_under_asserterror() {
    let t = workspace();
    let fs = d50(&t);
    assert!(
        pending(&fs, "RowAssertThenRun").is_none(),
        "RowAssertThenRun: {fs:?}"
    );
    let second = run_line("RowAssertThenRun") + 1;
    let ev = prove_evidence(&t, "RowAssertThenRun");
    assert!(
        !ev.iter().any(|e| {
            e["trap"]["verdict"] == "escapes-if-write-pending" && e["trap"]["line"] == second
        }),
        "the second run: {ev:?}"
    );
}

/// sol r2 1: two calls of `RunTwo`, the first after a callee's mark and a guarded commit, the
/// second after a plain `Commit()`. The mark reaches `RunTwo`'s checked run on the first route
/// whatever the second route's commit does (d50 reads both call sites at once).
/// Proof 19: `mark_sites_before` shares one set across its targets again -> RunTwo has no
/// d50 finding.
#[test]
fn a_mark_on_one_route_survives_a_commit_on_another() {
    let t = workspace();
    let fs = d50(&t);
    let c = pending(&fs, "RunTwo").unwrap_or_else(|| panic!("RunTwo: no finding in {fs:?}"));
    assert!(c.contains(LABEL), "{c}");
    let line = run_line("RunTwo");
    assert!(
        prove_evidence(&t, "RowTwoRoutes").iter().any(|e| {
            e["trap"]["kind"] == "checked-run-pending-write"
                && e["trap"]["verdict"] == "escapes-if-write-pending"
                && e["trap"]["line"] == line
        }),
        "RowTwoRoutes: the trap search"
    );
}

/// Cross-app: a dependency routine that leaves a mark open is pending at the caller's checked
/// run, with the mark's label (no longer "unknown code"); one that clears its mark is silent.
#[test]
fn a_dependency_mark_is_pending_and_a_cleared_one_is_not() {
    let t = workspace();
    let fs = d50(&t);
    let c = pending(&fs, "ViaDep").unwrap_or_else(|| panic!("ViaDep: no finding in {fs:?}"));
    assert!(c.contains(LABEL), "{c}");
    assert!(!c.contains("unknown code"), "{c}");
    assert!(
        fs.iter().all(|(_, r, _)| r != "ViaDepCleared"),
        "ViaDepCleared: {fs:?}"
    );
    assert!(run_may_raise(&t, "ViaDep"), "ViaDep: the trap search");
    assert!(
        no_run_raises(&t, "ViaDepCleared"),
        "ViaDepCleared: the trap search"
    );
}
