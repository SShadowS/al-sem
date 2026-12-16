//! ENG-653: a call's build narrows its overloads, and drops a page's or report's procedure,
//! only where the candidate and the call read the same symbols (ENG-651's `same_symbols`).
//! alc 18.0.41 (`/work/.al-sem/engine-notes/eng653/alc/RESULTS.md`):
//! - A file with its own `#define FEATURE` declaring `Calc(Integer)` under `#if FEATURE` and
//!   `Calc(Text)` under `#else` has only `Calc(Integer)`: a call under `#if not FEATURE` in
//!   another file binds it (probes A and F, the latter from a sibling table extension).
//! - A source dependency's `#if` follows the symbols it was built with (probe B).
//! - A page's or report's `procedure SetTableView` under `#if FEATURE` does not exist in a build
//!   without FEATURE: there the platform method binds (probes C, D). With FEATURE, the
//!   procedure binds.
//!
//! Each overload or procedure writes its own log table, so `prove writes-table` names the one
//! bound.

use std::path::Path;
use std::process::Command;

/// The table file sets FEATURE itself, so only `Calc(Integer)` exists, in every build.
const TABLE: &str = r#"#define FEATURE
table 50653 "OB Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure Calc(a: Integer)
    var
        L: Record "OB IntLog";
    begin
        L.Insert();
    end;
#else
    procedure Calc(a: Text)
    var
        L: Record "OB TextLog";
    begin
        L.Insert();
    end;
#endif
}
"#;

const LOGS: &str = r#"table 50654 "OB IntLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50655 "OB TextLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
table 50656 "OB PageLog"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
"#;

/// The same overload pair in a table extension that sets FEATURE itself; the call comes from
/// a sibling extension (probe F).
const EXT_DEFINED: &str = r#"#define FEATURE
tableextension 50657 "OB X1" extends "OB Entry"
{
#if FEATURE
    procedure Calc2(a: Integer)
    var
        L: Record "OB IntLog";
    begin
        L.Insert();
    end;
#else
    procedure Calc2(a: Text)
    var
        L: Record "OB TextLog";
    begin
        L.Insert();
    end;
#endif
}
"#;

const EXT_CALLER: &str = r#"tableextension 50658 "OB X2" extends "OB Entry"
{
    procedure ExtOff()
    begin
#if not FEATURE
        Calc2(1);
#endif
    end;
}
"#;

/// No file here sets FEATURE, and the app does not either.
const PAGES: &str = r#"page 50659 "OB Page"
{
    SourceTable = "OB Entry";
#if FEATURE
    procedure SetTableView(var R: Record "OB Entry")
    var
        L: Record "OB PageLog";
    begin
        L.Insert();
    end;
#endif
}
pageextension 50671 "OB PX" extends "OB Page"
{
#if FEATURE
    // Another arity, also absent without FEATURE: it must not block the builtin (sol r2).
    procedure SetTableView()
    var
        L: Record "OB PageLog";
    begin
        L.Insert();
    end;
#endif
}
report 50660 "OB Report"
{
    ProcessingOnly = true;
    dataset
    {
        dataitem(D; "OB Entry") { }
    }
    // In every build, another arity: the report stays a fallback object, and only the
    // routine-route check skips its absent one-parameter procedure.
    procedure SetTableView(a: Integer; b: Integer)
    begin
    end;
#if FEATURE
    procedure SetTableView(var R: Record "OB Entry")
    var
        L: Record "OB PageLog";
    begin
        L.Insert();
    end;
#endif
}
"#;

const CALLER: &str = r#"codeunit 50661 "OB Mgt"
{
    procedure IntOff()
    var
        R: Record "OB Entry";
    begin
#if not FEATURE
        R.Calc(1);
#endif
    end;

    procedure PageOff()
    var
        R: Record "OB Entry";
        P: Page "OB Page";
    begin
#if not FEATURE
        P.SetTableView(R);
#endif
    end;

    procedure PageOn()
    var
        R: Record "OB Entry";
        P: Page "OB Page";
    begin
#if FEATURE
        P.SetTableView(R);
#endif
    end;

    procedure ReportOff()
    var
        R: Record "OB Entry";
        Rep: Report "OB Report";
    begin
#if not FEATURE
        Rep.SetTableView(R);
#endif
    end;

    procedure ReportOn()
    var
        R: Record "OB Entry";
        Rep: Report "OB Report";
    begin
#if FEATURE
        Rep.SetTableView(R);
#endif
    end;
}
"#;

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

/// `prove <routine> writes-table:<table>` for each routine named, in workspace `ws` under `root`.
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
        r#"{"id":"e653e653-0000-4000-8000-000000000653","name":"ENG653","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    for (file, text) in [
        ("t.al", TABLE),
        ("logs.al", LOGS),
        ("x1.al", EXT_DEFINED),
        ("x2.al", EXT_CALLER),
        ("pages.al", PAGES),
        ("c.al", CALLER),
    ] {
        std::fs::write(ws.join("src").join(file), text).unwrap();
    }
    t
}

/// The engine knows that a file sets symbols, not which, so neither overload is dropped: the
/// pair stays ambiguous and `prove` reads `unknown` for both logs. That replaces two definite
/// false answers (the Text overload: `OB IntLog` no, `OB TextLog` yes). alc's exact answer
/// (`OB IntLog` yes, `OB TextLog` no) needs the file's own `#define`s read: ENG-660, which
/// flips this row.
///
/// Discrimination (2026-12-16): the raw build filter back in `select_overload` fails `IntOff`
/// (the Text overload: `OB TextLog` yes); back in `resolve_in_extension_set`, `ExtOff`; each
/// restored, passes.
#[test]
fn a_files_own_define_decides_its_overloads() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("IntOff", "OB IntLog"),
            ("IntOff", "OB TextLog"),
            ("ExtOff", "OB IntLog"),
            ("ExtOff", "OB TextLog"),
        ],
    );
    assert_eq!(
        got,
        ["unknown", "unknown", "unknown", "unknown"],
        "IntOff, then ExtOff (ENG-660: yes, no, yes, no)"
    );
}

/// The page's and report's `SetTableView` exist only with FEATURE. Without it the platform
/// method binds and writes nothing; with it the procedure binds and stays resolved (the
/// orchestrator's in-build row).
///
/// The page extension's `SetTableView()` (another arity) is absent without FEATURE too, so it
/// gives no arity diagnostic that would block the builtin (sol r2). Master was wrong on these
/// rows too: its fallback re-binds the first name-bearing object's absent procedure, so
/// `PageOff` and `ReportOff` read `yes` (both fallback checks off at once, which is master's
/// fallback, shows it).
///
/// Discrimination (2026-12-16): the fallback in `resolve_in_extendable_scope` without its
/// routine-route check fails `ReportOff` (the procedure: `yes`; the report's two-parameter
/// `SetTableView` keeps it past the object filter); without its all-absent object filter,
/// `PageOff` (the extension's arity diagnostic: `unknown`); each restored, passes.
#[test]
fn a_page_procedure_outside_the_build_leaves_the_platform_method() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("PageOff", "OB PageLog"),
            ("ReportOff", "OB PageLog"),
            ("PageOn", "OB PageLog"),
            ("ReportOn", "OB PageLog"),
        ],
    );
    assert_eq!(
        got,
        ["no", "no", "yes", "yes"],
        "PageOff, ReportOff, PageOn, ReportOn"
    );
}

const DEP_GUID: &str = "e653e653-0000-4000-8000-0000000000de";

/// A source dependency built without FEATURE has only `Calc(Text)` (probe B); the workspace
/// defines FEATURE and calls `R.Calc('x')` under `#if FEATURE`. The dependency's guards are
/// not the caller's: the call must not narrow to `Calc(Integer)`.
///
/// Discrimination (2026-12-16): the raw build filter back in `select_overload` fails this (the
/// Integer overload: `OBD TextLog` no); restored, passes.
#[test]
fn a_dependencys_overloads_follow_its_own_build() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e653e653-0000-4000-8000-000000000654","name":"ENG653X","publisher":"t","version":"1.0.0.0","preprocessorSymbols":["FEATURE"],"dependencies":[{{"id":"{DEP_GUID}","name":"Dep653","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("src/a.al"),
        r#"codeunit 50662 "OBX Mgt"
{
    procedure TextOn()
    var
        R: Record "OBD Entry";
    begin
#if FEATURE
        R.Calc('x');
#endif
    end;
}
"#,
    )
    .unwrap();
    let table = |id: u32, name: &str, methods: &str| {
        format!(
            r#"{{"Id":{id},"Name":"{name}","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]{methods}}}"#
        )
    };
    // Built without FEATURE: its symbols carry only `Calc(Text)`.
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{},{},{}],"AppId":"{DEP_GUID}","Name":"Dep653","Publisher":"probe","Version":"1.0.0.0"}}"#,
        table(
            70653,
            "OBD Entry",
            r#","Methods":[{"Name":"Calc","Parameters":[{"Name":"a","TypeDefinition":{"Name":"Text"}}]}]"#
        ),
        table(70654, "OBD IntLog", ""),
        table(70655, "OBD TextLog", ""),
    );
    let log = |id: u32, name: &str| {
        format!(
            "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
        )
    };
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep653_1.0.0.0.app"),
        DEP_GUID,
        "Dep653",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/Entry.Table.al",
                r#"table 70653 "OBD Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure Calc(a: Integer)
    var
        L: Record "OBD IntLog";
    begin
        L.Insert();
    end;
#else
    procedure Calc(a: Text)
    var
        L: Record "OBD TextLog";
    begin
        L.Insert();
    end;
#endif
}
"#,
            ),
            ("src/IntLog.Table.al", log(70654, "OBD IntLog").as_str()),
            ("src/TextLog.Table.al", log(70655, "OBD TextLog").as_str()),
        ],
        "",
    );
    let got = answers(t.path(), &[("TextOn", "OBD TextLog")]);
    // Never a definite `no`: `Calc(Text)` is the one the dependency has.
    assert_ne!(got[0], "no");
}

const DEP3_GUID: &str = "e653e653-0000-4000-8000-0000000000df";

/// Opus r1: a call INSIDE a dependency still narrows by its build. Its guards and its call
/// sites read the symbols that app was built with, as Base App's `#if not CLEANxx` overload
/// pairs do. `Calc(Integer)` is under `#if not CLEAN25`, `Calc(Text)` under `#else`, and the
/// dependency's own call `R.Calc(1)` sits under `#if not CLEAN25`: only `Calc(Integer)` is in
/// that call's build. Unnarrowed, the two are `#if` alternatives that the argument types may not
/// choose between (`has_build_alternatives`), so the call would be ambiguous.
///
/// Discrimination (2026-12-16): `overloads_judged_by_build` without its dependency-app arm fails
/// this (both `unknown`); restored, passes.
#[test]
fn a_call_inside_a_dependency_narrows_by_its_build() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e653e653-0000-4000-8000-000000000656","name":"ENG653D","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP3_GUID}","name":"Dep653c","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("src/a.al"),
        r#"codeunit 50670 "OBY Mgt"
{
    procedure ViaDep()
    var
        M: Codeunit "OBE Mgt";
    begin
        M.DoCalc();
    end;
}
"#,
    )
    .unwrap();
    let table = |id: u32, name: &str| {
        format!(
            r#"{{"Id":{id},"Name":"{name}","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}"#
        )
    };
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{},{},{}],"Codeunits":[{{"Id":70673,"Name":"OBE Mgt","Methods":[{{"Name":"DoCalc","Parameters":[]}}]}}],"AppId":"{DEP3_GUID}","Name":"Dep653c","Publisher":"probe","Version":"1.0.0.0"}}"#,
        table(70670, "OBE Entry"),
        table(70671, "OBE IntLog"),
        table(70672, "OBE TextLog"),
    );
    let log = |id: u32, name: &str| {
        format!(
            "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
        )
    };
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep653c_1.0.0.0.app"),
        DEP3_GUID,
        "Dep653c",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/Entry.Table.al",
                r#"table 70670 "OBE Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if not CLEAN25
    procedure Calc(a: Integer)
    var
        L: Record "OBE IntLog";
    begin
        L.Insert();
    end;
#else
    procedure Calc(a: Text)
    var
        L: Record "OBE TextLog";
    begin
        L.Insert();
    end;
#endif
}
"#,
            ),
            ("src/IntLog.Table.al", log(70671, "OBE IntLog").as_str()),
            ("src/TextLog.Table.al", log(70672, "OBE TextLog").as_str()),
            (
                "src/Mgt.Codeunit.al",
                r#"codeunit 70673 "OBE Mgt"
{
    procedure DoCalc()
    var
        R: Record "OBE Entry";
    begin
#if not CLEAN25
        R.Calc(1);
#endif
    end;
}
"#,
            ),
        ],
        "",
    );
    let got = answers(
        t.path(),
        &[("ViaDep", "OBE IntLog"), ("ViaDep", "OBE TextLog")],
    );
    assert_eq!(got, ["yes", "no"], "IntLog, then TextLog");
}

/// sol r1: files that set an UNRELATED symbol (`#define OTHER`), so no build is judged there.
/// Nothing defines FEATURE: a call under `#if not FEATURE` has only `Calc(Variant)` and only
/// the table's `P()` (plain `#if` semantics).
const UNSURE_TABLE: &str = r#"#define OTHER
table 50663 "OV Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure Calc(a: Variant)
    var
        L: Record "OV VarLog";
    begin
        L.Insert();
    end;
#if FEATURE
    procedure Calc(a: Integer)
    var
        L: Record "OV IntLog";
    begin
        L.Insert();
    end;
#endif
#if not FEATURE
    procedure P()
    var
        L: Record "OV BaseLog";
    begin
        L.Insert();
    end;
#endif
}
"#;

const UNSURE_EXT: &str = r#"#define OTHER
tableextension 50664 "OV X" extends "OV Entry"
{
#if FEATURE
    procedure P()
    var
        L: Record "OV ExtLog";
    begin
        L.Insert();
    end;
#endif
    procedure TieOff()
    begin
#if not FEATURE
        P();
#endif
    end;
}
"#;

const UNSURE_CALLER: &str = r#"codeunit 50665 "OV Mgt"
{
    procedure VarOff()
    var
        R: Record "OV Entry";
    begin
#if not FEATURE
        R.Calc(1);
#endif
    end;
}
"#;

/// sol r1: a candidate that may be absent from the call's build is never the one picked. Where
/// the build is not judged (`same_symbols` fails), the old filter's drop is gone, so:
/// - the argument types would pick `Calc(Integer)` (absent here) over `Calc(Variant)`;
/// - the extension's own `P()` (absent here) would hide the table's.
///
/// Both stay ambiguous instead: `unknown`, never the absent body's definite answer.
///
/// Discrimination (2026-12-16): without the unsure check before the argument-type pick,
/// `VarOff` reads `OV IntLog` yes, `OV VarLog` no; without it in the extension tie, `TieOff`
/// reads `OV ExtLog` yes, `OV BaseLog` no; each restored, passes.
#[test]
fn a_candidate_maybe_absent_from_the_build_is_never_picked() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e653e653-0000-4000-8000-000000000655","name":"ENG653U","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let logs: String = [
        (50666, "OV VarLog"),
        (50667, "OV IntLog"),
        (50668, "OV BaseLog"),
        (50669, "OV ExtLog"),
    ]
    .iter()
    .map(|(id, name)| {
        format!(
            "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
        )
    })
    .collect();
    for (file, text) in [
        ("t.al", UNSURE_TABLE),
        ("x.al", UNSURE_EXT),
        ("c.al", UNSURE_CALLER),
        ("logs.al", logs.as_str()),
    ] {
        std::fs::write(ws.join("src").join(file), text).unwrap();
    }
    let got = answers(
        t.path(),
        &[
            ("VarOff", "OV VarLog"),
            ("VarOff", "OV IntLog"),
            ("TieOff", "OV BaseLog"),
            ("TieOff", "OV ExtLog"),
        ],
    );
    assert_eq!(
        got,
        ["unknown", "unknown", "unknown", "unknown"],
        "VarOff, then TieOff (ENG-660: yes, no, yes, no)"
    );
}
