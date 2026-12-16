//! ENG-382: an undecided call site is the join of its two readings (design
//! `/work/.al-sem/engine-notes/eng382/design.md` §2, §7). A call inside `with L do` to a name
//! the platform also has (`Commit`, `Error`, `Message`, `GuiAllowed`) is undecided while `L`'s
//! table may declare a procedure of that name: it is the platform call (P) or an unknown user
//! procedure (U). The engine must answer as if it did not know which.
//!
//! The join harness: fixture J (alc 18.0.41 probe `/work/.al-sem/engine-notes/eng382/alc/`)
//! in its undecided form and five decided variants:
//! - `p`: `with L do ` removed, so every site is the platform call;
//! - `uquiet`, `ucommit`, `uerror`, `ueffects`: table `J T` declares `Commit`, `Error`,
//!   `Message` and `GuiAllowed`, and every site calls it as `L.<name>`, a user procedure that does
//!   nothing, commits, raises an error, or writes and shows a message. (`with L do <name>` binds
//!   to the same procedure, but the engine reads every listed name inside `with` as undecided, so
//!   it would be no decided variant.)
//!
//! The rule (design §7, r7 correction accepted by both reviewers): a decided `no` must equal all
//! five variants; a decided `yes` to a MUST question must equal all five; a decided `yes` to a
//! MAY question must hold on every variant that returns from the site (`p`, `uquiet`, `ucommit`,
//! `ueffects`; `uerror` never returns, so a witness after the site cannot run there). Where the
//! variants disagree on a row, `unknown` is the only right answer, and each row's expected word
//! was written before any run (`alc/expected.md`).

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const GUID: &str = "38200000-0000-4000-8000-000000000001";

/// Fixture J. Every undecided site is `with L do with L do <call>` on one line, so the `p`
/// variant removes the prefix without moving a line.
/// ENG-639: the marks rely on a depth-2 `with` staying Unsure (a single `with` on "J T", which
/// lacks the name, binds the outer scope: alc 18.0.41 probe p3); a card that decides nested
/// withs must move them. (`Commit` keeps its own rule and is undecided in a single `with` too;
/// nested only to keep one shape.)
const J_SRC: &str = r#"table 50800 "J T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
    // UPROCS
}

table 50801 "J T2"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

codeunit 50802 "J Rows"
{
    // S1: commit-between S1A..S1B; the commit is decided, B sits behind an undecided guard.
    procedure S1()
    var
        L2: Record "J T2";
    begin
        L2.Insert(); // S1A
        Commit();
        Finish1();
    end;

    local procedure Finish1()
    var
        L: Record "J T";
        L2: Record "J T2";
    begin
        with L do with L do if GuiAllowed() then L2.Modify(); // S1B
    end;

    // S1c: the commit itself is undecided.
    procedure S1c()
    var
        L: Record "J T";
        L2: Record "J T2";
    begin
        L2.Insert(); // S1cA
        with L do with L do Commit();
        L2.Modify(); // S1cB
    end;

    // M15: the caller commits before entry; the undecided site is inside the queried body.
    procedure C15()
    var
        L2: Record "J T2";
    begin
        L2.Insert();
        Commit();
        Mid15();
    end;

    local procedure Mid15()
    var
        L: Record "J T";
    begin
        with L do with L do Message('x');
    end;

    // M20: the caller inserts before entry; the undecided site is inside the queried body.
    procedure C20()
    var
        L2: Record "J T2";
    begin
        L2.Insert();
        Mid20();
    end;

    local procedure Mid20()
    var
        L: Record "J T";
    begin
        with L do with L do Message('x');
    end;

    // M17: an undecided Error, then a decided commit and B.
    procedure S17()
    var
        L: Record "J T";
        L2: Record "J T2";
    begin
        L2.Insert(); // S17A
        with L do with L do Error('x');
        Commit();
        L2.Modify(); // S17B
    end;

    // M19: a firm Insert after an undecided call.
    procedure C19()
    var
        L: Record "J T";
        L2: Record "J T2";
    begin
        with L do with L do Message('x');
        L2.Insert();
        Target19();
    end;

    local procedure Target19()
    begin
    end;

    // §4.1 own unknown call: a write, then an undecided Commit, then the target.
    procedure Own41()
    var
        L: Record "J T";
        L2: Record "J T2";
    begin
        L2.Insert();
        with L do with L do Commit();
        Target41();
    end;

    local procedure Target41()
    begin
    end;

    // §4.1 side cone: a write, then a call whose cone holds the undecided Commit.
    procedure Side41()
    var
        L2: Record "J T2";
    begin
        L2.Insert();
        SideCall();
        TargetS();
    end;

    local procedure SideCall()
    var
        L: Record "J T";
    begin
        with L do with L do Commit();
    end;

    local procedure TargetS()
    begin
    end;

    // §4.1 across frames: Outer writes, Middle runs the undecided Commit before the target.
    procedure Outer()
    var
        L2: Record "J T2";
    begin
        L2.Insert();
        Middle();
    end;

    local procedure Middle()
    var
        L: Record "J T";
    begin
        with L do with L do Commit();
        TargetM();
    end;

    local procedure TargetM()
    begin
    end;

    // §4.1: a write after the last undecided call stays firm.
    procedure After41()
    var
        L: Record "J T";
        L2: Record "J T2";
    begin
        with L do with L do Commit();
        L2.Insert();
        TargetA();
    end;

    local procedure TargetA()
    begin
    end;

    // §4.1: no write anywhere, an undecided call before the target (unknown, not no).
    procedure NoWrite()
    var
        L: Record "J T";
    begin
        with L do with L do Message('x');
        TargetN();
    end;

    local procedure TargetN()
    begin
    end;

    // reaches-ui: an undecided Message is no witness; a decided one is.
    procedure Ui()
    var
        L: Record "J T";
    begin
        with L do with L do Message('x');
    end;

    procedure UiDecided()
    var
        L: Record "J T";
    begin
        with L do with L do Message('x');
        Message('y');
    end;

    // sol 4: the pending write sits behind an undecided guard; its witness prints the guard.
    procedure Sol4()
    var
        L: Record "J T";
        L2: Record "J T2";
    begin
        with L do with L do if GuiAllowed() then L2.Insert(); // Sol4W
        TargetG4();
    end;

    local procedure TargetG4()
    begin
    end;
}

// Fable's GuiAllowed shape: a non-interactive entry reaches the target only behind an
// undecided `GuiAllowed()` (`L`'s table may declare it).
codeunit 50804 "J Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        L: Record "J T";
    begin
        with L do with L do if GuiAllowed() then TargetGI();
    end;

    local procedure TargetGI()
    begin
    end;
}
"#;

/// The platform `Error`/`Message`, from a codeunit no own procedure shadows (alc rejects
/// `System.Error` inside the table: AL0132).
const PLAT_SRC: &str = r#"
codeunit 50803 "J Plat"
{
    procedure Fail()
    begin
        Error('u');
    end;

    procedure Say()
    begin
        Message('u');
    end;
}
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Variant {
    Und,
    P,
    UQuiet,
    UCommit,
    UError,
    UEffects,
}

use Variant::*;

impl Variant {
    /// The variant returns from the site: every one but `uerror`, and `p` too when the site is
    /// an `Error` (the platform's raises; review O).
    pub(crate) fn returns(self, error_site: bool) -> bool {
        self != UError && !(error_site && self == P)
    }

    /// Bodies of `Commit`, `Error`, `Message`, `GuiAllowed` in table `J T`.
    fn bodies(self) -> Option<[&'static str; 4]> {
        match self {
            Und | P => None,
            UQuiet => Some(["", "", "", "exit(true);"]),
            UCommit => Some([
                "Database.Commit();",
                "Database.Commit();",
                "Database.Commit();",
                "Database.Commit(); exit(true);",
            ]),
            UError => Some(["P.Fail();", "P.Fail();", "P.Fail();", "P.Fail();"]),
            UEffects => Some([
                "L2.Insert(); P.Say();",
                "L2.Insert(); P.Say();",
                "L2.Insert(); P.Say();",
                "L2.Insert(); P.Say(); exit(true);",
            ]),
        }
    }

    fn source(self) -> String {
        assert_eq!(J_SRC.matches("    // UPROCS\n").count(), 1);
        match self {
            Und => J_SRC.to_string(),
            P => {
                let s = J_SRC.replace("with L do ", "");
                assert!(!s.contains("with L do"), "every site is on one line");
                s
            }
            _ => {
                let [c, e, m, g] = self.bodies().unwrap();
                let procs: String = [
                    ("Commit()", c),
                    ("Error(Msg: Text)", e),
                    ("Message(Msg: Text)", m),
                    ("GuiAllowed(): Boolean", g),
                ]
                .iter()
                .map(|(sig, body)| {
                    format!(
                        "    procedure {sig}\n    var\n        L2: Record \"J T2\";\n        P: Codeunit \"J Plat\";\n    begin\n        {body}\n    end;\n\n"
                    )
                })
                .collect();
                // The call names `L`'s procedure outright, so the engine reads it decided (inside
                // the nested `with` it binds to the same procedure, but the engine leaves a
                // depth-2 `with` undecided).
                let s = J_SRC
                    .replace("    // UPROCS\n", &procs)
                    .replace("with L do with L do if ", "if L.")
                    .replace("with L do with L do ", "L.");
                assert!(!s.contains("with L do"), "every site is on one line");
                s + PLAT_SRC
            }
        }
    }
}

/// One workspace per variant.
pub(crate) struct Fixture {
    _dirs: Vec<tempfile::TempDir>,
    pub(crate) ws: Vec<(Variant, PathBuf, String)>,
}

pub(crate) fn write_ws(root: &Path, src: &str) -> PathBuf {
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"{GUID}","name":"J382","publisher":"t","version":"1.0.0.0","runtime":"15.0","idRanges":[{{"from":50000,"to":59999}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src").join("j.al"), src).unwrap();
    ws
}

pub(crate) fn fixture() -> Fixture {
    let mut dirs = Vec::new();
    let mut ws = Vec::new();
    for v in [Und, P, UQuiet, UCommit, UError, UEffects] {
        let d = tempfile::tempdir().unwrap();
        let src = v.source();
        ws.push((v, write_ws(d.path(), &src), src));
        dirs.push(d);
    }
    Fixture { _dirs: dirs, ws }
}

/// `j.al:<line>:<column>` of the `L2.` write on the line tagged `tag` (a line may hold a guard
/// call before it, so the column picks the write).
pub(crate) fn site_of(src: &str, tag: &str) -> String {
    let marker = format!("// {tag}");
    let (ix, line) = src
        .lines()
        .enumerate()
        .find(|(_, l)| l.trim_end().ends_with(&marker))
        .unwrap_or_else(|| panic!("no line marked {tag}"));
    let col = line
        .rfind("L2.")
        .unwrap_or_else(|| panic!("{tag}: no L2 write"));
    format!("j.al:{}:{}", ix + 1, col + 1)
}

pub(crate) struct Proved {
    pub(crate) v: Value,
    pub(crate) raw: String,
}

impl Proved {
    pub(crate) fn answer(&self) -> &str {
        self.v["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or("?")
    }
}

pub(crate) fn prove(ws: &Path, routine: &str, question: &str, extra: &[String]) -> Proved {
    let mut args = vec![
        "prove".to_string(),
        ws.to_str().unwrap().to_string(),
        routine.to_string(),
        question.to_string(),
    ];
    args.extend_from_slice(extra);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(&args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let raw = String::from_utf8_lossy(&out.stdout).replace('\r', "");
    let v = serde_json::from_str(&raw).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}\nstdout: {raw}\nstderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    Proved { v, raw }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// "on some route": a `yes` names one witness.
    May,
    /// "on every route": a `yes` holds whatever the site does.
    Must,
}

/// The harness rule (module doc) for one answer `und` of the undecided form against the
/// decided variants' answers: a `no` must equal every variant, a MUST `yes` every variant, a
/// MAY `yes` every variant that returns from the site. Any other word binds nothing.
pub(crate) fn rule(
    und: &str,
    kind: Kind,
    others: &[(Variant, String)],
    error_site: bool,
) -> Result<(), String> {
    let binds = |v: Variant| match und {
        "no" => true,
        "yes" => kind == Kind::Must || v.returns(error_site),
        _ => false,
    };
    match others.iter().find(|(v, a)| binds(*v) && a != und) {
        Some((v, a)) => Err(format!(
            "a decided {und} must hold on {v:?}, which answers {a}"
        )),
        None => Ok(()),
    }
}

/// One row: `question` on `routine` in every variant; `between` names the `--after`/`--before`
/// tags of `commit-between`. Asserts the harness rule, then that the undecided form answers
/// `want`. For `want == "unknown"` the variants must disagree (else the row's expectation is
/// wrong, not the engine).
fn row(
    f: &Fixture,
    routine: &str,
    question: &str,
    between: Option<(&str, &str)>,
    kind: Kind,
    want: &str,
) {
    row_while(f, routine, question, between, kind, want, None, false);
}

/// [`row`], but where a decided variant's answer is wrong for a reason outside ENG-382,
/// `wrong_variants` names the card: the "variants disagree" check is then skipped, never the
/// harness rule. `error_site`: the undecided site is an `Error` ([`Variant::returns`]).
#[allow(clippy::too_many_arguments)]
fn row_while(
    f: &Fixture,
    routine: &str,
    question: &str,
    between: Option<(&str, &str)>,
    kind: Kind,
    want: &str,
    wrong_variants: Option<&str>,
    error_site: bool,
) {
    let mut answers = Vec::new();
    let mut und = None;
    for (v, ws, src) in &f.ws {
        let mut extra: Vec<String> = between
            .map(|(a, b)| {
                vec![
                    "--after".into(),
                    site_of(src, a),
                    "--before".into(),
                    site_of(src, b),
                ]
            })
            .unwrap_or_default();
        // A public caller would make every variant `unknown` (apps that depend on this one may
        // call it), so no variant would decide: the callers' questions read this app alone.
        if question.starts_with("callers-") {
            extra.push("--no-dependents".into());
        }
        let p = prove(ws, routine, question, &extra);
        assert_ne!(p.answer(), "?", "{v:?} answered: {}", p.raw);
        if *v == Und {
            und = Some(p);
        } else {
            answers.push((*v, p.answer().to_string(), p.raw));
        }
    }
    let und = und.unwrap();
    let table: Vec<String> = answers
        .iter()
        .map(|(v, a, _)| format!("{v:?}={a}"))
        .collect();
    let what = format!("{routine} {question}: variants {}", table.join(" "));
    let words: Vec<(Variant, String)> = answers.iter().map(|(v, a, _)| (*v, a.clone())).collect();
    if let Err(e) = rule(und.answer(), kind, &words, error_site) {
        panic!("{what}: {e}: {}", und.raw);
    }
    assert_eq!(und.answer(), want, "{what}: undecided: {}", und.raw);
    // Review M: `unknown` is required only when the variants rule out both decided words: a
    // variant decides `yes` (so no `no`), and a variant that binds a `yes` decides `no`. Variants
    // that all answer `unknown` disagree on nothing.
    if want == "unknown" && wrong_variants.is_none() {
        let some_yes = answers.iter().any(|(_, a, _)| a == "yes");
        let binding_no = answers
            .iter()
            .any(|(v, a, _)| a == "no" && (kind == Kind::Must || v.returns(error_site)));
        assert!(
            some_yes && binding_no,
            "{what}: the variants do not rule out both decided words, so `unknown` is no \
             expectation of the join"
        );
    }
}

#[test]
fn s1_decided_commit_before_an_undecided_guard() {
    row(
        &fixture(),
        "J Rows::S1",
        "commit-between",
        Some(("S1A", "S1B")),
        Kind::May,
        "yes",
    );
}

#[test]
fn s1c_an_undecided_commit_is_no_commit() {
    row(
        &fixture(),
        "J Rows::S1c",
        "commit-between",
        Some(("S1cA", "S1cB")),
        Kind::May,
        "unknown",
    );
}

#[test]
fn m15_caller_committed_before_entry() {
    row(
        &fixture(),
        "J Rows::Mid15",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "no",
    );
}

#[test]
fn m20_caller_inserted_before_entry() {
    row(
        &fixture(),
        "J Rows::Mid20",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "yes",
    );
}

/// M17: `throws-error` is `yes` in every variant from the `Insert` before the site (a key
/// clash raises), so the undecided form keeps that `yes`: its witness does not pass the site.
#[test]
fn m17_an_undecided_error_keeps_the_insert_error() {
    row_while(
        &fixture(),
        "J Rows::S17",
        "throws-error",
        None,
        Kind::May,
        "yes",
        None,
        true,
    );
}

/// M17's commit-between, its own test (review O: it never ran behind the first row). The
/// platform `Error` (P) raises, so P does not return from the site and binds no `yes`: the
/// variants (P=no, the returning U variants yes) allow `yes` or `unknown`.
// ENG-595: S17's own `Commit()` is after its `with` in a clean parse, so it is decided (under
// ENG-431 it read undecided and the engine said `unknown`): `yes`, which the rule allows.
#[test]
fn m17_an_undecided_error_then_a_commit() {
    row_while(
        &fixture(),
        "J Rows::S17",
        "commit-between",
        Some(("S17A", "S17B")),
        Kind::May,
        "yes",
        None,
        true,
    );
}

#[test]
fn m19_a_firm_write_after_the_site() {
    row(
        &fixture(),
        "J Rows::Target19",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "yes",
    );
}

#[test]
fn own41_an_own_undecided_commit_opens_the_write() {
    row(
        &fixture(),
        "J Rows::Target41",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "unknown",
    );
}

/// Side41: `p` and `ucommit` should answer `no` (`SideCall` commits before `TargetS`), but
/// answer `yes` on b7e3322d3: a commit inside a called routine is not read as a clear
/// (ENG-427). Until ENG-427 the variants all say `yes`, so the "variants disagree" check is
/// skipped here; the undecided form must still say `unknown` (§4.1: the side cone holds
/// unknown code). When ENG-427 lands, turn this back into [`row`].
#[test]
fn side41_a_side_cone_commit_opens_the_write() {
    row_while(
        &fixture(),
        "J Rows::TargetS",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "unknown",
        Some("ENG-427"),
        false,
    );
}

#[test]
fn outer41_a_commit_in_a_middle_frame_opens_the_write() {
    row(
        &fixture(),
        "J Rows::TargetM",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "unknown",
    );
}

#[test]
fn after41_a_write_after_the_site_stays_firm() {
    row(
        &fixture(),
        "J Rows::TargetA",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "yes",
    );
}

#[test]
fn nowrite_unknown_code_before_the_target_is_no_no() {
    row(
        &fixture(),
        "J Rows::TargetN",
        "callers-have-pending-writes",
        None,
        Kind::May,
        "unknown",
    );
}

// The GuiAllowed row moved to `cli_eng266_platform_calls::f_an_undecided_gui_allowed_guard_*`:
// here the caller was a public procedure, not a non-interactive entry, so every variant read
// `unknown` (publication-unknown) and the row could test nothing (review M's check).

#[test]
fn ui_an_undecided_message_is_no_witness() {
    let f = fixture();
    row(&f, "J Rows::Ui", "reaches-ui", None, Kind::May, "unknown");
    // ENG-595: UiDecided's `Message('y')` is after its `with` in a clean parse, so it is the
    // platform's (under ENG-431 it read undecided: `unknown`): `yes`, as every variant says.
    row(
        &f,
        "J Rows::UiDecided",
        "reaches-ui",
        None,
        Kind::May,
        "yes",
    );
}

/// ENG-382 step 3: `policy check` notes a violation in a routine with an undecided call site
/// (`S1c`: `with L do Commit()`), read from the model's `BindingUndecided` edge: its
/// confidence carries the evidence note `binding-undecided at <stable id>`. In `p` (the commit
/// decided) the same violation carries no such note.
///
/// Red: drop the `note_binding_undecided` call in `policy/pipeline.rs` → no note.
#[test]
fn policy_notes_a_violation_beside_an_undecided_site() {
    const POLICY: &str = r#"version: 1
rules:
  - id: s1c-no-insert
    title: "S1c inserts nothing"
    severity: high
    when:
      routine.name: "S1c"
      capability.op: insert
"#;
    let f = fixture();
    for (v, ws, _) in &f.ws {
        if !matches!(v, Und | P) {
            continue;
        }
        let policy = ws.parent().unwrap().join("policy.yaml");
        std::fs::write(&policy, POLICY).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args([
                "policy",
                "check",
                ws.to_str().unwrap(),
                "--policy",
                policy.to_str().unwrap(),
                "--format",
                "json",
                "--deterministic",
            ])
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let raw = String::from_utf8_lossy(&out.stdout).replace('\r', "");
        let j: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{v:?}: {e}: {raw}"));
        let found: Vec<&Value> = j["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| x["detector"] == "policy-s1c-no-insert")
            .collect();
        assert_eq!(found.len(), 1, "{v:?}: one violation: {raw}");
        // `policy check`'s JSON shows the confidence's evidence, not its `cappedBy`.
        let noted = found[0]["confidence"]["evidence"]
            .as_array()
            .is_some_and(|a| {
                a.iter().any(|e| {
                    e["note"]
                        .as_str()
                        .is_some_and(|n| n.starts_with("binding-undecided at "))
                })
            });
        assert_eq!(noted, *v == Und, "{v:?}: the note: {}", found[0]);
    }
}
