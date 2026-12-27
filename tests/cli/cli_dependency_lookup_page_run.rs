//! `Page.Run(0, Rec)` on a dependency's table runs that table's lookup page.
//!
//! Only a workspace table's `LookupPageId` was known, so the run on a dependency
//! table was an unresolved dynamic `Page.Run`, and `prove` reported it as an
//! `unresolved-callsite`.

use std::process::Command;

const DEP_GUID: &str = "32323232-0000-4000-8000-000000000032";

const DEP_SYMBOLS: &str = r#"{"AppId":"32323232-0000-4000-8000-000000000032","Name":"DepColour","Publisher":"probe","Version":"1.0.0.0",
"Tables":[{"Id":50340,"Name":"Dep Colour"}],"Pages":[{"Id":50341,"Name":"Dep Colour Picker"}]}"#;

const DEP_SOURCE: &str = r#"table 50340 "Dep Colour"
{
    LookupPageID = "Dep Colour Picker";
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
page 50341 "Dep Colour Picker"
{
    PageType = List;
    SourceTable = "Dep Colour";

    trigger OnOpenPage()
    begin
        Message('open');
    end;
}
"#;

const WS: &str = r#"codeunit 50350 "Ws Palette"
{
    procedure Browse(var Shades: Record "Dep Colour"; Wanted: Boolean)
    begin
        if Wanted then
            Page.Run(0, Shades);
    end;
}
"#;

#[test]
fn a_zero_page_run_on_a_dependency_table_runs_its_lookup_page() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"33333333-0000-4000-8000-000000000033","name":"W","publisher":"t","version":"1.0.0.0",
            "dependencies":[{{"id":"{DEP_GUID}","name":"DepColour","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(ws.join("src/Palette.al"), WS).unwrap();
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_DepColour_1.0.0.0.app"),
        DEP_GUID,
        "DepColour",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/DepColour.al", DEP_SOURCE)],
        "",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--program-call-graph-stats")
        .arg(&ws)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "aldump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stats JSON");
    let s = &v["primaryScoped"];
    // The one run reaches the dependency page's code.
    assert_eq!(s["total"], 1, "{s}");
    assert_eq!(s["resolvedSource"], 1, "{s}");
}
