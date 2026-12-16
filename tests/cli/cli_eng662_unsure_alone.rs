//! ENG-662: a procedure that may be absent from the call's build (`routine_build_unsure`: its
//! `#if` contradicts the call's, but its file sets its own symbols, which the engine does not
//! read: ENG-660) answers the call only where nothing else would if it were absent.
//! alc 18.0.41 (`/work/.al-sem/engine-notes/eng662/alc/RESULTS.md`, probes I and I2): with the
//! call under `#if not FEATURE` and FEATURE in no app.json, a table extension's
//! `#if FEATURE` procedure `P` binds when its file says `#define FEATURE`, and the dependency's
//! `P` binds when it says `#define OTHER`; a table's own `Count` against the platform's alike.
//! The engine cannot tell the two files apart, so every such call reads `unknown` (ENG-659 and
//! ENG-660 lift these rows), where master bound the procedure as an exact route.
//!
//! Each procedure writes its own log table, so `prove writes-table` names the one bound.

use std::path::Path;
use std::process::Command;

const DEP_GUID: &str = "e662e662-0000-4000-8000-0000000000de";

/// Sets OTHER, never FEATURE: every `#if FEATURE` procedure here is absent in every build, but
/// the engine only knows that the file sets symbols.
const TABLE: &str = r#"#define OTHER
table 50662 "OG Tab"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

#if FEATURE
    procedure SetRecFilter()
    var
        L: Record "OG FilterLog";
    begin
        L.Insert();
    end;

    procedure Zed()
    var
        L: Record "OG ZedLog";
    begin
        L.Insert();
    end;

    procedure Calc3()
    var
        L: Record "OG Tab3Log";
    begin
        L.Insert();
    end;
#endif
}
"#;

const LOGS: &[(u32, &str)] = &[
    (50663, "OG ExtLog"),
    (50664, "OG Ext2Log"),
    (50665, "OG FilterLog"),
    (50666, "OG ZedLog"),
    (50667, "OG PageLog"),
    (50668, "OG BareLog"),
    (50669, "OG Tab3Log"),
    (50677, "OG OwnLog"),
    (50678, "OG SelfLog"),
    (50679, "OG BaseLog4"),
];

/// The table extension of the dependency's table (probe I's shape): `P` maybe absent, `P2` in
/// every build.
const EXT: &str = r#"#define OTHER
tableextension 50670 "OG X" extends "OGD Entry"
{
#if FEATURE
    procedure P()
    var
        L: Record "OG ExtLog";
    begin
        L.Insert();
    end;
#endif

    procedure P2()
    var
        L: Record "OG Ext2Log";
    begin
        L.Insert();
    end;
}
"#;

const PAGES_DEFINED: &str = r#"#define OTHER
page 50671 "OG Page"
{
    SourceTable = "OG Tab";
#if FEATURE
    procedure SetTableView(var R: Record "OG Tab")
    var
        L: Record "OG PageLog";
    begin
        L.Insert();
    end;
#endif
}
page 50672 "OG Page2"
{
#if FEATURE
    procedure Update(b: Boolean)
    var
        L: Record "OG BareLog";
    begin
        L.Insert();
    end;
#endif
}
"#;

const PAGES: &str = r#"pageextension 50673 "OG PX2" extends "OG Page2"
{
    procedure Go2()
    begin
#if not FEATURE
        Update(true);
#endif
    end;
}
page 50674 "OG Page3"
{
    SourceTable = "OG Tab";

    procedure Calc3()
    var
        L: Record "OG OwnLog";
    begin
        L.Insert();
    end;

    procedure Go3()
    begin
#if not FEATURE
        Calc3();
#endif
    end;
}
page 50675 "OG Page4"
{
    procedure Q()
    var
        L: Record "OG BaseLog4";
    begin
        L.Insert();
    end;
}
"#;

const SELF_EXT: &str = r#"#define OTHER
pageextension 50676 "OG PX4" extends "OG Page4"
{
#if FEATURE
    procedure Q()
    var
        L: Record "OG SelfLog";
    begin
        L.Insert();
    end;
#endif

    procedure Go4()
    begin
#if not FEATURE
        this.Q();
#endif
    end;
}
"#;

const CALLER: &str = r#"codeunit 50680 "OG Mgt"
{
    procedure ExtP()
    var
        R: Record "OGD Entry";
    begin
#if not FEATURE
        R.P();
#endif
    end;

    procedure ExtP2()
    var
        R: Record "OGD Entry";
    begin
#if not FEATURE
        R.P2();
#endif
    end;

    procedure FilterOff()
    var
        W: Record "OG Tab";
    begin
#if not FEATURE
        W.SetRecFilter();
#endif
    end;

    procedure ZedOff()
    var
        W: Record "OG Tab";
    begin
#if not FEATURE
        W.Zed();
#endif
    end;

    procedure PageOff()
    var
        W: Record "OG Tab";
        P: Page "OG Page";
    begin
#if not FEATURE
        P.SetTableView(W);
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

fn log(id: u32, name: &str) -> String {
    format!(
        "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n"
    )
}

/// The workspace, and a source dependency whose table `OGD Entry` declares `P` and `P2` in
/// every build, each writing `OGD BaseLog`.
fn workspace() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"e662e662-0000-4000-8000-000000000662","name":"ENG662","publisher":"t","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep662","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let logs: String = LOGS.iter().map(|(id, name)| log(*id, name)).collect();
    for (file, text) in [
        ("t.al", TABLE),
        ("logs.al", logs.as_str()),
        ("x.al", EXT),
        ("pages-defined.al", PAGES_DEFINED),
        ("pages.al", PAGES),
        ("px4.al", SELF_EXT),
        ("c.al", CALLER),
    ] {
        std::fs::write(ws.join("src").join(file), text).unwrap();
    }
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70662,"Name":"OGD Entry","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{{"Name":"P","Parameters":[]}},{{"Name":"P2","Parameters":[]}}]}},{{"Id":70663,"Name":"OGD BaseLog","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{DEP_GUID}","Name":"Dep662","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep662_1.0.0.0.app"),
        DEP_GUID,
        "Dep662",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/Entry.Table.al",
                r#"table 70662 "OGD Entry"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }

    procedure P()
    var
        L: Record "OGD BaseLog";
    begin
        L.Insert();
    end;

    procedure P2()
    var
        L: Record "OGD BaseLog";
    begin
        L.Insert();
    end;
}
"#,
            ),
            ("src/BaseLog.Table.al", log(70663, "OGD BaseLog").as_str()),
        ],
        "",
    );
    t
}

/// G1, the own-extension preference (probe I): the own table extension's `P` may be absent, so
/// it no longer hides the dependency's `P`, and the pair reads `unknown`. Master bound the
/// extension's (`OG ExtLog` yes, `OGD BaseLog` no). `P2`, in every build, still wins (the
/// control: `OG Ext2Log` yes, `OGD BaseLog` no).
///
/// Discrimination (2026-12-16): the own-extension preference without its "sure" test fails
/// this (`yes`, `no`, master's answer); restored, passes.
#[test]
fn a_maybe_absent_own_extension_procedure_hides_no_base() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("ExtP", "OG ExtLog"),
            ("ExtP", "OGD BaseLog"),
            ("ExtP2", "OG Ext2Log"),
            ("ExtP2", "OGD BaseLog"),
        ],
    );
    assert_eq!(
        got,
        ["unknown", "unknown", "yes", "no"],
        "ExtP, then ExtP2 (ENG-660 reads ExtP: no, yes)"
    );
}

/// The Record row (probe I's `Count` shape, with `SetRecFilter`) and G4 (the page arm): a lone
/// procedure that may be absent leaves the platform method as the other reading. The Record
/// row was already `unknown` on master: `full.rs`'s `table_procedure_hides` (ENG-173/651)
/// takes a procedure missing from some build of the call as hiding nothing, so this row pins
/// that path. Master bound the page's procedure (`yes`). `Zed` has no platform namesake:
/// nothing else could take the call, so it still binds (the call compiles only where `Zed`
/// exists).
///
/// Discrimination (2026-12-16): the page arm's gate off fails `PageOff` (`yes`); restored,
/// passes.
#[test]
fn a_maybe_absent_procedure_leaves_the_platform_method_as_a_reading() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("FilterOff", "OG FilterLog"),
            ("PageOff", "OG PageLog"),
            ("ZedOff", "OG ZedLog"),
        ],
    );
    assert_eq!(
        got,
        ["unknown", "unknown", "yes"],
        "FilterOff, PageOff, ZedOff"
    );
}

/// G3, the bare call: `Update(true)` in a page extension whose base's `Update` may be absent
/// leaves the page's own instance method as the other reading; `Calc3()` in a page whose
/// source table's `Calc3` may be absent leaves the page's own `Calc3`. Master bound the maybe
/// absent procedure (`OG BareLog` yes; `OG Tab3Log` yes, `OG OwnLog` no).
///
/// Discrimination (2026-12-16): the own-hit gate off fails `Go2` (`yes`); the place gate off,
/// `Go3` (`yes`, `no`); each restored, passes.
#[test]
fn a_maybe_absent_procedure_does_not_end_a_bare_call_search() {
    let t = workspace();
    let got = answers(
        t.path(),
        &[
            ("Go2", "OG BareLog"),
            ("Go3", "OG Tab3Log"),
            ("Go3", "OG OwnLog"),
        ],
    );
    assert_eq!(got, ["unknown", "unknown", "unknown"], "Go2, Go3, Go3");
}

/// The `this.` arm: the page extension's own `Q` may be absent, which leaves its base page's.
/// Master bound the extension's (`OG SelfLog` yes, `OG BaseLog4` no). alc 18.0.41 (probe J2)
/// refuses a page extension's procedure with its base page's parameter types (AL0440), so
/// here the base's is alc's answer; ENG-672's AL0440 rule, or ENG-660's same-object judgment,
/// lifts this row to `no`, `yes`.
///
/// Discrimination (2026-12-16): the `this.` gate off fails this (`yes`, `no`); restored,
/// passes.
#[test]
fn a_maybe_absent_own_procedure_leaves_the_base_as_a_reading() {
    let t = workspace();
    let got = answers(t.path(), &[("Go4", "OG SelfLog"), ("Go4", "OG BaseLog4")]);
    assert_eq!(got, ["unknown", "unknown"], "Go4");
}
