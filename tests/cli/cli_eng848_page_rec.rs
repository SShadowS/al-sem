//! ENG-848: a page with `SourceTableTemporary = true` calls a procedure of its table on its own record
//! (`Rec.Fill()`), and `Fill` writes that record: only the temporary copy changes, so the page writes no table.
//! What `Fill` writes elsewhere still counts, and so does a `Rec` that isn't surely the page's.
//!
//! The programs stand in `tests/fixtures/eng848-page-rec/`. Every one compiles with alc 18.0.41.

use std::path::{Path, PathBuf};

use serde_json::Value;

fn program(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/eng848-page-rec")
        .join(name)
}

fn alsem(args: &[&str], ws: &Path, more: &[&str]) -> Value {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .arg(ws)
        .args(more)
        .args(["--format", "json"])
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{more:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

/// Asks each `(routine, table, answer)` of one program, and compares all answers at once.
fn check(name: &str, cases: &[(&str, &str, &str)]) {
    let ws = program(name);
    let got: Vec<(&str, &str, String)> = (cases.iter())
        .map(|&(routine, table, _)| {
            let v = alsem(
                &["prove"],
                &ws,
                &[routine, &format!("writes-table:{table}")],
            );
            let answer = v["payload"]["result"]["answer"].as_str();
            (routine, table, answer.unwrap_or("none").to_string())
        })
        .collect();
    let want: Vec<(&str, &str, String)> = (cases.iter())
        .map(|&(r, t, a)| (r, t, a.to_string()))
        .collect();
    assert_eq!(got, want);
}

/// The procedures in which d1 reports a loop.
fn d1_loops(name: &str) -> Vec<String> {
    let v = alsem(
        &["analyze"],
        &program(name),
        &["--detector", "d1-db-op-in-loop"],
    );
    (v["payload"]["findings"].as_array().unwrap().iter())
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap().into())
        .collect()
}

#[test]
fn a_table_procedure_on_a_temporary_pages_rec_writes_only_the_temporary_copy() {
    check(
        "shapes",
        &[
            ("Page Crate Work::Plain", "Crate", "no"),
            ("Page Crate Work::ByVar", "Crate", "no"),
            // Through a second procedure of the table that is called without `Rec.`.
            ("Page Crate Work::InSteps", "Crate", "no"),
            ("Page Crate Work::Before", "Crate", "no"),
            ("PageExtension Crate Work More::PlainToo", "Crate", "no"),
            ("Page Keg Work::Plain", "Keg", "no"),
            ("Page Keg Work::Quietly", "Shelf Line", "no"),
            ("Page Drum Work::Plain", "Drum", "no"),
        ],
    );
}

/// `Many` runs the same loop on the temporary page.
#[test]
fn d1_reports_the_loop_only_on_the_stored_page() {
    assert_eq!(d1_loops("shapes"), ["ManyStored"]);
}

#[test]
fn what_the_procedure_writes_elsewhere_still_counts() {
    check(
        "shapes",
        &[
            // A parameter without `var` is a stored copy of the temporary record.
            ("Page Crate Work::ByCopy", "Crate", "yes"),
            ("PageExtension Crate Work More::ByCopyToo", "Crate", "yes"),
            // The procedure's own stored record of the same table.
            ("Page Crate Work::Other", "Crate", "yes"),
            // A stored `Rec` or `xRec` that the page's procedure declares.
            ("Page Crate Work::OwnRec", "Crate", "yes"),
            ("Page Crate Work::OwnBefore", "Crate", "yes"),
            // Under a `with`, al-sem takes no name for the page's record.
            ("Page Crate Work::UnderWith", "Crate", "unknown"),
            // The table's `OnInsert` and an event subscriber run for a temporary record too.
            ("Page Keg Work::Plain", "Shelf Line", "yes"),
            ("Page Drum Work::Plain", "Shelf Line", "yes"),
            // The page is stored, or stored in one of the builds.
            ("Page Crate List::Plain", "Crate", "yes"),
            ("Page Crate Either::Plain", "Crate", "yes"),
        ],
    );
}

/// `Plain` fills only the page's temporary record, `ByCopy` a stored copy of it.
#[test]
fn the_other_commands_leave_out_the_temporary_copy_too() {
    let says = |command: &[&str], routine: &str, what: &str| {
        let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
            .args(command)
            .arg(program("shapes"))
            .args(["--routine", &format!("Page Crate Work::{routine}")])
            .args(["--format", "human"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(text.contains("Crate Work"), "{command:?} {routine}: {text}");
        text.contains(what)
    };
    for (command, what) in [
        (&["digest"][..], "may write 1 table"),
        (&["explain"], "may write 1 table"),
        (&["impact"], "may write Crate"),
        (&["query", "effects"], "writes that may persist (1 table)"),
    ] {
        let got = ["Plain", "ByCopy"].map(|routine| says(command, routine, what));
        assert_eq!(got, [false, true], "{command:?}");
    }
}

/// The subscriber leaves for a temporary record, but in one build only with a second condition.
#[test]
fn a_subscriber_whose_guard_depends_on_the_build_still_writes() {
    check(
        "guard",
        &[
            ("Page Temp Page::Calls", "Log", "yes"),
            ("Page Temp Page::CallsBare", "Log", "yes"),
            ("Page Temp Page::Direct", "Log", "yes"),
            ("Codeunit Temp Var::Calls", "Log", "yes"),
            ("Page Stored Page::Calls", "Log", "yes"),
        ],
    );
}

/// Both `#if` arms declare a stored `Rec` that al-sem doesn't list: `Rec.Fill()` is not on the page's record.
#[test]
fn a_rec_that_the_procedure_may_declare_itself_is_not_the_pages() {
    check("split", &[("Page HP::Loop", "HT", "yes")]);
}

#[test]
fn d1_keeps_the_loop_over_a_rec_that_the_procedure_may_declare_itself() {
    assert_eq!(d1_loops("split"), ["Loop"]);
}
