//! ENG-266: a platform call is what the resolver bound, never a spelling (design
//! `/work/.al-sem/engine-notes/eng266/design.md` §7). Each test writes inline AL to a temp
//! dir, as `cli_eng246_framework_names.rs` does, and every assertion goes through the CLI.
//!
//! The AL shapes are the alc 18.0.41 probes in `/work/.al-sem/engine-notes/eng266/alc/`
//! (r1a, r1b, r1d, r2b, r2c, r2d, r3a, r3b, r3d, r5a, r6b, r6c, r6d, ws1, ws2, p1, p4); each
//! fixture names the probe it copies. r5aneg (AL0133, AL0122) and r6dneg (four errors against
//! the builtins) are the compiler's side of T15 and T15b: the same locals at the builtin's
//! arity do not compile, so the rows call at the locals' arity.
//!
//! ENG-382 replaced ENG-266's `binding-undecided` routine mark: a listed platform spelling the
//! resolver could not bind (here: always inside `with`, or in an extension whose base is not
//! loaded) is unknown code, the platform call or an unknown user procedure, and it gives no
//! platform fact. Where a row needs an answer that depends on it, it asserts `unknown` and that
//! the answer rests on unknown code (an unknown-code blocker, or a candidate witness after
//! unknown code: [`Proved::rests_on_unknown_code`]). A row whose answer moved says why in its
//! doc ("ENG-382: ..."). The coverage note `binding-undecided` is kept (the registry's note).
//!
//! Each row's red proof is the break of design §7's red-proof table; the test doc names it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const MARK: &str = "binding-undecided";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `root/ws/app.json` and `root/ws/src/<file>`; `deps` is the dependencies JSON array
/// (`""` for none).
fn write_ws(root: &Path, guid: &str, name: &str, files: &[(&str, &str)], deps: &str) -> PathBuf {
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    let deps = if deps.is_empty() {
        String::new()
    } else {
        format!(r#","dependencies":{deps}"#)
    };
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"{guid}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}]{deps}}}"#
        ),
    )
    .unwrap();
    for (file, text) in files {
        std::fs::write(ws.join("src").join(file), text).unwrap();
    }
    ws
}

fn alsem(args: &[&str]) -> (String, String) {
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

fn json_of(args: &[&str]) -> (Value, String) {
    let (out, err) = alsem(args);
    let v = serde_json::from_str(&out)
        .unwrap_or_else(|e| panic!("{args:?}: {e}\nstdout: {out}\nstderr: {err}"));
    (v, out)
}

fn ws_str(ws: &Path) -> &str {
    ws.to_str().unwrap()
}

/// One `prove` answer: the JSON document and its text.
struct Proved {
    v: Value,
    raw: String,
}

impl Proved {
    fn answer(&self) -> &str {
        self.v["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or("?")
    }

    fn blockers(&self) -> BTreeSet<String> {
        self.v["payload"]["result"]["blockedBy"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b["kind"].as_str().map(str::to_string))
            .collect()
    }

    /// The answer's own payload names the mark; the run's `coverage` diagnostic lists every
    /// marked routine of the workspace, so it is not read here. ENG-382: no answer names it any
    /// more; kept so a decided row still proves it.
    fn marked(&self) -> bool {
        self.v["payload"].to_string().contains(MARK)
    }

    /// ENG-382: the answer rests on unknown code: a blocker of an unknown-code kind, or a
    /// candidate witness after unknown code.
    fn rests_on_unknown_code(&self) -> bool {
        const KINDS: [&str; 6] = [
            "only-open",
            "unresolved-callsite",
            "effects-incomplete",
            "region-unresolved-call",
            "cone-unresolved-call",
            "unrecognized-guard",
        ];
        let b = self.blockers();
        KINDS.iter().any(|k| b.contains(*k))
            || self.v["payload"]["result"]["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|w| w["afterUnknownCode"] == true)
    }

    /// The text of `payload.result.stopped` (callers questions).
    fn stopped(&self) -> String {
        self.v["payload"]["result"]["stopped"].to_string()
    }
}

fn prove_with(ws: &Path, routine: &str, question: &str, extra: &[&str]) -> Proved {
    let mut args = vec!["prove", ws_str(ws), routine, question];
    args.extend_from_slice(extra);
    let (v, raw) = json_of(&args);
    Proved { v, raw }
}

fn prove(ws: &Path, routine: &str, question: &str) -> Proved {
    prove_with(ws, routine, question, &[])
}

/// `answer` is "unknown" and rests on unknown code (ENG-382: no mark any more).
fn assert_undecided(p: &Proved, what: &str) {
    assert_eq!(p.answer(), "unknown", "{what}: {}", p.raw);
    assert!(
        p.rests_on_unknown_code(),
        "{what}: rests on unknown code: {}",
        p.raw
    );
}

/// The same answer as the control, and no mark.
fn assert_decided(p: &Proved, want: &str, what: &str) {
    assert_eq!(p.answer(), want, "{what}: {}", p.raw);
    assert!(!p.marked(), "{what}: no {MARK}: {}", p.raw);
}

/// `digest <ws> --routine <r>` (JSON), its payload as text (the run's `coverage` diagnostic
/// lists every marked routine of the workspace, so it is left out).
fn digest(ws: &Path, routine: &str) -> String {
    json_of(&["digest", ws_str(ws), "--routine", routine]).0["payload"].to_string()
}

/// `digest <ws> --file <f>` (JSON), its payload as text.
fn digest_file(ws: &Path, file: &str) -> String {
    json_of(&["digest", ws_str(ws), "--file", file]).0["payload"].to_string()
}

fn human(ws: &Path, cmd: &str, routine: &str) -> String {
    let (out, err) = alsem(&[cmd, ws_str(ws), "--routine", routine, "--format", "human"]);
    assert!(!out.is_empty(), "{cmd} {routine}: no output; stderr: {err}");
    out
}

/// `fingerprint <ws> --routine <r> --format json`: the document's `payload` and every fact of
/// every block (the families' facts, and each `dispatch` entry as an `execute` fact: fingerprint
/// lists the execute facts there, not under a family). The payload, not the whole document: the
/// run's coverage diagnostic names every marked routine of the workspace (r2 P3-1).
fn fingerprint(ws: &Path, routine: &str) -> (String, Vec<Value>) {
    let (v, _) = json_of(&[
        "fingerprint",
        ws_str(ws),
        "--routine",
        routine,
        "--format",
        "json",
    ]);
    let mut facts = Vec::new();
    for b in v["payload"]["blocks"].as_array().into_iter().flatten() {
        for f in b["families"].as_array().into_iter().flatten() {
            for r in f["resources"].as_array().into_iter().flatten() {
                facts.extend(r["facts"].as_array().into_iter().flatten().cloned());
            }
        }
        for side in ["resolved", "unresolved"] {
            for d in b["dispatch"][side].as_array().into_iter().flatten() {
                let mut d = d.clone();
                d["op"] = "execute".into();
                facts.push(d);
            }
        }
    }
    (v["payload"].to_string(), facts)
}

/// `alsem graph <ws>`: every edge as `(caller, callee, kind)`, each node named
/// `Object::Member` (an object node by its object name alone).
fn graph(ws: &Path) -> BTreeSet<(String, String, String)> {
    let (out, err) = alsem(&["graph", ws_str(ws)]);
    let lines: Vec<Value> = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}\nstderr: {err}")))
        .collect();
    let mut names = BTreeMap::new();
    for l in lines.iter().filter(|l| l["t"] == "node") {
        let v = &l["v"];
        let object = v["objectName"].as_str().unwrap_or("?");
        let name = match v["memberName"].as_str() {
            Some(m) => format!("{object}::{m}"),
            None => object.to_string(),
        };
        names.insert(v["id"].as_str().unwrap_or("?").to_string(), name);
    }
    let name = |id: &Value| {
        let id = id.as_str().unwrap_or("?");
        names.get(id).cloned().unwrap_or_else(|| id.to_string())
    };
    lines
        .iter()
        .filter(|l| l["t"] == "edge")
        .map(|l| {
            let v = &l["v"];
            (
                name(&v["caller"]),
                name(&v["callee"]),
                v["kind"].as_str().unwrap_or("?").to_string(),
            )
        })
        .collect()
}

fn edges_from<'g>(
    g: &'g BTreeSet<(String, String, String)>,
    caller: &'g str,
) -> impl Iterator<Item = &'g (String, String, String)> + 'g {
    g.iter().filter(move |(c, _, _)| c == caller)
}

/// The 1-based line of the line of `src` ending with `// <tag>`.
fn line_of(src: &str, tag: &str) -> usize {
    let marker = format!("// {tag}");
    src.lines()
        .position(|l| l.trim_end().ends_with(&marker))
        .unwrap_or_else(|| panic!("no line marked {tag}"))
        + 1
}

/// `src` with every `with L do ` removed, on the same lines: the unmarked control.
fn without_with(src: &str) -> String {
    assert!(
        src.contains("with L do "),
        "precondition: the fixture has a `with`"
    );
    src.replace("with L do ", "")
}

// ---------------------------------------------------------------------------
// The marked fixture (M1-M4, M6-M8, M10, M12-M14, T3(b)): every mark comes from a listed
// bare name inside `with L do` (r3a, alc: warning AL0606). The control is the same text with
// the `with`s removed, line for line, under the same app id (so ids and fingerprints match).
// ENG-639: the marks rely on a depth-2 `with L do with L do` staying Unsure (a single `with`
// on a table without the name now binds the outer scope); a card that decides nested withs
// must move them. The `Codeunit.Run` mark stays single: with-binding never touches ObjectRun.
// (`Commit` has its own shape and rule and would stay undecided in a single `with` too; its
// marks are nested only to keep one shape.)
// ---------------------------------------------------------------------------

const M_GUID: &str = "e2660000-0000-4000-8000-0000000000a1";

const M_SRC: &str = r#"table 50700 "M T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50701 "M T2"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50703 "M Rows"
{
    // M1 (r3a): each listed call inside the `with` is undecided.
    procedure InWith()
    var
        L: Record "M T";
    begin
        L.Insert();
        with L do with L do begin
            Message('x');
            if Confirm('q') then;
            Commit();
        end;
    end;

    // M1 (r4 item 1): a decided commit before an undecided Error.
    procedure BeforeError()
    var
        L: Record "M T";
    begin
        Commit();
        with L do with L do Error('x');
    end;

    // M2: the commit that would clear the pending write is undecided. The helpers the
    // callers questions start from are `local`, so no outside caller blocks the control.
    procedure PendingCaller()
    var
        L: Record "M T";
    begin
        L.Insert();
        with L do with L do Commit();
        Helper2();
    end;

    local procedure Helper2()
    begin
    end;

    // M3: the walk up from Helper3 passes the marked Mid3.
    procedure A3()
    var
        L: Record "M T";
    begin
        L.Insert();
        Mid3();
    end;

    procedure Mid3()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
        Helper3();
    end;

    local procedure Helper3()
    begin
    end;

    // M4, M6, M7: Mid4's Message is decided; Mid4 is marked by the Clear.
    procedure R4()
    begin
        Mid4();
    end;

    procedure Mid4()
    var
        L: Record "M T";
        N: Integer;
    begin
        Message('x');
        with L do with L do Clear(N);
    end;

    // M8: d34's shape.
    procedure LoopCommit()
    var
        L: Record "M T";
        I: Integer;
    begin
        for I := 1 to 3 do
            with L do with L do Commit();
    end;

    // M10: the only write is in the marked side cone Mid10.
    procedure A10()
    begin
        Mid10();
        Helper10();
    end;

    procedure Mid10()
    var
        L: Record "M T";
        L2: Record "M T2";
        N: Integer;
    begin
        with L do with L do Clear(N);
        L2.Insert();
    end;

    local procedure Helper10()
    begin
    end;

    // M12: a route A12 -> Mid12 -> B, Mid12 marked and committing.
    procedure A12()
    var
        L: Record "M T";
    begin
        L.Insert(); // M12A
        Mid12();
        L.Modify(); // M12B
    end;

    procedure Mid12()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
        Commit();
    end;

    // M12W (ENG-595): M12 with the commit itself inside the `with`.
    procedure A12W()
    var
        L: Record "M T";
    begin
        L.Insert(); // M12WA
        Mid12W();
        L.Modify(); // M12WB
    end;

    procedure Mid12W()
    var
        L: Record "M T";
    begin
        with L do with L do Commit();
    end;

    // M13: the other callers questions through a marked caller.
    procedure Mid13()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
        if GuiAllowed then
            Helper13();
        asserterror Helper13();
    end;

    procedure Helper13()
    begin
    end;

    // M14: four paths to one Message (more than the three a witness lists), and a marked
    // routine in R14's cone off every witness path.
    procedure R14()
    begin
        P14a();
        P14b();
        P14c();
        P14d();
        Off14();
    end;

    procedure P14a()
    begin
        Leaf14();
    end;

    procedure P14b()
    begin
        Leaf14();
    end;

    procedure P14c()
    begin
        Leaf14();
    end;

    procedure P14d()
    begin
        Leaf14();
    end;

    procedure Leaf14()
    begin
        Message('x');
    end;

    procedure Off14()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
    end;

    // M15: the queried routine itself is marked (`local`; its caller's decided commit stops
    // the walk, so no outside caller blocks).
    procedure A15()
    begin
        Commit();
        Mid15();
    end;

    local procedure Mid15()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
    end;

    // M16: between A and B a marked callee that commits nothing (no commit row and no
    // route, so only the region cone's mark read can stop a "no").
    procedure A16()
    var
        L: Record "M T";
    begin
        L.Insert(); // M16A
        Mid16();
        L.Modify(); // M16B
    end;

    procedure Mid16()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
    end;

    // T3(b): a bare StartSession inside `with` (r3a).
    procedure StartInWith(CuId: Integer)
    var
        L: Record "M T";
        Id: Integer;
    begin
        with L do with L do StartSession(Id, CuId);
        Target3();
    end;

    procedure Target3()
    begin
    end;

    // M17 (sol r3 P1-1): an undecided `Error` makes B look dead; `L`'s procedure may return.
    procedure A17()
    var
        L: Record "M T";
    begin
        L.Insert(); // M17A
        with L do with L do Error('x');
        Commit();
        L.Modify(); // M17B
    end;

    // M18 (sol r3 P1-2): A inside an undecided checked run, B after it.
    procedure R18()
    var
        L: Record "M T";
    begin
        with L do if Codeunit.Run(Codeunit::"M Run18") then;
        L.Modify(); // M18B
    end;

    // M20 (sol r3 P3): the queried `Mid20` is marked; its caller inserts before the call.
    procedure A20()
    var
        L: Record "M T";
    begin
        L.Insert();
        Mid20();
    end;

    local procedure Mid20()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
    end;
}

codeunit 50711 "M Run18"
{
    trigger OnRun()
    var
        L: Record "M T";
    begin
        L.Insert(); // M18A
    end;
}

// M19 (sol r3 P1-4): the marked sibling subscriber `SubA19` writes; `SubB19` is asked.
codeunit 50712 "M Ev19"
{
    procedure Raise19()
    begin
        OnEv19();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnEv19()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"M Ev19", 'OnEv19', '', false, false)]
    local procedure SubA19()
    var
        L: Record "M T";
        N: Integer;
    begin
        with L do with L do Clear(N);
        L.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"M Ev19", 'OnEv19', '', false, false)]
    local procedure SubB19()
    begin
    end;
}
"#;

/// The marked workspace and its control, each in its own temp dir.
fn m_pair() -> (tempfile::TempDir, PathBuf, tempfile::TempDir, PathBuf) {
    let a = tempfile::tempdir().unwrap();
    let marked = write_ws(a.path(), M_GUID, "M266", &[("m.al", M_SRC)], "");
    let b = tempfile::tempdir().unwrap();
    let control = write_ws(
        b.path(),
        M_GUID,
        "M266",
        &[("m.al", without_with(M_SRC).as_str())],
        "",
    );
    (a, marked, b, control)
}

/// M1 (prove admission and the coverage reason): in `InWith` the `Message`, `Confirm` and
/// `Commit` inside `with L do` are undecided, so `reaches-ui` and `may-commit` read unknown,
/// not yes; in `BeforeError` the decided commit precedes an undecided `Error`, so
/// `commits-on-success-path` reads unknown. Control (no `with`): yes, yes, yes (HEAD's
/// answer for a commit before a decided `Error`; a conditional one reads unknown on HEAD
/// already, so it could not show the mark).
///
/// Red: "the walk never sets binding_undecided" and "admit witnesses from marked routines"
/// give back yes.
#[test]
fn m1_prove_admits_no_witness_from_a_marked_routine() {
    let (_a, marked, _b, control) = m_pair();
    for (q, routine, want) in [
        ("reaches-ui", "M Rows::InWith", "yes"),
        ("may-commit", "M Rows::InWith", "yes"),
        ("commits-on-success-path", "M Rows::BeforeError", "yes"),
    ] {
        assert_decided(&prove(&control, routine, q), want, &format!("control {q}"));
        let p = prove(&marked, routine, q);
        assert_undecided(&p, q);
        assert!(p.rests_on_unknown_code(), "{q}: {}", p.raw);
    }
}

/// M2 (callers `eval`): `PendingCaller` inserts, then commits inside `with`, then calls
/// `Helper2`. Whether the write is still pending depends on the undecided `Commit`: unknown,
/// blocked binding-undecided. Control: the commit is decided: no.
///
/// Red: "no block for a marked caller" gives no.
#[test]
fn m2_callers_with_an_undecided_commit_are_unknown() {
    let (_a, marked, _b, control) = m_pair();
    let q = "callers-have-pending-writes";
    assert_decided(&prove(&control, "M Rows::Helper2", q), "no", "control");
    let p = prove(&marked, "M Rows::Helper2", q);
    assert_undecided(&p, "marked");
    assert!(p.rests_on_unknown_code(), "{}", p.raw);
}

/// M3 (§3.2 up): `A3` inserts and calls `Mid3`, which is marked and calls `Helper3`. The
/// walk up from `Helper3` passes `Mid3`: unknown. Control (`Mid3` unmarked): yes.
///
/// Red: "no block for a marked caller" gives yes.
#[test]
fn m3_callers_walk_through_a_marked_caller_is_unknown() {
    let (_a, marked, _b, control) = m_pair();
    let q = "callers-have-pending-writes";
    assert_decided(&prove(&control, "M Rows::Helper3", q), "yes", "control");
    assert_undecided(&prove(&marked, "M Rows::Helper3", q), "marked");
}

/// M4 (§3.2 down: admission and coverage): `R4` calls `Mid4`, whose `Message` is decided but
/// which is marked. The witness's path passes `Mid4`: `reaches-ui` unknown; nothing commits,
/// yet `may-commit` reads unknown through the coverage. Control: yes / no.
/// ENG-595: the `Message` is before the `with` in a clean parse, so `reaches-ui` reads yes
/// (the witness ran before the undecided code); `may-commit` stays unknown.
///
/// Red: "admit witnesses from marked routines" gives `reaches-ui` yes; "the coverage reason
/// omitted" gives `may-commit` no.
#[test]
fn m4_a_marked_callee_reaches_its_root() {
    let (_a, marked, _b, control) = m_pair();
    assert_decided(
        &prove(&control, "M Rows::R4", "reaches-ui"),
        "yes",
        "control ui",
    );
    assert_decided(
        &prove(&control, "M Rows::R4", "may-commit"),
        "no",
        "control commit",
    );
    // ENG-595: `Mid4`'s `Message` comes before its `with` and the file parses clean, so it is
    // the platform's: the witness stands (it ran before the undecided `Clear`).
    let ui = prove(&marked, "M Rows::R4", "reaches-ui");
    assert_eq!(ui.answer(), "yes", "reaches-ui: {}", ui.raw);
    assert_undecided(&prove(&marked, "M Rows::R4", "may-commit"), "may-commit");
}

/// M6 (listing label). ENG-382 (design §2): `Mid4`'s `with` holds unknown code (its
/// `Clear`), so `digest` and `explain` of `R4` name `binding-undecided` as the coverage
/// reason. Control: no reason. ENG-595: `Mid4`'s `Message` is before the `with` (in a clean
/// parse), so the `UI_MESSAGE` row is listed on both sides (it read undecided before).
///
/// Red: "drop the coverage reason".
#[test]
fn m6_digest_and_explain_label_the_marked_row() {
    let (_a, marked, _b, control) = m_pair();
    let d = digest(&marked, "M Rows::R4");
    assert!(d.contains("UI_MESSAGE") && d.contains(MARK), "{d}");
    let c = digest(&control, "M Rows::R4");
    assert!(
        c.contains("UI_MESSAGE") && !c.contains(MARK),
        "control: {c}"
    );
    let h = human(&marked, "digest", "M Rows::R4");
    assert!(h.contains(MARK), "{h}");
    assert!(!human(&control, "digest", "M Rows::R4").contains(MARK));
    let (e, _) = alsem(&[
        "explain",
        ws_str(&marked),
        "--routine",
        "M Rows::R4",
        "--format",
        "json",
    ]);
    assert!(e.contains(MARK), "explain: {e}");
    let (e, _) = alsem(&[
        "explain",
        ws_str(&control),
        "--routine",
        "M Rows::R4",
        "--format",
        "json",
    ]);
    assert!(!e.contains(MARK), "explain control: {e}");
}

/// M7 (coverage): `fingerprint` of `R4` names `binding-undecided` (its coverage is partial).
/// ENG-595: `Mid4`'s `Message` is before its `with` in a clean parse, so it is the
/// platform's and R4 has its UI fact, as the control does (ENG-382 read it undecided: no
/// fact). A `policy check` rule that
/// R4 has no `Confirm`, under `requireCoverage: complete` and `onUnknown: fail-closed`, is
/// not satisfied (a coverage finding); the control satisfies it (no finding).
///
/// Red: "the coverage reason omitted" (the fingerprint names no mark, the policy is
/// satisfied).
#[test]
fn m7_fingerprint_and_policy_read_the_coverage() {
    let (_a, marked, _b, control) = m_pair();
    let (raw, facts) = fingerprint(&marked, "M Rows::R4");
    let (craw, cfacts) = fingerprint(&control, "M Rows::R4");
    // `raw` is the payload: R4's own coverage, not the run's coverage diagnostic.
    assert!(raw.contains(MARK), "{raw}");
    assert!(!craw.contains(MARK), "control: {craw}");
    assert!(
        !cfacts.is_empty(),
        "precondition: the control's facts: {craw}"
    );
    assert!(!facts.is_empty(), "the Message's platform fact: {raw}");

    const POLICY: &str = r#"version: 1
defaults:
  onUnknown: fail-closed
  requireCoverage: complete
rules:
  - id: r4-no-confirm
    title: "R4 asks no confirmation"
    severity: high
    when:
      routine.name: "R4"
      capability.op: ui-confirm
"#;
    let findings = |ws: &Path| -> Vec<Value> {
        let policy = ws.parent().unwrap().join("policy.yaml");
        std::fs::write(&policy, POLICY).unwrap();
        let (v, _) = json_of(&[
            "policy",
            "check",
            ws_str(ws),
            "--policy",
            policy.to_str().unwrap(),
            "--single-app",
            "--format",
            "json",
            "--deterministic",
        ]);
        v["findings"].as_array().cloned().unwrap_or_default()
    };
    let c = findings(&control);
    assert!(c.is_empty(), "control: R4 has no Confirm: {c:?}");
    let m = findings(&marked);
    assert!(
        m.iter().any(|f| f["detector"] == "policy-r4-no-confirm"),
        "marked: the rule is not satisfied: {m:?}"
    );
}

/// The analyze findings of `detector` on routine `routine`.
fn findings_of(ws: &Path, detector: &str, routine: &str) -> (Vec<Value>, String) {
    let (v, raw) = json_of(&[
        "analyze",
        ws_str(ws),
        "--format",
        "json",
        "--detector",
        detector,
    ]);
    let f = v["payload"]["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["detector"] == detector && f["primaryLocation"]["routineName"] == routine)
        .cloned()
        .collect();
    (f, raw)
}

/// M8 (the coverage note, outside the ids): a `Commit` in a loop inside `with` (d34).
/// ENG-382 (design §2): that `Commit` is unknown code, no platform commit, so d34 reports no
/// finding there (the control, without `with`, reports one). The run's coverage note (a
/// `coverage` diagnostic) lists `LoopCommit` by its STABLE id (digest's `routine.stableId`),
/// never by the internal id a finding's `primaryLocation.routineId` carries (read from the
/// control's finding; both workspaces give `LoopCommit` the same stable id); the control has
/// no such note.
///
/// Red: "`note_binding_undecided` returns `None`" (no coverage note); "list the internal ids"
/// (the note holds the internal id, not the stable one).
#[test]
fn m8_a_detector_finding_carries_the_note_outside_its_ids() {
    let (_a, marked, _b, control) = m_pair();
    let d = "d34-commit-in-loop";
    let (c, craw) = findings_of(&control, d, "LoopCommit");
    let (m, raw) = findings_of(&marked, d, "LoopCommit");
    assert_eq!(c.len(), 1, "precondition: the control's finding: {c:?}");
    assert!(m.is_empty(), "no platform commit, no finding: {raw}");
    assert!(
        coverage_notes(&craw).is_empty(),
        "control: no coverage note: {craw}"
    );
    let notes = coverage_notes(&raw);
    assert_eq!(notes.len(), 1, "one coverage note: {raw}");
    let (dv, draw) = json_of(&["digest", ws_str(&marked), "--routine", "M Rows::LoopCommit"]);
    let stable = routine_stable_id(&dv).unwrap_or_else(|| panic!("a stableId: {draw}"));
    let (cv, _) = json_of(&[
        "digest",
        ws_str(&control),
        "--routine",
        "M Rows::LoopCommit",
    ]);
    assert_eq!(
        routine_stable_id(&cv).as_deref(),
        Some(stable.as_str()),
        "precondition: one stable id in both workspaces"
    );
    let internal = c[0]["primaryLocation"]["routineId"]
        .as_str()
        .unwrap_or_else(|| panic!("an internal routineId: {}", c[0]));
    assert_ne!(stable, internal, "precondition: the two ids differ");
    assert!(notes[0].contains(&stable), "lists LoopCommit: {}", notes[0]);
    assert!(!notes[0].contains(internal), "no internal id: {}", notes[0]);
}

/// The messages of an `analyze` JSON's `coverage` diagnostics that name the mark.
fn coverage_notes(raw: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(raw).unwrap();
    v["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["code"] == "DIAG-coverage")
        .filter_map(|d| d["message"].as_str())
        .filter(|m| m.contains(MARK))
        .map(str::to_string)
        .collect()
}

/// The first `routine.stableId` in a digest document.
fn routine_stable_id(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => m
            .get("routine")
            .and_then(|r| r["stableId"].as_str())
            .map(str::to_string)
            .or_else(|| m.values().find_map(routine_stable_id)),
        Value::Array(a) => a.iter().find_map(routine_stable_id),
        _ => None,
    }
}

/// M10 (side cone, yes direction): `A10` calls `Mid10` (marked, holding the only write), then
/// `Helper10`. The write sits in a marked side cone: unknown, not yes. Control: yes.
///
/// Red: "do not read the callee's coverage where its cone is read" gives yes.
#[test]
fn m10_a_marked_side_cone_blocks_a_yes() {
    let (_a, marked, _b, control) = m_pair();
    let q = "callers-have-pending-writes";
    assert_decided(&prove(&control, "M Rows::Helper10", q), "yes", "control");
    assert_undecided(&prove(&marked, "M Rows::Helper10", q), "marked");
}

/// M12 (`commit_between`, route and side cone): `A12` inserts (A), calls `Mid12` (marked,
/// committing), then modifies (B). The commit row reads the label `binding-undecided` (and is
/// blocked), not committed or pending. Control: no mark in the answer.
/// ENG-595: `Mid12`'s `Commit` follows its `with` in a clean parse, so it is decided: the
/// control's answer. `A12W`/`Mid12W` (the `Commit` inside the `with`) keep the undecided row.
///
/// Red: "the same in `commit_between`".
#[test]
fn m12_commit_between_reads_the_mark() {
    let (_a, marked, _b, control) = m_pair();
    let a = format!("m.al:{}", line_of(M_SRC, "M12A"));
    let b = format!("m.al:{}", line_of(M_SRC, "M12B"));
    let args = ["--after", a.as_str(), "--before", b.as_str()];
    let c = prove_with(&control, "M Rows::A12", "commit-between", &args);
    assert!(!c.rests_on_unknown_code(), "control: {}", c.raw);
    assert_ne!(c.answer(), "?", "precondition: answered: {}", c.raw);
    let m = prove_with(&marked, "M Rows::A12", "commit-between", &args);
    // ENG-595: `Mid12`'s commit is after its `with` in a clean parse, so it is the platform's:
    // the control's answer. The undecided commit: `A12W` below.
    assert_eq!(m.answer(), c.answer(), "marked: {}", m.raw);
    let a = format!("m.al:{}", line_of(M_SRC, "M12WA"));
    let b = format!("m.al:{}", line_of(M_SRC, "M12WB"));
    let args = ["--after", a.as_str(), "--before", b.as_str()];
    let c = prove_with(&control, "M Rows::A12W", "commit-between", &args);
    assert!(!c.rests_on_unknown_code(), "control W: {}", c.raw);
    assert_ne!(c.answer(), "?", "precondition: answered: {}", c.raw);
    let m = prove_with(&marked, "M Rows::A12W", "commit-between", &args);
    // ENG-382: no mark; the undecided commit is unknown code in the region.
    assert_undecided(&m, "marked W");
}

/// M16 (`commit_between`, a marked callee in a region cone): `A16` inserts (A), calls `Mid16`,
/// then modifies (B). `Mid16` commits nothing and is marked by its `Clear` inside `with`: no
/// commit row and no route through it (M12's route label cannot fire), so the "no" rests on
/// `Mid16`'s absence of a commit. Control (`Mid16` unmarked): no. Marked: unknown, blocked
/// binding-undecided.
///
/// Red: "no mark read for a callee the region cone visits" (`commit_between`'s `cone`) gives no.
#[test]
fn m16_commit_between_reads_a_marked_callee_in_the_cone() {
    let (_a, marked, _b, control) = m_pair();
    let a = format!("m.al:{}", line_of(M_SRC, "M16A"));
    let b = format!("m.al:{}", line_of(M_SRC, "M16B"));
    let args = ["--after", a.as_str(), "--before", b.as_str()];
    let c = prove_with(&control, "M Rows::A16", "commit-between", &args);
    assert_decided(&c, "no", "control");
    let m = prove_with(&marked, "M Rows::A16", "commit-between", &args);
    assert_undecided(&m, "marked");
    assert!(m.rests_on_unknown_code(), "{}", m.raw);
}

/// M13 (`eval`'s per-question branches): `Mid13` runs `Clear` inside `with` (unknown code),
/// then calls `Helper13` under `if GuiAllowed then` and under `asserterror`. ENG-382: the
/// routine mark is gone; unknown code before the calls cannot undo an `asserterror` or a guard,
/// so each answer is the control's. Blockers: `callers-intercept-errors` has the control's;
/// `callers-may-run-noninteractive` lacks the control's `unresolved-background-target` (T3's
/// start, unknown code here: see t3b). ENG-595: on a clean parse the `GuiAllowed` outside the
/// `with` is the platform's, so no `unrecognized-guard` (ENG-431 read it undecided).
///
/// Weaker than the design row: the control's answers are not pinned (HEAD's are read under
/// "publication data not loaded" too).
#[test]
fn m13_other_callers_questions_block_on_a_marked_caller() {
    let (_a, marked, _b, control) = m_pair();
    for q in ["callers-intercept-errors", "callers-may-run-noninteractive"] {
        let c = prove(&control, "M Rows::Helper13", q);
        let m = prove(&marked, "M Rows::Helper13", q);
        assert_eq!(m.answer(), c.answer(), "{q}: {}\ncontrol: {}", m.raw, c.raw);
        let mut want = c.blockers();
        if q == "callers-may-run-noninteractive" {
            // `StartInWith`'s `StartSession` is inside its `with`: undecided, no background start.
            assert!(want.remove("unresolved-background-target"), "{}", c.raw);
            // ENG-595: no `unrecognized-guard` any more. The file parses clean, so the tree is
            // trusted: the `GuiAllowed` after the `with` is the platform's (alc reads it so),
            // not undecided as under ENG-431. A recovered parse: `..._after_a_parse_error` below.
        }
        assert_eq!(m.blockers(), want, "{q}: {}", m.raw);
    }
}

/// M13 after a parse error (ENG-595): the same `M_SRC` with one broken procedure added, so
/// the file's parse recovers from an error and the tree is not trusted alone. `Mid13`'s
/// `with` token then makes the calls after it `Unknown`: the `GuiAllowed` reads undecided
/// (`unrecognized-guard`) and the answer is unknown. Control: the clean `M_SRC` (m13).
///
/// Red: count the scan on a clean parse too (`extract.rs` `WithCtx::for_routine`) → m13
/// fails; never count it → this test fails.
#[test]
fn m13_other_callers_questions_after_a_parse_error() {
    let at = "    procedure Helper13()";
    assert_eq!(M_SRC.matches(at).count(), 1, "precondition: one Helper13");
    let broken = M_SRC.replace(
        at,
        "    procedure Broken13()\n    var\n        X: Integer;\n    begin\n        X := ;\n    end;\n\n    procedure Helper13()",
    );
    let a = tempfile::tempdir().unwrap();
    let ws = write_ws(a.path(), M_GUID, "M266", &[("m.al", broken.as_str())], "");
    let (_b, clean, _c, _) = m_pair();
    let q = "callers-may-run-noninteractive";
    let c = prove(&clean, "M Rows::Helper13", q);
    assert!(
        !c.blockers().contains("unrecognized-guard"),
        "clean: {}",
        c.raw
    );
    let m = prove(&ws, "M Rows::Helper13", q);
    assert_eq!(m.answer(), "unknown", "{}", m.raw);
    assert!(m.blockers().contains("unrecognized-guard"), "{}", m.raw);
}

/// `commit-between` of `routine` from the site tagged `a` to the one tagged `b` (both in `m.al`).
fn between(ws: &Path, routine: &str, a: &str, b: &str) -> Proved {
    let a = format!("m.al:{}", line_of(M_SRC, a));
    let b = format!("m.al:{}", line_of(M_SRC, b));
    prove_with(
        ws,
        routine,
        "commit-between",
        &["--after", a.as_str(), "--before", b.as_str()],
    )
}

/// M17 (sol r3 P1-1): `A17` inserts (A), then `with L do Error('x')`, a commit and B. Control:
/// the decided `Error` makes B dead, so "no". Marked: `Error` may be `L`'s procedure, which
/// returns, so B may run after the commit: unknown, blocked binding-undecided. ENG-595: the
/// commit itself is outside the `with` (a clean parse), so it is decided: B, when reached,
/// follows it: yes.
///
/// Not a red proof of `between_result`'s root-mark blocker: with that blocker off the answer
/// stays unknown (X1 green), because the region code already blocks this shape (the marked
/// `A17` as a region routine, and the commit row through it). It pins the shape's answer.
#[test]
fn m17_a_tentative_error_gives_no_no_over_a_marked_cone() {
    let (_a, marked, _b, control) = m_pair();
    assert_decided(
        &between(&control, "M Rows::A17", "M17A", "M17B"),
        "no",
        "control",
    );
    let m = between(&marked, "M Rows::A17", "M17A", "M17B");
    // ENG-595: the commit is after the `with` in a clean parse, so it is the platform's: if
    // L's `Error` returns, B runs only after that commit. Yes, never the false "no".
    assert_eq!(m.answer(), "yes", "marked: {}", m.raw);
}

/// M18 (sol r3 P1-2): A is in `M Run18`'s `OnRun`, run checked by `R18`; B follows the run.
/// Control: the run commits A on success: yes. Marked (`Codeunit.Run` inside `with L do`, so
/// `Codeunit` may be `L`'s member): the run-commit row is no witness: unknown.
///
/// Red: "push the A-tail trap row without the mark check" gives yes.
#[test]
fn m18_an_undecided_checked_run_is_no_commit_of_a() {
    let (_a, marked, _b, control) = m_pair();
    assert_decided(
        &between(&control, "M Rows::R18", "M18A", "M18B"),
        "yes",
        "control",
    );
    let m = between(&marked, "M Rows::R18", "M18A", "M18B");
    assert_undecided(&m, "marked");
    assert!(m.rests_on_unknown_code(), "{}", m.raw);
}

/// M19 (sol r3 P1-4): `SubA19` and `SubB19` subscribe to `OnEv19`; `SubA19` inserts and is
/// marked. Asking `SubB19`: control yes (the sibling may write first); marked: the sibling's
/// cone is no firm witness: unknown, blocked binding-undecided.
///
/// Red: "no mark check on a sibling subscriber" gives yes.
#[test]
fn m19_a_marked_sibling_subscriber_is_no_witness() {
    let (_a, marked, _b, control) = m_pair();
    let q = "callers-have-pending-writes";
    assert_decided(&prove(&control, "M Ev19::SubB19", q), "yes", "control");
    let m = prove(&marked, "M Ev19::SubB19", q);
    assert_undecided(&m, "marked");
    assert!(m.rests_on_unknown_code(), "{}", m.raw);
}

/// M20 (sol r3 P3, M15's variant): the queried `Mid20` is marked and its caller `A20` inserts
/// before the call. Control: yes. Marked: the root's blocker stands and no witness is firm:
/// unknown.
///
/// Red: "a firm witness wins over a marked root" (`firm` ignores `root_marked`) gives yes.
#[test]
fn m20_a_marked_queried_routine_admits_no_witness() {
    let (_a, marked, _b, control) = m_pair();
    let q = "callers-have-pending-writes";
    assert_decided(&prove(&control, "M Rows::Mid20", q), "yes", "control");
    // ENG-382: `Mid20`'s unknown code runs after its entry, so the caller's Insert is still
    // pending there in every variant: `yes`, as the control.
    assert_decided(&prove(&marked, "M Rows::Mid20", q), "yes", "marked");
}

/// M15 (callers, the queried routine marked): `Mid15` is marked, and its one caller `A15`
/// commits (decided) before the call, so no caller step blocks. Its own undecided call is read
/// first: `callers-have-pending-writes` reads unknown, blocked binding-undecided. Control
/// (`Mid15` unmarked): no.
///
/// Red: "no block for a marked queried routine" (`callers_context`, the roots loop) gives no.
#[test]
fn m15_a_marked_queried_routine_blocks_the_callers_questions() {
    let (_a, marked, _b, control) = m_pair();
    let q = "callers-have-pending-writes";
    assert_decided(&prove(&control, "M Rows::Mid15", q), "no", "control");
    // ENG-382: `Mid15`'s unknown code runs after its entry and cannot add a write before it:
    // `no` in every variant, as the control.
    assert_decided(&prove(&marked, "M Rows::Mid15", q), "no", "marked");
}

/// M14 (the truncated-path rule): `R14` reaches `Leaf14`'s `Message` over four paths, more
/// than a witness lists, so its paths are cut; the marked `Off14` is in `R14`'s cone, off
/// every listed path. The cut part could pass a marked routine: unknown, by design. Control
/// (no marked routine in the cone): yes.
///
/// Red: "admit a truncated witness without reading the root's coverage" gives yes.
#[test]
fn m14_a_truncated_witness_reads_the_roots_coverage() {
    let (_a, marked, _b, control) = m_pair();
    let d = digest(&control, "M Rows::R14");
    assert!(
        d.contains("\"pathsProducerTruncated\":true"),
        "precondition: the witness's paths are cut: {d}"
    );
    assert_decided(
        &prove(&control, "M Rows::R14", "reaches-ui"),
        "yes",
        "control",
    );
    // ENG-382: `Off14`'s unknown code may add UI, never remove `Leaf14`'s Message: a MAY `yes`
    // that holds in every variant, as the control.
    assert_decided(
        &prove(&marked, "M Rows::R14", "reaches-ui"),
        "yes",
        "marked",
    );
}

/// T3(b) (6-undecided): a bare `StartSession` inside `with`. ENG-382 (design §3.1): the
/// undecided start is unknown code, no start: the unresolved-start blocker goes, and the
/// answer is still not `no` (a user procedure may start the session).
///
/// Red: "keep the platform reading" (the blocker comes back).
#[test]
fn t3b_an_undecided_start_keeps_its_blocker() {
    let (_a, marked, _b, control) = m_pair();
    let q = "callers-may-run-noninteractive";
    let c = prove(&control, "M Rows::Target3", q);
    assert!(
        c.blockers().contains("unresolved-background-target"),
        "precondition: the control's start: {}",
        c.raw
    );
    let m = prove(&marked, "M Rows::Target3", q);
    assert!(
        !m.blockers().contains("unresolved-background-target"),
        "no platform start: {}",
        m.raw
    );
    assert_ne!(m.answer(), "no", "{}", m.raw);
}

// ---------------------------------------------------------------------------
// An extension whose base is not loaded (`Unsearchable`): M5, M9, M11, T7's last row.
// ---------------------------------------------------------------------------

const U_SRC: &str = r#"table 50750 "U T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50751 "U Run"
{
    trigger OnRun()
    var
        L: Record "U T";
    begin
        L.Insert();
    end;
}

pageextension 50752 "U PExt" extends "U Missing Page"
{
    // M5, M9, T7: `Codeunit` could be the missing base's protected var.
    procedure Go5()
    begin
        if Codeunit.Run(Codeunit::"U Run") then;
        Helper5();
    end;

    procedure Helper5()
    begin
    end;

    // M11
    procedure A11()
    var
        L: Record "U T";
    begin
        L.Insert();
        Mid11();
        Helper11();
    end;

    procedure Mid11()
    begin
        if Codeunit.Run(Codeunit::"U Run") then;
    end;

    procedure Helper11()
    begin
    end;
}

// M11's control: the same routines, a real checked run.
codeunit 50753 "U Ctl"
{
    procedure A11()
    var
        L: Record "U T";
    begin
        L.Insert();
        Mid11();
        Helper11();
    end;

    procedure Mid11()
    begin
        if Codeunit.Run(Codeunit::"U Run") then;
    end;

    procedure Helper11()
    begin
    end;
}
"#;

fn u_ws(t: &Path) -> PathBuf {
    write_ws(
        t,
        "e2660000-0000-4000-8000-0000000000b1",
        "U266",
        &[("u.al", U_SRC)],
        "",
    )
}

/// M5 (r4 item 4): `Go5`'s checked keyword run is undecided (the extension's base is not
/// loaded, `Unsearchable`); its target writes; then `Helper5` is called. Whether the write is
/// pending at `Helper5` is unknown, not "no" from a cleaned cone.
///
/// Red: "the walk never sets binding_undecided" gives no; lookup `Unsearchable` mapped to
/// `NotDeclared` gives no (the run is decided).
#[test]
fn m5_an_undecided_checked_run_does_not_clean_the_cone() {
    let t = tempfile::tempdir().unwrap();
    let ws = u_ws(t.path());
    let p = prove(&ws, "U PExt::Helper5", "callers-have-pending-writes");
    assert_ne!(p.answer(), "no", "{}", p.raw);
    // ENG-382: no mark; the undecided run is unknown code after the write.
    assert!(p.rests_on_unknown_code(), "{}", p.raw);
}

/// M9 and T7's last row (lookup `Unsearchable`). ENG-382 (design §3.1): the undecided run is
/// one unresolved call, no run route: `alsem graph` has a `Run` edge from `Go5` to an open
/// hub (`?`) and none to `U Run`; `may-commit` is unknown, resting on that unknown code.
///
/// Red: lookup `Unsearchable` mapped to `NotDeclared` (a decided run edge to `U Run`).
#[test]
fn m9_t7_an_undecided_run_keeps_its_edge() {
    let t = tempfile::tempdir().unwrap();
    let ws = u_ws(t.path());
    let g = graph(&ws);
    let out: Vec<_> = edges_from(&g, "U PExt::Go5").collect();
    assert!(
        out.iter()
            .any(|(_, callee, kind)| kind == "Run" && callee == "?"),
        "the open run edge: {g:?}"
    );
    assert!(
        !out.iter().any(|(_, callee, _)| callee.starts_with("U Run")),
        "no edge to U Run: {g:?}"
    );
    assert_undecided(&prove(&ws, "U PExt::Go5", "may-commit"), "Go5");
}

/// M11 (side cone, no direction): `A11` inserts, calls `Mid11` (marked, holding an undecided
/// checked run whose cone is cleaned), then `Helper11`: unknown, not "no" from the cleaned
/// run. Control (`U Ctl`, a real checked run): no mark.
///
/// Red: "do not read the callee's coverage where its cone is read" gives no.
#[test]
fn m11_a_marked_cleaned_cone_does_not_say_no() {
    let t = tempfile::tempdir().unwrap();
    let ws = u_ws(t.path());
    let q = "callers-have-pending-writes";
    let c = prove(&ws, "U Ctl::Helper11", q);
    assert!(!c.marked(), "control: {}", c.raw);
    assert_undecided(&prove(&ws, "U PExt::Helper11", q), "marked");
}

// ---------------------------------------------------------------------------
// T1, N1: ws1 (shadowed starts) and real starts.
// ---------------------------------------------------------------------------

/// The alc probe `ws1`, as compiled.
const WS1: &str = r#"table 50000 "W Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
table 50001 "W Src"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure StartSession(var Id: Integer; Cu: Integer) begin Commit(); end;
}
codeunit 50002 "W Bg" { trigger OnRun() begin end; }
codeunit 50010 "W F Local" { procedure EnqueueBackgroundTask(var T: Integer; C: Integer) begin Commit(); end; }
codeunit 50011 "W F Param" { procedure CreateTask(C: Integer; F: Integer) begin Commit(); end; }
codeunit 50012 "W F Ret" { procedure EnqueueBackgroundTask(var T: Integer; C: Integer) begin Commit(); end; }
codeunit 50013 "W F Glob" { procedure CreateTask(C: Integer; F: Integer) begin Commit(); end; }
codeunit 50014 "W F Sess" { procedure StartSession(var Id: Integer; C: Integer) begin Commit(); end; }
codeunit 50015 "W F Ctl" { procedure EnqueueBackgroundTask(var T: Integer; C: Integer) begin Commit(); end; }
page 50020 "W Page"
{
    SourceTable = "W Src";
    procedure ShadowLocal()
    var
        CurrPage: Codeunit "W F Local";
        L: Record "W Log";
        T: Integer;
    begin
        L.Insert();
        CurrPage.EnqueueBackgroundTask(T, Codeunit::"W Bg");
    end;
    procedure ShadowRet() CurrPage: Codeunit "W F Ret"
    var
        L: Record "W Log";
        T: Integer;
    begin
        L.Insert();
        CurrPage.EnqueueBackgroundTask(T, Codeunit::"W Bg");
    end;
    procedure BareViaSourceTable()
    var
        L: Record "W Log";
        Id: Integer;
    begin
        L.Insert();
        StartSession(Id, Codeunit::"W Bg");
    end;
    procedure Control()
    var
        F: Codeunit "W F Ctl";
        L: Record "W Log";
        T: Integer;
    begin
        L.Insert();
        F.EnqueueBackgroundTask(T, Codeunit::"W Bg");
    end;
    procedure RealStart()
    var
        L: Record "W Log";
        T: Integer;
    begin
        L.Insert();
        CurrPage.EnqueueBackgroundTask(T, Codeunit::"W Bg");
        Helper();
    end;
    procedure Helper() begin end;
}
codeunit 50021 "W Sched"
{
    var
        TaskScheduler: Codeunit "W F Glob";
    procedure ShadowParam(TaskScheduler: Codeunit "W F Param")
    var
        L: Record "W Log";
    begin
        L.Insert();
        TaskScheduler.CreateTask(Codeunit::"W Bg", 0);
    end;
    procedure ShadowGlobal()
    var
        L: Record "W Log";
    begin
        L.Insert();
        TaskScheduler.CreateTask(Codeunit::"W Bg", 0);
    end;
    procedure ShadowSession()
    var
        Session: Codeunit "W F Sess";
        L: Record "W Log";
        Id: Integer;
    begin
        L.Insert();
        Session.StartSession(Id, Codeunit::"W Bg");
    end;
}
"#;

/// N1, N3, T3(a), T8 and N2's UI rows: the real platform calls, one started codeunit per
/// start form.
const N_SRC: &str = r#"table 50030 "N Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50031 "N Bg1" { trigger OnRun() begin end; }
codeunit 50032 "N Bg2" { trigger OnRun() begin end; }
codeunit 50033 "N Bg3" { trigger OnRun() begin end; }
codeunit 50034 "N Bg4" { trigger OnRun() begin end; }
codeunit 50035 "N Real"
{
    procedure S1()
    var
        L: Record "N Log";
        Id: Integer;
    begin
        L.Insert();
        StartSession(Id, Codeunit::"N Bg1");
    end;

    procedure S2()
    var
        L: Record "N Log";
        Id: Integer;
    begin
        L.Insert();
        Session.StartSession(Id, Codeunit::"N Bg2");
    end;

    procedure S3()
    var
        L: Record "N Log";
    begin
        L.Insert();
        TaskScheduler.CreateTask(Codeunit::"N Bg3", 0);
    end;

    // N2: every UI and commit spelling, real.
    procedure Ui()
    var
        S: Integer;
    begin
        Message('x');
        if not Confirm('q') then
            Error('no');
        S := StrMenu('a,b');
        Hyperlink('https://example.com');
        Commit();
    end;

    // N3: the real runs (`local`: no outside caller reaches N Bg1 through it, for N1).
    local procedure Runs()
    begin
        Codeunit.Run(Codeunit::"N Bg1");
        Page.RunModal(Page::"N Page");
        Report.Run(Report::"N Rep");
    end;

    // T8: a report variable's RunModal between a write and B.
    procedure RepRun()
    var
        L: Record "N Log";
        Rep: Report "N Rep";
    begin
        L.Insert(); // T8A
        Rep.RunModal();
        L.Modify(); // T8B
    end;
}
page 50036 "N Page"
{
    // A run edge needs a trigger to run (as on HEAD).
    trigger OnOpenPage() begin end;

    procedure S4()
    var
        L: Record "N Log";
        T: Integer;
    begin
        L.Insert();
        CurrPage.EnqueueBackgroundTask(T, Codeunit::"N Bg4");
    end;
}
report 50037 "N Rep"
{
    trigger OnPreReport() begin end;
}
codeunit 50040 "N Fake Page" { procedure EnqueueBackgroundTask(var T: Integer; C: Integer) begin end; }
codeunit 50041 "N Shadow"
{
    // T3(a): a declared CurrPage starting a codeunit held in a variable.
    procedure DeclaredStart(CuId: Integer)
    var
        CurrPage: Codeunit "N Fake Page";
        T: Integer;
    begin
        CurrPage.EnqueueBackgroundTask(T, CuId);
        Target3a();
    end;

    procedure Target3a()
    begin
    end;
}
"#;

fn ws1_ws(t: &Path) -> PathBuf {
    write_ws(
        t,
        "e2660000-0000-4000-8000-0000000000c1",
        "WS1266",
        &[("a.al", WS1), ("n.al", N_SRC)],
        "",
    )
}

/// T1 (6, 12): each shadowed start (a local, a return value, a parameter, a global and a
/// local `Session`, all of a codeunit with the start's method) is an ordinary call, so the
/// write before it is pending in the callee: yes. HEAD stopped each at a "background start":
/// no. The control (`W F Ctl`, a plain codeunit variable) is yes on HEAD too.
///
/// Red: "the start stop by name" gives no.
#[test]
fn t1_a_shadowed_start_is_an_ordinary_call() {
    let t = tempfile::tempdir().unwrap();
    let ws = ws1_ws(t.path());
    let q = "callers-have-pending-writes";
    for callee in [
        "W F Ctl::EnqueueBackgroundTask",
        "W F Local::EnqueueBackgroundTask",
        "W F Ret::EnqueueBackgroundTask",
        "W F Param::CreateTask",
        "W F Glob::CreateTask",
        "W F Sess::StartSession",
    ] {
        let p = prove(&ws, callee, q);
        if callee == "W F Sess::StartSession" {
            // `W Page::BareViaSourceTable`'s bare StartSession is the open-hub resolver gap
            // carded apart (design, decisions item 3): unresolved, so its routine is marked,
            // and the hub makes it a caller of every `StartSession`. The answer stays yes.
            assert_eq!(p.answer(), "yes", "{callee}: {}", p.raw);
        } else {
            assert_decided(&p, "yes", callee);
        }
    }
    // The page's bare StartSession is the source table's procedure: never "no".
    let p = prove(&ws, "W Src::StartSession", q);
    assert_ne!(p.answer(), "no", "{}", p.raw);
}

/// N1 (6 keeps the real ones): the four real start forms after an Insert. Each started
/// `OnRun` is stopped at its real start (a new session). ENG-382: `W Page::BareViaSourceTable`'s
/// unresolved bare `StartSession` (the open-hub gap) is an open call that may reach an `OnRun`
/// with its Insert pending, so the answer is `unknown` (`only-open`), not `no`.
///
/// Red: "`platform()` always Declared" (no start, the write reaches the target).
#[test]
fn n1_real_starts_still_stop() {
    let t = tempfile::tempdir().unwrap();
    let ws = ws1_ws(t.path());
    let mut bad = Vec::new();
    for bg in ["N Bg1", "N Bg2", "N Bg3", "N Bg4"] {
        let p = prove(&ws, &format!("{bg}::OnRun"), "callers-have-pending-writes");
        if p.answer() != "unknown"
            || !p.blockers().contains("only-open")
            || !p.stopped().contains("background-start")
        {
            bad.push(format!("{bg}: {}", p.raw));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// T3(a) (7): a declared `CurrPage` "starting" a codeunit held in a variable is an ordinary
/// call: no unresolved-start blocker.
///
/// Red: "restore `literal_or_none` by name".
#[test]
fn t3a_a_declared_start_has_no_unresolved_target() {
    let t = tempfile::tempdir().unwrap();
    let ws = ws1_ws(t.path());
    let p = prove(&ws, "N Shadow::Target3a", "callers-may-run-noninteractive");
    assert!(
        !p.blockers().contains("unresolved-background-target"),
        "{}",
        p.raw
    );
    assert!(!p.marked(), "{}", p.raw);
}

/// N2 (4, 8-18), the UI half: the real spellings are recognised as before.
///
/// Red: "`platform()` always Declared".
#[test]
fn n2_real_ui_and_commit_calls_are_recognised() {
    let t = tempfile::tempdir().unwrap();
    let ws = ws1_ws(t.path());
    let d = digest(&ws, "N Real::Ui");
    for ty in [
        "UI_MESSAGE",
        "UI_CONFIRM",
        "ERROR_THROW",
        "UI_WINDOW_OPEN",
        "UI_HYPERLINK",
        "COMMIT",
    ] {
        assert!(d.contains(ty), "{ty}: {d}");
    }
    assert!(!d.contains(MARK), "{d}");
    let e = human(&ws, "explain", "N Real::Ui");
    assert!(
        e.contains("[ConfirmError"),
        "if not Confirm then Error: {e}"
    );
}

/// N3 (1, 3): the real `Codeunit.Run`, `Page.RunModal` and `Report.Run` keep their run edges.
///
/// Red: "`platform()` always Declared".
#[test]
fn n3_real_runs_keep_their_edges() {
    let t = tempfile::tempdir().unwrap();
    let ws = ws1_ws(t.path());
    let g = graph(&ws);
    let runs: BTreeSet<&str> = edges_from(&g, "N Real::Runs")
        .filter(|(_, _, k)| k == "Run")
        .map(|(_, callee, _)| callee.as_str())
        .collect();
    for target in ["N Bg1", "N Page", "N Rep"] {
        assert!(
            runs.iter().any(|c| c.starts_with(target)),
            "{target}: {runs:?}\n{g:?}"
        );
    }
}

/// T8 (19, wording): `Rep: Report X; Rep.RunModal()` between a write and B is a report run:
/// the label "unmeasured: report run …", not a page's.
#[test]
fn t8_a_report_variables_run_is_labelled_a_report_run() {
    let t = tempfile::tempdir().unwrap();
    let ws = ws1_ws(t.path());
    let a = format!("n.al:{}", line_of(N_SRC, "T8A"));
    let b = format!("n.al:{}", line_of(N_SRC, "T8B"));
    let p = prove_with(
        &ws,
        "N Real::RepRun",
        "commit-between",
        &["--after", a.as_str(), "--before", b.as_str()],
    );
    assert!(p.raw.contains("unmeasured: report run"), "{}", p.raw);
}

// ---------------------------------------------------------------------------
// r2b (T2, T4, T10), r2c (T9)
// ---------------------------------------------------------------------------

/// The alc probe `r2b`, as compiled: every listed name a procedure of the base table at
/// arity 3, called bare from its extension.
const R2B: &str = r#"table 50000 "B T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure Message(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure Confirm(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure Error(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure StrMenu(a: Boolean; b: Boolean; c: Boolean): Integer begin end;
    procedure Hyperlink(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure GuiAllowed(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure LogMessage(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure StartSession(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure Clear(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure Evaluate(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure CopyArray(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure UploadIntoStream(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
    procedure FieldError(a: Boolean; b: Boolean; c: Boolean) begin end;
}
table 50001 "B Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
tableextension 50002 "B TExt" extends "B T"
{
    procedure UseAll()
    var L: Record "B Log";
    begin
        L.Insert(); // INSERT
        Message(true, true, true);
        if Confirm(true, true, true) then;
        Error(true, true, true);
        if StrMenu(true, true, true) = 0 then;
        Hyperlink(true, true, true);
        if GuiAllowed(true, true, true) then Target();
        LogMessage(true, true, true);
        StartSession(true, true, true);
        Clear(true, true, true);
        if Evaluate(true, true, true) then;
        CopyArray(true, true, true);
        if UploadIntoStream(true, true, true) then;
        FieldError(true, true, true);
    end;
    procedure Target() begin end;
}
"#;

fn r2b_ws(t: &Path) -> PathBuf {
    write_ws(
        t,
        "e2660000-0000-4000-8000-0000000000d1",
        "R2B266",
        &[("a.al", R2B)],
        "",
    )
}

/// T2 (6): the bare `StartSession` is the base table's procedure, so `UseAll`'s write is
/// pending when it runs: yes (HEAD: no, stopped at a start).
///
/// Red: "the start stop by name".
#[test]
fn t2_a_bare_start_taken_by_the_base_table_is_a_call() {
    let t = tempfile::tempdir().unwrap();
    let ws = r2b_ws(t.path());
    assert_decided(
        &prove(&ws, "B T::StartSession", "callers-have-pending-writes"),
        "yes",
        "StartSession",
    );
}

/// T4 (4, 9, 11, 13, 15, 16, 17, 20): every listed call of `UseAll` is the table's own:
/// `reaches-ui` no; `throws-error` only the Insert.
///
/// Red: "`is_error` ignores the verdict" (the `Error` row returns); each UI family by name
/// (its row returns to `reaches-ui`).
#[test]
fn t4_declared_ui_and_error_names_are_ordinary_calls() {
    let t = tempfile::tempdir().unwrap();
    let ws = r2b_ws(t.path());
    assert_decided(
        &prove(&ws, "B TExt::UseAll", "reaches-ui"),
        "no",
        "reaches-ui",
    );
    let p = prove(&ws, "B TExt::UseAll", "throws-error");
    assert_decided(&p, "yes", "throws-error");
    let lines: BTreeSet<u64> = p.v["payload"]["result"]["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["evidence"]["line"].as_u64())
        .collect();
    assert_eq!(
        lines,
        BTreeSet::from([line_of(R2B, "INSERT") as u64]),
        "only the Insert: {}",
        p.raw
    );
}

/// T10 (8), r2b's half: `if GuiAllowed(true, true, true) then Target()` is the table's
/// procedure, not the GUI guard: no "guard not recognized" from it, no gui-allowed stop.
///
/// Red: "`eval_gui` / guard classification by text".
#[test]
fn t10_r2b_a_declared_gui_allowed_is_no_guard() {
    let t = tempfile::tempdir().unwrap();
    let ws = r2b_ws(t.path());
    let p = prove(&ws, "B TExt::Target", "callers-may-run-noninteractive");
    assert!(!p.blockers().contains("unrecognized-guard"), "{}", p.raw);
    assert!(!p.stopped().contains("gui-allowed"), "{}", p.raw);
}

/// The alc probe `r2c`: a bare `Commit` at the base table's procedure's arity.
const R2C: &str = r#"table 50000 "C T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure Commit(a: Boolean; b: Boolean; c: Boolean) begin end;
}
tableextension 50002 "C TExt" extends "C T"
{
    procedure UseCommit()
    begin
        Commit(true, true, true);
    end;
}
"#;

/// T9 (2, 4): `Commit(true, true, true)` is the table's procedure: `may-commit` no, and the
/// graph has the call edge to it.
///
/// Red: "the Commit arm back to arity 0".
#[test]
fn t9_a_declared_commit_commits_nothing() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000000d2",
        "R2C266",
        &[("a.al", R2C)],
        "",
    );
    assert_decided(
        &prove(&ws, "C TExt::UseCommit", "may-commit"),
        "no",
        "may-commit",
    );
    let g = graph(&ws);
    assert!(
        g.contains(&(
            "C TExt::UseCommit".to_string(),
            "C T::Commit".to_string(),
            "Direct".to_string()
        )),
        "{g:?}"
    );
}

// ---------------------------------------------------------------------------
// T10: r1d (own GuiAllowed procedures), with a real GuiAllowed control.
// ---------------------------------------------------------------------------

/// The alc probe `r1d` (a.al and b.al), plus `D Real3`, the real `GuiAllowed` (N2).
const R1D: &str = r#"codeunit 50000 "D Own"
{
    trigger OnRun()
    begin
        if GuiAllowed(1) then
            Target();
    end;
    procedure Ctl()
    begin
        if Other(1) then
            Target2();
    end;
    local procedure Target() begin end;
    local procedure Target2() begin end;
    local procedure GuiAllowed(a: Integer): Boolean begin exit(a = 1); end;
    local procedure Other(a: Integer): Boolean begin exit(a = 1); end;
}
codeunit 50001 "D Job" { trigger OnRun() begin Codeunit.Run(Codeunit::"D Own"); end; }
codeunit 50002 "D Own2"
{
    trigger OnRun()
    var I: Integer;
    begin
        I := GuiAllowed;
        if GuiAllowed() = 1 then
            Target();
    end;
    local procedure Target() begin end;
    local procedure GuiAllowed(): Integer begin exit(1); end;
}
codeunit 50003 "D Job2" { trigger OnRun() begin Codeunit.Run(Codeunit::"D Own2"); end; }
codeunit 50004 "D Own3"
{
    trigger OnRun()
    begin
        if GuiAllowed() then
            Target();
    end;
    local procedure Target() begin end;
    local procedure GuiAllowed(): Boolean begin exit(true); end;
}
codeunit 50005 "D Job3" { trigger OnRun() begin Codeunit.Run(Codeunit::"D Own3"); end; }
codeunit 50006 "D Real3"
{
    trigger OnRun()
    begin
        if GuiAllowed() then
            Target();
    end;
    local procedure Target() begin end;
}
codeunit 50007 "D Job4" { trigger OnRun() begin Codeunit.Run(Codeunit::"D Real3"); end; }
"#;

/// T10 (8): an own `GuiAllowed` procedure (with an argument, returning an Integer, or a
/// Boolean at arity 0) is no GUI guard: no "guard not recognized" and no gui-allowed stop on
/// `Target`. The real `GuiAllowed` (`D Real3`, N2) still stops the path.
///
/// Red: "`eval_gui` / guard classification by text" (D Own3 stops again; D Own and D Own2 read
/// an unrecognized guard).
#[test]
fn t10_an_own_gui_allowed_is_no_guard() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000000d3",
        "R1D266",
        &[("a.al", R1D)],
        "",
    );
    let q = "callers-may-run-noninteractive";
    let real = prove(&ws, "D Real3::Target", q);
    assert!(
        real.stopped().contains("gui-allowed"),
        "precondition: the real guard stops: {}",
        real.raw
    );
    for routine in ["D Own::Target", "D Own2::Target", "D Own3::Target"] {
        let p = prove(&ws, routine, q);
        assert!(
            !p.blockers().contains("unrecognized-guard"),
            "{routine}: {}",
            p.raw
        );
        assert!(!p.stopped().contains("gui-allowed"), "{routine}: {}", p.raw);
    }
}

// ---------------------------------------------------------------------------
// T5, N2 (p1, r3d), T6, N3 (ws2), T7 (p4, r1a)
// ---------------------------------------------------------------------------

/// The alc probe `p1`, as compiled.
const P1: &str = r#"codeunit 50000 "Q Fake"
{
    procedure LogMessage(a: Text; b: Text) begin end;
    procedure Set(k: Text; v: Text) begin end;
    procedure RunModal(i: Integer) begin end;
    procedure Execute(i: Integer) begin end;
    procedure Run(i: Integer) begin end;
}
table 50001 "Q T"
{
    fields { field(1; K; Integer) { } field(2; IsolatedStorage; Text[30]) { } }
    keys { key(PK; K) { } }
    procedure FieldShadow(): Boolean
    begin
        exit(IsolatedStorage.Contains('k'));
    end;
    procedure StartSession(var Id: Integer; Cu: Integer) begin end;
    procedure LogMessage(a: Text; b: Text) begin end;
}
codeunit 50003 "Q Bg" { trigger OnRun() begin end; }
codeunit 50004 "Q Locals"
{
    procedure LocalSession()
    var Session: Codeunit "Q Fake";
    begin
        Session.LogMessage('a', 'b');
    end;
    procedure LocalIso()
    var IsolatedStorage: Codeunit "Q Fake";
    begin
        IsolatedStorage.Set('k', 'v');
    end;
}
page 50008 "Q Pg"
{
    SourceTable = "Q T";
    procedure FieldShadowPage(): Boolean
    begin
        exit(IsolatedStorage.Contains('k'));
    end;
}
codeunit 50009 "Q Real"
{
    procedure R()
    var Id: Integer; v: Text;
    begin
        Session.LogMessage('a', 'b', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::All, 'k', 'v');
        IsolatedStorage.Set('k', 'v');
        Page.RunModal(Page::"Q Pg");
    end;
}
"#;

/// The alc probe `r3d`: an XmlPort `textelement` named `IsolatedStorage` (lowered as an
/// object global), ids moved clear of p1's.
const R3D: &str = r#"table 50100 "X T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
xmlport 50101 "X Port"
{
    schema
    {
        textelement(Root)
        {
            textelement(IsolatedStorage) { }
            tableelement(XT; "X T")
            {
                fieldelement(K; XT.K) { }
                trigger OnAfterGetRecord()
                var B: Boolean;
                begin
                    B := IsolatedStorage.Contains('k'); B := IsolatedStorage.EndsWith('k');
                end;
            }
        }
    }
}
"#;

/// T5 (10): a local `IsolatedStorage`, a source-table `Text` field `IsolatedStorage` (from
/// the table and from a page over it) and an XmlPort `textelement` of that name: no
/// `ISOLATED_STORAGE`. N2: the real `IsolatedStorage.Set` and `Session.LogMessage` keep
/// theirs; a local `Session`'s `LogMessage` has no `TELEMETRY`.
///
/// Red: the isolated-storage and telemetry families by name, one at a time.
#[test]
fn t5_n2_isolated_storage_and_telemetry_names() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000000e1",
        "P1266",
        &[("a.al", P1), ("x.al", R3D)],
        "",
    );
    for routine in [
        "Q Locals::LocalIso",
        "Q T::FieldShadow",
        "Q Pg::FieldShadowPage",
    ] {
        let d = digest(&ws, routine);
        assert!(!d.contains("ISOLATED_STORAGE"), "{routine}: {d}");
    }
    let x = digest_file(&ws, "src/x.al");
    assert!(!x.contains("ISOLATED_STORAGE"), "XmlPort: {x}");
    let s = digest(&ws, "Q Locals::LocalSession");
    assert!(!s.contains("TELEMETRY"), "{s}");
    let real = digest(&ws, "Q Real::R");
    for ty in ["ISOLATED_STORAGE", "TELEMETRY", "UI_WINDOW_OPEN"] {
        assert!(real.contains(ty), "{ty}: {real}");
    }
}

/// The alc probe `ws2`, as compiled.
const WS2: &str = r#"codeunit 50000 "V Fake"
{
    procedure LogMessage(a: Text; b: Text) begin end;
    procedure Set(k: Text; v: Text) begin end;
    procedure RunModal(i: Integer) begin end;
    procedure Execute(i: Integer) begin end;
    procedure Run(i: Integer) begin end;
}
page 50001 "V Pg" { }
codeunit 50002 "V Shadow"
{
    procedure ShadowPageRunModal()
    var Page: Codeunit "V Fake";
    begin
        Page.RunModal(1);
    end;
    procedure ShadowPageRun()
    var Page: Codeunit "V Fake";
    begin
        Page.Run(1);
    end;
    procedure ShadowReportExecute()
    var Report: Codeunit "V Fake";
    begin
        Report.Execute(1);
    end;
    procedure RealRunModal()
    begin
        Page.RunModal(Page::"V Pg");
    end;
}
"#;

/// T6 (14, 15): a local `Page`/`Report` of a codeunit type: `reaches-ui` no and no `execute`
/// fact. N3: the real `Page.RunModal(Page::"V Pg")` keeps both.
///
/// Red: "`classify_callee` ignores the verdict".
#[test]
fn t6_a_local_page_or_report_runs_nothing() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000000e2",
        "WS2266",
        &[("a.al", WS2)],
        "",
    );
    for r in ["ShadowPageRunModal", "ShadowPageRun", "ShadowReportExecute"] {
        let routine = format!("V Shadow::{r}");
        assert_decided(&prove(&ws, &routine, "reaches-ui"), "no", &routine);
        let (raw, facts) = fingerprint(&ws, &routine);
        assert!(
            facts.iter().all(|f| f["op"] != "execute"),
            "{routine}: {raw}"
        );
    }
    assert_decided(
        &prove(&ws, "V Shadow::RealRunModal", "reaches-ui"),
        "yes",
        "real",
    );
    let (raw, facts) = fingerprint(&ws, "V Shadow::RealRunModal");
    assert!(facts.iter().any(|f| f["op"] == "execute"), "real: {raw}");
}

/// The alc probe `p4`: keyword-named locals of a codeunit type.
const P4: &str = r#"table 50002 "K Log" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
codeunit 50000 "K Fake"
{
    procedure Run(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure RunModal(a: Boolean; b: Boolean; c: Boolean) begin end;
}
codeunit 50001 "K Use"
{
    procedure C()
    var Codeunit: Codeunit "K Fake"; L: Record "K Log";
    begin
        L.Insert();
        Codeunit.Run(true, true, true);
    end;
    procedure P()
    var Page: Codeunit "K Fake"; L: Record "K Log";
    begin
        L.Insert();
        Page.RunModal(true, true, true);
    end;
}
"#;

/// The alc probe `r1a` (base.al + ext.al): the base page's and report's `protected var`
/// `Page`, `Codeunit`, `TaskScheduler`, `Report` of a codeunit type, seen from their
/// extensions; and a `Blob` field named `XmlPort` (`Report`) in a table, its extension and a
/// page over it.
const R1A_BASE: &str = r#"table 50002 "K Log" { fields { field(1; K; Integer) { } field(2; XmlPort; Blob) { } field(3; Report; Blob) { } } keys { key(PK; K) { } }
    var
        protected var Dummy: Integer;
    procedure FieldImport()
    begin
        XmlPort.Import('f');
        XmlPort.Export('f');
    end;
}
codeunit 50000 "K Fake"
{
    procedure Run(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure RunModal(a: Boolean; b: Boolean; c: Boolean) begin end;
    procedure Execute(a: Boolean) begin end;
    procedure CreateTask(C: Integer; F: Integer) begin end;
}
page 50010 "K Base Page"
{
    SourceTable = "K Log";
    protected var
        Page: Codeunit "K Fake";
        Codeunit: Codeunit "K Fake";
        TaskScheduler: Codeunit "K Fake";
    procedure ViaSourceField()
    begin
        XmlPort.Export('f');
    end;
}
report 50020 "K Base Rep"
{
    dataset { dataitem(Query; "K Log") { } }
    protected var
        Report: Codeunit "K Fake";
}
"#;

const R1A_EXT: &str = r#"pageextension 50011 "K PExt" extends "K Base Page"
{
    procedure ExtCall()
    var L: Record "K Log";
    begin
        L.Insert();
        Page.RunModal(true, true, true);
        Page.Run(true, true, true);
        Codeunit.Run(true, true, true);
        TaskScheduler.CreateTask(1, 2);
    end;
}
reportextension 50021 "K RExt" extends "K Base Rep"
{
    procedure ExtCall()
    begin
        Report.Execute(true);
    end;
}
tableextension 50003 "K TExt" extends "K Log"
{
    procedure ExtField()
    begin
        XmlPort.Import('f');
    end;
}
"#;

/// The callees of `caller`'s edges of `kind`.
fn callees(g: &BTreeSet<(String, String, String)>, caller: &str, kind: &str) -> BTreeSet<String> {
    edges_from(g, caller)
        .filter(|(_, _, k)| k == kind)
        .map(|(_, c, _)| c.clone())
        .collect()
}

/// T7 (1, 3; one row per lookup result `Declared`): a keyword receiver that names a
/// declaration (p4's locals; r1a's base `protected var`s from page and report extensions) is
/// a call of that declaration's procedure, never a run; a `Blob` field named `XmlPort` is a
/// Blob call, no run. (The `Unsearchable` row is `m9_t7_an_undecided_run_keeps_its_edge`.)
///
/// Red: "the ObjectRun arm skips the lookup" (the runs return, the call edges go).
#[test]
fn t7_a_declared_keyword_receiver_is_a_call() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000000e3",
        "P4266",
        &[("a.al", P4)],
        "",
    );
    let g = graph(&ws);
    for (caller, callee) in [
        ("K Use::C", "K Fake::Run"),
        ("K Use::P", "K Fake::RunModal"),
    ] {
        assert!(
            callees(&g, caller, "Direct").contains(callee),
            "{caller}: {g:?}"
        );
        assert!(
            callees(&g, caller, "Run").is_empty(),
            "{caller}: no run: {g:?}"
        );
    }

    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000000e4",
        "R1A266",
        &[("base.al", R1A_BASE), ("ext.al", R1A_EXT)],
        "",
    );
    let g = graph(&ws);
    assert_eq!(
        callees(&g, "K PExt::ExtCall", "Direct"),
        BTreeSet::from(
            ["K Fake::RunModal", "K Fake::Run", "K Fake::CreateTask"].map(str::to_string)
        ),
        "{g:?}"
    );
    assert!(
        callees(&g, "K RExt::ExtCall", "Direct").contains("K Fake::Execute"),
        "{g:?}"
    );
    for caller in [
        "K PExt::ExtCall",
        "K RExt::ExtCall",
        "K Log::FieldImport",
        "K TExt::ExtField",
        "K Base Page::ViaSourceField",
    ] {
        assert!(
            callees(&g, caller, "Run").is_empty(),
            "{caller}: no run: {g:?}"
        );
    }
    // T1's r1a half (12): the base page's `TaskScheduler` is a codeunit, so the write is
    // pending in `CreateTask`.
    assert_decided(
        &prove(&ws, "K Fake::CreateTask", "callers-have-pending-writes"),
        "yes",
        "r1a TaskScheduler",
    );
}

// ---------------------------------------------------------------------------
// T11: two apps.
// ---------------------------------------------------------------------------

const T11_DEP_GUID: &str = "e2660000-0000-4000-8000-0000000000f0";

const T11_DEP: &str = r#"codeunit 50800 "Dep Log"
{
    procedure RealLog()
    begin
        Session.LogMessage('k', 'm', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::All, 'a', 'b');
    end;

    procedure OwnLog()
    begin
        LogMessage('a', 'b');
    end;

    local procedure LogMessage(a: Text; b: Text)
    begin
    end;

    procedure DoCommit()
    var
        T: Record "Dep T";
    begin
        T.UseCommit();
    end;
}

table 50801 "Dep T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    procedure Commit(a: Boolean; b: Boolean; c: Boolean) begin end;
}

tableextension 50802 "Dep TExt" extends "Dep T"
{
    procedure UseCommit()
    begin
        Commit(true, true, true);
    end;
}
"#;

const T11_SYMBOLS: &str = r#"{"RuntimeVersion":"15.0","Tables":[{"Id":50801,"Name":"Dep T","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]}],"Codeunits":[{"Id":50800,"Name":"Dep Log","Methods":[{"Name":"RealLog","Parameters":[]},{"Name":"OwnLog","Parameters":[]},{"Name":"DoCommit","Parameters":[]}]}],"AppId":"e2660000-0000-4000-8000-0000000000f0","Name":"Dep266","Publisher":"t","Version":"1.0.0.0"}"#;

const T11_MAIN: &str = r#"codeunit 50900 "Main Use"
{
    procedure CallReal()
    var
        D: Codeunit "Dep Log";
    begin
        D.RealLog();
    end;

    procedure CallOwn()
    var
        D: Codeunit "Dep Log";
    begin
        D.OwnLog();
    end;

    procedure CallCommit()
    var
        D: Codeunit "Dep Log";
    begin
        D.DoCommit();
    end;
}
"#;

/// T11 (9, 2 on dependency rows; the cold dependency copy `full.rs:4020`): in a source
/// dependency, the real `Session.LogMessage` keeps `TELEMETRY` at its workspace caller, an own
/// `LogMessage` called bare has none, and a table extension's bare `Commit(true, true, true)`
/// of its base's procedure commits nothing.
///
/// Red: "cold dependency copy: leave `member` out" (every dependency member call reads
/// undecided); the telemetry family by name.
#[test]
fn t11_dependency_bodies_read_the_verdicts() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000000f1",
        "Main266",
        &[("main.al", T11_MAIN)],
        &format!(
            r#"[{{"id":"{T11_DEP_GUID}","name":"Dep266","publisher":"t","version":"1.0.0.0"}}]"#
        ),
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/t_Dep266_1.0.0.0.app"),
        T11_DEP_GUID,
        "Dep266",
        "1.0.0.0",
        T11_SYMBOLS,
        &[("src/Dep.al", T11_DEP)],
        "",
    );
    let real = digest(&ws, "Main Use::CallReal");
    assert!(real.contains("TELEMETRY"), "{real}");
    assert!(!real.contains(MARK), "{real}");
    let own = digest(&ws, "Main Use::CallOwn");
    assert!(!own.contains("TELEMETRY") && !own.contains(MARK), "{own}");
    assert_decided(
        &prove(&ws, "Main Use::CallCommit", "may-commit"),
        "no",
        "commit",
    );
}

// ---------------------------------------------------------------------------
// T12: own Clear / ClearAll / Evaluate / CopyArray / SetAutoCalcFields / Format.
// ---------------------------------------------------------------------------

const T12_OWN: &str = r#"
    procedure Clear(var X: Record "T12 Other") begin end;
    procedure ClearAll() begin end;
    procedure Evaluate(var X: Integer; T: Text): Boolean begin end;
    procedure CopyArray(var X: Integer; Y: Integer; Z: Integer) begin end;
    procedure SetAutoCalcFields(X: Integer) begin end;
    procedure Format(X: Integer): Text begin end;
"#;

const T12_SRC: &str = r#"table 50600 "T12 Other"
{
    fields { field(1; K; Integer) { } field(2; A; Integer) { } field(3; B; Integer) { } }
    keys { key(PK; K) { } }
}
table 50601 "T12 T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    // OWN
}
tableextension 50602 "T12 TExt" extends "T12 T"
{
    // d3: with an own `Clear`, the bare call resets nothing, so `C.B` is read in the loaded
    // window, outside the SetLoadFields set.
    procedure ReadAfterClear()
    var
        C: Record "T12 Other";
    begin
        C.SetLoadFields(A);
        C.Get(1);
        Clear(C);
        if C.B = 0 then;
    end;

    procedure UseOthers()
    var
        N: Integer;
        S: Text;
    begin
        ClearAll();
        if Evaluate(N, 'x') then;
        CopyArray(N, 1, 2);
        SetAutoCalcFields(N);
        S := Format(N);
    end;
}
"#;

/// T12 (21-24): the base table declares `Clear`, `ClearAll`, `Evaluate`, `CopyArray`,
/// `SetAutoCalcFields` and `Format`; its extension calls them bare. d3 reads the own `Clear`
/// as an ordinary call (no window reset: the finding the platform `Clear` control does not
/// have), and the graph has a call edge to each own procedure.
///
/// Weaker than the design row: d57 and the recref flow are not compared, and the edges are
/// the resolver's (they may hold on HEAD too); only the d3 row reads a T12 reader.
///
/// Red: "each by name" (d3: `is_clear_call_on` by name closes the window again: no finding).
#[test]
fn t12_own_clear_and_friends_are_ordinary_calls() {
    let own = T12_SRC.replace("    // OWN\n", T12_OWN);
    assert_ne!(own, T12_SRC, "precondition: the procedures are added");
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000121",
        "T12266",
        &[("a.al", own.as_str())],
        "",
    );
    let c = tempfile::tempdir().unwrap();
    let control = write_ws(
        c.path(),
        "e2660000-0000-4000-8000-000000000121",
        "T12266",
        &[("a.al", T12_SRC)],
        "",
    );
    let d3 = "d3-missing-setloadfields";
    let (cf, _) = findings_of(&control, d3, "ReadAfterClear");
    assert!(
        cf.is_empty(),
        "control: the platform Clear resets C: {cf:?}"
    );
    let (f, raw) = findings_of(&ws, d3, "ReadAfterClear");
    assert_eq!(f.len(), 1, "the own Clear resets nothing: {raw}");

    let g = graph(&ws);
    let calls = callees(&g, "T12 TExt::UseOthers", "Direct");
    for name in [
        "ClearAll",
        "Evaluate",
        "CopyArray",
        "SetAutoCalcFields",
        "Format",
    ] {
        assert!(calls.contains(&format!("T12 T::{name}")), "{name}: {g:?}");
    }
    assert!(
        callees(&g, "T12 TExt::ReadAfterClear", "Direct").contains("T12 T::Clear"),
        "{g:?}"
    );
}

// ---------------------------------------------------------------------------
// T14: Confirm rules (r3b, r1b).
// ---------------------------------------------------------------------------

/// The alc probe `r3b`, plus `D OwnC` (r1b's own `Confirm`, called as `if not Confirm then
/// Error`).
const R3B: &str = r#"codeunit 50000 "D Fake" { procedure Confirm(a: Boolean; b: Boolean; c: Boolean): Boolean begin end; procedure ClearAll(a: Boolean; b: Boolean; c: Boolean) begin end; }
codeunit 50001 "D Use"
{
    var G: Integer;
    procedure UseDialog()
    var Dialog: Codeunit "D Fake";
    begin
        if not Dialog.Confirm(true, true, true) then
            Error('x');
    end;
}
codeunit 50002 "D OwnC"
{
    procedure UseOwn()
    begin
        if not Confirm(true, true, true) then
            Error('x');
    end;
    procedure Confirm(a: Boolean; b: Boolean; c: Boolean): Boolean begin end;
}
codeunit 50003 "D Real"
{
    procedure UseReal()
    begin
        if not Confirm('q') then
            Error('x');
    end;
}
"#;

/// T14 (18): a local `Dialog`'s `Confirm` and an own `Confirm` are no confirmation: explain
/// lists no `[ConfirmError]` rule for them; the real `Confirm` keeps it.
///
/// Red: "`is_confirm_call` by name".
#[test]
fn t14_an_own_confirm_makes_no_confirm_rule() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000141",
        "R3B266",
        &[("a.al", R3B)],
        "",
    );
    let real = human(&ws, "explain", "D Real::UseReal");
    assert!(real.contains("[ConfirmError"), "precondition: {real}");
    for routine in ["D Use::UseDialog", "D OwnC::UseOwn"] {
        let e = human(&ws, "explain", routine);
        assert!(!e.contains("ConfirmError"), "{routine}: {e}");
    }
}

// ---------------------------------------------------------------------------
// T15, T15b, T15c, N4: an excluded or unlisted candidate counts as searched.
// ---------------------------------------------------------------------------

/// `reaches-ui` (and `may-commit` with `commit`) of each routine: yes, no mark.
fn assert_platform(ws: &Path, routines: &[&str], commit: bool) {
    for routine in routines {
        assert_decided(
            &prove(ws, routine, "reaches-ui"),
            "yes",
            &format!("{routine} ui"),
        );
        if commit {
            assert_decided(
                &prove(ws, routine, "may-commit"),
                "yes",
                &format!("{routine} commit"),
            );
        }
    }
}

/// The alc probe `r5a`: the base table's `local` procedures at the called arity. r5aneg (the
/// same at the builtins' arity) gives AL0133 and AL0122: alc resolves `Message('x')` and
/// `Commit()` to the builtins.
const R5A: &str = r#"table 50000 "A T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    local procedure Message(a: Integer) begin end;
    local procedure Commit(): Integer begin end;
}
"#;

const R5A_USERS: &str = r#"tableextension 50001 "A TExt" extends "A T"
{
    procedure FromExt()
    begin
        Message('x');
        Commit();
    end;
}
page 50002 "A Page"
{
    SourceTable = "A T";
    procedure FromPage()
    begin
        Message('x');
        Commit();
    end;
}
"#;

/// T15 (§1 item 2): the base table's `local` `Message` and `Commit` are excluded candidates,
/// so the scope counts as searched: from its extension and from a page over it, both calls
/// are the platform's, no mark. The same with the base as a symbol-only dependency (its
/// locals are not listed): `Platform` under both rules (agreement, not the rule).
///
/// Red: "excluded = searched" breaks, `Local` kind: the `Excluded` arm (extension-base site)
/// fails the extension row; the `NotVisible` arm (table-scope site) fails the page row; each
/// reads unknown, marked.
#[test]
fn t15_a_local_base_procedure_is_no_candidate() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000151",
        "R5A266",
        &[("t.al", R5A), ("u.al", R5A_USERS)],
        "",
    );
    assert_platform(&ws, &["A TExt::FromExt", "A Page::FromPage"], true);

    // The base as a symbol-only dependency.
    const DEP: &str = "e2660000-0000-4000-8000-000000000152";
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000153",
        "R5AMain266",
        &[("u.al", R5A_USERS)],
        &format!(r#"[{{"id":"{DEP}","name":"R5ABase","publisher":"t","version":"1.0.0.0"}}]"#),
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/t_R5ABase_1.0.0.0.app"),
        DEP,
        "R5ABase",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":50000,"Name":"A T","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{DEP}","Name":"R5ABase","Publisher":"t","Version":"1.0.0.0"}}"#
        ),
    );
    assert_platform(&ws, &["A TExt::FromExt", "A Page::FromPage"], true);
}

/// The alc probe `r6d`: a sibling table extension's, a base page's and a base report's
/// `local` procedures at the called arity (r6dneg: the same at the builtins' arity, four
/// errors).
const R6D: &str = r#"table 50000 "V T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
tableextension 50001 "V TExt A" extends "V T"
{
    local procedure Message(a: Integer) begin end;
}
tableextension 50002 "V TExt B" extends "V T"
{
    procedure FromSibling()
    begin
        Message('x');
    end;
}
page 50003 "V Base Page"
{
    SourceTable = "V T";
    local procedure Message(a: Integer) begin end;
    local procedure Commit(): Integer begin end;
}
pageextension 50004 "V PExt" extends "V Base Page"
{
    procedure FromPageExt()
    begin
        Message('x');
        Commit();
    end;
}
report 50005 "V Rep" { local procedure Message(a: Integer) begin end; }
reportextension 50006 "V RExt" extends "V Rep" { procedure FromRepExt() begin Message('x'); end; }
"#;

/// T15b: the extension-base, table-scope and report-base paths of the rule: `Platform`, no
/// mark, from a sibling table extension, a page extension and a report extension.
///
/// Red: "excluded = searched", `Local` kind: the `Excluded` arm fails the page-extension and
/// report-extension rows; the `NotVisible` arm fails the sibling-extension row.
#[test]
fn t15b_extension_and_report_locals_are_no_candidates() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000154",
        "R6D266",
        &[("a.al", R6D)],
        "",
    );
    assert_platform(&ws, &["V TExt B::FromSibling", "V RExt::FromRepExt"], false);
    assert_platform(&ws, &["V PExt::FromPageExt"], true);
}

/// The alc probe `r6b`: a dependency table's `local` and `internal` `Message`, no friend
/// grant.
const R6B_DEP: &str = r#"table 50000 "A T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    local procedure Message(a: Integer) begin end;
    internal procedure Message(a: Boolean) begin end;
}
"#;

const R6B_MAIN: &str = r#"tableextension 51001 "A TExt" extends "A T"
{
    procedure FromExt()
    begin
        Message('x');
    end;
}
page 51002 "A Page"
{
    SourceTable = "A T";
    procedure FromPage()
    begin
        Message('x');
    end;
}
"#;

/// The alc probe `r6c`: a `protected` `Message(a: Integer)` seen from a page over its table,
/// called as `Message('x')` at the protected one's arity. alc compiles it clean: the protected
/// procedure is not visible from the page, and the call binds the builtin (`Message(1)` gives
/// AL0133 against the builtin, so it is no valid fixture).
const R6C: &str = r#"table 50000 "A T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    protected procedure Message(a: Integer) begin end;
}
page 50002 "A Page"
{
    SourceTable = "A T";
    procedure FromPage()
    begin
        Message('x');
    end;
}
"#;

/// T15c: every access kind of exclusion counts as searched: a dependency's `local` and
/// `internal` (r6b, from the main app's table extension and page) and a `protected` (r6c,
/// from a page over its table): `Platform`, no mark.
///
/// Red: "excluded = searched", `Internal` kind: the `Excluded` arm fails r6b's
/// table-extension row, the `NotVisible` arm r6b's page row; `Protected` kind: the
/// `NotVisible` arm fails r6c's row.
#[test]
fn t15c_every_access_kind_counts_as_searched() {
    const DEP: &str = "e2660000-0000-4000-8000-000000000155";
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000156",
        "R6BMain266",
        &[("a.al", R6B_MAIN)],
        &format!(r#"[{{"id":"{DEP}","name":"R6BDep","publisher":"t","version":"1.0.0.0"}}]"#),
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/t_R6BDep_1.0.0.0.app"),
        DEP,
        "R6BDep",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":50000,"Name":"A T","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{DEP}","Name":"R6BDep","Publisher":"t","Version":"1.0.0.0"}}"#
        ),
        &[("src/a.al", R6B_DEP)],
        "",
    );
    assert_platform(&ws, &["A TExt::FromExt", "A Page::FromPage"], false);

    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000157",
        "R6C266",
        &[("a.al", R6C)],
        "",
    );
    assert_platform(&ws, &["A Page::FromPage"], false);
}

/// The alc probe `r2d`: pages over the platform table `Integer` and over an own table.
const R2D: &str = r#"page 50000 "E Over Integer"
{
    SourceTable = Integer;
    procedure Raise()
    begin
        Error('x');
    end;
    procedure Say()
    begin
        Message('x');
        Commit();
    end;
}
table 50001 "E Own" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
page 50002 "E Over Own"
{
    SourceTable = "E Own";
    procedure Raise()
    begin
        Error('x');
    end;
}
"#;

/// N4 (§1 item 2, a symbol scope counts as searched): a page over `Integer` calling
/// `Message`, `Commit` and `Error('x')`: `reaches-ui` and `may-commit` yes, and the `Error`
/// reading decided: `throws-error --match x` yes, as for the page over an own table; no mark.
///
/// `Integer` comes from a symbol-only `System` app, as in a real workspace: a table the
/// workspace does not load at all is an unsearched scope (design §1 item 2), so without the
/// app the page's routines would be marked.
///
/// Red: "restore the symbol-only clauses" (the page over `Integer` reads undecided).
#[test]
fn n4_a_page_over_a_platform_table_is_searched() {
    const SYS: &str = "e2660000-0000-4000-8000-000000000159";
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-000000000158",
        "R2D266",
        &[("a.al", R2D)],
        &format!(r#"[{{"id":"{SYS}","name":"System","publisher":"t","version":"1.0.0.0"}}]"#),
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/t_System_1.0.0.0.app"),
        SYS,
        "System",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"15.0","Tables":[{{"Id":2000000026,"Name":"Integer","Fields":[{{"Id":1,"Name":"Number","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{SYS}","Name":"System","Publisher":"t","Version":"1.0.0.0"}}"#
        ),
    );
    assert_platform(&ws, &["E Over Integer::Say"], true);
    for routine in ["E Over Own::Raise", "E Over Integer::Raise"] {
        let p = prove_with(&ws, routine, "throws-error", &["--match", "x"]);
        assert_decided(&p, "yes", routine);
    }
}

// ---------------------------------------------------------------------------
// Fable code review r1 (`fable-code-r1.md`): P1-1 .. P1-5, P2-1. Each fixture is an alc
// 18.0.41 probe in `/work/.al-sem/engine-notes/eng266/alc/` (c1w, c2b + c2bctl, c3g,
// c4h + c4hctl, c5f + c5fctl, c6u), compiled clean (AL0606 warnings only).
// ---------------------------------------------------------------------------

/// The alc probe `c1w`: page and report variables named `Page` and `Report`.
const C1W: &str = r#"table 50730 "W T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
page 50731 "W Page" { SourceTable = "W T"; }
report 50732 "W Rep"
{
    ProcessingOnly = true;
    dataset { dataitem(D; "W T") { } }
    trigger OnPreReport() begin end;
}
codeunit 50733 "W Rows"
{
    procedure OpenPage()
    var
        Page: Page "W Page";
    begin
        Page.RunModal();
    end;

    procedure OpenReport()
    var
        Report: Report "W Rep";
    begin
        Report.Run();
    end;

    procedure OpenPageP()
    var
        P: Page "W Page";
    begin
        P.RunModal();
    end;

    procedure ReportBetween()
    var
        L: Record "W T";
        Report: Report "W Rep";
    begin
        L.Insert(); // W1A
        Report.RunModal();
        L.Modify(); // W1B
    end;
}
"#;

/// P1-1 (row 15): a `Page` variable named `Page` and a `Report` variable named `Report` take
/// the keyword's name (the site is Declared), yet their run opens a window, as the same call
/// on a variable named `P` does: `reaches-ui` yes and a `UI_WINDOW_OPEN` row. Between a write
/// and B, `commit-between` labels the `Report` variable's run a report run (row 19).
///
/// Red: put back the `if cs.platform_declared() { continue; }` at the top of the
/// `ui-window-open` loop (`capability_cone.rs`): `OpenPage` and `OpenReport` read no. Put
/// back `if cs.platform_declared() { return None; }` at the top of
/// `commit_between::window_kind`: the report-run label is gone.
#[test]
fn p1_1_a_page_variable_named_page_opens_a_window() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000002a1",
        "C1W266",
        &[("a.al", C1W)],
        "",
    );
    assert_decided(
        &prove(&ws, "W Rows::OpenPageP", "reaches-ui"),
        "yes",
        "precondition: a variable named P",
    );
    for r in ["OpenPage", "OpenReport"] {
        let routine = format!("W Rows::{r}");
        assert_decided(&prove(&ws, &routine, "reaches-ui"), "yes", &routine);
        let d = digest(&ws, &routine);
        assert!(d.contains("UI_WINDOW_OPEN"), "{routine}: {d}");
    }
    let a = format!("a.al:{}", line_of(C1W, "W1A"));
    let b = format!("a.al:{}", line_of(C1W, "W1B"));
    let p = prove_with(
        &ws,
        "W Rows::ReportBetween",
        "commit-between",
        &["--after", a.as_str(), "--before", b.as_str()],
    );
    assert!(p.raw.contains("unmeasured: report run"), "{}", p.raw);
}

/// The alc probe `c2b` (the control `c2bctl` is the same text without `with L do `): the
/// region's own routine is marked by `with L do Message('x')` (the table's `Message`, which
/// commits; inside `with` the resolver cannot decide it, so no edge and no commit row).
const C2B: &str = r#"table 50740 "BB T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Message(T: Text)
    begin
        Commit();
    end;
}

table 50741 "BB T2" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

codeunit 50742 "BB Rows"
{
    procedure R()
    var
        L: Record "BB T";
        L2: Record "BB T2";
    begin
        L.Insert(); // B1A
        with L do Message('x');
        L2.Modify(); // B1B
    end;

    procedure Rec2(N: Integer)
    var
        L: Record "BB T";
        L2: Record "BB T2";
    begin
        L.Insert(); // B2A
        with L do Message('x');
        if N > 0 then
            Rec2(N - 1);
        L2.Modify(); // B2B
    end;
}
"#;

/// P1-2 (`commit_between`, the region's own routine): `R` and the recursive `Rec2` are marked
/// and hold the region between A and B. `commit-between` reads unknown, blocked
/// binding-undecided, not "no" (nothing in the region is known not to commit). Control (no
/// `with`: the platform `Message`): no, unmarked.
///
/// Red: in `commit_between.rs`'s region loop, drop the part's own mark check (keep only
/// `w.out.region_routines.insert(p.routine.to_string());`): both read no.
#[test]
fn p1_2_commit_between_reads_the_regions_own_mark() {
    let a = tempfile::tempdir().unwrap();
    let guid = "e2660000-0000-4000-8000-0000000002a2";
    let marked = write_ws(a.path(), guid, "C2B266", &[("b.al", C2B)], "");
    let b = tempfile::tempdir().unwrap();
    let control = write_ws(
        b.path(),
        guid,
        "C2B266",
        &[("b.al", without_with(C2B).as_str())],
        "",
    );
    for (routine, ta, tb) in [
        ("BB Rows::R", "B1A", "B1B"),
        ("BB Rows::Rec2", "B2A", "B2B"),
    ] {
        let a = format!("b.al:{}", line_of(C2B, ta));
        let b = format!("b.al:{}", line_of(C2B, tb));
        let args = ["--after", a.as_str(), "--before", b.as_str()];
        assert_decided(
            &prove_with(&control, routine, "commit-between", &args),
            "no",
            &format!("control {routine}"),
        );
        let m = prove_with(&marked, routine, "commit-between", &args);
        assert_undecided(&m, routine);
        assert!(m.rests_on_unknown_code(), "{routine}: {}", m.raw);
    }
}

/// The alc probe `c3g`: a `GuiAllowed` local variable and a source-table field `GuiAllowed`,
/// each read as `if GuiAllowed then`; `G Real` reads the platform's, parens-less.
const C3G: &str = r#"table 50750 "G T"
{
    fields { field(1; K; Integer) { } field(2; GuiAllowed; Boolean) { } }
    keys { key(PK; K) { } }

    procedure FieldGuard()
    begin
        if GuiAllowed then
            Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 50751 "G Var"
{
    trigger OnRun()
    var
        GuiAllowed: Boolean;
    begin
        if GuiAllowed then
            Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 50752 "G Field"
{
    trigger OnRun()
    var
        L: Record "G T";
    begin
        L.FieldGuard();
    end;
}

codeunit 50753 "G Real"
{
    trigger OnRun()
    begin
        if GuiAllowed then
            Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 50754 "G Job"
{
    trigger OnRun()
    begin
        Codeunit.Run(Codeunit::"G Var");
        Codeunit.Run(Codeunit::"G Field");
        Codeunit.Run(Codeunit::"G Real");
    end;
}
"#;

/// P1-3 (row 8, parens-less): `if GuiAllowed then` over a local variable or a source-table
/// field is no GUI guard: no gui-allowed stop on `Target`. The platform's parens-less
/// `GuiAllowed` (`G Real`) still stops the path, and no routine is marked.
///
/// Red: in `callers_context::platform_gui_guards`, drop the `condition_references` half of
/// `readings` (call sites only): `G Var` and `G T` stop at the guard again.
#[test]
fn p1_3_a_declared_parensless_gui_allowed_is_no_guard() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000002a3",
        "C3G266",
        &[("a.al", C3G)],
        "",
    );
    let q = "callers-may-run-noninteractive";
    let real = prove(&ws, "G Real::Target", q);
    assert!(
        real.stopped().contains("gui-allowed"),
        "precondition: the real guard stops: {}",
        real.raw
    );
    assert!(!real.marked(), "the real read is decided: {}", real.raw);
    for routine in ["G Var::Target", "G T::Target"] {
        let p = prove(&ws, routine, q);
        assert!(!p.stopped().contains("gui-allowed"), "{routine}: {}", p.raw);
        assert!(!p.marked(), "{routine}: decided: {}", p.raw);
    }
}

/// The alc probe `c4h` (the control `c4hctl` is the same text without `with L do `): in
/// codeunits, `L`'s `Text` field `IsolatedStorage` and `Boolean` field `GuiAllowed` read
/// inside `with L do`.
const C4H: &str = r#"table 50760 "H T"
{
    fields { field(1; K; Integer) { } field(2; IsolatedStorage; Text[30]) { } field(3; GuiAllowed; Boolean) { } }
    keys { key(PK; K) { } }
}

codeunit 50761 "H Store"
{
    procedure ReadStore()
    var
        L: Record "H T";
    begin
        with L do if IsolatedStorage.Contains('x') then;
    end;
}

codeunit 50762 "H Gui"
{
    trigger OnRun()
    var
        L: Record "H T";
    begin
        with L do if GuiAllowed then
            Target();
    end;

    local procedure Target()
    begin
    end;
}

codeunit 50763 "H Job"
{
    trigger OnRun()
    begin
        Codeunit.Run(Codeunit::"H Gui");
    end;
}
"#;

fn c4h_pair() -> (tempfile::TempDir, PathBuf, tempfile::TempDir, PathBuf) {
    let guid = "e2660000-0000-4000-8000-0000000002a4";
    let a = tempfile::tempdir().unwrap();
    let marked = write_ws(a.path(), guid, "C4H266", &[("h.al", C4H)], "");
    let b = tempfile::tempdir().unwrap();
    let control = write_ws(
        b.path(),
        guid,
        "C4H266",
        &[("h.al", without_with(C4H).as_str())],
        "",
    );
    (a, marked, b, control)
}

/// P1-4 (§1 item 1, row 3a): in a codeunit, `with L do IsolatedStorage.Contains('x')` may read
/// `L`'s field: the lookup is Unsearchable. ENG-382 (design §2): the site is unknown code, so
/// no `ISOLATED_STORAGE` row; the digest names `binding-undecided` as its coverage reason.
/// Control (no `with`: the platform's): the row, no reason.
///
/// Red: in `receiver.rs`'s `declared_value_steps`, the `Some(_)` (inside `with`) arm sets
/// `unsearchable` only when `implicit_rec_kind` too (`&& atomic && implicit_rec_kind`): the
/// codeunit's site reads Platform, no note.
#[test]
fn p1_4_a_member_call_inside_with_in_a_codeunit_is_undecided() {
    let (_a, marked, _b, control) = c4h_pair();
    let c = digest(&control, "H Store::ReadStore");
    assert!(
        c.contains("ISOLATED_STORAGE") && !c.contains(MARK),
        "control: {c}"
    );
    let m = digest(&marked, "H Store::ReadStore");
    assert!(!m.contains("ISOLATED_STORAGE") && m.contains(MARK), "{m}");
}

/// P1-3, the `with` shape: in a codeunit, `with L do if GuiAllowed then Target()` may read
/// `L`'s field: the read is undecided, and `callers-may-run-noninteractive` on `Target` reads
/// unknown, not stopped at a guard. Control: the platform's guard stops the path.
/// ENG-382: no mark; the evidence is the undecided guard read as unrecognized (review F).
///
/// Red: in `ir_walk.rs`'s `cond_identifier`, never ask the binding (`platform` always
/// `NotAsked`): the guard stops the path again.
#[test]
fn p1_3_a_gui_allowed_read_inside_with_is_undecided() {
    let (_a, marked, _b, control) = c4h_pair();
    let q = "callers-may-run-noninteractive";
    let c = prove(&control, "H Gui::Target", q);
    assert!(
        c.stopped().contains("gui-allowed"),
        "control: the guard stops: {}",
        c.raw
    );
    assert!(!c.marked(), "control: {}", c.raw);
    let m = prove(&marked, "H Gui::Target", q);
    assert_eq!(m.answer(), "unknown", "{}", m.raw);
    assert!(m.blockers().contains("unrecognized-guard"), "{}", m.raw);
    assert!(!m.stopped().contains("gui-allowed"), "{}", m.raw);
}

const F_INSTALL: &str = r#"table 50780 "FI T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

codeunit 50781 "FI Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        L: Record "FI T";
    begin
        with L do if GuiAllowed then
            Target();
    end;

    local procedure Target()
    begin
    end;
}
"#;

/// ENG-639 (sol r1 P1-4): an install codeunit (a non-interactive entry) reaches `Target` only
/// behind `with L do if GuiAllowed then`, and "FI T" declares neither `GuiAllowed` nor
/// `Target`: both names go to the scopes outside the `with` (alc 18.0.41 probe p3,
/// /work/.al-sem/engine-notes/eng639/alc-probe/), so the platform's guard stops the path, as in
/// the control (no `with`). The undecided guard (ENG-382 review F) is the nested `with` of the
/// `..._before_a_qualified_call_...` test below.
/// DISCRIMINATION: pass `site.with_state` to the listed-name verdict even when the frame is
/// `Outer` (`full.rs`) → the guard reads unrecognized, `yes`; this fails.
#[test]
fn f_a_gui_allowed_guard_inside_a_with_on_a_table_without_it_is_the_platforms() {
    let guid = "e2660000-0000-4000-8000-0000000002f1";
    let a = tempfile::tempdir().unwrap();
    let ws = write_ws(a.path(), guid, "FI382", &[("f.al", F_INSTALL)], "");
    let b = tempfile::tempdir().unwrap();
    let control = write_ws(
        b.path(),
        guid,
        "FI382",
        &[("f.al", without_with(F_INSTALL).as_str())],
        "",
    );
    let q = "callers-may-run-noninteractive";
    let c = prove(&control, "FI Install::Target", q);
    assert!(c.stopped().contains("gui-allowed"), "control: {}", c.raw);
    let m = prove(&ws, "FI Install::Target", q);
    assert_eq!(m.answer(), c.answer(), "{}", m.raw);
    assert!(m.stopped().contains("gui-allowed"), "{}", m.raw);
    assert!(!m.blockers().contains("unrecognized-guard"), "{}", m.raw);
}

const F_INSTALL_QUALIFIED: &str = r#"table 50780 "FI T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

codeunit 50781 "FI Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        L: Record "FI T";
        H: Codeunit "FI Helper";
    begin
        with L do with L do if GuiAllowed then
            H.Target();
    end;
}

codeunit 50782 "FI Helper"
{
    procedure Target()
    begin
    end;
}
"#;

/// ENG-382 review F with a call no `with` can take (ENG-595): the install entry reaches
/// `Target` only behind an undecided `GuiAllowed` guard. ENG-432: if it is the platform's, the install
/// never gets there, so the answer is `unknown` with the `unrecognized-guard` blocker. Behind the
/// negated guard it does, so the unrecognized guard's rule holds: `yes` with the blocker and the
/// witness note. Control (no `with`): the
/// platform's guard stops the path. ENG-639: the guard sits in a nested `with` (a depth-2
/// `with` stays Unsure; a card that decides nested withs must move it).
/// DISCRIMINATION: in `callers_context::eval_gui`, ignore `platform_gui_guards`'s undecided
/// line (`(_, Some(l))` arm) → no blocker, no note at the negated guard; take 0 for `past` there → `yes`
/// at the other. This fails.
#[test]
fn f_an_undecided_gui_allowed_guard_before_a_qualified_call_is_unrecognized() {
    let guid = "e2660000-0000-4000-8000-0000000002f2";
    let a = tempfile::tempdir().unwrap();
    let ws = write_ws(
        a.path(),
        guid,
        "FI382Q",
        &[("f.al", F_INSTALL_QUALIFIED)],
        "",
    );
    let b = tempfile::tempdir().unwrap();
    let control = write_ws(
        b.path(),
        guid,
        "FI382Q",
        &[("f.al", without_with(F_INSTALL_QUALIFIED).as_str())],
        "",
    );
    let q = "callers-may-run-noninteractive";
    let c = prove(&control, "FI Helper::Target", q);
    assert!(c.stopped().contains("gui-allowed"), "control: {}", c.raw);
    let m = prove(&ws, "FI Helper::Target", q);
    assert_eq!(m.answer(), "unknown", "{}", m.raw);
    assert!(m.blockers().contains("unrecognized-guard"), "{}", m.raw);
    let c = tempfile::tempdir().unwrap();
    let negated = F_INSTALL_QUALIFIED.replace("if GuiAllowed", "if not GuiAllowed");
    let ws = write_ws(c.path(), guid, "FI382Q", &[("f.al", negated.as_str())], "");
    let m = prove(&ws, "FI Helper::Target", q);
    // ENG-382 F: an unrecognized guard's rule (yes + blocker), not a clean yes.
    assert_eq!(m.answer(), "yes", "{}", m.raw);
    assert!(m.blockers().contains("unrecognized-guard"), "{}", m.raw);
    assert!(
        m.raw.contains("past a GuiAllowed condition not recognized"),
        "{}",
        m.raw
    );
}

const E_PARENLESS: &str = r#"table 50785 "EP T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

codeunit 50786 "EP Rows"
{
    procedure P()
    var
        L: Record "EP T";
        S: Text;
    begin
        with L do with L do S := GetLastErrorText;
    end;
}
"#;
// ENG-639: the mark is a nested `with` (a depth-2 `with` stays Unsure; a single `with` on
// "EP T", which lacks the name, leaves it to the platform: alc probe p3). A card that decides
// nested withs must move it.

/// ENG-382 review E: a parens-less read of a listed name other than `GuiAllowed`
/// (`with L do S := GetLastErrorText;`) whose binding is undecided may be a user procedure
/// that commits: it is kept as a call (unknown code), so `may-commit` is `unknown`, not `no`.
/// Control (no `with`): the platform read, `no`.
/// DISCRIMINATION: in `full.rs`, read only `guiallowed` again (`listed` filter) → the read is
/// dropped, `no`; this fails.
#[test]
fn e_an_undecided_parenless_read_is_unknown_code() {
    let guid = "e2660000-0000-4000-8000-0000000002f2";
    let a = tempfile::tempdir().unwrap();
    let ws = write_ws(a.path(), guid, "EP382", &[("e.al", E_PARENLESS)], "");
    let b = tempfile::tempdir().unwrap();
    let control = write_ws(
        b.path(),
        guid,
        "EP382",
        &[("e.al", without_with(E_PARENLESS).as_str())],
        "",
    );
    assert_decided(
        &prove(&control, "EP Rows::P", "may-commit"),
        "no",
        "control",
    );
    let m = prove(&ws, "EP Rows::P", "may-commit");
    assert_eq!(m.answer(), "unknown", "{}", m.raw);
}

/// The alc probe `c5f` (the control `c5fctl` is the same text without `with L do `).
const C5F: &str = r#"table 50770 "F T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }

codeunit 50771 "F Rows"
{
    procedure R()
    var
        L: Record "F T";
    begin
        L.Insert();
        with L do Commit(); // F5C
    end;
}
"#;

/// P1-5 (§3.1, the filtered prove): `may-commit --site` on the undecided `Commit` reads
/// unknown, blocked binding-undecided, as the unfiltered question does; never "yes" from the
/// marked routine. Control (no `with`): yes both ways.
///
/// Red: in `prove.rs`'s `filtered_result`, return yes on any match again (`if matched {`
/// instead of `if matched && !root_marked {`): the marked `--site` reads yes.
#[test]
fn p1_5_a_filtered_prove_answers_no_yes_from_a_marked_routine() {
    let guid = "e2660000-0000-4000-8000-0000000002a5";
    let a = tempfile::tempdir().unwrap();
    let marked = write_ws(a.path(), guid, "C5F266", &[("f.al", C5F)], "");
    let b = tempfile::tempdir().unwrap();
    let control = write_ws(
        b.path(),
        guid,
        "C5F266",
        &[("f.al", without_with(C5F).as_str())],
        "",
    );
    let site = format!("f.al:{}", line_of(C5F, "F5C"));
    let args = ["--site", site.as_str()];
    assert_decided(
        &prove(&control, "F Rows::R", "may-commit"),
        "yes",
        "control",
    );
    assert_decided(
        &prove_with(&control, "F Rows::R", "may-commit", &args),
        "yes",
        "control --site",
    );
    assert_undecided(&prove(&marked, "F Rows::R", "may-commit"), "unfiltered");
    let m = prove_with(&marked, "F Rows::R", "may-commit", &args);
    assert_undecided(&m, "--site");
    assert!(m.rests_on_unknown_code(), "{}", m.raw);
}

/// The alc probe `c6u`: a codeunit variable named `File` with its own `Upload` and
/// `UploadIntoStream`, and the platform's `File.UploadIntoStream`.
const C6U: &str = r#"codeunit 50780 "U Fake"
{
    procedure Upload(a: Integer)
    begin
    end;

    procedure UploadIntoStream(a: Integer)
    begin
    end;
}

codeunit 50781 "U Rows"
{
    procedure Shadow()
    var
        File: Codeunit "U Fake";
    begin
        File.Upload(1);
        File.UploadIntoStream(1);
    end;

    procedure Real()
    var
        InS: InStream;
        FileName: Text;
    begin
        File.UploadIntoStream('t', '', '', FileName, InS);
    end;
}
"#;

/// P2-1 (row 16, the `File` pairs): a codeunit variable named `File` opens no file dialog:
/// `reaches-ui` no and no `UI_FILE_DIALOG` row. The platform's `File.UploadIntoStream` keeps
/// its row, decided and unmarked.
///
/// Red: drop the `"file"` arm of `full::member_verdict_asked`: `Shadow`'s sites are not
/// asked, the receiver's spelling opens a dialog again, `reaches-ui` reads yes.
#[test]
fn p2_1_a_variable_named_file_opens_no_dialog() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_ws(
        t.path(),
        "e2660000-0000-4000-8000-0000000002a6",
        "C6U266",
        &[("a.al", C6U)],
        "",
    );
    assert_decided(&prove(&ws, "U Rows::Real", "reaches-ui"), "yes", "real");
    assert!(digest(&ws, "U Rows::Real").contains("UI_FILE_DIALOG"));
    assert_decided(&prove(&ws, "U Rows::Shadow", "reaches-ui"), "no", "shadow");
    let d = digest(&ws, "U Rows::Shadow");
    assert!(!d.contains("UI_FILE_DIALOG"), "{d}");
}

// ---------------------------------------------------------------------------
// Round 3 (sol P1-3, Fable P1-1, Fable P1-2). alc 18.0.41 compiles `S_SRC` and both
// `NW_SRC` workspaces clean (scratchpad r3/b, r3/nw; fr3/nw for the feature).
// ---------------------------------------------------------------------------

const S_SRC: &str = r#"table 50000 "S T" { fields { field(1; K; Integer) { } } keys { key(PK; K) { } } }
page 50001 "S P"
{
    procedure RunModal(a: Integer; b: Integer) begin end;
}
codeunit 50002 "S F"
{
    procedure RunModal(a: Integer) begin Message('hi'); end;
    procedure LogMessage(a: Text; b: Text) begin Commit(); end;
}
codeunit 50003 "S Use"
{
    procedure Own()
    var
        P: Page "S P";
    begin
        P.RunModal(1, 2);
    end;

    procedure Real()
    var
        P: Page "S P";
    begin
        P.RunModal();
    end;

    procedure Page(): Codeunit "S F"
    begin
        Commit();
    end;

    procedure ShadowRun()
    begin
        Page.RunModal(1);
    end;

    procedure Session(): Codeunit "S F"
    begin
    end;

    procedure ShadowLog()
    begin
        Session.LogMessage('a', 'b');
    end;

    procedure RealBetween()
    var
        L: Record "S T";
        P: Page "S P";
    begin
        L.Insert(); // SRA
        P.RunModal();
        L.Modify(); // SRB
    end;

    procedure OwnBetween()
    var
        L: Record "S T";
        P: Page "S P";
    begin
        L.Insert(); // SOA
        P.RunModal(1, 2);
        L.Modify(); // SOB
    end;

    // sol r4-confirm P1-2: A, a clean commit, then a marked helper whose tentative page run
    // is the only route to B.
    procedure Cr2()
    var
        L: Record "S T";
    begin
        L.Insert(); // S2A
        Commit();
        Helper2();
    end;

    local procedure Helper2()
    begin
        Page.RunModal(50005);
    end;

    // sol r5-confirm P1-1: the same, with the tentative run in the SECOND `#if` arm of
    // `Helper3`; the first arm is empty and unmarked.
    procedure Cr3()
    var
        L: Record "S T";
    begin
        L.Insert(); // S3A
        Commit();
        Helper3();
    end;

#if CLEAN266
    local procedure Helper3()
    begin
    end;
#else
    local procedure Helper3()
    begin
        Page.RunModal(50005);
    end;
#endif

    // sol r5-confirm P1-2: a caller marked binding-undecided passes the only persistent
    // record to `Writer`.
    procedure Writer(var R: Record "S T")
    begin
        R.Insert();
    end;

    procedure CallW()
    var
        L: Record "S T";
    begin
        Session.LogMessage('a', 'b');
        Writer(L);
    end;
}
page 50005 "S B Page"
{
    trigger OnOpenPage()
    var
        L: Record "S T";
    begin
        L.Modify(); // S2B
    end;
}
"#;

/// `S_SRC` without the codeunit's own `procedure Page()`: `Page.RunModal(…)` is the platform's.
fn s_src_without_own_page() -> String {
    let own = "    procedure Page(): Codeunit \"S F\"\n    begin\n        Commit();\n    end;\n";
    assert_eq!(
        S_SRC.matches(own).count(),
        1,
        "precondition: one own Page()"
    );
    S_SRC.replace(own, "")
}

fn s_ws(t: &Path) -> PathBuf {
    write_ws(
        t,
        "e2660000-0000-4000-8000-0000000003a1",
        "S266",
        &[("s.al", S_SRC)],
        "",
    )
}

/// sol r3 P1-3: `P.RunModal(1, 2)` on a `Page "S P"` variable binds the page's own
/// two-argument procedure, which opens no window: `reaches-ui` no. `P.RunModal()` starts the
/// page: yes.
///
/// Red: "no `runs_own_procedure` set" (`program_calls`) and "the cone ignores the flag" each
/// give yes for `Own`.
#[test]
fn r3_a_page_variables_own_procedure_opens_no_window() {
    let t = tempfile::tempdir().unwrap();
    let ws = s_ws(t.path());
    assert_decided(&prove(&ws, "S Use::Real", "reaches-ui"), "yes", "real");
    assert_decided(&prove(&ws, "S Use::Own", "reaches-ui"), "no", "own");
}

/// sol r3 P1-3, `commit-between`: between a write and B, `P.RunModal()` gets the window label
/// (`runmodal-pending-write`); the own procedure's `P.RunModal(1, 2)` gets none.
///
/// Red: "`window_kind` ignores the flag" labels `OwnBetween`'s call too.
#[test]
fn r3_an_own_procedure_gets_no_window_label() {
    let t = tempfile::tempdir().unwrap();
    let ws = s_ws(t.path());
    for (routine, tag, want) in [("RealBetween", "SR", true), ("OwnBetween", "SO", false)] {
        let a = format!("s.al:{}", line_of(S_SRC, &format!("{tag}A")));
        let b = format!("s.al:{}", line_of(S_SRC, &format!("{tag}B")));
        let p = prove_with(
            &ws,
            &format!("S Use::{routine}"),
            "commit-between",
            &["--after", a.as_str(), "--before", b.as_str()],
        );
        assert_ne!(p.answer(), "?", "precondition: answered: {}", p.raw);
        assert_eq!(
            p.raw.contains("runmodal-pending-write"),
            want,
            "{routine}: {}",
            p.raw
        );
    }
}

/// Fable r3 P1-1 and r4 P1-1: the codeunit's own `procedure Page()` takes the name `Page`, so
/// `Page.RunModal(1)` calls `Page()` (which commits) and then `S F`'s `RunModal` (which shows a
/// message); `Session.LogMessage('a', 'b')` calls `S F`'s `LogMessage` (which commits). alc
/// 18.0.41 compiles it clean (scratchpad `r3/b`). The model has no edge to either call, so the
/// sites read undecided and the routines are marked: every answer "unknown", never the
/// platform's reading (a page run: yes) nor a decided "no".
///
/// Red: "the own procedure reads `Declared`" (r3's rule) gives a decided "no"; "no own-routine
/// search" reads the keyword run: `reaches-ui` yes, decided.
#[test]
fn r3_an_own_procedure_named_page_takes_the_receiver() {
    let t = tempfile::tempdir().unwrap();
    let ws = s_ws(t.path());
    for (routine, q) in [
        ("ShadowRun", "reaches-ui"),
        ("ShadowRun", "may-commit"),
        ("ShadowLog", "may-commit"),
    ] {
        let p = prove(&ws, &format!("S Use::{routine}"), q);
        assert_undecided(&p, &format!("{routine} {q}"));
    }
}

const NW_SRC: &str = r#"table 50000 "NW T"
{
    fields { field(1; K; Integer) { } field(2; Report; Integer) { } }
    keys { key(PK; K) { } }
    procedure Commit() begin end;
}
report 50001 "NW R" { ProcessingOnly = true; dataset { dataitem(D; "NW T") { } } }
PRAGMA
page 50002 "NW Page"
{
    SourceTable = "NW T";
    procedure RunIt()
    begin
        Report.Run(Report::"NW R");
    end;

    procedure CommitIt()
    begin
        Commit();
    end;
}
"#;

/// Fable r3 P1-2: with implicit `with` off (the app's `NoImplicitWith` feature, or
/// `#pragma implicitwith disable` before the page), the source table's members do not take
/// a bare name: `Report.Run(…)` runs the report (`reaches-ui` yes) though the table has a
/// field `Report`, and a bare `Commit()` commits (`may-commit` yes) though it has a
/// `procedure Commit()` (alc 18.0.41 compiles both workspaces clean, r3/nw and r3/nwc).
///
/// Red: "Step 3a ignores `ImplicitWith::Off`" (`receiver.rs`) gives `reaches-ui` no; "Step 3
/// ignores it" (`resolver.rs`) gives `may-commit` no; "the app flag is not filled"
/// (`build.rs`) fails the feature workspace only.
#[test]
fn r3_no_implicit_with_leaves_the_platform_name_to_the_platform() {
    let t = tempfile::tempdir().unwrap();
    let feature = write_ws(
        &t.path().join("f"),
        "e2660000-0000-4000-8000-0000000003a2",
        "NWF266",
        &[("nw.al", NW_SRC.replace("PRAGMA\n", "").as_str())],
        "",
    );
    let app = std::fs::read_to_string(feature.join("app.json")).unwrap();
    let app = app.replace(r#""runtime""#, r#""features":["NoImplicitWith"],"runtime""#);
    assert!(app.contains("NoImplicitWith"), "precondition: {app}");
    std::fs::write(feature.join("app.json"), app).unwrap();
    let pragma = write_ws(
        &t.path().join("p"),
        "e2660000-0000-4000-8000-0000000003a3",
        "NWP266",
        &[(
            "nw.al",
            NW_SRC
                .replace("PRAGMA", "#pragma implicitwith disable")
                .as_str(),
        )],
        "",
    );
    for (what, ws) in [("feature", &feature), ("pragma", &pragma)] {
        assert_decided(&prove(ws, "NW Page::RunIt", "reaches-ui"), "yes", what);
        assert_decided(&prove(ws, "NW Page::CommitIt", "may-commit"), "yes", what);
    }
    // A pragma inside the page: the lowerer does not place it against the call, so the state
    // is not known and both calls are undecided (the routine is marked). alc 18.0.41 binds the
    // field here (AL0132 on `Report.Run`): the safe side, never a decided platform answer.
    let inside = write_ws(
        &t.path().join("i"),
        "e2660000-0000-4000-8000-0000000003a4",
        "NWI266",
        &[(
            "nw.al",
            NW_SRC
                .replace("PRAGMA\n", "")
                .replace(
                    "    SourceTable = \"NW T\";",
                    "#pragma implicitwith disable\n    SourceTable = \"NW T\";",
                )
                .as_str(),
        )],
        "",
    );
    assert_undecided(&prove(&inside, "NW Page::RunIt", "reaches-ui"), "inside");
    assert_undecided(&prove(&inside, "NW Page::CommitIt", "may-commit"), "inside");
}

// ---------------------------------------------------------------------------
// Round 5 (sol r4-confirm): an edge out of a marked routine is no firm route. alc 18.0.41
// compiles each fixture and its control clean (scratchpad r5/t, r5/tc, r5/s, r5/sc).
// ---------------------------------------------------------------------------

const T_SRC: &str = r#"codeunit 50010 "T F" { procedure CreateTask(C: Integer; F: Integer) begin end; }
codeunit 50011 "T Job" { trigger OnRun() begin end; }
codeunit 50012 "T Use"
{
    procedure TaskScheduler(): Codeunit "T F" begin end;

    procedure Start()
    begin
        TaskScheduler.CreateTask(Codeunit::"T Job", 0);
    end;
}
"#;

/// sol r4-confirm P1-1: beside the codeunit's own `TaskScheduler()`, `TaskScheduler.CreateTask(
/// Codeunit::"T Job", 0)` calls `T F`'s `CreateTask`, which starts nothing; the site is undecided
/// and `Start` is marked, but the background edge is kept. `T Job`'s `OnRun` is no firm
/// background entry: `callers-may-run-noninteractive` unknown. Control (no own procedure, the
/// platform starts the task): yes.
///
/// Red: "`entry` admits every background target" (`callers_context`, `firm_background` not
/// asked) gives yes.
#[test]
fn r5_an_undecided_start_is_no_firm_background_entry() {
    let t = tempfile::tempdir().unwrap();
    let marked = write_ws(
        &t.path().join("m"),
        "e2660000-0000-4000-8000-0000000005a1",
        "T266",
        &[("t.al", T_SRC)],
        "",
    );
    let own = "    procedure TaskScheduler(): Codeunit \"T F\" begin end;\n";
    assert_eq!(T_SRC.matches(own).count(), 1, "precondition");
    let control = write_ws(
        &t.path().join("c"),
        "e2660000-0000-4000-8000-0000000005a1",
        "T266",
        &[("t.al", T_SRC.replace(own, "").as_str())],
        "",
    );
    let q = "callers-may-run-noninteractive";
    assert_decided(&prove(&control, "T Job::OnRun", q), "yes", "control");
    let m = prove(&marked, "T Job::OnRun", q);
    assert_undecided(&m, "marked");
    assert!(m.rests_on_unknown_code(), "{}", m.raw);
}

/// sol r4-confirm P1-2: `Cr2` does A, a clean `Commit()`, then calls `Helper2`, whose
/// `Page.RunModal(50005)` is taken by the codeunit's own `Page()` (undecided; `Helper2` marked).
/// The run is the only route to B (in `S B Page`'s `OnOpenPage`), so the commit between is no
/// "yes": unknown. Control (no own `Page()`, the platform runs the page): yes.
///
/// Red: "`pair` judges a route through a marked routine" gives yes.
#[test]
fn r5_a_tentative_run_is_no_route_to_b() {
    let t = tempfile::tempdir().unwrap();
    let marked = s_ws(&t.path().join("m"));
    let control_src = s_src_without_own_page();
    let control = write_ws(
        &t.path().join("c"),
        "e2660000-0000-4000-8000-0000000003a1",
        "S266",
        &[("s.al", control_src.as_str())],
        "",
    );
    let a = format!("s.al:{}", line_of(S_SRC, "S2A"));
    let b = format!("s.al:{}", line_of(S_SRC, "S2B"));
    let ca = format!("s.al:{}", line_of(&control_src, "S2A"));
    let cb = format!("s.al:{}", line_of(&control_src, "S2B"));
    let between = |ws: &Path, a: &str, b: &str| {
        prove_with(
            ws,
            "S Use::Cr2",
            "commit-between",
            &["--after", a, "--before", b],
        )
    };
    assert_decided(&between(&control, &ca, &cb), "yes", "control");
    let m = between(&marked, &a, &b);
    assert_undecided(&m, "marked");
    assert!(m.rests_on_unknown_code(), "{}", m.raw);
}

/// sol r5-confirm P1-1: `Cr3` is `Cr2` with the tentative run in the SECOND `#if` arm of
/// `Helper3` (the first arm is empty, unmarked). The mark is read on every arm, so the commit
/// between is unknown. Control (no own `Page()`): yes.
///
/// Red: "`Walk::marked` reads only the first row of a stable id" gives yes.
#[test]
fn r6_a_marked_second_if_arm_is_no_route_to_b() {
    let t = tempfile::tempdir().unwrap();
    let marked = s_ws(&t.path().join("m"));
    let control_src = s_src_without_own_page();
    let control = write_ws(
        &t.path().join("c"),
        "e2660000-0000-4000-8000-0000000003a1",
        "S266",
        &[("s.al", control_src.as_str())],
        "",
    );
    let a = format!("s.al:{}", line_of(S_SRC, "S3A"));
    let b = format!("s.al:{}", line_of(S_SRC, "S2B"));
    let ca = format!("s.al:{}", line_of(&control_src, "S3A"));
    let cb = format!("s.al:{}", line_of(&control_src, "S2B"));
    let between = |ws: &Path, a: &str, b: &str| {
        prove_with(
            ws,
            "S Use::Cr3",
            "commit-between",
            &["--after", a, "--before", b],
        )
    };
    assert_decided(&between(&control, &ca, &cb), "yes", "control");
    let m = between(&marked, &a, &b);
    assert_undecided(&m, "marked");
    assert!(m.rests_on_unknown_code(), "{}", m.raw);
}

/// `S_SRC` with `CallW`'s undecided `Session.LogMessage` call removed, so `CallW` is not marked.
/// (Dropping the own `Session()` instead would not compile: the platform's `LogMessage` takes
/// more arguments, alc AL0126.)
fn s_src_callw_unmarked() -> String {
    let call = "        Session.LogMessage('a', 'b');\n        Writer(L);\n";
    assert_eq!(
        S_SRC.matches(call).count(),
        1,
        "precondition: one marked call in CallW"
    );
    S_SRC.replace(call, "        Writer(L);\n")
}

/// sol r5-confirm P1-2: `Writer(var R)` writes whatever its caller passes; the only caller,
/// `CallW`, passes a persistent record and also holds an undecided `Session.LogMessage` (it may
/// be the codeunit's own). ENG-382: that call is unknown code, not a guard: `CallW` passes the
/// persistent record in every returning variant, so its frame is climbed and `writes-table`
/// is `yes`, as the control (`CallW` without that call).
///
/// Red: "the caller climb refuses a frame with unknown code" gives unknown.
#[test]
fn r6_a_marked_caller_is_no_writes_table_witness() {
    let t = tempfile::tempdir().unwrap();
    let marked = s_ws(&t.path().join("m"));
    let control_src = s_src_callw_unmarked();
    let control = write_ws(
        &t.path().join("c"),
        "e2660000-0000-4000-8000-0000000003a1",
        "S266",
        &[("s.al", control_src.as_str())],
        "",
    );
    let q = "writes-table:S T";
    assert_decided(&prove(&control, "S Use::Writer", q), "yes", "control");
    assert_decided(&prove(&marked, "S Use::Writer", q), "yes", "marked");
}
