//! ENG-674: `R.SaveAsPdf(..)` on a report binds the platform method (which runs the report: its
//! dataset and triggers) or a declared procedure of that name by AL's overload rule
//! (`resolver::run_by_other_name_binding`). The rule counted a procedure in no build of the call,
//! so it could hide the platform method, drop the run, and `prove` answered a false `no`.
//!
//! alc 18.0.41 (`/work/.al-sem/engine-notes/eng674/alc/RESULTS.md`, OnPrem target: `SaveAsPdf`
//! is an OnPrem built-in), each call under `#if not FEATURE`, FEATURE in no app.json:
//! - C3: `#if FEATURE procedure SaveAsPdf(C: Code[20])`, the file sets no symbols, a `Code[20]`
//!   argument: the built-in binds (with the procedure there, its exact type wins: C1);
//! - C2: the same in a file with `#define OTHER`: the built-in (`#define FEATURE`: the
//!   procedure), which the engine cannot tell apart (ENG-660);
//! - N1/N2: `SaveAsPdf(N: Integer)` called with an Integer: the procedure when there; absent,
//!   nothing takes the call (AL0133);
//! - T1: a `SaveAsPdf(T: Text)` in every build loses to the built-in.
//! - TC2: `SaveAsPdf(V: Variant)` in a `#define OTHER` file, a `TextConst` argument: the built-in
//!   takes it (TC1: and beats the Variant procedure when there);
//! - Q3: a query's `#if FEATURE procedure Open()`, the file sets no symbols: `Q.Open()` binds the
//!   built-in and opens the query (Q1: with the procedure there, it binds, AL0524).
//!
//! Discrimination (each break made by hand, run, restored; red, then green again):
//! - the `routine_outside_call_build` filter on the procedures off: C3 reads `unknown, unknown`;
//! - the second decision off (return the binding with every procedure): C2 reads `no, yes`;
//! - `ruled_out` forced false: N1 reads `unknown, unknown`;
//! - ENG-662's G4 report/page gate without its run-method skip: N1 reads `unknown, unknown`
//!   (G4 turned the run binding's procedure into `BuildUnsure`);
//! - `arg_dispatch::base_keyword` without its `textconst` -> `label` mapping: TC reads `no, yes`.
//!
//! Each report's dataitem writes `E Run <row>` (the run) and its procedure `E Proc <row>`.

use std::path::Path;
use std::process::Command;

/// One report per row: `define` heads its file, `param` is its procedure's parameter, under
/// `#if FEATURE` when `conditional`.
fn report(id: u32, row: &str, define: &str, param: &str, conditional: bool) -> String {
    let (open, close) = if conditional {
        ("#if FEATURE\n", "#endif\n")
    } else {
        ("", "")
    };
    format!(
        r#"{define}
report {id} "E Rep {row}"
{{
    ProcessingOnly = true;
    dataset
    {{
        dataitem(D; "E Tab")
        {{
            trigger OnPreDataItem()
            var
                L: Record "E Run {row}";
            begin
                L.Insert();
            end;
        }}
    }}
{open}    procedure SaveAsPdf({param}): Guid
    var
        L: Record "E Proc {row}";
    begin
        L.Insert();
    end;
{close}}}
"#
    )
}

const CALLER: &str = r#"table 50740 "E Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50741 "E Caller"
{
    procedure GoC3()
    var
        R: Report "E Rep C3";
        C: Code[20];
    begin
#if not FEATURE
        R.SaveAsPdf(C);
#endif
    end;

    procedure GoC2()
    var
        R: Report "E Rep C2";
        C: Code[20];
    begin
#if not FEATURE
        R.SaveAsPdf(C);
#endif
    end;

    procedure GoN1()
    var
        R: Report "E Rep N1";
        N: Integer;
    begin
#if not FEATURE
        R.SaveAsPdf(N);
#endif
    end;

    procedure GoT1()
    var
        R: Report "E Rep T1";
    begin
        R.SaveAsPdf('x');
    end;

    procedure GoTC()
    var
        R: Report "E Rep TC";
        Path: TextConst ENU = 'out.pdf';
    begin
#if not FEATURE
        R.SaveAsPdf(Path);
#endif
    end;

    procedure GoQ3()
    var
        Q: Query "E Q Q3";
    begin
#if not FEATURE
        Q.Open();
#endif
    end;
}
"#;

/// Q3: a query whose `OnBeforeOpen` writes `E Run Q3` and whose `#if FEATURE procedure Open()`
/// writes `E Proc Q3`; its file sets no symbols.
const QUERY_Q3: &str = r#"query 50746 "E Q Q3"
{
    elements
    {
        dataitem(D; "E Tab") { column(K; K) { } }
    }
    trigger OnBeforeOpen()
    var
        L: Record "E Run Q3";
    begin
        L.Insert();
    end;
#if FEATURE
    procedure Open(): Guid
    var
        L: Record "E Proc Q3";
    begin
        L.Insert();
    end;
#endif
}
"#;

const ROWS: &[&str] = &["C3", "C2", "N1", "T1", "TC", "Q3"];

fn alsem(cwd: &Path, args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(cwd)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// `prove <routine> writes-table:<table>` for each case, in workspace `ws` under `root`.
fn answers(root: &Path, cases: &[(&str, &str)]) -> Vec<String> {
    let inv = alsem(
        root,
        &["fingerprint", "ws", "--inventory-only", "--format", "json"],
    );
    cases
        .iter()
        .map(|(routine, table)| {
            let id = inv["payload"]["routineInventory"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["routineName"] == *routine)
                .unwrap_or_else(|| panic!("precondition: {routine} is in the inventory"))
                ["stableRoutineId"]
                .as_str()
                .unwrap()
                .to_string();
            let writes = format!("writes-table:{table}");
            let answer = alsem(root, &["prove", "ws", &id, &writes, "--deterministic"]);
            answer["payload"]["result"]["answer"]
                .as_str()
                .unwrap_or_else(|| panic!("an answer: {answer:#}"))
                .to_string()
        })
        .collect()
}

fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e674e674-0000-4000-8000-000000000674","name":"ENG674","publisher":"t","version":"1.0.0.0","target":"OnPrem"}"#,
    )
    .unwrap();
    let mut logs = String::new();
    for (i, row) in ROWS.iter().enumerate() {
        for (j, kind) in ["Run", "Proc"].iter().enumerate() {
            let id = 50750 + 2 * i as u32 + j as u32;
            logs.push_str(&format!(
                "table {id} \"E {kind} {row}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
            ));
        }
    }
    let files = [
        ("c.al", CALLER.to_string()),
        ("logs.al", logs),
        ("c3.al", report(50742, "C3", "", "C: Code[20]", true)),
        (
            "c2.al",
            report(50743, "C2", "#define OTHER", "C: Code[20]", true),
        ),
        (
            "n1.al",
            report(50744, "N1", "#define OTHER", "N: Integer", true),
        ),
        ("t1.al", report(50745, "T1", "", "T: Text", false)),
        (
            "tc.al",
            report(50747, "TC", "#define OTHER", "V: Variant", true),
        ),
        ("q3.al", QUERY_Q3.to_string()),
    ];
    for (file, text) in files {
        std::fs::write(ws.join("src").join(file), text).unwrap();
    }
    t
}

/// C3: the procedure is in no build of the call, so the built-in binds and runs the report.
/// Before ENG-674 (master ff6e8dd89) the absent procedure's exact `Code[20]` won the pick:
/// `E Run C3` read a false `no` (and `E Proc C3` `yes`).
#[test]
fn a_procedure_in_no_build_leaves_the_platform_run() {
    let t = workspace();
    let got = answers(t.path(), &[("GoC3", "E Run C3"), ("GoC3", "E Proc C3")]);
    assert_eq!(got, ["yes", "no"], "GoC3");
}

/// C2: the procedure may be absent (its file sets its own symbols); with it the procedure binds,
/// without it the built-in: both readings stand.
#[test]
fn a_maybe_absent_procedure_leaves_both_readings() {
    let t = workspace();
    let got = answers(t.path(), &[("GoC2", "E Run C2"), ("GoC2", "E Proc C2")]);
    assert_eq!(got, ["unknown", "unknown"], "GoC2");
}

/// N1: the built-in cannot take an Integer (AL0133 without the procedure), so the maybe-absent
/// procedure is the only reading of compiling code and binds; ENG-662's G4 gate leaves that
/// binding standing. T1 (control): alc binds the built-in over a same-parameter `Text`
/// procedure in every build, but the pick ties the two `Text`s and reads the honest `unknown`,
/// as master ff6e8dd89 does (not ENG-674's case; card ENG-680).
#[test]
fn a_maybe_absent_procedure_with_no_rival_binds_and_a_text_tie_stays_unknown() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("GoN1", "E Proc N1"),
            ("GoN1", "E Run N1"),
            ("GoT1", "E Run T1"),
            ("GoT1", "E Proc T1"),
        ],
    );
    assert_eq!(got, ["yes", "no", "unknown", "unknown"], "GoN1, GoT1");
}

/// TC: a `TextConst` argument is text to the built-in (alc TC2), so it does not rule the built-in
/// out, and the maybe-absent `Variant` procedure leaves both readings. Before sol's r1 fix the
/// engine typed it `textconst`, outside the text family: the built-in looked ruled out and the
/// Variant procedure bound definitely (`E Run TC` a false `no`).
#[test]
fn a_text_constant_keeps_the_platform_method_as_a_reading() {
    let t = workspace();
    let got = answers(t.path(), &[("GoTC", "E Run TC"), ("GoTC", "E Proc TC")]);
    assert_eq!(got, ["unknown", "unknown"], "GoTC");
}

/// Q3: a query's `Open()` in no build of the call leaves the built-in, which opens the query and
/// runs its `OnBeforeOpen`. Master ff6e8dd89 read both `unknown` (the pick has no argument to
/// decide by).
#[test]
fn a_query_open_procedure_in_no_build_leaves_the_platform_open() {
    let t = workspace();
    let got = answers(t.path(), &[("GoQ3", "E Run Q3"), ("GoQ3", "E Proc Q3")]);
    assert_eq!(got, ["yes", "no"], "GoQ3");
}
