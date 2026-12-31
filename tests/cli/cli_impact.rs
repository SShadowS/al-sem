//! `alsem impact` (agent-tasks design §8, milestone B1), through the SHIPPED
//! binary: input accounting first, the comparison tuple, per changed routine
//! its callers, entries, current effects and tests.
//!
//! Fixture: `tests/fixtures/test-universe` (a production app with a sibling
//! test app), copied into a temporary folder holding a `.git` marker so test
//! discovery searches only the fixture's apps (and, for `--base`, a real git
//! repository made here). Expected values are hand-stated from the fixture
//! text: `TU Core::Post` calls `Calc` and `Leaf` and modifies the item;
//! `PostUpdatesQty` (in `TU Core Tests`) calls `Post`.
//!
//! Byte goldens: `tests/cli-output-goldens/impact/`. Refresh:
//! `REGEN_TEMP_GOLDENS=1 cargo test --test cli cli_impact::` — then INSPECT
//! the diff.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::regen;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

/// The `test-universe` fixture in a temporary folder with a `.git` marker.
fn universe() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    copy_dir(&repo_root().join("tests/fixtures/test-universe"), t.path());
    std::fs::create_dir(t.path().join(".git")).unwrap();
    t
}

/// `alsem impact <ws> <args>` with `stdin`: (stdout, stderr, exit).
fn impact(ws: &Path, args: &[&str], stdin: Option<&str>) -> (String, String, i32) {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("impact")
        .arg(ws)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn alsem");
    {
        let mut si = child.stdin.take().unwrap();
        if let Some(s) = stdin {
            si.write_all(s.as_bytes()).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8(out.stdout).expect("utf8"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// `alsem impact --from-json <path>` (TLS-249): (stdout, stderr, exit).
pub(crate) fn from_json(path: &Path) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["impact", "--from-json"])
        .arg(path)
        .output()
        .expect("spawn alsem");
    (
        String::from_utf8(out.stdout).expect("utf8"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// TLS-249: a CDO ratchet's JSON answer, written to `dir/name` (and, with
/// `ALSEM_IMPACT_CDO_KEEP=<folder>`, copied there, for
/// `cdo_impact_human_from_kept_answers`): its path.
pub(crate) fn keep_answer(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    if let Ok(k) = std::env::var("ALSEM_IMPACT_CDO_KEEP") {
        std::fs::create_dir_all(&k).unwrap();
        std::fs::write(Path::new(&k).join(name), text).unwrap();
    }
    p
}

/// The diff's human answer (B1's CDO acceptance): exit 0, under the MCP tool's
/// 40 KiB inline cap, its routine list folded. Returns how many routines are
/// folded away, which the ratchet pins: a longer block per routine folds more.
pub(crate) fn assert_cdo_diff_human(human: &str, err: &str, code: i32) -> usize {
    assert_eq!(code, 0, "{err}");
    assert!(human.len() <= 40 * 1024, "{} bytes", human.len());
    human
        .lines()
        .find_map(|l| {
            l.strip_prefix("  … +")?
                .split_once(" routines")?
                .0
                .parse()
                .ok()
        })
        .expect("a folded routine list")
}

/// TLS-249's contract: a request's JSON answer, rendered by `--from-json`, is
/// that request's human answer byte for byte, with its exit code: the human
/// answer is rendered from the JSON document alone. Every computation and
/// display flag on both sides (`--detail` is part of the computation: the up
/// part keeps more witnesses with it).
#[test]
fn from_json_prints_the_same_requests_human_answer() {
    let t = universe();
    let ws = t.path().join("App");
    let cases: Vec<(Vec<&str>, Option<&str>)> = vec![
        (vec!["--diff", "-"], Some(DIFF)),
        (vec!["--diff", "-", "--detail"], Some(DIFF)),
        (vec!["--diff", "-", "--max-roots", "1"], Some(DIFF)),
        (vec!["--diff", "-", "--no-tests"], Some(DIFF)),
        (vec!["--diff", "-", "--surface", "mcp"], Some(DIFF)),
        (vec!["--diff", "-", "--single-app"], Some(DIFF)),
        (vec!["--file", "src/Core.al"], None),
        (vec!["--routine", "TU Core.Post"], None),
        (vec!["--routine", "TU Core.NoSuchRoutine"], None),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (i, (args, stdin)) in cases.iter().enumerate() {
        let (human, herr, hcode) = impact(&ws, args, *stdin);
        let mut ja = args.clone();
        ja.extend(["--format", "json"]);
        let (j, jerr, jcode) = impact(&ws, &ja, *stdin);
        assert_eq!(jcode, hcode, "{args:?}: {jerr}{herr}");
        let p = dir.path().join(format!("{i}.json"));
        std::fs::write(&p, &j).unwrap();
        let (r, rerr, rcode) = from_json(&p);
        assert_eq!(rcode, hcode, "{args:?}: {rerr}");
        assert_eq!(r, human, "{args:?}");
    }
}

/// TLS-249 (review r1, sol and Fable): the standing guard on the human renderer.
/// Each JSON answer in `tests/cli-output-goldens/impact/render/` (one per case of the
/// lib's render matrix, kept with `ALSEM_IMPACT_RENDER_MATRIX_ANSWERS=<folder>`)
/// rendered by `--from-json` is its `.human.txt` golden: the exit, then the text. A
/// renderer change that moves a human byte moves a golden; an answer this build can no
/// longer read (a new `result.computation` version) fails until the answers are kept
/// again from the matrix. When added, every golden was the old renderer's human text
/// (the matrix dump of the commit before the split).
#[test]
fn from_json_renders_every_kept_answer() {
    let dir = repo_root().join("tests/cli-output-goldens/impact/render");
    let mut answers: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    answers.sort();
    assert_eq!(answers.len(), 72, "one answer per matrix case");
    for p in answers {
        let (out, err, code) = from_json(&p);
        assert!(err.is_empty(), "{}: {err}", p.display());
        let stem = p.file_stem().unwrap().to_string_lossy();
        golden(
            &format!("render/{stem}.human.txt"),
            &format!("exit {code}\n{out}"),
            &dir,
        );
    }
}

/// TLS-249 (principle 5): `--from-json` refuses a document it cannot trust,
/// never printing a plausible answer with defaults, and takes no other
/// argument.
#[test]
fn from_json_refuses_what_it_cannot_trust() {
    let t = universe();
    let ws = t.path().join("App");
    let (j, err, code) = impact(&ws, &["--diff", "-", "--format", "json"], Some(DIFF));
    assert_eq!(code, 0, "{err}");
    let good: Value = serde_json::from_str(&j).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let refused = |name: &str, doc: String, want: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, doc).unwrap();
        let (out, err, code) = from_json(&p);
        // 3: impact's configuration error, as for a diff file it cannot read.
        assert_eq!(code, 3, "{name}: {out}{err}");
        assert!(out.is_empty(), "{name}: {out}");
        assert!(err.contains(want), "{name}: {err}");
    };
    let with = |f: &dyn Fn(&mut Value)| {
        let mut v = good.clone();
        f(&mut v);
        v.to_string()
    };
    refused(
        "schema",
        with(&|v| v["schema"] = "al-sem.explain".into()),
        "not an al-sem.impact/1 answer",
    );
    refused(
        "version",
        with(&|v| v["version"] = 2.into()),
        "not an al-sem.impact/1 answer",
    );
    refused(
        "computation-version",
        with(&|v| v["result"]["computation"]["version"] = 2.into()),
        "no result.computation version 1",
    );
    refused(
        "no-computation",
        with(&|v| {
            v["result"].as_object_mut().unwrap().remove("computation");
        }),
        "no result.computation",
    );
    refused(
        "no-part-state",
        with(&|v| {
            v["result"]["computation"]["up"]
                .as_object_mut()
                .unwrap()
                .remove("ok");
        }),
        "result.computation.up: no state",
    );
    refused(
        "no-render-options",
        with(&|v| {
            v["result"]["computation"]["render"]
                .as_object_mut()
                .unwrap()
                .remove("maxRoots");
        }),
        "no maxRoots",
    );
    refused(
        "exit-past-255",
        with(&|v| v["result"]["computation"]["exit"] = 256.into()),
        "an exit past 255",
    );
    // Cut or edited data is refused whichever key it touches, never read as a
    // default (reviews r1-r3, sol and Fable): the digest is the answer's own.
    let edited = "is not as alsem wrote it";
    type Cut<'a> = &'a dyn Fn(&mut Value);
    let edits: [(&str, Cut); 7] = [
        ("no-roots", &|v| {
            v.as_object_mut().unwrap().remove("roots");
        }),
        ("tests-emptied", &|v| v["tests"] = json!({})),
        ("up-without-flag", &|v| {
            v["result"]["computation"]["up"]
                .as_object_mut()
                .unwrap()
                .remove("localSourceDependencies");
        }),
        ("unknown-source", &|v| {
            v["comparison"]["source"] = "branch".into()
        }),
        ("root-without-anchor", &|v| {
            v["roots"][0].as_object_mut().unwrap().remove("anchor");
        }),
        ("a-count-edited", &|v| v["schemaLines"] = 7.into()),
        ("no-digest", &|v| {
            v["result"]["computation"]
                .as_object_mut()
                .unwrap()
                .remove("digest");
        }),
    ];
    for (name, f) in edits {
        refused(name, with(f), edited);
    }
    // The digest is over the content, not the text: the same answer re-serialized
    // (compact, here) renders.
    let p = dir.path().join("compact.json");
    std::fs::write(&p, with(&|_| {})).unwrap();
    let (out, err, code) = from_json(&p);
    assert_eq!(code, 0, "compact: {err}");
    assert!(!out.is_empty() && err.is_empty(), "compact: {out}{err}");
    refused("not-json", "{ cut".into(), "is not JSON");
    // Any other argument: clap refuses the combination.
    let p = dir.path().join("good.json");
    std::fs::write(&p, &j).unwrap();
    for extra in [
        vec![ws.to_string_lossy().to_string()],
        vec!["--detail".into()],
        vec!["--format".into(), "json".into()],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["impact", "--from-json"])
            .arg(&p)
            .args(&extra)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{extra:?}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("cannot be used with"),
            "{extra:?}: {out:?}"
        );
    }
}

/// TLS-249: the CDO ratchets' human assertions on answers a CDO run kept
/// (`ALSEM_IMPACT_CDO_KEEP=<folder>`), rendered again by this build's `--from-json`:
/// how each human assertion's discrimination proof breaks the renderer
/// without a CDO run. Run by hand (`--ignored`); skips when `ALSEM_IMPACT_CDO_SAVED`
/// is unset.
#[test]
#[ignore = "hand-run on answers a CDO run kept (ALSEM_IMPACT_CDO_SAVED)"]
fn cdo_impact_human_from_kept_answers() {
    let Ok(dir) = std::env::var("ALSEM_IMPACT_CDO_SAVED") else {
        return;
    };
    let dir = Path::new(&dir);
    let (human, err, code) = from_json(&dir.join("diff.json"));
    // No CDO workspace here, so no pinned count: a break that moves only the folded count
    // shows in `cdo_impact_ratchets` alone.
    assert_cdo_diff_human(&human, &err, code);
    let base: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("base.json")).unwrap()).unwrap();
    let (human, err, code) = from_json(&dir.join("base.json"));
    crate::cli_impact_base::assert_cdo_base_human(
        &human,
        &err,
        code,
        base["roots"].as_array().unwrap().len(),
    );
}

fn json(ws: &Path, args: &[&str], stdin: Option<&str>) -> Value {
    let mut a = args.to_vec();
    a.extend(["--format", "json"]);
    let (out, err, code) = impact(ws, &a, stdin);
    assert_eq!(code, 0, "{out}{err}");
    serde_json::from_str(&out).expect("al-sem.impact JSON")
}

/// The golden check: `text` with the temporary root spelled `<root>`,
/// test-universe keys spelled `<key>` and the answer's digest `<digest>`.
fn golden(name: &str, text: &str, root: &Path) {
    let mut text = text.replace(&root.to_string_lossy().to_string(), "<root>");
    let mut from = 0;
    while let Some(i) = text[from..].find("\"tests:").map(|i| from + i + 7) {
        let hex = text[i..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .count();
        if hex == 16 {
            text.replace_range(i..i + 16, "<key>");
        }
        from = i;
    }
    // The answer's digest covers the temporary root too, so it moves with it
    // (`--from-json` checks it; the refusal test proves that).
    if let Some(i) = text.find("\"digest\": \"blake3:").map(|i| i + 11) {
        text.replace_range(i..i + 7 + 64, "<digest>");
    }
    let path = repo_root()
        .join("tests/cli-output-goldens/impact")
        .join(name);
    if regen::regen_mode() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        regen::write_golden(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "golden {}: {e} (REGEN_TEMP_GOLDENS=1 mints it)",
            path.display()
        )
    });
    assert_eq!(text, want, "golden {name} moved");
}

/// A diff of `App/src/Core.al` (git-top-relative): the `Qty` field's line,
/// `Calc`'s body, and a non-AL file. Its context matches the fixture.
const DIFF: &str = "diff --git a/App/src/Core.al b/App/src/Core.al
--- a/App/src/Core.al
+++ b/App/src/Core.al
@@ -8,3 +8,3 @@
         field(2; Qty; Decimal)
-        {   // quantity
+        {
         }
@@ -24,3 +24,3 @@
     begin
-        Item.Qty := Item.Qty + 2;
+        Item.Qty := Item.Qty + 1;
     end;
diff --git a/App/notes.md b/App/notes.md
--- a/App/notes.md
+++ b/App/notes.md
@@ -1 +1 @@
-a
+b
";

/// B-1 through the binary: the accounting is the line after the
/// comparison, before any routine, with every bucket summing to the changed
/// lines; the field line and the body line each in their bucket; the non-AL
/// file unmapped; `Calc` resolved with its caller `Post`, its tests, and
/// "current effects; no before/after".
#[test]
fn a_diff_is_accounted_first_then_each_routine() {
    let t = universe();
    let ws = t.path().join("App");
    let (human, err, code) = impact(&ws, &["--diff", "-"], Some(DIFF));
    assert_eq!(code, 0, "{err}");
    // Output validation V4 (§5.2): the four header lines lead.
    let lines: Vec<&str> = human.lines().skip(4).collect();
    assert!(
        human.starts_with("impact diff (2 files) → 1 changed routine"),
        "{human}"
    );
    // Output validation V2 (§4.7): the computation first, then the
    // comparison line.
    assert_eq!(
        lines[0],
        "computed: current effects of the 1 routine this diff touches, in the working tree \
         (the diff's lines match it: yes); no before/after computed — --base <ref> gives it",
        "{human}"
    );
    assert!(
        lines[1].starts_with("impact of a diff (2 files)"),
        "{human}"
    );
    assert!(
        lines[2].starts_with("input: 1 changed routine resolved"),
        "{human}"
    );
    // §7.6: "no base given" prints once, in the header's assumptions.
    assert!(human.contains("no base was built"), "{human}");
    assert!(!human.contains("no base given"), "{human}");
    golden("diff.human.txt", &human, t.path());
    let v = json(&ws, &["--diff", "-"], Some(DIFF));
    let tot = &v["input"]["accounting"]["totals"];
    assert_eq!(tot["total"], 6);
    assert_eq!(tot["routineBody"], 2);
    assert_eq!(tot["objectDeclaration"]["byKind"]["field"], 2);
    assert_eq!(tot["unmapped"]["byReason"]["not-al"], 2);
    let r = &v["roots"][0];
    assert_eq!(r["display"], "Codeunit \"TU Core\"::Calc");
    assert_eq!(r["status"], "changed");
    assert_eq!(r["up"]["callers"]["count"], 1);
    assert_eq!(
        r["up"]["callers"]["first"][0]["display"],
        "Codeunit \"TU Core\"::Post"
    );
    assert_eq!(r["tests"]["status"], "reached");
    assert!(v["input"]["mismatches"].as_array().unwrap().is_empty());
    let (j, _, _) = impact(&ws, &["--diff", "-", "--format", "json"], Some(DIFF));
    golden("diff.json", &j, t.path());
}

/// Output validation F25: without a base, a routine's status says what the
/// diff shows. The diff has c20's shape for `Audited`: it adds `Untested`'s
/// `end;`, a blank line, `Audited`'s header and `begin`, and aligns
/// `Audited`'s own `end;` with `Untested`'s old one as context (the last
/// context line is the blank line after `Audited`, before `Logged`, which the
/// table-event fixture added; it was `Core`'s closing `}` before). It also
/// rewrites `Leaf`'s header line (a `-` and a `+` line). `Audited` is "new in
/// this diff" (its header is added, none of its lines removed), `Leaf`
/// "signature lines changed in the diff" (its header is added too, but a
/// line is removed), and neither is called "signature changed" (that needs a
/// base).
///
/// Discrimination (2026-11-06): `added_in_diff` always false (the status
/// falls to the signature rule) fails at "Audited is new in this diff";
/// dropping its `removed_near` check fails at the `Leaf` status (the `-`
/// header line sits just before `Leaf`'s span and is counted as removed
/// routine text, so only `removed_near` sees it); restored, passes.
#[test]
fn without_a_base_the_status_says_what_the_diff_shows() {
    let t = universe();
    let ws = t.path().join("App");
    let diff = "diff --git a/App/src/Core.al b/App/src/Core.al
--- a/App/src/Core.al
+++ b/App/src/Core.al
@@ -28,1 +28,1 @@
-    procedure Leaf(X: Integer)
+    procedure Leaf()
@@ -32,4 +32,8 @@
     procedure Untested()
     begin
+    end;
+
+    procedure Audited()
+    begin
     end;

";
    let v = json(&ws, &["--diff", "-", "--no-tests"], Some(diff));
    let status = |name: &str| -> String {
        v["roots"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["display"] == format!("Codeunit \"TU Core\"::{name}"))
            .unwrap_or_else(|| panic!("no root {name}: {v:#}"))["status"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        status("Audited"),
        "addedInDiff",
        "Audited is new in this diff"
    );
    assert_eq!(status("Leaf"), "signatureLinesChanged");
    let (human, err, code) = impact(&ws, &["--diff", "-", "--no-tests"], Some(diff));
    assert_eq!(code, 0, "{err}");
    assert!(
        human.contains(
            "Codeunit \"TU Core\"::Audited (ws:src/Core.al:36) — new in this diff (its header is an added line, none of its lines removed)"
        ),
        "{human}"
    );
    assert!(
        human.contains("— signature lines changed in the diff"),
        "{human}"
    );
    assert!(!human.contains("— signature changed"), "{human}");
}

/// Output validation F24: a diff that changes no routine (only the `Qty`
/// field's line) gets a complete answer, "0 changed routines", and exits 0;
/// a `--routine` selector that names nothing is no answer and exits 2.
///
/// Discrimination (2026-11-06): restoring `exit = if roots.is_empty() { 2 }`
/// in `impact/render.rs` fails at "a complete nothing-changed answer exits
/// 0"; `input_unresolved` given no diagnostic (every empty answer exits 0)
/// fails at "an unresolved selector is no answer"; restored, passes.
#[test]
fn a_change_with_no_routine_is_a_complete_answer() {
    let t = universe();
    let ws = t.path().join("App");
    let field_only = "diff --git a/App/src/Core.al b/App/src/Core.al
--- a/App/src/Core.al
+++ b/App/src/Core.al
@@ -8,3 +8,3 @@
         field(2; Qty; Decimal)
-        {   // quantity
+        {
         }
";
    let (human, err, code) = impact(&ws, &["--diff", "-"], Some(field_only));
    assert!(
        human.contains("input: 0 changed routines resolved"),
        "precondition: no routine changed: {human}{err}"
    );
    assert_eq!(
        code, 0,
        "a complete nothing-changed answer exits 0: {human}{err}"
    );
    let (human, err, code) = impact(&ws, &["--routine", "TU Core.NoSuchRoutine"], None);
    assert_eq!(code, 2, "an unresolved selector is no answer: {human}{err}");
}

/// The main part streams a large effects read in batches
/// (`AL_SEM_IMPACT_ROOT_BATCH=1`: one root per batch, so every one of
/// `Core.al`'s six routines makes a batch, `digest.stream_batches`), and each
/// root's current effects equal the unstreamed read's, which reads them
/// whole (no batch).
///
/// Break: `stream_batch` never streams → no batch (0 against 6).
#[test]
fn a_large_main_part_streams_its_effects_with_the_same_totals() {
    let t = universe();
    let ws = t.path().join("App");
    let ws_s = ws.to_string_lossy().to_string();
    let args = [
        "impact",
        ws_s.as_str(),
        "--file",
        "src/Core.al",
        "--no-tests",
        "--format",
        "json",
    ];
    let run = |env: &[(&str, &str)]| {
        let (out, counters) = crate::cli_build_counters::spawn_traced(&args, env);
        assert!(out.status.success(), "{out:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let effects: Vec<(String, Value)> = v["roots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["stableId"].as_str().unwrap().into(), r["effects"].clone()))
            .collect();
        (
            effects,
            crate::cli_build_counters::count(&counters, "digest.stream_batches"),
        )
    };
    let (whole, none) = run(&[]);
    // Eight since `TU Core::Logged` and `TU Log Subscribers::OnLogInserted`
    // (the unraised platform table event of C-6) joined the fixture.
    assert_eq!(whole.len(), 8, "precondition: eight routines in Core.al");
    // `Post`'s `Item.Modify()` on its `var` parameter.
    assert!(
        whole
            .iter()
            .any(|(_, e)| e["callerDependentTables"].as_u64() > Some(0)),
        "precondition: a root writes a table: {whole:?}"
    );
    assert_eq!(none, 0, "eight roots are read whole by default");
    let (streamed, batches) = run(&[("AL_SEM_IMPACT_ROOT_BATCH", "1")]);
    assert_eq!(batches, 8, "one batch per root");
    assert_eq!(streamed, whole);
}

/// B-2: a root's direct callers are explain's `callers:` (R0-3's definition,
/// over the same sited graph).
///
/// DISCRIMINATION (2026-11-05): counting every reversed site's `from` as a
/// caller in `callers_json` (instead of `direct_callers`) counts the
/// subscriber's publisher: `OnItemModified` gets 1 caller against explain's
/// 0: fails; restored, passes. (The three `TU Core` roots alone did not
/// discriminate: their only reversed sites are calls.)
#[test]
fn up_callers_equal_explains_callers() {
    let t = universe();
    let ws = t.path().join("App");
    for r in [
        "TU Core::Calc",
        "TU Core::Post",
        "TU Core::Leaf",
        // A subscriber: its publisher dispatches it, it is no caller.
        "TU Subscribers::OnItemModified",
    ] {
        let v = json(&ws, &["--routine", r, "--no-tests"], None);
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["explain"])
            .arg(&ws)
            .args(["--routine", r, "--format", "json"])
            .output()
            .unwrap();
        let e: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            v["roots"][0]["up"]["callers"]["count"], e["cards"][0]["summary"]["callers"],
            "{r}"
        );
        assert!(
            v["tests"]["notComputed"]
                .as_str()
                .unwrap()
                .contains("not asked"),
            "{v:#}"
        );
    }
}

/// TLS-54 (engine limits L32): `alsem impact` applies the roots.config
/// overlay as `prove`/`explain` do. `RunJob` is `internal`, so no source
/// signal makes it an entry; `roots.config.json` names it a job-queue entry
/// point. With the config, `Post`'s ancestor `RunJob` is a
/// `job-queue-entrypoint` entry; without it, there is none (master gave none
/// either way).
///
/// DISCRIMINATION (2026-11-14): dropping the hand-off (`run.rs`'s
/// `up_argv(&ids, &[])`) fails "the configured job-queue entry"; the up
/// part using the graph's cached inventory (no overlay) fails at
/// `programEntries`; the union walk without `extra_entries` fails "the union
/// counts the configured entry".
#[test]
fn impact_applies_the_roots_config_overlay() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id": "54545454-0000-4000-8000-000000000054", "name": "T54", "publisher": "probe",
            "version": "1.0.0.0", "runtime": "13.0", "idRanges": [{"from": 50540, "to": 50549}]}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("src/Jobs.al"),
        "codeunit 50540 \"T54 Core\"\n{\n    internal procedure Post()\n    begin\n    end;\n}\n\n\
         codeunit 50541 \"T54 Jobs\"\n{\n    internal procedure RunJob()\n    var\n        \
         Core: Codeunit \"T54 Core\";\n    begin\n        Core.Post();\n    end;\n}\n",
    )
    .unwrap();
    let doc = |ws: &Path| -> Value {
        json(
            ws,
            &["--routine", "Codeunit \"T54 Core\"::Post", "--no-tests"],
            None,
        )
    };
    let up = |ws: &Path| -> Value { doc(ws)["roots"][0]["up"].clone() };
    let entries =
        |up: &Value| -> Vec<Value> { up["entries"].as_array().cloned().unwrap_or_default() };
    // Without a config: no entry (the precondition).
    let without = up(ws);
    assert!(
        entries(&without).is_empty(),
        "precondition: no source entry"
    );
    assert_eq!(without["programEntries"], 0, "{without:#}");
    std::fs::write(
        ws.join("roots.config.json"),
        r#"{"version": 1, "roots": [{"id": "run-job",
            "target": {"objectId": "54545454-0000-4000-8000-000000000054/Codeunit/50541",
                       "routineName": "RunJob"},
            "kinds": ["job-queue-entrypoint"]}]}"#,
    )
    .unwrap();
    let with_up = up(ws);
    let with = entries(&with_up);
    assert!(
        with.iter()
            .any(|e| e.to_string().contains("RunJob")
                && e.to_string().contains("job-queue-entrypoint")),
        "the configured job-queue entry: {with:#?}"
    );
    // The canonical totals count it too (sol r1): the program's entries,
    // the context and the nearest code entry.
    assert_eq!(with_up["programEntries"], 1, "{with_up:#}");
    assert_eq!(
        with_up["entriesByContext"]["code"]["background session or task (job queue)"], 1,
        "{with_up:#}"
    );
    assert_eq!(
        with_up["nearest"]["code"]["display"], "Codeunit \"T54 Jobs\"::RunJob",
        "{with_up:#}"
    );
    // The union walk over every changed routine counts it too (Fable r1).
    let union = &doc(ws)["union"];
    assert!(
        entries(union)
            .iter()
            .any(|e| e.to_string().contains("RunJob")),
        "the union counts the configured entry: {union:#}"
    );
}

/// ENG-1116: an entry that names a report's `OnPreReport` as a job counts for its data item's trigger
/// too, which calls `Post`.
#[test]
fn impact_counts_the_other_triggers_of_a_configured_report() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id": "54545454-0000-4000-8000-000000000054", "name": "T54", "publisher": "probe",
            "version": "1.0.0.0", "runtime": "13.0", "idRanges": [{"from": 50540, "to": 50549}]}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("Job.al"),
        "table 50543 \"T54 Log\"\n{\n    fields { field(1; K; Integer) { } }\n}\n\
         codeunit 50540 \"T54 Core\"\n{\n    internal procedure Post() begin end;\n}\n\
         report 50541 \"T54 Job\"\n{\n    dataset { dataitem(Row; \"T54 Log\") { trigger OnAfterGetRecord() \
         var C: Codeunit \"T54 Core\"; begin C.Post(); end; } }\n    trigger OnPreReport() begin end;\n}\n",
    )
    .unwrap();
    let context = || {
        let args = ["--routine", "Codeunit \"T54 Core\"::Post", "--no-tests"];
        json(ws, &args, None)["roots"][0]["up"]["entriesByContext"]["code"].clone()
    };
    let job = "background session or task (job queue)";
    assert!(context()[job].is_null(), "without a config: {}", context());
    std::fs::write(
        ws.join("roots.config.json"),
        r#"{"version": 1, "roots": [{"id": "job",
            "target": {"objectId": "54545454-0000-4000-8000-000000000054/Report/50541",
                       "routineName": "OnPreReport"},
            "kinds": ["job-queue-entrypoint"]}]}"#,
    )
    .unwrap();
    assert_eq!(context()[job], 1, "{}", context());
}

/// TLS-55: a configured (job-queue, web-service) entry is named by its
/// routine's own source kind, else `procedure` (`vocab::entry_word`, the one
/// home): `RunJob` is a plain procedure, `T54 Runner`'s `OnRun` a real one,
/// `T54 Card`'s `OnOpenPage` a page trigger configured as a web service. All
/// three write before calling `Post`. Every reader tells them apart:
/// impact's entries by kind, program entries by kind, nearest entry and
/// "the changed routine is …" line; explain's pending-writes counts; prove's
/// non-interactive witness lines.
///
/// DISCRIMINATION (2026-11-14): `entry_word` taking the first kind even when
/// config-only fails "impact tells the procedure apart" (`procedure 2`, no
/// `codeunit OnRun`); `entry_kind` mapping the config-only kinds back to
/// `codeunit OnRun` fails "explain tells the procedure apart"; prove's
/// witness line using the context key's word (`entry_key`) fails "prove
/// names the configured OnRun a codeunit OnRun"; the render reading
/// `rootEntryKinds` again fails "the changed OnRun is a codeunit OnRun";
/// keying `firstByKind` by (first kind, word) again fails "one first per
/// word" (the configured page trigger kept beside the nearer plain one).
#[test]
fn a_configured_procedure_entry_is_no_codeunit_onrun() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id": "54545454-0000-4000-8000-000000000054", "name": "T54", "publisher": "probe",
            "version": "1.0.0.0", "runtime": "13.0", "idRanges": [{"from": 50540, "to": 50549}]}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("src/Jobs.al"),
        "table 50543 \"T54 Log\"\n{\n    fields\n    {\n        field(1; \"No.\"; Integer) { }\n    }\n}\n\n\
         codeunit 50540 \"T54 Core\"\n{\n    internal procedure Post()\n    begin\n    end;\n}\n\n\
         codeunit 50541 \"T54 Jobs\"\n{\n    internal procedure RunJob()\n    var\n        \
         Log: Record \"T54 Log\";\n        Core: Codeunit \"T54 Core\";\n    begin\n        \
         Log.Insert();\n        Core.Post();\n    end;\n}\n\n\
         codeunit 50542 \"T54 Runner\"\n{\n    trigger OnRun()\n    var\n        \
         Log: Record \"T54 Log\";\n        Core: Codeunit \"T54 Core\";\n    begin\n        \
         Log.Insert();\n        Core.Post();\n    end;\n}\n\n\
         page 50544 \"T54 Card\"\n{\n    trigger OnOpenPage()\n    var\n        \
         Log: Record \"T54 Log\";\n    begin\n        \
         Log.Insert();\n        Helper();\n    end;\n\n    \
         local procedure Helper()\n    var\n        Core: Codeunit \"T54 Core\";\n    begin\n        \
         Core.Post();\n    end;\n}\n\n\
         page 50545 \"T54 Near\"\n{\n    trigger OnOpenPage()\n    var\n        \
         Core: Codeunit \"T54 Core\";\n    begin\n        Core.Post();\n    end;\n}\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("roots.config.json"),
        r#"{"version": 1, "roots": [
            {"id": "run-job", "target": {"objectId": "54545454-0000-4000-8000-000000000054/Codeunit/50541",
                                         "routineName": "RunJob"}, "kinds": ["job-queue-entrypoint"]},
            {"id": "runner", "target": {"objectId": "54545454-0000-4000-8000-000000000054/Codeunit/50542",
                                        "routineName": "OnRun"}, "kinds": ["job-queue-entrypoint"]},
            {"id": "card", "target": {"objectId": "54545454-0000-4000-8000-000000000054/Page/50544",
                                      "routineName": "OnOpenPage"}, "kinds": ["web-service-exposed"]}]}"#,
    )
    .unwrap();
    let v = json(
        ws,
        &["--routine", "Codeunit \"T54 Core\"::Post", "--no-tests"],
        None,
    );
    let up = &v["roots"][0]["up"];
    let words = serde_json::json!({"codeunit OnRun": 1, "page trigger": 2, "procedure": 1});
    assert_eq!(
        up["entriesByKind"]["code"], words,
        "impact tells the procedure apart: {up:#}"
    );
    assert_eq!(up["programEntriesByKind"], words, "{up:#}");
    assert_eq!(up["nearest"]["code"]["entry"], "procedure", "{up:#}");
    let (human, err, code) = impact(
        ws,
        &["--routine", "Codeunit \"T54 Jobs\"::RunJob", "--no-tests"],
        None,
    );
    assert_eq!(code, 0, "{human}{err}");
    assert!(
        human.contains("the changed routine is a procedure (an entry itself)"),
        "the changed routine is a procedure: {human}"
    );
    // A configured real OnRun: its first key is the config's job-queue one,
    // yet it is a codeunit OnRun.
    let (human, err, code) = impact(
        ws,
        &["--routine", "Codeunit \"T54 Runner\"::OnRun", "--no-tests"],
        None,
    );
    assert_eq!(code, 0, "{human}{err}");
    assert!(
        human.contains("the changed routine is a codeunit OnRun (an entry itself)"),
        "the changed OnRun is a codeunit OnRun: {human}"
    );
    let firsts: Vec<(String, String)> = up["firstByKind"]["code"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["kind"].as_str().unwrap().to_string(),
                f["display"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(
        firsts.contains(&("procedure".into(), "Codeunit \"T54 Jobs\"::RunJob".into()))
            && firsts.contains(&(
                "codeunit OnRun".into(),
                "Codeunit \"T54 Runner\"::OnRun".into()
            )),
        "{firsts:?}"
    );
    // One row per word, its nearest entry (sol r2): the plain page trigger
    // at 1 hop, not the configured one at 2 (whose first kind,
    // `web-service-exposed`, sorts earlier).
    assert_eq!(firsts.len(), 3, "one first per word: {firsts:?}");
    assert!(
        firsts.contains(&(
            "page trigger".into(),
            "Page \"T54 Near\"::OnOpenPage".into()
        )),
        "the nearest page trigger: {firsts:?}"
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["explain"])
        .arg(ws)
        .args([
            "--callers-context",
            "--routine",
            "Codeunit \"T54 Core\"::Post",
        ])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let human = String::from_utf8_lossy(&out.stdout);
    assert!(
        human.contains("(codeunit OnRun 1, page triggers 1, procedures 1)"),
        "explain tells the procedure apart: {human}"
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove"])
        .arg(ws)
        .args([
            "Codeunit \"T54 Core\"::Post",
            "callers-may-run-noninteractive",
            "--format",
            "human",
        ])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let human = String::from_utf8_lossy(&out.stdout);
    for (what, line) in [
        (
            "prove names RunJob a procedure",
            "[local] procedure [context: background session or task (job queue)]: Codeunit \"T54 Jobs\"::RunJob",
        ),
        (
            "prove names the configured OnRun a codeunit OnRun",
            "[local] codeunit OnRun [context: background session or task (job queue)]: Codeunit \"T54 Runner\"::OnRun",
        ),
        (
            "prove names the configured page trigger a page trigger",
            "[local] page trigger [context: web service]: Page \"T54 Card\"::OnOpenPage",
        ),
    ] {
        assert!(human.contains(line), "{what}: {line}\n{human}");
    }
}

/// Round-2 n09: "raised by" is the events that raise the routine itself; a
/// publisher anywhere among the ancestors is counted apart, under its own
/// words. `OnItemModified` subscribes to `TU Item`'s `OnAfterModifyEvent`
/// (raised by it); `Audited`, which that subscriber calls, is raised by no
/// event, though the same publisher is among its ancestors.
///
/// DISCRIMINATION (2026-11-06): counting every event-dispatch site as
/// direct (`if self.root_nodes.contains(&st.to)` → `if true` in
/// `Up::reach`) gives `Audited` 1 direct event: fails at "Audited is raised
/// by no event"; restored, passes.
#[test]
fn raised_by_names_the_routines_own_events_apart_from_ancestor_publishers() {
    let t = universe();
    let ws = t.path().join("App");
    let sub = json(
        &ws,
        &["--routine", "TU Subscribers::OnItemModified", "--no-tests"],
        None,
    );
    let p = &sub["roots"][0]["up"]["eventPublishers"];
    assert_eq!(p["direct"]["count"], 1, "{p:#}");
    assert!(
        p["direct"]["first"][0]["display"]
            .as_str()
            .unwrap()
            .contains("OnAfterModifyEvent"),
        "{p:#}"
    );
    let callee = json(&ws, &["--routine", "TU Core::Audited", "--no-tests"], None);
    let p = &callee["roots"][0]["up"]["eventPublishers"];
    assert_eq!(
        p["direct"]["count"], 0,
        "Audited is raised by no event: {p:#}"
    );
    assert!(p["count"].as_u64().unwrap() >= 1, "{p:#}");
    let (text, err, code) = impact(&ws, &["--routine", "TU Core::Audited", "--no-tests"], None);
    assert_eq!(code, 0, "{text}{err}");
    assert!(!text.contains("raised by:"), "{text}");
    // Round-2 §R2.4 landing change 4: the ancestor publishers are a legacy
    // list of every relation, so the human text no longer prints them (JSON
    // `eventPublishers.count` keeps them, asserted above).
    assert!(
        !text.contains("event publishers among its ancestors"),
        "{text}"
    );
}

/// B-3b: a diff whose new side differs from the working tree is reported,
/// and its routines are marked position-uncertain.
///
/// DISCRIMINATION (2026-11-05): `uncertain` always false in `MainJob`
/// leaves `Calc` `changed`: fails; restored, passes.
#[test]
fn a_diff_that_does_not_match_the_working_tree_marks_its_routines() {
    let t = universe();
    let ws = t.path().join("App");
    let stale = DIFF.replace(
        "+        Item.Qty := Item.Qty + 1;",
        "+        Item.Qty := Item.Qty + 3;",
    );
    assert_ne!(stale, DIFF);
    let v = json(&ws, &["--diff", "-", "--no-tests"], Some(&stale));
    assert_eq!(v["input"]["mismatches"][0]["file"], "App/src/Core.al");
    assert_eq!(v["roots"][0]["status"], "positionUncertain");
    let (human, _, _) = impact(&ws, &["--diff", "-", "--no-tests"], Some(&stale));
    assert!(
        human.contains("the diff does not match the working tree: 1 file (App/src/Core.al:25)"),
        "{human}"
    );
}

/// `git <args>` in the test's own repository (`tests/common/git.rs`: never a
/// hook's `GIT_DIR`, never the machine's config).
fn git(dir: &Path, args: &[&str]) {
    crate::git::run(dir, args);
}

/// B-3 through the binary: `--base HEAD` in a real repository: the merge
/// base is HEAD, an untracked `.al` file is listed and its routine resolved,
/// an unstaged edit's routine resolved too.
#[test]
fn base_lists_and_resolves_untracked_and_unstaged() {
    let t = tempfile::tempdir().unwrap();
    copy_dir(&repo_root().join("tests/fixtures/test-universe"), t.path());
    git(t.path(), &["init", "-q", "-b", "main"]);
    git(t.path(), &["add", "."]);
    git(t.path(), &["commit", "-q", "-m", "fixture"]);
    let ws = t.path().join("App");
    std::fs::write(
        ws.join("src/Extra.al"),
        "codeunit 50803 \"TU Extra\"\n{\n    procedure Fresh()\n    begin\n    end;\n}\n",
    )
    .unwrap();
    let core = std::fs::read_to_string(ws.join("src/Core.al")).unwrap();
    std::fs::write(
        ws.join("src/Core.al"),
        core.replace("Item.Qty := Item.Qty + 1;", "Item.Qty := Item.Qty + 2;"),
    )
    .unwrap();
    let v = json(&ws, &["--base", "HEAD", "--no-tests"], None);
    let c = &v["comparison"];
    assert_eq!(c["source"], "base");
    assert_eq!(c["mergeBase"], c["resolvedCommit"]);
    assert_eq!(c["comparisonBase"], c["mergeBase"]);
    assert_eq!(c["layers"]["untracked"][0], "App/src/Extra.al");
    assert_eq!(c["layers"]["unstaged"][0], "App/src/Core.al");
    let names: Vec<&str> = v["roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["display"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"Codeunit \"TU Extra\"::Fresh"), "{names:?}");
    assert!(names.contains(&"Codeunit \"TU Core\"::Calc"), "{names:?}");
}

/// Spec §12.1's refused combinations: two modes, `--diff-root` without
/// `--diff`, the base-only switches without `--base`, `--no-delta` on a
/// base-and-diff before/after (`--base` with `--diff` is B2's mode, tested
/// in `cli_impact_base`).
#[test]
fn refused_combinations() {
    let t = universe();
    let ws = t.path().join("App");
    for (args, want) in [
        (
            vec!["--base", "HEAD", "--diff", "-", "--no-delta"],
            "--no-delta drops it",
        ),
        (vec!["--routine", "X", "--no-delta"], "go with --base"),
        (vec!["--routine", "X", "--diff", "-"], "exactly one of"),
        (vec!["--routine", "X", "--file", "y.al"], "exactly one of"),
        (
            vec!["--routine", "X", "--diff-root", "."],
            "--diff-root goes with --diff",
        ),
        (vec![], "exactly one of"),
    ] {
        let (_, err, code) = impact(&ws, &args, Some(""));
        assert_ne!(code, 0, "{args:?}");
        assert!(err.contains(want), "{args:?}: {err}");
    }
}

/// B1's CDO acceptance (`scripts/cdo-gate`), on the pinned baseline (TLS-249:
/// two calls, the diff's JSON and the routine's; the diff's human answer is
/// rendered from its JSON by `--from-json`):
/// - the large range `HEAD~5..HEAD` (the diff made with `git diff
///   --diff-algorithm=histogram`, read only; the workspace's commit is compared with
///   the store's stamp first): its routines, changed lines in buckets that
///   sum, every one of digest's `hunk-outside-routines` named among the hunks that
///   touch no routine, no diff/working-tree mismatch (the range ends at the
///   checked-out commit), and the human answer bounded under the 40 KiB inline cap
///   with its fold;
/// - one routine: its first caller (the private case file `first-caller`) and its own
///   tests, all of one codeunit, local, called directly.
///
/// Run by `output_cdo::cdo_impact_ratchets` (the module `cdo-gate` runs).
pub(crate) fn cdo_impact_ratchets() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    // On a moved workspace `HEAD~5..HEAD` would be another range.
    if !crate::output_cdo::stamp_matches(&ws) {
        return;
    }
    let Some(first_caller) = crate::cdo_goldens::cases(&ws, "first-caller") else {
        return;
    };
    let top = ws.parent().unwrap().to_path_buf();
    let out = crate::git::reader(&top)
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            // The pinned counts were minted with histogram. The machine's own
            // `diff.algorithm` would otherwise pick the hunks: with git's
            // default (myers) the same range gives other root and line counts.
            "--diff-algorithm=histogram",
            "HEAD~5",
            "HEAD",
            "--",
            "Cloud",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let diff = String::from_utf8(out.stdout).unwrap();
    let root = top.to_string_lossy().to_string();
    // TLS-249 (owner, 2026-12-06): one call per computation. The diff's human
    // answer is rendered from its JSON answer (`--from-json`), not computed a
    // second time; the two calls run at once.
    let diff_args = [
        "--diff",
        "-",
        "--diff-root",
        root.as_str(),
        "--format",
        "json",
    ];
    let ((text, err, code), routine) = std::thread::scope(|s| {
        let v = s.spawn(|| impact(&ws, &diff_args, Some(&diff)));
        let routine =
            s.spawn(|| json(&ws, &["--routine", "CDO Telemetry::UpdateLastUpload"], None));
        (crate::joined(v), crate::joined(routine))
    });
    assert_eq!(code, 0, "{err}");
    let v: Value = serde_json::from_str(&text).expect("al-sem.impact JSON");
    let dir = tempfile::tempdir().unwrap();
    let saved = keep_answer(dir.path(), "diff.json", &text);
    let i = &v["input"];
    // ⟨TLS-470⟩ No failure below prints a number of the workspace: test logs get copied.
    let count = |v: &Value| v.as_u64().expect("a count") as usize;
    assert!(
        i["accounting"]["totals"]["total"] == i["accounting"]["changedLines"],
        "the buckets do not sum to the changed lines"
    );
    for f in i["accounting"]["files"].as_array().unwrap() {
        assert!(
            f["buckets"]["total"].as_u64().unwrap()
                == f["added"].as_u64().unwrap() + f["removed"].as_u64().unwrap(),
            "a file's buckets do not sum to its lines"
        );
    }
    let named: std::collections::BTreeSet<(String, i64, i64)> = i["hunksOutsideRoutines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["file"].as_str().unwrap().to_string(),
                h["startLine"].as_i64().unwrap(),
                h["endLine"].as_i64().unwrap(),
            )
        })
        .collect();
    let digest: Vec<&Value> = i["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "hunk-outside-routines")
        .collect();
    for d in &digest {
        let k = (
            d["file"].as_str().unwrap().to_string(),
            d["startLine"].as_i64().unwrap(),
            d["endLine"].as_i64().unwrap(),
        );
        assert!(named.contains(&k), "a hunk digest reports is not named");
    }
    assert!(
        i["mismatches"].as_array().unwrap().is_empty(),
        "diff and working tree differ"
    );
    let (human, err, code) = from_json(&saved);
    let folded = assert_cdo_diff_human(&human, &err, code);

    let r = &routine["roots"][0];
    crate::cdo_goldens::check_counts(
        &ws,
        &[
            ("impact diff: routines", count(&i["rootsResolved"])),
            (
                "impact diff: changed lines",
                count(&i["accounting"]["changedLines"]),
            ),
            ("impact diff: hunks outside routines", digest.len()),
            ("impact diff: folded routines", folded),
            ("impact routine: local tests", count(&r["tests"]["local"])),
        ],
    );
    // `assert!`, not `assert_eq!`: the message prints no row of the private case file.
    assert!(
        r["up"]["callers"]["first"][0]["display"] == first_caller[0][0].expose(),
        "first-caller, row 1: another caller is first"
    );
    assert_eq!(r["tests"]["status"], "reached");
    assert_eq!(r["tests"]["nearest"]["hops"], 1);
    let names: Vec<&str> = routine["tests"]["runFirst"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["codeunit"].as_str().unwrap())
        .collect();
    // The pinned count of local tests, all of one codeunit.
    assert!(
        names.len() == count(&r["tests"]["local"]),
        "the tests to run first are not as many as the local ones"
    );
    assert!(
        names.iter().all(|n| *n == names[0]),
        "the tests to run first are not the local ones"
    );
}

/// Round 2 G7 (spec §3.1, goldens only): impact's effects line names the
/// table a changed routine writes, with its operation, site and the fields
/// the routine assigns, and the company context of the write
/// (`tests/fixtures/impact-evidence`: `Configure` modifies "IE Setup" after
/// a `ChangeCompany` in a routine it calls).
#[test]
fn impact_names_the_tables_fields_and_company() {
    let t = tempfile::tempdir().unwrap();
    copy_dir(
        &repo_root().join("tests/fixtures/impact-evidence"),
        t.path(),
    );
    std::fs::create_dir(t.path().join(".git")).unwrap();
    let ws = t.path().join("ws");
    let (human, err, code) = impact(
        &ws,
        &[
            "--routine",
            "IE Mgt::Configure",
            "--no-tests",
            "--single-app",
        ],
        None,
    );
    assert_eq!(code, 0, "{human}{err}");
    golden("evidence.human.txt", &human, t.path());
}

/// ENG-128: a publisher counts when ANY of its event-dispatch sites reaches the cone, not only
/// when the walk first arrives at its state over one. In the graph the publisher is the event
/// declaration (its `eventFlow` sites go to its subscribers). `R` subscribes to `OnFirst`, which
/// `Q` raises, so `Q`'s state has crossed an event. `OnSecond` both dispatches to its
/// subscriber `Q` and, in its body, calls `Q`: from `Q`'s state the call and the dispatch build
/// the SAME state of `OnSecond`, and the walk keeps whichever it meets first. `OnSecond` is a
/// publisher either way: `eventPublishers` holds `OnFirst` and `OnSecond`.
///
/// The shape needs a publisher with a body, which the AL compiler refuses (AL0286 "The event
/// can't contain code", AL0287, measured with al-tool 18.0.41 on BC 28.4 symbols), and none
/// was found in real code (`alsem graph`). The engine reads
/// source that need not compile (a workspace mid-edit), so the rule holds there too.
/// DISCRIMINATION: counting publishers only on the first arrival (the pre-ENG-128 rule) leaves
/// `OnSecond` out when the call is met first.
#[test]
fn a_publisher_counts_whichever_arrival_reaches_its_state_first() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("App");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::create_dir(t.path().join(".git")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"12812812-0000-4000-8000-000000000128","name":"Pub Arrivals","publisher":"al-sem tests","version":"1.0.0.0","runtime":"17.0","idRanges":[{"from":50900,"to":50910}]}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("src/pub.al"),
        r#"codeunit 50900 "PA Root"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PA Mid", 'OnFirst', '', false, false)]
    local procedure R()
    begin
    end;
}

codeunit 50901 "PA Mid"
{
    // Q: raises OnFirst (so R's cone crosses an event), and subscribes to OnSecond.
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"PA Top", 'OnSecond', '', false, false)]
    procedure Q()
    begin
        OnFirst();
    end;

    [IntegrationEvent(false, false)]
    procedure OnFirst()
    begin
    end;
}

codeunit 50902 "PA Top"
{
    // A publisher with a body (AL refuses it; the engine reads it): it calls its own
    // subscriber Q, so one node has a call AND a dispatch into Q.
    [IntegrationEvent(false, false)]
    procedure OnSecond()
    var
        Mid: Codeunit "PA Mid";
    begin
        Mid.Q();
    end;
}
"#,
    )
    .unwrap();
    let doc = json(&ws, &["--routine", "PA Root::R", "--no-tests"], None);
    let p = &doc["roots"][0]["up"]["eventPublishers"];
    let names: Vec<String> = p["first"]
        .as_array()
        .unwrap_or_else(|| panic!("eventPublishers.first: {p:#}"))
        .iter()
        .map(|f| f["display"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        names.iter().any(|n| n.contains("OnFirst")),
        "precondition: OnFirst, which raises into R, is a publisher: {p:#}"
    );
    assert!(
        names.iter().any(|n| n.contains("OnSecond")),
        "OnSecond dispatches into the cone, whichever arrival the walk met first: {p:#}"
    );
    assert_eq!(p["count"], 2, "OnFirst and OnSecond: {p:#}");
}
