//! ENG-1040: every command that shows a routine's effects, on a write that is settled, one that is
//! ruled out and one that is not settled: no command says "no" or "ruled out" of the last, and none
//! counts it. (`impact`'s words: `engine::impact::delta_tests`, `render_tests`.)
//!
//! Runs the shipped binary.

use serde_json::Value;

use crate::cli_eng762_configured_readers::alsem;
use crate::cli_eng1040_farther_call::workspace;

const READERS: &str = r#"codeunit 50116 "Readers"
{
    procedure Settled()
    begin
        Farther();
    end;

    procedure RuledOut()
    begin
        Near(false, 1);
    end;

    procedure NotSettled()
    begin
        Near(false, 1);
        Farther();
    end;

    local procedure Near(Direct: Boolean; Rounds: Integer)
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        if Rounds > 0 then
            Near(Direct, Rounds - 1);
        if Direct then
            StockPoster.PostNow();
    end;

    local procedure Farther()
    var
        StockPoster: Codeunit "Stock Poster";
    begin
        StockPoster.PostLater();
    end;

}
"#;

/// The answer line, then the section on library writes.
const NO: &str = "writes: no (every candidate decided)";
const NO_BEYOND: &str = "writes beyond dependency calls: no (every candidate decided";
const OPEN_BEYOND: &str = "writes beyond dependency calls: none observed (1 write not settled";
const SOME_BEYOND: &str = "writes beyond dependency calls (1 table";
const APART: &str = "which does not directly persist them, apart from what is not settled)";
const NAMED: &str = "not settled: DB_INSERT Stock Entry";

/// Per routine what each command says (`+`) and must not say (`-`).
const TEXTS: &[(&str, &str, &[&str], &[&str])] = &[
    (
        "explain",
        "Settled",
        &[SOME_BEYOND],
        &["not settled", NO_BEYOND],
    ),
    (
        "explain",
        "RuledOut",
        &[NO, NO_BEYOND, "literal arguments rule out: 1 table ("],
        &["not settled"],
    ),
    (
        "explain",
        "NotSettled",
        &[
            OPEN_BEYOND,
            APART,
            NAMED,
            "not settled: 2 more effects",
            // The nearer call's error row; its write and its event are not settled.
            "literal arguments rule out: 0 tables (1 effect row)",
        ],
        &[NO, NO_BEYOND],
    ),
    (
        "effects",
        "Settled",
        &[SOME_BEYOND],
        &["not settled", NO_BEYOND],
    ),
    ("effects", "RuledOut", &[NO_BEYOND], &["not settled"]),
    ("effects", "NotSettled", &[OPEN_BEYOND, NAMED], &[NO_BEYOND]),
    (
        "digest",
        "Settled",
        &["Stock Entry"],
        &["not settled", "writes: no"],
    ),
    ("digest", "RuledOut", &[], &["not settled"]),
    (
        "digest",
        "NotSettled",
        &[NAMED],
        &["writes: no;", NO_BEYOND],
    ),
];

fn run(command: &str, ws: &str, routine: &str, format: &str) -> String {
    let routine = format!("Readers::{routine}");
    let mut args = match command {
        "explain" => vec!["explain", ws, "--routine", &routine],
        "effects" => vec!["query", "effects", "--routine", &routine, ws],
        "digest" => vec!["digest", ws, "--routine", &routine],
        _ => unreachable!(),
    };
    args.extend(["--format", format]);
    alsem(&args)
}

fn readers() -> (tempfile::TempDir, String) {
    let (t, ws) = workspace();
    std::fs::write(t.path().join("app/src/Readers.al"), READERS).unwrap();
    (t, ws)
}

/// Every value under `key`, anywhere.
fn all<'v>(v: &'v Value, key: &str, out: &mut Vec<&'v Value>) {
    match v {
        Value::Object(o) => {
            out.extend(o.get(key));
            o.values().for_each(|v| all(v, key, out));
        }
        Value::Array(a) => a.iter().for_each(|v| all(v, key, out)),
        _ => {}
    }
}

#[test]
fn no_text_says_no_of_what_is_not_settled() {
    let (_t, ws) = readers();
    let mut wrong = Vec::new();
    for (command, routine, says, never) in TEXTS {
        let text = run(command, &ws, routine, "human");
        let missing = says.iter().filter(|s| !text.contains(**s));
        let said = never.iter().filter(|s| text.contains(**s));
        let bad: Vec<String> = missing
            .map(|s| format!("lacks {s:?}"))
            .chain(said.map(|s| format!("says {s:?}")))
            .collect();
        if !bad.is_empty() {
            wrong.push(format!(
                "== {command} {routine}: {}\n{text}",
                bad.join(", ")
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn no_json_says_no_of_what_is_not_settled() {
    let (_t, ws) = readers();
    let mut wrong = Vec::new();
    for command in ["explain", "effects", "digest"] {
        for routine in ["Settled", "RuledOut", "NotSettled"] {
            let doc: Value = serde_json::from_str(&run(command, &ws, routine, "json")).unwrap();
            let get = |key: &str| {
                let mut out = Vec::new();
                all(&doc, key, &mut out);
                out
            };
            let open = routine == "NotSettled";
            // The rows: a list on the entry (a number is the count beside the totals).
            let listed = get("notSettled").iter().any(|v| v.is_array());
            if listed != open {
                wrong.push(format!("{command} {routine}: notSettled listed: {listed}"));
            }
            // Each names the other call, at its place.
            let call = READERS.lines().position(|l| l.contains("PostLater"));
            let call = call.expect("precondition: the other call") + 1;
            for n in get("notSettled").iter().filter_map(|v| v.as_array()) {
                for n in n {
                    let detail = n["detail"].as_str().unwrap_or_default();
                    if n["at"]["line"] != call || !detail.contains("PostLater") {
                        wrong.push(format!("{command} {routine}: line {call}: {n}"));
                    }
                }
            }
            for v in get("literalDeadTables") {
                if v.as_u64() == Some(1) && routine != "RuledOut" {
                    wrong.push(format!("{command} {routine}: counted as ruled out"));
                }
            }
            for v in get("beyondDependencyCalls") {
                if let Some(i) = v.get("inventory") {
                    let exhaustive = i == "exhaustive";
                    if exhaustive == open {
                        wrong.push(format!("{command} {routine}: {v}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
