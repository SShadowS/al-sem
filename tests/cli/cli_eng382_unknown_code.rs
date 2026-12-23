//! ENG-382 step 4 (design `/work/.al-sem/engine-notes/eng382/design.md` §4, §6): the holes a
//! routine mark used to cover, fixed for EVERY call into unknown code. Fixture K has no
//! undecided site: its unknown code is a call into a codeunit the analysis did not load
//! (`Missing.DoIt()`, the ENG-24 pattern), so these rows hold with or without ENG-266's mark.
//!
//! - §4.1 callers' pending writes: unknown code may commit, so a write before it is no firm
//!   witness (own call, a side call whose cone reaches it, a middle frame, a sibling subscriber);
//!   unknown code with no write anywhere still blocks a `no`; a write after it stays firm; a
//!   write reached on one firm and one uncertain path is firm (both arrival orders).
//! - §4.2 commit-between: with unknown code in the root's cone, an endpoint the firm graph does
//!   not reach, a dead endpoint, `b-never-after-a` and `not-in-one-build` are `unknown`, not a
//!   refusal or `no`.
//! - §6 guards: commit-between prints B's guards; a callers' witness carries its guards.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const GUID: &str = "38200000-0000-4000-8000-000000000004";

const K_SRC: &str = r#"table 54800 "K T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 54801 "K Rows"
{
    // K-Own: a write, the caller's own call into unknown code, then the target.
    procedure OwnC()
    var
        R: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R.Insert();
        Missing.DoIt();
        TOwn();
    end;

    local procedure TOwn()
    begin
    end;

    // K-Side: a write, then a call whose cone reaches unknown code, then the target.
    procedure SideC()
    var
        R: Record "K T";
    begin
        R.Insert();
        CallsMissing();
        TSide();
    end;

    local procedure CallsMissing()
    var
        Missing: Codeunit "K Not Loaded";
    begin
        Missing.DoIt();
    end;

    local procedure TSide()
    begin
    end;

    // K-Side-NoWrite: no write anywhere, a call into unknown code before the target.
    procedure SideNoWC()
    begin
        CallsMissing();
        TSideNoW();
    end;

    local procedure TSideNoW()
    begin
    end;

    // K-Side-Inner: the side call's own cone writes, then runs unknown code (it may commit
    // that write), then the target.
    procedure SideInC()
    begin
        WritesThenMissing();
        TSideIn();
    end;

    local procedure WritesThenMissing()
    var
        R: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R.Insert();
        Missing.DoIt();
    end;

    local procedure TSideIn()
    begin
    end;

    // K-With / K-Block (review A): the unknown call inside a container that always runs.
    procedure WithC()
    var
        R: Record "K T";
        R3: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R.Insert();
        with R3 do Missing.DoIt();
        TWith();
    end;

    local procedure TWith()
    begin
    end;

    procedure BlockC()
    var
        R: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R.Insert();
        begin
            Missing.DoIt();
        end;
        TBlock();
    end;

    local procedure TBlock()
    begin
    end;

    // K-With-Outer: the write in the outer frame, the unknown call inside `with` in the middle.
    procedure WithOuterC()
    var
        R: Record "K T";
    begin
        R.Insert();
        WithMid();
    end;

    local procedure WithMid()
    var
        R3: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        with R3 do Missing.DoIt();
        TWithOuter();
    end;

    local procedure TWithOuter()
    begin
    end;

    // K-Arms (review D): the unknown call in both arms of an exhaustive `if`.
    procedure ArmsC()
    var
        R: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R.Insert();
        if Gate() then
            Missing.DoIt()
        else
            Missing.DoIt();
        TArms();
    end;

    local procedure TArms()
    begin
    end;

    // K-NoWrite: no write anywhere, the caller's own unknown call before the target.
    procedure NoWC()
    var
        Missing: Codeunit "K Not Loaded";
    begin
        Missing.DoIt();
        TNoW();
    end;

    local procedure TNoW()
    begin
    end;

    // K-Outer: the write is in Outer, the unknown code in the middle frame.
    procedure OuterC()
    var
        R: Record "K T";
    begin
        R.Insert();
        MidK();
    end;

    local procedure MidK()
    var
        Missing: Codeunit "K Not Loaded";
    begin
        Missing.DoIt();
        TOuter();
    end;

    local procedure TOuter()
    begin
    end;

    // K-After: a write after the last unknown call stays firm.
    procedure AfterC()
    var
        R: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        Missing.DoIt();
        R.Insert();
        TAfter();
    end;

    local procedure TAfter()
    begin
    end;

    // K-Reconverge, uncertain path first: Rec1C's write reaches TRec1 over Rec1Mid's direct
    // call (after unknown code, 2 hops) and over Rec1Deeper (before it, 3 hops).
    procedure Rec1C()
    var
        R: Record "K T";
    begin
        R.Insert();
        Rec1Mid();
    end;

    local procedure Rec1Mid()
    var
        Missing: Codeunit "K Not Loaded";
    begin
        Rec1Deeper();
        Missing.DoIt();
        TRec1();
    end;

    local procedure Rec1Deeper()
    begin
        TRec1();
    end;

    local procedure TRec1()
    begin
    end;

    // K-Reconverge, firm path first: the direct call is before the unknown code.
    procedure Rec2C()
    var
        R: Record "K T";
    begin
        R.Insert();
        Rec2Mid();
    end;

    local procedure Rec2Mid()
    var
        Missing: Codeunit "K Not Loaded";
    begin
        TRec2();
        Missing.DoIt();
        Rec2Deeper();
    end;

    local procedure Rec2Deeper()
    begin
        TRec2();
    end;

    local procedure TRec2()
    begin
    end;

    // K-Sibling: the target subscribes to OnSib beside a subscriber that writes, then runs
    // unknown code.
    procedure SibC()
    begin
        OnSib();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnSib()
    begin
    end;

    // Callers' witness guards: the decisive write behind a guard, and the call to the target.
    procedure GuardWC()
    var
        R: Record "K T";
    begin
        if Gate() then R.Insert();
        TGuardW();
    end;

    local procedure TGuardW()
    begin
    end;

    procedure GuardCC()
    var
        R: Record "K T";
    begin
        R.Insert();
        if Gate() then TGuardC();
    end;

    local procedure TGuardC()
    begin
    end;

    local procedure Gate(): Boolean
    begin
        exit(true);
    end;

    // commit-between (a): A in a routine the root never calls; the root runs unknown code.
    procedure KaRoot()
    var
        R2: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        Missing.DoIt();
        R2.Modify(); // KaB
    end;

    procedure KaOther()
    var
        R2: Record "K T";
    begin
        R2.Insert(); // KaA
    end;

    // commit-between (b): A's only call is dead under the literal the root passes (the live
    // reach leaves it out: refused before ENG-382).
    procedure KbRoot()
    var
        R2: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        KbGate(false);
        R2.Modify(); // KbB
        Missing.DoIt();
    end;

    local procedure KbGate(DoIt: Boolean)
    begin
        if DoIt then KbDoA();
    end;

    local procedure KbDoA()
    var
        R2: Record "K T";
    begin
        R2.Insert(); // KbA
    end;

    // commit-between (c): the control of (a) with no unknown code.
    procedure KcRoot()
    var
        R2: Record "K T";
    begin
        R2.Modify(); // KcB
    end;

    procedure KcOther()
    var
        R2: Record "K T";
    begin
        R2.Insert(); // KcA
    end;

    // commit-between b-never-after-a: B runs before A; unknown code after A may run the root
    // again.
    procedure KnRoot()
    var
        R2: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R2.Modify(); // KnB
        R2.Insert(); // KnA
        Missing.DoIt();
    end;

    // The control of b-never-after-a with no unknown code.
    procedure KmRoot()
    var
        R2: Record "K T";
    begin
        R2.Modify(); // KmB
        R2.Insert(); // KmA
    end;

    // commit-between not-in-one-build: each `#if` arm of the root reaches one endpoint.
#if CLEAN
    procedure KoRoot()
    var
        Missing: Codeunit "K Not Loaded";
    begin
        KoDoA();
        Missing.DoIt();
    end;
#else
    procedure KoRoot()
    var
        Missing: Codeunit "K Not Loaded";
    begin
        KoDoB();
        Missing.DoIt();
    end;
#endif

    procedure KoDoA()
    var
        R2: Record "K T";
    begin
        R2.Insert(); // KoA
    end;

    procedure KoDoB()
    var
        R2: Record "K T";
    begin
        R2.Modify(); // KoB
    end;

    // commit-between B's guard printed: B sits behind `Gate()` in GbFinish.
    procedure GbRoot()
    var
        R2: Record "K T";
    begin
        R2.Insert(); // GbA
        Commit();
        GbFinish();
    end;

    local procedure GbFinish()
    var
        R2: Record "K T";
    begin
        if Gate() then R2.Modify(); // GbB
    end;

    // commit-between a-dead-under-literals: the root reaches KdGate, but A in it runs only
    // under `DoIt`, and the root passes `false`. A commit after B keeps may-commit open, so
    // the relation is reached; the root then runs unknown code.
    procedure KdRoot()
    var
        R2: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        KdGate(false);
        R2.Modify(); // KdB
        Commit();
        Missing.DoIt();
    end;

    local procedure KdGate(DoIt: Boolean)
    var
        R2: Record "K T";
    begin
        if DoIt then R2.Insert(); // KdA
    end;

    // Its control with no unknown code.
    procedure KeRoot()
    var
        R2: Record "K T";
    begin
        KeGate(false);
        R2.Modify(); // KeB
        Commit();
    end;

    local procedure KeGate(DoIt: Boolean)
    var
        R2: Record "K T";
    begin
        if DoIt then R2.Insert(); // KeA
    end;

    // commit-between b-dead-under-literals: B runs only under the `false` the root passes.
    procedure KfRoot()
    var
        R2: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R2.Insert(); // KfA
        Commit();
        KfGate(false);
        Missing.DoIt();
    end;

    local procedure KfGate(DoIt: Boolean)
    var
        R2: Record "K T";
    begin
        if DoIt then R2.Modify(); // KfB
    end;

    // Its control with no unknown code.
    procedure KgRoot()
    var
        R2: Record "K T";
    begin
        R2.Insert(); // KgA
        Commit();
        KgGate(false);
    end;

    local procedure KgGate(DoIt: Boolean)
    var
        R2: Record "K T";
    begin
        if DoIt then R2.Modify(); // KgB
    end;

    // K-Dyn: a write, then a run of a codeunit picked at run time (honest dynamic).
    procedure DynC(N: Integer)
    var
        R: Record "K T";
    begin
        R.Insert();
        Codeunit.Run(N);
        TDyn();
    end;

    local procedure TDyn()
    begin
    end;

    // K-Amb: a write, then a call the overloads leave ambiguous (one of them commits).
    procedure AmbC()
    var
        R: Record "K T";
    begin
        R.Insert();
        Amb(1);
        TAmb();
    end;

    local procedure Amb(X: Integer)
    begin
        Commit();
    end;

    local procedure Amb(X: Decimal)
    begin
    end;

    local procedure TAmb()
    begin
    end;
}

codeunit 54802 "K Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"K Rows", 'OnSib', '', false, false)]
    local procedure TSib()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"K Rows", 'OnSib', '', false, false)]
    local procedure SibWriter()
    var
        R: Record "K T";
        Missing: Codeunit "K Not Loaded";
    begin
        R.Insert();
        Missing.DoIt();
    end;
}
"#;

struct Fixture {
    _dir: tempfile::TempDir,
    ws: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"{GUID}","name":"K382","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src").join("k.al"), K_SRC).unwrap();
    Fixture { _dir: dir, ws }
}

/// `k.al:<line>:<column>` of the `R2.` operation on the line tagged `tag`.
fn site_of(tag: &str) -> String {
    let marker = format!("// {tag}");
    let (ix, line) = K_SRC
        .lines()
        .enumerate()
        .find(|(_, l)| l.trim_end().ends_with(&marker))
        .unwrap_or_else(|| panic!("no line marked {tag}"));
    let col = line
        .rfind("R2.")
        .unwrap_or_else(|| panic!("{tag}: no R2 operation"));
    format!("k.al:{}:{}", ix + 1, col + 1)
}

struct Proved {
    v: Value,
    raw: String,
}

impl Proved {
    /// The answer word; `refused` when prove printed no JSON (a usage error).
    fn answer(&self) -> &str {
        if self.v.is_null() {
            return "refused";
        }
        self.v["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or("?")
    }

    fn blockers(&self) -> Vec<&str> {
        self.v["payload"]["result"]["blockedBy"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b["kind"].as_str())
            .collect()
    }
}

fn run(args: &[String]) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        String::from_utf8_lossy(&out.stderr).replace('\r', ""),
    )
}

/// `prove` on `routine` (`K Rows::<routine>`, or a selector with its own object).
fn prove(ws: &Path, routine: &str, question: &str, extra: &[String]) -> Proved {
    let sel = if routine.contains("::") {
        routine.to_string()
    } else {
        format!("K Rows::{routine}")
    };
    let mut args = vec![
        "prove".to_string(),
        ws.to_str().unwrap().to_string(),
        sel,
        question.to_string(),
    ];
    args.extend_from_slice(extra);
    let (raw, err) = run(&args);
    let v = serde_json::from_str(&raw).unwrap_or(Value::Null);
    Proved {
        v,
        raw: format!("{args:?}\nstdout: {raw}\nstderr: {err}"),
    }
}

/// Callers' pending writes of `target`, with no dependent app (so a public caller blocks no
/// `no`, and `unknown` comes from the code alone).
fn pending(f: &Fixture, target: &str) -> Proved {
    prove(
        &f.ws,
        target,
        "callers-have-pending-writes",
        &["--no-dependents".to_string()],
    )
}

fn between(f: &Fixture, root: &str, a: &str, b: &str) -> Proved {
    prove(
        &f.ws,
        root,
        "commit-between",
        &["--after".into(), site_of(a), "--before".into(), site_of(b)],
    )
}

/// The firm (established) witnesses and the candidate ones.
fn witnesses(p: &Proved) -> (u64, u64) {
    let r = &p.v["payload"]["result"];
    (
        r["establishedWitnesses"].as_u64().unwrap_or(0),
        r["candidateWitnesses"]["count"].as_u64().unwrap_or(0),
    )
}

/// An unknown answer that rests on an uncertain witness (a write unknown code may have ended).
fn assert_uncertain(p: &Proved, what: &str) {
    assert_eq!(p.answer(), "unknown", "{what}: {}", p.raw);
    let (firm, cand) = witnesses(p);
    assert_eq!(firm, 0, "{what}: no firm witness: {}", p.raw);
    assert!(cand > 0, "{what}: the write is a candidate: {}", p.raw);
    assert!(
        p.v["payload"]["result"]["evidence"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|w| w["afterUnknownCode"] == true),
        "{what}: the candidate says unknown code may have ended it: {}",
        p.raw
    );
}

#[test]
fn k_own_a_write_before_own_unknown_code_is_no_firm_witness() {
    assert_uncertain(&pending(&fixture(), "TOwn"), "K-Own");
}

#[test]
fn k_side_a_write_before_a_call_reaching_unknown_code_is_no_firm_witness() {
    assert_uncertain(&pending(&fixture(), "TSide"), "K-Side");
}

/// ENG-382 step 5 (the mark's M10 shape, for every unknown call): a side call whose own cone
/// writes and then reaches unknown code leaves no firm write (the unknown code may commit it).
/// DISCRIMINATION: drop the "the may-clear's own call is open too" extend in
/// `pending_writes::May::add` → a firm `yes`; this fails.
#[test]
fn k_side_inner_a_write_inside_a_call_reaching_unknown_code_is_no_firm_witness() {
    assert_uncertain(&pending(&fixture(), "TSideIn"), "K-Side-Inner");
}

/// Review A: unknown code inside `with` or `begin..end` always runs, so it may commit the
/// write before it, same frame and across frames. Review D: so does unknown code in every arm.
/// DISCRIMINATION: route `block`/`other` to the loop arm of `pending_writes::May::add` (may not
/// run) → `w` stays firm, a `yes`; these fail.
#[test]
fn k_containers_a_may_clear_that_always_runs_leaves_no_firm_write() {
    let f = fixture();
    for (t, what) in [
        ("TWith", "K-With"),
        ("TBlock", "K-Block"),
        ("TWithOuter", "K-With-Outer"),
        ("TArms", "K-Arms"),
    ] {
        assert_uncertain(&pending(&f, t), what);
    }
}

const H_DEP_GUID: &str = "38200000-0000-4000-8000-000000000006";

const H_DEP: &str = r#"codeunit 50850 "H Dep"
{
    procedure D1()
    begin
        D2();
    end;

    local procedure D2()
    var
        Missing: Codeunit "H Not Loaded";
    begin
        Missing.DoIt();
    end;
}
"#;

const H_WS: &str = r#"table 54900 "H T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 54901 "H Use"
{
    procedure HC()
    var
        R: Record "H T";
        D: Codeunit "H Dep";
    begin
        R.Insert();
        D.D1();
        TH();
    end;

    local procedure TH()
    begin
    end;
}
"#;

/// Review H: unknown code deep in dependency code (W -> D1 -> D2, D2's call not loaded) makes
/// W's call to D1 a may-clear, though the combined graph holds workspace callers only.
/// Since the rebase on ENG-464 the dependency half's calls come from the relation's
/// `UnknownFacts` (`UnknownCode::kept`), not from a model-edge loop of its own.
#[test]
fn k_dependency_unknown_code_behind_a_dependency_call_is_a_may_clear() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"{GUID}","name":"H382","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}],"dependencies":[{{"id":"{H_DEP_GUID}","name":"HDep","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src").join("h.al"), H_WS).unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"15.0","Codeunits":[{{"Id":50850,"Name":"H Dep","Methods":[{{"Name":"D1","Parameters":[]}}]}}],"AppId":"{H_DEP_GUID}","Name":"HDep","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/t_HDep_1.0.0.0.app"),
        H_DEP_GUID,
        "HDep",
        "1.0.0.0",
        &symbols,
        &[("src/Dep.al", H_DEP)],
        "",
    );
    let p = prove(
        &ws,
        "H Use::TH",
        "callers-have-pending-writes",
        &["--no-dependents".to_string()],
    );
    assert_uncertain(&p, "K-Dep");
}

const H3_DEP_GUID: &str = "38200000-0000-4000-8000-000000000007";

/// Shape 3's dependency: `D1`'s `Message` (in `Show`) sits behind a guard, inside the
/// dependency; `PRE` is a `with` prefix (single: decided, nested: undecided) or empty.
const H3_DEP: &str = r#"table 50860 "H3 T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50861 "H3 Dep"
{
    procedure D1()
    var
        L: Record "H3 T";
    begin
        PREif GuiAllowed() then Show();
    end;

    local procedure Show()
    begin
        Message('x');
    end;
}
"#;

const H3_WS: &str = r#"codeunit 54910 "H3 Use"
{
    procedure W()
    var
        D: Codeunit "H3 Dep";
    begin
        D.D1();
    end;
}
"#;

/// Design §6, sol shape 3: a `reaches-ui` witness beyond a dependency call prints the guard
/// on its route INSIDE the dependency (from the terminal route, not the boundary prefix,
/// which holds no guard): `GuiAllowed(): must be true, not evaluated (D1 line 13)`, for the
/// undecided guard (`with L do with L do if GuiAllowed()`) and for the platform's alike.
/// DISCRIMINATION: in `digest_cli.rs`, drop the terminal witness's guards (r3 §7 R5,
/// `notes.guards = Some(set.guards)` → `let _ = set.guards`) → no `D1` guard; this fails.
#[test]
fn shape3_a_dependency_witness_prints_its_guard_from_the_terminal_route() {
    // ENG-639: in `with L do ... Show()`, "H3 T" declares neither `GuiAllowed` nor `Show`, so
    // both names go to the outer scope (alc 18.0.41 probe p3,
    // /work/.al-sem/engine-notes/eng639/alc-probe/): the platform's guard and the codeunit's
    // `Show`, the twin's answer. The undecided guard is the nested `with` (a depth-2 `with`
    // stays Unsure; a card that decides nested withs must move it), before `this.Show()`,
    // which no `with` can take.
    for (pre, call) in [
        ("with L do ", "Show();"),
        ("", "Show();"),
        ("with L do with L do ", "this.Show();"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"{GUID}","name":"H3","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}],"dependencies":[{{"id":"{H3_DEP_GUID}","name":"H3Dep","publisher":"t","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(ws.join("src").join("h.al"), H3_WS).unwrap();
        let symbols = format!(
            r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":50860,"Name":"H3 T","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"Codeunits":[{{"Id":50861,"Name":"H3 Dep","Methods":[{{"Name":"D1","Parameters":[]}}]}}],"AppId":"{H3_DEP_GUID}","Name":"H3Dep","Publisher":"t","Version":"1.0.0.0"}}"#
        );
        assert_eq!(H3_DEP.matches("PRE").count(), 1);
        assert_eq!(H3_DEP.matches("then Show();").count(), 1);
        let dep = H3_DEP
            .replace("PRE", pre)
            .replace("then Show();", &format!("then {call}"));
        crate::symbol_app::write_source_app(
            &ws.join(".alpackages/t_H3Dep_1.0.0.0.app"),
            H3_DEP_GUID,
            "H3Dep",
            "1.0.0.0",
            &symbols,
            &[("src/Dep.al", dep.as_str())],
            "",
        );
        let p = prove(&ws, "H3 Use::W", "reaches-ui", &[]);
        assert_eq!(p.answer(), "yes", "{pre:?} {call}: {}", p.raw);
        let g = &p.v["payload"]["result"]["evidence"][0]["routeGuards"];
        assert!(
            g.as_array()
                .is_some_and(|a| a.iter().any(|g| g["condition"] == "GuiAllowed()"
                    && g["routine"] == "D1"
                    && g["line"] == 13
                    && g["evaluated"] == false)),
            "{pre:?}: the dependency's guard: {}",
            p.raw
        );
        let (text, err) = run(&[
            "prove".to_string(),
            ws.to_str().unwrap().to_string(),
            "H3 Use::W".to_string(),
            "reaches-ui".to_string(),
            "--format".to_string(),
            "human".to_string(),
        ]);
        assert!(
            text.contains("GuiAllowed(): must be true, not evaluated (D1 line 13)"),
            "{pre:?}: {text}\n{err}"
        );
    }
}

const H4_DEP_GUID: &str = "38200000-0000-4000-8000-000000000008";

/// The coverage note's dependency: `D4` reads the table (W's loop calls it: a d1 finding in W
/// whose evidence path crosses `D4`); `PRE` is `with L do ` for the undecided form (an
/// undecided `Commit`) and empty for its twin.
const H4_DEP: &str = r#"table 50870 "H4 T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50871 "H4 Dep"
{
    procedure D4()
    var
        L: Record "H4 T";
    begin
        if L.FindFirst() then;
        PRECommit();
    end;
}
"#;

const H4_WS: &str = r#"codeunit 54920 "H4 Use"
{
    procedure W()
    var
        D: Codeunit "H4 Dep";
        I: Integer;
    begin
        for I := 1 to 2 do
            D.D4();
    end;
}
"#;

/// Review (12-08): the coverage note reads the undecided sites of BOTH halves of a cross-app
/// split. Cross-app, `Model::calls` holds only the workspace callers' edges, so a dependency
/// routine's undecided site lived only in the relation's dependency half. `analyze --scope all`
/// (cross-app) reports d1 for `W`'s loop, its path ending in the dependency routine `D4` (the
/// anchor): with `D4`'s undecided `Commit` the finding carries `cappedBy: binding-undecided` and
/// the run's coverage note counts `D4`; its twin (no `with`) has neither.
/// DISCRIMINATION: in `registry::uncertainty_of`, drop the `.chain(&art.
/// dependency_uncertainty_edges_by_from)` (the primary half only) → no cap, no note; this fails.
#[test]
fn coverage_note_a_dependency_routine_with_an_undecided_site_caps_its_finding() {
    for pre in ["with L do ", ""] {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            format!(
                r#"{{"id":"{GUID}","name":"H4","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}],"dependencies":[{{"id":"{H4_DEP_GUID}","name":"H4Dep","publisher":"t","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        std::fs::write(ws.join("src").join("h.al"), H4_WS).unwrap();
        let symbols = format!(
            r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":50870,"Name":"H4 T","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"Codeunits":[{{"Id":50871,"Name":"H4 Dep","Methods":[{{"Name":"D4","Parameters":[]}}]}}],"AppId":"{H4_DEP_GUID}","Name":"H4Dep","Publisher":"t","Version":"1.0.0.0"}}"#
        );
        assert_eq!(H4_DEP.matches("PRE").count(), 1);
        let dep = H4_DEP.replace("PRE", pre);
        crate::symbol_app::write_source_app(
            &ws.join(".alpackages/t_H4Dep_1.0.0.0.app"),
            H4_DEP_GUID,
            "H4Dep",
            "1.0.0.0",
            &symbols,
            &[("src/Dep.al", dep.as_str())],
            "",
        );
        let (raw, err) = run(&[
            "analyze".to_string(),
            ws.to_str().unwrap().to_string(),
            "--scope".to_string(),
            "all".to_string(),
            "--format".to_string(),
            "json".to_string(),
            "--detector".to_string(),
            "d1-db-op-in-loop".to_string(),
        ]);
        let v: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{e}: {raw}\n{err}"));
        let f: Vec<&Value> = v["payload"]["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["detector"] == "d1-db-op-in-loop")
            .collect();
        assert_eq!(
            f.len(),
            1,
            "{pre:?}: precondition: W's loop gives one d1: {raw}"
        );
        // Precondition: the path from W's loop ends in the dependency routine D4 (the JSON prints no
        // evidence path; the operation is its last step). The finding is on W's call (ENG-398).
        assert!(
            f[0]["primaryLocation"]["routineName"] == "W"
                && f[0]["operations"][0]["location"]["routineName"] == "D4"
                && f[0]["operations"][0]["location"]["file"]
                    .as_str()
                    .is_some_and(|p| p.starts_with(&format!("dep:{H4_DEP_GUID}:")))
                && f[0]["rootCause"]
                    .as_str()
                    .is_some_and(|r| r.contains("loop in W")),
            "{pre:?}: precondition: W's loop reaches D4 in the dependency: {raw}"
        );
        let capped = f[0]["confidence"]["cappedBy"]
            .as_array()
            .is_some_and(|a| a.iter().any(|c| c == "binding-undecided"));
        let notes: Vec<&str> = v["diagnostics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d["message"].as_str())
            .filter(|m| m.contains("binding-undecided"))
            .collect();
        if pre.is_empty() {
            assert!(!capped && notes.is_empty(), "twin: no cap, no note: {raw}");
        } else {
            assert!(capped, "undecided: D4's finding is capped: {raw}");
            assert_eq!(notes.len(), 1, "one coverage note: {raw}");
            assert!(notes[0].starts_with("1 routine(s)"), "{}", notes[0]);
        }
    }
}

/// Step-0 shapes: a run decided at run time (`Codeunit.Run(N)`) and a call the overloads leave
/// ambiguous (one candidate commits) may commit the write before them: no firm witness.
#[test]
fn k_dynamic_and_ambiguous_calls_leave_no_firm_write() {
    let f = fixture();
    assert_uncertain(&pending(&f, "TDyn"), "K-Dyn");
    assert_uncertain(&pending(&f, "TAmb"), "K-Amb");
}

#[test]
fn k_outer_a_write_above_a_frame_with_unknown_code_is_no_firm_witness() {
    assert_uncertain(&pending(&fixture(), "TOuter"), "K-Outer");
}

#[test]
fn k_sibling_a_sibling_reaching_unknown_code_has_no_firm_write() {
    assert_uncertain(&pending(&fixture(), "K Subs::TSib"), "K-Sibling");
}

#[test]
fn k_nowrite_own_unknown_code_blocks_a_no() {
    let p = pending(&fixture(), "TNoW");
    assert_eq!(p.answer(), "unknown", "K-NoWrite: {}", p.raw);
}

#[test]
fn k_side_nowrite_a_call_reaching_unknown_code_blocks_a_no() {
    let p = pending(&fixture(), "TSideNoW");
    assert_eq!(p.answer(), "unknown", "K-Side-NoWrite: {}", p.raw);
    assert!(
        p.blockers().contains(&"effects-incomplete")
            && p.raw
                .contains("a call before the site may run unknown code"),
        "K-Side-NoWrite: the blocker names the unknown code: {}",
        p.raw
    );
}

#[test]
fn k_after_a_write_after_unknown_code_stays_firm() {
    let p = pending(&fixture(), "TAfter");
    assert_eq!(p.answer(), "yes", "K-After: {}", p.raw);
}

#[test]
fn k_reconverge_uncertain_path_first_keeps_the_firm_path() {
    let p = pending(&fixture(), "TRec1");
    assert_eq!(
        p.answer(),
        "yes",
        "K-Reconverge (uncertain first): {}",
        p.raw
    );
}

#[test]
fn k_reconverge_firm_path_first_keeps_the_firm_path() {
    let p = pending(&fixture(), "TRec2");
    assert_eq!(p.answer(), "yes", "K-Reconverge (firm first): {}", p.raw);
}

/// An `unknown` commit-between answer that rests on the root's unknown code.
fn assert_cone_unknown(p: &Proved, what: &str) {
    assert_eq!(p.answer(), "unknown", "{what}: {}", p.raw);
    assert!(
        p.blockers().contains(&"cone-unresolved-call"),
        "{what}: the blocker is the cone's unknown code: {}",
        p.raw
    );
}

#[test]
fn k_between_a_unreached_with_unknown_code_is_unknown() {
    let f = fixture();
    assert_cone_unknown(&between(&f, "KaRoot", "KaA", "KaB"), "K(a)");
    // Review J: the human answer says which endpoint is not reached, and claims no search.
    let (text, err) = run(&[
        "prove".to_string(),
        f.ws.to_str().unwrap().to_string(),
        "K Rows::KaRoot".to_string(),
        "commit-between".to_string(),
        "--after".into(),
        site_of("KaA"),
        "--before".into(),
        site_of("KaB"),
        "--format".to_string(),
        "human".to_string(),
    ]);
    assert!(
        text.contains("which the root does not reach") && !text.contains("none was found"),
        "K(a) human: {text}\n{err}"
    );
}

#[test]
fn k_between_a_dead_with_unknown_code_is_unknown() {
    assert_cone_unknown(&between(&fixture(), "KbRoot", "KbA", "KbB"), "K(b)");
}

/// The relation a `commit-between` answer names (`a-dead-under-literals`, …).
fn relation(p: &Proved) -> &str {
    p.v["payload"]["slice"]["relation"].as_str().unwrap_or("")
}

/// Design §4.2: an endpoint dead under the literals the root passes, with unknown code in
/// the root's cone, is `unknown` (the unknown code may reach it), not the relation's `no`.
/// Controls with no unknown code: `no`, by the relation.
/// DISCRIMINATION: drop `"a-dead-under-literals" | "b-dead-under-literals"` from `no_region`
/// in `prove.rs` → the unknown code outside the region is waived, `no`; this fails.
#[test]
fn k_between_dead_under_literals_with_unknown_code_is_unknown() {
    let f = fixture();
    for (root, a, b, rel) in [
        ("KdRoot", "KdA", "KdB", "a-dead-under-literals"),
        ("KfRoot", "KfA", "KfB", "b-dead-under-literals"),
    ] {
        let p = between(&f, root, a, b);
        assert_cone_unknown(&p, root);
        assert_eq!(relation(&p), rel, "{root}: {}", p.raw);
    }
    for (root, a, b, rel) in [
        ("KeRoot", "KeA", "KeB", "a-dead-under-literals"),
        ("KgRoot", "KgA", "KgB", "b-dead-under-literals"),
    ] {
        let p = between(&f, root, a, b);
        assert_eq!(p.answer(), "no", "{root}: {}", p.raw);
        assert_eq!(relation(&p), rel, "{root}: {}", p.raw);
    }
}

#[test]
fn k_between_unreached_with_no_unknown_code_is_refused() {
    let p = between(&fixture(), "KcRoot", "KcA", "KcB");
    assert_eq!(p.answer(), "refused", "K(c): {}", p.raw);
    assert!(
        p.raw.contains("which the root does not reach"),
        "K(c): {}",
        p.raw
    );
}

#[test]
fn k_between_b_never_after_a_with_unknown_code_is_unknown() {
    let f = fixture();
    assert_cone_unknown(&between(&f, "KnRoot", "KnA", "KnB"), "K-never");
    let c = between(&f, "KmRoot", "KmA", "KmB");
    assert_eq!(c.answer(), "no", "K-never control: {}", c.raw);
}

#[test]
fn k_between_not_in_one_build_with_unknown_code_is_unknown() {
    assert_cone_unknown(&between(&fixture(), "KoRoot", "KoA", "KoB"), "K-build");
}

#[test]
fn k_between_prints_b_guards() {
    let f = fixture();
    let mut args = vec![
        "prove".to_string(),
        f.ws.to_str().unwrap().to_string(),
        "K Rows::GbRoot".to_string(),
        "commit-between".to_string(),
        "--after".into(),
        site_of("GbA"),
        "--before".into(),
        site_of("GbB"),
    ];
    let (json, _) = run(&args);
    let v: Value = serde_json::from_str(&json).unwrap_or(Value::Null);
    assert_eq!(v["payload"]["result"]["answer"], "yes", "{json}");
    args.extend(["--format".to_string(), "human".to_string()]);
    let (text, err) = run(&args);
    assert!(
        text.lines()
            .any(|l| l.contains("B guard") && l.contains("Gate()") && l.contains("not evaluated")),
        "the human answer prints B's guard: {text}\n{err}"
    );
}

/// The guards a callers' answer's first firm witness carries.
fn witness_guards(p: &Proved) -> Vec<String> {
    p.v["payload"]["result"]["evidence"][0]["guards"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| {
            assert_eq!(g["evaluated"], false, "{g}");
            g["condition"].as_str().unwrap_or("").to_string()
        })
        .collect()
}

#[test]
fn k_witness_carries_its_write_guard() {
    let p = pending(&fixture(), "TGuardW");
    assert_eq!(p.answer(), "yes", "{}", p.raw);
    assert_eq!(witness_guards(&p), ["Gate()"], "{}", p.raw);
}

#[test]
fn k_witness_carries_its_call_guard() {
    let f = fixture();
    let p = pending(&f, "TGuardC");
    assert_eq!(p.answer(), "yes", "{}", p.raw);
    assert_eq!(witness_guards(&p), ["Gate()"], "{}", p.raw);
    let (text, err) = run(&[
        "prove".to_string(),
        f.ws.to_str().unwrap().to_string(),
        "K Rows::TGuardC".to_string(),
        "callers-have-pending-writes".to_string(),
        "--no-dependents".to_string(),
        "--format".to_string(),
        "human".to_string(),
    ]);
    assert!(
        text.contains("Gate()") && text.contains("not evaluated"),
        "the human answer prints the witness's guard: {text}\n{err}"
    );
}

/// The batch census (12-08): the pending-writes callers' answer reads the relation's
/// unknown-code facts (`View::rel`), in prove and in `explain --callers-context`. In one
/// `alsem batch`, demands share a view, and the driver releases every cell no later demand
/// declares: an undeclared `rel` was gone by the second demand ("rel cell not filled"), and an
/// undeclared `det` the same for explain after prove. Each batch answers, every job as its
/// standalone run.
/// DISCRIMINATION: drop `reads.push(Cell::Rel)` in prove's `resolve` → the first batch panics;
/// drop `Cell::Rel` from explain's `reads.extend` → the second does; drop `Cell::Det` there →
/// the third does; each fails this. The fourth batch (`query` first, the demand that releases
/// the most) panics the same way under the first break, run alone (12-08).
#[test]
fn batch_a_later_pending_writes_demand_keeps_the_relation() {
    use crate::cli_batch_plan::{argv, assert_each_standalone, batch};
    let ws = "tests/r0-corpus/ws-d1-multi-caller";
    let q = "callers-have-pending-writes";
    let prove = |extra: &[&str]| {
        argv(
            &[
                &[
                    "prove",
                    ws,
                    "CallerA",
                    q,
                    "--format",
                    "json",
                    "--deterministic",
                ],
                extra,
            ]
            .concat(),
        )
    };
    let explain = argv(&[
        "explain",
        ws,
        "--routine",
        "CallerA",
        "--callers-context",
        "--format",
        "json",
    ]);
    for jobs in [
        vec![prove(&[]), prove(&["--no-dependents"])],
        vec![prove(&[]), explain.clone()],
        vec![
            argv(&["prove", ws, "CallerA", "may-commit", "--deterministic"]),
            explain,
        ],
        // `query` releases the most (every cell but L4, and Base) before the next demand.
        vec![
            argv(&[
                "query",
                "touches",
                ws,
                "--table",
                "50101",
                "--format",
                "json",
                "--deterministic",
            ]),
            prove(&[]),
        ],
    ] {
        assert_each_standalone(&batch(&jobs), &jobs, None);
    }
}

const S_DEP_GUID: &str = "38200000-0000-4000-8000-000000000009";

/// sol's review of the rebased branch (`review-rebase/sol.md`), its exact inputs, each with a
/// decided twin. P1a: a loop condition that runs unknown code reruns after the earlier pass's
/// insert. P1b: a side call whose only effect is a `Validate` on a symbol-only dependency table
/// (its trigger code nobody read). P2: a candidate write in one arm of the middle frame must
/// not stop the search for the outer frame's firm write.
const S_SRC: &str = r#"table 54960 "S T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 54961 "S Loop"
{
    procedure Main()
    var
        R: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        while Missing.KeepGoing() do begin Target(); R.Insert(); end;
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54962 "S Loop Twin"
{
    procedure Main()
    var
        R: Record "S T";
    begin
        while Gate() do begin Target(); R.Insert(); end;
    end;

    local procedure Gate(): Boolean
    begin
        exit(true);
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54963 "S Side"
{
    procedure Main()
    var
        R: Record "S T";
    begin
        R.Insert(); Side(); Target();
    end;

    local procedure Side()
    var
        D: Record "S Dep T";
    begin
        D.Validate(Amount, 1);
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54964 "S Side Twin"
{
    procedure Main()
    var
        R: Record "S T";
    begin
        R.Insert(); Side(); Target();
    end;

    local procedure Side()
    var
        D: Record "S T";
    begin
        D.Validate(K, 1);
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54965 "S Own Op"
{
    procedure Main()
    var
        R: Record "S T";
        D: Record "S Dep T";
    begin
        R.Insert(); D.Validate(Amount, 1); Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54966 "S Mid"
{
    procedure Outer(Flag: Boolean)
    var
        A: Record "S T";
    begin
        A.Insert(); Middle(Flag);
    end;

    local procedure Middle(Flag: Boolean)
    var
        B: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        if Flag then begin B.Insert(); Missing.DoIt(); end; Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54967 "S Mid Twin"
{
    procedure Outer(Flag: Boolean)
    begin
        Middle(Flag);
    end;

    local procedure Middle(Flag: Boolean)
    var
        B: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        if Flag then begin B.Insert(); Missing.DoIt(); end; Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54968 "S Mid All"
{
    procedure Outer()
    var
        A: Record "S T";
    begin
        A.Insert(); Middle();
    end;

    local procedure Middle()
    var
        B: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        B.Insert(); Missing.DoIt(); Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54969 "S Mid Commit"
{
    trigger OnRun()
    var
        A: Record "S T";
    begin
        A.Insert(); Middle(true);
    end;

    procedure Middle(Flag: Boolean)
    var
        B: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        Commit(); if Flag then begin B.Insert(); Missing.DoIt(); end; Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54971 "S Run Cand"
{
    trigger OnRun()
    begin
        Middle(true);
    end;

    local procedure Middle(Flag: Boolean)
    var
        B: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        if Flag then begin B.Insert(); Missing.DoIt(); end; Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54970 "S Top"
{
    trigger OnRun()
    var
        A: Record "S T";
    begin
        A.Insert(); Upper(true);
    end;

    procedure Upper(Flag: Boolean)
    begin
        Commit(); Middle(Flag);
    end;

    procedure Middle(Flag: Boolean)
    var
        B: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        if Flag then begin B.Insert(); Missing.DoIt(); end; Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54972 "S Repeat"
{
    procedure Main()
    var
        A: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        A.Insert();
        repeat Target(); until Missing.Done();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 54973 "S Sib"
{
    procedure Main()
    var
        A: Record "S T";
    begin
        A.Insert(); OnSib();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnSib()
    begin
    end;
}

codeunit 54974 "S Sib Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib", 'OnSib', '', false, false)]
    local procedure Target()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib", 'OnSib', '', false, false)]
    local procedure SibWriter()
    var
        R: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        R.Insert();
        Missing.DoIt();
    end;
}

codeunit 54975 "S Sib Run"
{
    procedure Main()
    var
        A: Record "S T";
    begin
        A.Insert(); OnSib();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnSib()
    begin
    end;
}

codeunit 54976 "S Sib Run Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Run", 'OnSib', '', false, false)]
    local procedure Target()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Run", 'OnSib', '', false, false)]
    local procedure SibRunner()
    var
        Missing: Codeunit "S Not Loaded";
    begin
        Missing.DoIt();
    end;
}

codeunit 54977 "S Sib Both"
{
    procedure Main()
    var
        A: Record "S T";
    begin
        A.Insert(); OnSib();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnSib()
    begin
    end;
}

codeunit 54978 "S Sib Both Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Both", 'OnSib', '', false, false)]
    local procedure Target()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Both", 'OnSib', '', false, false)]
    local procedure SibRunner()
    var
        Missing: Codeunit "S Not Loaded";
    begin
        Missing.DoIt();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Both", 'OnSib', '', false, false)]
    local procedure SibWriter()
    var
        R: Record "S T";
        Missing: Codeunit "S Not Loaded";
    begin
        R.Insert();
        Missing.DoIt();
    end;
}

codeunit 54979 "S Sib Below"
{
    trigger OnRun()
    var
        A: Record "S T";
    begin
        A.Insert(); OnSib();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnSib()
    begin
    end;
}

codeunit 54980 "S Sib Below Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Below", 'OnSib', '', false, false)]
    local procedure Sub()
    var
        Missing: Codeunit "S Not Loaded";
    begin
        Missing.DoIt(); Target();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Below", 'OnSib', '', false, false)]
    local procedure SibRunner()
    var
        Missing: Codeunit "S Not Loaded";
    begin
        Missing.DoIt();
    end;

    procedure Target()
    begin
    end;
}

codeunit 54981 "S Sib Below Bare"
{
    trigger OnRun()
    begin
        OnSib();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnSib()
    begin
    end;
}

codeunit 54982 "S Sib Below Bare Subs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Below Bare", 'OnSib', '', false, false)]
    local procedure Sub()
    var
        Missing: Codeunit "S Not Loaded";
    begin
        Missing.DoIt(); Target();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"S Sib Below Bare", 'OnSib', '', false, false)]
    local procedure SibRunner()
    var
        Missing: Codeunit "S Not Loaded";
    begin
        Missing.DoIt();
    end;

    procedure Target()
    begin
    end;
}
"#;

/// Fixture S: the workspace, and a symbol-only dependency declaring table `S Dep T`.
fn s_fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"{GUID}","name":"S382","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}],"dependencies":[{{"id":"{S_DEP_GUID}","name":"SDep","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src").join("s.al"), S_SRC).unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"15.0","AppId":"{S_DEP_GUID}","Name":"SDep","Publisher":"t","Version":"1.0.0.0","Tables":[{{"Id":70970,"Name":"S Dep T","Fields":[{{"Id":1,"Name":"No.","TypeDefinition":{{"Name":"Code"}}}},{{"Id":2,"Name":"Amount","TypeDefinition":{{"Name":"Decimal"}}}}]}}]}}"#
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/t_SDep_1.0.0.0.app"),
        S_DEP_GUID,
        "SDep",
        "1.0.0.0",
        &symbols,
    );
    Fixture { _dir: dir, ws }
}

/// Callers' pending writes of `Target` in codeunit `object`, with no dependent app.
fn s_pending(f: &Fixture, object: &str) -> Proved {
    prove(
        &f.ws,
        &format!("{object}::Target"),
        "callers-have-pending-writes",
        &["--no-dependents".to_string()],
    )
}

/// sol P1a: `while Missing.KeepGoing() do begin Target(); R.Insert(); end;`: the condition
/// reruns after the earlier pass's insert and may commit it: no firm witness. The twin (a
/// decided condition) keeps the firm `yes`.
/// DISCRIMINATION: drop the condition's second `may.add` in `pending_writes::walk_node`'s loop
/// arm → `S Loop` answers a firm `yes`; this fails.
#[test]
fn s_loop_a_condition_after_the_earlier_pass_may_commit_its_write() {
    let f = s_fixture();
    assert_uncertain(&s_pending(&f, "S Loop"), "S-Loop");
    let p = s_pending(&f, "S Loop Twin");
    assert_eq!(p.answer(), "yes", "S-Loop-Twin: {}", p.raw);
}

/// sol P1b: `R.Insert(); Side(); Target();` where `Side` only validates a field of a
/// symbol-only dependency table: its trigger code nobody read may commit the insert. The twin
/// (a workspace table, its triggers loaded) keeps the firm `yes`. The own-frame shape (the
/// `Validate` in the caller itself) is a may-clear too.
/// DISCRIMINATION: drop the `open_ops` seed in `UnknownCode::build_counted` → `S Side` answers
/// a firm `yes`; this fails. Drop the `open_ops` extend in `unknown_at` → `S Own Op` answers a
/// firm `yes` (no other path opens it); this fails. Drop the `open_ops` collection in
/// `UnknownFacts::of_counted` → `S Side` answers `yes`; this fails.
#[test]
fn s_side_a_trigger_nobody_read_may_commit_the_write_before_it() {
    let f = s_fixture();
    assert_uncertain(&s_pending(&f, "S Side"), "S-Side");
    assert_uncertain(&s_pending(&f, "S Own Op"), "S-Own-Op");
    let p = s_pending(&f, "S Side Twin");
    assert_eq!(p.answer(), "yes", "S-Side-Twin: {}", p.raw);
}

/// sol P2: `Outer: A.Insert(); Middle(Flag);` / `Middle: if Flag then begin B.Insert();
/// Missing.DoIt(); end; Target();`. When `Flag` is false `A.Insert()` is pending at `Target`
/// and nothing may have committed it: a firm `yes` (master's answer), beside `B.Insert()`'s
/// candidate. The twin without `A.Insert()` stays `unknown` on the candidate alone.
/// DISCRIMINATION: set the candidate's bits back to `PENDING | UNCERTAIN` in
/// `callers_context::eval_pending` (no `CANDIDATE`) → `S Mid` answers `unknown`; this fails.
#[test]
fn s_mid_a_candidate_in_one_arm_keeps_the_search_for_a_firm_write_above() {
    let f = s_fixture();
    let p = s_pending(&f, "S Mid");
    assert_eq!(p.answer(), "yes", "S-Mid: {}", p.raw);
    let (firm, cand) = witnesses(&p);
    assert!(
        firm >= 1 && cand >= 1,
        "S-Mid: A firm, B a candidate: {}",
        p.raw
    );
    assert_uncertain(&s_pending(&f, "S Mid Twin"), "S-Mid-Twin");
}

/// The candidate keeps searching only while the frames above stay firm on some path. A
/// may-clear on every path in the middle frame (`B.Insert(); Missing.DoIt(); Target();`) may
/// commit `A.Insert()` above too: `unknown`, no firm witness. The candidate is settled there
/// (no frame above is evaluated, as before the fix), so `B.Insert()` is the one candidate.
/// DISCRIMINATION: drop `|| rep.may_cleared` from the settled-candidate test in
/// `callers_context::eval_pending` → the answer stays `unknown` (the `may_cleared` bit below
/// makes `A.Insert()` uncertain too), but the walk searches above and lists `A.Insert()` as a
/// second candidate; this fails on the count.
#[test]
fn s_mid_all_a_may_clear_on_every_path_settles_the_candidate() {
    let p = s_pending(&s_fixture(), "S Mid All");
    assert_uncertain(&p, "S-Mid-All");
    assert_eq!(witnesses(&p), (0, 1), "S-Mid-All: B only: {}", p.raw);
}

/// A candidate after a `Commit()` in its own frame (`S Mid Commit`), or below a frame that
/// commits before its call (`S Top`): the write before the Commit is no witness, and the
/// candidate stays pending past it, so its entry (the codeunit's `OnRun`) is counted, as master
/// counts it for the then-firm write.
/// DISCRIMINATION: (1) drop `|| rep.committed` from the settled-candidate test → `S Mid Commit`
/// stops at its own Commit and counts no entry; (2) in `step`, follow a candidate past a stop
/// with `from.ext | e.bits` → `S Top` reads `A.Insert()` above the Commit as firm, a `yes`;
/// (3) return `None` there instead → `S Top` counts no entry; each fails this. `S Run Cand`:
/// an entry reached with the candidate only (no stop on the way) is counted too.
/// DISCRIMINATION: (4) `entry` reads `s.ext & PENDING != 0` instead of `pending_any` →
/// `S Run Cand` counts no entry; this fails.
#[test]
fn s_commit_a_candidate_never_searches_past_a_commit_and_keeps_its_entries() {
    let f = s_fixture();
    for (object, what) in [
        ("S Mid Commit", "S-Mid-Commit"),
        ("S Top", "S-Top"),
        ("S Run Cand", "S-Run-Cand"),
    ] {
        let p = s_pending(&f, object);
        assert_uncertain(&p, what);
        assert_eq!(
            p.v["payload"]["result"]["entries"]["onrun-codeunit"].as_u64(),
            Some(1),
            "{what}: the candidate's entry is counted: {}",
            p.raw
        );
    }
}

/// sol r2 P1: `A.Insert(); repeat Target(); until Missing.Done();`. The `until` condition runs
/// after the body, so on the first pass nothing may have committed `A.Insert()` before
/// `Target`: a firm `yes` (master's answer).
/// DISCRIMINATION: run the `repeat` condition before the body again in
/// `pending_writes::walk_node` (the condition-first `may.add` for every loop kind) → `unknown`;
/// this fails.
#[test]
fn s_repeat_an_until_condition_never_opens_the_first_pass() {
    let p = s_pending(&s_fixture(), "S Repeat");
    assert_eq!(p.answer(), "yes", "S-Repeat: {}", p.raw);
}

/// sol r2 P2: `A.Insert(); OnSib();` where a sibling subscriber writes and runs unknown code.
/// `Target` may run first, with `A.Insert()` pending: a firm `yes` (master's answer). The
/// sibling's write is a candidate and does not stop the search in the publisher's frames.
/// DISCRIMINATION: give the sibling's candidate `PENDING | UNCERTAIN` again in
/// `callers_context::eval_pending` → `unknown`; this fails.
#[test]
fn s_sib_a_sibling_candidate_keeps_the_search_above_the_publisher() {
    let p = s_pending(&s_fixture(), "S Sib Subs");
    assert_eq!(p.answer(), "yes", "S-Sib: {}", p.raw);
    let (firm, cand) = witnesses(&p);
    assert!(
        firm >= 1 && cand >= 1,
        "S-Sib: A firm, the sibling a candidate: {}",
        p.raw
    );
}

/// Fable r2fix P3: the same with a sibling that writes nothing and only runs unknown code,
/// alone (`S Sib Run`) or beside the writing one (`S Sib Both`): `Target` may run first with
/// `A.Insert()` pending: a firm `yes` (master's answer).
/// S-Sib-Both also keeps the writing sibling as a candidate beside `A`'s firm witness. Every
/// row is checked before the test fails, so a proof shows each row's answer.
/// DISCRIMINATION: the write-less sibling sets `UNCERTAIN` again whatever `u_in` →
/// `unknown`; this fails.
#[test]
fn s_sib_run_a_sibling_running_unknown_code_keeps_the_search_above_the_publisher() {
    let f = s_fixture();
    let mut failed = Vec::new();
    for (object, what, want_cand) in [
        ("S Sib Run Subs", "S-Sib-Run", false),
        ("S Sib Both Subs", "S-Sib-Both", true),
    ] {
        let p = s_pending(&f, object);
        let (firm, cand) = witnesses(&p);
        if p.answer() != "yes" || firm < 1 || (want_cand && cand < 1) {
            failed.push(format!(
                "{what}: answer {}, firm {firm}, candidate {cand}: {}",
                p.answer(),
                p.raw
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Fable r2fix P3 #2: unknown code BELOW the target (`Sub: Missing.DoIt(); Target();`) beside a
/// write-less sibling that runs unknown code. `A.Insert()` above the publisher may have been
/// committed: `unknown`, `A` an uncertain witness. With no write above (`S Sib Below Bare`) the
/// path has no candidate, so it counts no entry.
/// DISCRIMINATION: the write-less sibling sets `CANDIDATE` whatever `u_in` (the `u_in` arm in
/// `callers_context`'s publisher block) → `S Sib Below Bare` counts its `OnRun` as an entry;
/// this fails.
#[test]
fn s_sib_below_unknown_code_below_the_target_keeps_the_sibling_uncertain() {
    let f = s_fixture();
    let p = s_pending(&f, "S Sib Below Subs");
    assert_uncertain(&p, "S-Sib-Below");
    let bare = s_pending(&f, "S Sib Below Bare Subs");
    assert_eq!(bare.answer(), "unknown", "S-Sib-Below-Bare: {}", bare.raw);
    assert_eq!(
        bare.v["payload"]["result"]["entries"]["onrun-codeunit"]
            .as_u64()
            .unwrap_or(0),
        0,
        "S-Sib-Below-Bare: no candidate entry: {}",
        bare.raw
    );
}
