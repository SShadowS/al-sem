//! ENG-382 step 6: the join harness (design `/work/.al-sem/engine-notes/eng382/design.md` §7).
//!
//! Fixture J (`cli_eng382_undecided_sites`) in its undecided form and its five decided
//! variants (`p`, `uquiet`, `ucommit`, `uerror`, `ueffects`), asked EVERY question family the
//! CLI has, on every routine, with the same selectors: prove's existing-effects questions,
//! the callers' questions (with `--no-dependents`, so a public routine blocks nothing),
//! `commit-between` on the fixture's endpoint pairs, and `explain`'s `commits` verdict.
//!
//! Each decided answer of the undecided form must be allowed by the rule
//! ([`crate::cli_eng382_undecided_sites::rule`]): a `no` equals all five variants, a MUST `yes`
//! all five, a MAY `yes` every variant that returns from the site. So where the variants that
//! bind an answer disagree, only `unknown` passes. Routes are not compared between variants;
//! instead the undecided form's own `yes` witness is checked: no step of it sits at an
//! undecided call, and every guard it carries is printed (`not evaluated`) in the human
//! answer, an undecided guard on the witness's own line included.
//!
//! A regression check of the join, not a complete oracle: four fixed user procedures stand
//! for "anything" (design §7).
//!
//! The `use_*` tests below pin, at the detector or answer that reads it, each predicate that
//! asks whether a call site is the firm platform call (fixture V: every undecided site and its
//! decided twin, the same text without `with L do `).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::cli_eng382_undecided_sites::{
    Fixture, Kind, Variant, fixture, prove, rule, site_of, write_ws,
};

/// Every routine of fixture J.
const ROUTINES: &[&str] = &[
    "J Rows::S1",
    "J Rows::Finish1",
    "J Rows::S1c",
    "J Rows::C15",
    "J Rows::Mid15",
    "J Rows::C20",
    "J Rows::Mid20",
    "J Rows::S17",
    "J Rows::C19",
    "J Rows::Target19",
    "J Rows::Own41",
    "J Rows::Target41",
    "J Rows::Side41",
    "J Rows::SideCall",
    "J Rows::TargetS",
    "J Rows::Outer",
    "J Rows::Middle",
    "J Rows::TargetM",
    "J Rows::After41",
    "J Rows::TargetA",
    "J Rows::NoWrite",
    "J Rows::TargetN",
    "J Rows::Ui",
    "J Rows::UiDecided",
    "J Rows::Sol4",
    "J Rows::TargetG4",
    "J Install::OnInstallAppPerCompany",
    "J Install::TargetGI",
];

/// The routines whose cone holds an undecided `Error`: the platform's raises, so `p` does
/// not return from the site there ([`Variant::returns`]).
const ERROR_SITE: &[&str] = &["J Rows::S17"];

/// Cells a carded gap breaks: (routine, question, card). A waived cell must still break the
/// rule, so the waiver goes when the card lands.
/// ENG-595 dropped ENG-432's `J Install::TargetGI` waiver: `TargetGI()` is called inside
/// `with L do with L do` (nested since ENG-639, so the call stays undecided) and the rule holds. ENG-432's
/// case (an undecided guard before a call no `with` can take) is
/// `cli_eng266_platform_calls::f_an_undecided_gui_allowed_guard_before_a_qualified_call_...`.
const WAIVED: &[(&str, &str, &str)] = &[
    // explain reads a site that may not return (S17's undecided `Error`) as returning: a MUST
    // commit where P (the platform's `Error`) answers no. On master without `with` too (a
    // callee that always raises); ENG-595 uncovered it here (S17's `Commit` was undecided).
    ("J Rows::S17", "explain commits", "ENG-606"),
];

/// One question asked in every variant: the undecided form's answer and the variants'.
struct Cell {
    what: String,
    kind: Kind,
    und: String,
    /// The undecided form's JSON (prove's; `Null` for explain).
    und_json: Value,
    others: Vec<(Variant, String)>,
}

fn run(args: &[String]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).replace('\r', "")
}

/// The extra arguments of `question` in the workspace whose source is `src`.
fn extra(question: &str, between: Option<(&str, &str)>, src: &str) -> Vec<String> {
    let mut e: Vec<String> = between
        .map(|(a, b)| {
            vec![
                "--after".into(),
                site_of(src, a),
                "--before".into(),
                site_of(src, b),
            ]
        })
        .unwrap_or_default();
    if question.starts_with("callers-") {
        e.push("--no-dependents".into());
    }
    e
}

fn prove_cell(
    f: &Fixture,
    routine: &str,
    question: &str,
    kind: Kind,
    between: Option<(&str, &str)>,
) -> Cell {
    let mut und = None;
    let mut others = Vec::new();
    for (v, ws, src) in &f.ws {
        let p = prove(ws, routine, question, &extra(question, between, src));
        assert!(
            matches!(p.answer(), "yes" | "no" | "unknown"),
            "{routine} {question} {v:?}: {}",
            p.raw
        );
        if *v == Variant::Und {
            und = Some(p);
        } else {
            others.push((*v, p.answer().to_string()));
        }
    }
    let und = und.unwrap();
    Cell {
        what: format!(
            "{routine} {question}{}",
            between.map_or(String::new(), |(a, b)| format!(" {a}..{b}"))
        ),
        kind,
        und: und.answer().to_string(),
        und_json: und.v,
        others,
    }
}

/// `explain`'s `commits` verdict: `yes` (on every route: a MUST yes), `may` (a MAY yes),
/// `none` (a decided no), `no observed` (unknown).
fn explain_commits(ws: &std::path::Path, routine: &str) -> String {
    let raw = run(&[
        "explain".into(),
        ws.to_str().unwrap().into(),
        "--routine".into(),
        routine.into(),
        "--format".into(),
        "json".into(),
    ]);
    let v: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{routine}: {e}: {raw}"));
    let w = v["cards"][0]["effects"]["commits"]
        .as_str()
        .unwrap_or_else(|| panic!("{routine}: no commits verdict: {raw}"));
    assert!(
        matches!(w, "yes" | "may" | "none" | "no observed"),
        "{routine}: {w}"
    );
    w.to_string()
}

fn explain_cell(f: &Fixture, routine: &str) -> Cell {
    let words: Vec<(Variant, String)> =
        f.ws.iter()
            .map(|(v, ws, _)| (*v, explain_commits(ws, routine)))
            .collect();
    let und_raw = words[0].1.clone();
    assert_eq!(words[0].0, Variant::Und);
    // In the rule's words: `yes` binds as a MUST yes, `may` as a MAY yes; a variant's `may`
    // does not confirm a MUST yes.
    let kind = if und_raw == "yes" {
        Kind::Must
    } else {
        Kind::May
    };
    let word = |w: &str| match w {
        "yes" => "yes",
        "may" if kind == Kind::May => "yes",
        "may" => "may",
        "none" => "no",
        _ => "unknown",
    };
    Cell {
        what: format!("{routine} explain commits ({und_raw})"),
        kind,
        und: word(&und_raw).to_string(),
        und_json: Value::Null,
        others: words[1..]
            .iter()
            .map(|(v, w)| (*v, word(w).to_string()))
            .collect(),
    }
}

/// Judges a cell; returns whether the variants disagree (some say `yes`, a binding one `no`).
fn judge(c: &Cell, routine: &str, question: &str) -> bool {
    let table: Vec<String> = c.others.iter().map(|(v, a)| format!("{v:?}={a}")).collect();
    let what = format!("{}: und={} variants {}", c.what, c.und, table.join(" "));
    let error_site = ERROR_SITE.contains(&routine);
    let verdict = rule(&c.und, c.kind, &c.others, error_site);
    match WAIVED
        .iter()
        .find(|(r, q, _)| *r == routine && *q == question)
    {
        Some((_, _, card)) => assert!(
            verdict.is_err(),
            "{what}: waived under {card}, but the rule holds now: drop the waiver"
        ),
        None => {
            if let Err(e) = verdict {
                panic!("{what}: {e}\n{}", c.und_json);
            }
        }
    }
    let some_yes = c.others.iter().any(|(_, a)| a == "yes");
    let binding_no = c
        .others
        .iter()
        .any(|(v, a)| a == "no" && (c.kind == Kind::Must || v.returns(error_site)));
    some_yes && binding_no
}

/// The undecided form's call sites inside `with L do`: (1-based line, 0-based column of the
/// called name), as the JSON anchors count them. A guard site `with L do if X()` is `X`'s.
/// The last `with` on the line: fixture J's marks are nested (`with L do with L do`, ENG-639).
fn undecided_sites(src: &str) -> BTreeSet<(u64, u64)> {
    src.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let at = l.rfind("with L do ")? + "with L do ".len();
            let at = at + if l[at..].starts_with("if ") { 3 } else { 0 };
            Some((i as u64 + 1, at as u64))
        })
        .collect()
}

/// Every (line, column) anchor in `v`, and every guard condition with whether it was
/// evaluated.
fn walk(v: &Value, at: &mut Vec<(u64, u64)>, guards: &mut Vec<(String, bool)>) {
    match v {
        Value::Object(m) => {
            if let (Some(l), Some(c)) = (
                m.get("line").and_then(Value::as_u64),
                m.get("column").and_then(Value::as_u64),
            ) {
                at.push((l, c));
            }
            for (k, x) in m {
                if k == "guards" || k == "routeGuards" {
                    for g in x.as_array().into_iter().flatten() {
                        if let Some(c) = g["condition"].as_str() {
                            guards.push((c.to_string(), g["evaluated"] == true));
                        }
                    }
                }
                walk(x, at, guards);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, at, guards)),
        _ => {}
    }
}

/// The undecided form's `yes` witness: no anchor of it is an undecided call, and every guard
/// it carries (an undecided one on the witness's own line included) is printed.
fn check_witness(
    f: &Fixture,
    c: &Cell,
    routine: &str,
    question: &str,
    between: Option<(&str, &str)>,
) {
    let (_, ws, src) = &f.ws[0];
    let sites = undecided_sites(src);
    let (witness, b) = match between {
        Some(_) => (
            &c.und_json["payload"]["slice"]["between"],
            &c.und_json["payload"]["slice"]["before"],
        ),
        None => (&c.und_json["payload"]["result"]["evidence"], &Value::Null),
    };
    assert!(
        witness.as_array().is_some_and(|a| !a.is_empty()),
        "{}: a yes names a witness: {}",
        c.what,
        c.und_json
    );
    // No evidence row, the witness or another, sits at an undecided call.
    let (mut at, mut guards) = (Vec::new(), Vec::new());
    walk(witness, &mut at, &mut guards);
    for p in &at {
        assert!(
            !sites.contains(p),
            "{}: the witness passes the undecided call at {p:?}: {}",
            c.what,
            c.und_json
        );
    }
    // The witness (the first row; the human answer folds the others) prints its guards, and
    // B's own guards are printed with the answer too (design §6).
    let (mut at, mut guards) = (Vec::new(), Vec::new());
    walk(&witness[0], &mut at, &mut guards);
    walk(b, &mut at, &mut guards);
    // A witness on the line of an undecided guard (`with L do if GuiAllowed() then W`) carries
    // that guard. Callers' witnesses have no column, so the line decides.
    let mut lines: BTreeSet<u64> = at.iter().map(|p| p.0).collect();
    if let Some(l) = witness[0]["evidence"]["line"].as_u64() {
        lines.insert(l);
    }
    for (i, l) in src.lines().enumerate() {
        if lines.contains(&(i as u64 + 1))
            && let Some(rest) = l.split("with L do if ").nth(1)
        {
            let cond = rest.split(" then").next().unwrap();
            assert!(
                guards.iter().any(|(g, _)| g == cond),
                "{}: the witness on line {} carries the undecided guard {cond}: {}",
                c.what,
                i + 1,
                c.und_json
            );
        }
    }
    if guards.is_empty() {
        return;
    }
    let mut args = vec![
        "prove".to_string(),
        ws.to_str().unwrap().to_string(),
        routine.to_string(),
        question.to_string(),
    ];
    args.extend(extra(question, between, src));
    args.extend(["--format".into(), "human".into()]);
    let human = run(&args);
    for (g, evaluated) in &guards {
        assert!(
            human
                .lines()
                .any(|l| l.contains(g.as_str()) && (*evaluated || l.contains("not evaluated"))),
            "{}: the human answer prints the guard {g}: {human}",
            c.what
        );
    }
}

/// Asks `questions` on every routine; returns how many cells had variants that disagree.
fn harness(questions: &[(&str, Kind)]) -> usize {
    let f = fixture();
    let mut disagree = 0;
    for r in ROUTINES {
        for (q, kind) in questions {
            let c = prove_cell(&f, r, q, *kind, None);
            disagree += usize::from(judge(&c, r, q));
            if c.und == "yes" && !WAIVED.iter().any(|(wr, wq, _)| wr == r && wq == q) {
                check_witness(&f, &c, r, q, None);
            }
        }
    }
    disagree
}

#[test]
fn join_effect_questions() {
    let disagree = harness(&[
        ("may-commit", Kind::May),
        ("commits-on-success-path", Kind::Must),
        ("writes-table:J T2", Kind::May),
        ("reaches-ui", Kind::May),
        ("throws-error", Kind::May),
    ]);
    // Precondition: the fixture has cells the join must answer `unknown`.
    assert!(disagree >= 20, "{disagree} disagreeing cells");
}

#[test]
fn join_callers_questions() {
    let disagree = harness(&[
        ("callers-have-pending-writes", Kind::May),
        ("callers-intercept-errors", Kind::May),
        ("callers-may-run-noninteractive", Kind::May),
    ]);
    // Target41, TargetM, TargetN (TargetS waits for ENG-427).
    assert!(disagree >= 3, "{disagree} disagreeing cells");
}

#[test]
fn join_commit_between() {
    let f = fixture();
    let mut disagree = 0;
    for (r, a, b) in [
        ("J Rows::S1", "S1A", "S1B"),
        ("J Rows::S1c", "S1cA", "S1cB"),
        ("J Rows::S17", "S17A", "S17B"),
    ] {
        let q = "commit-between";
        let c = prove_cell(&f, r, q, Kind::May, Some((a, b)));
        disagree += usize::from(judge(&c, r, q));
        if c.und == "yes" {
            check_witness(&f, &c, r, q, Some((a, b)));
        }
    }
    // S1c (S17's `p` raises at the site, so it binds no `no` there).
    assert!(disagree >= 1, "{disagree} disagreeing cells");
}

#[test]
fn join_explain_commits() {
    let f = fixture();
    let mut disagree = 0;
    for r in ROUTINES {
        disagree += usize::from(judge(&explain_cell(&f, r), r, "explain commits"));
    }
    assert!(disagree >= 10, "{disagree} disagreeing cells");
}

// ---------------------------------------------------------------------------
// Use-level pins: fixture V. Each `with L do <call>` is undecided (`L`'s table may declare
// the name); its twin, the same line without `with L do `, is the platform call.
// ENG-639: the bare-name marks are nested (`with L do with L do`) and rely on a depth-2 `with`
// staying Unsure (a single `with` on "V L", which lacks the name, binds the outer scope: alc
// 18.0.41 probe p3); a card that decides nested withs must move them. `Page.RunModal` and
// `Report.SaveAs` stay single: with-binding takes only bare names.
// ---------------------------------------------------------------------------

const V_SRC: &str = r#"table 50900 "V T"
{
    fields { field(1; K; Integer) { } field(2; A; Text[20]) { } field(3; B; Text[20]) { } field(4; V; Integer) { } }
    keys { key(PK; K) { } }
}

table 50901 "V L"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50905 "V W"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

page 50902 "V Page"
{
    SourceTable = "V T";
}

report 50906 "V Rep"
{
    dataset { dataitem(D; "V T") { } }
}

codeunit 50903 "V Rows"
{
    var
        OnlyCleared: Record "V T";
        Killed: Record "V T";

    // d3 (`is_clear_call_on`): a firm `Clear(R)` closes R's access window after `R.B` was
    // read; an undecided one hands R to unknown code, which may read every field.
    procedure D3()
    var
        R: Record "V T";
        L: Record "V L";
        X: Text;
    begin
        R.Get(1);
        X := R.B;
        with L do with L do Clear(R);
    end;

    // d21 (`record_loaded`, the object-wide loads): only a `Clear` touches OnlyCleared
    // elsewhere; a firm one loads nothing, an undecided one may.
    procedure Reset()
    var
        L: Record "V L";
    begin
        with L do with L do Clear(OnlyCleared);
    end;

    procedure ReadOnlyCleared()
    begin
        OnlyCleared.TestField(V);
    end;

    // d21 (`record_loaded`, the routine's own evidence): a firm `Clear` here unloads the
    // global SetUp loads; an undecided one is no reset.
    procedure SetUp()
    begin
        Killed.Get(1);
    end;

    procedure ClearedHere()
    var
        L: Record "V L";
    begin
        with L do with L do Clear(Killed);
        Killed.TestField(V);
    end;

    // reaches-ui (`ui_dialog_call`): a file dialog.
    procedure Upload()
    var
        L: Record "V L";
        FileName: Text;
        InS: InStream;
    begin
        with L do with L do UploadIntoStream('t', '', '', FileName, InS);
    end;

    // commit-between (`window_kind`): a modal page between A and B.
    procedure Win()
    var
        L: Record "V L";
        L2: Record "V T";
    begin
        L2.Insert(); // WinA
        with L do Page.RunModal(Page::"V Page");
        L2.Modify(); // WinB
        Commit();
    end;
}

// recref_flow: R holds "V T", so `Guarded` exits before its write, unless a call between
// may rebind R.
codeunit 50907 "V Ref"
{
    // `keeps_unresolved`: `Format` cannot rebind R.
    procedure RFmt()
    var
        R: RecordRef;
        Rec: Record "V T";
        L: Record "V L";
        S: Text;
    begin
        R.GetTable(Rec);
        with L do with L do S := Format(R);
        Guarded(R);
    end;

    // `is_platform_run_site`: a report's static save cannot rebind R.
    procedure RSave()
    var
        R: RecordRef;
        Rec: Record "V T";
        L: Record "V L";
        OutS: OutStream;
    begin
        R.GetTable(Rec);
        with L do Report.SaveAs(Report::"V Rep", '', ReportFormat::Pdf, OutS, R);
        Guarded(R);
    end;

    // recref `Clear`: a firm one unsets R.
    procedure RClr()
    var
        R: RecordRef;
        Rec: Record "V T";
        L: Record "V L";
    begin
        R.GetTable(Rec);
        with L do with L do Clear(R);
        Guarded(R);
    end;

    local procedure Guarded(var R: RecordRef)
    var
        W: Record "V W";
    begin
        if R.Number <> Database::"V L" then
            exit;
        W.Insert();
    end;
}

// d57 (`d57`'s clearing path): a firm `Clear(G)` is one, an undecided one is not.
codeunit 50904 "V Single"
{
    SingleInstance = true;

    var
        G: List of [Text];

    [EventSubscriber(ObjectType::Table, Database::"V T", 'OnAfterInsertEvent', '', false, false)]
    local procedure OnIns(var Rec: Record "V T")
    begin
        G.Add(Rec.A);
    end;

    procedure Reset57()
    var
        L: Record "V L";
    begin
        with L do with L do Clear(G);
    end;
}
"#;

/// Fixture V's undecided workspace and its decided twin.
struct VPair {
    _dirs: [tempfile::TempDir; 2],
    und: PathBuf,
    twin: PathBuf,
}

fn v_pair() -> VPair {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // Seven bare-name marks nested (two `with`s each) and the two member runs single.
    assert_eq!(V_SRC.matches("with L do ").count(), 16, "precondition");
    let und = write_ws(a.path(), V_SRC);
    let twin = write_ws(b.path(), &V_SRC.replace("with L do ", ""));
    VPair {
        _dirs: [a, b],
        und,
        twin,
    }
}

/// The routines `detector` reports in `ws`.
fn reported(ws: &Path, detector: &str) -> BTreeSet<String> {
    let raw = run(&[
        "analyze".into(),
        ws.to_str().unwrap().into(),
        "--single-app".into(),
        "--format".into(),
        "json".into(),
        "--detector".into(),
        detector.into(),
    ]);
    let v: Value = serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{detector}: {e}: {raw}"));
    v["payload"]["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("{detector}: {raw}"))
        .iter()
        .filter(|f| f["detector"] == detector)
        .map(|f| {
            f["primaryLocation"]["routineName"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// `routines` are reported in the twin and not in the undecided form (`twin_reports`), or
/// the other way round.
fn assert_reported(v: &VPair, detector: &str, routines: &[&str], twin_reports: bool) {
    let (und, twin) = (reported(&v.und, detector), reported(&v.twin, detector));
    // Every routine judged before the assert, so a failure names each guard that broke.
    let bad: Vec<&&str> = routines
        .iter()
        .filter(|r| twin.contains(**r) != twin_reports || und.contains(**r) == twin_reports)
        .collect();
    assert!(
        bad.is_empty(),
        "{detector}: {bad:?} wrong; twin {twin:?}, undecided {und:?}"
    );
}

/// d3 reads `is_clear_call_on`: a firm `Clear(R)` closes the window (R.B, read before it,
/// is reported); an undecided one hands R to unknown code: no advice.
/// DISCRIMINATION: `is_clear_call_on`'s `cs.platform_firm()` → `!cs.platform_declared()` →
/// the undecided `Clear` closes the window, D3 is reported; this fails.
#[test]
fn use_d3_an_undecided_clear_hands_the_record_to_unknown_code() {
    assert_reported(&v_pair(), "d3-missing-setloadfields", &["D3"], true);
}

/// d21 reads `record_loaded`: a firm `Clear` loads nothing elsewhere (ReadOnlyCleared) and is
/// this routine's own unload (ClearedHere): the twin reports both; an undecided `Clear` may
/// load (a touch) and is no reset: silent.
/// DISCRIMINATION: each `c.platform_firm()` in `record_loaded.rs` (:135, :201) →
/// `!c.platform_declared()` → the matching routine is reported; this fails.
#[test]
fn use_d21_an_undecided_clear_may_load() {
    assert_reported(
        &v_pair(),
        "d21-read-without-load",
        &["ReadOnlyCleared", "ClearedHere"],
        true,
    );
}

/// d57 reads its clearing path: a firm `Clear(G)` clears the global (silent); an undecided
/// one clears nothing (OnIns reported).
/// DISCRIMINATION: d57's `cs.platform_firm()` → `!cs.platform_declared()` → silent; this fails.
#[test]
fn use_d57_an_undecided_clear_is_no_clearing_path() {
    assert_reported(
        &v_pair(),
        "d57-singleinstance-growing-state",
        &["OnIns"],
        false,
    );
}

/// reaches-ui reads `ui_dialog_call`: the platform `UploadIntoStream` opens a file dialog
/// (`yes`); an undecided one is unknown code (`unknown`).
/// DISCRIMINATION: `ui_dialog_call`'s `cs.platform_firm()` → `!cs.platform_declared()` → `yes`;
/// this fails.
#[test]
fn use_ui_an_undecided_file_dialog_is_unknown_code() {
    let v = v_pair();
    let q = "reaches-ui";
    assert_eq!(prove(&v.twin, "V Rows::Upload", q, &[]).answer(), "yes");
    let p = prove(&v.und, "V Rows::Upload", q, &[]);
    assert_eq!(p.answer(), "unknown", "{}", p.raw);
}

/// recref_flow: R holds "V T", so `Guarded` exits before writing "V W" (`no`) when the call
/// between keeps R: a platform `Format` (`keeps_unresolved`), a report's static save
/// (`is_platform_run_site`) or a `Clear` that unsets it. Undecided, each may be a user
/// procedure that rebinds R: the write is a candidate, but no known table passes the check
/// (`unknown`, ENG-1056).
/// DISCRIMINATION: none of recref_flow's binding guards: the undecided form's `with L do`
/// makes the routine's names opaque (`features::names_opaque`), so it answers alike whatever
/// recref_flow reads (ENG-382 step 6, B2 and B3: every recref break stayed green). The
/// guards are pinned by `use_recref_an_undecided_save_or_clear_in_an_extension_may_rebind`.
#[test]
fn use_recref_an_undecided_call_may_rebind() {
    let v = v_pair();
    let q = "writes-table:V W";
    let mut bad = Vec::new();
    for r in ["V Ref::RFmt", "V Ref::RSave", "V Ref::RClr"] {
        let (t, p) = (prove(&v.twin, r, q, &[]), prove(&v.und, r, q, &[]));
        if (t.answer(), p.answer()) != ("no", "unknown") {
            bad.push(format!(
                "{r}: twin {}, undecided {}",
                t.answer(),
                p.answer()
            ));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Fixture VU: the recref calls with no `with`, undecided because they sit in an extension
/// whose base page is not loaded (`Unsearchable`: the base may declare `Clear` or a `Report`
/// variable). `VU_BASE` is the control: the same workspace with the base page.
const VU_SRC: &str = r#"table 50930 "V T"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50931 "V L"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

table 50932 "V W"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}

report 50933 "V Rep"
{
    dataset { dataitem(D; "V T") { } }
}

pageextension 50934 "VU PExt" extends "VU Base"
{
    // `is_platform_run_site`: a report's static save cannot rebind R.
    procedure RSave()
    var
        R: RecordRef;
        T: Record "V T";
        OutS: OutStream;
    begin
        R.GetTable(T);
        Report.SaveAs(Report::"V Rep", '', ReportFormat::Pdf, OutS, R);
        Guarded(R);
    end;

    // `facts_of`'s `Clear` arm: a firm `Clear` unsets R.
    procedure RClr()
    var
        R: RecordRef;
        T: Record "V T";
    begin
        R.GetTable(T);
        Clear(R);
        Guarded(R);
    end;

    // ENG-595 twins: `this.` names the extension's own `Guarded`, which an unloaded base
    // page's record cannot take.
    procedure RSaveThis()
    var
        R: RecordRef;
        T: Record "V T";
        OutS: OutStream;
    begin
        R.GetTable(T);
        Report.SaveAs(Report::"V Rep", '', ReportFormat::Pdf, OutS, R);
        this.Guarded(R);
    end;

    procedure RClrThis()
    var
        R: RecordRef;
        T: Record "V T";
    begin
        R.GetTable(T);
        Clear(R);
        this.Guarded(R);
    end;

    local procedure Guarded(var R: RecordRef)
    var
        W: Record "V W";
    begin
        if R.Number <> Database::"V L" then
            exit;
        W.Insert();
    end;
}
"#;

const VU_BASE: &str = r#"
page 50935 "VU Base"
{
}
"#;

/// recref_flow with no `with` (so no opaque names): R holds "V T", so `Guarded` exits before
/// writing "V W" when the call between keeps R: the platform's static `Report.SaveAs`
/// (`is_platform_run_site`) or `Clear(R)` (`facts_of`'s `Clear` arm). In the extension of an
/// unloaded page each is undecided, a user procedure of the base may rebind R: `unknown`
/// (ENG-1056: no known table passes the check); with the base page loaded: `no`.
/// DISCRIMINATION: `is_platform_run_site`'s `!cs.platform_firm()` early return dropped →
/// RSaveThis keeps R's table; the `Clear` arm's `cs.platform_firm()` → `true` → RClrThis does;
/// each fails the check of the reason.
#[test]
fn use_recref_an_undecided_save_or_clear_in_an_extension_may_rebind() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let und = write_ws(a.path(), VU_SRC);
    let control = write_ws(b.path(), &format!("{VU_SRC}{VU_BASE}"));
    let q = "writes-table:V W";
    let mut bad = Vec::new();
    // ENG-595: in the extension of an unloaded page, the bare `Guarded(R)` is undecided too
    // (the base page's record, if it has one, is asked first and may declare `Guarded`), so
    // RSave and RClr answer `unknown`; the `this.` twins keep this test's purpose.
    for (r, call, want) in [
        ("VU PExt::RSave", "Report.SaveAs", "unknown"),
        ("VU PExt::RClr", "Clear", "unknown"),
        ("VU PExt::RSaveThis", "Report.SaveAs", "unknown"),
        ("VU PExt::RClrThis", "Clear", "unknown"),
    ] {
        let (c, u) = (prove(&control, r, q, &[]), prove(&und, r, q, &[]));
        // Precondition: the call is an unresolved (undecided) site only without the base page.
        // (`alsem graph` lists no edge for an unresolved ordinary call, only for a run.)
        let unresolved = |p: &crate::cli_eng382_undecided_sites::Proved| {
            p.v["payload"]["result"]["obligations"]["topUnresolvedCallees"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x["callee"] == call))
        };
        assert!(
            unresolved(&u) && !unresolved(&c),
            "{r}: undecided {}\ncontrol {}",
            u.raw,
            c.raw
        );
        // ENG-1056: `unknown` alone would also be the answer with either guard broken (the
        // undecided call blocks `no`); only a call that may rebind R loses its table.
        let lost = u.v["payload"]["result"]["blockedBy"]
            .as_array()
            .is_some_and(|b| b.iter().any(|b| b["kind"] == "record-table-lost"));
        assert!(
            lost || !r.ends_with("This"),
            "{r}: R's table is not lost\n{}",
            u.raw
        );
        if (c.answer(), u.answer()) != ("no", want) {
            bad.push(format!(
                "{r}: control {}, undecided {}\n{}",
                c.answer(),
                u.answer(),
                u.raw
            ));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// commit-between reads the cone's window records (`window_kind`): between A and B the
/// platform `Page.RunModal` is a window (an error kind `window`, `runmodal-pending-write`) and
/// the answer `no`; an undecided one is unknown code in the region: `unknown`, no window.
/// DISCRIMINATION: `capability_cone`'s window opening (`let declared = !cs.platform_firm()`)
/// → `cs.platform() == PlatformBinding::Declared` → the undecided site records a window;
/// this fails.
#[test]
fn use_window_an_undecided_run_modal_is_no_window() {
    let v = v_pair();
    let windows = |ws: &Path| -> (String, usize) {
        let src = std::fs::read_to_string(ws.join("src").join("j.al")).unwrap();
        let p = prove(
            ws,
            "V Rows::Win",
            "commit-between",
            &[
                "--after".into(),
                site_of(&src, "WinA"),
                "--before".into(),
                site_of(&src, "WinB"),
            ],
        );
        let n = p.v["payload"]["slice"]["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| {
                e["kind"] == "window"
                    && e["labels"]
                        .as_array()
                        .is_some_and(|l| l.iter().any(|x| x == "runmodal-pending-write"))
            })
            .count();
        (p.answer().to_string(), n)
    };
    assert_eq!(windows(&v.twin), ("no".to_string(), 1));
    assert_eq!(windows(&v.und), ("unknown".to_string(), 0));
}
