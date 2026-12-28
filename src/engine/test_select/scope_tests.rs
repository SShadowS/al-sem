//! Scope discovery (agent-tasks C-3).

use super::*;

/// An `app.json` with `id`, `name` and the dependency ids given.
fn app(dir: &Path, id: &str, name: &str, deps: &[&str]) {
    std::fs::create_dir_all(dir).unwrap();
    let deps: Vec<serde_json::Value> = deps
        .iter()
        .map(|d| serde_json::json!({"id": d, "name": "x", "publisher": "p", "version": "1.0.0.0"}))
        .collect();
    std::fs::write(
        dir.join("app.json"),
        serde_json::json!({"id": id, "name": name, "publisher": "p", "version": "1.0.0.0",
                           "dependencies": deps})
        .to_string(),
    )
    .unwrap();
}

fn al(dir: &Path, file: &str, text: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
}

const PROD: &str = "11111111-1111-1111-1111-111111111111";
const TEST_CU: &str = "codeunit 50100 \"My Tests\"\n{\n    Subtype = Test;\n\n    [Test]\n    procedure T()\n    begin\n    end;\n}\n";

/// A repository: the production app, a test app, a dependent with no source,
/// a dependent with no test codeunit, an unrelated app with a test codeunit.
fn repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir(r.join(".git")).unwrap();
    app(&r.join("App"), PROD, "Prod", &[]);
    al(
        &r.join("App/src"),
        "A.Codeunit.al",
        "codeunit 50000 A { }\n",
    );
    app(
        &r.join("Test"),
        "22222222-2222-2222-2222-222222222222",
        "Prod Tests",
        &[PROD],
    );
    al(&r.join("Test/src"), "T.Codeunit.al", TEST_CU);
    app(
        &r.join("TestExtra"),
        "33333333-3333-3333-3333-333333333333",
        "Prod Tests Extra",
        &[PROD],
    );
    app(
        &r.join("AddOnA"),
        "44444444-4444-4444-4444-444444444444",
        "Prod Add-on A",
        &[PROD],
    );
    al(
        &r.join("AddOnA/src"),
        "R.Codeunit.al",
        "codeunit 50200 R\n{\n    Subtype = TestRunner;\n}\n",
    );
    app(
        &r.join("Other"),
        "55555555-5555-5555-5555-555555555555",
        "Other",
        &[],
    );
    al(&r.join("Other/src"), "T.Codeunit.al", TEST_CU);
    t
}

/// C-3: the sibling with a test codeunit is found; one with no `.al` is
/// `no-source`; a dependent whose only codeunit is a TestRunner is
/// `no-test-codeunit`; an app without the dependency is not listed.
///
/// DISCRIMINATION (2026-11-05): dropping the dependency check (`depends_on`
/// returning `true`) lists `Other` as a test app; reading `Subtype =
/// TestRunner` as a test codeunit lists `AddOnA`.
#[test]
fn discovery_finds_dependents_with_test_codeunits_and_lists_the_skips() {
    let t = repo();
    let s = discover(&t.path().join("App"), &ScopeRequest::default());
    assert_eq!(s.origin, Origin::Auto);
    assert!(s.complete, "{:?}", s.incomplete);
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Prod Tests"]);
    assert_eq!(s.apps[0].test_codeunits, 1);
    assert_eq!(s.apps[0].test_attribute_lines, 1);
    let skipped: Vec<(&str, &str)> = s
        .skipped
        .iter()
        .map(|k| (k.name.as_str(), k.reason.as_str()))
        .collect();
    assert_eq!(
        skipped,
        [
            ("Prod Add-on A", "no-test-codeunit"),
            ("Prod Tests Extra", "no-source")
        ]
    );
    assert_eq!(
        s.searched, 4,
        "Test, TestExtra, AddOnA, Other (the workspace's own excluded)"
    );
    assert_eq!(s.search_root.as_ref().map(|r| r.1), Some(true));
}

/// C-3: `testApps: []` in `.al-sem.json` turns discovery off; a configured
/// list is used as given; the call's list wins over the configuration.
#[test]
fn configured_and_called_test_apps_replace_discovery() {
    let t = repo();
    let ws = t.path().join("App");
    std::fs::write(ws.join(".al-sem.json"), r#"{"testApps": []}"#).unwrap();
    let s = discover(&ws, &ScopeRequest::default());
    assert_eq!(s.origin, Origin::Off);
    assert!(s.apps.is_empty());
    assert!(s.sibling_summary().contains("turned off"));
    std::fs::write(
        ws.join(".al-sem.json"),
        r#"{"testApps": ["../Test", "../Other"]}"#,
    )
    .unwrap();
    let s = discover(&ws, &ScopeRequest::default());
    assert_eq!(s.origin, Origin::Configured);
    assert_eq!(s.apps.len(), 1);
    assert_eq!(s.skipped[0].reason, SkipReason::NotADependent);
    let s = discover(
        &ws,
        &ScopeRequest {
            test_apps: Some(vec![t.path().join("TestExtra")]),
        },
    );
    assert_eq!(s.origin, Origin::Call);
    assert_eq!(s.skipped[0].reason, SkipReason::NoSource);
}

/// C-3: a cap that fires is "discovery incomplete", never "no app depends on
/// this one".
///
/// DISCRIMINATION (2026-11-05): leaving `complete` true when the cap fires
/// (an empty `cap`) fails the `complete` assertion and the summary prints
/// "no app under the git top level depends on this one".
#[test]
fn the_app_json_cap_makes_discovery_incomplete() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir(r.join(".git")).unwrap();
    app(&r.join("App"), PROD, "Prod", &[]);
    for i in 0..(MAX_APP_JSON + 3) {
        app(
            &r.join(format!("n{i:03}")),
            &format!("{i:08}-0000-0000-0000-000000000000"),
            "n",
            &[],
        );
    }
    let s = discover(&r.join("App"), &ScopeRequest::default());
    assert!(!s.complete);
    assert_eq!(s.searched, MAX_APP_JSON);
    assert!(
        s.sibling_summary().contains("incomplete"),
        "{}",
        s.sibling_summary()
    );
    assert!(!s.sibling_summary().contains("depends on this one"));
}

/// A project-collection marker (`.al-sem-projects`) bounds the search to the
/// project that holds the workspace, nearer than the git top level: with a
/// corpus of more than [`MAX_APP_JSON`] other apps beside it (which caps the
/// search from the git top level), the fixture's own test app is found, the
/// sibling fixture's dependent test app is not, and the search is complete.
/// A workspace that is the project itself searches nothing and says
/// "under the project folder".
///
/// DISCRIMINATION (2026-11-05): ignoring the marker in `search_root` (only
/// `.git` counts) fails at `complete` ("the cap of 64 app.json files was
/// reached before the search ended", searched from the git top level);
/// restored, passes.
#[test]
fn a_projects_marker_bounds_the_search_to_the_project() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir(r.join(".git")).unwrap();
    let corpus = r.join("corpus");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::write(corpus.join(PROJECTS_MARKER), "").unwrap();
    // Fixture A: a production app and its test app, side by side.
    app(&corpus.join("a/App"), PROD, "Prod", &[]);
    app(
        &corpus.join("a/Test"),
        "22222222-2222-2222-2222-222222222222",
        "Fixture A Tests",
        &[PROD],
    );
    al(&corpus.join("a/Test/src"), "T.Codeunit.al", TEST_CU);
    // Fixture B: another test app of the same production id.
    app(
        &corpus.join("b/Test"),
        "33333333-3333-3333-3333-333333333333",
        "Fixture B Tests",
        &[PROD],
    );
    al(&corpus.join("b/Test/src"), "T.Codeunit.al", TEST_CU);
    // Enough other fixtures to cap a search from the git top level.
    for i in 0..(MAX_APP_JSON + 3) {
        app(
            &corpus.join(format!("n{i:03}")),
            &format!("{i:08}-0000-0000-0000-000000000000"),
            "n",
            &[],
        );
    }
    let s = discover(&corpus.join("a/App"), &ScopeRequest::default());
    assert!(s.complete, "{:?}", s.incomplete);
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Fixture A Tests"]);
    assert_eq!(s.searched, 1, "only fixture a's Test");
    let root = s.search_root.clone().expect("a search root");
    assert_eq!(root, (corpus.join("a"), false));

    // The workspace is the project itself: nothing else to search.
    app(&corpus.join("solo"), PROD, "Solo", &[]);
    let s = discover(&corpus.join("solo"), &ScopeRequest::default());
    assert!(s.complete, "{:?}", s.incomplete);
    assert_eq!(s.searched, 0);
    assert_eq!(
        s.sibling_summary(),
        "no app under the project folder (its parent holds .al-sem-projects) depends on this one \
         with a test codeunit (searched 0 app.json files)"
    );
}

/// Engine limits wave 0 (B8): a workspace that sits in a repository beside a
/// project collection (a folder holding `.al-sem-projects`) and a nested
/// repository (a folder holding its own `.git`), each with more than
/// [`MAX_APP_JSON`] unrelated `app.json` files, is searched from the git top
/// level without entering either: the search completes, finds the sibling
/// test app, and finds a test app that is a repository of its own (its
/// `app.json` is read before the nested-repository check). The precondition
/// is stated: the workspace is under neither folder, so `search_root` is the
/// git top level and only the walk can keep out of them.
///
/// DISCRIMINATION (2026-11-09): `other_project` without its `.git` arm
/// fails at `complete` ("the cap of 64 app.json files was reached ...",
/// searched 64 from `vendor/clone`); without its marker arm fails the same
/// way from `corpus`; restored, passes.
#[test]
fn the_walk_does_not_enter_other_projects() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir(r.join(".git")).unwrap();
    app(&r.join("work/App"), PROD, "Prod", &[]);
    app(
        &r.join("work/Test"),
        "22222222-2222-2222-2222-222222222222",
        "Prod Tests",
        &[PROD],
    );
    al(&r.join("work/Test/src"), "T.Codeunit.al", TEST_CU);
    // A test app that is a repository of its own (a submodule, a clone).
    app(
        &r.join("TestRepo"),
        "33333333-3333-3333-3333-333333333333",
        "Prod Tests Repo",
        &[PROD],
    );
    std::fs::write(r.join("TestRepo/.git"), "gitdir: elsewhere\n").unwrap();
    al(&r.join("TestRepo/src"), "T.Codeunit.al", TEST_CU);
    // A project collection and a nested repository, each over the cap, each
    // holding a dependent test app that must not be found.
    let corpus = r.join("corpus");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::write(corpus.join(PROJECTS_MARKER), "").unwrap();
    let clone = r.join("vendor/clone");
    std::fs::create_dir_all(clone.join(".git")).unwrap();
    for base in [&corpus, &clone] {
        app(
            &base.join("dep"),
            "44444444-4444-4444-4444-444444444444",
            "Unrelated Tests",
            &[PROD],
        );
        al(&base.join("dep/src"), "T.Codeunit.al", TEST_CU);
        for i in 0..(MAX_APP_JSON + 3) {
            app(
                &base.join(format!("n{i:03}")),
                &format!("{i:08}-0000-0000-0000-000000000000"),
                "n",
                &[],
            );
        }
    }
    let s = discover(&r.join("work/App"), &ScopeRequest::default());
    assert_eq!(
        s.search_root.as_ref(),
        Some(&(r.to_path_buf(), true)),
        "precondition: searched from the git top level"
    );
    assert!(s.complete, "{:?}", s.incomplete);
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Prod Tests Repo", "Prod Tests"]);
    assert_eq!(s.searched, 2, "TestRepo and work/Test only");
}

/// A REAL repository (`git init`): `check-ignore` needs one.
fn git_repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ok = crate::git_env::git_command()
        .arg("-C")
        .arg(t.path())
        .args(["init", "-q"])
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "git init failed");
    t
}

/// A dependent test app at `dir`, named `name`.
fn test_app(dir: &Path, id: &str, name: &str) {
    app(dir, id, name, &[PROD]);
    al(&dir.join("src"), "T.Codeunit.al", TEST_CU);
}

/// Engine limits B8 (TLS-48): auto-discovery does not enter a folder the
/// repository's `.gitignore` ignores (a directory pattern, a bare name), and
/// a folder that holds the workspace is entered even when ignored, with its
/// workspace's siblings found.
///
/// DISCRIMINATION (2026-11-13): `walk` without the `retain` on `ignored`
/// fails at the first `names` ("Copy Tests" and "Out Tests" found); passing
/// `honor_ignore = true` to every child fails at the second (no "Scratch
/// Tests"); restored, passes. TLS-49: not counting the skipped folders
/// (`scope.ignored += 0 * …`) fails at `ignored` (0, not 2); restored, passes.
#[test]
fn discovery_skips_folders_git_ignores() {
    let t = git_repo();
    let r = t.path();
    std::fs::write(r.join(".gitignore"), "build/\nOut\nscratch/\n").unwrap();
    app(&r.join("App"), PROD, "Prod", &[]);
    test_app(
        &r.join("Test"),
        "22222222-2222-2222-2222-222222222222",
        "Prod Tests",
    );
    test_app(
        &r.join("build/Copy"),
        "33333333-3333-3333-3333-333333333333",
        "Copy Tests",
    );
    test_app(
        &r.join("Out"),
        "44444444-4444-4444-4444-444444444444",
        "Out Tests",
    );
    let s = discover(&r.join("App"), &ScopeRequest::default());
    assert!(s.complete, "{:?}", s.incomplete);
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Prod Tests"]);
    assert_eq!(s.searched, 1, "Test only");
    assert_eq!(s.ignored, 2, "build and Out (TLS-49)");

    // TLS-49 (a): with no test app found, the answer names the folders it
    // skipped, so "none exists" reads apart from "yours is ignored".
    let t2 = git_repo();
    let r2 = t2.path();
    std::fs::write(r2.join(".gitignore"), "build/\n").unwrap();
    app(&r2.join("App"), PROD, "Prod", &[]);
    test_app(
        &r2.join("build/Copy"),
        "66666666-6666-6666-6666-666666666666",
        "Copy Tests",
    );
    let s2 = discover(&r2.join("App"), &ScopeRequest::default());
    assert!(s2.apps.is_empty());
    assert!(
        s2.sibling_summary()
            .ends_with("(searched 0 app.json files; 1 folder git ignores was not searched)"),
        "{}",
        s2.sibling_summary()
    );

    // A workspace in an ignored folder still finds its sibling there.
    app(&r.join("scratch/App"), PROD, "Prod", &[]);
    test_app(
        &r.join("scratch/Tests"),
        "55555555-5555-5555-5555-555555555555",
        "Scratch Tests",
    );
    let s = discover(&r.join("scratch/App"), &ScopeRequest::default());
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Prod Tests", "Scratch Tests"]);
}

/// TLS-48 review r1: a search root inside an ignored folder (here a marked
/// project folder under an ignored `mark/`) still finds its siblings (git
/// reports all of the root ignored), and an ignored sibling that is a
/// repository of its own (a nested clone) is still read as an app.
///
/// DISCRIMINATION (2026-11-13): starting the walk with `honor_ignore = true`
/// fails at the first `names` (empty); dropping the `.git` arm of the
/// `retain` fails at the second (no "Clone Tests"); restored, passes.
#[test]
fn an_ignored_root_and_an_ignored_clone_are_still_searched() {
    let t = git_repo();
    let r = t.path();
    std::fs::write(r.join(".gitignore"), "mark/\nclone/\n").unwrap();
    std::fs::create_dir_all(r.join("mark")).unwrap();
    std::fs::write(r.join("mark").join(PROJECTS_MARKER), "").unwrap();
    app(&r.join("mark/p1/App"), PROD, "Prod", &[]);
    test_app(
        &r.join("mark/p1/T"),
        "22222222-2222-2222-2222-222222222222",
        "Marked Tests",
    );
    let s = discover(&r.join("mark/p1/App"), &ScopeRequest::default());
    assert!(s.complete, "{:?}", s.incomplete);
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Marked Tests"]);

    app(&r.join("App"), PROD, "Prod", &[]);
    test_app(
        &r.join("clone"),
        "33333333-3333-3333-3333-333333333333",
        "Clone Tests",
    );
    let ok = crate::git_env::git_command()
        .arg("-C")
        .arg(r.join("clone"))
        .args(["init", "-q"])
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "git init clone failed");
    let s = discover(&r.join("App"), &ScopeRequest::default());
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Clone Tests"]);
}

/// TLS-48 review sol r1: git's answer is matched by raw name bytes. An
/// ignored folder whose name is not UTF-8 (`tests-\xff`) must not be confused
/// with a sibling whose name holds U+FFFD (`tests-\u{FFFD}`, what a lossy
/// decode of the first gives), so the real test app there is found.
///
/// DISCRIMINATION (2026-11-13): decoding git's output with
/// `String::from_utf8_lossy` (the old code) finds "Ignored Tests" instead of
/// "Real Tests"; restored, passes. Linux only: macOS (APFS) refuses a
/// non-UTF-8 folder name.
#[cfg(target_os = "linux")]
#[test]
fn an_ignored_non_utf8_folder_is_not_its_lossy_sibling() {
    use std::os::unix::ffi::OsStrExt;
    let t = git_repo();
    let r = t.path();
    let ignored = r.join(std::ffi::OsStr::from_bytes(b"tests-\xff"));
    std::fs::write(r.join(".gitignore"), b"tests-\xff/\n").unwrap();
    app(&r.join("App"), PROD, "Prod", &[]);
    test_app(
        &ignored,
        "77777777-7777-7777-7777-777777777777",
        "Ignored Tests",
    );
    test_app(
        &r.join("tests-\u{FFFD}"),
        "88888888-8888-8888-8888-888888888888",
        "Real Tests",
    );
    let s = discover(&r.join("App"), &ScopeRequest::default());
    assert!(s.complete, "{:?}", s.incomplete);
    let names: Vec<&str> = s.apps.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Real Tests"]);
}

/// TLS-114 (sol r1): a sibling folder named like pathspec magic
/// (`:(unknown)`) does not stop git's ignore check, so the ignored `Out/`
/// beside it is still skipped.
///
/// DISCRIMINATION (2026-11-25): `git_ignored` without the leading `./` fails
/// (git rejects the batch, "Out Tests" is found); restored, passes. The
/// ignored folder is the app itself: a first version put it at `build/Copy`
/// and stayed green under the break, because `build`'s own batch ignored
/// `Copy` one level down. Unix only: Windows forbids `:` in a name.
#[cfg(unix)]
#[test]
fn a_folder_named_like_pathspec_magic_does_not_stop_the_ignore_check() {
    let t = git_repo();
    let r = t.path();
    std::fs::write(r.join(".gitignore"), "Out/\n").unwrap();
    std::fs::create_dir_all(r.join(":(unknown)")).unwrap();
    app(&r.join("App"), PROD, "Prod", &[]);
    test_app(
        &r.join("Out"),
        "33333333-3333-3333-3333-333333333333",
        "Out Tests",
    );
    let s = discover(&r.join("App"), &ScopeRequest::default());
    assert!(s.apps.is_empty(), "{:?}", s.apps);
    assert_eq!(s.ignored, 1, "Out");
}

/// TLS-57: the scan cache (a resident engine asking again) sees a rewrite
/// that keeps a test file's length and mtime: its stamp's ctime moved, so
/// the file is scanned again and the `[Test]` count follows the new text.
///
/// DISCRIMINATION (2026-11-14): the cache key's stamps without ctime
/// (`FileStamp::at(..).map(FileStamp::without_ctime)` in `scan`) fails "the
/// rewrite is scanned" (the cached count 1 is served).
#[cfg(unix)]
#[test]
fn the_scan_cache_sees_a_rewrite_that_keeps_size_and_mtime() {
    use std::os::unix::fs::MetadataExt;
    let t = repo();
    let ws = t.path().join("App");
    let lines = |s: &Scope| {
        s.apps
            .iter()
            .find(|a| a.name == "Prod Tests")
            .map(|a| a.test_attribute_lines)
    };
    let first = discover(&ws, &ScopeRequest::default());
    assert_eq!(lines(&first), Some(1), "precondition: one [Test] line");
    let file = t.path().join("Test/src/T.Codeunit.al");
    let before = std::fs::metadata(&file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.matches("[Test]").count(), 1, "precondition: edit");
    let edited = text.replace("[Test]", "[Tezt]");
    let ctime = |m: &std::fs::Metadata| (m.ctime(), m.ctime_nsec());
    let mut after = std::fs::metadata(&file).unwrap();
    for _ in 0..200 {
        std::fs::write(&file, &edited).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
        after = std::fs::metadata(&file).unwrap();
        if ctime(&after) != ctime(&before) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_ne!(ctime(&after), ctime(&before), "precondition: ctime moved");
    assert_eq!(
        (after.len(), after.modified().unwrap()),
        (before.len(), before.modified().unwrap()),
        "precondition: length and mtime kept"
    );
    let again = discover(&ws, &ScopeRequest::default());
    assert_eq!(lines(&again), Some(0), "the rewrite is scanned");
}

/// `git <args>` in `dir` for a test's own repository, asserted to succeed.
#[cfg(unix)]
fn sh(dir: &Path, args: &[&str]) {
    let ok = crate::git_env::scratch_git_command()
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "git {args:?} failed");
}

/// TLS-114: the ignore files discovery reports (TLS-109's batch claim reads
/// them) keep a path git prints exactly, CR and LF included: an absolute
/// `core.excludesFile` ending in CR or LF with an LF inside, and a relative
/// one joined to a git top level (`rev-parse --show-toplevel`) that ends in
/// the same.
///
/// DISCRIMINATION (2026-11-23): `git_value` also popping trailing CRs (the
/// old rule) for the `config` call only fails at "absolute" (`…/ig\nn`); for
/// the `--show-toplevel` call only, at "relative" (`…/repo/myignore\r`);
/// popping every trailing LF (not just one) fails at "relative" for
/// `repo\n`; restored, passes.
#[cfg(unix)]
#[test]
fn ignore_files_keep_a_git_path_ending_in_cr_or_lf() {
    for end in ["\r", "\n"] {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join(format!("repo{end}"));
        std::fs::create_dir(&r).unwrap();
        sh(&r, &["init", "-q"]);
        app(&r.join("App"), PROD, "Prod", &[]);
        let abs = t.path().join(format!("ig\nn{end}"));
        sh(&r, &["config", "core.excludesFile", abs.to_str().unwrap()]);
        let s = discover(&r.join("App"), &ScopeRequest::default());
        assert!(
            s.ignore_files.contains(&abs),
            "absolute: {:?}",
            s.ignore_files
        );

        let name = format!("myignore{end}");
        sh(&r, &["config", "core.excludesFile", &name]);
        let s = discover(&r.join("App"), &ScopeRequest::default());
        let rel = r.join(&name);
        assert!(
            s.ignore_files.contains(&rel),
            "relative: {:?}",
            s.ignore_files
        );
    }
}

/// TLS-114: a worktree's `info/exclude` sits in the repository's common git
/// folder (`rev-parse --git-common-dir`), here a bare clone whose name ends
/// in CR or LF; discovery names that file exactly.
///
/// DISCRIMINATION (2026-11-23): `git_value` also popping trailing CRs for
/// the `--git-common-dir` call only fails (`…/b/info/exclude`); popping every
/// trailing LF fails for `b\n`; restored, passes.
#[cfg(unix)]
#[test]
fn a_common_git_dir_ending_in_cr_or_lf_is_read_exactly() {
    for end in ["\r", "\n"] {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        std::fs::create_dir(&src).unwrap();
        sh(&src, &["init", "-q"]);
        sh(&src, &["commit", "-q", "--allow-empty", "-m", "A"]);
        let bare = t.path().join(format!("b{end}"));
        sh(
            t.path(),
            &["clone", "-q", "--bare", "src", bare.to_str().unwrap()],
        );
        let wt = t.path().join("wt");
        sh(&bare, &["worktree", "add", "-q", wt.to_str().unwrap()]);
        app(&wt.join("App"), PROD, "Prod", &[]);
        let s = discover(&wt.join("App"), &ScopeRequest::default());
        let exclude = bare.join("info").join("exclude");
        assert!(s.ignore_files.contains(&exclude), "{:?}", s.ignore_files);
    }
}

/// ENG-256: a named test app inside the workspace is skipped, said so: its
/// files are already the workspace app's (alc compiles them into it), and
/// taking it as a test app too counted each of its tests twice (master
/// ead714384: "2 selected test procedures" for one `[Test]`).
///
/// DISCRIMINATION P4 (2026-12-01): break: the inside check never holds:
/// fails (the nested folder is taken as test app "Prod Tests"); reverted,
/// passes.
#[test]
fn a_named_test_app_inside_the_workspace_is_skipped() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("App");
    app(&ws, PROD, "Prod", &[]);
    app(
        &ws.join("Test"),
        "22222222-2222-2222-2222-222222222222",
        "Prod Tests",
        &[PROD],
    );
    al(&ws.join("Test"), "T.al", TEST_CU);
    let s = discover(
        &ws,
        &ScopeRequest {
            test_apps: Some(vec![ws.join("Test")]),
        },
    );
    assert!(s.apps.is_empty(), "{:?}", s.apps);
    assert_eq!(s.skipped.len(), 1);
    assert_eq!(s.skipped[0].reason, SkipReason::InsideWorkspace);
}

/// ENG-256 (Fable r1 F8): a test app linked into the workspace (`App/Test`
/// a link to `../Test`) is inside it too: the walk follows the link, so its
/// files are the workspace's; and a sibling named as `<ws>/../Test` is not.
#[cfg(unix)]
#[test]
fn a_test_app_linked_into_the_workspace_is_inside_and_a_sibling_is_not() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("App");
    app(&ws, PROD, "Prod", &[]);
    let real = t.path().join("Test");
    app(
        &real,
        "22222222-2222-2222-2222-222222222222",
        "Prod Tests",
        &[PROD],
    );
    al(&real, "T.al", TEST_CU);
    std::os::unix::fs::symlink(&real, ws.join("Test")).unwrap();
    let linked = discover(
        &ws,
        &ScopeRequest {
            test_apps: Some(vec![ws.join("Test")]),
        },
    );
    assert!(linked.apps.is_empty(), "{:?}", linked.apps);
    assert_eq!(linked.skipped[0].reason, SkipReason::InsideWorkspace);
    let sibling = discover(
        &ws,
        &ScopeRequest {
            test_apps: Some(vec![ws.join("..").join("Test")]),
        },
    );
    assert_eq!(sibling.apps.len(), 1, "{:?}", sibling.skipped);
}
