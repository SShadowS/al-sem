//! ENG-758: d5 and the packages loaded from symbols only. One with a codeunit may hold a
//! subscriber the engine cannot see, but only to a table it can name: its own, or one of an app
//! in its dependencies, followed transitively.

use std::path::Path;
use std::process::Command;

use crate::symbol_app::write_source_app;

const TABLES: &str = "d5000000-0000-0000-0000-000000000001";
const MID: &str = "d5000000-0000-0000-0000-000000000002";
const CODE: &str = "d5000000-0000-0000-0000-000000000003";
const ABSENT: &str = "d5000000-0000-0000-0000-000000000009";

/// A symbols-only package `name` with `objects` (JSON members) and the dependencies `deps`.
fn package(ws: &Path, guid: &str, name: &str, objects: &str, deps: &[(&str, &str)]) {
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0",{objects},"AppId":"{guid}","Name":"{name}","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let deps: String = deps
        .iter()
        .map(|(id, n)| {
            format!(r#"<Dependency Id="{id}" Name="{n}" Publisher="probe" MinVersion="1.0.0.0" />"#)
        })
        .collect();
    write_source_app(
        &ws.join(format!(".alpackages/probe_{name}_1.0.0.0.app")),
        guid,
        name,
        "1.0.0.0",
        &symbols,
        &[],
        &format!("<Dependencies>{deps}</Dependencies>"),
    );
}

/// A workspace whose `Stamp` loops over `table`, beside the packages `Tables` (a table), `Mid`
/// (on `Tables`) and `Code` (a codeunit, on `code_deps`).
fn workspace(table: &str, code_deps: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    let dep = |id: &str, name: &str| {
        format!(r#"{{"id":"{id}","name":"{name}","publisher":"probe","version":"1.0.0.0"}}"#)
    };
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        format!(
            r#"{{"id":"d5000000-0000-0000-0000-0000000000aa","name":"D5Ws","publisher":"probe","version":"1.0.0.0","runtime":"13.0","dependencies":[{},{},{}]}}"#,
            dep(TABLES, "Tables"),
            dep(MID, "Mid"),
            dep(CODE, "Code")
        ),
    )
    .unwrap();
    std::fs::write(
        ws.join("src/Row.Table.al"),
        "table 50100 \"Own Row\"\n{\n    fields\n    {\n        field(1; K; Integer) { }\n        field(2; Val; Integer) { }\n    }\n    keys { key(PK; K) { } }\n}\n",
    )
    .unwrap();
    std::fs::write(
        ws.join("src/Loops.Codeunit.al"),
        format!(
            "codeunit 50101 \"Loops\"\n{{\n    procedure Stamp()\n    var\n        R: Record \"{table}\";\n    begin\n        R.SetRange(K, 1, 10);\n        if R.FindSet() then\n            repeat\n                R.Val := 7;\n                R.Modify();\n            until R.Next() = 0;\n    end;\n}}\n"
        ),
    )
    .unwrap();
    package(
        ws,
        TABLES,
        "Tables",
        r#""Tables":[{"Id":50200,"Name":"Dep Row","Fields":[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}},{"Id":2,"Name":"Val","TypeDefinition":{"Name":"Integer"}}],"Keys":[{"Name":"PK","FieldNames":["K"]}]}]"#,
        &[],
    );
    package(ws, MID, "Mid", r#""Codeunits":[]"#, &[(TABLES, "Tables")]);
    package(
        ws,
        CODE,
        "Code",
        r#""Codeunits":[{"Id":50300,"Name":"Code Lib","Methods":[{"Name":"Work","Parameters":[]}]}]"#,
        code_deps,
    );
    tmp
}

fn alsem(args: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap_or(-1),
    )
}

fn d5_findings(ws: &Path) -> usize {
    let (out, err, _) = alsem(&[
        "analyze",
        ws.to_str().unwrap(),
        "--format",
        "json",
        "--detector",
        "d5-set-based-opportunity",
    ]);
    assert!(!out.contains("threw") && !err.contains("panicked"), "{err}");
    out.matches("Loop-and-Modify could be ModifyAll").count()
}

#[test]
fn a_package_counts_only_for_the_tables_it_can_name() {
    let count = |table: &str, deps: &[(&str, &str)]| d5_findings(workspace(table, deps).path());
    // The package sees neither the workspace's table nor the other package's.
    assert_eq!(count("Own Row", &[]), 1, "the workspace's own table");
    assert_eq!(count("Dep Row", &[]), 1, "a table of an unrelated package");
    // It sees the table's app through `Mid`, and then only that app's tables.
    let through_mid = &[(MID, "Mid")];
    assert_eq!(count("Dep Row", through_mid), 0, "seen transitively");
    assert_eq!(
        count("Own Row", through_mid),
        1,
        "still not the workspace's"
    );
    // A dependency of it is not loaded: what it sees is not known.
    assert_eq!(count("Own Row", &[(ABSENT, "Absent")]), 0, "not known");
}

/// `explain --callers-context` runs the default detectors beside the card (review sol P1): its
/// model needs their facts, or d5's read of the table-event inventory panics (the shipped build
/// aborts).
#[test]
fn explain_callers_context_builds_what_the_default_detectors_read() {
    let ws = workspace("Own Row", &[]);
    let (out, err, code) = alsem(&[
        "explain",
        ws.path().to_str().unwrap(),
        "--routine",
        "Stamp",
        "--callers-context",
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("threw"), "{out}");
    assert!(!err.contains("panicked") && !err.contains("threw"), "{err}");
}

/// A bare `Today` in a table may be a procedure of an extension in a package that is not loaded;
/// in a codeunit it is the platform's.
#[test]
fn a_session_value_outside_a_codeunit_needs_every_package() {
    // `needs`: the version the workspace asks of a package; `has`: whether 1.0.0.0 is there.
    let count = |needs: Option<&str>, has: bool, in_table: bool| {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let deps = needs.map_or(String::new(), |v| {
            format!(r#"{{"id":"{ABSENT}","name":"Absent","publisher":"probe","version":"{v}"}}"#)
        });
        if has {
            package(ws, ABSENT, "Absent", r#""Codeunits":[]"#, &[]);
        }
        let stamp = "procedure Stamp()\n    var\n        R: Record \"Own Row\";\n    begin\n        if R.FindSet() then\n            repeat\n                R.Day := Today;\n                R.Modify();\n            until R.Next() = 0;\n    end;\n";
        let (table, code) = if in_table { (stamp, "") } else { ("", stamp) };
        std::fs::create_dir_all(ws.join("src")).unwrap();
        for (file, text) in [
            (
                "app.json",
                format!(
                    r#"{{"id":"d5000000-0000-0000-0000-0000000000ab","name":"D5Today","publisher":"probe","version":"1.0.0.0","runtime":"13.0","dependencies":[{deps}]}}"#
                ),
            ),
            (
                "src/Row.Table.al",
                format!(
                    "table 50100 \"Own Row\"\n{{\n    fields\n    {{\n        field(1; K; Integer) {{ }}\n        field(2; Day; Date) {{ }}\n    }}\n    keys {{ key(PK; K) {{ }} }}\n\n    {table}}}\n"
                ),
            ),
            (
                "src/Loops.Codeunit.al",
                format!("codeunit 50101 \"Loops\"\n{{\n    {code}}}\n"),
            ),
        ] {
            std::fs::write(ws.join(file), text).unwrap();
        }
        d5_findings(ws)
    };
    let (v1, v2) = (Some("1.0.0.0"), Some("2.0.0.0"));
    assert_eq!(count(None, false, true), 1, "a table, no package");
    assert_eq!(count(v1, true, true), 1, "a table, the package loaded");
    assert_eq!(count(v1, false, true), 0, "a table, a package not loaded");
    assert_eq!(count(v2, true, true), 0, "a table, a package too old");
    assert_eq!(count(v1, false, false), 1, "a codeunit, not loaded");
}
