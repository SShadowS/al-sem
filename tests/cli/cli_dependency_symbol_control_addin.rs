//! A dependency page's `CurrPage.<usercontrol>.<procedure>()` resolves when the
//! package embeds the page but declares its control add-in only in symbols.
//!
//! A dependency can embed a page with a `usercontrol` and
//! call the add-in's procedures there, but ship no `controladdin` `.al`.
//! A dependency with source took no objects from its symbols, so the add-in was
//! missing (`compoundReceiver`); and the symbols' add-ins were read with no
//! procedures at all, so once present it had no `Spin` (`memberNotFound`).

use std::process::Command;

const DEP_GUID: &str = "28282828-0000-4000-8000-000000000028";

const DEP_SYMBOLS: &str = r#"{"AppId":"28282828-0000-4000-8000-000000000028","Name":"DepAddin","Publisher":"probe","Version":"1.0.0.0",
"Pages":[{"Id":50300,"Name":"Dep Dial Page"}],
"ControlAddIns":[{"Name":"Dep Dial",
  "Methods":[{"MethodKind":5,"Name":"Halt"},{"MethodKind":5,"Name":"Spin","Parameters":[{"Name":"Degrees","TypeDefinition":{"Name":"Decimal"}},{"Name":"Upward","TypeDefinition":{"Name":"Boolean"}}]}],
  "Events":[{"Name":"Struck"}]}]}"#;

const DEP_PAGE: &str = r#"page 50300 "Dep Dial Page"
{
    layout
    {
        area(Content)
        {
            usercontrol(Crank; "Dep Dial")
            {
                trigger Struck()
                begin
                    Go();
                end;
            }
        }
    }

    procedure Go()
    begin
        CurrPage.Crank.Halt();
        CurrPage.Crank.Spin(45, true);
    end;
}
"#;

const WS: &str = r#"codeunit 50310 "Ws Runner"
{
    procedure Open()
    begin
        Page.Run(Page::"Dep Dial Page");
    end;
}
"#;

/// The workspace with the source dependency, written under `t`.
fn write_workspace(t: &tempfile::TempDir) -> std::path::PathBuf {
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"29292929-0000-4000-8000-000000000029","name":"W","publisher":"t","version":"1.0.0.0",
            "dependencies":[{{"id":"{DEP_GUID}","name":"DepAddin","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/Runner.al"), WS).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_DepAddin_1.0.0.0.app"),
        DEP_GUID,
        "DepAddin",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/DepDialPage.Page.al", DEP_PAGE)],
        "",
    );
    ws
}

#[test]
fn a_dependency_usercontrol_resolves_against_its_symbol_only_addin() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_workspace(&t);
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .args(["--dependency-bodies-stats"])
        .arg(&ws)
        .arg("--sites")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "aldump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stats JSON");
    // Precondition: the dependency's page body was resolved at all.
    assert!(
        v["all"]["total"].as_u64().unwrap_or(0) >= 3,
        "the page's calls are counted: {}",
        v["all"]
    );
    assert_eq!(v["all"]["unknown"], 0, "{}", v["unknownSites"]);
}

/// The add-in's procedures map back to the raw ABI. The graph holds them as
/// SymbolOnly routines of a dependency WITH source; the ABI integrity check's
/// raw index re-read only symbol-only dependencies, so each was an unmapped
/// "ingestion bug" (on the pinned CDO baseline: the 9 procedures of the System
/// Application's legacy `Microsoft.Dynamics.Nav.Client.WebPageViewer`).
#[test]
fn a_source_dependency_symbol_addin_maps_back_to_the_raw_abi() {
    let t = tempfile::tempdir().unwrap();
    let ws = write_workspace(&t);
    let report = al_sem::program::resolve::abi_check::run_abi_integrity_check(&ws);
    // Precondition: the build ingested `Halt` and `Spin` as SymbolOnly
    // routines, so the check has something to look up.
    assert_eq!(report.abi_routes_total, 2, "{report:?}");
    assert_eq!(report.abi_unmapped, 0, "{report:?}");
}

/// ENG-1120: an add-in calls back the triggers of its `usercontrol`, from its JavaScript. They
/// stay entries with no caller in AL, though the add-in itself is no unknown code.
#[test]
fn a_usercontrol_trigger_stays_an_entry() {
    usercontrol_trigger_is_an_entry(r#"page 50311 "Ws Page""#, "area");
    usercontrol_trigger_is_an_entry(
        r#"pageextension 50311 "Ws Ext" extends "Dep Dial Page""#,
        "addlast",
    );
}

fn usercontrol_trigger_is_an_entry(object: &str, place: &str) {
    let t = tempfile::tempdir().unwrap();
    let ws = write_workspace(&t);
    let head = format!("{object}\n{{\n    layout {{ {place}(Content)");
    std::fs::write(
        ws.join("src/Page.al"),
        head + r#" { usercontrol(Winch; "Dep Dial") { trigger Struck() begin G.Modify(); W.Lower(); end; } } }
    procedure Starts() begin CurrPage.Winch.Spin(45, true); end;
    var
        G: Record "Ws Flag";
        W: Codeunit "Ws Work";
}
codeunit 50313 "Ws Work"
{
    internal procedure Lower() begin end;
    internal procedure Never() begin end;
}
table 50312 "Ws Flag" { fields { field(1; K; Integer) { } } }
"#,
    )
    .unwrap();
    let alsem = |args: &[&str]| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(args)
            .args(["--format", "json"])
            .current_dir(&ws)
            .env("RUST_LOG", "off")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{args:?}: {e}: {err}"))
    };
    let lower = "Ws Work.Lower";
    let pending = alsem(&["prove", ".", lower, "callers-have-pending-writes"]);
    let result = &pending["payload"]["result"];
    assert_eq!(result["answer"], "yes", "{result}");
    let prove_ok = result["entries"]["trigger-page"] == 1;
    let impact = alsem(&["impact", ".", "--routine", lower, "--no-tests"]).to_string();
    let impact_ok =
        impact.contains(r#""kind":"trigger-page""#) && impact.contains("control(Winch)::Struck");
    let dead = alsem(&["analyze", ".", "--detector", "d14-dead-routine"]).to_string();
    assert!(dead.contains("Never"), "{dead}");
    let d14_ok = !dead.contains("Lower");
    assert_eq!(
        [prove_ok, impact_ok, d14_ok],
        [true; 3],
        "{object}: prove, impact, d14: {result} {impact} {dead}"
    );
}
