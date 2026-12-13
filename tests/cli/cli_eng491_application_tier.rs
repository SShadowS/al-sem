//! ENG-491: app.json's `application` implies Business Foundation only from BC 24. Measured on Microsoft's own symbol
//! packages (BC 23.5, 24.5, 25.5; alc 18.0.41, 2026-12-08): BC 23 has no Business Foundation, its Application
//! depends on System Application and Base Application only, and an app on `application` 23.0.0.0 compiles without
//! one; alc refuses an app on `application` 24.0.0.0 without it (AL1022). Before the fix a BC 23 workspace with
//! every package it needs read Business Foundation as missing, so every answer that is cautious about a missing
//! package became so: here `query touches`'s field-list reading (`cli_eng241_platform_tier`'s fixture).
//!
//! DISCRIMINATION (2026-12-08, `cargo test --test cli cli_eng491_application_tier::`): Business Foundation's
//! first release in `MS_APPLICATION_TIER` back at 0 (implied by every release, the old rule) fails "BC 23: nothing missing"
//! with `[("Ref", "field-list-incomplete")]`.

use std::path::Path;

const SYSTEM: &str = "8874ed3a-0643-4247-9ced-7a7002f7135d";
const BF: &str = "f3552374-a1f2-4356-848e-196002525837";
/// Every package an `application` app needs except Business Foundation: (guid, name).
const PACKAGES: &[(&str, &str)] = &[
    (SYSTEM, "System"),
    ("63ca2fa4-4f03-4f2b-a480-172fef340d3f", "System Application"),
    ("437dbf0e-84ff-417a-965d-ed2bb9650972", "Base Application"),
    ("c1335042-3002-4257-bf8a-75c898ccb1b8", "Application"),
];

const AL: &str = "namespace MI;\n\ntable 50290 \"MI Item\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Ref; Code[20]) { TableRelation = MI.\"MI Key\"; }\n    }\n    keys { key(PK; Code) { } }\n}\n\ntable 50291 \"MI Key\"\n{\n    fields { field(1; K; Code[20]) { } }\n    keys { key(PK; K) { } }\n}\n";

/// A workspace on BC `major` (`platform` and `application` `major`.0.0.0) holding every package but Business
/// Foundation, each at `major`.5.0.0.
fn ws(major: u32) -> tempfile::TempDir {
    ws_on(major, &format!("{major}.0.0.0"))
}

/// [`ws`] with app.json's `application` set to `application`.
fn ws_on(major: u32, application: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(tmp.path().join("src/MI.al"), AL).unwrap();
    std::fs::write(
        tmp.path().join("app.json"),
        format!(
            r#"{{"id":"49149149-0000-4000-8000-000000000491","name":"MI","publisher":"DR","version":"1.0.0.0","platform":"{major}.0.0.0","application":"{application}"}}"#
        ),
    )
    .unwrap();
    let version = format!("{major}.5.0.0");
    for (guid, name) in PACKAGES {
        crate::symbol_app::write_symbol_app(
            &tmp.path()
                .join(format!(".alpackages/Microsoft_{name}_{version}.app")),
            guid,
            name,
            &version,
            &format!(
                r#"{{"RuntimeVersion":"12.0","AppId":"{guid}","Name":"{name}","Publisher":"Microsoft","Version":"{version}"}}"#
            ),
        );
    }
    tmp
}

/// `query touches --table "MI Key" --field K`: each row's holder and candidate reason.
fn reasons(ws: &Path) -> Vec<(String, String)> {
    reasons_of(ws, "MI Key")
}

/// [`reasons`] for `table`'s field K.
fn reasons_of(ws: &Path, table: &str) -> Vec<(String, String)> {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "query",
            "touches",
            ws.to_str().unwrap(),
            "--table",
            table,
            "--field",
            "K",
            "--format",
            "json",
            "--deterministic",
        ])
        .output()
        .expect("spawn alsem");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(0), "{text}");
    let v: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    crate::as_v3(v)["payload"]["declaredReferences"]["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|r| {
            (
                r["holder"].as_str().unwrap().to_string(),
                r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// The model's `dependencies` warnings.
fn warnings(ws: &Path) -> Vec<String> {
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(ws, &Default::default());
    al_sem::program::model::program_calls::assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .expect("single-app model")
    .dependency_diagnostics
    .iter()
    .map(|d| d.message.clone())
    .collect()
}

#[test]
fn business_foundation_is_implied_from_bc24() {
    let bc23 = ws(23);
    assert_eq!(
        reasons(bc23.path()),
        [("Ref".to_string(), String::new())],
        "BC 23: nothing missing, so the key reading is a match"
    );
    assert_eq!(
        warnings(bc23.path()),
        Vec::<String>::new(),
        "BC 23 has no Business Foundation"
    );

    let bc24 = ws(24);
    assert_eq!(
        reasons(bc24.path()),
        [("Ref".to_string(), "field-list-incomplete".to_string())],
        "BC 24 without Business Foundation: a package missing"
    );
    assert_eq!(
        warnings(bc24.path()),
        [format!(
            "dependency \"Business Foundation\" ({BF}), implied by \"MI\"'s `application` version 24.0.0.0, is missing"
        )],
        "one warning, naming Business Foundation"
    );
}

/// Sol r1 / Fable r1 #4 on ENG-491: `application` 23 with BC 24.5 packages reaches Business Foundation through the
/// Application package's own dependency, not an implied row. That manifest spells Business Foundation's GUID in upper
/// case and the package its own in lower case, at a newer version than the manifest's minimum (so the name and
/// exact-version fallback does not bind it either); the dependency still binds, so the workspace's call into a Business
/// Foundation codeunit resolves. Break: compare GUIDs with case in `program::build`'s dependency topology.
///
/// ENG-505: nothing is reported missing in this setup, the usual one for an app that still names an older
/// `application`. The last step is that check's control: with the Business Foundation package deleted, the one
/// warning names Application as the app that declares it, so "no warning" is not the walk stopping short of it.
#[test]
fn business_foundation_through_the_application_package_binds_in_any_case() {
    let ws = ws_on(24, "23.0.0.0");
    let version = "24.5.0.0";
    let app = "c1335042-3002-4257-bf8a-75c898ccb1b8";
    crate::symbol_app::write_source_app(
        &ws.path()
            .join(format!(".alpackages/Microsoft_Application_{version}.app")),
        app,
        "Application",
        version,
        &format!(
            r#"{{"RuntimeVersion":"12.0","AppId":"{app}","Name":"Application","Publisher":"Microsoft","Version":"{version}"}}"#
        ),
        &[],
        &format!(
            r#"<Dependencies><Dependency Id="{}" Name="Business Foundation" Publisher="Microsoft" MinVersion="24.0.0.0" /></Dependencies>"#,
            BF.to_ascii_uppercase()
        ),
    );
    let bf_package = ws.path().join(format!(
        ".alpackages/Microsoft_Business Foundation_{version}.app"
    ));
    crate::symbol_app::write_symbol_app(
        &bf_package,
        BF,
        "Business Foundation",
        version,
        &format!(
            r#"{{"RuntimeVersion":"12.0","AppId":"{BF}","Name":"Business Foundation","Publisher":"Microsoft","Version":"{version}","Codeunits":[{{"Id":2000001,"Name":"BF Lib","Methods":[{{"Name":"Work","Parameters":[]}}]}}]}}"#
        ),
    );
    std::fs::write(
        ws.path().join("src/Call.al"),
        "codeunit 50293 \"MI Call\"\n{\n    procedure Go()\n    var\n        Lib: Codeunit \"BF Lib\";\n    begin\n        Lib.Work();\n    end;\n}\n",
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--program-call-graph-stats")
        .arg(ws.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn aldump");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stats JSON");
    let s = &v["primaryScoped"];
    assert_eq!(
        (s["resolvedAbiExternal"].as_u64(), s["unknown"].as_u64()),
        (Some(1), Some(0)),
        "the call into Business Foundation resolves: {s}"
    );
    // d17 keeps master's input (orchestrator decision on sol r1 #2): the Business Foundation row
    // `application` 23 implied before ENG-491, so the workspace calling it at 24.5 is still a d17
    // finding, as on master. Break: build d17's list from `declared_deps` alone and it is gone.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", ws.path().to_str().unwrap()])
        .args(["--detector", "d17-min-version-drift", "--format", "json"])
        .arg("--deterministic")
        .output()
        .expect("spawn alsem");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(&format!("\"d17/{BF}\"")),
        "d17 reports the Business Foundation call, as on master: {text}"
    );
    assert_eq!(
        warnings(ws.path()),
        Vec::<String>::new(),
        "every package is there, Business Foundation included"
    );
    std::fs::remove_file(&bf_package).unwrap();
    assert_eq!(
        warnings(ws.path()),
        [format!(
            "dependency \"Business Foundation\" ({BF}), declared by \"Application\" at version 24.0.0.0, is missing"
        )],
        "control: without the package, the Application package's own dependency is missing"
    );
}

/// An `application` version whose major cannot be read implies every application-tier app, as before ENG-491
/// (Fable r1 on ENG-491): Business Foundation is then missing even beside BC 23 packages.
#[test]
fn an_unreadable_application_version_implies_business_foundation() {
    let ws = ws_on(23, "x.0.0.0");
    assert_eq!(
        warnings(ws.path()),
        [format!(
            "dependency \"Business Foundation\" ({BF}), implied by \"MI\"'s `application` version x.0.0.0, is missing"
        )]
    );
}
