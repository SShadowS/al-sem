//! ENG-701: a table extension's trigger under a whole-object `#if` runs only where the
//! extension compiled, and the table it extends exists either way. So, as for a subscriber's
//! codeunit (ENG-652), only a compiled fact makes its arm true: its package's symbols list it
//! (alc 18.0.41 lists every table extension it compiles, a trigger-only one included, and
//! leaves out a `#if` copy its build skipped: engine-notes/eng701/alc-symref), or the
//! symbols its app was compiled with. A workspace's `app.json` is not the build (ENG-618).
//! An arm its base table's presence holds, in the same app and symbols, is met: where the
//! table's operation runs, the table exists, and so does the extension.

use std::path::Path;
use std::process::Command;

const DEP_GUID: &str = "e701e701-0000-4000-8000-0000000000de";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// `alsem events table`'s answer for `op` on `table` in workspace `ws`.
fn answer(ws: &Path, table: &str, op: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["events", "table", "--format=json"])
        .arg(format!("--table={table}"))
        .arg("--")
        .arg(ws)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    v["tables"][0]["operations"][op]["answer"]
        .as_str()
        .unwrap_or_else(|| panic!("{table} {op}: {v:#}"))
        .to_string()
}

fn table(id: u32, name: &str, body: &str) -> String {
    format!(
        "table {id} \"{name}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n{body}}}\n"
    )
}

fn ext(id: u32, name: &str, on: &str) -> String {
    format!(
        "tableextension {id} \"{name}\" extends \"{on}\"\n{{\n    trigger OnAfterInsert()\n    begin\n    end;\n}}\n"
    )
}

fn guarded(text: &str) -> String {
    format!("#if not CLEAN25\n{text}#endif\n")
}

/// The workspace (`app.json` defines CLEAN25, which decides nothing):
/// - "EX T1" (unguarded) with "EX E1" under `#if not CLEAN25`: the trigger is a may-match, insert
///   `unknown` (the card's repro; `runs` before ENG-701).
/// - "EX T2" and "EX E2", both under `#if not CLEAN25`, same app, no `#define`: where T2's
///   insert runs, E2 compiled: `runs`.
/// - "EX T3" under `#if not CLEAN25` with its own `OnInsert`: `runs` (a table's trigger exists
///   with its table).
/// - "EX D3", a dependency's table under `#if not CLEAN25`, with the workspace's "EX E3" under
///   the same text: another app, another switch: `unknown`.
/// - "EX T4" (unguarded) with two copies of "EX E4", `#if X` in one file and `#if not X` in
///   another, both with the trigger: together in every build: `runs` (sol r1 P2).
/// - "EX T5"/"EX E5" as T2/E2, but T5's file has a `#define`: its arm is not E5's switch:
///   `unknown`. "EX T6"/"EX E6" the same with the `#define` in E6's file (Opus r1 P3-1).
/// - "EX T7" under `#if not CLEAN25` with "EX E7" under it and a nested `#if X`: the base meets
///   one of E7's arms, not both: `unknown` (Opus r1 P3-2).
/// - "EX T8" (unguarded) with subscriber codeunit "EX Sub8" in two copies, `#if X` and
///   `#if not X`, each subscribing to its insert: together in every build: `runs` (the same
///   rule for ENG-652's subscribers).
/// - "EX T9" (unguarded) with "EX E9" as E4, but the `#if not X` copy's file has `#define X`:
///   that X is its own switch, so with X unset neither copy compiles: `unknown` (sol r2 P1).
///
/// A dependency built with no symbols known (its manifest has none):
/// - "EX D1" with "EX DE1" under `#if not CLEAN25`, listed in the package's symbols: `runs`.
/// - "EX D2" with "EX DE2" under `#if not CLEAN25`, not listed: not compiled, `none-observed`.
///
/// Discrimination (2026-12-17): the arm opened for codeunits only fails "EX T1" (`runs`);
/// `NodeDecls::listed` never set for an extension fails "EX D1" (`unknown`);
/// `NodeDecls::met` left empty fails "EX T2" (`unknown`); `base_presence_met` without its
/// same-app check (the filter dropped, the base's files read under its own app) fails "EX D3"
/// (`runs`); the arm opened for tables too fails "EX T3"
/// (`unknown`).
///
/// r1 (2026-12-17): the cap judged per copy (its object's own arms, not `arm_presence`) fails
/// "EX T4" and "EX T8" (`unknown`, `conditional`); `base_presence_met` not checking the base's
/// files for a `#define` fails "EX T5" (`runs`), and not checking the extension's fails "EX T6"
/// (`runs`); the cap asking whether any arm is met, not each, fails "EX T7" (`runs`).
/// r2: copies merged into one coverage across a file that sets its own symbols fails "EX T9"
/// (`runs`).
#[test]
fn a_table_extensions_whole_object_arm_needs_a_compiled_fact() {
    let t = tempfile::tempdir().unwrap();
    let ws = t.path().join("ws");
    write(
        &ws,
        "app.json",
        &format!(
            r#"{{"id":"e701e701-0000-4000-8000-000000000701","name":"ENG701","publisher":"t","version":"1.0.0.0","runtime":"13.0","preprocessorSymbols":["CLEAN25"],"dependencies":[{{"id":"{DEP_GUID}","name":"Dep701","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(&ws, "src/t1.al", &table(50701, "EX T1", ""));
    write(&ws, "src/e1.al", &guarded(&ext(50702, "EX E1", "EX T1")));
    write(&ws, "src/t2.al", &guarded(&table(50703, "EX T2", "")));
    write(&ws, "src/e2.al", &guarded(&ext(50704, "EX E2", "EX T2")));
    let on_insert = "\n    trigger OnInsert()\n    begin\n    end;\n";
    write(
        &ws,
        "src/t3.al",
        &guarded(&table(50705, "EX T3", on_insert)),
    );
    write(&ws, "src/e3.al", &guarded(&ext(50706, "EX E3", "EX D3")));
    write(&ws, "src/t4.al", &table(50707, "EX T4", ""));
    let e4 = ext(50708, "EX E4", "EX T4");
    write(&ws, "src/e4a.al", &format!("#if X\n{e4}#endif\n"));
    write(&ws, "src/e4b.al", &format!("#if not X\n{e4}#endif\n"));
    let define = "#define ZZ\n";
    write(
        &ws,
        "src/t5.al",
        &format!("{define}{}", guarded(&table(50709, "EX T5", ""))),
    );
    write(&ws, "src/e5.al", &guarded(&ext(50710, "EX E5", "EX T5")));
    write(&ws, "src/t6.al", &guarded(&table(50711, "EX T6", "")));
    write(
        &ws,
        "src/e6.al",
        &format!("{define}{}", guarded(&ext(50712, "EX E6", "EX T6"))),
    );
    write(&ws, "src/t7.al", &guarded(&table(50713, "EX T7", "")));
    write(
        &ws,
        "src/e7.al",
        &guarded(&format!("#if X\n{}#endif\n", ext(50714, "EX E7", "EX T7"))),
    );
    write(&ws, "src/t8.al", &table(50715, "EX T8", ""));
    let sub8 = "codeunit 50716 \"EX Sub8\"\n{\n    [EventSubscriber(ObjectType::Table, Database::\"EX T8\", 'OnAfterInsertEvent', '', false, false)]\n    local procedure AfterInsert(var Rec: Record \"EX T8\"; RunTrigger: Boolean)\n    begin\n    end;\n}\n";
    write(&ws, "src/sub8a.al", &format!("#if X\n{sub8}#endif\n"));
    write(&ws, "src/sub8b.al", &format!("#if not X\n{sub8}#endif\n"));
    write(&ws, "src/t9.al", &table(50717, "EX T9", ""));
    let e9 = ext(50718, "EX E9", "EX T9");
    write(&ws, "src/e9a.al", &format!("#if X\n{e9}#endif\n"));
    write(
        &ws,
        "src/e9b.al",
        &format!("#define X\n#if not X\n{e9}#endif\n"),
    );
    let field = r#"[{"Id":1,"Name":"K","TypeDefinition":{"Name":"Integer"}}]"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70701,"Name":"EX D1","Fields":{field}}},{{"Id":70702,"Name":"EX D2","Fields":{field}}},{{"Id":70703,"Name":"EX D3","Fields":{field}}}],"TableExtensions":[{{"Id":70704,"Name":"EX DE1","TargetObject":"EX D1"}}],"AppId":"{DEP_GUID}","Name":"Dep701","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &ws.join(".alpackages/probe_Dep701_1.0.0.0.app"),
        DEP_GUID,
        "Dep701",
        "1.0.0.0",
        &symbols,
        &[
            ("src/D1.Table.al", &table(70701, "EX D1", "")),
            ("src/D2.Table.al", &table(70702, "EX D2", "")),
            ("src/D3.Table.al", &guarded(&table(70703, "EX D3", ""))),
            (
                "src/DE1.TableExt.al",
                &guarded(&ext(70704, "EX DE1", "EX D1")),
            ),
            (
                "src/DE2.TableExt.al",
                &guarded(&ext(70705, "EX DE2", "EX D2")),
            ),
        ],
        "",
    );
    let want = [
        ("EX T1", "unknown"),
        ("EX T2", "runs"),
        ("EX T3", "runs"),
        ("EX D3", "unknown"),
        ("EX D1", "runs"),
        ("EX D2", "none-observed"),
        ("EX T4", "runs"),
        ("EX T5", "unknown"),
        ("EX T6", "unknown"),
        ("EX T7", "unknown"),
        ("EX T8", "runs"),
        ("EX T9", "unknown"),
    ];
    let got: Vec<(&str, String)> = want
        .iter()
        .map(|(t, _)| (*t, answer(&ws, t, "insert")))
        .collect();
    assert_eq!(got, want.map(|(t, a)| (t, a.to_string())), "insert answers");
}
