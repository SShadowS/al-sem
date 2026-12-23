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
    let removed = reports.join("removed-detectors.json");
    std::fs::write(&removed, "[]").unwrap();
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
    // A run that did not finish has no list of removed detectors: refused.
    std::fs::remove_file(&removed).unwrap();
    let (code, text) = judge(&two[..1], &["d1"], same);
    assert_eq!(code, Some(2), "{text}");
    assert!(
        text.contains("removed-detectors.json cannot be read"),
        "{text}"
    );
}

/// The whole run: only the table's commit, unchanged; every detector by name; one alsem
/// no longer knows counts as removed; the checkout is left as it was.
#[test]
fn a_run_asks_for_every_detector_on_the_commit_it_names() {
    let t = tempfile::tempdir().unwrap();
    let bc = t.path().join("bc");
    for d in ["Apps/W1/A/app", "Apps/W1/B/App", "System Application/App"] {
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
    let alsem = t.path().join("alsem");
    // The real one says it so, exit 3; with `broken` it writes a whole report and exits 2.
    std::fs::write(
        &alsem,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{asked}'\ngrep -q 'System Application' \
             \"$2/al-sem.dependencies.json\" || exit 9\ncase \"$*\" in *d-old*) echo \
             'al-sem: Unknown detector: d-old' >&2; exit 3;; *d-gone*) echo 'al-sem: Detector \
             d-gone was removed: why.' >&2; exit 3;; esac\ncat <<'EOF'\n{report}\nEOF\n\
             [ ! -e '{broken}' ] || exit 2\n",
            asked = asked.display(),
            broken = broken.display(),
            report = report(&["d1"], &[("d1", "aa", "x.al", 7)]),
        ),
    )
    .unwrap();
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
        ("d-gone", "ff", 9, "", "FALSE", "ENG-3"),
        ("d-old", "ee", 9, "", "FALSE", "ENG-2"),
        ("d1", "aa", 7, "", "TRUE", ""),
    ];
    table(&tsv, &head, &rows);
    let (code, text) = go("o1");
    assert_eq!(code, Some(0), "{text}");
    for d in ["d-gone", "d-old"] {
        assert!(
            text.contains(&format!("no detector {d} any more")),
            "{text}"
        );
    }
    let calls = || std::fs::read_to_string(&asked).unwrap();
    let last: Vec<_> = calls()
        .lines()
        .map(|l| l.rsplit(' ').next().unwrap().to_string())
        .collect();
    assert_eq!(last, ["d-gone,d-old,d1", "d-gone,d1", "d1"]);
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
}

/// The table in the repo is one the script accepts (it then asks for the reports).
#[test]
fn the_repos_table_can_be_read() {
    let t = tempfile::tempdir().unwrap();
    let (code, text) = run(&["--reports", t.path().to_str().unwrap()]);
    assert_eq!(code, Some(2), "{text}");
    assert!(text.contains(".json cannot be read"), "{text}");
}
