//! ⟨TLS-479⟩ `scripts/verdict-check`: the judged findings of `tests/verdicts/`, compared
//! with what alsem reports now. The rules run on reports written by hand; one test runs
//! the whole script with a stand-in `alsem` on a stand-in BCApps checkout.
//!
//! Proofs: /work/.al-sem/tools-notes/verdicts/v2.log (breaks in brk/ beside it).

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const COLUMNS: &str =
    "detector\tfingerprint\tapp\tfile\tline\tothers\tverdict\tcause\tjudge\tearlier\tremoved_by";

/// `(detector, fingerprint, line, others, verdict, removed_by)`, in x.al of app `A`.
type Row<'a> = (&'a str, &'a str, u32, &'a str, &'a str, &'a str);
/// `(detector, fingerprint, file, line)`.
type Found<'a> = (&'a str, &'a str, &'a str, u32);

fn run(args: &[&str]) -> (Option<i32>, String) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/verdict-check");
    let out = crate::clean_env::command("python3")
        .arg("-B")
        .arg(script)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (
        out.status.code(),
        text + &String::from_utf8_lossy(&out.stderr),
    )
}

fn table(at: &Path, commit: &str, rows: &[Row]) {
    let mut t = format!("# source: microsoft/BCApps {commit}\n{COLUMNS}\n");
    for (d, fp, line, others, verdict, removed_by) in rows {
        t += &format!(
            "{d}\t{fp}\tA\tx.al\t{line}\t{others}\t{verdict}\twhy\topus\t\t{removed_by}\n"
        );
    }
    std::fs::write(at, t).unwrap();
}

/// A report of a run of the detectors `ran`.
fn report(ran: &[&str], findings: &[Found]) -> String {
    serde_json::json!({"payload": {
        "summary": {"detectorStats": ran.iter().map(|d| serde_json::json!({"detector": d}))
            .collect::<Vec<_>>()},
        "findings": findings.iter().map(|(d, fp, file, line)| serde_json::json!({"detector": d,
            "fingerprint": fp, "primaryLocation": {"file": format!("ws:{file}"), "line": line}}))
            .collect::<Vec<_>>(),
    }})
    .to_string()
}

#[test]
fn each_row_is_held_to_its_verdict_and_its_card() {
    let t = tempfile::tempdir().unwrap();
    let (tsv, reports) = (t.path().join("t.tsv"), t.path().join("r"));
    std::fs::create_dir(&reports).unwrap();
    let ids = reports.join("detectors.json");
    std::fs::write(&ids, r#"{"asked": ["d1"], "removed": []}"#).unwrap();
    let judge = |rows: &[Row], ran: &[&str], found: &[Found]| {
        table(&tsv, COMMIT, rows);
        std::fs::write(reports.join("A.json"), report(ran, found)).unwrap();
        run(&[
            "--reports",
            reports.to_str().unwrap(),
            "--table",
            tsv.to_str().unwrap(),
        ])
    };
    let same: &[Found] = &[("d1", "aa", "x.al", 7)];
    let renamed: &[Found] = &[("d1", "bb", "x.al", 7)];
    // Another id of the same detector, as when one is split in two.
    let sibling: &[Found] = &[("d1-new", "bb", "x.al", 7)];
    // Another line, another detector, another file: none of them is at the row's place.
    let gone: &[Found] = &[
        ("d1", "bb", "x.al", 8),
        ("d2", "bb", "x.al", 7),
        ("d1", "bb", "y.al", 7),
    ];
    // (verdict, removed_by, others, what is reported, exit, what it says)
    for (verdict, card, others, found, exit, says) in [
        ("FALSE", "ENG-1", "", same, 1, "reported after ENG-1: d1 aa"),
        ("FALSE", "ENG-1", "", gone, 0, "PASS (1 rows, 0 gone"),
        ("FALSE", "ENG-1", "", renamed, 1, "gone after ENG-1, but"),
        ("FALSE", "ENG-1", "", sibling, 1, "gone after ENG-1, but"),
        ("FALSE", "ENG-1", "cc", renamed, 1, "same finding: bb"),
        (
            "FALSE",
            "ENG-1",
            "cc,bb",
            renamed,
            0,
            "PASS (1 rows, 0 gone",
        ),
        ("FALSE", "", "", same, 0, "d1: 0 0 1 0"),
        ("FALSE", "", "", gone, 0, "gone, no removed_by yet: d1 aa"),
        ("NOISE", "", "", gone, 0, "gone, no removed_by yet: d1 aa"),
        ("TRUE", "", "", same, 0, "d1: 1 0 0 0"),
        ("TRUE", "", "", renamed, 1, "a TRUE finding is gone: d1 aa"),
        ("TRUE", "", "", gone, 1, "a TRUE finding is gone: d1 aa"),
        ("TRUE", "ENG-1", "", gone, 0, "PASS (1 rows, 0 gone"),
    ] {
        let rows = [("d1", "aa", 7, others, verdict, card)];
        let (code, text) = judge(&rows, &["d1", "d2"], found);
        assert_eq!(code, Some(exit), "{verdict} {card} {found:?}: {text}");
        assert!(text.contains(says), "{verdict} {card} {found:?}: {text}");
    }
    // One new finding does not stand in for two lost ones at its place.
    let two = [
        ("d1", "aa", 7, "", "TRUE", ""),
        ("d1", "ab", 7, "", "TRUE", ""),
    ];
    let (code, text) = judge(&two, &["d1"], renamed);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("FAILED (2 rows, 0 gone without a card, 2 wrong)"),
        "{text}"
    );
    // A detector that did not run proves nothing: refused, never "fixed".
    let (code, text) = judge(&two, &["d2"], &[]);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("does not say these detectors ran: ['d1']"),
        "{text}"
    );
    // A bad row is refused: an unknown verdict, a card that is none, a row given twice.
    for bad in [
        [two[0], ("d1", "ac", 7, "", "USEFUL", "")],
        [two[0], ("d1", "ac", 7, "", "TRUE", "?")],
        [two[0], two[0]],
    ] {
        let (code, text) = judge(&bad, &["d1"], same);
        assert_eq!(code, Some(2), "{bad:?}: {text}");
        assert!(text.contains("a bad or repeated row"), "{bad:?}: {text}");
    }
    // ⟨TLS-485⟩ Nor does one without a row that was asked for: a finding may be under it now.
    std::fs::write(&ids, r#"{"asked": ["d1", "d1-new"], "removed": []}"#).unwrap();
    let (code, text) = judge(&two[..1], &["d1"], same);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("detectors ran: ['d1-new']"), "{text}");
    // A run that did not finish has no list of detectors: refused.
    std::fs::remove_file(&ids).unwrap();
    let (code, text) = judge(&two[..1], &["d1"], same);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("detectors.json cannot be read"), "{text}");
}

/// A d1 finding is a loop: a row is one of its operations, known by its id.
#[test]
fn an_operation_is_looked_up_inside_its_loop() {
    let t = tempfile::tempdir().unwrap();
    let tsv = t.path().join("t.tsv");
    let ids = r#"{"asked": ["d1"], "removed": []}"#;
    std::fs::write(t.path().join("detectors.json"), ids).unwrap();
    // One loop at line 5, its text naming line 66 only; per operation (id, own line, line in the loop).
    let judge = |rows: &[Row], operations: &[(&str, u32, u32)]| {
        table(&tsv, COMMIT, rows);
        let operations: Vec<_> = operations
            .iter()
            .map(|(id, line, at)| {
                serde_json::json!({"id": id, "location": {"file": "ws:x.al", "line": line},
                    "inLoop": {"location": {"file": "ws:x.al", "line": at}, "note": "calls Y"}})
            })
            .collect();
        let report = serde_json::json!({"payload": {
            "summary": {"detectorStats": [{"detector": "d1"}]},
            "findings": [{"detector": "d1", "fingerprint": "ff",
                "primaryLocation": {"file": "ws:x.al", "line": 5},
                "rootCause": "A loop in X reaches Get on T.\nline 66, calls Y: T (Get 1) [medium]\n\
                    2 more lines in the loop with database operations",
                "operations": operations}],
        }});
        std::fs::write(t.path().join("A.json"), report.to_string()).unwrap();
        let reports = t.path().to_str().unwrap();
        run(&["--reports", reports, "--table", tsv.to_str().unwrap()])
    };
    let here = ("d1/a/op1", 7, 66);
    let other = ("d1/a/op2", 9, 6);
    // (verdict, card, others, the loop's operations, exit, what it says)
    for (verdict, card, others, operations, exit, says) in [
        ("TRUE", "", "", vec![other, here], 0, "d1: 1 0 0 0"),
        // The loop is still reported, the operation is not.
        ("TRUE", "", "", vec![other], 1, "a TRUE finding is gone"),
        // The ids moved on by one: a neighbour has the row's id now, at its own line.
        (
            "TRUE",
            "",
            "",
            vec![("d1/a/op1", 99, 6)],
            1,
            "a TRUE finding is gone",
        ),
        (
            "NOISE",
            "ENG-1",
            "",
            vec![("d1/a/op1", 99, 6)],
            0,
            "PASS (1 rows, 0 gone",
        ),
        // Reported, but only in the JSON: the text names line 66, not 6.
        (
            "TRUE",
            "",
            "",
            vec![("d1/a/op1", 7, 6)],
            1,
            "not in the finding's text",
        ),
        ("NOISE", "", "", vec![("d1/a/op1", 7, 60)], 0, "d1: 0 1 0 0"),
        ("NOISE", "", "", vec![other], 0, "gone, no removed_by yet"),
        ("NOISE", "ENG-1", "", vec![other], 0, "PASS (1 rows, 0 gone"),
        (
            "NOISE",
            "ENG-1",
            "",
            vec![other, here],
            1,
            "still reported after ENG-1",
        ),
        // Back under another id, at the operation's own place.
        (
            "NOISE",
            "ENG-1",
            "",
            vec![("d1/a/op3", 7, 6)],
            1,
            "gone after ENG-1, but read this",
        ),
        (
            "NOISE",
            "ENG-1",
            "d1/a/op3",
            vec![("d1/a/op3", 7, 6)],
            0,
            "PASS (1 rows, 0 gone",
        ),
    ] {
        let rows = [("d1", "d1/a/op1", 7, others, verdict, card)];
        let (code, text) = judge(&rows, &operations);
        assert_eq!(code, Some(exit), "{verdict} {card} {operations:?}: {text}");
        assert!(
            text.contains(says),
            "{verdict} {card} {operations:?}: {text}"
        );
    }
    // Many gone at once: 10 of 40 pass, 10 of 39 and 11 of 40 do not. Rows with a card do not count.
    let names: Vec<String> = (0..41).map(|n| format!("d1/b/op{n}")).collect();
    for (rows, gone, exit) in [(40, 10, 0), (39, 10, 1), (40, 11, 1), (12, 9, 0)] {
        let mut table: Vec<Row> = names[..rows]
            .iter()
            .map(|n| ("d1", &n[..], 7, "", "NOISE", ""))
            .collect();
        table.push(("d1", "d1/c/op1", 8, "", "NOISE", "ENG-1"));
        let left: Vec<_> = names[gone..rows].iter().map(|n| (&n[..], 7, 6)).collect();
        let (code, text) = judge(&table, &left);
        assert_eq!(code, Some(exit), "{gone} of {rows}: {text}");
        let says = format!("{gone} of {rows} operations are gone: the ids may have changed");
        assert_eq!(text.contains(&says), exit == 1, "{gone} of {rows}: {text}");
    }
}

/// A table of one answer of `alsem prove`.
fn question(at: &Path, commit: &str, answer: &str, truth: &str, verdict: &str, fixed_by: &str) {
    let t = format!(
        "# source: microsoft/BCApps {commit}\n\
         question\troutine\tanswer\ttruth\tverdict\tcause\tjudge\tfixed_by\n\
         may-commit\tX::Y\t{answer}\t{truth}\t{verdict}\twhy\topus\t{fixed_by}\n"
    );
    std::fs::write(at, t).unwrap();
}

/// An answer may not get worse than its row says.
#[test]
fn each_answer_is_held_to_the_truth() {
    let t = tempfile::tempdir().unwrap();
    let (tsv, answers) = (t.path().join("t.tsv"), t.path().join("prove.json"));
    let judge = |tables: &[&Path]| {
        let mut args = vec!["--reports", t.path().to_str().unwrap()];
        for x in tables {
            args.extend(["--table", x.to_str().unwrap()]);
        }
        run(&args)
    };
    let answer_now = |now: &str| {
        let text = serde_json::json!([["may-commit", "X::Y", now]]).to_string();
        std::fs::write(&answers, text).unwrap();
    };
    // (the row's answer, truth, verdict, the answer now, exit, what it says)
    for (was, truth, verdict, now, exit, says) in [
        (
            "no",
            "no",
            "RIGHT",
            "no",
            0,
            "1 right, 0 undecided, 0 wrong",
        ),
        ("no", "no", "RIGHT", "unknown", 1, "a worse answer: may-com"),
        ("no", "no", "RIGHT", "yes", 1, "a worse answer"),
        ("yes", "yes", "WEAK", "yes", 0, "prove: 1 right"),
        ("unknown", "open", "FAIR", "unknown", 0, "prove: 1 right"),
        ("unknown", "open", "FAIR", "no", 1, "a worse answer"),
        (
            "unknown",
            "no",
            "SOLVABLE",
            "unknown",
            0,
            "0 right, 1 undec",
        ),
        ("unknown", "no", "SOLVABLE", "yes", 1, "a worse answer"),
        ("unknown", "no", "SOLVABLE", "no", 0, "better than the row"),
        ("yes", "no", "WRONG", "yes", 0, "0 undecided, 1 wrong"),
        ("yes", "no", "WEAK", "unknown", 0, "better than the row"),
    ] {
        question(&tsv, COMMIT, was, truth, verdict, "ENG-1");
        answer_now(now);
        let (code, text) = judge(&[&tsv]);
        let row = format!("{was} {truth} {verdict} {now}: {text}");
        assert_eq!(code, Some(exit), "{row}");
        assert!(text.contains(says), "{row}");
    }
    // A `no` that does not hold for every caller is counted apart, by the key it carries.
    question(&tsv, COMMIT, "no", "no", "RIGHT", "");
    for (key, says) in [
        ("clientUserOnly", "only for a user in the client"),
        ("assumedPageOpeners", "with assumed page openers"),
        (
            "assumedNoUnloadedPageCalls",
            "assuming no unloaded app calls Update or its like in a trap",
        ),
        (
            "assumedCommitsNotIgnored",
            "assuming no Commit on the way is ignored",
        ),
        // Break: without the script's entry for it, this row fails.
        (
            "assumedUnseenCode",
            "assuming something about code al-sem does not see",
        ),
        ("globalTriggers", "except what a global trigger may run"),
    ] {
        let limited = format!(r#"[["may-commit", "X::Y", "no", ["{key}"]]]"#);
        std::fs::write(&answers, limited).unwrap();
        let (code, text) = judge(&[&tsv]);
        assert_eq!(code, Some(0), "{text}");
        assert!(
            text.contains(&format!("0 wrong; 1 no {says}\n")),
            "{key}: {text}"
        );
    }
    // One `no` with two keys is named under both, and is one right answer.
    let both =
        r#"[["may-commit", "X::Y", "no", ["assumedPageOpeners", "assumedNoUnloadedPageCalls"]]]"#;
    std::fs::write(&answers, both).unwrap();
    let (code, text) = judge(&[&tsv]);
    assert_eq!(code, Some(0), "{text}");
    let says = "prove: 1 right, 0 undecided, 0 wrong; \
                1 no with assumed page openers; \
                1 no assuming no unloaded app calls Update or its like in a trap\n";
    assert!(text.contains(says), "{text}");
    // A `no` that leaves out the global triggers is judged as any other `no`, but where the row says
    // that the effect comes only through such a trigger.
    let except = r#"[["may-commit", "X::Y", "no", ["globalTriggers"]]]"#;
    for (was, truth, verdict, cause, exit, says) in [
        ("no", "no", "RIGHT", "why", 0, "1 right, 0 undecided"),
        ("no-except", "no", "RIGHT", "why", 0, "1 right, 0 undecided"),
        ("no", "yes", "WRONG", "why", 0, "0 undecided, 1 wrong"),
        (
            "no-except",
            "yes",
            "WRONG",
            "why",
            0,
            "0 undecided, 1 wrong",
        ),
        ("unknown", "yes", "SOLVABLE", "why", 1, "a worse answer"),
        ("yes", "yes", "RIGHT", "why", 1, "a worse answer"),
        ("unknown", "open", "FAIR", "why", 1, "a worse answer"),
        ("no-except", "yes", "RIGHT", "global-trigger", 0, "1 right"),
        ("no", "yes", "WRONG", "global-trigger", 0, "better than the"),
        // With another cause beside it, the effect does not come only through the trigger.
        ("no", "yes", "WRONG", "global-trigger+why", 0, "1 wrong"),
    ] {
        question(&tsv, COMMIT, was, truth, verdict, "");
        let of_cause = std::fs::read_to_string(&tsv).unwrap();
        std::fs::write(&tsv, of_cause.replace("\twhy\t", &format!("\t{cause}\t"))).unwrap();
        std::fs::write(&answers, except).unwrap();
        let (code, text) = judge(&[&tsv]);
        let row = format!("{was} {truth} {verdict} {cause}: {text}");
        assert_eq!(code, Some(exit), "{row}");
        assert!(text.contains(says), "{row}");
    }
    // Findings and answers together, as in a run without --table: both are judged.
    let other = t.path().join("other.tsv");
    table(&other, COMMIT, &[("d1", "aa", 7, "", "TRUE", "")]);
    let ids = r#"{"asked": ["d1"], "removed": []}"#;
    std::fs::write(t.path().join("detectors.json"), ids).unwrap();
    question(&tsv, COMMIT, "no", "no", "RIGHT", "");
    let same: &[Found] = &[("d1", "aa", "x.al", 7)];
    for (found, now, exit, says) in [
        (same, "no", 0, "PASS (2 rows, 0 gone"),
        (same, "yes", 1, "FAIL: a worse answer"),
        (&[], "no", 1, "FAIL: a TRUE finding is gone"),
    ] {
        std::fs::write(t.path().join("A.json"), report(&["d1"], found)).unwrap();
        answer_now(now);
        let (code, text) = judge(&[&other, &tsv]);
        assert_eq!(code, Some(exit), "{says}: {text}");
        assert!(text.contains(says), "{says}: {text}");
    }
    // Refused: a question without an answer, a row in two tables, two commits, a bad row.
    std::fs::write(&answers, r#"[["may-commit", "X::Z", "no"]]"#).unwrap();
    let refused = |tables: &[&Path], says: &str| {
        let (code, text) = judge(tables);
        assert_eq!(code, Some(2), "{says}: {text}");
        assert!(text.contains(says), "{says}: {text}");
    };
    refused(&[&tsv], "has no answer for ['X::Y']");
    question(&other, COMMIT, "no", "no", "RIGHT", "");
    refused(&[&tsv, &other], "a bad or repeated row");
    table(
        &other,
        &COMMIT.replace('0', "f"),
        &[("d1", "aa", 7, "", "TRUE", "")],
    );
    refused(&[&tsv, &other], "different commits");
    table(&other, COMMIT, &[]);
    refused(&[&tsv, &other], "other.tsv: no rows");
    for (answer, truth, verdict, card) in [
        ("no", "maybe", "WRONG", ""),
        ("maybe", "no", "WRONG", ""),
        ("no", "no", "GOOD", ""),
        ("no", "no", "RIGHT", "?"),
        // The verdict does not fit the answer.
        ("yes", "no", "RIGHT", ""),
        ("no", "no", "WRONG", ""),
        ("unknown", "open", "SOLVABLE", ""),
        ("unknown", "no", "FAIR", ""),
    ] {
        question(&tsv, COMMIT, answer, truth, verdict, card);
        refused(&[&tsv], "a bad or repeated row");
    }
}

/// The whole run: only the table's commit, unchanged; every detector by name; one alsem
/// no longer knows counts as removed; the checkout is left as it was.
#[test]
fn a_run_asks_for_every_detector_on_the_commit_it_names() {
    let t = tempfile::tempdir().unwrap();
    let bc = t.path().join("bc");
    for d in [
        "Apps/W1/A/app",
        "Apps/W1/B/App",
        "Layers/W1/BaseApp",
        "System Application/App",
    ] {
        std::fs::create_dir_all(bc.join("src").join(d)).unwrap();
        std::fs::write(bc.join("src").join(d).join("app.json"), "{}\n").unwrap();
    }
    std::fs::write(bc.join(".gitignore"), ".alpackages/\n").unwrap();
    crate::git::run(&bc, &["init", "-q"]);
    crate::git::run(&bc, &["config", "user.name", "t"]);
    crate::git::run(&bc, &["config", "user.email", "t@example.invalid"]);
    crate::git::run(&bc, &["add", "."]);
    crate::git::run(&bc, &["commit", "-qm", "c"]);
    let head = crate::git::run(&bc, &["rev-parse", "HEAD"]).stdout;
    let head = String::from_utf8_lossy(&head).trim().to_string();
    let (asked, broken) = (t.path().join("asked"), t.path().join("broken"));
    let rebuilt = t.path().join("rebuilt");
    let alsem = t.path().join("alsem");
    let has = |ids: &[&str]| {
        let rules: Vec<_> = ids.iter().map(|d| serde_json::json!({"id": d})).collect();
        serde_json::json!({"runs": [{"tool": {"driver": {"rules": rules}}}]}).to_string()
    };
    // Its SARIF report lists its detectors; one it does not have is an error, as in the real
    // one; the finding of d1-new only comes when asked for. With `broken` it writes a whole
    // report and exits 2. A batch of questions gets `no` from an app with its dependencies.
    // With `rebuilt` it changes during the batch, as under a build.
    let ask = r#"import json, os, sys
here = os.path.dirname(os.path.abspath(__file__))
if os.path.exists(here + "/rebuilt"):
    open(here + "/alsem", "a").write(": new\n")
for j in json.load(open(sys.argv[1]))["jobs"]:
    _, ws, routine, q, _ = j["argv"]
    deps = open(ws + "/al-sem.dependencies.json").read()
    assert ws.endswith("/BaseApp") and "System Application" in deps
    # As the real one: a routine it does not find is `unknown` in a whole report, exit 2.
    a, code = ("unknown", 2) if routine == "Gone" else ("no", 0)
    if routine != "Lost":
        open(j["stdout"], "w").write(json.dumps(
            {"payload": {"question": q, "result": {"answer": a, "clientUserOnly": True}}}))
    print(json.dumps({"exit": code}))
"#;
    let ask_py = t.path().join("ask.py");
    std::fs::write(&ask_py, ask).unwrap();
    let write_alsem = |sarif: &str| {
        std::fs::write(
            &alsem,
            format!(
                "#!/bin/sh\ncase \"$*\" in *' sarif') echo '{sarif}'; exit 0;; \
                 batch*) exec python3 -B '{ask}' \"$2\";; esac\n\
                 echo \"$*\" >> '{asked}'\ngrep -q 'System Application' \
                 \"$2/al-sem.dependencies.json\" || exit 9\ncase \"$*\" in *d8-old*) exit 3;; \
                 *d1-new*) echo '{both}';; *) echo '{one}';; esac\n\
                 [ ! -e '{broken}' ] || exit 2\n",
                ask = ask_py.display(),
                asked = asked.display(),
                broken = broken.display(),
                one = report(&["d1-x"], &[("d1-x", "aa", "x.al", 7)]),
                both = report(
                    &["d1-x", "d1-new"],
                    &[("d1-x", "aa", "x.al", 7), ("d1-new", "bb", "x.al", 8)]
                ),
            ),
        )
        .unwrap();
    };
    write_alsem(&has(&["d1-x", "d1-new", "d10-other"]));
    std::fs::set_permissions(&alsem, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tsv = t.path().join("t.tsv");
    let go = |out: &str| {
        run(&[
            bc.to_str().unwrap(),
            "--alsem",
            alsem.to_str().unwrap(),
            "--table",
            tsv.to_str().unwrap(),
            "--out",
            t.path().join(out).to_str().unwrap(),
        ])
    };
    let rows = [
        ("d8-old", "ee", 9, "", "FALSE", "ENG-2"),
        ("d1-x", "aa", 7, "", "TRUE", ""),
    ];
    table(&tsv, &head, &rows);
    let (code, text) = go("o1");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("no detector d8-old any more"), "{text}");
    let calls = || std::fs::read_to_string(&asked).unwrap();
    // Asked once, with the other id of the same number, not with d10's.
    assert_eq!(calls().lines().count(), 1, "{}", calls());
    assert!(calls().trim_end().ends_with(" d1-new,d1-x"), "{}", calls());

    // ⟨TLS-485⟩ A finding that went on under an id without a row does not count as gone.
    table(&tsv, &head, &[("d1-x", "ab", 8, "", "FALSE", "ENG-4")]);
    let (code, text) = go("o1b");
    assert_eq!(code, Some(1), "{text}");
    let says = "gone after ENG-4, but read this: d1-x ab";
    assert!(
        text.contains(says) && text.contains("same finding: bb"),
        "{text}"
    );

    // Questions are asked in the Base App; one that gets no answer ends the run.
    question(&tsv, &head, "unknown", "no", "SOLVABLE", "");
    let (code, text) = go("q1");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("prove: 1 right"), "{text}");
    let asked_as = |routine: &str, out: &str| {
        let row = std::fs::read_to_string(&tsv).unwrap();
        std::fs::write(&tsv, row.replace("X::Y", routine)).unwrap();
        let (code, text) = go(out);
        assert_eq!(code, Some(2), "{routine}: {text}");
        let says = format!("no answer to ['{routine}', 'may-commit']");
        assert!(text.contains(&says), "{routine}: {text}");
    };
    asked_as("Lost", "q2");
    question(&tsv, &head, "unknown", "no", "SOLVABLE", "");
    asked_as("Gone", "q3");

    // ⟨TLS-492⟩ In parts: the findings, then the three questions in two shares.
    let ask3 = t.path().join("ask3.tsv");
    question(&ask3, &head, "no", "no", "RIGHT", "");
    let one = std::fs::read_to_string(&ask3).unwrap();
    let row = one.lines().last().unwrap();
    let more = ["X::Z", "X::W"].map(|r| row.replace("X::Y", r) + "\n");
    std::fs::write(&ask3, one.clone() + &more.concat()).unwrap();
    table(&tsv, &head, &rows);
    let tables = [
        "--table",
        tsv.to_str().unwrap(),
        "--table",
        ask3.to_str().unwrap(),
    ];
    let at = |out: &str| t.path().join(out).to_str().unwrap().to_string();
    let part = |k: &str, out: &str| {
        let out = at(out);
        let mut args = vec![bc.to_str().unwrap(), "--alsem", alsem.to_str().unwrap()];
        args.extend(["--part", k, "--out", &out]);
        args.extend(tables);
        run(&args)
    };
    for (k, out, says) in [
        ("1/3", "p1", "PASS (part 1/3 only, 2 rows"),
        ("2/3", "p2", "PASS (part 2/3 only, 2 rows"),
        ("3/3", "p3", "PASS (part 3/3 only, 1 rows"),
        ("1/4", "n1", "PASS (part 1/4 only, 2 rows"),
    ] {
        let (code, text) = part(k, out);
        assert_eq!(code, Some(0), "{k}: {text}");
        assert!(text.contains(says), "{k}: {text}");
    }
    let (code, text) = part("5/5", "p5");
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains("part 5/5 is empty: 3 questions"), "{text}");
    for k in ["0/3", "4/3", "2", "1/0"] {
        assert_eq!(part(k, "bad").0, Some(2), "{k}");
    }
    let together = |folders: &[&str], exit: i32, says: &str| {
        let folders: Vec<_> = folders.iter().map(|f| at(f)).collect();
        let mut args = vec!["--reports"];
        args.extend(folders.iter().map(String::as_str));
        args.extend(tables);
        let (code, text) = run(&args);
        assert_eq!(code, Some(exit), "{folders:?}: {text}");
        assert!(text.contains(says), "{folders:?}: {text}");
    };
    // In any order; a missing, doubled, foreign or unfinished part is refused.
    together(&["p3", "p1", "p2"], 0, "PASS (all 3 parts, 5 rows, 0 gone");
    // Each part counts its own such `no`; together they are added up (ENG-322).
    let all = "3 right, 0 undecided, 0 wrong; 3 no only for a user in the client\n";
    together(&["p1", "p2", "p3"], 0, all);
    together(&["p1", "p1", "p2"], 2, "parts 1/3, 1/3, 2/3, not of each");
    // An alsem that stops with an error leaves an unfinished part.
    std::fs::write(&broken, "").unwrap();
    let (code, text) = part("1/3", "b1");
    assert_eq!(code, Some(2), "{text}");
    assert!(!text.contains("0 wrong"), "{text}");
    together(&["b1", "p2", "p3"], 2, "not the reports of finished runs");
    std::fs::remove_file(&broken).unwrap();
    // A question that came into the table after the run is refused, not left out.
    let rows3 = std::fs::read_to_string(&ask3).unwrap();
    std::fs::write(&ask3, rows3.clone() + &row.replace("X::Y", "X::V") + "\n").unwrap();
    together(&["p1", "p2", "p3"], 2, "no answer for ['X::V']");
    std::fs::write(&ask3, rows3).unwrap();
    together(&["p1", "p2"], 2, "parts 1/3, 2/3, not of each of the 3");
    together(&["p2"], 2, "parts 2/3, not of each");
    together(&["p1", "p2", "p3", "p3"], 2, "3/3, 3/3, not of each");
    together(&["p1", "p2", "n1"], 2, "not of each");
    let (p2, p3) = (t.path().join("p2"), t.path().join("p3"));
    let (made, answers) = (p3.join("part.json"), p3.join("prove.json"));
    let (was, said) = (
        std::fs::read_to_string(&made).unwrap(),
        std::fs::read_to_string(&answers).unwrap(),
    );
    let mut other: serde_json::Value = serde_json::from_str(&was).unwrap();
    other["alsem"] = "other".into();
    std::fs::write(&made, other.to_string()).unwrap();
    together(&["p1", "p2", "p3"], 2, "different alsem builds");
    std::fs::write(&made, was.replace(&head, COMMIT)).unwrap();
    together(&["p1", "p2", "p3"], 2, "of another BCApps commit");
    // An alsem built again during the run: which one answered is not known.
    std::fs::write(&rebuilt, "").unwrap();
    for (k, out) in [("2/3", "b2"), ("1/1", "b3")] {
        let (code, text) = part(k, out);
        assert_eq!(code, Some(2), "{text}");
        assert!(text.contains("was built again during the run"), "{text}");
    }
    std::fs::remove_file(&rebuilt).unwrap();
    // Nor is such a whole run taken for one from before the parts, which has no part.json.
    together(&["b3"], 2, "not the reports of finished runs");
    together(&["p1", "b2", "p3"], 2, "not the reports of finished runs");
    std::fs::remove_file(&made).unwrap();
    together(&["p1", "p2", "p3"], 2, "not the reports of finished runs");
    std::fs::write(&made, was).unwrap();
    std::fs::write(&answers, "[]").unwrap();
    together(&["p1", "p2", "p3"], 2, "no answer for ['X::Z']");
    let twice = std::fs::read_to_string(p2.join("prove.json")).unwrap();
    let twice = twice.replace("X::W", "X::Z");
    std::fs::write(&answers, twice).unwrap();
    together(&["p1", "p2", "p3"], 2, "answers a question twice");
    // A worse answer in one part fails the whole.
    std::fs::write(&answers, said.replace("\"no\"", "\"yes\"")).unwrap();
    together(&["p1", "p2", "p3"], 1, "a worse answer: may-commit X::Z");
    table(&tsv, &head, &rows);
    let status = crate::git::run(&bc, &["status", "--porcelain"]).stdout;
    assert!(status.is_empty(), "the checkout was changed");

    // Refused, alsem not started: a folder with another run's reports, another commit, a
    // package folder git ignores.
    let before = calls();
    let refused = |out: &str, says: &str| {
        let (code, text) = go(out);
        assert_eq!(code, Some(2), "{says}: {text}");
        assert!(text.contains(says), "{says}: {text}");
    };
    refused("o1", "is not empty");
    table(&tsv, COMMIT, &rows);
    refused("o2", "must be a clean checkout");
    table(&tsv, &head, &rows);
    std::fs::create_dir(bc.join("src/.alpackages")).unwrap();
    std::fs::write(bc.join("src/.alpackages/x.app"), "x").unwrap();
    refused("o3", ", changed)");
    assert_eq!(calls(), before);

    // An alsem that fails is refused, a whole report or not.
    std::fs::remove_dir_all(bc.join("src/.alpackages")).unwrap();
    std::fs::write(&broken, "").unwrap();
    refused("o4", "alsem analyze exit 2");
    // So is one that has none of them, or does not list its detectors: every row would count as gone.
    write_alsem(&has(&["d10-other"]));
    refused("o6", "has none of the table's detectors");
    write_alsem("{}");
    refused("o5", "does not list its detectors");
}

/// The table in the repo is one the script accepts (it then asks for the reports).
#[test]
fn the_repos_table_can_be_read() {
    let t = tempfile::tempdir().unwrap();
    let (code, text) = run(&["--reports", t.path().to_str().unwrap()]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains(".json cannot be read"), "{text}");
}
