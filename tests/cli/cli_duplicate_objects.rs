//! ENG-268: one app declaring two objects with one identity (kind, number or
//! name, outside every `#if` arm) is refused by every command, as alc refuses
//! it (AL0264 by number, AL0197 by name). Before, the program merged the two
//! declarations into one node and answered from the merge with no word
//! (`graph` printed `A.Other`; `prove Caller.ViaNumber throws-error` read
//! one `A.OnRun`). Design: `/work/.al-sem/engine-notes/eng268/design.md` §6.
//!
//! The workspaces are the engine notes' probe fixtures (`eng268/fixtures`),
//! written into temp folders: a committed duplicate would join the fixture
//! sweeps and be refused there.
//!
//! DISCRIMINATION (to record once cargo may run; see impl-status.md):
//! - G1, the core honours `OnDuplicate::Refuse`. Break: in
//!   `build_context_from_snapshot_reusing`, make the refusal `if` never
//!   fire (always label). Expected: T1 red (`graph` exits 0, prints `A.Other`).
//! - G2, the workspace unit only. Break: pass every parsed unit to
//!   `definite_duplicate_objects`. Expected: T5 (`sib`) refused, red.

use std::path::Path;
use std::process::{Command, Output};

const APP: &str = r#"{"id":"11111111-1111-1111-1111-111111111111","name":"Root","publisher":"P","version":"1.0.0.0","idRanges":[{"from":50100,"to":50199}],"runtime":"14.0"}"#;

const A_CU: &str = "codeunit 50100 \"A\"\n{\n    procedure DoIt()\n    begin\n        Error('one');\n    end;\n}\n";
const C_CU: &str = "codeunit 50100 \"C\"\n{\n    procedure Other()\n    begin\n        Message('two');\n    end;\n}\n";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A one-app workspace of `files` (app.json is [`APP`]).
fn ws(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "app.json", APP);
    for (rel, text) in files {
        write(d.path(), rel, text);
    }
    d
}

/// `dup`: codeunit 50100 declared as "A" and as "C".
fn dup() -> tempfile::TempDir {
    ws(&[("src/A.Codeunit.al", A_CU), ("src/C.Codeunit.al", C_CU)])
}

/// `dupcall`: `dup` with `OnRun` triggers, and a caller running 50100.
fn dupcall() -> tempfile::TempDir {
    ws(&[
        (
            "src/A.Codeunit.al",
            "codeunit 50100 \"A\"\n{\n    trigger OnRun()\n    begin\n        Error('one');\n    end;\n}\n",
        ),
        (
            "src/C.Codeunit.al",
            "codeunit 50100 \"C\"\n{\n    trigger OnRun()\n    begin\n        Message('two');\n    end;\n}\n",
        ),
        (
            "src/Caller.Codeunit.al",
            "codeunit 50101 \"Caller\"\n{\n    procedure ViaNumber()\n    begin\n        Codeunit.Run(50100);\n    end;\n    procedure ViaNameC()\n    begin\n        Codeunit.Run(Codeunit::\"C\");\n    end;\n}\n",
        ),
    ])
}

/// `dup`'s refusal (both files declare at line 1).
const DUP_REFUSAL: &str = "Codeunit 50100 is declared twice in this app: src/A.Codeunit.al:1 \
     (\"A\") and src/C.Codeunit.al:1 (\"C\"). alc refuses this (AL0264), so al-sem answers \
     nothing about this workspace until one declaration is removed or given another number.";

fn run(exe: &str, args: &[&str]) -> Output {
    Command::new(exe)
        .args(args)
        .env("ALSEM_IR_CACHE", "off")
        .env("RUST_LOG", "off")
        .env_remove("CDO_WS")
        .output()
        .unwrap_or_else(|e| panic!("run {exe}: {e}"))
}

fn alsem(args: &[&str]) -> Output {
    run(env!("CARGO_BIN_EXE_alsem"), args)
}

fn aldump(args: &[&str]) -> Output {
    run(env!("CARGO_BIN_EXE_aldump"), args)
}

fn call_hierarchy(args: &[&str]) -> Output {
    let mut a = args.to_vec();
    a.push("--no-telemetry");
    run(env!("CARGO_BIN_EXE_al-call-hierarchy"), &a)
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A refused run: non-zero exit, the refusal on stderr, no answer on stdout.
#[track_caller]
fn assert_refused(what: &str, o: &Output, refusal: &str) {
    let t = text(o);
    assert!(
        o.status.code().is_some_and(|c| c != 0),
        "{what}: non-zero exit: {t}"
    );
    assert!(
        String::from_utf8_lossy(&o.stderr).contains(refusal),
        "{what}: the refusal on stderr: {t}"
    );
    // No answer: nothing from the merged program (a command may print its
    // error envelope on stdout, never a result).
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        !out.contains("\"answer\"") && !out.contains("Other") && !out.contains("OnRun"),
        "{what}: no answer on stdout: {t}"
    );
}

/// T1: every surface refuses `dup` / `dupcall` and names both declarations.
#[test]
fn t1_every_command_refuses_a_duplicate_object() {
    let d = dupcall();
    let w = d.path().to_str().unwrap();
    let refusal = "Codeunit 50100 is declared twice in this app: src/A.Codeunit.al:1 (\"A\") \
                   and src/C.Codeunit.al:1 (\"C\"). alc refuses this (AL0264)";
    assert_refused("graph", &alsem(&["graph", w]), refusal);
    assert_refused(
        "prove",
        &alsem(&["prove", w, "Caller.ViaNumber", "throws-error"]),
        refusal,
    );
    let a = alsem(&["analyze", w, "--format", "json"]);
    assert_eq!(a.status.code(), Some(2), "analyze exits 2: {}", text(&a));
    assert_refused("analyze", &a, refusal);
    assert_refused(
        "aldump --program-call-graph-stats",
        &aldump(&["--program-call-graph-stats", w]),
        refusal,
    );
    assert_refused(
        "aldump --dependency-bodies-stats",
        &aldump(&["--dependency-bodies-stats", w]),
        refusal,
    );
    // The L2 projection reads `workspace_bare_verdicts`: refused, no projection.
    assert_refused("aldump --l2", &aldump(&["--l2", w]), refusal);

    let d = dup();
    let w = d.path().to_str().unwrap();
    assert_refused("graph (dup)", &alsem(&["graph", w]), DUP_REFUSAL);
}

/// T1, batch: the job on the refused workspace fails with the refusal, the
/// clean workspace's job answers.
#[test]
fn t1_batch_refuses_only_the_duplicate_workspace() {
    let bad = dup();
    let good = ws(&[("src/A.Codeunit.al", A_CU)]);
    let m = tempfile::tempdir().unwrap();
    let job = |w: &Path, err: &str| {
        serde_json::json!({
            "argv": ["prove", w.to_str().unwrap(), "A.DoIt", "throws-error"],
            "stderr": m.path().join(err),
        })
    };
    let manifest = m.path().join("m.json");
    std::fs::write(
        &manifest,
        serde_json::json!({ "jobs": [job(bad.path(), "bad.err"), job(good.path(), "good.err")] })
            .to_string(),
    )
    .unwrap();
    let xdg = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("batch")
        .arg(&manifest)
        .env("XDG_CACHE_HOME", xdg.path())
        .env("RUST_LOG", "off")
        .env("ALSEM_IR_CACHE", "off")
        .env_remove("CDO_WS")
        .output()
        .expect("run alsem batch");
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON job line"))
        .collect();
    assert_eq!(lines.len(), 2, "{}", text(&o));
    assert_ne!(lines[0]["exit"], 0, "the refused job fails: {lines:?}");
    assert_eq!(lines[1]["exit"], 0, "the clean job answers: {lines:?}");
    let bad_err = std::fs::read_to_string(m.path().join("bad.err")).unwrap_or_default();
    assert!(bad_err.contains(DUP_REFUSAL), "{bad_err}");
}

/// T2: a name-keyed kind (AL0197), with and without namespaces.
#[test]
fn t2_a_duplicate_interface_is_refused_across_namespaces() {
    for (shape, ns1, ns2) in [
        ("ifc", "", ""),
        ("ifcns", "namespace N.One;\n", "namespace N.Two;\n"),
    ] {
        let off = if ns1.is_empty() { 1 } else { 2 };
        let d = ws(&[
            (
                "src/I1.Interface.al",
                &format!("{ns1}interface \"IFoo\"\n{{\n    procedure A();\n}}\n"),
            ),
            (
                "src/I2.Interface.al",
                &format!("{ns2}interface \"IFoo\"\n{{\n    procedure B();\n}}\n"),
            ),
        ]);
        let o = alsem(&["graph", d.path().to_str().unwrap()]);
        let refusal = format!(
            "Interface \"IFoo\" is declared twice in this app: src/I1.Interface.al:{off} \
             (\"IFoo\") and src/I2.Interface.al:{off} (\"IFoo\"). alc refuses this (AL0197), \
             so al-sem answers nothing about this workspace until one declaration is removed \
             or given another name. A namespace does not make the name unique: alc refuses it \
             across namespaces."
        );
        assert_refused(shape, &o, &refusal);
    }
}

/// T3: what alc accepts is not refused: `#if`/`#else` in one file (`ifone`),
/// `#if X`/`#if not X` in two (`ifarm`), nested `#if`s, and a split header
/// (conditional) beside an unconditional copy. The last one is an arm
/// collision, ENG-210's: not refused here, by design.
#[test]
fn t3_copies_in_if_arms_are_not_refused() {
    let one = |name: &str, body: &str| {
        format!("codeunit 50100 \"{name}\" {{ procedure DoIt() begin {body} end; }}\n")
    };
    let cases: Vec<(&str, Vec<(&str, String)>)> = vec![
        (
            "ifone",
            vec![(
                "src/A.Codeunit.al",
                format!(
                    "#if CLEAN\n{}#else\n{}#endif\n",
                    one("A", "Error('one');"),
                    one("A", "Message('two');")
                ),
            )],
        ),
        (
            "ifarm",
            vec![
                (
                    "src/A.Codeunit.al",
                    format!("#if CLEAN\n{}#endif\n", one("A", "Error('one');")),
                ),
                (
                    "src/C.Codeunit.al",
                    format!("#if not CLEAN\n{}#endif\n", one("A", "Message('two');")),
                ),
            ],
        ),
        (
            "nested if",
            vec![
                (
                    "src/A.Codeunit.al",
                    format!(
                        "#if X\n#if Y\n{}#endif\n#endif\n",
                        one("A", "Error('one');")
                    ),
                ),
                (
                    "src/C.Codeunit.al",
                    format!("#if not X\n{}#endif\n", one("A", "Message('two');")),
                ),
            ],
        ),
        (
            "split header beside a copy",
            vec![
                (
                    "src/A.Codeunit.al",
                    "#if X\ncodeunit 50100 \"A\"\n#else\ncodeunit 50100 \"B\"\n#endif\n{\n}\n"
                        .to_string(),
                ),
                ("src/C.Codeunit.al", one("C", "Message('two');")),
            ],
        ),
    ];
    for (shape, files) in cases {
        let files: Vec<(&str, &str)> = files.iter().map(|(r, t)| (*r, t.as_str())).collect();
        let d = ws(&files);
        let o = alsem(&["graph", d.path().to_str().unwrap()]);
        let t = text(&o);
        assert_eq!(o.status.code(), Some(0), "{shape}: {t}");
        assert!(!t.contains("is declared"), "{shape}: {t}");
    }
}

/// T4: one file declaring the object twice names the file twice, with both
/// lines; three copies say "3 times".
#[test]
fn t4_one_file_twice_and_three_copies() {
    let d = ws(&[("src/A.Codeunit.al", &format!("{A_CU}{C_CU}"))]);
    assert_refused(
        "one file",
        &alsem(&["graph", d.path().to_str().unwrap()]),
        "Codeunit 50100 is declared twice in this app: src/A.Codeunit.al:1 (\"A\") and \
         src/A.Codeunit.al:8 (\"C\").",
    );
    let d = ws(&[
        ("src/A.Codeunit.al", A_CU),
        ("src/C.Codeunit.al", C_CU),
        ("src/D.Codeunit.al", &C_CU.replace("\"C\"", "\"D\"")),
    ]);
    assert_refused(
        "three copies",
        &alsem(&["graph", d.path().to_str().unwrap()]),
        "Codeunit 50100 is declared 3 times in this app: src/A.Codeunit.al:1 (\"A\"), \
         src/C.Codeunit.al:1 (\"C\") and src/D.Codeunit.al:1 (\"D\").",
    );
}

/// T5 (G2): two sibling source dependencies declaring one number (`sib`)
/// are not refused: the check reads the workspace unit only. The by-number
/// run then declines (`unknown`).
#[test]
fn t5_sibling_dependencies_with_one_number_are_not_refused() {
    let t = tempfile::tempdir().unwrap();
    let dep_app = |id: &str, name: &str| {
        format!(
            r#"{{"id":"{id}","name":"{name}","publisher":"P","version":"1.0.0.0","idRanges":[{{"from":50100,"to":50199}}],"runtime":"14.0"}}"#
        )
    };
    let d1 = "33333331-3333-3333-3333-333333333333";
    let d2 = "33333332-3333-3333-3333-333333333333";
    write(t.path(), "d1/app.json", &dep_app(d1, "D1"));
    write(t.path(), "d2/app.json", &dep_app(d2, "D2"));
    write(
        t.path(),
        "d1/src/X.Codeunit.al",
        "codeunit 50100 \"X1\"\n{\n    procedure P1()\n    begin\n        Message('1');\n    end;\n}\n",
    );
    write(
        t.path(),
        "d2/src/X.Codeunit.al",
        "codeunit 50100 \"X2\"\n{\n    procedure P2()\n    begin\n        Message('2');\n    end;\n}\n",
    );
    write(
        t.path(),
        "ws/app.json",
        &format!(
            r#"{{"id":"11111111-1111-1111-1111-111111111111","name":"Root","publisher":"P","version":"1.0.0.0","idRanges":[{{"from":50200,"to":50299}}],"runtime":"14.0","dependencies":[{{"id":"{d1}","name":"D1","publisher":"P","version":"1.0.0.0"}},{{"id":"{d2}","name":"D2","publisher":"P","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        t.path(),
        "ws/al-sem.dependencies.json",
        r#"{"sources":["../d1","../d2"]}"#,
    );
    write(
        t.path(),
        "ws/src/W.Codeunit.al",
        "codeunit 50200 \"W\"\n{\n    procedure ViaNumber()\n    begin\n        Codeunit.Run(50100);\n    end;\n}\n",
    );
    let w = t.path().join("ws");
    let o = alsem(&["prove", w.to_str().unwrap(), "W.ViaNumber", "throws-error"]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(0), "{t}");
    assert!(!t.contains("is declared"), "{t}");
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("prove json");
    assert_eq!(v["payload"]["result"]["answer"], "unknown", "{v:#}");
}

/// T6, a KNOWN BUG (ENG-210): one unconditional copy and one in an `#if
/// CLEAN` arm, with `CLEAN` in `preprocessorSymbols`. alc refuses it (the arm
/// is active); al-sem does not refuse it today, since only declarations
/// outside every arm are counted. Pinned as today's behaviour so ENG-210
/// flips it on purpose.
#[test]
fn t6_known_bug_eng210_an_active_arm_copy_is_not_refused_today() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "app.json",
        &APP.replace(
            r#""runtime":"14.0""#,
            r#""runtime":"14.0","preprocessorSymbols":["CLEAN"]"#,
        ),
    );
    write(d.path(), "src/A.Codeunit.al", A_CU);
    write(
        d.path(),
        "src/C.Codeunit.al",
        &format!("#if CLEAN\n{C_CU}#endif\n"),
    );
    let o = alsem(&["graph", d.path().to_str().unwrap()]);
    let t = text(&o);
    assert_eq!(o.status.code(), Some(0), "ENG-210 flips this: {t}");
    assert!(!t.contains("is declared"), "{t}");
}

/// T13a (G9a): `al-call-hierarchy --project` builds with `Refuse`.
/// Break: pass `Label` at main.rs's `report_index_stats`: exit 0 with stats.
#[test]
fn t13a_project_mode_refuses() {
    let d = dup();
    let o = call_hierarchy(&["--project", d.path().to_str().unwrap()]);
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    assert!(t.contains(DUP_REFUSAL), "{t}");
}

/// T13b (G9b): `--analyze --format json` refuses (no document, exit
/// non-zero); `--format text` builds no program and prints its metrics.
/// Break 1: pass `Label` in `analyze_project`: a JSON document, exit 0.
/// Break 2: fold `Refused` into the warning arm: the warning, exit 0.
#[test]
fn t13b_analyze_json_refuses_text_does_not() {
    let d = dup();
    let w = d.path().to_str().unwrap();
    let o = call_hierarchy(&["--project", w, "--analyze", "--format", "json"]);
    let t = text(&o);
    assert!(!o.status.success(), "{t}");
    assert!(t.contains(DUP_REFUSAL), "{t}");
    assert!(!t.contains("call graph unavailable"), "{t}");
    assert!(
        serde_json::from_slice::<serde_json::Value>(&o.stdout).is_err(),
        "no document: {t}"
    );
    let o = call_hierarchy(&["--project", w, "--analyze", "--format", "text"]);
    assert!(o.status.success(), "{}", text(&o));
}
