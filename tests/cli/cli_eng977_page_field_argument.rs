//! ENG-977: a page global and a field of the page's source table share a name, and the name is an
//! argument of an overloaded call. AL picks the overload by the FIELD (alc 18.0.41); the engine
//! took the global, so `prove` gave a firm `no` for the procedure that runs and a firm `yes` for
//! the one that doesn't. Off where the implicit `with` is off, and in every other kind of object.
//!
//! `Go(Decimal)` writes "Dec Log" and `Go(Text)` writes "Txt Log". The global is always a `Text`
//! and the field a `Decimal`, so the two answers say which one the engine read.

use std::path::Path;
use std::process::Command;

const LOGS: &str = r#"table 50100 "Dec Log" { fields { field(1; "No."; Integer) { } } keys { key(PK; "No.") { } } }
table 50101 "Txt Log" { fields { field(1; "No."; Integer) { } } keys { key(PK; "No.") { } } }
codeunit 50102 "Ov"
{
    procedure Go(D: Decimal) var L: Record "Dec Log"; begin L.Insert(); end;
    procedure Go(T: Text) var L: Record "Txt Log"; begin L.Insert(); end;
}
"#;

/// The two globals and a procedure that passes `Amount`.
const CALL: &str = r#"
    var
        Amount: Text;
        Ov: Codeunit "Ov";
    procedure Call() begin Ov.Go(Amount); end;
"#;

/// `CALL`'s twin without an overload: a bare `Amount` is the page's procedure, which writes
/// "Txt Log", or the field.
const TWIN: &str = r#"
    procedure Amount(): Text var L: Record "Txt Log"; begin L.Insert(); end;
    procedure Call() var V: Variant; begin V := Amount; end;
"#;

const FIELD: &str = "field(2; Amount; Decimal) { }";

fn table(id: u32, name: &str, fields: &str, code: &str) -> String {
    format!(
        "table {id} \"{name}\"\n{{\n    fields\n    {{\n        field(1; \"No.\"; Integer) {{ }}\n{fields}\n    }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n{code}}}\n"
    )
}

fn page(id: u32, name: &str, source_table: &str, code: &str) -> String {
    format!("page {id} \"{name}\"\n{{\n    SourceTable = \"{source_table}\";\n{code}}}\n")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// prove's answer to whether `routine` writes `table`.
fn answer(ws: &Path, routine: &str, table: &str) -> String {
    let property = format!("writes-table:{table}");
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", ws.to_str().unwrap(), routine, &property])
        .arg("--deterministic")
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{routine}: {e}; {}", String::from_utf8_lossy(&out.stderr)));
    v["payload"]["result"]["answer"]
        .as_str()
        .unwrap_or_else(|| panic!("{routine}: no answer in {v}"))
        .to_string()
}

const TAKES_FIELD: (&str, &str) = ("yes", "no");
const TAKES_GLOBAL: (&str, &str) = ("no", "yes");
const UNDECIDED: (&str, &str) = ("unknown", "unknown");

/// Asserts the (Dec Log, Txt Log) answers of each routine of the workspace `ws`, all at once.
fn check(ws: &Path, want: &[(&str, (&str, &str))]) {
    let got: Vec<(&str, (String, String))> = want
        .iter()
        .map(|(r, _)| (*r, (answer(ws, r, "Dec Log"), answer(ws, r, "Txt Log"))))
        .collect();
    let got: Vec<(&str, (&str, &str))> = got
        .iter()
        .map(|(r, (d, t))| (*r, (d.as_str(), t.as_str())))
        .collect();
    assert_eq!(got, want);
}

/// A workspace of `source` alone; `extra` goes into its `app.json`.
fn workspace(source: &str, extra: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    write(
        &t.path().join("app.json"),
        &format!(
            r#"{{"id":"97797797-0000-4000-8000-000000000977","name":"W977","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]{extra}}}"#
        ),
    );
    write(&t.path().join("src/a.al"), &format!("{LOGS}{source}"));
    t
}

/// The page, and every place where the global still takes the name.
/// DISCRIMINATION, in `type_one_arg`: without the call of `source_table_takes_name`, the three rows
/// that take the field read as the global; ask it for locals, parameters and named returns too:
/// those three rows take the field. No row fails without the page-only condition.
#[test]
fn a_source_table_field_picks_the_overload_before_a_page_global() {
    let own = format!(
        "{CALL}{}",
        r#"
    procedure Quoted() begin Ov.Go("amount"); end;
    procedure InLocal() var Amount: Text; begin Ov.Go(Amount); end;
    procedure InParam(Amount: Text) begin Ov.Go(Amount); end;
    procedure InReturn() Amount: Text begin Ov.Go(Amount); end;
"#
    );
    let source = [
        table(50110, "S Field", FIELD, ""),
        table(50111, "S None", "", ""),
        table(50112, "S Ext", "", ""),
        format!("tableextension 50113 \"S More\" extends \"S Ext\" {{ fields {{ {FIELD} }} }}\n"),
        page(50120, "P Field", "S Field", &own),
        page(50121, "P None", "S None", CALL),
        page(50122, "P Ext", "S Ext", CALL),
        format!("page 50123 \"P No Table\"\n{{\n{CALL}}}\n"),
        format!("codeunit 50124 \"C Cu\"\n{{\n    TableNo = \"S Field\";\n{CALL}}}\n"),
    ]
    .concat();
    check(
        workspace(&source, "").path(),
        &[
            ("P Field::Call", TAKES_FIELD),
            ("P Field::Quoted", TAKES_FIELD),
            ("P Ext::Call", TAKES_FIELD),
            ("P Field::InLocal", TAKES_GLOBAL),
            ("P Field::InParam", TAKES_GLOBAL),
            ("P Field::InReturn", TAKES_GLOBAL),
            ("P None::Call", TAKES_GLOBAL),
            ("P No Table::Call", TAKES_GLOBAL),
            ("C Cu::Call", TAKES_GLOBAL),
        ],
    );
}

/// The implicit `with` decides: off, the global takes the name; not known (only some builds switch
/// it off), neither does. A pragma inside the page changes nothing (alc 18.0.41, ENG-595's probes
/// `fr4/inside` and `partial2`: the state at the object's header counts).
/// DISCRIMINATION, in `source_table_takes_name`: keep a place whose `with` is off: `P Off` reads
/// `unknown`; drop `with == On`: `P Maybe` takes the field.
#[test]
fn the_implicit_with_decides_whether_the_field_comes_first() {
    let source = [
        table(50110, "S Field", FIELD, ""),
        "#pragma implicitwith disable\n".to_string(),
        page(50120, "P Off", "S Field", CALL),
        "#pragma implicitwith restore\n".to_string(),
        page(50121, "P On", "S Field", CALL),
        page(
            50122,
            "P Inside",
            "S Field",
            &format!("#pragma implicitwith disable\n{CALL}#pragma implicitwith restore\n"),
        ),
        "#if CLEAN\n#pragma implicitwith disable\n#endif\n".to_string(),
        page(50123, "P Maybe", "S Field", CALL),
    ]
    .concat();
    check(
        workspace(&source, "").path(),
        &[
            ("P Off::Call", TAKES_GLOBAL),
            ("P On::Call", TAKES_FIELD),
            ("P Inside::Call", TAKES_FIELD),
            ("P Maybe::Call", UNDECIDED),
        ],
    );
    let source = [
        table(50110, "S Field", FIELD, ""),
        page(50121, "P On", "S Field", CALL),
    ]
    .concat();
    check(
        workspace(&source, r#","features":["NoImplicitWith"]"#).path(),
        &[("P On::Call", TAKES_GLOBAL)],
    );
}

/// A field the page can't see leaves the name to the global (alc 18.0.41, ENG-631's probes
/// c3local, c3protected, c3internal). Where the field is not sure, neither overload is.
/// DISCRIMINATION, in `source_table_takes_name`: see every field: `P Local` and `P Protected` take
/// the field; answer `None` for a procedure or a field of two types: `P Proc` and `P Two` take the
/// global; drop the `rec` line: `P Rec` takes the page's record; drop `access_known`: `P Access
/// Arm` takes the field; drop the check for every build AND the field arm's `conditional`: `P Arm`
/// does (either one alone holds it). A field that moved to another app is not the one alc (18.1.43,
/// 30.0.47) takes, a removed one is: let `Access::of_field` go by the access alone: `P Moved` takes
/// the field.
#[test]
fn an_unseen_or_unsure_field() {
    // A field named as the page's own record: the name is that record or the field, never sure.
    let rec_global = CALL
        .replace("Amount", "Rec")
        .replace("\"Ov\"", "\"Ov Rec\"");
    let mut source = [
        table(
            50110,
            "S Proc",
            "",
            "    procedure Amount(): Decimal begin end;\n",
        ),
        page(50120, "P Proc", "S Proc", CALL),
        table(50111, "S Rec", "field(2; Rec; Decimal) { }", ""),
        page(50121, "P Rec", "S Rec", &rec_global),
        r#"codeunit 50122 "Ov Rec"
{
    procedure Go(R: Record "S Rec") var L: Record "Dec Log"; begin L.Insert(); end;
    procedure Go(T: Text) var L: Record "Txt Log"; begin L.Insert(); end;
}
"#
        .to_string(),
    ]
    .concat();
    for (id, name, field) in [
        (
            50130,
            "Arm",
            "#if CLEAN\nfield(2; Amount; Decimal) { }\n#endif",
        ),
        (
            50132,
            "Two",
            "#if CLEAN\nfield(2; Amount; Decimal) { }\n#else\nfield(2; Amount; Integer) { }\n#endif",
        ),
        (
            50134,
            "Local",
            "field(2; Amount; Decimal) { Access = Local; }",
        ),
        (
            50136,
            "Protected",
            "field(2; Amount; Decimal) { Access = Protected; }",
        ),
        (
            50138,
            "Internal",
            "field(2; Amount; Decimal) { Access = Internal; }",
        ),
        (
            50140,
            "Access Arm",
            "field(2; Amount; Decimal) {\n#if CLEAN\nAccess = Local;\n#endif\n}",
        ),
        (
            50142,
            "Moved",
            "field(2; Amount; Decimal) { ObsoleteState = Moved; MovedTo = '97797797-0000-4000-8000-000000000979'; }",
        ),
        (
            50144,
            "Removed",
            "field(2; Amount; Decimal) { ObsoleteState = Removed; }",
        ),
    ] {
        source += &table(id, &format!("S {name}"), field, "");
        source += &page(id + 1, &format!("P {name}"), &format!("S {name}"), CALL);
    }
    check(
        workspace(&source, "").path(),
        &[
            ("P Local::Call", TAKES_GLOBAL),
            ("P Protected::Call", TAKES_GLOBAL),
            ("P Internal::Call", TAKES_FIELD),
            ("P Proc::Call", UNDECIDED),
            ("P Rec::Call", UNDECIDED),
            ("P Arm::Call", UNDECIDED),
            ("P Two::Call", UNDECIDED),
            ("P Access Arm::Call", UNDECIDED),
            ("P Moved::Call", UNDECIDED),
            ("P Removed::Call", TAKES_FIELD),
        ],
    );
}

/// The same two states in an app that comes without source.
/// DISCRIMINATION: leave `ObsoleteState` out of `symbol_reference::parse_field`: `P Moved` takes the
/// field.
#[test]
fn a_moved_field_of_an_app_without_source() {
    const B_ID: &str = "97797797-0000-4000-8000-000000000978";
    let table = |id: u32, name: &str, state: &str| {
        serde_json::json!({ "Id": id, "Name": name, "Fields": [
            { "Id": 1, "Name": "No.", "TypeDefinition": { "Name": "Integer" } },
            { "Id": 2, "Name": "Amount", "TypeDefinition": { "Name": "Decimal" },
              "Properties": [{ "Name": "ObsoleteState", "Value": state }] },
        ] })
    };
    let symbols = serde_json::json!({
        "RuntimeVersion": "15.0", "AppId": B_ID, "Name": "B977", "Publisher": "probe", "Version": "1.0.0.0",
        "Tables": [table(50000, "B Moved", "Moved"), table(50001, "B Removed", "Removed")],
    });
    let source = [
        page(50120, "P Moved", "B Moved", CALL),
        page(50121, "P Removed", "B Removed", CALL),
        page(50122, "P Twin", "B Moved", TWIN),
    ]
    .concat();
    let ws = workspace(&source, "");
    write(
        &ws.path().join("app.json"),
        &format!(
            r#"{{"id":"97797797-0000-4000-8000-000000000977","name":"W977","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{B_ID}","name":"B977","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    crate::symbol_app::write_symbol_app(
        &ws.path().join(".alpackages/b.app"),
        B_ID,
        "B977",
        "1.0.0.0",
        &symbols.to_string(),
    );
    check(
        ws.path(),
        &[
            ("P Moved::Call", UNDECIDED),
            ("P Removed::Call", TAKES_FIELD),
            ("P Twin::Call", UNDECIDED),
        ],
    );
}

/// The source table of another app: its `Internal` field is not seen, and whether a friend app's
/// is was never asked of alc; the version that runs may lack the field when B is loaded below the
/// version required (ENG-628).
/// DISCRIMINATION, in `source_table_takes_name`: drop `access_known`: the friend's row takes the
/// field; drop the check for every build: the row of the newer version does.
#[test]
fn a_source_table_of_another_app() {
    const B_ID: &str = "97797797-0000-4000-8000-000000000978";
    let b_src = [
        table(50000, "B Field", FIELD, ""),
        table(
            50001,
            "B Internal",
            "field(2; Amount; Decimal) { Access = Internal; }",
            "",
        ),
    ]
    .concat();
    let w_src = [
        page(50120, "P Field", "B Field", CALL),
        page(50121, "P Internal", "B Internal", CALL),
    ]
    .concat();
    let run = |required: &str, friends: &str, want: &[(&str, (&str, &str))]| {
        let ws = workspace(&w_src, "");
        write(
            &ws.path().join("app.json"),
            &format!(
                r#"{{"id":"97797797-0000-4000-8000-000000000977","name":"W977","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{B_ID}","name":"B977","publisher":"t","version":"{required}"}}]}}"#
            ),
        );
        let b = tempfile::tempdir().unwrap();
        write(
            &b.path().join("app.json"),
            &format!(
                r#"{{"id":"{B_ID}","name":"B977","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[],"internalsVisibleTo":[{friends}]}}"#
            ),
        );
        write(&b.path().join("src/b.al"), &b_src);
        let sources = serde_json::json!({ "sources": [b.path().to_str().unwrap()] });
        write(
            &ws.path().join("al-sem.dependencies.json"),
            &sources.to_string(),
        );
        check(ws.path(), want);
    };
    run(
        "1.0.0.0",
        "",
        &[
            ("P Field::Call", TAKES_FIELD),
            ("P Internal::Call", TAKES_GLOBAL),
        ],
    );
    run(
        "1.0.0.0",
        r#"{"id":"97797797-0000-4000-8000-000000000977","name":"W977","publisher":"t"}"#,
        &[("P Internal::Call", UNDECIDED)],
    );
    run("2.0.0.0", "", &[("P Field::Call", UNDECIDED)]);
}

/// A field that app C's table extension adds to app B's table. alc (18.1.43, 30.0.47) sees it where
/// the page's app names C itself. Where only app M names C, the page global (or the page's procedure
/// of that name, `P Twin`) is taken, unless M propagates its dependencies, which is not read here:
/// so neither is sure.
/// DISCRIMINATION: `extension_app_seen` always true: `P Trans` takes the field (in
/// `source_table_takes_name`) and `P Twin` surely does not write "Txt Log" (in
/// `full::table_field_takes_name`).
#[test]
fn an_extension_field_seen_only_through_another_app() {
    let app = |id: u32, needs: &[u32], source: &str| {
        let dep = |n: u32| {
            serde_json::json!({
                "id": format!("97797797-0000-4000-8000-00000000{n:04}"),
                "name": format!("App {n}"), "publisher": "t", "version": "1.0.0.0",
            })
        };
        let mut json = dep(id);
        json["runtime"] = "15.0".into();
        json["dependencies"] = needs.iter().map(|&n| dep(n)).collect();
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("app.json"), &json.to_string());
        write(&t.path().join("src/a.al"), source);
        t
    };
    const B: u32 = 1;
    const C: u32 = 2;
    const M: u32 = 3;
    const W: u32 = 4;
    let b = app(B, &[], &table(50000, "B T", "", ""));
    let c = app(
        C,
        &[B],
        &format!("tableextension 50010 \"C Ext\" extends \"B T\" {{ fields {{ {FIELD} }} }}\n"),
    );
    let m = app(M, &[C], "codeunit 50020 \"M Cu\" { }\n");
    let source = [
        LOGS.to_string(),
        page(50120, "P Trans", "B T", CALL),
        page(50121, "P Twin", "B T", TWIN),
    ]
    .concat();
    let run = |needs: &[u32], want: &[(&str, (&str, &str))]| {
        let w = app(W, needs, &source);
        let sources: Vec<&str> = [&b, &c, &m]
            .iter()
            .map(|t| t.path().to_str().unwrap())
            .collect();
        write(
            &w.path().join("al-sem.dependencies.json"),
            &serde_json::json!({ "sources": sources }).to_string(),
        );
        check(w.path(), want);
    };
    run(
        &[B, M],
        &[("P Trans::Call", UNDECIDED), ("P Twin::Call", UNDECIDED)],
    );
    run(
        &[B, C, M],
        &[
            ("P Trans::Call", TAKES_FIELD),
            ("P Twin::Call", ("no", "no")),
        ],
    );
}
