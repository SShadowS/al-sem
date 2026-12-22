//! ENG-593: where the parser's recovery dropped code, an answer that code may
//! change is `unknown` and names the file and line, never a definite `no`.
//!
//! The broken shape is an attribute whose `#if` arms never close it: not valid AL
//! in either build, and the parser's recovery drops every routine after it. (Until
//! grammar 3752d75d it was an attribute an `#if` split through its brackets, which
//! alc compiles and that grammar now reads.)
//! Every use states its precondition with [`lost`].

use std::path::Path;
use std::process::Command;

use serde_json::Value;

/// An attribute recovery trips on. No routine after it survives.
const SPLIT: &str =
    "    [IntegrationEvent(\n#if OLD\n    false, false\n#else\n    true, false\n#endif\n";

/// The precondition: the parser recovered in `text`, and the routine `name` is gone.
/// DISCRIMINATION (GRM-06, 2026-12-14): `SPLIT` as the closed `[IntegrationEvent(false,
/// false)]` fails all six of its uses here ("no recovery"); with this check also
/// off, each of the six fails on its own answer assertion instead. The same for
/// `LOST_SUB` with both arms closed by `)]`: its four tests fail here, and with the
/// check off each fails on its own assertion.
fn lost<'a>(text: &'a str, name: &str) -> &'a str {
    let file = al_syntax::parse(text);
    assert!(file.recovery.is_some(), "no recovery:\n{text}");
    assert!(
        !file
            .objects
            .iter()
            .flat_map(|o| &o.routines)
            .any(|r| r.name == name),
        "{name} survived:\n{text}"
    );
    text
}

/// [`LOST_SUB`], its precondition checked.
fn lost_sub() -> &'static str {
    lost(LOST_SUB, "Op")
}

const MAIN: &str = r#"table 50930 "L Log" { fields { field(1; A; Integer) { } } keys { key(PK; A) { } } }
codeunit 50931 "L Pub"
{
    procedure Root()
    begin
        OnE();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnE() begin end;

    procedure Other()
    begin
    end;

    procedure Ins()
    var T: Record "L Tab";
    begin
        T.Insert(true);
    end;
}
"#;

const TABLE_HEAD: &str = "table 50932 \"L Tab\"\n{\n    fields { field(1; A; Integer) { } }\n    keys { key(PK; A) { } }\n";

fn table(split: &str, trigger: &str) -> String {
    format!("{TABLE_HEAD}{split}{trigger}}}\n")
}

/// A subscriber of `OnE` that commits, its attribute never closed.
const LOST_SUB: &str = r#"codeunit 50933 "L Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"L Pub", 'OnE',
#if OLD
 '', false, false
#else
 '', false, false
#endif
    local procedure Op()
    begin
        Commit();
    end;
}
"#;

const TEST: &str = "codeunit 50935 \"L Test\"\n{\n    Subtype = Test;\n\n    [Test]\n    procedure T()\n    var P: Codeunit \"L Pub\";\n    begin\n        P.Root();\n    end;\n}\n";

/// An event nothing raises.
const QUIET: &str = "codeunit 50940 \"L Quiet\"\n{\n    [IntegrationEvent(false, false)]\n    procedure OnQuiet() begin end;\n}\n";

fn workspace(files: &[(&str, &str)]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("src")).unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"b5935935-0000-4000-8000-0000000000f7","name":"Lost","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    for (name, text) in files {
        std::fs::write(t.path().join("src").join(name), text).unwrap();
    }
    t
}

fn text(ws: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(ws)
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// `prove <routine> may-commit`: the answer, and its blockers as text.
fn may_commit(ws: &Path, routine: &str, extra: &[&str]) -> (String, String) {
    let mut args = vec!["prove", ".", routine, "may-commit"];
    args.extend_from_slice(extra);
    let v: Value = serde_json::from_str(&text(ws, &args)).expect("json");
    let r = &v["payload"]["result"];
    (
        r["answer"].as_str().unwrap_or("?").to_string(),
        r["blockedBy"].to_string(),
    )
}

/// The wide rule: the broken file speaks of an event subscriber, so any routine
/// may run what was lost. DISCRIMINATION: without `source_lost_gaps`' wide arm
/// `Root` is a definite `no`.
#[test]
fn a_file_that_lost_a_subscriber_makes_every_no_unknown() {
    let whole = table("", "");
    let t = workspace(&[
        ("main.al", MAIN),
        ("tab.al", &whole),
        ("sub.al", lost_sub()),
    ]);
    for extra in [&["--single-app"][..], &[]] {
        for routine in ["L Pub::Root", "L Pub::Other"] {
            let (answer, blockers) = may_commit(t.path(), routine, extra);
            assert_eq!(answer, "unknown", "{routine} {extra:?}: {blockers}");
            assert!(
                blockers.contains("source-lost") && blockers.contains("src/sub.al:"),
                "{routine} {extra:?}: {blockers}"
            );
        }
    }
}

/// Every command that lists or sums up code says it is partial and names the
/// file. DISCRIMINATION (2026-12-13): with every command's own `lost_code` read
/// removed, each is listed as bad (the field query and `tests --events` were added
/// later and failed alone); without `event_flow`'s, the last assertion fails.
#[test]
fn every_command_names_the_file_with_the_lost_code() {
    let whole = table("", "");
    let t = workspace(&[
        ("main.al", MAIN),
        ("tab.al", &whole),
        ("sub.al", lost_sub()),
        ("test.al", TEST),
    ]);
    let root = "L Pub::Root";
    let mut bad = Vec::new();
    for args in [
        &["explain", ".", "--routine", root, "--format", "human"][..],
        &["tests", ".", "--routine", root],
        &["impact", ".", "--routine", root, "--no-tests"],
        &["digest", ".", "--routine", root],
        &["query", "effects", "--routine", root, "."],
        &["query", "touches", ".", "--table", "L Log"],
        &["query", "touches", ".", "--table", "L Log", "--field", "A"],
        &["events", "fanout", "."],
        &["events", "chains", "."],
        &["events", "contract", "."],
        &["tests", ".", "--events"],
        &["policy", "check", "."],
        &["events", "table", "--table=L Log", "--", "."],
    ] {
        let out = text(t.path(), args);
        let complete = [
            "every candidate decided",
            // Not the legend's own `none-observed: …`.
            ": none-observed",
            "analysis complete",
            "No policy findings.",
            "never raised in",
        ];
        // The error is in the attribute's lines, 3 to 7.
        if !(3..=7).any(|line| out.contains(&format!("src/sub.al:{line}")))
            || complete.iter().any(|w| out.contains(w))
        {
            bad.push(format!("{args:?}:\n{out}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
    // The event itself is marked too: its subscribers are not all found.
    let fanout = text(t.path(), &["events", "fanout", ".", "--format", "json"]);
    let tight = fanout.replace(' ', "");
    assert!(tight.contains("\"dispatchEdges\":\"partial\""), "{fanout}");
}

/// `commit-between`: lost code has no site to place, so it may run between A and B.
/// DISCRIMINATION: without its own `source-lost` blocker the answer is `no`.
#[test]
fn lost_code_may_commit_between_two_sites() {
    let two = "codeunit 50934 \"L Two\"\n{\n    procedure Both()\n    var T: Record \"L Log\";\n    begin\n        T.Insert();\n        T.Modify();\n    end;\n}\n";
    for (files, want) in [
        (&[("main.al", MAIN), ("two.al", two)][..], "no"),
        (
            &[("main.al", MAIN), ("two.al", two), ("sub.al", lost_sub())],
            "unknown",
        ),
    ] {
        let mut files = files.to_vec();
        let whole = table("", "");
        files.push(("tab.al", &whole));
        let t = workspace(&files);
        let out = text(
            t.path(),
            &[
                "prove",
                ".",
                "L Two::Both",
                "commit-between",
                "--after",
                "src/two.al:6",
                "--before",
                "src/two.al:7",
            ],
        );
        let v: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(v["payload"]["result"]["answer"], want, "{out}");
        assert_eq!(out.contains("src/sub.al:"), want == "unknown", "{out}");
    }
}

/// `alsem graph` adds its open edge although the broken file may have no
/// routine left to carry it. DISCRIMINATION: `code_lost` false removes it.
#[test]
fn the_graph_opens_every_routine_when_a_subscriber_is_lost() {
    let whole = table("", "");
    let t = workspace(&[
        ("main.al", MAIN),
        ("tab.al", &whole),
        ("sub.al", lost_sub()),
    ]);
    let out = text(t.path(), &["graph", "."]);
    // No test code at all: the lost code may hold a test.
    let tests = text(t.path(), &["tests", ".", "--routine", "L Pub::Root"]);
    assert!(tests.contains("src/sub.al:"), "{tests}");
    let open = out
        .lines()
        .filter(|l| l.contains("\"parseRecovered\"") || l.contains("\"codeLost\""))
        .count();
    assert!(open >= 4, "{open} open edges:\n{out}");
}

/// The narrow rule: no subscriber, extension or implementer is spoken of, so
/// only the file's own routines and the operations on its tables are in doubt.
/// DISCRIMINATION: without the `tables_lc` part `Ins` is a definite `no`; with
/// the wide arm taken always, `Other` is `unknown`.
#[test]
fn a_table_that_lost_code_only_clouds_operations_on_it() {
    let broken = table(SPLIT, "    trigger OnInsert() begin Commit(); end;\n");
    let t = workspace(&[("main.al", MAIN), ("tab.al", lost(&broken, "OnInsert"))]);
    for extra in [&["--single-app"][..], &[]] {
        let (ins, blockers) = may_commit(t.path(), "L Pub::Ins", extra);
        assert_eq!(ins, "unknown", "{extra:?}: {blockers}");
        assert!(blockers.contains("src/tab.al:"), "{extra:?}: {blockers}");
        for routine in ["L Pub::Root", "L Pub::Other"] {
            let (answer, blockers) = may_commit(t.path(), routine, extra);
            assert_eq!(answer, "no", "{routine} {extra:?}: {blockers}");
        }
    }
}

/// An extension that is still there may have lost a trigger: running the base page,
/// itself in a clean file, then looks fully resolved (sol r1).
/// DISCRIMINATION (2026-12-13): without `pageextension` in `recovery_of`'s words, `no`.
#[test]
fn an_extension_that_lost_a_trigger_clouds_a_run_of_its_base() {
    let base = "page 50936 \"L Page\"\n{\n    trigger OnInit()\n    begin\n    end;\n}\n";
    let run = "codeunit 50937 \"L Run\"\n{\n    procedure Go()\n    begin\n        Page.RunModal(Page::\"L Page\");\n    end;\n}\n";
    let ext = format!(
        "pageextension 50938 \"L Ext\" extends \"L Page\"\n{{\n{SPLIT}    trigger OnOpenPage() begin Commit(); end;\n}}\n"
    );
    let ext = lost(&ext, "OnOpenPage");
    let t = workspace(&[("base.al", base), ("run.al", run), ("ext.al", ext)]);
    let (answer, blockers) = may_commit(t.path(), "L Run::Go", &[]);
    assert_eq!(answer, "unknown", "{blockers}");
    assert!(blockers.contains("src/ext.al:"), "{blockers}");
}

/// The mirror: the base page lost its trigger, and a clean extension's trigger keeps the
/// run resolved (Fable). An unrelated page's extension stays clean.
/// DISCRIMINATION (2026-12-13): without the extensions in `LostCode::objects`, `no`.
#[test]
fn a_base_page_that_lost_a_trigger_clouds_a_run_through_its_extension() {
    let base = format!(
        "page 50936 \"L Page\"\n{{\n{SPLIT}    trigger OnOpenPage() begin Commit(); end;\n}}\n"
    );
    lost(&base, "OnOpenPage");
    let other = "page 50941 \"L Other Page\"\n{\n}\n";
    let ext = |id: u32, page: &str| {
        format!(
            "pageextension {id} \"L Ext {id}\" extends \"{page}\"\n{{\n    trigger OnOpenPage() begin end;\n}}\n"
        )
    };
    let (ext_a, ext_b) = (ext(50938, "L Page"), ext(50942, "L Other Page"));
    let run = "codeunit 50937 \"L Run\"\n{\n    procedure Go() begin Page.RunModal(Page::\"L Page\"); end;\n\n    procedure GoOther() begin Page.RunModal(Page::\"L Other Page\"); end;\n}\n";
    let t = workspace(&[
        ("base.al", &base),
        ("other.al", other),
        ("exta.al", &ext_a),
        ("extb.al", &ext_b),
        ("run.al", run),
    ]);
    let (answer, blockers) = may_commit(t.path(), "L Run::Go", &[]);
    assert_eq!(answer, "unknown", "{blockers}");
    assert!(blockers.contains("src/base.al:"), "{blockers}");
    let (answer, blockers) = may_commit(t.path(), "L Run::GoOther", &[]);
    assert_eq!(answer, "no", "{blockers}");
}

/// `Page.RunModal(0, Rec)` runs the table's lookup page; here that page lost its only
/// trigger (Fable). ENG-933: also when a table extension names a second lookup page that has one,
/// and `alsem graph` keeps the run of the damaged page.
/// DISCRIMINATION: without the `opaque_entry_route` of a damaged lookup page in `full.rs`, `no`.
#[test]
fn a_lookup_page_that_lost_its_trigger_clouds_a_run_by_its_table() {
    let looked_up = table("", "").replace(
        "    fields {",
        "    LookupPageId = \"L Page\";\n    fields {",
    );
    assert!(looked_up.contains("LookupPageId"), "{looked_up}");
    let run = "codeunit 50937 \"L Run\"\n{\n    procedure Go()\n    var T: Record \"L Tab\";\n    begin\n        Page.RunModal(0, T);\n    end;\n}\n";
    for (split, trigger, want) in [
        ("", "", "no"),
        (
            SPLIT,
            "    trigger OnOpenPage() begin Commit(); end;\n",
            "unknown",
        ),
    ] {
        // The action survives, so the page stays in the call graph.
        let page = format!(
            "page 50936 \"L Page\"\n{{\n    actions {{ area(Processing) {{ action(Do) {{ trigger OnAction() begin end; }} }} }}\n{split}{trigger}}}\n"
        );
        if !split.is_empty() {
            lost(&page, "OnOpenPage");
        }
        let second = "page 50938 \"L Second\"\n{\n    trigger OnOpenPage() begin end;\n}\ntableextension 50939 \"L TX\" extends \"L Tab\"\n{\n    LookupPageId = \"L Second\";\n}\n";
        for second in ["", second] {
            let t = workspace(&[
                ("tab.al", &looked_up),
                ("page.al", &page),
                ("second.al", second),
                ("run.al", run),
            ]);
            let (answer, blockers) = may_commit(t.path(), "L Run::Go", &[]);
            assert_eq!(answer, want, "{second}: {blockers}");
            if split.is_empty() {
                continue;
            }
            let lines: Vec<Value> = text(t.path(), &["graph", "."])
                .lines()
                .map(|l| serde_json::from_str(l).expect("a json line"))
                .collect();
            let node = lines
                .iter()
                .find(|l| l["t"] == "node" && l["v"]["objectName"] == "L Page")
                .expect("the page's node");
            assert!(
                lines.iter().any(|l| l["t"] == "edge"
                    && l["v"]["kind"] == "Run"
                    && l["v"]["confidence"] == "OverApprox"
                    && l["v"]["callee"] == node["v"]["id"]),
                "{second}: no run edge to the damaged page"
            );
        }
    }
}

/// ENG-933: a table that lost its `LookupPageId` may show any page, also when a table extension
/// names one. DISCRIMINATION: without the table's `opaque_entry_route` in `full.rs`, `no`; without
/// `"table"` in `abi_check.rs`' `is_entry_trigger_boundary_key`, `abiUnmapped` is 1.
#[test]
fn a_table_that_lost_its_lookup_page_clouds_a_run_by_it() {
    let page = "page 50936 \"L Page\"\n{\n    trigger OnOpenPage() begin Commit(); end;\n}\n";
    let second = "page 50938 \"L Second\"\n{\n    trigger OnOpenPage() begin end;\n}\ntableextension 50939 \"L TX\" extends \"L Tab\"\n{\n    LookupPageId = \"L Second\";\n}\n";
    let run = "codeunit 50937 \"L Run\"\n{\n    procedure Go()\n    var T: Record \"L Tab\";\n    begin\n        Page.RunModal(0, T);\n    end;\n}\n";
    let head =
        |lines: &str| table("", "").replace("    fields {", &format!("{lines}    fields {{"));
    let property = "    LookupPageId = \"L Page\";\n";
    for (tab, second, want) in [
        (head(""), second, "no"),
        (head(property), second, "yes"),
        (head(&format!("{SPLIT}{property}")), "", "unknown"),
        (head(&format!("{SPLIT}{property}")), second, "unknown"),
    ] {
        let t = workspace(&[
            ("tab.al", &tab),
            ("page.al", page),
            ("second.al", second),
            ("run.al", run),
        ]);
        let (answer, blockers) = may_commit(t.path(), "L Run::Go", &[]);
        assert_eq!(answer, want, "{tab}{second}: {blockers}");
        let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
            .arg("--program-call-graph-stats")
            .arg(t.path())
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn aldump");
        let stats: Value = serde_json::from_slice(&out.stdout).expect("json");
        assert_eq!(stats["abiIntegrity"]["abiUnmapped"], 0, "{tab}{second}");
    }
}

/// The narrow rule for the broken file's own routines: one that is still whole may have
/// lost an overload, or text of its own.
/// DISCRIMINATION (2026-12-13): without `lost.objects` in `source_lost_gaps`, `no`.
#[test]
fn a_routine_left_in_a_broken_file_is_in_doubt() {
    let half = format!(
        "codeunit 50943 \"L Half\"\n{{\n    procedure Kept() begin end;\n\n{SPLIT}    procedure Lost() begin Commit(); end;\n}}\n"
    );
    lost(&half, "Lost");
    let t = workspace(&[
        ("main.al", MAIN),
        ("tab.al", &table("", "")),
        ("half.al", &half),
    ]);
    let (answer, blockers) = may_commit(t.path(), "L Half::Kept", &[]);
    assert_eq!(answer, "unknown", "{blockers}");
    assert!(blockers.contains("src/half.al:"), "{blockers}");
    let (answer, blockers) = may_commit(t.path(), "L Pub::Other", &[]);
    assert_eq!(answer, "no", "{blockers}");
    let print = text(t.path(), &["fingerprint", ".", "--format", "json"]);
    assert!(print.contains("source-lost"), "{print}");
}

/// A lost caller has no node to carry an open edge, so every routine gets one, also
/// for a plain codeunit: what it calls may run from anywhere (sol r1).
/// DISCRIMINATION (2026-12-13): without `code_lost` in the graph `prove` says `no`;
/// without it in `event_contract`, or without the `parseErrors` check in the
/// `tests --events` verdict, that command says "never raised".
#[test]
fn a_lost_caller_clouds_who_calls_and_who_raises() {
    let caller = format!(
        "codeunit 50939 \"L Caller\"\n{{\n{SPLIT}    procedure Lost()\n    var R: Record \"L Log\"; P: Codeunit \"L Pub\";\n    begin\n        R.A := 1;\n        R.Insert(false);\n        P.Other();\n    end;\n}}\n"
    );
    lost(&caller, "Lost");
    let whole = table("", "");
    let t = workspace(&[
        ("main.al", MAIN),
        ("tab.al", &whole),
        ("quiet.al", QUIET),
        ("test.al", TEST),
        ("caller.al", &caller),
    ]);
    let out = text(
        t.path(),
        &[
            "prove",
            ".",
            "L Pub::Other",
            "callers-have-pending-writes",
            "--no-dependents",
        ],
    );
    let v: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(v["payload"]["result"]["answer"], "unknown", "{out}");
    let blockers = v["payload"]["result"]["blockedBy"].to_string();
    assert!(blockers.contains("src/caller.al:"), "{out}");
    // The lost publisher may be the one asked for.
    let ask = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", ".", "L Pub::Other", "publishes-event:OnLost"])
        .current_dir(t.path())
        .output()
        .expect("spawn alsem");
    let err = String::from_utf8_lossy(&ask.stderr);
    assert!(err.contains("src/caller.al:"), "{err}");
    for args in [
        &["events", "contract", ".", "--event", "OnQuiet"][..],
        &["tests", ".", "--events", "--event", "OnQuiet"],
    ] {
        let out = text(t.path(), args);
        assert!(out.contains("src/caller.al:"), "{args:?}:\n{out}");
        assert!(!out.contains("never raised in"), "{args:?}:\n{out}");
    }
}

/// Files that parse clean say nothing of this.
#[test]
fn a_clean_program_keeps_its_definite_answers() {
    let whole = table("", "");
    let t = workspace(&[
        ("main.al", MAIN),
        ("tab.al", &whole),
        ("quiet.al", QUIET),
        ("test.al", TEST),
    ]);
    let events = text(t.path(), &["tests", ".", "--events", "--event", "OnQuiet"]);
    assert!(events.contains("never raised in product"), "{events}");
    for routine in ["L Pub::Root", "L Pub::Other", "L Pub::Ins"] {
        let (answer, blockers) = may_commit(t.path(), routine, &[]);
        assert_eq!(answer, "no", "{routine}: {blockers}");
    }
    for args in [
        &["query", "touches", ".", "--table", "L Log"][..],
        &["events", "fanout", ".", "--format", "json"],
        &["events", "chains", ".", "--format", "json"],
        &["events", "contract", "."],
        &["query", "touches", ".", "--table", "L Log", "--field", "A"],
        &["tests", ".", "--events", "--format", "json"],
        &["policy", "check", "."],
    ] {
        let out = text(t.path(), args);
        assert!(
            !out.contains("parse errors") && !out.contains("parseErrors"),
            "{args:?}:\n{out}"
        );
    }
}
