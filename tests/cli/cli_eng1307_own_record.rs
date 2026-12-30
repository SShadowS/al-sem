//! ENG-1307: a procedure of a table, a page or an extension of one declares its own `Rec` or `xRec` in one build only.
//! In the other build the name is the object's record, so no answer about the procedure is a `no`; a `yes` stays,
//! because one build does it.
//!
//! The programs stand in `tests/fixtures/eng1307-own-record/`. Every one compiles with alc 18.0.41, with and without
//! `OLD`. A procedure's name is its row and its object: `Tmp` + `InTable`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const OBJECTS: [(&str, &str); 5] = [
    ("Table", "InTable"),
    ("Page", "OnPage"),
    ("Page", "OnWork"),
    ("PageExtension", "InMore"),
    ("TableExtension", "InTableMore"),
];

fn program(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/eng1307-own-record")
        .join(name)
}

/// The answers of `prove` to `(routine, question)`, all from one `alsem batch`.
fn answers(name: &str, asked: &[(String, String)]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let ws = program(name);
    let jobs: Vec<Value> = (asked.iter())
        .map(|(routine, question)| {
            let mut argv = vec!["prove", ws.to_str().unwrap(), routine, question];
            if question.starts_with("callers-") {
                argv.push("--no-dependents");
            }
            argv.extend(["--format", "json"]);
            json!({ "argv": argv })
        })
        .collect();
    let manifest = dir.path().join("jobs.json");
    std::fs::write(&manifest, json!({ "jobs": jobs }).to_string()).unwrap();
    // `prove` exits with 2 for an `unknown`, so the answers are checked, not the code.
    crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .arg("batch")
        .arg(&manifest)
        .arg("--out-dir")
        .arg(dir.path())
        .output()
        .unwrap();
    (0..asked.len())
        .map(|i| {
            let text = std::fs::read(dir.path().join(format!("0.{i}.stdout"))).unwrap();
            let v: Value =
                serde_json::from_slice(&text).unwrap_or_else(|e| panic!("{:?}: {e}", asked[i]));
            v["payload"]["result"]["answer"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// Asks `(row, table, answer)` in each of the five objects and compares all answers at once.
fn check(name: &str, of: [&str; 5], rows: &[(&str, &str, &str)]) {
    let mut want: Vec<(String, &str, String)> = Vec::new();
    for &(row, table, answer) in rows {
        for ((kind, end), object) in OBJECTS.iter().zip(of) {
            let routine = format!("{kind} \"{object}\"::{row}{end}");
            want.push((routine, table, answer.to_string()));
        }
    }
    let asked: Vec<(String, String)> = (want.iter())
        .map(|(r, t, _)| (r.clone(), format!("writes-table:{t}")))
        .collect();
    let got: Vec<(String, &str, String)> = (want.iter().zip(answers(name, &asked)))
        .map(|((r, t, _), a)| (r.clone(), *t, a))
        .collect();
    assert_eq!(got, want);
}

const BOWLS: [&str; 5] = [
    "Bowl",
    "Bowl Card",
    "Bowl Work",
    "Bowl Card More",
    "Bowl More",
];
const TUBS: [&str; 5] = ["Tub", "Tub Card", "Tub Work", "Tub Card More", "Tub More"];

/// `Loc`: a stored `Rec` of the same table. `Oth`: one of another table, which the other build doesn't write, so the
/// `yes` is about one build. The table that no build writes (`Tmp`, `Loc` and `XTmp` for Cup) is `unknown` too, where a
/// `no` would be right: the mark is on the whole procedure.
#[test]
fn a_rec_that_one_build_declares_rules_nothing_out() {
    check(
        "rows",
        BOWLS,
        &[
            ("Tmp", "Bowl", "unknown"),
            ("Tmp", "Cup", "unknown"),
            ("Oth", "Bowl", "unknown"),
            ("Oth", "Cup", "yes"),
            ("Loc", "Bowl", "yes"),
            ("Loc", "Cup", "unknown"),
            ("XTmp", "Bowl", "unknown"),
            ("XTmp", "Cup", "unknown"),
            ("XOth", "Bowl", "unknown"),
            ("XOth", "Cup", "yes"),
        ],
    );
}

/// The same declaration, or another one, in every build.
#[test]
fn a_rec_that_every_build_declares_keeps_its_firm_answers() {
    check(
        "rows",
        BOWLS,
        &[
            ("AllTmp", "Bowl", "no"),
            ("AllTmp", "Cup", "no"),
            ("AllOth", "Bowl", "no"),
            ("AllOth", "Cup", "yes"),
            ("Arms", "Bowl", "no"),
            ("Arms", "Cup", "no"),
        ],
    );
    check(
        "calls",
        TUBS,
        &[
            ("BothStored", "Tub", "yes"),
            ("BothStored", "Note Log", "yes"),
            ("BothTemp", "Tub", "no"),
            ("BothTemp", "Note Log", "no"),
            ("XBothStored", "Tub", "yes"),
            ("XBothTemp", "Tub", "no"),
        ],
    );
}

/// What runs on the object's record in the other build: its table's trigger (`Trig`) and procedure (`Call`), and a
/// subscriber that leaves for a temporary record (`TmpSub`). `Par`: a parameter that one build has.
#[test]
fn what_runs_on_the_objects_record_in_the_other_build_is_not_ruled_out() {
    check(
        "calls",
        TUBS,
        &[
            ("Trig", "Mark Log", "unknown"),
            ("Call", "Mark Log", "unknown"),
            ("XTrig", "Mark Log", "unknown"),
            ("XCall", "Mark Log", "unknown"),
            ("TmpSub", "Note Log", "unknown"),
            ("XTmpSub", "Note Log", "unknown"),
            ("Par", "Tub", "unknown"),
            ("Par", "Mug", "yes"),
        ],
    );
}

/// The record goes on to a parameter declared `temporary` that is written, and then `Bell…` runs. `One`: temporary in
/// one build only. `Every`: in each. `Plain`: the object's own record.
#[test]
fn a_rec_handed_on_is_temporary_only_where_every_build_says_so() {
    let asked = [
        ("OneRecInTable", "unknown"),
        ("OnexRecInTable", "unknown"),
        ("EveryRecInTable", "no"),
        ("EveryxRecInTable", "no"),
        ("PlainRecInTable", "unknown"),
        ("PlainxRecInTable", "unknown"),
        ("OneRecOnPage", "unknown"),
        ("OnexRecOnPage", "unknown"),
        ("EveryRecOnPage", "no"),
        ("EveryxRecOnPage", "no"),
        // Declared stored in one build, and the object's stored record in the other.
        ("KeptRecOnPage", "yes"),
        ("PlainRecOnPage", "yes"),
        ("PlainxRecOnPage", "unknown"),
    ];
    let questions = asked.map(|(r, _)| {
        (
            format!("Codeunit \"Tub Help\"::Bell{r}"),
            "callers-have-pending-writes".to_string(),
        )
    });
    let got = answers("handed", &questions);
    let got: Vec<(&str, &str)> = (asked.iter().zip(&got)).map(|(q, a)| (q.0, &**a)).collect();
    assert_eq!(got, asked);
}

/// The same record raised to a `local` event: its subscriber writes it. `Given`: in one build the return value is `Rec`, a
/// record of another table. The codeunit's `Rec` is its own global, so a local one in one build changes nothing there.
#[test]
fn a_rec_raised_to_an_event_is_temporary_only_where_every_build_says_so() {
    let asked = [
        ("Codeunit Keg Ear::HearOneInTable", "Keg", "unknown"),
        ("Codeunit Keg Ear::HearEveryInTable", "Keg", "no"),
        ("Codeunit Keg Ear::HearOneOnPage", "Keg", "unknown"),
        ("Codeunit Keg Ear::HearEveryOnPage", "Keg", "no"),
        ("Codeunit Keg Pool::Own", "Keg", "no"),
        ("Table Keg::Given", "Keg", "unknown"),
        // Right is `no`: each build has the parameter `Rec`. The header varies in another place.
        ("Table Keg::Wide", "Keg", "unknown"),
        // A `RecordRef` handed over: of which table isn't known.
        ("Table Keg::Lent", "Keg Log", "unknown"),
        // Right is `yes`, and ENG-1317 mends it: a return value `xRec` is taken for the object's own record.
        ("Table Keg::Back", "Keg Log", "no"),
    ];
    let questions = asked.map(|(r, t, _)| (r.to_string(), format!("writes-table:{t}")));
    let got = answers("events", &questions);
    let got: Vec<(&str, &str)> = (asked.iter().zip(&got)).map(|(q, a)| (q.0, &**a)).collect();
    assert_eq!(got, asked.map(|(r, _, a)| (r, a)));
}

/// The procedures with a loop that d1 reports.
fn loops(name: &str) -> Vec<String> {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .arg("analyze")
        .arg(program(name))
        .args(["--detector", "d1-db-op-in-loop", "--format", "json"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut got: Vec<String> = (v["payload"]["findings"].as_array().unwrap().iter())
        .map(|f| {
            f["primaryLocation"]["routineName"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    got.sort_unstable();
    got
}

/// The same record handed to a `local` procedure that writes it in a loop. `LoopKept`: declared stored in one build.
/// `LoopExtra`: the extension's base varies too.
#[test]
fn d1_leaves_out_a_loop_on_a_rec_only_where_every_build_says_temporary() {
    assert_eq!(loops("events"), ["LoopExtra", "LoopKept", "LoopOne"]);
}

/// Two apps have the page that the extension names, and that is the one reason its procedures keep. So d1 reports
/// `LoopEvery` too, though that `Rec` is temporary in each build; the record with another name (`LoopKeep`) it leaves out.
#[test]
fn a_shared_base_name_does_not_hide_that_a_rec_varies() {
    assert_eq!(loops("shared"), ["LoopEvery", "LoopOne"]);
}

/// The triggers of a request page, its field and its action, in a report and an XmlPort. `Every`: the report's own code.
#[test]
fn a_request_pages_trigger_has_a_record_too() {
    let asked = [
        ("Report Pan List::OnValidate", "unknown"),
        ("Report Pan List::OnAction", "unknown"),
        ("Report Pan List::OnOpenPage", "unknown"),
        ("Report Pan List::OnClosePage", "no"),
        ("Report Pan List::Every", "no"),
        ("XmlPort Pan Port::OnOpenPage", "unknown"),
    ];
    let questions = asked.map(|(r, _)| (r.to_string(), "writes-table:Pan".to_string()));
    let got = answers("request", &questions);
    let got: Vec<(&str, &str)> = (asked.iter().zip(&got)).map(|(q, a)| (q.0, &**a)).collect();
    assert_eq!(got, asked);
}

/// `Tub Extra` extends another page in each build, which is a mark of its own on its procedures only.
#[test]
fn an_extension_whose_base_varies_takes_no_mark_away() {
    let asked = [("One", "unknown"), ("Every", "no")];
    let questions = asked.map(|(r, _)| (format!("Table Tub::{r}"), "writes-table:Tub".to_string()));
    assert_eq!(answers("beside", &questions), asked.map(|(_, a)| a));
}

/// `xRec` is a `RecordRef` of the procedure's own here: it writes the table it opens. `RefOne`: in one build only, so
/// for the object's table al-sem says `unknown` where `yes` is right (ENG-1317).
#[test]
fn an_xrec_that_is_a_record_ref_is_not_the_objects_record() {
    check(
        "rows",
        BOWLS,
        &[("Ref", "Bowl", "no"), ("Ref", "Cup", "yes")],
    );
    check(
        "calls",
        TUBS,
        &[("RefOne", "Mug", "yes"), ("RefOne", "Tub", "unknown")],
    );
}

/// A codeunit with `TableNo` has its record only in `OnRun`, which can't declare a `Rec` (AL0121).
#[test]
fn a_codeunit_with_a_table_keeps_its_firm_answers() {
    let asked = [
        ("BothStoredInRun", "yes"),
        ("BothTempInRun", "no"),
        ("OnRun", "yes"),
    ];
    let questions = asked.map(|(r, _)| {
        (
            format!("Codeunit \"Tub Run\"::{r}"),
            "writes-table:Tub".to_string(),
        )
    });
    assert_eq!(answers("calls", &questions), asked.map(|(_, a)| a));
}
