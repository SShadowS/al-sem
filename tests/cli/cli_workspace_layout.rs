//! ENG-256: the workspace layout rules, on the shipped `alsem` binary.
//!
//! 1. A folder holding several app folders and no `app.json` of its own: every
//!    command refuses with the one shared message (naming the app folders
//!    found and how to pick one) and a non-zero exit; `analyze` exits 2, never
//!    "no findings" with 0. Before (master ead714384, probed 2026-12-01):
//!    "<cmd>: could not compute modelInstanceId" (exit 1), graph "snapshot
//!    build failed: read <parent>/app.json", analyze exit 0 with no findings.
//! 2. A root app holding a nested `app.json` folder: alc 18.0.41 compiles the
//!    nested folder's `.al` files into the root app (probed: the root project
//!    resolves a codeunit defined only there, rejects a duplicate id there,
//!    and packs the file into the root `.app`). Every command follows alc:
//!    the model holds the nested files as the root app's, and a note names the
//!    nested folders in place of the old "multi-app ... unsupported" error.
//!    Before: prove answered `unknown` (the call into the nested codeunit was
//!    unresolved in the model) and analyze/fingerprint/events/policy printed
//!    the multi-app error.
//!
//! The workspaces are written into temp folders (a committed parent or nested
//! layout would join the fixture sweeps).

use std::path::Path;
use std::process::{Command, Output};

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn app_json(id: &str, name: &str, deps: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"{name}","publisher":"P","version":"1.0.0.0","idRanges":[{{"from":50100,"to":50299}}],"runtime":"14.0","dependencies":[{deps}]}}"#
    )
}

/// `App` and `Test` (depending on `App`) side by side, no root `app.json`.
fn parent_ws() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "App/app.json",
        &app_json("25600000-0000-4000-8000-000000000001", "PApp", ""),
    );
    write(
        d.path(),
        "App/src/A.Codeunit.al",
        "codeunit 50100 \"PA\"\n{\n    procedure DoIt()\n    begin\n        Error('boom');\n    end;\n}\n",
    );
    write(
        d.path(),
        "Test/app.json",
        &app_json(
            "25600000-0000-4000-8000-000000000002",
            "PTest",
            r#"{"id":"25600000-0000-4000-8000-000000000001","name":"PApp","publisher":"P","version":"1.0.0.0"}"#,
        ),
    );
    write(
        d.path(),
        "Test/src/T.Codeunit.al",
        "codeunit 50200 \"PT\"\n{\n    Subtype = Test;\n\n    [Test]\n    procedure TestIt()\n    var\n        A: Codeunit \"PA\";\n    begin\n        A.DoIt();\n    end;\n}\n",
    );
    d
}

/// The alc probe: a root app whose `A.DoIt` calls `B.Foo`, defined only in
/// the nested `Test/` app folder, which raises an error.
fn nested_ws() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "app.json",
        &app_json("25600000-0000-4000-8000-000000000011", "Root", ""),
    );
    write(
        d.path(),
        "src/A.Codeunit.al",
        "codeunit 50100 \"A\"\n{\n    procedure DoIt()\n    var\n        B: Codeunit \"B\";\n    begin\n        B.Foo();\n    end;\n}\n",
    );
    write(
        d.path(),
        "Test/app.json",
        &app_json(
            "25600000-0000-4000-8000-000000000012",
            "RootTest",
            r#"{"id":"25600000-0000-4000-8000-000000000011","name":"Root","publisher":"P","version":"1.0.0.0"}"#,
        ),
    );
    write(
        d.path(),
        "Test/B.Codeunit.al",
        "codeunit 50101 \"B\"\n{\n    procedure Foo()\n    begin\n        Error('nested');\n    end;\n}\n",
    );
    d
}

fn alsem(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("ALSEM_IR_CACHE", "off")
        .env_remove("CDO_WS")
        .output()
        .expect("run alsem")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Every command a workspace path reaches, with the arguments the parent
/// fixture needs.
fn commands(ws: &str) -> Vec<(&'static str, Vec<String>)> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    vec![
        ("analyze", s(&["analyze", ws])),
        ("analyze json", s(&["analyze", ws, "--format", "json"])),
        ("prove", s(&["prove", ws, "PA.DoIt", "throws-error"])),
        ("explain", s(&["explain", ws, "--routine", "PA.DoIt"])),
        ("digest", s(&["digest", ws, "--routine", "PA.DoIt"])),
        (
            "query effects",
            s(&["query", "effects", ws, "--routine", "PA.DoIt"]),
        ),
        (
            "query touches",
            s(&["query", "touches", ws, "--table", "Customer"]),
        ),
        ("events fanout", s(&["events", "fanout", ws])),
        (
            "events table",
            s(&["events", "table", ws, "--table", "Customer"]),
        ),
        ("fingerprint", s(&["fingerprint", ws])),
        ("diff", s(&["diff", ws, ws])),
        ("tests", s(&["tests", ws, "--routine", "PA.DoIt"])),
        ("policy check", s(&["policy", "check", ws])),
        ("graph", s(&["graph", ws])),
        ("impact", s(&["impact", ws, "--routine", "PA.DoIt"])),
    ]
}

/// ENG-256 (1): every command on a parent folder refuses with the shared
/// message and a non-zero exit; analyze exits 2.
///
/// DISCRIMINATION P1 (2026-12-01): break: `workspace_layout_error` returns
/// `None`: fails (analyze "program engine build failed: snapshot build
/// failed: read <folder>/app.json", prove "the cross-app model could not be
/// built", …); reverted, passes.
#[test]
fn every_command_refuses_a_parent_folder_with_the_shared_message() {
    let d = parent_ws();
    let ws = d.path().to_str().unwrap();
    let mut bad = Vec::new();
    for (name, args) in commands(ws) {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let o = alsem(&args);
        let t = text(&o);
        let code = o.status.code();
        let ok = code.is_some_and(|c| c != 0)
            && (!name.starts_with("analyze") || code == Some(2))
            && t.contains("holds no readable app.json of its own")
            && t.contains("2 app folders below it: App, Test")
            && t.contains("run it on one of them")
            && !t.contains("modelInstanceId")
            && !t.contains("snapshot build failed");
        if !ok {
            bad.push(format!("{name}: exit {code:?}: {t}"));
        }
    }
    assert!(
        bad.is_empty(),
        "commands without the shared refusal:\n{}",
        bad.join("\n---\n")
    );
}

/// ENG-256 (1): a root `app.json` without an `id` names that cause.
#[test]
fn a_root_app_json_without_an_id_is_named() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "app.json",
        r#"{"name":"NoId","publisher":"P","version":"1.0.0.0"}"#,
    );
    write(d.path(), "A.Codeunit.al", "codeunit 50100 \"A\"\n{\n}\n");
    let ws = d.path().to_str().unwrap();
    let o = alsem(&["prove", ws, "A.X", "throws-error"]);
    let t = text(&o);
    assert!(o.status.code().is_some_and(|c| c != 0), "{t}");
    assert!(t.contains("has no string `id`"), "{t}");
    let a = alsem(&["analyze", ws]);
    assert_eq!(a.status.code(), Some(2), "{}", text(&a));
}

/// ENG-256 (2): the call into the nested folder's codeunit resolves, as alc
/// compiles it into the root app: prove finds the nested Error (`yes`).
/// Before: `unknown`, blocked by the unresolved call `B.Foo`.
///
/// DISCRIMINATION P2 (2026-12-01): break: `select_program_files` drops the
/// nested files again: fails (`unknown`, not `yes`); reverted, passes.
#[test]
fn a_nested_app_folders_code_is_the_root_apps() {
    let d = nested_ws();
    let ws = d.path().to_str().unwrap();
    let o = alsem(&["prove", ws, "A.DoIt", "throws-error", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!("prove json: {e}: {}", text(&o));
    });
    assert_eq!(v["payload"]["result"]["answer"], "yes", "{}", text(&o));
}

/// ENG-256 (Fable r1 F9): a nested app folder reached through a link inside
/// the workspace is named in the note too (the `.al` walk follows links, so
/// its files are analyzed; the `app.json` walk now follows them as well).
#[cfg(unix)]
#[test]
fn a_linked_nested_app_folder_is_named_in_the_note() {
    let outer = tempfile::tempdir().unwrap();
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "app.json",
        &app_json("25600000-0000-4000-8000-000000000031", "Root", ""),
    );
    write(
        d.path(),
        "src/A.Codeunit.al",
        "codeunit 50100 \"A\"\n{\n}\n",
    );
    write(
        outer.path(),
        "app.json",
        &app_json("25600000-0000-4000-8000-000000000032", "Out", ""),
    );
    write(
        outer.path(),
        "B.Codeunit.al",
        "codeunit 50101 \"B\"\n{\n}\n",
    );
    std::os::unix::fs::symlink(outer.path(), d.path().join("Linked")).unwrap();
    let a = alsem(&["analyze", d.path().to_str().unwrap(), "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&a.stdout)
        .unwrap_or_else(|e| panic!("analyze json: {e}: {}", text(&a)));
    let diags = v["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diags.iter().any(|d| d["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("nested app folder(s) Linked:"))),
        "{diags:?}"
    );
}

/// ENG-256 (2): the note names the nested folder; no command prints the old
/// multi-app error, and analyze no longer refuses.
#[test]
fn a_nested_app_folder_gets_the_note_not_the_multi_app_error() {
    let d = nested_ws();
    let ws = d.path().to_str().unwrap();
    let a = alsem(&["analyze", ws, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&a.stdout)
        .unwrap_or_else(|e| panic!("analyze json: {e}: {}", text(&a)));
    let diags = v["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diags.iter().any(|d| d["severity"] == "info"
            && d["message"]
                .as_str()
                .is_some_and(|m| m.starts_with("nested app folder(s) Test:"))),
        "{diags:?}"
    );
    assert!(a.status.code().is_some_and(|c| c != 2), "{}", text(&a));
    for args in [
        vec!["analyze", ws],
        vec!["fingerprint", ws],
        vec!["events", "fanout", ws],
        vec!["policy", "check", ws],
    ] {
        let o = alsem(&args);
        let t = text(&o);
        assert!(
            !t.contains("multi-app source workspace unsupported"),
            "{args:?}: {t}"
        );
        assert!(o.status.code().is_some_and(|c| c != 2), "{args:?}: {t}");
    }
}

/// ENG-256 (1): the engine child (MCP and the LSP's engine requests run the
/// CLI's argv in it) answers with the same refusal.
#[test]
fn the_engine_child_gives_the_same_refusal() {
    let d = parent_ws();
    let ws = d.path().to_str().unwrap();
    let o = alsem(&["engine-ask", "--", "prove", ws, "PA.DoIt", "throws-error"]);
    let t = text(&o);
    assert!(o.status.code().is_some_and(|c| c != 0), "{t}");
    assert!(t.contains("2 app folders below it: App, Test"), "{t}");
}

/// ENG-256: one (kind, id) declared in two files (a root file and a nested
/// one, now both the root app's) is an error diagnostic naming both files.
/// alc refuses it (AL0264); before, the program kept one and merged their
/// routines with no word (master ead714384: `C.Other` exported as `A.Other`).
///
/// DISCRIMINATION P3 (2026-12-01): break: the duplicate rows are not pushed:
/// fails (only the nested note is left); reverted, passes.
#[test]
fn a_duplicate_object_id_is_named_never_picked_quietly() {
    let d = nested_ws();
    write(
        d.path(),
        "Test/C.Codeunit.al",
        "codeunit 50100 \"C\"\n{\n    procedure Other()\n    begin\n    end;\n}\n",
    );
    let ws = d.path().to_str().unwrap();
    let a = alsem(&["analyze", ws, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&a.stdout)
        .unwrap_or_else(|e| panic!("analyze json: {e}: {}", text(&a)));
    let diags = v["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diags.iter().any(|d| d["severity"] == "error"
            && d["message"].as_str().is_some_and(|m| m.starts_with(
                "Codeunit 50100 is declared in 2 files (Test/C.Codeunit.al, src/A.Codeunit.al)"
            ))),
        "{diags:?}"
    );
    // analyze's exit with a DIAG error row is its usual one (0 here: no
    // finding); pinned, not assumed.
    assert_eq!(a.status.code(), Some(0), "{}", text(&a));
}

/// ENG-256 (Fable r1 F2): the R0 identity snapshot and the L2 projection hold
/// a nested app folder's objects too (alc compiles them into the root app).
/// Until ENG-256 both were EMPTY for this layout (a "multi-app" fail-closed).
///
/// DISCRIMINATION P7, P8 (2026-12-01): break: put back the `app_json_count >
/// 1` guard in `snapshot_workspace` (P7): fails at "R0" (empty); in
/// `project_workspace` (P8): fails at "L2" (empty); reverted, passes.
#[test]
fn the_r0_snapshot_and_the_l2_projection_hold_nested_objects() {
    let d = nested_ws();
    let r0 = al_sem::engine::snapshot::snapshot_workspace(d.path()).unwrap();
    let mut r0: Vec<&str> = r0.objects.iter().map(|o| o.name.as_str()).collect();
    r0.sort();
    assert_eq!(r0, ["A", "B"], "R0");
    let l2 = al_sem::program::body::l2_workspace::project_workspace(d.path()).unwrap();
    let mut l2: Vec<&str> = l2.objects.iter().map(|o| o.name.as_str()).collect();
    l2.sort();
    assert_eq!(l2, ["A", "B"], "L2");
}

/// ENG-256 (Fable r1 F7): `alsem tests` with a test app named inside the
/// workspace counts its test once, as the workspace's own. Before (master
/// ead714384): "2 selected test procedures" for one `[Test]`, and the
/// workspace's own [Test] count 0.
#[test]
fn a_test_app_inside_the_workspace_counts_its_tests_once() {
    let d = nested_ws();
    write(
        d.path(),
        "Test/T.Codeunit.al",
        "codeunit 50150 \"T\"\n{\n    Subtype = Test;\n\n    [Test]\n    procedure TestIt()\n    var\n        A: Codeunit \"A\";\n    begin\n        A.DoIt();\n    end;\n}\n",
    );
    let ws = d.path().to_str().unwrap();
    let test_app = d.path().join("Test");
    let o = alsem(&[
        "tests",
        ws,
        "--routine",
        "A.DoIt",
        "--test-app",
        test_app.to_str().unwrap(),
    ]);
    let t = text(&o);
    assert!(o.status.code().is_some_and(|c| c != 2), "{t}");
    assert!(t.contains("workspace 1 [Test] procedure;"), "{t}");
    assert!(t.contains("inside the workspace"), "{t}");
    assert!(
        t.contains("1 test in 1 codeunit") || t.contains("1 tests in 1 codeunit"),
        "{t}"
    );
    assert!(!t.contains("2 tests in 1 codeunit"), "{t}");
}

/// ENG-256 (Fable r1 F11): `aldump --snapshot-memory` on a parent folder
/// gives the shared refusal.
#[test]
fn aldump_gives_the_shared_refusal() {
    let d = parent_ws();
    let o = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .args(["--snapshot-memory", d.path().to_str().unwrap()])
        .env("ALSEM_IR_CACHE", "off")
        .output()
        .expect("run aldump");
    let t = text(&o);
    assert!(o.status.code().is_some_and(|c| c != 0), "{t}");
    assert!(
        t.contains("aldump: error: the folder holds no readable app.json of its own")
            && t.contains("2 app folders below it: App, Test"),
        "{t}"
    );
}

/// ENG-256: an object with no number is keyed by its name, as the merge keys
/// it: two `interface "IFoo"` (one spelled `ifoo`) are a duplicate, which alc
/// refuses as AL0197.
#[test]
fn a_duplicate_interface_name_is_named_too() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "app.json",
        &app_json("25600000-0000-4000-8000-000000000041", "Names", ""),
    );
    write(
        d.path(),
        "src/A.Interface.al",
        "interface \"IFoo\"\n{\n    procedure P();\n}\n",
    );
    write(
        d.path(),
        "src/B.Interface.al",
        "interface \"ifoo\"\n{\n    procedure Q();\n}\n",
    );
    let ws = d.path().to_str().unwrap();
    let a = alsem(&["analyze", ws, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&a.stdout)
        .unwrap_or_else(|e| panic!("analyze json: {e}: {}", text(&a)));
    let diags = v["diagnostics"].as_array().expect("diagnostics");
    assert!(
        diags.iter().any(|d| d["severity"] == "error"
            && d["message"].as_str().is_some_and(|m| m.starts_with(
                "Interface \"IFoo\" is declared in 2 files (src/A.Interface.al, \
                 src/B.Interface.al): alc refuses this (AL0197)"
            ))),
        "{diags:?}"
    );
}

/// ENG-256 (Fable r1 F1): one (kind, id) declared in both arms of an `#if`
/// is no duplicate: only one arm is in any build, and alc 18.0.41 compiles it
/// (probed). The same across two files (`#if X` in one, `#if not X` in the
/// other), the two shapes of the engine lane's ENG-268 fixtures `ifone` and
/// `ifarm`, and the repository's own arm pairs. No error row, so `policy check
/// --strict` passes. A collision that involves an arm is ENG-268's.
///
/// DISCRIMINATION P6 (2026-12-01): break: the duplicate check counts
/// declarations in arms too: fails (the `#if NEWSHAPE` pair gets a
/// DIAG-index error row); reverted, passes. The plain duplicate test stays
/// green under the break.
#[test]
fn an_if_else_pair_of_one_object_is_no_duplicate() {
    let unit = |name: &str| {
        format!("codeunit 50100 \"{name}\"\n{{\n    procedure DoIt()\n    begin\n    end;\n}}\n")
    };
    for files in [
        vec![(
            "src/A.Codeunit.al",
            format!("#if NEWSHAPE\n{}#else\n{}#endif\n", unit("A"), unit("A")),
        )],
        vec![
            ("src/A.Codeunit.al", format!("#if X\n{}#endif\n", unit("A"))),
            (
                "src/B.Codeunit.al",
                format!("#if not X\n{}#endif\n", unit("A")),
            ),
        ],
    ] {
        let d = tempfile::tempdir().unwrap();
        write(
            d.path(),
            "app.json",
            &app_json("25600000-0000-4000-8000-000000000021", "Arms", ""),
        );
        for (rel, text) in &files {
            write(d.path(), rel, text);
        }
        let ws = d.path().to_str().unwrap();
        let a = alsem(&["analyze", ws, "--format", "json"]);
        let v: serde_json::Value = serde_json::from_slice(&a.stdout)
            .unwrap_or_else(|e| panic!("analyze json: {e}: {}", text(&a)));
        let diags = v["diagnostics"].as_array().expect("diagnostics");
        assert!(
            !diags.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("is declared in"))),
            "{files:?}: {diags:?}"
        );
        let p = alsem(&["policy", "check", ws, "--strict"]);
        assert_eq!(p.status.code(), Some(0), "{files:?}: {}", text(&p));
    }
    // The repository's own arm pairs: `tests/fixtures/analyze-test-quality`
    // (codeunit 50205 in `#if CLEAN25` / `#else`) and
    // `tests/fixtures/table-events/ws` (table extensions 50112 in one file's
    // arms, 50114 across `#if CLEAN99` / `#if not CLEAN99` files).
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    for fixture in [
        "tests/fixtures/analyze-test-quality",
        "tests/fixtures/table-events/ws",
    ] {
        let ws = repo.join(fixture);
        let a = alsem(&["analyze", ws.to_str().unwrap(), "--format", "json"]);
        let v: serde_json::Value = serde_json::from_slice(&a.stdout)
            .unwrap_or_else(|e| panic!("analyze json {fixture}: {e}: {}", text(&a)));
        let diags = v["diagnostics"].as_array().expect("diagnostics");
        assert!(
            !diags.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("is declared in"))),
            "{fixture}: {diags:?}"
        );
    }
}
