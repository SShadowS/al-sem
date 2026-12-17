//! `alsem events table` (ENG-167), driven through the shipped `alsem` binary
//! on `tests/fixtures/table-events` (its README states every case). The
//! expectations are hand-stated from the fixture text, never computed by
//! production code. One run serves every test (the cross-app model build is
//! the cost).

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/table-events/ws")
}

fn run(args: &[&str]) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table"])
        .args(args)
        .arg("--")
        .arg(fixture())
        .output()
        .expect("spawn alsem");
    (
        String::from_utf8(out.stdout).expect("utf8"),
        out.status.code().unwrap_or(-1),
    )
}

const TABLES: [&str; 7] = [
    "T Doc", "T Line", "50102", "D Item", "D Quiet", "S Table", "Nope",
];

fn tables_args(format: &str) -> Vec<String> {
    let mut v: Vec<String> = TABLES.iter().map(|t| format!("--table={t}")).collect();
    v.push(format!("--format={format}"));
    v
}

fn json() -> &'static Value {
    static DOC: OnceLock<Value> = OnceLock::new();
    DOC.get_or_init(|| {
        let args = tables_args("json");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (out, code) = run(&args);
        assert_eq!(code, 0, "{out}");
        serde_json::from_str(&out).expect("json")
    })
}

fn table(name: &str) -> &'static Value {
    json()["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["table"]["name"] == name)
        .unwrap_or_else(|| panic!("no table {name}"))
}

fn op<'a>(t: &'a Value, op: &str) -> &'a Value {
    &t["operations"][op]
}

fn routines(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|x| x[key]["routine"].as_str().unwrap().to_string())
        .collect()
}

/// `runs`: a subscriber and a trigger, each named. T Doc's insert has its
/// `OnAfterInsertEvent` subscriber and the table's `OnInsert`; its delete the
/// `OnBeforeDeleteEvent` subscriber and the table extension's `OnAfterDelete`.
///
/// DISCRIMINATION (2026-11-25): dropping a table extension's resolved table
/// in `table_events::build` fails this test (no trigger on delete).
/// DISCRIMINATION (2026-11-25, sol r1 item 8): removing `DocBeforeDelete`
/// from the fixture fails it at the delete subscriber.
#[test]
fn subscribers_and_triggers_run() {
    let doc = table("T Doc");
    let insert = op(doc, "insert");
    assert_eq!(insert["answer"], "runs", "{insert:#}");
    assert_eq!(
        routines(&insert["tableEvents"], "subscriber"),
        [r#"Codeunit "T Subs"::DocAfterInsert"#]
    );
    assert_eq!(
        routines(&insert["triggers"], "at"),
        [r#"Table "T Doc"::OnInsert"#]
    );
    let delete = op(doc, "delete");
    assert_eq!(delete["answer"], "runs", "{delete:#}");
    assert_eq!(
        routines(&delete["tableEvents"], "subscriber"),
        [r#"Codeunit "T Subs"::DocBeforeDelete"#]
    );
    assert_eq!(
        routines(&delete["triggers"], "at"),
        [r#"TableExtension "T Doc Ext"::OnAfterDelete"#]
    );
    assert_eq!(delete["triggers"][0]["extension"], true);
}

/// Validate: grouped under the field, with the field trigger and the
/// subscriber whose element names it.
///
/// DISCRIMINATION (2026-11-25): matching the element against another key in
/// `validate_reports` fails this test.
#[test]
fn validate_events_are_grouped_by_field() {
    let v = &table("T Doc")["validate"];
    assert_eq!(v["answer"], "runs", "{v:#}");
    let fields = v["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 1, "{v:#}");
    assert_eq!(fields[0]["field"], "Name");
    assert_eq!(
        routines(&fields[0]["tableEvents"], "subscriber"),
        [r#"Codeunit "T Subs"::DocNameAfterValidate"#]
    );
    assert_eq!(fields[0]["triggers"].as_array().unwrap().len(), 1);
}

/// ENG-604: a field named `"Qty ""A"""` is the field `Qty "A"` (alc: an element
/// `'Qty ""A""'` is AL0295, field not found). Its own `OnValidate` and a
/// subscriber naming it are ONE field row, not a trigger row under the escaped
/// spelling beside a subscriber row under the real one.
///
/// DISCRIMINATION (2026-12-16): `table_events::build` keeping the trigger's
/// field as the IR spells it (`Qty ""A""`) fails this test (two rows).
#[test]
fn a_quoted_field_with_doubled_quotes_is_one_validate_row() {
    let al = "table 50620 \"Q T\"\n{\n    fields\n    {\n        field(1; A; Integer) { }\n        field(2; \"Qty \"\"A\"\"\"; Integer) { trigger OnValidate() begin end; }\n    }\n    keys { key(PK; A) { } }\n}\n\n\
codeunit 50621 \"Q Subs\"\n{\n    [EventSubscriber(ObjectType::Table, Database::\"Q T\", 'OnAfterValidateEvent', 'Qty \"A\"', false, false)]\n    local procedure QtyAfterValidate(var Rec: Record \"Q T\")\n    begin\n    end;\n}\n";
    let t = temp_answer("", al, "Q T");
    let v = &t["validate"];
    let fields = v["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 1, "{v:#}");
    assert_eq!(fields[0]["field"], "Qty \"A\"", "{v:#}");
    assert_eq!(fields[0]["triggers"].as_array().unwrap().len(), 1, "{v:#}");
    assert_eq!(
        routines(&fields[0]["tableEvents"], "subscriber").len(),
        1,
        "{v:#}"
    );
}

/// A manual subscriber alone is `conditional`, and labelled.
///
/// DISCRIMINATION (2026-11-25): reading every subscription as not manual in
/// `table_events::build` fails this test (and the human header test).
#[test]
fn a_manual_subscriber_is_conditional_and_labelled() {
    let insert = op(table("T Line"), "insert");
    assert_eq!(insert["answer"], "conditional", "{insert:#}");
    assert_eq!(insert["tableEvents"][0]["manual"], true);
    assert!(
        insert["tableEvents"][0]["labels"][0]
            .as_str()
            .unwrap()
            .contains("runs only while bound"),
        "{insert:#}"
    );
    assert_eq!(insert["globalTriggers"]["verdict"], "off", "{insert:#}");
}

/// Global triggers: `LiteralSetup` names T Lone, so its insert is on (with
/// the setup and the runner named) and T Doc's insert is off; `DataSetup`
/// makes every table's modify conditional: one entry of the answer's
/// conditional section, every op referring to it, the op's own answer left
/// to its own code (design-mantra 17).
#[test]
fn a_literal_setup_decides_per_table_and_a_data_setup_is_conditional() {
    let lone = op(table("T Lone"), "insert");
    assert_eq!(lone["answer"], "runs", "{lone:#}");
    let g = &lone["globalTriggers"];
    assert_eq!(g["verdict"], "on", "{g:#}");
    assert_eq!(
        g["setups"][0]["routine"],
        r#"Codeunit "T Global"::LiteralSetup"#
    );
    assert_eq!(
        g["runners"][0]["routine"],
        r#"Codeunit "T Global"::DbInsert"#
    );
    assert_eq!(
        op(table("T Doc"), "insert")["globalTriggers"]["verdict"],
        "off"
    );
    let section = json()["conditional"].as_array().unwrap();
    let c = section
        .iter()
        .find(|c| c["setups"][0]["routine"] == r#"Codeunit "T Global"::DataSetup"#)
        .unwrap_or_else(|| panic!("{section:#?}"));
    assert_eq!(c["everyTable"], true, "{c:#}");
    assert_eq!(c["ops"], serde_json::json!(["modify"]));
    for t in ["T Doc", "T Lone", "D Quiet"] {
        let m = op(table(t), "modify");
        assert_eq!(m["globalTriggers"]["verdict"], "conditional", "{t}: {m:#}");
        assert_eq!(m["globalTriggers"]["ref"], c["id"], "{t}: {m:#}");
        assert!(
            m["globalTriggers"].get("setups").is_none(),
            "{t}: listed once"
        );
    }
    // The op's own answer: nothing of T Lone's own runs on modify.
    assert_eq!(op(table("T Lone"), "modify")["answer"], "none-observed");
}

/// Design-mantra 17: a two-table request lists the conditional global
/// trigger once, with every op referring to it.
///
/// DISCRIMINATION (2026-11-25): printing the conditional verdict in full
/// per op again (`OpReport::human` ignoring `conditional_ref`) fails it
/// (the setup is listed once per op).
#[test]
fn a_conditional_global_trigger_is_listed_once_per_answer() {
    let (human, code) = run(&["--table=T Lone", "--table=T Doc"]);
    assert_eq!(code, 0);
    assert_eq!(
        human
            .matches(r#"setup: Codeunit "T Global"::DataSetup"#)
            .count(),
        1,
        "{human}"
    );
    assert_eq!(
        human
            .matches("+ conditional global triggers (see below: c1)")
            .count(),
        2,
        "{human}"
    );
    assert_eq!(
        human
            .matches("Conditional — may run depending on runtime setup:")
            .count(),
        1,
        "{human}"
    );
    assert!(
        human.contains("applies to: every table — modify"),
        "{human}"
    );
}

/// Review r2 item 2: the header marks an operation a conditional global
/// trigger applies to, and only that one (T Lone's modify, not its delete).
///
/// DISCRIMINATION (2026-11-25): the header ignoring `conditional_ref` fails
/// it (and `several_tables_and_a_diagnostic`).
#[test]
fn the_answer_header_marks_a_conditional_global_trigger() {
    let (human, code) = run(&["--table=T Lone"]);
    assert_eq!(code, 0);
    let header = human
        .lines()
        .find(|l| l.starts_with("answer: "))
        .unwrap_or_else(|| panic!("{human}"));
    assert!(header.contains("modify: none-observed (+c1)"), "{header}");
    assert!(header.contains("delete: none-observed ·"), "{header}");
}

/// `unknown`: TE Dep Sym's mask setup subscriber is in its symbols, its body
/// is not, so every table's rename is unknown, never none-observed (the
/// verdict rule's own proofs are in `global_triggers_tests.rs`).
#[test]
fn a_symbol_only_setup_makes_the_global_trigger_unknown() {
    for t in ["T Doc", "T Lone", "D Quiet"] {
        let r = op(table(t), "rename");
        assert_eq!(r["answer"], "unknown", "{t}: {r:#}");
        assert_eq!(r["globalTriggers"]["verdict"], "unknown");
        assert_eq!(
            r["globalTriggers"]["setups"][0]["routine"],
            r#"Codeunit "S Subs"::Mask"#
        );
    }
}

/// `none-observed`, with what was not searched: TE Dep Sym (its local
/// `D Quiet` subscriber is not in its symbols) and the apps not loaded.
/// The symbol-only app does not poison the other operations' verdicts.
#[test]
fn none_observed_names_what_was_not_searched() {
    assert_eq!(op(table("T Lone"), "delete")["answer"], "none-observed");
    assert_eq!(op(table("D Quiet"), "insert")["answer"], "none-observed");
    assert_eq!(
        op(table("D Quiet"), "insert")["globalTriggers"]["verdict"],
        "off"
    );
    let not = json()["notSearched"].as_array().unwrap();
    assert!(
        not.iter().any(|n| n["appId"] == DEP_SYM
            && n["what"]
                .as_str()
                .unwrap()
                .starts_with("local event subscribers of TE Dep Sym")),
        "{not:?}"
    );
    assert!(
        not.iter()
            .any(|n| n["what"].as_str().unwrap().starts_with("apps not loaded")),
        "{not:?}"
    );
    let searched = &json()["searched"];
    assert_eq!(searched, &serde_json::json!(["TE Probe", "TE Dep Src"]));
}

const DEP_SYM: &str = "e1670000-0000-0000-0000-0000000000a2";

/// The stated gap per symbol-only package, on every table's answer and every
/// global-trigger verdict: the verdict stays the visible code's (D Quiet's
/// insert is off, not unknown) and the gap names TE Dep Sym.
///
/// DISCRIMINATION (2026-11-25): leaving `OpVerdict::not_searched` empty in
/// `GlobalTriggers::verdict` fails this test.
#[test]
fn every_answer_states_the_symbol_only_gap() {
    for t in json()["tables"].as_array().unwrap() {
        assert_eq!(
            t["notSearched"][0]["appId"], DEP_SYM,
            "{}: {t:#}",
            t["table"]["name"]
        );
        assert_eq!(
            t["operations"]["insert"]["globalTriggers"]["notSearchedAppIds"],
            serde_json::json!([DEP_SYM])
        );
    }
    let args = tables_args("human");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (human, _) = run(&args);
    assert_eq!(
        human
            .matches("  not searched: local event subscribers of TE Dep Sym (symbols only")
            .count(),
        6,
        "{human}"
    );
}

/// A dependency subscriber to a table the workspace never writes is found
/// (the program graph, not the demand-trimmed model), and so is a public
/// subscriber read from a symbol-only app's symbols.
///
/// DISCRIMINATION (2026-11-25): keeping only subscriptions whose subscriber
/// is a model row fails this test (D Item's delete, which no workspace code
/// raises), and so does dropping the symbols' table-event subscribers (its
/// insert).
#[test]
fn dependency_subscribers_are_found() {
    let item = table("D Item");
    let delete = op(item, "delete");
    assert_eq!(delete["answer"], "runs", "{delete:#}");
    assert_eq!(
        routines(&delete["tableEvents"], "subscriber"),
        [r#"Codeunit "D Subs"::ItemAfterDelete"#]
    );
    assert_eq!(delete["tableEvents"][0]["subscriber"]["app"], "TE Dep Src");
    let insert = op(item, "insert");
    assert_eq!(insert["answer"], "runs", "{insert:#}");
    assert_eq!(
        routines(&insert["tableEvents"], "subscriber"),
        [r#"Codeunit "S Subs"::ItemAfterInsert"#]
    );
}

/// Several tables in one call; an unknown selector is a diagnostic, not a
/// silent skip; the human header gives one line per table.
#[test]
fn several_tables_and_a_diagnostic() {
    assert_eq!(json()["tables"].as_array().unwrap().len(), 6);
    assert_eq!(
        json()["diagnostics"],
        serde_json::json!(["no table 'Nope' in the loaded apps"])
    );
    let args = tables_args("human");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (human, code) = run(&args);
    assert_eq!(code, 0);
    assert!(
        human.contains(
            "answer: insert: conditional · modify: runs (+c1) · delete: runs · rename: unknown · validate: runs (1 field(s) with code)"
        ),
        "{human}"
    );
    assert!(
        human.contains("al-sem events table: no table 'Nope'"),
        "{human}"
    );
    assert!(
        human.contains("(runs only with RunTrigger true)"),
        "{human}"
    );
    let (_, code) = run(&["--table=Nope"]);
    assert_eq!(code, 2, "no table found exits 2");
}

/// A subscriber naming its table by number binds as one naming it by name.
#[test]
fn a_by_number_subscriber_is_found() {
    let delete = op(table("T Line"), "delete");
    assert_eq!(delete["answer"], "runs", "{delete:#}");
    assert_eq!(
        routines(&delete["tableEvents"], "subscriber"),
        [r#"Codeunit "T Subs"::LineAfterDeleteByNumber"#]
    );
}

/// A table extension of another app's table: its trigger and its own
/// field's validate trigger are the extended table's.
#[test]
fn a_table_extension_of_another_apps_table_counts() {
    let item = table("D Item");
    let delete = op(item, "delete");
    assert_eq!(
        routines(&delete["triggers"], "at"),
        [r#"TableExtension "D Item Ext"::OnBeforeDelete"#]
    );
    assert_eq!(delete["triggers"][0]["runTriggerOnly"], true);
    let fields = item["validate"]["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 1, "{fields:?}");
    assert_eq!(fields[0]["field"], "Ext Note");
    assert_eq!(fields[0]["triggers"][0]["runTriggerOnly"], false);
    // A validate subscriber row names its field as the attribute writes it.
    let doc_fields = table("T Doc")["validate"]["fields"].as_array().unwrap();
    assert_eq!(doc_fields[0]["field"], "Name");
    assert_eq!(doc_fields[0]["tableEvents"][0]["element"], "Name");
}

/// A field known only from a validate subscriber (no field trigger) is shown
/// as the attribute writes it, not folded.
#[test]
fn a_subscriber_only_validate_field_keeps_its_spelling() {
    let fields = table("T Line")["validate"]["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 1, "{fields:?}");
    assert_eq!(fields[0]["field"], "No.");
    assert_eq!(fields[0]["tableEvents"][0]["element"], "No.");
}

/// A subscriber under `#if` is conditional and labelled, never plain runs.
///
/// DISCRIMINATION (2026-11-25, review r1 item 4): counting a subscriber with
/// `#if` conditions as always running (`always_runs` ignoring `preproc`)
/// fails it (`runs`).
#[test]
fn a_subscriber_under_if_is_conditional() {
    let delete = op(table("D Quiet"), "delete");
    assert_eq!(delete["answer"], "conditional", "{delete:#}");
    let labels = delete["tableEvents"][0]["labels"].to_string();
    assert!(labels.contains("conditional (#if)"), "{labels}");
}

/// A subscriber under `#if not CLEAN99`, in an app whose `app.json`
/// `preprocessorSymbols` (`CLEAN98`) does not define CLEAN99: the arm is
/// compiled, so it runs, still labelled with its condition. (`#if CLEAN99`
/// in the same app, above, is not compiled and stays conditional.)
///
/// DISCRIMINATION (2026-11-25, review r2 item 4): `always_runs` ignoring
/// `preproc_active` fails it (`conditional`), and so does
/// `context_from_app_json` setting `preproc_symbols_known: false`. The
/// inactive arm's proof is on `a_subscriber_under_if_is_conditional`
/// (`preproc_holds` never answering `Some(false)` fails it).
#[test]
fn a_subscriber_under_an_active_if_arm_runs() {
    let modify = op(table("D Quiet"), "modify");
    assert_eq!(modify["answer"], "runs", "{modify:#}");
    let labels = modify["tableEvents"][0]["labels"].to_string();
    assert!(labels.contains("under #if not CLEAN99"), "{labels}");
    assert!(!labels.contains("conditional (#if)"), "{labels}");
}

/// A symbol-only codeunit's `EventSubscriberInstance = Manual` is read from
/// its symbols.
///
/// DISCRIMINATION (2026-11-25, review r1 item 5): reading it as not manual
/// (`subscriber_instance_manual` false) fails it.
#[test]
fn a_symbol_only_manual_subscriber_is_labelled() {
    let modify = op(table("D Item"), "modify");
    let sub = modify["tableEvents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["subscriber"]["routine"] == r#"Codeunit "S Manual"::ItemAfterModify"#)
        .unwrap_or_else(|| panic!("{modify:#}"));
    assert_eq!(sub["manual"], true, "{sub:#}");
    assert_eq!(modify["answer"], "conditional", "{modify:#}");
}

/// A table of a symbol-only app: a symbol file carries no table trigger, so
/// every operation is `unknown` (never none-observed) and the gap is named.
///
/// DISCRIMINATION (2026-11-25, review r1 item 2): leaving
/// `unseen_triggers` empty fails it (none-observed on delete).
#[test]
fn a_symbol_only_table_is_unknown_with_its_gap() {
    let t = table("S Table");
    for o in ["insert", "modify", "delete", "rename"] {
        assert_eq!(op(t, o)["answer"], "unknown", "{o}: {t:#}");
        assert_eq!(op(t, o)["triggersUnseen"], true, "{o}");
    }
    assert_eq!(t["validate"]["answer"], "unknown");
    assert!(
        t["notSearched"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["what"]
                .as_str()
                .unwrap()
                .starts_with("triggers of the tables and table extensions of TE Dep Sym")),
        "{t:#}"
    );
    // Its app's other tables are not affected: T Doc's triggers are seen.
    assert_eq!(op(table("T Doc"), "delete")["triggersUnseen"], false);
}

/// ENG-618: an `[EventSubscriber]` in an `#if` arm its procedure is not in, in
/// the workspace, whose build is ours to choose (`app.json` lists `SYM`, and
/// `alc /define` may add more): only some builds have it, so the insert never
/// `runs` on it. The procedure itself is in every build.
///
/// DISCRIMINATION (2026-12-14): `at_most_may` never downgrading -> red, the
/// insert answers `runs`; green on revert. `fires_by_default` without its
/// `SomeBuilds` clause alone leaves it green: `at_most_may` decides here.
#[test]
fn a_subscriber_attribute_only_some_builds_have_never_runs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e6180000-0000-0000-0000-0000000000f1","name":"TE Some","publisher":"probe","version":"1.0.0.0","preprocessorSymbols":["SYM"],"idRanges":[{"from":50600,"to":50699}]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("a.al"),
        "table 50600 \"G T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n\ncodeunit 50601 \"G Subs\"\n{\n#if SYM\n    [EventSubscriber(ObjectType::Table, Database::\"G T\", 'OnAfterInsertEvent', '', false, false)]\n#endif\n    local procedure Guarded(var Rec: Record \"G T\"; RunTrigger: Boolean)\n    begin\n    end;\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table", "--table=G T", "--format=json", "--"])
        .arg(dir.path())
        .output()
        .expect("spawn alsem");
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    let insert = &v["tables"][0]["operations"]["insert"];
    assert_ne!(insert["answer"], "runs", "{insert:#}");
    assert_ne!(insert["answer"], "none-observed", "{insert:#}");
}

/// An `[EventSubscriber]` the engine cannot read makes the operation it may
/// be for `unknown`, with the subscriber named (a workspace written here: the
/// shape is not valid for alc, it stands for any unread attribute).
///
/// DISCRIMINATION (2026-11-25, review r1 item 6): dropping `may_match` from
/// the answer fails it (none-observed).
#[test]
fn an_unreadable_subscriber_makes_the_operation_unknown() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e1670000-0000-0000-0000-0000000000f1","name":"TE Unread","publisher":"probe","version":"1.0.0.0","idRanges":[{"from":50500,"to":50599}]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("a.al"),
        "table 50500 \"U T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n\ncodeunit 50501 \"U Subs\"\n{\n    [EventSubscriber(ObjectType::Table, (Database::\"U T\"), 'OnAfterInsertEvent', '', false, false)]\n    local procedure Hidden(var Rec: Record \"U T\"; RunTrigger: Boolean)\n    begin\n    end;\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table", "--table=U T", "--format=json", "--"])
        .arg(dir.path())
        .output()
        .expect("spawn alsem");
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    let insert = &v["tables"][0]["operations"]["insert"];
    assert_eq!(insert["answer"], "unknown", "{insert:#}");
    assert_eq!(
        insert["mayMatch"][0]["routine"], r#"Codeunit "U Subs"::Hidden"#,
        "{insert:#}"
    );
    assert_eq!(
        v["tables"][0]["operations"]["modify"]["answer"],
        "none-observed"
    );
}

/// sol r1 item 1: a table extension whose whole-object `#if` arms extend
/// different tables (the program graph keeps no target for it). ENG-652: each
/// arm's whole-object guard is in the IR, so where the app's symbols decide
/// it (the fixture: `CLEAN99` undefined) the compiled `#else` arm's triggers
/// run on T Arm B, and T Arm A sees none of them (as alc compiles it).
///
/// ENG-652 DISCRIMINATION (2026-12-17): `NodeDecls::live_copies` keeping
/// every copy again (no decided-false drop) fails it (T Arm B delete
/// `unknown`).
#[test]
fn a_table_extension_with_if_arms_runs_its_compiled_arms_trigger() {
    let (out, code) = run(&["--table=T Arm A", "--table=T Arm B", "--format=json"]);
    assert_eq!(code, 0, "{out}");
    let v: Value = serde_json::from_str(&out).expect("json");
    let t = |name: &str| {
        v["tables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["table"]["name"] == name)
            .unwrap_or_else(|| panic!("{name}: {v:#}"))
            .clone()
    };
    for (o, routine) in [
        ("delete", r#"TableExtension "Arm Ext"::OnAfterDelete"#),
        ("insert", r#"TableExtension "Arm Ext Two"::OnAfterInsert"#),
    ] {
        let b = op(&t("T Arm B"), o).clone();
        assert_eq!(b["answer"], "runs", "{o}: {b:#}");
        assert_eq!(b["triggers"][0]["at"]["routine"], routine, "{o}: {b:#}");
        assert_eq!(
            op(&t("T Arm A"), o)["answer"],
            "none-observed",
            "{o}: {v:#}"
        );
    }
}

/// sol r1 item 1, where no build decides the arms: the same fixture files
/// with a `#define` added (a file with its own `#define`s decides no `#if`),
/// so both arms may compile. Its `OnAfterDelete` makes delete `unknown` on
/// each candidate table, never a silent none-observed.
///
/// DISCRIMINATION (2026-11-25): `table_events::build` dropping an extension
/// trigger with no target again (`continue` in place of the arm lookup)
/// fails it (T Arm B delete none-observed). DISCRIMINATION (sol r2 item 1):
/// `arm_targets` reading only the merged trigger's own file again fails it
/// at insert (one candidate: placed on one table, the other none-observed).
/// Both proofs were made when the fixture itself was undecided (before
/// ENG-652); this variant keeps that shape.
#[test]
fn a_table_extension_with_if_arms_keeps_its_trigger() {
    let src = fixture().join("src");
    let files: Vec<(&str, String)> = ["Arms.al", "ArmsTwoA.al", "ArmsTwoB.al"]
        .into_iter()
        .map(|f| {
            let text = std::fs::read_to_string(src.join(f)).unwrap();
            (f, format!("#define UNDECIDED\n{text}"))
        })
        .collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (*f, t.as_str())).collect();
    let t = |name: &str| temp_answer_files("", &files, name);
    for name in ["T Arm A", "T Arm B"] {
        let d = op(&t(name), "delete").clone();
        assert_eq!(d["answer"], "unknown", "{name}: {d:#}");
        assert_eq!(
            d["mayMatch"][0]["routine"], r#"TableExtension "Arm Ext"::OnAfterDelete"#,
            "{name}: {d:#}"
        );
        assert!(
            d["mayMatch"][0]["why"]
                .as_str()
                .unwrap()
                .contains("its #if arms extend T Arm A, T Arm B"),
            "{name}: {d:#}"
        );
        // Only the trigger's own operation.
        assert_eq!(op(&t(name), "modify")["answer"], "none-observed", "{name}");
        // sol r2 item 1: the same extension id in two files under
        // complementary guards (ArmsTwoA.al, ArmsTwoB.al): both files' arms
        // are candidates, so insert is unknown on both tables.
        let i = op(&t(name), "insert").clone();
        assert_eq!(i["answer"], "unknown", "{name}: {i:#}");
        assert!(
            i["mayMatch"][0]["why"]
                .as_str()
                .unwrap()
                .contains("its #if arms extend T Arm A, T Arm B"),
            "{name}: {i:#}"
        );
    }
}

/// A one-file workspace (`app.json` with `extra` fields, and `a.al`) asked
/// for `table`'s JSON answer.
fn temp_answer(extra: &str, al: &str, table: &str) -> Value {
    temp_answer_files(extra, &[("a.al", al)], table)
}

/// [`temp_answer`] over several source files.
fn temp_answer_files(extra: &str, files: &[(&str, &str)], table: &str) -> Value {
    temp_doc("e1670000-0000-0000-0000-0000000000f2", extra, files, table)["tables"][0].clone()
}

/// The whole JSON answer for `table` over a workspace of app `id` with
/// `app.json` `extra` fields and these source files.
fn temp_doc(id: &str, extra: &str, files: &[(&str, &str)], table: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{"id":"{id}","name":"TE Temp","publisher":"probe","version":"1.0.0.0","idRanges":[{{"from":1,"to":50799}}]{extra}}}"#
        ),
    )
    .unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table", "--format=json"])
        .arg(format!("--table={table}"))
        .arg("--")
        .arg(dir.path())
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

const SETUP_SIG: &str = "TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean";

/// sol r2 item 3c: the same setup subscriber declared in opposite
/// routine-level `#if` arms (one program node, whose kept location is one
/// arm's). One arm does nothing; the arm `app.json`'s symbols compile sets
/// the flag. Both orders (the setter first, or second), so whichever arm the
/// node keeps, one case has the kept arm doing nothing. The answer reads
/// every arm: insert's global trigger is on, never a false Off.
///
/// The program keeps the first copy, but the declaration surface's location
/// (which `setup_scope` used to read alone) is the LAST arm's: "setter
/// second" read the setter and hid the bug; "setter first" reads the empty
/// arm.
///
/// sol r3: the arms are the declarations of THIS subscriber's node
/// (`split_decls::file_declaration_nodes`), never every routine of its name:
/// "compiled overload" adds an unrelated `Setup()` under a compiled `#if`.
///
/// DISCRIMINATION (2026-11-26): `setup_scope` reading only the kept
/// declaration again fails it at "setter first" (global `off`, insert
/// none-observed: sol's false Off). Matching the arms by name again fails it
/// at "compiled overload" (`off`).
#[test]
fn a_setup_is_read_in_the_arm_its_app_compiles() {
    let attr = "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]";
    let empty =
        format!("    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n    end;\n");
    let sets = format!(
        "    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n"
    );
    // CLEAN98 defined, CLEAN99 not: `#if CLEAN99` arms are not compiled.
    for (order, arms) in [
        (
            "setter second",
            format!("#if CLEAN99\n{empty}#else\n{sets}#endif\n"),
        ),
        (
            "setter first",
            format!("#if not CLEAN99\n{sets}#else\n{empty}#endif\n"),
        ),
        // sol r3: an unrelated overload of the same name, compiled (CLEAN98
        // is defined), beside the real unguarded subscriber: not an arm of it.
        (
            "compiled overload",
            format!(
                "{sets}#if CLEAN98\n    local procedure Setup()\n    begin\n    end;\n#endif\n"
            ),
        ),
    ] {
        let al = format!(
            "table 50600 \"P T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n\n\
codeunit 50601 \"P Setup\"\n{{\n{arms}\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n}}\n"
        );
        let t = temp_answer(r#","preprocessorSymbols":["CLEAN98"]"#, &al, "P T");
        let insert = op(&t, "insert");
        assert_eq!(
            insert["globalTriggers"]["verdict"], "on",
            "{order}: {insert:#}"
        );
        assert_eq!(insert["answer"], "runs", "{order}: {insert:#}");
    }
}

/// sol r4: copies of one setup codeunit in two files under complementary
/// whole-object `#if` guards (one program node). One copy sets insert, the
/// other does nothing.
///
/// Where the app's symbols decide both guards (ENG-652), the copy under
/// `CLEAN99` (undefined) is not compiled and the other decides, as alc
/// compiles it: `on` when the setter's copy compiles, `off` when it does not.
///
/// Where a.al's guard is not decided (it carries a `#define`), a.al's copy may
/// compile beside b.al's: whichever file the node keeps (both assignments are
/// run), the other copy is read too, and insert's global trigger is
/// `conditional`, never `off` or `on`. (The operation's own answer stays its
/// own code's, with the conditional fact referenced: design-mantra 17.)
///
/// DISCRIMINATION (2026-11-26, on the shape before ENG-652, not re-made):
/// `setup_scope` reading only the kept file again fails it at "setter in
/// a.al" (the node keeps b.al's empty copy: `off`, sol's false Off). sol r5,
/// re-made 2026-12-17: a declaration's own true `#if` deciding between live
/// copies again (no `several` downgrade in `NodeDecls::verdicts`) fails it at
/// "setter in a.al" with a.al undecided (`off`). ENG-652
/// DISCRIMINATION (2026-12-17): `NodeDecls::live_copies` keeping every copy
/// again fails it at decided "mixed guard" (`conditional`).
#[test]
fn setup_copies_in_two_files_are_all_read() {
    let attr = "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]";
    let copy = |guard: &str, body: &str| {
        format!(
            "#if {guard}\ncodeunit 50601 \"P Setup\"\n{{\n    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n{body}    end;\n}}\n#endif\n"
        )
    };
    let sets = "        OnDatabaseInsert := true;\n";
    let base = "table 50600 \"P T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n\n\
codeunit 50602 \"P Run\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n}\n";
    // sol r5: the empty copy's procedure also under its own `#if CLEAN98`
    // (defined): true for the procedure, yet its codeunit sits under the
    // whole-object `#if CLEAN99`.
    let inner_guarded = format!(
        "#if CLEAN99\ncodeunit 50601 \"P Setup\"\n{{\n#if CLEAN98\n    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n    end;\n#endif\n}}\n#endif\n"
    );
    // (case, a.al, b.al, the verdict when both guards are decided)
    for (case, a, b, decided) in [
        (
            "mixed guard: empty copy's procedure under a true #if",
            inner_guarded,
            copy("not CLEAN99", sets),
            "on",
        ),
        (
            "setter in a.al",
            copy("CLEAN99", sets),
            copy("not CLEAN99", ""),
            "off",
        ),
        (
            "setter in b.al",
            copy("CLEAN99", ""),
            copy("not CLEAN99", sets),
            "on",
        ),
    ] {
        let (ua, ub) = (
            format!("#define UNDECIDED\n{a}"),
            format!("#define UNDECIDED\n{b}"),
        );
        // Both decided; a.al's undecided; both undecided (both may compile).
        for (a, b, want) in [
            (a.as_str(), b.as_str(), decided),
            (ua.as_str(), b.as_str(), "conditional"),
            (ua.as_str(), ub.as_str(), "conditional"),
        ] {
            let t = temp_answer_files(
                r#","preprocessorSymbols":["CLEAN98"]"#,
                &[("base.al", base), ("a.al", a), ("b.al", b)],
                "P T",
            );
            let g = &op(&t, "insert")["globalTriggers"];
            assert_eq!(g["verdict"], want, "{case}: {t:#}");
            if want == "conditional" {
                assert!(g["ref"].is_string(), "{case}: {t:#}");
            }
        }
    }
}

/// sol r6: the same setup subscriber under `#if LOCAL` in two copies of its
/// codeunit (two files, complementary whole-object guards: one node, whose
/// shared context is `LOCAL`). The setter's file defines `LOCAL` itself
/// (`#define`); the other copy's file does not, so there `LOCAL` is
/// undefined. No fact about the node comes from one file: it is not
/// compiled out (one declaration may compile), and insert's global trigger
/// is `conditional`, never `off`. Both assignments are run.
///
/// DISCRIMINATION (2026-11-27): the global row's `presence` taken from the
/// node's context in the file it keeps alone again (in place of
/// `NodeDecls::presence`) fails it (`off`: the kept b.al rules the node out).
#[test]
fn a_file_local_define_never_rules_a_merged_setup_out() {
    let attr = "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]";
    let copy = |define: bool, guard: &str, body: &str| {
        format!(
            "{}#if {guard}\ncodeunit 50601 \"P Setup\"\n{{\n#if LOCAL\n    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n{body}    end;\n#endif\n}}\n#endif\n",
            if define { "#define LOCAL\n" } else { "" }
        )
    };
    let sets = "        OnDatabaseInsert := true;\n";
    let base = "table 50600 \"P T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n\n\
codeunit 50602 \"P Run\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n}\n";
    for (case, a, b) in [
        (
            "setter in a.al",
            copy(true, "not CLEAN99", sets),
            copy(false, "CLEAN99", ""),
        ),
        (
            "setter in b.al",
            copy(false, "CLEAN99", ""),
            copy(true, "not CLEAN99", sets),
        ),
    ] {
        let t = temp_answer_files(
            r#","preprocessorSymbols":["CLEAN98"]"#,
            &[("base.al", base), ("a.al", &a), ("b.al", &b)],
            "P T",
        );
        let g = &op(&t, "insert")["globalTriggers"];
        assert_eq!(g["verdict"], "conditional", "{case}: {t:#}");
    }
}

/// sol r7 P1: a setup declared in opposite routine-level `#if` arms (one
/// node). The arm `app.json`'s symbols do not compile has a readable
/// `[EventSubscriber]` and an empty body; the compiled arm sets insert, but
/// its attribute is one the engine cannot read (a parenthesized publisher),
/// so it only MAY be this subscription. Each declaration is judged whole
/// (attribute, body and guard together): insert's global trigger is
/// `unknown`, never `on`, and the answer is not `runs`.
///
/// DISCRIMINATION (2026-11-26): `NodeDecls::subscribes` answering `Yes` for
/// every declaration again (the union's readable attribute lent to the
/// compiled arm) fails it (`on`, `runs`).
#[test]
fn a_setup_arm_whose_attribute_only_may_match_is_never_on() {
    let al = format!(
        "table 50600 \"P T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n\n\
codeunit 50601 \"P Setup\"\n{{\n\
#if CLEAN99\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]\n    local procedure Setup({SETUP_SIG})\n    begin\n    end;\n\
#else\n    [EventSubscriber(ObjectType::Codeunit, (Codeunit::\"Global Triggers\"), 'GetDatabaseTableTriggerSetup', '', false, false)]\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n\
#endif\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n}}\n"
    );
    let t = temp_answer(r#","preprocessorSymbols":["CLEAN98"]"#, &al, "P T");
    let insert = op(&t, "insert");
    assert_eq!(insert["globalTriggers"]["verdict"], "unknown", "{insert:#}");
    assert_ne!(insert["answer"], "runs", "{insert:#}");
}

/// Fable r10: `node_decls`' shortcut (one copy of the object, one routine of
/// the node's name) never answers for a subscriber split into routine-level
/// `#if` arms: two routines of its name in one copy take the full route, so
/// every arm is judged. One arm is not compiled (`CLEAN99`), the other is;
/// both orders, so taking either arm alone misjudges one of them. Delete
/// runs.
///
/// DISCRIMINATION (2026-11-28): the shortcut taking the first of several
/// routines of the name (`[ri, ..]`) fails it at "compiled arm second"
/// (`conditional`); taking the last (`[.., ri]`) fails it at "compiled arm
/// first" (`conditional`).
#[test]
fn an_if_split_subscriber_takes_the_full_route() {
    let arm = |guard: &str| {
        format!(
            "{guard}\n    [EventSubscriber(ObjectType::Table, Database::\"P T\", 'OnAfterDeleteEvent', '', false, false)]\n    local procedure AfterDelete(var Rec: Record \"P T\")\n    begin\n    end;\n"
        )
    };
    for (order, arms) in [
        (
            "compiled arm second",
            format!("{}{}#endif\n", arm("#if CLEAN99"), arm("#else")),
        ),
        (
            "compiled arm first",
            format!("{}{}#endif\n", arm("#if not CLEAN99"), arm("#else")),
        ),
    ] {
        let al = format!(
            "table 50600 \"P T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n\n\
codeunit 50601 \"P Subs\"\n{{\n{arms}}}\n"
        );
        let t = temp_answer(r#","preprocessorSymbols":["CLEAN98"]"#, &al, "P T");
        let delete = op(&t, "delete");
        assert_eq!(delete["answer"], "runs", "{order}: {delete:#}");
    }
}

/// sol r7 P2: two copies of a table extension (two files, complementary
/// whole-object guards); only one copy declares `OnAfterDelete`. Where no
/// build decides the guards (each file carries a `#define`, so its `#if`s are
/// not decided), either copy may compile, so the trigger is possible, never a
/// definite trigger row: delete is `unknown`, not `runs`. Where the app's
/// symbols decide them (ENG-652), the trigger's copy (`CLEAN99`, undefined)
/// is not compiled: delete is none-observed. Both shapes: the copies extend
/// different tables (the graph keeps no target), or the same table.
///
/// DISCRIMINATION (2026-11-27): dropping the `possible` branch fails it at
/// "same table" (`runs`). "different tables" is guarded twice: by the single
/// candidate's own `exists == Presence::Yes` check and by `possible`; breaking
/// either alone leaves it green (measured), so no proof separates the two.
/// ENG-652 sol r1 DISCRIMINATION (2026-12-17): `preproc_active` finding only a
/// lower-case `#define` again fails it at "different tables" with a.al's
/// `#DEFINE` (`none-observed`).
#[test]
fn a_trigger_in_only_one_copy_is_possible_never_definite() {
    let base = "table 50620 \"Q A\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n\n\
table 50621 \"Q B\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n";
    let with_trigger = "#if CLEAN99\ntableextension 50622 \"Q Ext\" extends \"Q A\"\n{\n    trigger OnAfterDelete()\n    begin\n    end;\n}\n#endif\n";
    for (case, other) in [
        (
            "different tables",
            "#if not CLEAN99\ntableextension 50622 \"Q Ext\" extends \"Q B\"\n{\n}\n#endif\n",
        ),
        (
            "same table",
            "#if not CLEAN99\ntableextension 50622 \"Q Ext\" extends \"Q A\"\n{\n}\n#endif\n",
        ),
    ] {
        let decided = temp_answer_files(
            r#","preprocessorSymbols":["CLEAN98"]"#,
            &[("base.al", base), ("a.al", with_trigger), ("b.al", other)],
            "Q A",
        );
        let delete = op(&decided, "delete");
        assert_eq!(delete["answer"], "none-observed", "{case}: {delete:#}");
        // a.al's `#DEFINE` in capitals (sol r1: alc 18.0.41 reads it as `#define`).
        let (a, b) = (
            format!("#DEFINE UNDECIDED\n{with_trigger}"),
            format!("#define UNDECIDED\n{other}"),
        );
        let t = temp_answer_files(
            r#","preprocessorSymbols":["CLEAN98"]"#,
            &[("base.al", base), ("a.al", &a), ("b.al", &b)],
            "Q A",
        );
        let delete = op(&t, "delete");
        assert_eq!(delete["answer"], "unknown", "{case}: {delete:#}");
        assert!(
            delete["mayMatch"][0]["why"]
                .as_str()
                .unwrap_or_default()
                .contains("only some #if copies"),
            "{case}: {delete:#}"
        );
    }
}

/// sol r7 P3: a setup row's location is the declaration that decides it. In
/// the "setter first" shape (opposite routine-level arms, the compiled one
/// first), the node's kept location is the other arm's; the setup is shown
/// at the setter's line.
///
/// DISCRIMINATION (2026-11-26): `located` keeping the kept location again
/// fails it (the empty arm's line).
#[test]
fn a_setup_is_shown_at_its_deciding_declaration() {
    let attr = "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]";
    let al = format!(
        "table 50600 \"P T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n\n\
codeunit 50601 \"P Setup\"\n{{\n\
#if not CLEAN99\n    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n\
#else\n    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n    end;\n#endif\n\n\
    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n}}\n"
    );
    // 1-based line of the setter's `local procedure Setup(` (the first).
    let setter_line = al[..al.find("local procedure Setup(").unwrap()]
        .matches('\n')
        .count()
        + 1;
    let t = temp_answer(r#","preprocessorSymbols":["CLEAN98"]"#, &al, "P T");
    let g = &op(&t, "insert")["globalTriggers"];
    assert_eq!(g["verdict"], "on", "{t:#}");
    assert_eq!(g["setups"][0]["line"], setter_line, "{g:#}");
    assert_eq!(g["setups"][0]["path"], "a.al", "{g:#}");
}

const TABLE_P: &str = "table 50600 \"P T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n";
const TEMP_APP: &str = "e1670000-0000-0000-0000-0000000000f2";
const BASE_APP: &str = "437dbf0e-84ff-417a-965d-ed2bb9650972";

/// sol r8 P1, the runner: an unconditional setup, and the insert runner
/// declared in opposite routine-level arms (one node, an empty merged
/// context): the arm not compiled has a readable attribute, the compiled
/// one only an unreadable one. The runner only MAY run: the global trigger
/// is `conditional`, the answer not `runs`.
///
/// DISCRIMINATION (2026-11-26): dispatch reading the raw context again
/// (`preproc_undecided` as "non-empty context and undecided") fails it
/// (`on`, `runs`).
#[test]
fn a_runner_whose_compiled_arm_only_may_match_only_may_run() {
    let al = format!(
        "{TABLE_P}\ncodeunit 50601 \"P Setup\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n}}\n\n\
codeunit 50602 \"P Run\"\n{{\n\
#if CLEAN99\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n\
#else\n    [EventSubscriber(ObjectType::Codeunit, (Codeunit::\"Global Triggers\"), 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n#endif\n}}\n"
    );
    let t = temp_answer(r#","preprocessorSymbols":["CLEAN98"]"#, &al, "P T");
    let insert = op(&t, "insert");
    assert_eq!(
        insert["globalTriggers"]["verdict"], "conditional",
        "{insert:#}"
    );
    assert_ne!(insert["answer"], "runs", "{insert:#}");
}

/// sol r8 P1, the relay: a workspace that IS the Base Application (its app
/// id), with codeunit 49's own setup relay declared in opposite
/// routine-level `#if CLEAN99` / `#else` arms in a file with a `#define` of
/// its own (so neither arm is decided: an empty merged context, both arms
/// readable and raising), a channel-2 setup that sets insert, and a
/// channel-2 runner. The relay is only possibly dispatched, so channel 2 is
/// never proven: `conditional`. (A relay arm whose attribute only may match
/// also raises nothing: `setup_scope` gives it no `raises`; behind the
/// presence check it cannot be proven apart.)
///
/// DISCRIMINATION (2026-11-26): `gtm_setup_loaded` accepting a relay that
/// only may be in the build again (no `preproc_undecided` check) fails it
/// (`on`).
#[test]
fn codeunit_49_relay_needs_a_definite_subscription() {
    let relay_attr = |publisher: &str| {
        format!(
            "[EventSubscriber(ObjectType::Codeunit, {publisher}, 'GetDatabaseTableTriggerSetup', '', false, false)]"
        )
    };
    let relay_body = "    begin\n        OnAfterGetDatabaseTableTriggerSetup(TableId, OnDatabaseInsert, OnDatabaseModify, OnDatabaseDelete, OnDatabaseRename);\n    end;\n";
    let al = format!(
        "#define LOCAL\n{TABLE_P}\ncodeunit 49 GlobalTriggerManagement\n{{\n\
#if CLEAN99\n    {}\n    local procedure GetDatabaseTableTriggerSetup({SETUP_SIG})\n{relay_body}\
#else\n    {}\n    local procedure GetDatabaseTableTriggerSetup({SETUP_SIG})\n{relay_body}#endif\n\n\
    [IntegrationEvent(false, false)]\n    procedure OnAfterGetDatabaseTableTriggerSetup({SETUP_SIG})\n    begin\n    end;\n\n\
    [IntegrationEvent(false, false)]\n    procedure OnAfterOnDatabaseInsert(RecRef: RecordRef)\n    begin\n    end;\n}}\n\n\
codeunit 50602 \"P Kpi\"\n{{\n\
    [EventSubscriber(ObjectType::Codeunit, Codeunit::GlobalTriggerManagement, 'OnAfterGetDatabaseTableTriggerSetup', '', false, false)]\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n\n\
    [EventSubscriber(ObjectType::Codeunit, Codeunit::GlobalTriggerManagement, 'OnAfterOnDatabaseInsert', '', false, false)]\n    local procedure Log(RecRef: RecordRef)\n    begin\n    end;\n}}\n",
        relay_attr("Codeunit::\"Global Triggers\""),
        relay_attr("Codeunit::\"Global Triggers\""),
    );
    let doc = temp_doc(
        BASE_APP,
        r#","preprocessorSymbols":["CLEAN98"]"#,
        &[("a.al", &al)],
        "P T",
    );
    let insert = op(&doc["tables"][0], "insert");
    assert_eq!(
        insert["globalTriggers"]["verdict"], "conditional",
        "{doc:#}"
    );
    assert_ne!(insert["answer"], "runs", "{insert:#}");
}

/// sol r8 P2: a table trigger under a routine-level `#if` its app's symbols
/// do not decide (a compound condition), with ONE copy of the table: a
/// possible trigger (`unknown`), never a definite one.
///
/// DISCRIMINATION (2026-11-26): `possible` requiring several copies again
/// (`copies > 1`) fails it (`runs`).
#[test]
fn an_undecided_trigger_with_one_copy_is_possible() {
    let al = "table 50600 \"P T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n\
#if CLEAN99 or CLEAN97\n    trigger OnInsert()\n    begin\n    end;\n#endif\n}\n";
    let t = temp_answer(r#","preprocessorSymbols":["CLEAN98"]"#, al, "P T");
    let insert = op(&t, "insert");
    assert_eq!(insert["answer"], "unknown", "{insert:#}");
    assert!(
        insert["mayMatch"][0]["why"]
            .as_str()
            .unwrap_or_default()
            .contains("only possibly in the build"),
        "{insert:#}"
    );
}

/// sol r8 P3: two copies of a table extension (complementary whole-object
/// guards), extending R A and R B, each with its OWN field's `OnValidate`
/// (X in the first, Y in the second). A trigger's candidate tables come
/// from the copies holding THAT trigger (exact node id), never another
/// field's trigger of the same name: R B's validate never lists X's trigger.
///
/// DISCRIMINATION (2026-11-27): `node_decls` also taking an extension
/// routine of the same NAME as a declaration of the trigger fails it (R B's
/// validate lists X's trigger).
#[test]
fn an_extension_trigger_target_comes_from_its_own_declaration() {
    let base = "table 50620 \"R A\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n\n\
table 50621 \"R B\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n";
    let ext = |guard: &str, table: &str, field: &str| {
        format!(
            "#if {guard}\ntableextension 50622 \"R Ext\" extends \"{table}\"\n{{\n    fields\n    {{\n        field(50600; {field}; Code[10])\n        {{\n            trigger OnValidate()\n            begin\n            end;\n        }}\n    }}\n}}\n#endif\n"
        )
    };
    let a = ext("CLEAN99", "R A", "X");
    let b = ext("not CLEAN99", "R B", "Y");
    let t = temp_answer_files(
        r#","preprocessorSymbols":["CLEAN98"]"#,
        &[("base.al", base), ("a.al", &a), ("b.al", &b)],
        "R B",
    );
    let text = t["validate"].to_string();
    assert!(!text.contains("\\\"X\\\""), "{t:#}");
}

/// sol r8 P4: three routine-level arms of one setup, `#if (CLEAN97 or
/// CLEAN96)` and `#elif (CLEAN95 or CLEAN94)` (not decided: compound) and a
/// last `#elif CLEAN99` (ruled out: CLEAN99 is not defined), the last being
/// the node's kept location. Two arms decide; the row shows a representative
/// from THEM (the first's line), marked "(one of 2 declarations)", never the
/// ruled-out kept one's line.
#[test]
fn one_of_n_shows_a_deciding_declaration() {
    let attr = "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]";
    let arm = format!(
        "    {attr}\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n"
    );
    let al = format!(
        "{TABLE_P}\ncodeunit 50601 \"P Setup\"\n{{\n\
#if CLEAN97 or CLEAN96\n{arm}#elif CLEAN95 or CLEAN94\n{arm}#elif CLEAN99\n{arm}#endif\n\n\
    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n}}\n"
    );
    let first_line = al[..al.find("local procedure Setup(").unwrap()]
        .matches('\n')
        .count()
        + 1;
    let doc = temp_doc(
        TEMP_APP,
        r#","preprocessorSymbols":["CLEAN98"]"#,
        &[("a.al", &al)],
        "P T",
    );
    let setup = &doc["conditional"][0]["setups"][0];
    assert_eq!(setup["line"], first_line, "{doc:#}");
    assert!(
        setup["routine"]
            .as_str()
            .unwrap_or_default()
            .contains("(one of 2 declarations)"),
        "{setup:#}"
    );
}

/// sol r2 item 5, the whole inventory path: a workspace codeunit that only
/// shares the name `GlobalTriggerManagement` (bound to it, not to the Base
/// Application's codeunit 49) is no global-trigger channel: its setup and
/// runner subscribers make no global trigger.
///
/// DISCRIMINATION (2026-11-25): `channel_of` accepting the written name
/// before the bound identity again fails it (`conditional`, channel 2).
#[test]
fn a_bound_lookalike_codeunit_49_makes_no_global_trigger() {
    let al = format!(
        "table 50610 \"L T\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n\n\
codeunit 50611 GlobalTriggerManagement\n{{\n\
    [IntegrationEvent(false, false)]\n    procedure OnAfterGetDatabaseTableTriggerSetup({SETUP_SIG})\n    begin\n    end;\n\n\
    [IntegrationEvent(false, false)]\n    procedure OnAfterOnDatabaseInsert(RecRef: RecordRef)\n    begin\n    end;\n}}\n\n\
codeunit 50612 \"L Subs\"\n{{\n\
    [EventSubscriber(ObjectType::Codeunit, Codeunit::GlobalTriggerManagement, 'OnAfterGetDatabaseTableTriggerSetup', '', false, false)]\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n\n\
    [EventSubscriber(ObjectType::Codeunit, Codeunit::GlobalTriggerManagement, 'OnAfterOnDatabaseInsert', '', false, false)]\n    local procedure Log(RecRef: RecordRef)\n    begin\n    end;\n}}\n"
    );
    let t = temp_answer("", &al, "L T");
    let insert = op(&t, "insert");
    assert_eq!(insert["globalTriggers"]["verdict"], "off", "{insert:#}");
    assert_eq!(insert["answer"], "none-observed", "{insert:#}");
}

/// sol r9 P2, the symbol-only path: a SYMBOL-ONLY app's public subscriber
/// bound to a custom `GlobalTriggerManagement` (another app's codeunit 49,
/// recorded in the symbols by number, not the Base Application's) beside an
/// unconditional workspace setup for insert. The
/// publisher's identity is resolved before the row counts (the source path's
/// rule): the lookalike's subscriber is no runner, so insert's global
/// trigger is `off`, never `on` / `runs`. Fixture:
/// `tests/fixtures/table-events-lookalike`.
///
/// DISCRIMINATION (2026-11-26): the symbol path passing no binding again
/// (`channel_of(ty, id, &name, None)`, the written name a channel) fails it
/// (`on`, `runs`).
#[test]
fn a_symbol_only_subscriber_to_a_lookalike_is_no_runner() {
    let ws =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/table-events-lookalike/ws");
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table", "--format=json", "--table=K T", "--"])
        .arg(&ws)
        .output()
        .expect("spawn alsem");
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let insert = op(&v["tables"][0], "insert");
    assert_eq!(insert["globalTriggers"]["verdict"], "off", "{v:#}");
    assert_ne!(insert["answer"], "runs", "{insert:#}");
}

/// Fable r9 2(a), the per-copy rule's "every copy": an unconditional
/// setup, and the insert runner in two copies of its codeunit (two files,
/// complementary whole-object guards).
///
/// "may compile": the runner unguarded in a.al's copy (`#if not CLEAN99`,
/// compiled: IN), and b.al's copy (`#if CLEAN99` in a file with its own
/// `#define`, so not decided) declaring no runner (OUT). Whichever copy
/// compiles decides, so the runner only MAY run: `conditional`, never `on`.
///
/// "decided" (ENG-652): the runner unguarded in a.al's copy under `#if
/// CLEAN99` (not compiled), and under a routine-level `#if CLEAN99` in b.al's
/// compiled copy: no compiled copy runs it, so insert's trigger is `off`.
///
/// DISCRIMINATION (2026-11-27, re-made 2026-12-17 on "may compile"):
/// `NodeDecls::presence` taking ANY copy IN as `Yes` (`any` for `all`) fails
/// it (`on`).
#[test]
fn a_runner_in_only_one_compiled_copy_only_may_run() {
    let setup = format!(
        "{TABLE_P}\ncodeunit 50601 \"P Setup\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n}}\n"
    );
    let run = "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]\n    local procedure Run(RecRef: RecordRef)\n    begin\n    end;\n";
    let may = (
        format!("#if not CLEAN99\ncodeunit 50602 \"P Run\"\n{{\n{run}}}\n#endif\n"),
        "#define UNDECIDED\n#if CLEAN99\ncodeunit 50602 \"P Run\"\n{\n}\n#endif\n".to_string(),
        "conditional",
    );
    let decided = (
        format!("#if CLEAN99\ncodeunit 50602 \"P Run\"\n{{\n{run}}}\n#endif\n"),
        format!(
            "#if not CLEAN99\ncodeunit 50602 \"P Run\"\n{{\n#if CLEAN99\n{run}#endif\n}}\n#endif\n"
        ),
        "off",
    );
    for (case, (a, b, want)) in [("may compile", may), ("decided", decided)] {
        let t = temp_answer_files(
            r#","preprocessorSymbols":["CLEAN98"]"#,
            &[("base.al", &setup), ("a.al", &a), ("b.al", &b)],
            "P T",
        );
        let insert = op(&t, "insert");
        assert_eq!(
            insert["globalTriggers"]["verdict"], want,
            "{case}: {insert:#}"
        );
        assert_ne!(insert["answer"], "runs", "{case}: {insert:#}");
    }
}

/// Fable r9 2(b), the symbol path's unbound publisher: the workspace
/// declares its own codeunit 49 beside TE Lookalike's (both not the Base
/// Application's), so the symbol-only subscriber's publisher `49` resolves
/// to no ONE codeunit. As on the source path, an unbound codeunit 49 is a
/// possible match (an unreadable entry), never a definite runner: insert's
/// global trigger is `unknown`, not `on`.
///
/// DISCRIMINATION (2026-11-27): the symbol path keeping an unbound codeunit
/// 49 as a definite row again (no unbound-`GlobalTriggerManagement` branch)
/// fails it (`on`).
#[test]
fn a_symbol_only_subscriber_to_an_unbound_codeunit_49_is_possible() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e1670000-0000-0000-0000-0000000000f3","name":"TE Unbound","publisher":"probe","version":"1.0.0.0","platform":"28.0.0.0","runtime":"16.0","idRanges":[{"from":1,"to":50799}],"dependencies":[{"id":"e1670000-0000-0000-0000-0000000000b1","name":"TE Lookalike","publisher":"probe","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::create_dir(dir.path().join(".alpackages")).unwrap();
    let pkg = "probe_TE Lookalike_1.0.0.0.app";
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/table-events-lookalike/ws/.alpackages")
            .join(pkg),
        dir.path().join(".alpackages").join(pkg),
    )
    .unwrap();
    let al = format!(
        "{TABLE_P}\ncodeunit 50601 \"P Setup\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]\n    local procedure Setup({SETUP_SIG})\n    begin\n        OnDatabaseInsert := true;\n    end;\n}}\n\ncodeunit 49 GlobalTriggerManagement\n{{\n}}\n"
    );
    std::fs::write(dir.path().join("a.al"), al).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table", "--format=json", "--table=P T", "--"])
        .arg(dir.path())
        .output()
        .expect("spawn alsem");
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    let insert = op(&v["tables"][0], "insert");
    assert_eq!(insert["globalTriggers"]["verdict"], "unknown", "{v:#}");
    assert_ne!(insert["answer"], "runs", "{insert:#}");
}
