//! ENG-241: app.json's `platform` implies the System symbols only, not "System Application". alc
//! compiles an app with only `platform` and only the System package, and refuses the same app once it
//! names System Application (AL1022, package not found; probe 2026-12-08). Before the fix the loader
//! expected System Application from `platform`, so such a workspace had "a package missing" and every
//! answer that is cautious about one became so: here `query touches`'s field-list reading
//! (`cli_declared_refs`' `MI` fixture), a match that turned into a `field-list-incomplete` candidate.
//! The `dependencies` warning for a missing implicit app also says which field implies it.
//!
//! DISCRIMINATION (2026-12-08, `cargo test --test cli cli_eng241_platform_tier::`): System
//! Application put back in `MS_PLATFORM_TIER` (the old rule) fails "only System, which is there":
//! `[("Ref", "field-list-incomplete")]`, the verdict the card names; the `implied_by` arm of
//! `dependency_diagnostics` dropped (every row "declared by") fails the warning's wording.

use std::path::Path;

const SYSTEM: &str = "8874ed3a-0643-4247-9ced-7a7002f7135d";

/// `cli_declared_refs`' `a_missing_dependency_makes_the_field_list_incomplete` fixture: the key
/// reading `MI."MI Key"` is a match only when every package the app needs is loaded.
const AL: &str = "namespace MI;\n\ntable 50290 \"MI Item\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Ref; Code[20]) { TableRelation = MI.\"MI Key\"; }\n    }\n    keys { key(PK; Code) { } }\n}\n\ntable 50291 \"MI Key\"\n{\n    fields { field(1; K; Code[20]) { } }\n    keys { key(PK; K) { } }\n}\n";

/// A workspace with `platform` set and, when `with_system`, a System package.
fn ws(with_system: bool) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(tmp.path().join("src/MI.al"), AL).unwrap();
    std::fs::write(
        tmp.path().join("app.json"),
        r#"{"id":"24124124-0000-4000-8000-000000000241","name":"MI","publisher":"DR","version":"1.0.0.0","platform":"28.0.0.0"}"#,
    )
    .unwrap();
    if with_system {
        crate::symbol_app::write_symbol_app(
            &tmp.path().join(".alpackages/Microsoft_System_28.0.0.0.app"),
            SYSTEM,
            "System",
            "28.0.0.0",
            &format!(
                r#"{{"RuntimeVersion":"15.0","AppId":"{SYSTEM}","Name":"System","Publisher":"Microsoft","Version":"28.0.0.0"}}"#
            ),
        );
    }
    tmp
}

/// `query touches --table "MI Key" --field K`: each row's holder and candidate reason.
fn reasons(ws: &Path) -> Vec<(String, String)> {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "query",
            "touches",
            ws.to_str().unwrap(),
            "--table",
            "MI Key",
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
fn platform_implies_system_alone() {
    let with = ws(true);
    assert_eq!(
        reasons(with.path()),
        [("Ref".to_string(), String::new())],
        "only System, which is there: no package missing, so the key reading is a match"
    );
    assert_eq!(
        warnings(with.path()),
        Vec::<String>::new(),
        "nothing missing"
    );

    let without = ws(false);
    assert_eq!(
        reasons(without.path()),
        [("Ref".to_string(), "field-list-incomplete".to_string())],
        "precondition: with System missing, the reading is a candidate"
    );
    assert_eq!(
        warnings(without.path()),
        [format!(
            "dependency \"System\" ({SYSTEM}), implied by \"MI\"'s `platform` version 28.0.0.0, is missing"
        )],
        "one warning, naming the field that implies the app"
    );
}
