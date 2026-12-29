//! ENG-163: declared field references in `alsem query touches --field` and
//! `alsem explain --field` (spec
//! `docs/superpowers/specs/2026-11-24-eng163-declared-field-references-design.md`
//! §8), through the shipped binary so the production use is pinned, not the
//! resolver alone. Fixtures: `tests/fixtures/declared-refs/ws` (its
//! `DRTables.al` header holds the hand counts), `.../ws-niw` (an app declaring
//! `NoImplicitWith`), and a temporary workspace with an embedded-source and a
//! symbol-only dependency (the dependency cases).
//!
//! DISCRIMINATIONS (re-run 2026-11-24 15:50-16:30 UTC after the restart; each
//! break made with Edit, run with `cargo test --test cli cli_declared_refs::`,
//! reverted with Edit and passing again; outcomes recorded beside each test
//! below; logs `/work/.al-sem/tools-notes/eng163/proof{A,A2,B,C,D}.log`).

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::dep_dispatch_fixture as dd;

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/declared-refs/ws")
}

fn run(args: &[&str]) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .output()
        .expect("spawn alsem");
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        out.status.code().unwrap_or(-1),
    )
}

/// `alsem query touches <ws> --table T --field F <extra> --format json`'s payload.
fn touches(ws: &Path, table: &str, field: &str, extra: &[&str]) -> Value {
    let w = ws.to_str().unwrap();
    let mut a = vec!["query", "touches", w, "--table", table, "--field", field];
    a.extend(extra);
    a.extend(["--format", "json", "--deterministic"]);
    let (text, code) = run(&a);
    assert_eq!(code, 0, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    crate::as_v3(v)["payload"].clone()
}

fn declared(p: &Value) -> &Value {
    &p["declaredReferences"]
}

fn rows(p: &Value) -> &Vec<Value> {
    declared(p)["rows"].as_array().unwrap()
}

/// The 1-based line of `file` (under the fixture's `src/`) holding `snippet`.
fn line_of(file: &str, snippet: &str) -> u64 {
    let text = std::fs::read_to_string(fixture().join("src").join(file)).unwrap();
    let hits: Vec<u64> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains(snippet))
        .map(|(i, _)| i as u64 + 1)
        .collect();
    assert_eq!(hits.len(), 1, "{file} line {snippet:?}: {hits:?}");
    hits[0]
}

/// The 0-based column of `needle` on that line.
fn column_of(file: &str, snippet: &str, needle: &str) -> u64 {
    let text = std::fs::read_to_string(fixture().join("src").join(file)).unwrap();
    let l = text.lines().find(|l| l.contains(snippet)).unwrap();
    l.find(needle).unwrap() as u64
}

/// The rows at `line` of `file`, as (kind, via, candidate reason).
fn at(p: &Value, file: &str, line: u64) -> Vec<(String, String, String)> {
    rows(p)
        .iter()
        .filter(|r| {
            r["site"]["line"].as_u64() == Some(line)
                && r["site"]["file"].as_str() == Some(&format!("ws:src/{file}"))
        })
        .map(|r| {
            (
                r["kind"].as_str().unwrap().to_string(),
                r["via"].as_str().unwrap_or("").to_string(),
                r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn one(kind: &str, via: &str, reason: &str) -> Vec<(String, String, String)> {
    vec![(kind.to_string(), via.to_string(), reason.to_string())]
}

/// The hand counts of `DRTables.al`'s header for `"DR Item".Code`.
///
/// DISCRIMINATION (separation, proof 8): the code sites of `fieldTouches` and
/// the declared rows never mix: no declared site is a code site and the code
/// count is untouched. Break: `section_json`'s rows also appended to
/// `fieldTouches` in `render_field_touches`: fails at "no declared row among
/// the code sites"; reverted, passes.
#[test]
fn hand_counts_and_separation() {
    let p = touches(&fixture(), "DR Item", "Code", &[]);
    let c = &declared(&p)["counts"];
    assert_eq!(c["references"], 30, "{c}");
    assert_eq!(c["candidates"], 1, "{c}");
    assert_eq!(c["objects"], 7, "{c}");
    assert_eq!(
        c["byKind"],
        serde_json::json!({"column": 11, "request-page-column": 1,
            "calc-formula-filter-value": 10, "table-relation-target": 4, "link-value": 4})
    );
    assert_eq!(
        c["candidatesByReason"],
        serde_json::json!({"source-table-differs-by-arm": 1})
    );
    // Separation: no declared row among the code sites, no code site among the
    // declared rows, and the code count is the code's alone.
    let code: Vec<(String, u64)> = p["fieldTouches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["site"]["file"].as_str().unwrap().to_string(),
                s["site"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    for r in rows(&p) {
        let k = (
            r["site"]["file"].as_str().unwrap().to_string(),
            r["site"]["line"].as_u64().unwrap(),
        );
        assert!(
            !code.contains(&k),
            "no declared row among the code sites: {k:?}"
        );
    }
    assert!(
        p["fieldTouches"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s.get("holder").is_none()),
        "no code site carries a declared row's keys"
    );
    assert_eq!(p["fieldSummary"]["sites"], code.len());
    assert_eq!(p["absence"]["declared"]["references"], 30, "{p}");
}

/// Every column shape at its line (spec §4.2.4, §4.2.10), and one row's column.
///
/// DISCRIMINATION (column precedence, proof 1): break: `on_host` returns no
/// row for a bare `Code` (as if the page global `Code` shadowed the field, the
/// code walk's `declared_names` rule): fails at `C2` (the P1a case); reverted,
/// passes.
/// DISCRIMINATION (call arguments, proof 5): break: `column`'s
/// `CallExpression` arm skips the arguments: fails at `C6`
/// (`Format(Rec.Code)`); reverted, passes.
#[test]
fn every_column_shape() {
    let p = touches(&fixture(), "DR Item", "Code", &[]);
    let f = "DRPages.al";
    let l = |s: &str| line_of(f, s);
    assert_eq!(
        at(&p, f, l("field(C1; Rec.Code)")),
        one("column", "rec", "")
    );
    // A bare name binds the field over the page global `Code` (P1a).
    assert_eq!(at(&p, f, l("field(C2; Code)")), one("column", "bare", ""));
    // A procedure named without brackets is a call, not a field.
    assert!(at(&p, f, l("field(C3; DoIt)")).is_empty());
    assert_eq!(
        at(&p, f, l("field(C4; V.Code)")),
        one("column", "variable", "")
    );
    assert_eq!(
        at(&p, f, l("field(C5; Code + '')")),
        one("column", "in-expression", "")
    );
    assert_eq!(
        at(&p, f, l("field(C6; Format(Rec.Code))")),
        one("column", "in-call-argument", "")
    );
    assert_eq!(
        at(&p, f, l("field(C7; Rec.Calc(Rec.Code))")),
        one("column", "in-call-argument", "")
    );
    // A bare name in a call argument binds the field over the global (P1c).
    assert_eq!(
        at(&p, f, l("field(C8; Format(Code))")),
        one("column", "in-call-argument", "")
    );
    assert_eq!(at(&p, f, l("field(P1; Code)")), one("column", "bare", ""));
    // A page extension's columns, one bare over its own Codeunit global `Code`.
    assert_eq!(
        at(&p, f, l("field(E1; Rec.Code)")),
        one("column", "rec", "")
    );
    assert_eq!(at(&p, f, l("field(E2; Code)")), one("column", "bare", ""));
    // A request page: no SourceTable, no row (P1f); with one, a row.
    assert!(at(&p, f, l("field(R1; Code)")).is_empty());
    assert_eq!(
        at(&p, f, l("field(R2; Rec.Code)")),
        one("request-page-column", "rec", "")
    );
    // Unknown is not no: an #if-arm SourceTable is a candidate. A SourceTable
    // that resolves nowhere is not "DR Item", which is loaded (spec §4.4,
    // revised 2026-11-27): no row.
    assert_eq!(
        at(&p, f, l("field(ArmCol; Rec.Code)")),
        one("column", "rec", "source-table-differs-by-arm")
    );
    assert!(at(&p, f, l("field(N1; Rec.Code)")).is_empty());
    // A row in an #if arm says so.
    let k1 = rows(&p)
        .iter()
        .find(|r| r["holder"] == "K1")
        .expect("K1's row");
    assert_eq!(k1["conditional"], true);
    // One row's site, column included (the naming node: the member expression).
    let c1 = rows(&p).iter().find(|r| r["holder"] == "C1").unwrap();
    assert_eq!(c1["site"]["line"], l("field(C1; Rec.Code)"));
    assert_eq!(
        c1["site"]["column"],
        column_of(f, "field(C1; Rec.Code)", "Rec.Code")
    );
    assert_eq!(c1["role"], "workspace".replace("workspace", "primary"));
}

/// CalcFormula: every function's source, the `where` sides and every value
/// form (spec §4.2.2, §4.2.6).
///
/// DISCRIMINATION (where sides, proof 2): break: `where_rows` pushes the
/// left side as a host field (`RefTarget::Host`): fails at the `"DR
/// Entry"."Item Code"` filter count (9; got none); reverted, passes.
/// DISCRIMINATION (value forms, proof 3): break: `value_row` returns early
/// when the condition holds the `filter` keyword (no unwrap of
/// `field(filter(Y))`): fails at "Total's field(filter(Code))"; reverted,
/// passes.
#[test]
fn calc_formula_sources_filters_and_value_forms() {
    let f = "DRTables.al";
    let total = line_of(
        f,
        "CalcFormula = sum(\"DR Entry\".Amount where(\"Item Code\"",
    );
    let p = touches(&fixture(), "DR Item", "Code", &[]);
    let forms: Vec<&str> = rows(&p)
        .iter()
        .filter(|r| r["site"]["line"].as_u64() == Some(total))
        .map(|r| r["detail"]["form"].as_str().unwrap())
        .collect();
    assert_eq!(forms, ["field", "filter"], "Total's field(filter(Code))");
    // The FlowFilter forms name "Code Filter".
    let p = touches(&fixture(), "DR Item", "Code Filter", &[]);
    let forms: Vec<&str> = rows(&p)
        .iter()
        .map(|r| r["detail"]["form"].as_str().unwrap())
        .collect();
    assert_eq!(forms, ["upperlimit", "upperlimit-filter"]);
    // The left sides are fields of the target table.
    let p = touches(&fixture(), "DR Entry", "Item Code", &[]);
    assert_eq!(declared(&p)["counts"]["byKind"]["calc-formula-filter"], 9);
    // const(…) and a literal filter(…) name only their left side (Code5 is
    // also the left side of DR Card's `SubPageLink … Code5 = const('A')`).
    for (f5, kinds) in [
        // Rows sort by object display: `Page "DR Card"` before `Table "DR Item"`.
        ("Code5", vec!["link-filter", "calc-formula-filter"]),
        ("Code6", vec!["calc-formula-filter"]),
    ] {
        let p = touches(&fixture(), "DR Entry", f5, &[]);
        let got: Vec<&str> = rows(&p)
            .iter()
            .map(|r| r["kind"].as_str().unwrap())
            .collect();
        assert_eq!(got, kinds, "{f5}");
    }
    // The source of every field-reading function, a namespace-qualified one too;
    // count / exist name a table.
    let p = touches(&fixture(), "DR Entry", "Amount", &[]);
    let fns: Vec<&str> = rows(&p)
        .iter()
        .map(|r| r["detail"]["function"].as_str().unwrap())
        .collect();
    assert_eq!(fns, ["sum", "max", "min", "average", "lookup", "sum"]);
    assert!(
        rows(&p)
            .iter()
            .all(|r| r["kind"] == "calc-formula-source" && r["candidate"].is_null())
    );
}

/// TableRelation: a field target, a one-field key, a two-field key, three
/// branches with their conditions and `where`, a namespace-qualified table,
/// a page control, a table-extension `modify`, and a `T.F` whose field is
/// also a table's name (spec §4.2.2, §4.2.5, §4.2.8, §4.2.9).
///
/// DISCRIMINATION (dotted targets, proof 4): break: the Dotted arm always
/// reads the last segment as the field (`true || ends_in_field`): fails at the
/// first relation list (labelled "branch 3 of 3": `"Item Ref"`'s one-segment
/// relation to the table's key is gone); reverted, passes.
/// DISCRIMINATION (branches, proof 6): break: `table_relation` keeps the
/// first branch only: fails at "branch 3 of 3"; reverted, passes.
#[test]
fn table_relation_shapes() {
    let f = "DRTables.al";
    let p = touches(&fixture(), "DR Item", "Code", &[]);
    let rel: Vec<(String, Value, bool)> = rows(&p)
        .iter()
        .filter(|r| r["kind"] == "table-relation-target")
        .map(|r| {
            (
                r["holder"].as_str().unwrap().to_string(),
                r["detail"]["branch"].clone(),
                r["detail"]["implied"] == "primary-key",
            )
        })
        .collect();
    assert_eq!(
        rel,
        vec![
            ("C10".to_string(), Value::Null, false),
            ("Item No.".to_string(), Value::Null, false),
            ("Item Ref".to_string(), Value::Null, true),
            ("No.".to_string(), serde_json::json!(3), false),
        ],
        "branch 3 of 3"
    );
    let b3 = rows(&p).iter().find(|r| r["holder"] == "No.").unwrap();
    assert_eq!(b3["detail"]["branches"], 3);
    assert_eq!(
        b3["site"]["line"],
        line_of(f, "TableRelation = if (Type = const(A))")
    );
    // Ns."DR Entry" (a namespace-qualified table) and the table extension's
    // modify name DR Entry's one-field key.
    let p = touches(&fixture(), "DR Entry", "Entry No.", &[]);
    let holders: Vec<(&str, &str)> = rows(&p)
        .iter()
        .map(|r| (r["object"].as_str().unwrap(), r["holder"].as_str().unwrap()))
        .collect();
    assert_eq!(
        holders,
        [
            ("Table \"DR Line\"", "Entry Ref"),
            ("TableExtension \"DR Item Ext\"", "Name")
        ],
        "Ns.\"DR Entry\" names the table's key"
    );
    // A two-field key: a candidate; branch 2 a match. `"DR Item"."DR Pair"`
    // is no table "DR Pair" of a namespace "DR Item" (none is declared; sol
    // r10): it names no key of "DR Pair".
    let p = touches(&fixture(), "DR Pair", "A", &[]);
    assert_eq!(declared(&p)["counts"]["references"], 1);
    assert_eq!(
        declared(&p)["counts"]["candidatesByReason"],
        serde_json::json!({"relation-key-field-not-decided": 1})
    );
    // N3: "DR Item"."DR Pair" is the field reading only, a match (it was
    // `target-reading-ambiguous` while a table reading ignored namespaces).
    let p = touches(&fixture(), "DR Item", "DR Pair", &[]);
    assert_eq!(
        at(&p, f, line_of(f, "TableRelation = \"DR Item\".\"DR Pair\"")),
        one("table-relation-target", "", "")
    );
    // The branch conditions and a branch's where are host / target fields.
    let p = touches(&fixture(), "DR Line", "Type", &[]);
    assert_eq!(
        declared(&p)["counts"]["byKind"],
        serde_json::json!({"table-relation-condition": 2})
    );
    let p = touches(&fixture(), "DR Item", "Name", &[]);
    assert_eq!(
        declared(&p)["counts"]["byKind"],
        serde_json::json!({"column": 1, "table-relation-filter": 1})
    );
}

/// SubPageLink and RunPageLink: the left side a field of the linked page's
/// table, the value a host field; a `RunObject` page not loaded is a candidate.
///
/// DISCRIMINATION (link sides, review r1 finding 5, 2026-11-24): break: a
/// link's left side judged on the host page's table (`on_host`) instead of the
/// linked page's: fails at the `"DR Entry"."Item Code"` reference count (13);
/// reverted, passes.
#[test]
fn page_links() {
    let p = touches(&fixture(), "DR Entry", "Item Code", &[]);
    let c = &declared(&p)["counts"];
    assert_eq!(c["references"], 13, "{c}");
    assert_eq!(c["byKind"]["link-filter"], 2, "{c}");
    assert_eq!(
        c["candidatesByReason"],
        serde_json::json!({"linked-page-not-resolved": 1})
    );
    let p = touches(&fixture(), "DR Item", "Code", &[]);
    let links: Vec<(&str, &str)> = rows(&p)
        .iter()
        .filter(|r| r["kind"] == "link-value")
        .map(|r| {
            (
                r["detail"]["link"].as_str().unwrap(),
                r["detail"]["form"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        links,
        [
            ("SubPageLink", "field"),
            ("SubPageLink", "filter"),
            ("RunPageLink", "field"),
            ("RunPageLink", "field")
        ]
    );
}

/// A table extension's field is a field of the table (merged): a column shows
/// it, and a `T.F` relation target names it (the `T.F` reading needs the
/// merged field list).
///
/// DISCRIMINATION (extension fields, proof 9, 2026-11-24): break: `has_field`
/// skips fields whose `declaring_object_id` is not the table's own: fails at
/// "the extension field's T.F relation" (the row is gone); reverted, passes.
#[test]
fn an_extension_field_column() {
    let p = touches(&fixture(), "DR Item", "Ext Code", &[]);
    assert_eq!(
        at(
            &p,
            "DRPages.al",
            line_of("DRPages.al", "field(C9; Rec.\"Ext Code\")")
        ),
        one("column", "rec", ""),
        "the extension field's column"
    );
    assert_eq!(
        at(
            &p,
            "DRTables.al",
            line_of("DRTables.al", "TableRelation = \"DR Item\".\"Ext Code\"")
        ),
        one("table-relation-target", "", ""),
        "the extension field's T.F relation"
    );
}

/// `NoImplicitWith` (P1e): a bare column name never binds to Rec, in the
/// default (cross-app) model and the `--single-app` one. Every assembly entry
/// (single-app, its edited form, cross-app and the session's cached cross-app)
/// marks the flag through the one `settle_object_rows`, so these two runs reach
/// both assembly families; the engine-host test reaches the session's.
///
/// DISCRIMINATION (NoImplicitWith, review r1 finding 5, 2026-11-24): break:
/// `on_host` ignores `d.no_implicit_with`: fails at "cross-app" (`N1` is
/// listed); reverted, passes.
#[test]
fn no_implicit_with_bare_name_gives_no_row() {
    let ws = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/declared-refs/ws-niw");
    for (mode, extra) in [
        ("cross-app", &[][..]),
        ("single-app", &["--single-app"][..]),
    ] {
        let p = touches(&ws, "NW Item", "Code", extra);
        let holders: Vec<&str> = rows(&p)
            .iter()
            .map(|r| r["holder"].as_str().unwrap())
            .collect();
        assert_eq!(holders, ["N2"], "{mode}");
    }
}

/// Review sol r1, findings 2 and 3. A column receiver that names a source-table
/// field in one `#if` arm and a global in the other is a candidate for both
/// (`source-table-differs-by-arm`), never dropped on one side; `(Rec).F` and
/// `(V).F` report what `Rec.F` and `V.F` report.
///
/// DISCRIMINATION (per-arm precedence, finding 2, 2026-11-25): break: the
/// multi-arm `Variable` case reads only the first arm (`arm(&looks[0])` for
/// every arm count): fails at "PA G.HasValue" (no row); reverted, passes.
/// DISCRIMINATION (parentheses, finding 3, 2026-11-25): break: the lowerer's
/// parenthesis unwrap removed: fails at "(Rec).Code" (`C6` gone); reverted,
/// passes.
#[test]
fn arm_precedence_and_parenthesized_receivers() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    let al = r#"table 50310 "PA Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Pic; Media) { }
    }
    keys { key(PK; Code) { } }
}

table 50311 "PA Other"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50312 "PA G"
{
    fields
    {
        field(1; Id; Code[20]) { }
        field(2; HasValue; Boolean) { }
    }
    keys { key(PK; Id) { } }
}

page 50313 "PA Arms"
{
#if X
    SourceTable = "PA Item";
#else
    SourceTable = "PA Other";
#endif
    layout { area(Content) { field(C5; Pic.HasValue) { } } }
    var
        Pic: Record "PA G";
}

page 50314 "PA Paren"
{
    SourceTable = "PA Item";
    layout
    {
        area(Content)
        {
            field(C6; (Rec).Code) { }
            field(C7; (V).Code) { }
            field(C8; Rec.Code) { }
            field(C9; V.Code) { }
        }
    }
    var
        V: Record "PA Other";
}
"#;
    std::fs::write(tmp.path().join("src/PA.al"), al).unwrap();
    std::fs::write(
        tmp.path().join("app.json"),
        r#"{"id":"16316316-0000-4000-8000-0000000001d1","name":"PA","publisher":"DR","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let rows_of = |table: &str, field: &str| -> Vec<(String, String, String)> {
        let p = touches(tmp.path(), table, field, &[]);
        rows(&p)
            .iter()
            .map(|r| {
                (
                    r["holder"].as_str().unwrap().to_string(),
                    r["via"].as_str().unwrap_or("").to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    };
    let row =
        |h: &str, via: &str, reason: &str| (h.to_string(), via.to_string(), reason.to_string());
    let arms = "source-table-differs-by-arm";
    assert_eq!(
        rows_of("PA G", "HasValue"),
        [row("C5", "variable", arms)],
        "PA G.HasValue"
    );
    assert_eq!(
        rows_of("PA Item", "Pic"),
        [row("C5", "variable", arms)],
        "PA Item.Pic"
    );
    assert_eq!(
        rows_of("PA Item", "Code"),
        [row("C6", "rec", ""), row("C8", "rec", "")],
        "(Rec).Code"
    );
    assert_eq!(
        rows_of("PA Other", "Code"),
        [row("C7", "variable", ""), row("C9", "variable", "")],
        "(V).Code"
    );
}

/// `aldump --declared-refs-bytes` (the byte census behind the CHANGELOG's
/// figures): one JSON document; with no dependency the row cache holds the
/// rows and the model shares them (no second copy). Since the speed fix the
/// syntax trees hold none (the rows are built on demand).
#[test]
fn declared_refs_bytes_reports_each_holder_once() {
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .arg("--declared-refs-bytes")
        .arg(fixture())
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    let holder = |name: &str| -> &Value {
        v["holders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["holder"] == name)
            .unwrap_or_else(|| panic!("{name} in {v:#}"))
    };
    let cache = holder("row cache: workspace files");
    let n = cache["rows"].as_u64().unwrap();
    assert!(n > 0, "{v:#}");
    let model = holder("model (workspace objects)");
    assert_eq!(model["rows"], 0, "{v:#}");
    assert_eq!(model["sharedRows"], n, "{v:#}");
    assert!(
        v["holders"]
            .as_array()
            .unwrap()
            .iter()
            .all(|h| !h["holder"].as_str().unwrap_or("").contains("trees")),
        "no syntax tree holds declared references: {v:#}"
    );
    assert!(v["totalBytes"].as_u64().unwrap() > 0);
}

/// Review r1, findings 1-3: a part whose page name starts with an object-kind
/// word (`"Report Lines"`) is a page, not a report; `Pic.HasValue` with no
/// global `Pic` names the field `Pic` (a method follows it); `Recs[1].Name` on
/// an `array of Record` global names that table's field.
///
/// DISCRIMINATION (part target, finding 1, 2026-11-24): break: `linked_page`
/// strips the kind word for parts too (`run_object` always true): fails at
/// "the Report Lines part"; reverted, passes.
/// DISCRIMINATION (undeclared variable, finding 2): break: the resolver's
/// `Variable`-with-no-global arm removed: fails at "Pic.HasValue"; reverted,
/// passes (run before the field-before-global rule existed; that rule now also
/// reaches `C2`).
/// DISCRIMINATION (field before global, confirmation 5b, 2026-11-25; re-run on
/// the per-arm form after sol r1): break: the arm closure's `binds` forced
/// false: fails at "Pic.HasValue" (`C4` gone: read as field `HasValue` of the
/// global's table); reverted, passes.
/// DISCRIMINATION (array receiver, finding 3): break: the lowerer's subscript
/// arm off (`array` always `None`): fails at "Recs[1].Name"; reverted, passes.
/// Break: the model's `array[n] of` element-type strip off: fails at
/// "Recs[1].Name"; reverted, passes.
#[test]
fn kind_word_page_names_undeclared_receivers_and_record_arrays() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    let al = r#"table 50300 "RV Item"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Pic; Media) { }
    }
    keys { key(PK; Code) { } }
}

table 50301 "RV Line"
{
    fields
    {
        field(1; "Item Code"; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; "Item Code") { } }
}

page 50302 "Report Lines"
{
    PageType = ListPart;
    SourceTable = "RV Line";
    layout { area(Content) { field(L1; Rec.Name) { } } }
}

page 50303 "RV Card"
{
    SourceTable = "RV Item";
    layout
    {
        area(Content)
        {
            field(C2; Pic.HasValue) { }
            field(C3; Recs[1].Name) { }
            part(P1; "Report Lines") { SubPageLink = "Item Code" = field(Code); }
        }
    }
    var
        Recs: array[2] of Record "RV Line";
}

page 50304 "RV Card2"
{
    SourceTable = "RV Item";
    layout { area(Content) { field(C4; Pic.HasValue) { } } }
    var
        Pic: Record "RV Line";
}
"#;
    std::fs::write(tmp.path().join("src/RV.al"), al).unwrap();
    std::fs::write(
        tmp.path().join("app.json"),
        r#"{"id":"16316316-0000-4000-8000-0000000001c1","name":"RV","publisher":"DR","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let holders = |table: &str, field: &str| -> Vec<(String, String)> {
        let p = touches(tmp.path(), table, field, &[]);
        rows(&p)
            .iter()
            .map(|r| {
                (
                    r["holder"].as_str().unwrap().to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    };
    let one = |h: &str| vec![(h.to_string(), String::new())];
    assert_eq!(
        holders("RV Line", "Item Code"),
        one("P1"),
        "the Report Lines part"
    );
    // `RV Card2` also declares a global `Pic`: the host field wins (P1a).
    assert_eq!(
        holders("RV Item", "Pic"),
        [
            ("C2".to_string(), String::new()),
            ("C4".to_string(), String::new())
        ],
        "Pic.HasValue"
    );
    assert_eq!(
        holders("RV Line", "Name"),
        // Rows sort by object display: `Page "RV Card"` before `Page "Report Lines"`.
        [
            ("C3".to_string(), String::new()),
            ("L1".to_string(), String::new())
        ],
        "Recs[1].Name"
    );
}

/// What is searched and not, per mode, and the narrowed code-side entries
/// (spec §5.1: no entry kind removed).
#[test]
fn not_searched_per_mode() {
    let p = touches(&fixture(), "DR Item", "Code", &[]);
    let kinds = |p: &Value| -> Vec<String> {
        p["searched"]["notSearched"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["kind"].as_str().unwrap().to_string())
            .collect()
    };
    let k = kinds(&p);
    for want in [
        "calcformula",
        "tablerelation",
        "columns",
        "declared-kinds-not-searched",
        "dependency-declarations",
    ] {
        assert!(k.iter().any(|x| x == want), "{want} in {k:?}");
    }
    let columns = p["searched"]["notSearched"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "columns")
        .unwrap();
    assert!(
        columns["what"]
            .as_str()
            .unwrap()
            .contains("page and request-page columns are searched")
    );
    assert_eq!(
        declared(&p)["notSearched"],
        serde_json::json!(
            p["searched"]["notSearched"]
                .as_array()
                .unwrap()
                .iter()
                .filter(
                    |n| ["declared-kinds-not-searched", "dependency-declarations"]
                        .contains(&n["kind"].as_str().unwrap())
                )
                .cloned()
                .collect::<Vec<_>>()
        )
    );
}

/// The dependency cases (spec §8): a dependency page's column (a dependency
/// row), a base page two apps declare (`base-page-ambiguous`), a symbol-only
/// dependency whose FlowField names the field (not in the rows; named in
/// `notSearched`), and `--single-app` (dependency objects not in the model).
#[test]
fn dependency_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = format!(
        "{}\npage 12 \"Dep Cust Card\"\n{{\n    SourceTable = Customer;\n    layout {{ area(Content) {{ field(DepNo; Rec.\"No.\") {{ }} }} }}\n}}\n\
         table 13 DepTwin\n{{\n    fields {{ field(1; K; Code[10]) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n\
         page 14 \"Twin Card\"\n{{\n    SourceTable = DepTwin;\n    layout {{ area(Content) {{ field(TwinK; Rec.K) {{ }} }} }}\n}}\n",
        DEP_LIB_AL_FOR_TEST
    );
    let extra = r#"page 50180 "Dep Cust Card"
{
    SourceTable = Customer;
    layout { area(Content) { field(WsNo; Rec."No.") { } } }
}

table 50182 DepTwin
{
    fields { field(1; K; Code[10]) { } }
    keys { key(PK; K) { } }
}

table 50183 "Ws Rel"
{
    fields
    {
        field(1; R; Code[10]) { TableRelation = DepTwin; }
        field(2; R2; Code[10]) { TableRelation = DepTwin.K where(Active = const(true)); }
    }
}

pageextension 50181 "Ws Card Ext" extends "Dep Cust Card"
{
    layout { addlast(Content) { field(ExtNo; Rec."No.") { } } }
}
"#;
    dd::write_own_lib(tmp.path(), extra, &lib);
    // Table `K` of namespace `DepTwin`: `DepTwin.K` reads as it (the table
    // reading) and as field `K` of the twice-declared table `DepTwin` (sol
    // r10: a table reading needs its namespace, so the twin is spelled as a
    // name a namespace can have).
    std::fs::write(
        tmp.path().join("src/K.al"),
        "namespace DepTwin;\n\ntable 50184 K\n{\n    fields\n    {\n        field(1; Id; Code[10]) { }\n        field(2; Active; Boolean) { }\n    }\n    keys { key(PK; Id) { } }\n}\n",
    )
    .unwrap();
    // A symbol-only dependency: its FlowField's formula names Customer."No.".
    const SYM_GUID: &str = "cccc1630-0000-0000-0000-000000000163";
    let sym = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":70000,"Name":"Sym Stats","Fields":[{{"Id":1,"Name":"N","TypeDefinition":{{"Name":"Integer"}},"Properties":[{{"Name":"FieldClass","Value":"FlowField"}},{{"Name":"CalcFormula","Value":"count(Customer where(\"No.\" = field(N)))"}}]}}]}}],"AppId":"{SYM_GUID}","Name":"SymOnly","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_symbol_app(
        &tmp.path().join(".alpackages/probe_SymOnly_1.0.0.0.app"),
        SYM_GUID,
        "SymOnly",
        "1.0.0.0",
        &sym,
    );
    let app = std::fs::read_to_string(tmp.path().join("app.json")).unwrap();
    let app = app.replacen(
        "\"dependencies\":[",
        &format!(
            "\"dependencies\":[{{\"id\":\"{SYM_GUID}\",\"name\":\"SymOnly\",\"publisher\":\"probe\",\"version\":\"1.0.0.0\"}},"
        ),
        1,
    );
    assert!(
        app.contains(SYM_GUID),
        "fixture: the symbol-only dependency is declared"
    );
    std::fs::write(tmp.path().join("app.json"), app).unwrap();

    let p = touches(tmp.path(), "Customer", "No.", &[]);
    let got: Vec<(String, String, String)> = rows(&p)
        .iter()
        .map(|r| {
            (
                r["holder"].as_str().unwrap().to_string(),
                r["role"].as_str().unwrap().to_string(),
                r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            // Both pages display as `Page "Dep Cust Card"`; `dep:` sorts first.
            ("DepNo".to_string(), "dependency".to_string(), String::new()),
            ("WsNo".to_string(), "primary".to_string(), String::new()),
            (
                "ExtNo".to_string(),
                "primary".to_string(),
                "base-page-ambiguous".to_string()
            ),
        ]
    );
    let ns = &declared(&p)["notSearched"];
    let sym_entry = ns
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "symbol-only-dependency-declarations")
        .unwrap_or_else(|| panic!("the symbol-only app is named: {ns}"));
    assert_eq!(sym_entry["apps"], 1);
    assert_eq!(declared(&p)["searched"]["dependencySourceApps"], 1);
    // A table name two apps declare: the workspace's relation to `DepTwin` may
    // mean either (both are visible to the workspace), so it is a candidate,
    // never a match; the dependency page sees only its own app's (sol r12).
    //
    // The same for a one-segment relation to that name, which names the
    // table's key `K` (review r1, finding 4).
    //
    // DISCRIMINATION (candidates, proof 7): break: `Tables::lookup` resolves an
    // ambiguous name to its first table: fails here (the column becomes a
    // match); reverted, passes.
    // DISCRIMINATION (one-segment ambiguous relation, review r1 finding 4,
    // 2026-11-24): break: the `(false, false)` arm's `read_a` candidate
    // removed: fails here (the `R` row is gone); reverted, passes. (Since sol r1
    // an ambiguous table reading is in play, so this shape reaches `read_a`'s
    // `Ambiguous` arm through `(true, false)`.)
    //
    // `DepTwin.K where(Active = …)` (sol r1, finding 1): read as the table
    // `K` of namespace `DepTwin` (key `Id`) or as field `K` of the
    // twice-declared table `DepTwin`; both
    // readings are in play, so the target and its filter are candidates for
    // both, never a confirmed `K.Id` / `K.Active`.
    //
    // DISCRIMINATION (sol r1 finding 1, 2026-11-25): break: `readings` treats
    // an ambiguous lookup as a failed reading again (`b_ok` only for one
    // table): fails at "R2 on K.Id" (a confirmed match); reverted, passes.
    let cand = |table: &str, field: &str| -> Vec<(String, String)> {
        let p = touches(tmp.path(), table, field, &[]);
        rows(&p)
            .iter()
            .map(|r| {
                (
                    r["holder"].as_str().unwrap().to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    };
    let r2 = || vec![("R2".to_string(), "target-reading-ambiguous".to_string())];
    assert_eq!(cand("50184", "Id"), r2(), "R2 on K.Id");
    assert_eq!(cand("50184", "Active"), r2(), "R2's filter on K.Active");
    let p = touches(tmp.path(), "50182", "K", &[]);
    let twin: Vec<(&str, &str)> = rows(&p)
        .iter()
        .map(|r| {
            (
                r["holder"].as_str().unwrap(),
                r["candidate"]["reason"].as_str().unwrap_or(""),
            )
        })
        .collect();
    // The dependency page `"Twin Card"` cannot see the workspace's `DepTwin`
    // (a dependency never sees its dependents; review sol r12, finding 2):
    // its column `TwinK` is the dependency's own `DepTwin.K`, a match there and
    // no row here (observed 2026-11-28: the original expectation failed with
    // exactly the `TwinK` row gone). The workspace's relations see both
    // tables: ambiguous.
    assert_eq!(
        twin,
        [("R", "table-ambiguous"), ("R2", "target-reading-ambiguous")]
    );
    let p = touches(tmp.path(), "13", "K", &[]);
    let dep_twin: Vec<(&str, &str)> = rows(&p)
        .iter()
        .map(|r| {
            (
                r["holder"].as_str().unwrap(),
                r["candidate"]["reason"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert!(
        dep_twin.contains(&("TwinK", "")),
        "the dependency page binds its own app's DepTwin: {dep_twin:?}"
    );
    // Single-app: the workspace's rows only, and the dependency objects named.
    let p = touches(tmp.path(), "Ws Flag", "Entry No.", &["--single-app"]);
    assert!(
        declared(&p)["notSearched"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "dependency-declarations")
    );
}

/// `field-list-incomplete` (spec §4.4): `"MI Item"."MI Key"` reads as the table
/// "MI Key" (its one-field key `K`) only because "MI Item" has no field "MI
/// Key". With a declared dependency the build could not load, an extension
/// there may add that field, so the row is a candidate, not a match.
///
/// The three ways a package is not loaded, each from the typed ledger flag
/// (`FreshCoverage::a_package_not_loaded`, review r1 finding 6): a declared
/// dependency with no package ("is missing"), a declared one whose package's
/// symbols cannot be read ("could not be read"), and a package whose manifest
/// cannot be read (an unidentified package).
///
/// DISCRIMINATION (field-list-incomplete): break: the Dotted arm's
/// `ask.incomplete` guard removed (always `read_a`): fails at "a missing
/// package makes it a candidate"; reverted, passes.
/// DISCRIMINATION (the flag's two sources, 2026-11-24): break: the ledger part
/// of `FreshCoverage::a_package_not_loaded` off: fails at "a missing package";
/// break: its `unidentified_packages` part off: fails at "an unidentified
/// package" only (so the unreadable package comes through the ledger); each
/// reverted, passes.
#[test]
fn a_missing_dependency_makes_the_field_list_incomplete() {
    // `MI."MI Key"`: the table reading is table "MI Key" of namespace `MI`
    // (valid AL since sol r10's namespace check; it was `"MI Item"."MI
    // Key"`, which reads as a namespace "MI Item" no AL can declare); the
    // field reading's table `MI` is no table, so a missing package may hold it.
    let al = "namespace MI;\n\ntable 50290 \"MI Item\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Ref; Code[20]) { TableRelation = MI.\"MI Key\"; }\n    }\n    keys { key(PK; Code) { } }\n}\n\ntable 50291 \"MI Key\"\n{\n    fields { field(1; K; Code[20]) { } }\n    keys { key(PK; K) { } }\n}\n";
    let ws = |deps: &str| {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/MI.al"), al).unwrap();
        std::fs::write(
            tmp.path().join("app.json"),
            format!(
                r#"{{"id":"16316316-0000-4000-8000-0000000001b1","name":"MI","publisher":"DR","version":"1.0.0.0","dependencies":[{deps}]}}"#
            ),
        )
        .unwrap();
        tmp
    };
    let reason = |tmp: &tempfile::TempDir| -> Vec<(String, String)> {
        let p = touches(tmp.path(), "MI Key", "K", &[]);
        rows(&p)
            .iter()
            .map(|r| {
                (
                    r["holder"].as_str().unwrap().to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    };
    let complete = ws("");
    assert_eq!(
        reason(&complete),
        [("Ref".to_string(), String::new())],
        "precondition: with every package loaded, the key reading is a match"
    );
    let missing = ws(
        r#"{"id":"16316316-0000-4000-8000-0000000001b2","name":"MI Missing","publisher":"DR","version":"1.0.0.0"}"#,
    );
    assert_eq!(
        reason(&missing),
        [("Ref".to_string(), "field-list-incomplete".to_string())],
        "a missing package makes it a candidate"
    );
    // A declared package whose symbols are not JSON.
    const BAD: &str = "16316316-0000-4000-8000-0000000001b3";
    let unreadable = ws(&format!(
        r#"{{"id":"{BAD}","name":"MI Bad","publisher":"DR","version":"1.0.0.0"}}"#
    ));
    crate::symbol_app::write_symbol_app(
        &unreadable.path().join(".alpackages/DR_MI Bad_1.0.0.0.app"),
        BAD,
        "MI Bad",
        "1.0.0.0",
        "{ this is not json",
    );
    assert_eq!(
        reason(&unreadable),
        [("Ref".to_string(), "field-list-incomplete".to_string())],
        "an unreadable package makes it a candidate"
    );
    // A package whose manifest cannot be read at all.
    let unidentified = ws("");
    std::fs::create_dir_all(unidentified.path().join(".alpackages")).unwrap();
    std::fs::write(
        unidentified.path().join(".alpackages/junk.app"),
        b"not a package",
    )
    .unwrap();
    assert_eq!(
        reason(&unidentified),
        [("Ref".to_string(), "field-list-incomplete".to_string())],
        "an unidentified package makes it a candidate"
    );
}

/// Review sol r2: a source table or a `T.F` target named by two apps never
/// gives a confirmed reference the other reading could take away.
/// - `ZA Arms`'s first `SourceTable` arm, "ZA Item", is declared by the
///   workspace and the dependency, both with a Media `Pic`; the second arm's
///   table has none; a global `Pic: Record "ZA G"`. `Pic.HasValue` is a
///   candidate for the host field and for `"ZA G".HasValue`, never a match.
/// - `ZMT.F where(Active = …)` with both `ZMT` tables lacking `F` and a
///   table `F` of namespace `ZMT` (key `Id`, field `Active`; since sol r10 a
///   table reading needs its namespace): with every package loaded the table
///   reading is a match; with a declared package missing (it may add `T.F`),
///   the target and its filter are `field-list-incomplete` candidates.
///
/// DISCRIMINATION (ambiguous arm, 2026-11-26): break: the `arm` closure's
/// `Ambiguous` case removed: fails at "ZA G.HasValue" (a confirmed match);
/// reverted, passes.
/// DISCRIMINATION (incomplete with an ambiguous T, 2026-11-26): break:
/// `readings`' `b_maybe` only for one table (`Lookup::One`): fails at "F.Id,
/// package missing" (a confirmed match); reverted, passes.
#[test]
fn ambiguous_arms_and_incomplete_ambiguous_targets() {
    let lib = format!(
        "{}\ntable 20 \"ZA Item\"\n{{\n    fields {{ field(1; Code; Code[10]) {{ }} field(2; Pic; Media) {{ }} }}\n    keys {{ key(PK; Code) {{ }} }}\n}}\n\
         table 21 ZMT\n{{\n    fields {{ field(1; K; Code[10]) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n",
        DEP_LIB_AL_FOR_TEST
    );
    let extra = r#"table 50320 "ZA Item"
{
    fields
    {
        field(1; Code; Code[10]) { }
        field(2; Pic; Media) { }
    }
    keys { key(PK; Code) { } }
}

table 50321 "ZA Other"
{
    fields { field(1; Code; Code[10]) { } }
    keys { key(PK; Code) { } }
}

table 50322 "ZA G"
{
    fields
    {
        field(1; Id; Code[10]) { }
        field(2; HasValue; Boolean) { }
    }
    keys { key(PK; Id) { } }
}

page 50323 "ZA Arms"
{
#if X
    SourceTable = "ZA Item";
#else
    SourceTable = "ZA Other";
#endif
    layout { area(Content) { field(Z1; Pic.HasValue) { } } }
    var
        Pic: Record "ZA G";
}

table 50324 ZMT
{
    fields { field(1; K; Code[10]) { } }
    keys { key(PK; K) { } }
}

table 50326 "ZM Rel"
{
    fields { field(1; ZR; Code[10]) { TableRelation = ZMT.F where(Active = const(true)); } }
}
"#;
    let tmp = tempfile::tempdir().unwrap();
    dd::write_own_lib(tmp.path(), extra, &lib);
    // Table `F` of namespace `ZMT`, so `ZMT.F`'s table reading is a table a
    // namespace holds (sol r10); its field reading is field `F` of the
    // twice-declared table `ZMT`, which neither declares.
    std::fs::write(
        tmp.path().join("src/F.al"),
        "namespace ZMT;\n\ntable 50325 F\n{\n    fields\n    {\n        field(1; Id; Code[10]) { }\n        field(2; Active; Boolean) { }\n    }\n    keys { key(PK; Id) { } }\n}\n",
    )
    .unwrap();
    let cand = |table: &str, field: &str| -> Vec<(String, String)> {
        let p = touches(tmp.path(), table, field, &[]);
        rows(&p)
            .iter()
            .filter(|r| r["role"] == "primary")
            .map(|r| {
                (
                    r["holder"].as_str().unwrap().to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect()
    };
    let arms = "source-table-differs-by-arm".to_string();
    assert_eq!(
        cand("50322", "HasValue"),
        [("Z1".to_string(), arms.clone())],
        "ZA G.HasValue"
    );
    assert_eq!(
        cand("50320", "Pic"),
        [("Z1".to_string(), arms)],
        "ZA Item.Pic"
    );
    let zr = |reason: &str| vec![("ZR".to_string(), reason.to_string())];
    assert_eq!(
        cand("50325", "Id"),
        zr(""),
        "precondition: F.Id, every package loaded"
    );
    assert_eq!(cand("50325", "Active"), zr(""), "precondition: F.Active");
    // A declared package that is not there.
    let app = std::fs::read_to_string(tmp.path().join("app.json")).unwrap();
    let app = app.replacen(
        "\"dependencies\":[",
        "\"dependencies\":[{\"id\":\"16316316-0000-4000-8000-0000000001e9\",\"name\":\"ZM Missing\",\"publisher\":\"DR\",\"version\":\"1.0.0.0\"},",
        1,
    );
    assert!(
        app.contains("ZM Missing"),
        "fixture: the missing package is declared"
    );
    std::fs::write(tmp.path().join("app.json"), app).unwrap();
    let inc = "field-list-incomplete";
    assert_eq!(cand("50325", "Id"), zr(inc), "F.Id, package missing");
    assert_eq!(
        cand("50325", "Active"),
        zr(inc),
        "F.Active, package missing"
    );
}

/// Review sol r3: a field list not known in full is never proof that a field
/// is absent, on every path that decides on it (`holds`).
/// - (a) `ZST.F2 where(Active = …)` (`F2` of namespace `ZST`, sol r10) where
///   `ZST` names only a table
///   extension whose base ("ZS Base") is not loaded (its stub's field list is
///   not known) and `F2` is a table: the target and its filter are
///   `field-list-incomplete` candidates even with every package loaded. (A
///   stub whose base is loaded names an extension, not a table: a no then,
///   since sol r6.)
/// - (b) `ZB One`'s source table "ZB Item" is declared by two apps, neither
///   with a field `Pic`; a global `Pic: Record "ZB G"`. `Pic.HasValue` is the
///   global's field; with a declared package missing (it may add `Pic` to
///   "ZB Item") it is a `field-list-incomplete` candidate.
/// - (c) `ZC One`'s source table "ZC Item" is declared by two apps, only the
///   dependency's with a field `Pic`: `Pic.HasValue` is a `table-ambiguous`
///   candidate for the global's field.
///
///
/// Review sol r4: every reading is `Yes` / `No` / `Maybe` end to end.
/// - (1) `"ZQ T".ZQF where(Active = …)` where `"ZQ T"` has `ZQF` and `Active`
///   and the name `ZQF` is also a stub-only table: the table reading may apply,
///   so the target and its filter are candidates.
/// - (2) `"ZP T".ZPF where(Active = …)` where `"ZP T"` has `Active` but not
///   `ZPF` and no table `ZPF` exists: confirmed with every package loaded (the
///   one table named), a candidate with a package missing (it may add `ZPF`).
/// - (3) `ZH One`'s source table is not loaded: with a package missing it may
///   be there, with a field `Pic`, so the global's `Pic.HasValue` is a
///   candidate. (3b) `ZH Ext` extends a page that is not loaded: its host is
///   not known, so the global's reading is a `base-page-not-resolved`
///   candidate even with every
///   package loaded.
/// - (4) the census: `count(ZKT.ZKF)` with a table `ZKF` and a table `ZKT`
///   without a field `ZKF`: no field with every package loaded, a candidate
///   with a package missing.
/// - (5) a stub-only reading names which tables it is (the stubs), only not
///   their fields: `"ZO T".Active` gets no row from the `ZS` / `ZQ` filters,
///   whose stub readings are other tables.
///
/// Review sol r5: no possible reading is dropped before `combine`, and a
/// candidate's `tables` names what made it uncertain.
/// - (r5-1) the extension `ZYF` shares its number with the real table
///   "ZY Other": its stub still answers a name lookup, so `"ZY T".ZYF` and
///   its filter are candidates.
/// - (r5-2) `ZA9`'s `RunObject` is a page in one arm and a codeunit in the
///   other: the page's field is a `linked-page-differs-by-arm` candidate.
/// - (r5-3) `"ZW T".ZWF` with `ZWF` a field of "ZW T": with a package
///   missing, a table `ZWF` may be in it (the last segment is the table name
///   under the table reading), so the target and filter are candidates.
/// - (r5-4) the `tables` of (a) and (1) name the stub.
/// - (6) `TableRelation = ZN` where "ZN" has no key the model holds: its key
///   fields are not known, so `ZN.Code` is a candidate.
///
/// Every check is collected, so one run names every case a break moves.
///
/// DISCRIMINATION (a), 2026-11-26: break: `holds` answers `No` for a stub:
/// fails at "(a) F2.Id" (a confirmed match); reverted, passes.
/// DISCRIMINATION (b), 2026-11-26: break: the `arm` closure's `Holds::Maybe`
/// falls through to the global reading: fails at "(b) package missing" (a
/// confirmed match); reverted, passes.
/// DISCRIMINATION P1 (`combine`, 2026-11-26): break: `combine` keeps only
/// `Yes` readings: one run fails at (a), (1), (2) and (4) (confirmed matches,
/// a census row with no field); reverted, passes.
/// DISCRIMINATION P2 (receiver precedence, 2026-11-26): break: a maybe host
/// lets the global's match through: fails at (b), (c), (3) and (3b);
/// reverted, passes.
/// DISCRIMINATION P3 (stub identity, 2026-11-26): break: `judge` gives a
/// stub-only reading a candidate for any query: fails at (5) (and adds the
/// stub rows to (a), (1), (2)); reverted, passes.
/// DISCRIMINATION P4 (stub index, 2026-11-26): break: a stub sharing its id
/// with a real table is left out of the name index: fails at (r5-1) (a
/// confirmed match); reverted, passes.
/// DISCRIMINATION P5 (`RunObject` arms, 2026-11-26): break: the other-kind
/// arm is dropped: fails at (r5-2) (a confirmed match); reverted, passes.
/// DISCRIMINATION P6 (last segment, 2026-11-26): break: a last segment not
/// loaded is a no even with a package missing: fails at (r5-3) (confirmed
/// matches); reverted, passes.
/// DISCRIMINATION P7 (candidate tables, 2026-11-26): break: `lookup_names`
/// skips stubs: fails at the (a), (1) and (r5-1) tables; reverted, passes.
/// DISCRIMINATION P8 (keyless key, 2026-11-26): break: a key with no fields
/// is a no: fails at (6) (no row); reverted, passes.
/// DISCRIMINATION P9 (a table not loaded is not the asked one, 2026-11-26):
/// break: a `where` row's table reading not loaded is judged like any table
/// (a `table-not-resolved` candidate for every asked field of that name):
/// fails at "(2) package missing" and "(r5-3) its filter" (the other
/// relation's row joins); reverted, passes.
#[test]
fn incomplete_field_lists_never_confirm() {
    let lib = format!(
        "{}\ntable 22 \"ZB Item\"\n{{\n    fields {{ field(1; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Code) {{ }} }}\n}}\n\
         table 23 \"ZC Item\"\n{{\n    fields {{ field(1; Code; Code[10]) {{ }} field(2; Pic; Media) {{ }} }}\n    keys {{ key(PK; Code) {{ }} }}\n}}\n",
        DEP_LIB_AL_FOR_TEST
    );
    let extra = r#"table 50331 "ZB Item"
{
    fields { field(1; Code; Code[10]) { } }
    keys { key(PK; Code) { } }
}

table 50332 "ZC Item"
{
    fields { field(1; Code; Code[10]) { } }
    keys { key(PK; Code) { } }
}

table 50333 "ZB G"
{
    fields
    {
        field(1; Id; Code[10]) { }
        field(2; HasValue; Boolean) { }
    }
    keys { key(PK; Id) { } }
}

page 50334 "ZB One"
{
    SourceTable = "ZB Item";
    layout { area(Content) { field(Z2; Pic.HasValue) { } } }
    var
        Pic: Record "ZB G";
}

page 50338 "ZC One"
{
    SourceTable = "ZC Item";
    layout { area(Content) { field(Z3; Pic.HasValue) { } } }
    var
        Pic: Record "ZB G";
}

tableextension 50335 ZST extends "ZS Base"
{
    fields { field(50335; ZX; Code[10]) { } }
}

table 50337 "ZS Rel"
{
    fields { field(1; ZS; Code[10]) { TableRelation = ZST.F2 where(Active = const(true)); } }
}

table 50340 "ZQ T"
{
    fields
    {
        field(1; ZQF; Code[10]) { }
        field(2; Active; Boolean) { }
    }
    keys { key(PK; ZQF) { } }
}

tableextension 50341 ZQF extends "ZQ Base"
{
    fields { field(50341; ZQX; Code[10]) { } }
}

table 50342 "ZQ Rel"
{
    fields { field(1; ZQ; Code[10]) { TableRelation = "ZQ T".ZQF where(Active = const(true)); } }
}

table 50345 "ZP T"
{
    fields
    {
        field(1; ZPA; Code[10]) { }
        field(2; Active; Boolean) { }
    }
    keys { key(PK; ZPA) { } }
}

table 50346 "ZP Rel"
{
    fields { field(1; ZP; Code[10]) { TableRelation = "ZP T".ZPF where(Active = const(true)); } }
}

page 50343 "ZH One"
{
    SourceTable = "ZH Missing";
    layout { area(Content) { field(Z4; Pic.HasValue) { } } }
    var
        Pic: Record "ZB G";
}

table 50350 "ZO T"
{
    fields
    {
        field(1; Code; Code[10]) { }
        field(2; Active; Boolean) { }
    }
    keys { key(PK; Code) { } }
}

pageextension 50344 "ZH Ext" extends "ZH Base Missing"
{
    layout { addlast(Content) { field(Z5; Pic.HasValue) { } } }
    var
        Pic: Record "ZB G";
}

table 50360 "ZY T"
{
    fields
    {
        field(1; ZYF; Code[10]) { }
        field(2; Active; Boolean) { }
    }
    keys { key(PK; ZYF) { } }
}

table 50361 "ZY Other"
{
    fields { field(1; Code; Code[10]) { } }
    keys { key(PK; Code) { } }
}

tableextension 50361 ZYF extends "ZY Base"
{
    fields { field(50361; ZYX; Code[10]) { } }
}

table 50362 "ZY Rel"
{
    fields { field(1; ZY; Code[10]) { TableRelation = "ZY T".ZYF where(Active = const(true)); } }
}

table 50363 "ZL Item"
{
    fields { field(1; Code; Code[10]) { } }
    keys { key(PK; Code) { } }
}

page 50364 "ZL Card"
{
    SourceTable = "ZL Item";
}

page 50365 "ZL Host"
{
    SourceTable = "ZB G";
    actions
    {
        area(Processing)
        {
            action(ZA9)
            {
#if X
                RunObject = page "ZL Card";
#else
                RunObject = codeunit "ZL Cu";
#endif
                RunPageLink = Code = field(Id);
            }
        }
    }
}

table 50366 "ZW T"
{
    fields
    {
        field(1; ZWF; Code[10]) { }
        field(2; Active; Boolean) { }
    }
    keys { key(PK; ZWF) { } }
}

table 50367 "ZW Rel"
{
    fields { field(1; ZW; Code[10]) { TableRelation = "ZW T".ZWF where(Active = const(true)); } }
}

table 50368 ZN
{
    fields { field(1; Code; Code[10]) { } }
}

table 50369 "ZN Rel"
{
    fields { field(1; ZNR; Code[10]) { TableRelation = ZN; } }
}
"#;
    let tmp = tempfile::tempdir().unwrap();
    dd::write_own_lib(tmp.path(), extra, &lib);
    // (a)'s table `F2` of namespace `ZST`: `ZST.F2`'s table reading is a
    // table that namespace holds (sol r10), its field reading field `F2` of
    // the stub-only `ZST`.
    std::fs::write(
        tmp.path().join("src/F2.al"),
        "namespace ZST;\n\ntable 50336 F2\n{\n    fields\n    {\n        field(1; Id; Code[10]) { }\n        field(2; Active; Boolean) { }\n    }\n    keys { key(PK; Id) { } }\n}\n",
    )
    .unwrap();
    let cand = |table: &str, field: &str| -> Vec<(String, String)> {
        let p = touches(tmp.path(), table, field, &[]);
        let mut v: Vec<(String, String)> = rows(&p)
            .iter()
            .filter(|r| r["role"] == "primary")
            .map(|r| {
                (
                    r["holder"].as_str().unwrap().to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        v.sort();
        v
    };
    // The primary rows with each candidate's `tables` (review sol r5,
    // finding 4: a candidate names the table that made it uncertain).
    let cand_t = |table: &str, field: &str| -> Value {
        let p = touches(tmp.path(), table, field, &[]);
        let mut v: Vec<Value> = rows(&p)
            .iter()
            .filter(|r| r["role"] == "primary")
            .map(|r| {
                serde_json::json!([
                    r["holder"],
                    r["candidate"]["reason"].as_str().unwrap_or(""),
                    r["candidate"]["tables"]
                ])
            })
            .collect();
        v.sort_by_key(|x| x.to_string());
        serde_json::json!(v)
    };
    // The workspace's declared-reference census.
    let census = |dir: &Path| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
            .args(["--field-census", dir.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v["declaredReferencesByRole"]["primary"].clone()
    };
    // A declared package that is not there.
    let drop_package = |dir: &Path| {
        let app = std::fs::read_to_string(dir.join("app.json")).unwrap();
        let app = app.replacen(
            "\"dependencies\":[",
            "\"dependencies\":[{\"id\":\"16316316-0000-4000-8000-0000000001ea\",\"name\":\"ZB Missing\",\"publisher\":\"DR\",\"version\":\"1.0.0.0\"},",
            1,
        );
        assert!(
            app.contains("ZB Missing"),
            "fixture: the missing package is declared"
        );
        std::fs::write(dir.join("app.json"), app).unwrap();
    };
    // (4)'s workspace: the census counts every primary row, so it holds only
    // the one row.
    let tmp4 = tempfile::tempdir().unwrap();
    dd::write_own_lib(
        tmp4.path(),
        "table 50347 ZKT\n{\n    fields { field(1; Code; Code[10]) { } }\n    keys { key(PK; Code) { } }\n}\n\n\
         table 50348 ZKF\n{\n    fields { field(1; Code; Code[10]) { } }\n    keys { key(PK; Code) { } }\n}\n\n\
         table 50349 \"ZK Host\"\n{\n    fields\n    {\n        field(1; Code; Code[10]) { }\n        field(2; N; Integer) { FieldClass = FlowField; CalcFormula = count(ZKT.ZKF); }\n    }\n    keys { key(PK; Code) { } }\n}\n",
        DEP_LIB_AL_FOR_TEST,
    );
    let row = |holder: &str, reason: &str| (holder.to_string(), reason.to_string());
    let inc = "field-list-incomplete";
    let mut bad: Vec<String> = Vec::new();
    let mut check = |label: &str, got: Value, want: Value| {
        if got != want {
            bad.push(format!("{label}: got {got}, want {want}"));
        }
    };
    let j = |v: Vec<(String, String)>| serde_json::json!(v);
    let fli = |p: &Value| p["candidatesByReason"][inc].clone();
    check("(a) F2.Id", j(cand("50336", "Id")), j(vec![row("ZS", inc)]));
    check(
        "(a) F2.Active",
        j(cand("50336", "Active")),
        j(vec![row("ZS", inc)]),
    );
    check(
        "(1) ZQ T.ZQF",
        j(cand("50340", "ZQF")),
        j(vec![row("ZQ", inc)]),
    );
    check(
        "(1) ZQ T.Active",
        j(cand("50340", "Active")),
        j(vec![row("ZQ", inc)]),
    );
    // Review sol r5: every source of a reading reaches `combine`.
    check(
        "(a) tables name the stub",
        cand_t("50336", "Id"),
        serde_json::json!([["ZS", inc, ["F2", "ZST"]]]),
    );
    check(
        "(1) tables name the stub",
        cand_t("50340", "ZQF"),
        serde_json::json!([["ZQ", inc, ["ZQF", "ZQ T"]]]),
    );
    check(
        "(r5-1) a stub sharing its id with a real table: ZY T.ZYF",
        cand_t("50360", "ZYF"),
        serde_json::json!([["ZY", inc, ["ZYF", "ZY T"]]]),
    );
    check(
        "(r5-1) ZY T.Active",
        cand_t("50360", "Active"),
        serde_json::json!([["ZY", inc, ["ZYF", "ZY T"]]]),
    );
    check(
        "(r5-2) a RunObject arm of another kind: ZL Item.Code",
        cand_t("50363", "Code"),
        serde_json::json!([["ZA9", "linked-page-differs-by-arm", ["ZL Item"]]]),
    );
    check(
        "(r5-3) precondition: ZW T.ZWF, every package loaded",
        cand_t("50366", "ZWF"),
        serde_json::json!([["ZW", "", null]]),
    );
    check(
        "(6) a relation to a table whose key is not known: ZN.Code",
        cand_t("50368", "Code"),
        serde_json::json!([["ZNR", "relation-key-field-not-decided", ["ZN"]]]),
    );
    check(
        "(5) another table's Active: no row from a stub reading",
        j(cand("50350", "Active")),
        j(vec![]),
    );
    check(
        "(2) precondition: ZP T.Active, every package loaded",
        j(cand("50345", "Active")),
        j(vec![row("ZP", "")]),
    );
    check(
        "(b) precondition: every package loaded; (c) one twin has Pic; (3) host not loaded; (3b) host not known",
        j(cand("50333", "HasValue")),
        j(vec![
            row("Z2", ""),
            row("Z3", "table-ambiguous"),
            row("Z4", ""),
            row("Z5", "base-page-not-resolved"),
        ]),
    );
    let p4 = census(tmp4.path());
    check(
        "(4) precondition: no field, every package loaded",
        serde_json::json!([p4["noField"].clone(), fli(&p4)]),
        serde_json::json!([1, null]),
    );
    drop_package(tmp.path());
    drop_package(tmp4.path());
    check(
        "(2) package missing",
        j(cand("50345", "Active")),
        j(vec![row("ZP", inc)]),
    );
    check(
        "(r5-3) package missing: the table ZWF may be in it",
        cand_t("50366", "ZWF"),
        serde_json::json!([["ZW", inc, ["ZWF", "ZW T"]]]),
    );
    check(
        "(r5-3) its filter: ZW T.Active",
        cand_t("50366", "Active"),
        serde_json::json!([["ZW", inc, ["ZWF", "ZW T"]]]),
    );
    check(
        "(b) package missing; (3) package missing",
        j(cand("50333", "HasValue")),
        j(vec![
            row("Z2", inc),
            row("Z3", "table-ambiguous"),
            row("Z4", inc),
            row("Z5", "base-page-not-resolved"),
        ]),
    );
    let p4 = census(tmp4.path());
    check(
        "(4) package missing",
        serde_json::json!([p4["noField"].clone(), fli(&p4)]),
        serde_json::json!([0, 1]),
    );
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A segment's table in a generated case.
#[derive(Clone, Copy, Debug)]
enum Seg {
    /// A real table (for a `T` segment: with the field `F`).
    Loaded,
    /// A real table without the field `F` (a `T` segment or a host).
    LoadedWithout,
    /// Only a table extension carries the name (its base is loaded).
    Stub,
    /// No object carries the name.
    Missing,
    /// A stub, and a real table with the extension's number (the same id).
    Collide,
}

/// How a generated reference writes its table names.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Quoted,
    /// Names of digits only (`"90011"`), which read as numbers too.
    Numeric,
    /// Behind a namespace segment (`ZNS."ZT1"."ZF1"`).
    Namespaced,
    /// By object number (`SourceTable = 51003;`, `Record 51003`): hosts,
    /// globals and request pages only, for a table the name denotes.
    ByNumber,
    /// A host's `SourceTable` with a comment inside (`ZNS./* c */ "ZH1"`):
    /// not one name, so the host may be any table (hosts only).
    Commented,
    /// A table name holding a quote, written doubled (`"ZT1 ""Q"""`): one
    /// name, read by its key, never re-quoted (Fable r9).
    Escaped,
}

/// A generated table name's comparison key: written (`""`) or logical (`"`).
fn name_key(s: &str) -> String {
    s.replace("\"\"", "\"").to_lowercase()
}

/// The AL of the generated cases: `base` is the workspace, `completion` what
/// the missing package could hold (a table for each name not loaded or only
/// an extension's, and each field a loaded table lacks, as an extension).
#[derive(Default)]
struct Gen {
    /// In namespace `ZNS` (written with that declaration).
    base: String,
    /// In namespace `ZNS` too.
    completion: String,
    /// More files of the workspace and of the completion, each `(file name,
    /// text)` with its own `namespace` line (review sol r10: references across
    /// namespaces).
    base_files: Vec<(String, String)>,
    completion_files: Vec<(String, String)>,
    /// The real tables of `base`, whose fields are asked.
    asks: Vec<String>,
    /// Each asked table's number (a name may name tables of two namespaces).
    ask_numbers: std::collections::HashMap<String, i64>,
    next: i64,
}

impl Gen {
    fn num(&mut self) -> i64 {
        self.next += 1;
        51000 + self.next
    }

    /// A real table `name` (key `Id`, a field `Active`, and `extra`); its number.
    fn table(&mut self, completion: bool, name: &str, extra: &[&str]) -> i64 {
        let n = self.num();
        let mut f = String::from("field(1; Id; Code[10]) { } field(2; Active; Boolean) { }");
        for (k, e) in extra.iter().enumerate() {
            f += &format!(" field({}; \"{e}\"; Code[10]) {{ }}", k + 3);
        }
        let s = format!(
            "table {n} \"{name}\"\n{{\n    fields {{ {f} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n"
        );
        if completion {
            self.completion += &s;
        } else {
            self.base += &s;
            self.asks.push(name.to_string());
            self.ask_numbers.insert(name.to_string(), n);
        }
        n
    }

    /// Segment `name` in state `seg`; `field`: the field the segment's table
    /// would hold (a `T` segment's `F`, a host's receiver). Returns the number
    /// of the table the name denotes (for a stub, the completion's table).
    fn seg(&mut self, name: &str, seg: Seg, field: Option<&str>) -> i64 {
        let with: Vec<&str> = field.into_iter().collect();
        match seg {
            Seg::Loaded => self.table(false, name, &with),
            Seg::LoadedWithout => {
                let t = self.table(false, name, &[]);
                if let Some(f) = field {
                    let n = self.num();
                    self.completion += &format!(
                        "tableextension {n} \"ZCX{n}\" extends \"{name}\"\n{{\n    fields {{ field({n}; \"{f}\"; Code[10]) {{ }} }}\n}}\n\n"
                    );
                }
                t
            }
            Seg::Stub | Seg::Collide => {
                let base = format!("ZBASE{}", self.next + 1);
                self.table(false, &base, &[]);
                let n = self.num();
                self.base += &format!(
                    "tableextension {n} \"{name}\" extends \"{base}\"\n{{\n    fields {{ field({n}; \"ZE{n}\"; Code[10]) {{ }} }}\n}}\n\n"
                );
                if matches!(seg, Seg::Collide) {
                    let other = format!("ZC{n}");
                    self.base += &format!(
                        "table {n} \"{other}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Active; Boolean) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n"
                    );
                    self.asks.push(other);
                }
                self.table(true, name, &with)
            }
            Seg::Missing => self.table(true, name, &with),
        }
    }
}

/// A generated row: (object, holder, kind, line, column).
type RowKey = (String, String, &'static str, u32, u32);

/// Each asked (table, field): its primary rows, by row, with the candidate
/// reason (`None`: a match) and the candidate's tables.
type Answers = std::collections::BTreeMap<
    (String, String),
    std::collections::BTreeMap<RowKey, (Option<&'static str>, Vec<String>)>,
>;

/// `ids`: each asked table's id (a name may name tables of two namespaces).
fn answers(
    m: &al_sem::program::model::workspace::Model,
    asks: &[(String, String)],
    ids: &std::collections::HashMap<String, String>,
) -> Answers {
    let mut out = Answers::new();
    for (tn, fname) in asks {
        let Some(t) = m
            .workspace
            .tables
            .iter()
            .find(|t| !t.is_extension_stub && Some(&t.id) == ids.get(tn))
        else {
            continue;
        };
        let Some(f) = t.fields.iter().find(|f| f.name == *fname) else {
            continue;
        };
        let a = al_sem::engine::l4::declared_refs::declared_refs(m, t, f);
        let rows = a
            .rows
            .iter()
            .filter(|r| r.role == al_sem::program::model::role::Role::Primary)
            .map(|r| {
                (
                    (
                        r.object.name.clone(),
                        r.r.row.holder.to_string(),
                        r.r.row.kind.as_str(),
                        r.r.anchor.start_line,
                        r.r.anchor.start_column,
                    ),
                    (
                        r.candidate.as_ref().map(|(c, _)| c.as_str()),
                        r.candidate
                            .as_ref()
                            .map(|(_, t)| t.clone())
                            .unwrap_or_default(),
                    ),
                )
            })
            .collect();
        out.insert((tn.clone(), fname.clone()), rows);
    }
    out
}

/// Review sol r6: generated workspaces over the dimensions that decide a
/// reading (each segment's table: loaded, without the field, stub-only,
/// missing, id-colliding; quoted, numeric or namespaced names; a host none,
/// resolved, unresolved or an extension's, its `SourceTable` and the global's
/// `Record` type quoted, numeric, namespaced or by object number; a request
/// page's `SourceTable` in each form; a `SourceTable` per `#if` arm, one
/// resolving nowhere; `RunObject` arms page, other kind,
/// absent), built three ways: every package loaded, a declared package
/// missing, and "completed" (the workspace plus what the missing package
/// could hold). Invariants over every asked field's real rows:
/// - (a) with every package loaded, no `field-list-incomplete` row;
/// - (b) a row confirmed with the package missing is confirmed, for the same
///   table and field, with every package loaded;
/// - (c) a row confirmed with every package loaded is still there (confirmed
///   or a candidate) with the package missing;
/// - (s) a row confirmed with the package missing is confirmed, for the same
///   table and field, in the completed workspace: what the package could add
///   never turns a confirmed row into another answer (soundness);
/// - (n) a case's answers do not depend on how its names are written
///   (quoted, digits only, behind a namespace), in every workspace;
/// - (t) a candidate that names tables names the asked one (it may mean it);
/// - (w) with every package loaded, no `table-not-resolved` row: every
///   generated reference is one `lookup` reads, and a name that resolves
///   nowhere is not the asked table (spec §4.4, revised 2026-11-27).
///
/// (b) and (c) alone miss a confirm a maybe should have stopped (the loaded
/// workspace confirms it too); (s) finds those. (n) and (t) find what
/// produces no confirmed row: a reference read the wrong way, or a candidate
/// for the wrong table.
///
/// - (q) a candidate's tables are table names, never a reference's quoted text.
/// - (p) a page every build holding the link runs confirms its `RunPageLink`
///   field (spelled quoted, unquoted, namespaced or by number; the link in
///   one arm whatever its siblings run); a page in some builds only never
///   does. (o) a page only a sibling arm runs gets no row.
/// - (k) a `SourceTable` with a comment inside stays a `table-not-resolved`
///   candidate (not one name: a miss proves nothing); a dotted relation with
///   one confirms. Expected rows, not derived from the resolver (sol r7).
/// - (u) a host whose `SourceTable` holds a comment may be any table: the
///   global's `V.HasValue` stays a `table-not-resolved` candidate (it may be
///   shadowed), and a loaded host's own `V` keeps its row (sol r8, finding 1).
/// - (z) `lookup("N".Code)`: the table NAMED N confirms when loaded; the
///   loaded table NUMBERED N never gets a row, the named one loaded or only
///   in the missing package (sol r8, finding 2). Whole-value `#if`
///   `RunObject` cases join (p) (sol r8, finding 3).
/// - (y) a `SourceTable` set in some builds only (`#if X` without `#else`, a
///   page and a request page): the host's `V` and the global's `V.HasValue`
///   are both `source-table-differs-by-arm` candidates (sol r9, finding 1).
/// - (x1) `SourceTable = N`, a number, never reads a loaded table NAMED "N"
///   (the numbered one only in the missing package); (x2) `RunObject = page
///   N` reads page N's table, never the table of a page NAMED "N" (sol r9,
///   finding 2).
/// - The name forms include a name holding a quote, written doubled
///   (`"ZT1 ""Q"""`), for dotted targets, hosts, globals, request pages and
///   multi-arm hosts, so (n) covers it everywhere (Fable r9). The
///   quoted-digits form is for dotted targets only: alc rejects a quoted
///   number as an object reference (AL0806).
/// - Review sol r10 / Fable r10 (the spec's §4.7 matrix cells): (h) a host
///   field in an `#if` arm only, with a global of its name: both asks
///   `host-field-differs-by-arm`; (v1) a dotted target, (v3) a `SourceTable`,
///   (v4) a `Record` type qualified with a namespace (`ZNY`) whose table is
///   only in the missing package: the loaded `ZNS` table of the name never
///   gets a row; (v2) an unqualified name in a `ZNQ` file (`using ZNS;`):
///   confirmed with every package loaded, `namespace-not-decided` with one
///   missing, no row once the `ZNQ` table is there; (e1), (e2) a table and a
///   page extension by number read their base; (e3) one of another
///   namespace's table never the loaded one. Every generated object is in
///   namespace `ZNS`, so the qualified forms are valid AL.
/// - Review sol r11 / Fable r11: (q1) a linked page that writes no row still
///   has its typed host (a match); (q2) a linked page found only through a
///   `using`, with a package missing: `namespace-not-decided`, a "no"
///   included; (q3) a page of a namespace the file does not see: no row;
///   (q3b) one reached by `using`: a candidate with the package missing, a
///   match otherwise; (q4) a host field from `extends <number>`: the host
///   binds; (q4b) one from an extension the merge placed nowhere (a name two
///   namespaces' tables share): `extension-base-not-decided`; (q5) a field header split by `#if`: both
///   asks `host-field-differs-by-arm`; (q6) a conditional key: a relation to
///   its table alone is `relation-key-field-not-decided`; (hq) a quoted
///   variable named like a host field: the host matches; (d1)-(d4) a
///   dataitem's table qualified, unquoted-dotted, digits, escaped; (p2)
///   a qualified part target (a part by number is not parsed by the grammar
///   yet, tree-sitter-al #51); (c1)-(c3) a comment inside a
///   global type, a `RunObject` and a linked page's `SourceTable`: candidates,
///   never a match.
/// - Review sol r12 / Fable r12's adversarial pass: (q7) a field an extension
///   of a missing namespace's table lent the loaded table of its name:
///   `extension-base-not-decided` with the package missing; (q8) a `using`
///   in an `#if` arm that changes the tier: `namespace-not-decided` in every
///   workspace; (q9) a table extension in an `#if` arm giving the host `V`:
///   both asks `host-field-differs-by-arm`; (q10) a bare column over a host
///   field in an arm, with a global of its name: `host-field-differs-by-arm`;
///   (q5) now in three forms: `V` first, `V` second, `V` in the last of
///   three arms.
/// - Review sol r13 / Fable r13: (q11) a table extension's `V` under a number
///   another arm's `W` shares (two whole fields or a split header, `V` first
///   or second): both asks `host-field-differs-by-arm`; (q12) a bare name
///   over a host field in an arm whose other binding is `Today` or a page
///   procedure: `host-field-differs-by-arm`; (q13) a table declared once per
///   arm, `V` in the first or the second copy: the global's column
///   `host-field-differs-by-arm`; (q14) a page extension's column on the base
///   page's `protected var` over a host field in an arm: the host's field
///   `host-field-differs-by-arm`, the variable's table a candidate (its type
///   is not visible from the extension: `variable-type-not-resolved`).
/// - Fable r14: (q15) a table renamed per `#if` arm, a page per arm by its
///   arm's name: both columns are matches; (q16) two different table
///   extensions in `#if`/`#else` sharing a field number (`V` in the first or
///   the second): both asks `host-field-differs-by-arm`.
/// - Fable r15: (q17) a file under `#pragma implicitwith disable`: the
///   column `V.HasValue` confirms the global's table, never the host's `V`.
/// - Fable r16: (q18) a page's columns on its host's `Internal` field (one
///   app: a match), `Local` field (no row) and `Protected` field
///   (`access-not-decided`); Fable r17: `Access` inside an `#if` around the
///   line, `Internal` (a match in every build) and `Local`
///   (`access-not-decided`).
/// - (d) a row confirmed in the completed workspace is still there (confirmed
///   or a candidate) with the package missing: nothing the package could
///   hold drops a true reference ((c) starts from the loaded answers, (s) from
///   the missing ones; (w) and (t) test noise, not loss).
/// - (r) a request page's column confirms in every form of its `SourceTable`.
/// - (m) a `SourceTable` whose other `#if` arm resolves nowhere leaves the row
///   a `source-table-differs-by-arm` candidate, never a match or nothing.
///
/// Every violation is collected and listed. Its first run (2026-11-27) found
/// candidates naming a global's table and a table not loaded by their quoted
/// text (5 rows, (t)); fixed.
///
/// DISCRIMINATION P10 (digits as a name, 2026-11-27): break: a reference of
/// digits only is looked up by number alone: fails at (n), 40 cases (the
/// numeric form unresolved); reverted, passes.
/// DISCRIMINATION P11 (stub identity, 2026-11-27): break: `is_table` compares
/// ids only: fails at (t), 78 rows (the colliding real table's `Active` given
/// the stub's candidate); reverted, passes.
/// DISCRIMINATION P12 (field reading not loaded, 2026-11-27): break: the field
/// reading's table not loaded is a no: fails at (s), 6 rows (confirmed with
/// the package missing, `target-reading-ambiguous` completed); reverted,
/// passes.
/// DISCRIMINATION P13 (absent arm, 2026-11-27): break: the lowerer never adds
/// the absent entry: fails at (p) cases 143 and 145 in every workspace, and
/// the lowerer test; reverted, passes.
/// DISCRIMINATION P14 (stub whose base is loaded, 2026-11-27): break: every
/// stub is open: fails at (a), 26 rows; reverted, passes.
/// DISCRIMINATION P15 (the global's table, 2026-11-27): break: a host/global
/// candidate leaves out the global's table: fails at (t), 5 rows; reverted,
/// passes.
/// DISCRIMINATION P16 (an r4 bug back, 2026-11-27): break: `combine` keeps
/// only yes readings: fails at (s), 51 violations; reverted, passes.
/// DISCRIMINATION P17 (else arm, 2026-11-27): break: `every_build_runs`
/// ignores `#else`: fails at (p) case 144 in every workspace, and the
/// lowerer test's "every arm"; reverted, passes.
/// DISCRIMINATION P18 (names, not text, 2026-11-27): break: `lookup_names`
/// keeps a table not loaded as its quoted text: passed at first (no
/// invariant read names), so (q) was added; then fails at (q), 1 row;
/// reverted, passes.
/// DISCRIMINATION P19 (a table resolving nowhere is not the asked one,
/// 2026-11-27): break: `judge`'s `Lookup::None` No arm never taken (`&& false`):
/// fails at (w) and (t) (20 rows each shown, e.g. a `calc-formula-filter` on
/// `ZT100`); reverted, passes.
/// DISCRIMINATION P20 (namespace stripped, review Fable r7, 2026-11-27): break:
/// the projection keeps the namespace (`strip` = `str::trim`): fails, 1,190
/// violations, at (r), (q), (t) and (w) among the 40 shown (the `.` outside
/// quotes keeps each such reference a `table-not-resolved` candidate, never
/// dropped); reverted, passes.
/// DISCRIMINATION P21 (Fable r7's P1 itself, 2026-11-27): break: P20 and
/// `parseable` blind to `.`: fails, 26 violations: (n) 20 (each namespaced
/// host and global case loses its rows), (r) case 157 and (m) case 161 in
/// every workspace (the namespaced request page and arm case, rows gone);
/// reverted, passes (then 168 cases).
/// DISCRIMINATION P22 (allowlist, review sol r7, 2026-11-27): break: `parseable`
/// the r7 blacklist again: fails, 3 violations, (k) in every workspace (the
/// commented `SourceTable` column dropped, `[]`); reverted, passes.
/// DISCRIMINATION P23 (the link's own arm, sol r7, 2026-11-27): break:
/// `run_objects` reads every arm (the absence check untouched): fails, 9
/// violations: (p) cases 173 and 174 (a sibling codeunit, a sibling page:
/// `linked-page-differs-by-arm`) and (o) case 174 (the sibling page gets a
/// row), in every workspace; the lowerer test fails at "sibling codeunit";
/// reverted, passes (then 176 cases).
/// DISCRIMINATION P24 (an unreadable host may hold the field, sol r8,
/// 2026-11-27): break: `holds` answers No for a text that is not one name:
/// fails, 12 violations, all (u) (each commented host's global confirmed, the
/// loaded host's own `V` gone; loaded and completed), and `review_r8_probes`;
/// reverted, passes.
/// DISCRIMINATION P25 (a dotted segment is a name, sol r8, 2026-11-27): break:
/// `lookup_name` looks the segment up unquoted (number and name): fails, 10
/// violations: (z) 9 (case 186, the named table missing, confirms the table
/// numbered so; case 185 a `table-ambiguous` candidate) and (s) 1, and
/// `review_r8_probes`; reverted, passes.
/// DISCRIMINATION P26 (a whole-value `#if`, sol r8, 2026-11-27): break:
/// `value_in_every_build` always true: fails, 3 violations, (p) case 181 in
/// every workspace (confirmed), the lowerer test at "whole value, no else",
/// and `review_r8_probes`; reverted, passes (then 186 cases).
/// DISCRIMINATION P27 (a host absent in some build, sol r9, 2026-11-27):
/// break: the projection drops `host_table_absent`: fails, 24 violations, all
/// (y) (each case's host confirmed and its global's row gone, every
/// workspace); reverted, passes.
/// DISCRIMINATION P28 (name or number, sol r9, 2026-11-27): break: a number
/// read as a name too (tables), a page number taking a page named so first:
/// fails, 10 violations: (x1) 3 (the table named 52085 confirmed through
/// `SourceTable = 52085`), (x2) 6 (the link reads the named page's table, the
/// numbered page's loses its row), (s) 1; reverted, passes.
/// DISCRIMINATION P29 (a quote in a name, Fable r9, 2026-11-27): break:
/// `lookup_name` keeps the segment's doubled `""` (the effect of the r8
/// re-quoting): fails, 57 violations, (n) for the escaped form (its dotted
/// rows gone), and `review_r9_probes` (QRel, QRel2, QSum gone). A first
/// break that re-quoted through `ObjRef::spelled` was broader (quoted digits
/// unread, 20,330 violations) and was replaced; reverted, passes (then 236
/// cases).
/// DISCRIMINATION P30 (a conditional host field, sol r10, 2026-11-28): break:
/// `field_in_some_builds` always false: fails, 12 violations, all (h) (the
/// host confirmed and the global's row gone, every workspace); reverted,
/// passes.
/// DISCRIMINATION P31 (a qualified name's namespace, sol r10, 2026-11-28):
/// break: a qualified name keeps every table of the name, and counts as
/// certain: fails, 16 violations: (v1), (v3), (v4), (e3) 3 each (the loaded
/// table of another namespace confirmed) and (s) 4; reverted, passes.
/// DISCRIMINATION P32 (`extends` by number, Fable r10, 2026-11-28): break:
/// the `extends` target typed as a name (`ObjRef::token`): fails, 6
/// violations, all (e) (both extensions by number lose their row, every
/// workspace), and `review_r10_probes` (FRel gone; X2 a
/// `base-page-not-resolved` candidate); reverted, passes.
/// DISCRIMINATION P33 (the file's own namespace, sol r10, 2026-11-28):
/// break: no missing-package shadow for an unqualified name outside the
/// file's own namespace: fails, 2 violations: (v2) missing (confirmed, want
/// `namespace-not-decided`) and (s) (the same row, no row completed);
/// reverted, passes. The generator has 244 cases.
///
/// Review sol r11 / Fable r11 (2026-11-28, 20 cases added; each break made
/// with Edit, checked applied with `grep -c`, then reverted):
/// DISCRIMINATION P34 (a linked page with no rows keeps its host): break: the
/// projection's early return ignores `page_host`: fails, 7 violations: (q1)
/// in every workspace, (c) `ZCK` (c3) in every workspace, (q2) completed;
/// `review_r11_probes` fails too; reverted, passes.
/// DISCRIMINATION P35 (an uncertain linked page): break: `linked_page`'s
/// `!certain` candidate off: fails, 3 violations: (q2) missing (no row, want
/// `namespace-not-decided`), (s) and (d) on the same link row; reverted,
/// passes.
/// DISCRIMINATION P36 (`using`): break: `by_namespace`'s tier ignores the
/// file's usings: fails, 7 violations: (v2) loaded and missing, (q2) loaded
/// and missing, (q3b) in every workspace; reverted, passes.
/// DISCRIMINATION P37 (`Unsure`): break: `Unsure::of` returns nothing: fails,
/// 3 violations: (q4b) loaded and completed confirm the global (`[None]`, the
/// wrong answer this guards), missing `field-list-incomplete`; reverted,
/// passes.
/// DISCRIMINATION P38 (split field header): break: the lowerer pushes a split
/// header with `conditional: false`: fails, 6 violations: (q5) both asks in
/// every workspace; the lowerer test
/// `usings_conditional_namespace_split_fields_and_keys_are_read` fails too;
/// reverted, passes.
/// DISCRIMINATION P39 (conditional key): break: `primary_key` ignores
/// `ModelKey::conditional`: fails, 6 violations: (q6) `Id` confirmed and
/// `Code` dropped, in every workspace; reverted, passes.
/// DISCRIMINATION P40 (qualified dataitem table): break:
/// `dataitem_table_name` takes the first `table_name` segment again: the
/// lowerer test `qualified_dataitem_table_is_its_name` fails (`("D", "Ns")`);
/// this test stays green, because (d1) reads `dataitem_tables_written`, a
/// separate path (its own guard is (d1)); reverted, passes.
///
/// Review sol r12 / Fable r12 (2026-11-28; each break made with Edit, checked
/// applied alone with `grep -c`, then reverted; `git diff` shows none left):
/// DISCRIMINATION P41 (`judge`'s direct match on a mismerged extension
/// field): break: its `Unsure` branch off: fails, (q7) missing confirmed
/// (`[None]`) and (s) on the same row; reverted, passes.
/// DISCRIMINATION P42 (app visibility of tables): break: `Tables::lookup`
/// keeps invisible tables by name: `review_r12_app_visibility` fails (D1's
/// own `Item.A` column dropped, the sibling's `N.Item` taken) and
/// `dependency_cases` fails (`TwinK` back on 13 as `table-ambiguous`);
/// reverted, passes.
/// DISCRIMINATION P43 (a `using` in an arm): break: `by_namespace` ignores
/// `usings_in_arms`: fails, (q8) no row in every workspace; reverted, passes.
/// DISCRIMINATION P44 (every arm's header): break: the lowerer adds no field
/// for a later arm's name: fails, (q5) for `V` second and `V` in the last of
/// three arms (12 violations), `review_r12_probes` (`s.al`) and the lowerer
/// test; reverted, passes.
/// DISCRIMINATION P45 (an object in an `#if` arm): break: `collect_objects`
/// marks nothing: fails, (q9) in every workspace (6 violations) and
/// `review_r12_probes` (`e1.al`); reverted, passes.
/// DISCRIMINATION P46 (a bare name over a host field in an arm): break: the
/// candidate off: fails, (q10) confirmed in every workspace and
/// `review_r12_probes` (`e1.al`'s `Flag` confirmed); reverted, passes.
/// DISCRIMINATION P47 (a field's app visibility): break: `fields_named`
/// keeps every app's fields: `review_r12_field_visibility` fails (B's global
/// column dropped); reverted, passes.
/// DISCRIMINATION P48 (a symbol-only page's namespace): break: `ctx_of`
/// gives a symbol-only page its own namespace: `review_r12_symbol_only_linked_page`
/// fails (the link filter dropped); reverted, passes.
///
/// Review sol r13 / Fable r13 (2026-11-28; each break alone, checked with
/// `grep -c`, reverted; `git diff` shows none left):
/// DISCRIMINATION P49 (per-arm copies): break: `Unsure::of` records no
/// copies: fails, (q13) with `V` in the first copy confirmed in every
/// workspace, `review_r12_probes` (`t1.al` reversed) and `review_r13_probes`
/// (`t1-rev.al`); reverted, passes.
/// DISCRIMINATION P50 (the merge keeps every name of one number): break: no
/// twin merges: fails, (q11) with `V` second, whole fields and split header
/// (12 violations), and `review_r13_probes` (`x1.al`); reverted, passes.
/// DISCRIMINATION P51 (one rule, whatever else binds the name): break: the
/// receiver rule needs a global again: fails, (q14) host confirmed and the
/// variable's row dropped in every workspace, and `review_r13_probes`
/// (`p1.al`); reverted, passes.
/// DISCRIMINATION P52 (declared dependencies): break: `RefCtx::sees_directly`
/// always true: `review_r13_transitive_visibility` fails (the global's column
/// dropped); reverted, passes.
///
/// Review Fable r14 (2026-11-28; each break alone, checked with `grep -c`,
/// reverted; `git diff` shows none left):
/// DISCRIMINATION P53 (every copy's name): break: `Tables::new` indexes no
/// other copy's name: fails, (q15) one column of two in every workspace, and
/// `review_r14_probes` (`n1.al`: 3 references instead of 5, Fable's count);
/// reverted, passes.
/// DISCRIMINATION P54 (twins whichever extension): break: a twin only from
/// the same extension again: fails, (q16) with `V` second in every
/// workspace (6 violations), and `review_r14_probes` (`x2.al`); reverted,
/// passes.
///
/// Review Fable r15 and the CDO census sample (2026-11-28; each break alone,
/// checked with `grep -c`, reverted; `git diff` shows none left):
/// DISCRIMINATION P55 (`#pragma implicitwith`): break: the lowerer reads no
/// `implicitwith` pragma: fails, (q17) the host's `V` confirmed and the
/// global's row dropped in every workspace (6 violations),
/// `review_r15_probes` (`i1.al`) and the lowerer test
/// `implicit_with_pragma_state_per_object`; reverted, passes.
/// DISCRIMINATION P56 (the "gone" rule): break: `RefCtx::retain_live` keeps
/// moved copies: `review_r15_moved_table` fails (the live table's relation
/// is `namespace-not-decided`, the census shape); reverted, passes.
/// DISCRIMINATION P57 (system fields): break: `is_system_field` never
/// true: `system_fields_are_never_no_field` fails (all three system-field
/// rows "no field"); reverted, passes.
/// DISCRIMINATION P58 (a lone copy declared in an `#if` arm stays a
/// candidate): break: one unknown-namespace hit with every package loaded
/// counts as certain: `review_r15_moved_table` fails (`R2` is
/// `relation-key-field-not-decided`, no longer `namespace-not-decided`);
/// reverted, passes.
///
/// Review Fable r16 (2026-11-28; each break alone, checked with `grep -c`,
/// reverted; `git diff` shows none left):
/// DISCRIMINATION P59 (object `Access = Internal`): break:
/// `RefCtx::accessible` always true: `review_r16_access` fails (the public
/// `"Acc T"` and `"Acc P"` lose their rows: the internal twins tie them);
/// reverted, passes.
/// DISCRIMINATION P60 (field `Access`): break: `RefCtx::field_access` reads
/// no `Access`: fails, (q18) `ZL` and `ZR` matches in every workspace (6
/// violations), and `review_r16_access` (the internal `Hid` shadows the
/// global); reverted, passes.
/// DISCRIMINATION P61 (`Protected` never a confirm): break: a `Protected`
/// field from another object counts as accessible: fails, (q18) `ZR` a match
/// in every workspace (3 violations); reverted, passes.
/// DISCRIMINATION P62 (symbols' object `Access`): break: the symbol loader
/// reads no object `Access`: `symbol_access_reaches_the_abi` fails
/// ("internal table"); reverted, passes.
///
/// Review Fable r17 (2026-11-29; each break alone, checked with `grep -c`,
/// reverted; `git diff` shows none left):
/// DISCRIMINATION P63 (a friend by id and publisher): break:
/// `loaded_friend` ignores the publisher: `review_r17_access` fails (Fable's
/// stale entry grants the internal field); reverted, passes.
/// DISCRIMINATION P64 (`Access` in some builds only): break: the lowerer
/// adds no `Public` for a conditional `Access`: fails, (q18) `ZS` no row in
/// every workspace (3 violations), and `review_r17_access` (`Hc` no row);
/// reverted, passes.
/// DISCRIMINATION P66 (an internal table in a `TableRelation` or
/// `CalcFormula` counts, alc AL0602): break: `RefCtx::metadata` never set:
/// `review_r17_metadata_access` fails (the `TableRelation` `R` has no row);
/// reverted, passes.
/// DISCRIMINATION P67 (Fable r18: an accessible table of the name wins in a
/// metadata row): break: the access filter (then `RefCtx::retain_accessible`)
/// falls back to every visible table on such a row:
/// `review_r17_metadata_access` fails (the public twin's `R` has no row);
/// reverted, passes.
/// DISCRIMINATION P68 (Fable r19: access first, then the namespace tiers):
/// break: `RefCtx::pick_accessible` falls back to the internal tables only
/// when no accessible table of the name exists, reachable or not:
/// `review_r17_metadata_access` fails (without `using NsB` the internal
/// table's `R` has no row); reverted, passes.
/// DISCRIMINATION P69 (Fable r20: the internal fallback is uncertain with a
/// package missing): break: the internal pass's result keeps its certainty
/// whatever is missing: `review_r17_metadata_access` fails (the `count`
/// row `C` confirmed for the internal table); reverted, passes.
/// DISCRIMINATION P70 (Fable r20: a Moved accessible twin gives way to the
/// live internal table): break: no gone rule over both sets on a metadata
/// row: `review_r17_metadata_access` fails (`R` has no row beside the moved
/// twin); reverted, passes.
#[test]
fn generated_workspaces_keep_the_invariants() {
    let mut g = Gen::default();
    let mut i = 0;
    // (key, case, object, T name, F name, variable) of each case, for (n): T
    // and F are the case's two tables, the variable a field named per case.
    let mut cases: Vec<(String, i32, String, String, String, String)> = Vec::new();
    let forms = [Form::Quoted, Form::Numeric, Form::Namespaced, Form::Escaped];
    // Table names as written between quotes (an escaped one doubles its `"`).
    let names = |i: i32, form: Form| match form {
        Form::Numeric => (format!("9{i:04}1"), format!("9{i:04}2")),
        Form::Escaped => (format!("ZT{i} \"\"Q\"\""), format!("ZF{i} \"\"Q\"\"")),
        _ => (format!("ZT{i}"), format!("ZF{i}")),
    };
    let ns = |form: Form| if form == Form::Namespaced { "ZNS." } else { "" };
    let ts = [
        Seg::Loaded,
        Seg::LoadedWithout,
        Seg::Stub,
        Seg::Missing,
        Seg::Collide,
    ];
    let fs = [Seg::Loaded, Seg::Stub, Seg::Missing, Seg::Collide];
    // `T.F where(Active = …)`, as a relation and as a lookup FlowField.
    for lookup in [false, true] {
        for t in ts {
            for f in fs {
                for form in forms {
                    i += 1;
                    let (tn, fname) = names(i, form);
                    cases.push((
                        format!("{lookup} {t:?} {f:?}"),
                        i,
                        format!("ZR{i}"),
                        tn.clone(),
                        fname.clone(),
                        String::new(),
                    ));
                    g.seg(&tn, t, Some(&fname));
                    g.seg(&fname, f, None);
                    let target = format!(
                        "{}\"{tn}\".\"{fname}\" where(Active = const(true))",
                        ns(form)
                    );
                    let field = if lookup {
                        format!(
                            "field(1; \"ZX{i}\"; Code[10]) {{ FieldClass = FlowField; CalcFormula = lookup({target}); }}"
                        )
                    } else {
                        format!("field(1; \"ZX{i}\"; Code[10]) {{ TableRelation = {target}; }}")
                    };
                    let n = g.num();
                    g.base += &format!("table {n} \"ZR{i}\"\n{{\n    fields {{ {field} }}\n}}\n\n");
                }
            }
        }
    }
    // `F where(Active = …)`: one segment.
    for f in fs {
        for form in forms {
            i += 1;
            let (_, fname) = names(i, form);
            g.seg(&fname, f, None);
            let n = g.num();
            g.base += &format!(
                "table {n} \"ZR{i}\"\n{{\n    fields {{ field(1; \"ZX{i}\"; Code[10]) {{ TableRelation = {}\"{fname}\" where(Active = const(true)); }} }}\n}}\n\n",
                ns(form)
            );
        }
    }
    // A table reference as a `SourceTable` value or a `Record` type writes it
    // (review Fable r7, finding 2: these reach the lookup as raw text). No
    // quoted-digits form: alc 18.0.41 rejects a quoted number as an object
    // reference (AL0806, review sol r9), so it is no valid fixture here.
    let hforms = [
        Form::Quoted,
        Form::Namespaced,
        Form::ByNumber,
        Form::Escaped,
    ];
    let tref = |form: Form, name: &str, num: i64| match form {
        Form::ByNumber => num.to_string(),
        Form::Namespaced => format!("ZNS.\"{name}\""),
        _ => format!("\"{name}\""),
    };
    // A column `V.HasValue` with a global `V: Record G` on a page whose
    // source table is each state (or none), in each form.
    let hosts = [
        None,
        Some(Seg::Loaded),
        Some(Seg::LoadedWithout),
        Some(Seg::Missing),
        Some(Seg::Stub),
        Some(Seg::Collide),
    ];
    // (u): each commented host's case (case, global, host, `V`, host state).
    let mut commented_hosts: Vec<(i32, String, String, String, Seg)> = Vec::new();
    for h in hosts {
        for form in hforms.into_iter().chain([Form::Commented]) {
            // A stub-only name has no number of its own to write.
            if form == Form::ByNumber && matches!(h, Some(Seg::Stub | Seg::Collide)) {
                continue;
            }
            if form == Form::Commented && h.is_none() {
                continue;
            }
            i += 1;
            let v = format!("ZV{i}");
            let (gname, hn) = match form {
                Form::Escaped => (format!("ZG{i} \"\"Q\"\""), format!("ZH{i} \"\"Q\"\"")),
                _ => (format!("ZG{i}"), format!("ZH{i}")),
            };
            let gnum = g.table(false, &gname, &["HasValue"]);
            let src = match h {
                None => String::new(),
                Some(s) => {
                    let hnum = g.seg(&hn, s, Some(&v));
                    let r = match form {
                        Form::Commented => format!("ZNS./* inventory */ \"{hn}\""),
                        _ => tref(form, &hn, hnum),
                    };
                    format!("SourceTable = {r};")
                }
            };
            let obj = format!("ZPG{i}");
            let key = match form {
                Form::Commented => format!("host {h:?} commented"),
                _ => format!("host {h:?}"),
            };
            if let (Form::Commented, Some(s)) = (form, h) {
                commented_hosts.push((i, gname.clone(), hn.clone(), v.clone(), s));
            }
            cases.push((key, i, obj.clone(), hn, gname.clone(), v.clone()));
            let n = g.num();
            g.base += &format!(
                "page {n} \"{obj}\"\n{{\n    {src}\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record {};\n}}\n\n",
                tref(form, &gname, gnum)
            );
        }
    }
    // A request page's column `Rec.Code`, its `SourceTable` in each form.
    let mut request_cases: Vec<(i32, String)> = Vec::new();
    for form in hforms {
        i += 1;
        let rn = match form {
            Form::Escaped => format!("ZQT{i} \"\"Q\"\""),
            _ => format!("ZQT{i}"),
        };
        let rnum = g.table(false, &rn, &["Code"]);
        let obj = format!("ZRP{i}");
        cases.push((
            "request page".to_string(),
            i,
            obj.clone(),
            rn.clone(),
            String::new(),
            String::new(),
        ));
        request_cases.push((i, rn.clone()));
        let n = g.num();
        g.base += &format!(
            "report {n} \"{obj}\"\n{{\n    requestpage\n    {{\n        SourceTable = {};\n        layout {{ area(Content) {{ field(\"ZQ{i}\"; Rec.Code) {{ }} }} }}\n    }}\n}}\n\n",
            tref(form, &rn, rnum)
        );
    }
    // A `SourceTable` per `#if` arm, one resolving nowhere (a table the
    // missing package could hold): never a match, a candidate naming both.
    let mut multi_cases: Vec<(i32, String)> = Vec::new();
    for form in [Form::Quoted, Form::Namespaced, Form::Escaped] {
        i += 1;
        let (an, nn) = match form {
            Form::Escaped => (format!("ZMA{i} \"\"Q\"\""), format!("ZMN{i} \"\"Q\"\"")),
            _ => (format!("ZMA{i}"), format!("ZMN{i}")),
        };
        g.table(false, &an, &["Code"]);
        g.seg(&nn, Seg::Missing, Some("Code"));
        let obj = format!("ZMP{i}");
        cases.push((
            "multi-arm".to_string(),
            i,
            obj.clone(),
            an.clone(),
            nn.clone(),
            String::new(),
        ));
        multi_cases.push((i, an.clone()));
        let n = g.num();
        g.base += &format!(
            "page {n} \"{obj}\"\n{{\n#if X\n    SourceTable = {};\n#else\n    SourceTable = {};\n#endif\n    layout {{ area(Content) {{ field(\"ZM{i}\"; Rec.Code) {{ }} }} }}\n}}\n\n",
            tref(form, &an, 0),
            tref(form, &nn, 0)
        );
    }
    // The same column in a page extension of a loaded page, and of one the
    // missing package could hold.
    for missing_base in [false, true] {
        i += 1;
        let v = format!("ZV{i}");
        let gname = format!("ZG{i}");
        g.table(false, &gname, &["HasValue"]);
        let hn = format!("ZH{i}");
        g.seg(&hn, Seg::LoadedWithout, Some(&v));
        let bp = format!("ZPB{i}");
        let n = g.num();
        let page = format!("page {n} \"{bp}\"\n{{\n    SourceTable = \"{hn}\";\n}}\n\n");
        if missing_base {
            g.completion += &page;
        } else {
            g.base += &page;
        }
        let n = g.num();
        g.base += &format!(
            "pageextension {n} \"ZPX{i}\" extends \"{bp}\"\n{{\n    layout {{ addlast(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{gname}\";\n}}\n\n"
        );
    }
    // A `RunPageLink` whose `RunObject` arms are a page, another kind, absent;
    // the page spelled each way; the link inside one arm, a sibling arm
    // running another kind or another page. `{lc}` is the linked page, `{num}`
    // its number, `{lo}` another page whose table has the field too.
    let differs = Some("linked-page-differs-by-arm");
    let arms: [(&str, Option<&str>); 15] = [
        ("RunObject = page \"{lc}\";\n{link}", None),
        (
            "#if X\nRunObject = page \"{lc}\";\n#else\nRunObject = codeunit \"ZCU\";\n#endif\n{link}",
            differs,
        ),
        ("#if X\nRunObject = page \"{lc}\";\n#endif\n{link}", differs),
        (
            "#if X\nRunObject = page \"{lc}\";\n#else\nRunObject = page \"{lc}\";\n#endif\n{link}",
            None,
        ),
        (
            "#if X\nRunObject = page \"{lc}\";\n#elif Y\nRunObject = page \"{lc}\";\n#endif\n{link}",
            differs,
        ),
        // Spellings (review sol r7, finding 3).
        ("RunObject = Page {lc};\n{link}", None),
        ("RunObject = page ZNS.\"{lc}\";\n{link}", None),
        ("RunObject = page ZNS.{lc};\n{link}", None),
        ("RunObject = page {num};\n{link}", None),
        // The link in one arm; a sibling arm cannot coexist with it (sol r7,
        // finding 2).
        (
            "#if X\nRunObject = page \"{lc}\";\n{link}\n#else\nRunObject = codeunit \"ZCU\";\n#endif",
            None,
        ),
        (
            "#if X\nRunObject = page \"{lo}\";\n#else\nRunObject = page \"{lc}\";\n{link}\n#endif",
            None,
        ),
        ("#if X\nRunObject = page \"{lc}\";\n{link}\n#endif", None),
        // A whole-value `#if` (sol r8, finding 3): no `#else` leaves a build
        // without a page; with one, every build runs it.
        (
            "RunObject =\n#if X\npage \"{lc}\"\n#endif\n;\n{link}",
            differs,
        ),
        (
            "RunObject =\n#if X\npage \"{lc}\"\n#else\npage \"{lc}\"\n#endif\n;\n{link}",
            None,
        ),
        (
            "RunObject =\n#if X\npage \"{lc}\"\n#else\ncodeunit \"ZCU\"\n#endif\n;\n{link}",
            differs,
        ),
    ];
    // (p): the linked page's field is confirmed (`None`) or the given
    // candidate; (o): the other page's field gets no row.
    let mut arm_cases: Vec<(i32, Option<&str>)> = Vec::new();
    for (a, want) in arms {
        i += 1;
        arm_cases.push((i, want));
        let li = format!("ZLI{i}");
        g.table(false, &li, &["Code"]);
        let lg = format!("ZLG{i}");
        g.table(false, &lg, &[]);
        let lc = format!("ZLC{i}");
        let num = g.num();
        g.base += &format!("page {num} \"{lc}\"\n{{\n    SourceTable = \"{li}\";\n}}\n\n");
        let loi = format!("ZLOI{i}");
        g.table(false, &loi, &["Code"]);
        let lo = format!("ZLO{i}");
        let n = g.num();
        g.base += &format!("page {n} \"{lo}\"\n{{\n    SourceTable = \"{loi}\";\n}}\n\n");
        let body = a
            .replace("{link}", "RunPageLink = Code = field(Id);")
            .replace("{lc}", &lc)
            .replace("{lo}", &lo)
            .replace("{num}", &num.to_string());
        let n = g.num();
        g.base += &format!(
            "page {n} \"ZLH{i}\"\n{{\n    SourceTable = \"{lg}\";\n    actions\n    {{\n        area(Processing)\n        {{\n            action(\"ZA{i}\")\n            {{\n{body}\n            }}\n        }}\n    }}\n}}\n\n"
        );
    }
    // A `SourceTable` with a comment inside it: the lookup input is not one
    // name, so its column stays a candidate, never a no (review sol r7,
    // finding 1); a dotted target's comment is trivia the lowerer drops, so
    // that relation confirms.
    i += 1;
    let comment_case = (i, format!("ZHC{i}"));
    {
        let hc = &comment_case.1;
        g.table(false, hc, &["Code"]);
        let n = g.num();
        g.base += &format!(
            "page {n} \"ZCM{i}\"\n{{\n    SourceTable = ZNS./* inventory */ \"{hc}\";\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n\n"
        );
        let n = g.num();
        g.base += &format!(
            "table {n} \"ZCR{i}\"\n{{\n    fields {{ field(1; \"ZX{i}\"; Code[10]) {{ TableRelation = ZNS./* inventory */ \"{hc}\".Code; }} }}\n}}\n\n"
        );
    }
    // (z): `lookup("N".Code)` where a loaded table `ZQX` is NUMBERED N and the
    // table NAMED "N" is loaded, or only in the missing package. The quotes
    // make it a name: `ZQX` never gets a row (review sol r8, finding 2).
    let mut numeric_cases: Vec<(i32, String, String, bool)> = Vec::new();
    for named_loaded in [true, false] {
        i += 1;
        let x = format!("ZQX{i}");
        let nx = g.table(false, &x, &["Code"]).to_string();
        g.table(!named_loaded, &nx, &["Code"]);
        numeric_cases.push((i, x, nx.clone(), named_loaded));
        let n = g.num();
        g.base += &format!(
            "table {n} \"ZQN{i}\"\n{{\n    fields {{ field(1; \"ZX{i}\"; Code[10]) {{ FieldClass = FlowField; CalcFormula = lookup(\"{nx}\".Code); }} }}\n}}\n\n"
        );
    }
    // (y): a `SourceTable` set in some builds only (`#if X` without `#else`;
    // valid AL both ways): with `X` the host's field `V` binds, without it the
    // global's. Neither ask confirms (review sol r9, finding 1). On a page and
    // on a report's request page, plain and escaped names.
    let mut absent_cases: Vec<(String, String, String, String)> = Vec::new();
    for (request, form) in [
        (false, Form::Quoted),
        (false, Form::Escaped),
        (true, Form::Quoted),
        (true, Form::Escaped),
    ] {
        i += 1;
        let v = format!("ZV{i}");
        let (gname, hn) = match form {
            Form::Escaped => (format!("ZG{i} \"\"Q\"\""), format!("ZH{i} \"\"Q\"\"")),
            _ => (format!("ZG{i}"), format!("ZH{i}")),
        };
        g.table(false, &gname, &["HasValue"]);
        g.table(false, &hn, &[v.as_str()]);
        let n = g.num();
        let obj = if request {
            let obj = format!("ZRA{i}");
            g.base += &format!(
                "report {n} \"{obj}\"\n{{\n    requestpage\n    {{\n#if X\n        SourceTable = \"{hn}\";\n#endif\n        layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    }}\n    var\n        {v}: Record \"{gname}\";\n}}\n\n"
            );
            obj
        } else {
            let obj = format!("ZPA{i}");
            g.base += &format!(
                "page {n} \"{obj}\"\n{{\n#if X\n    SourceTable = \"{hn}\";\n#endif\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{gname}\";\n}}\n\n"
            );
            obj
        };
        absent_cases.push((obj, hn, gname, v));
    }
    // (x1): `SourceTable = N`, a number, where the table numbered N is only in
    // the missing package and a loaded table is NAMED "N": the named table
    // never gets a row (review sol r9, finding 2).
    i += 1;
    let nnum = g.table(true, &format!("ZXN{i}"), &["Code"]);
    let x1 = (format!("ZXP{i}"), nnum.to_string());
    g.table(false, &x1.1, &["Code"]);
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = {nnum};\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n\n",
        x1.0
    );
    // (x2): `RunObject = page N`, a number, where another page is NAMED "N":
    // the link reads page N's table only.
    i += 1;
    let (lt, ot) = (format!("ZXL{i}"), format!("ZXO{i}"));
    g.table(false, &lt, &["Code"]);
    g.table(false, &ot, &["Code"]);
    let pnum = g.num();
    g.base += &format!("page {pnum} \"ZXLC{i}\"\n{{\n    SourceTable = \"{lt}\";\n}}\n\n");
    let n = g.num();
    g.base += &format!("page {n} \"{pnum}\"\n{{\n    SourceTable = \"{ot}\";\n}}\n\n");
    let hg = format!("ZXG{i}");
    g.table(false, &hg, &[]);
    let n = g.num();
    let x2 = (format!("ZXH{i}"), lt, ot);
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = \"{hg}\";\n    actions\n    {{\n        area(Processing)\n        {{\n            action(\"ZXA{i}\")\n            {{\n                RunObject = page {pnum};\n                RunPageLink = Code = field(Id);\n            }}\n        }}\n    }}\n}}\n\n",
        x2.0
    );
    // (h): the host's field `V` declared in an `#if` arm only, a global `V`:
    // with `X` the host field binds, without it the global (review sol r10,
    // finding 1). Both asks are `host-field-differs-by-arm` candidates.
    let mut cond_field_cases: Vec<(String, String, String, String)> = Vec::new();
    for form in [Form::Quoted, Form::Escaped] {
        i += 1;
        let v = format!("ZV{i}");
        let (gname, hn) = match form {
            Form::Escaped => (format!("ZG{i} \"\"Q\"\""), format!("ZH{i} \"\"Q\"\"")),
            _ => (format!("ZG{i}"), format!("ZH{i}")),
        };
        g.table(false, &gname, &["HasValue"]);
        let n = g.num();
        g.base += &format!(
            "table {n} \"{hn}\"\n{{\n    fields\n    {{\n        field(1; Id; Code[10]) {{ }}\n        field(2; Active; Boolean) {{ }}\n#if X\n        field(3; \"{v}\"; Code[10]) {{ }}\n#endif\n    }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n"
        );
        g.asks.push(hn.clone());
        let obj = format!("ZPF{i}");
        let n = g.num();
        g.base += &format!(
            "page {n} \"{obj}\"\n{{\n    SourceTable = \"{hn}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{gname}\";\n}}\n\n"
        );
        cond_field_cases.push((obj, hn, gname, v));
    }
    // (v1): a qualified target names a table of another namespace (`ZNY`,
    // only in the missing package) than the loaded one of that name (`ZNS`):
    // the loaded table never gets a row (sol r10, finding 2).
    i += 1;
    let v1 = (format!("ZVR{i}"), format!("ZVI{i}"));
    g.table(false, &v1.1, &["Amount"]);
    let n = g.num();
    g.completion_files.push((
        format!("Ny{i}.al"),
        format!(
            "namespace ZNY;\n\ntable {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Amount; Decimal) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            v1.1
        ),
    ));
    let n = g.num();
    g.base += &format!(
        "table {n} \"{}\"\n{{\n    fields {{ field(1; \"ZX{i}\"; Decimal) {{ FieldClass = FlowField; CalcFormula = sum(ZNY.\"{}\".Amount); }} }}\n}}\n\n",
        v1.0, v1.1
    );
    // (v2): an unqualified name in a file of namespace `ZNQ` (with `using
    // ZNS;`) reads the loaded `ZNS` table, but the missing package may hold a
    // `ZNQ` table of that name, which the file's own namespace takes first:
    // a match with every package loaded, a `namespace-not-decided` candidate
    // with one missing, no row when the `ZNQ` table is there.
    i += 1;
    let v2 = (format!("ZVP{i}"), format!("ZVJ{i}"));
    g.table(false, &v2.1, &["Code"]);
    let n = g.num();
    g.base_files.push((
        format!("Nq{i}.al"),
        format!(
            "namespace ZNQ;\n\nusing ZNS;\n\npage {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n",
            v2.0, v2.1
        ),
    ));
    let n = g.num();
    g.completion_files.push((
        format!("Nq{i}.al"),
        format!(
            "namespace ZNQ;\n\ntable {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            v2.1
        ),
    ));
    // (v3) a `SourceTable` and (v4) a global's `Record` type qualified with
    // `ZNY` (that table only in the missing package) where the loaded table
    // of the name is `ZNS`'s: the loaded one never gets a row.
    i += 1;
    let v3 = (format!("ZVS{i}"), format!("ZVK{i}"));
    g.table(false, &v3.1, &["Code"]);
    let n = g.num();
    g.completion_files.push((
        format!("Ny{i}.al"),
        format!(
            "namespace ZNY;\n\ntable {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            v3.1
        ),
    ));
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = ZNY.\"{}\";\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n\n",
        v3.0, v3.1
    );
    i += 1;
    let v4 = (format!("ZVT{i}"), format!("ZVG{i}"), format!("ZV{i}"));
    g.table(false, &v4.1, &["HasValue"]);
    let n = g.num();
    g.completion_files.push((
        format!("Ny{i}.al"),
        format!(
            "namespace ZNY;\n\ntable {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; HasValue; Boolean) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            v4.1
        ),
    ));
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {}.HasValue) {{ }} }} }}\n    var\n        {}: Record ZNY.\"{}\";\n}}\n\n",
        v4.0, v4.2, v4.2, v4.1
    );
    // (e1) a table extension and (e2) a page extension naming their base by
    // number (alc takes `extends 50140`, Fable r10): the base's field is
    // confirmed through them. (e3) a table extension of `ZNY."T"` (only in
    // the missing package) where the loaded `T` is `ZNS`'s: never through it.
    i += 1;
    let e = (format!("ZEX{i}"), format!("ZEB{i}"), format!("ZEPX{i}"));
    let ebn = g.table(false, &e.1, &["Code"]);
    let eo = format!("ZEO{i}");
    g.table(false, &eo, &["Ref"]);
    let n = g.num();
    g.base += &format!(
        "tableextension {n} \"{}\" extends {ebn}\n{{\n    fields {{ field({n}; \"ZER{i}\"; Code[10]) {{ TableRelation = \"{eo}\" where(Ref = field(Code)); }} }}\n}}\n\n",
        e.0
    );
    let epn = g.num();
    g.base += &format!(
        "page {epn} \"ZEP{i}\"\n{{\n    SourceTable = \"{}\";\n}}\n\n",
        e.1
    );
    let n = g.num();
    g.base += &format!(
        "pageextension {n} \"{}\" extends {epn}\n{{\n    layout {{ addlast(Content) {{ field(\"ZEC{i}\"; Rec.Code) {{ }} }} }}\n}}\n\n",
        e.2
    );
    i += 1;
    let e3 = (format!("ZEY{i}"), format!("ZEN{i}"));
    g.table(false, &e3.1, &["Code"]);
    let eo3 = format!("ZEQ{i}");
    g.table(false, &eo3, &["Ref"]);
    let n = g.num();
    g.completion_files.push((
        format!("Ny{i}.al"),
        format!(
            "namespace ZNY;\n\ntable {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            e3.1
        ),
    ));
    let n = g.num();
    g.base += &format!(
        "tableextension {n} \"{}\" extends ZNY.\"{}\"\n{{\n    fields {{ field({n}; \"ZEZ{i}\"; Code[10]) {{ TableRelation = \"{eo3}\" where(Ref = field(Code)); }} }}\n}}\n\n",
        e3.0, e3.1
    );
    // Review sol r11 / Fable r11 (the spec's §4.7 cells it found W).
    // (q1) a linked page with no rows, `SourceTable = ZNS."T"`, in a `ZNQ`
    // file whose own namespace holds a `T` too: the link reads `ZNS.T`.
    i += 1;
    let q1 = (format!("ZLW{i}"), format!("ZLQ{i}"));
    g.table(false, &q1.1, &["Code"]);
    let (n1, n2, n3) = (g.num(), g.num(), g.num());
    g.base_files.push((
        format!("Q1_{i}.al"),
        format!(
            "namespace ZNQ;\n\ntable {n1} \"{t}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\npage {n2} \"ZLN{i}\"\n{{\n    SourceTable = ZNS.\"{t}\";\n}}\n\npage {n3} \"{w}\"\n{{\n    SourceTable = \"{t}\";\n    actions {{ area(Processing) {{ action(\"ZLA{i}\") {{ RunObject = page \"ZLN{i}\"; RunPageLink = Code = field(Code); }} }} }}\n}}\n",
            t = q1.1,
            w = q1.0
        ),
    ));
    // (q2) a link to an unqualified page a `ZNQ3` file sees through `using
    // ZNS` (its table `A`), where the missing package holds a `ZNQ3` page of
    // that name on table `B`: asked `B.Code` is no row with every package
    // loaded, a `namespace-not-decided` candidate with one missing, a match
    // once the `ZNQ3` page is there.
    i += 1;
    let q2 = (format!("ZLV{i}"), format!("ZLB{i}"));
    let qa = format!("ZLA{i}");
    g.table(false, &qa, &["Code"]);
    g.table(false, &q2.1, &["Code"]);
    let qp = g.num();
    g.base += &format!("page {qp} \"ZLU{i}\"\n{{\n    SourceTable = \"{qa}\";\n}}\n\n");
    let (n1, n2) = (g.num(), g.num());
    g.base_files.push((
        format!("Q2_{i}.al"),
        format!(
            "namespace ZNQ3;\n\nusing ZNS;\n\npage {n1} \"{}\"\n{{\n    SourceTable = \"{qa}\";\n    actions {{ area(Processing) {{ action(\"ZLX{i}\") {{ RunObject = page \"ZLU{i}\"; RunPageLink = Code = field(Code); }} }} }}\n}}\n",
            q2.0
        ),
    ));
    g.completion_files.push((
        format!("Q2_{i}.al"),
        format!(
            "namespace ZNQ3;\n\npage {n2} \"ZLU{i}\"\n{{\n    SourceTable = ZNS.\"{}\";\n}}\n",
            q2.1
        ),
    ));
    // (q3) `using`: in a `ZNU` file importing `ZNY3`, an unqualified `T` is
    // never the loaded `ZNS.T` (not visible there; the `ZNY3.T` is in the
    // missing package); (q3b) in a `ZNU2` file importing `ZNS`, it is the
    // `ZNS` one: a match loaded and completed, `namespace-not-decided` with a
    // package missing (one of the file's own namespace may take it).
    i += 1;
    let q3 = (format!("ZUP{i}"), format!("ZUT{i}"));
    g.table(false, &q3.1, &["Code"]);
    let (n1, n2) = (g.num(), g.num());
    g.base_files.push((
        format!("Q3_{i}.al"),
        format!(
            "namespace ZNU;\n\nusing ZNY3;\n\npage {n1} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n",
            q3.0, q3.1
        ),
    ));
    g.completion_files.push((
        format!("Q3_{i}.al"),
        format!(
            "namespace ZNY3;\n\ntable {n2} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            q3.1
        ),
    ));
    i += 1;
    let q3b = (format!("ZUQ{i}"), format!("ZUV{i}"));
    g.table(false, &q3b.1, &["Code"]);
    let n1 = g.num();
    g.base_files.push((
        format!("Q3b_{i}.al"),
        format!(
            "namespace ZNU2;\n\nusing ZNS;\n\npage {n1} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n",
            q3b.0, q3b.1
        ),
    ));
    // (q4) a table extension by number gives the host a field `V` (Fable r11's
    // `m.al`; the merge binds a number since ENG-194/ENG-218): the host field
    // binds, so the global's `V.HasValue` gives no row.
    i += 1;
    let q4 = (format!("ZMP{i}"), format!("ZMG{i}"));
    let mb = format!("ZMB{i}");
    let mbn = g.table(false, &mb, &[]);
    g.table(false, &q4.1, &["HasValue"]);
    let n = g.num();
    g.base += &format!(
        "tableextension {n} \"ZMX{i}\" extends {mbn}\n{{\n    fields {{ field({n}; \"ZV{i}\"; Media) {{ }} }}\n}}\n\n"
    );
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = \"{mb}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; ZV{i}.HasValue) {{ }} }} }}\n    var\n        ZV{i}: Record \"{}\";\n}}\n\n",
        q4.0, q4.1
    );
    // (q4b) the same, but by a name two loaded tables share (`ZNS` and `ZNO`):
    // the file's own namespace means the `ZNS` one, and the merge, which reads
    // no namespace, places the extension nowhere: `V` is in the host's field
    // list in no build the model shows, so the global's `V.HasValue` is an
    // `extension-base-not-decided` candidate, never a match.
    i += 1;
    let q4b = (format!("ZMP{i}"), format!("ZMG{i}"));
    let mb = format!("ZMB{i}");
    g.table(false, &mb, &[]);
    g.table(false, &q4b.1, &["HasValue"]);
    let n = g.num();
    g.base_files.push((
        format!("Q4b_{i}.al"),
        format!(
            "namespace ZNO;\n\ntable {n} \"{mb}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n"
        ),
    ));
    let n = g.num();
    g.base += &format!(
        "tableextension {n} \"ZMX{i}\" extends \"{mb}\"\n{{\n    fields {{ field({n}; \"ZV{i}\"; Media) {{ }} }}\n}}\n\n"
    );
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = \"{mb}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; ZV{i}.HasValue) {{ }} }} }}\n    var\n        ZV{i}: Record \"{}\";\n}}\n\n",
        q4b.0, q4b.1
    );
    // (q7) an extension of `ZNE."T"`, whose `ZNE.T` is in the missing
    // package (sol r12, finding 1): the merge, reading no namespace, puts its
    // field `X` on the loaded `ZNS.T`, so a column `Rec.X` on a `ZNS.T` page
    // is `extension-base-not-decided` with the package missing, never a match.
    // Completed, two `T`s leave the merge nowhere to put `X` (no ask there).
    i += 1;
    let q7 = (format!("ZEP{i}"), format!("ZEB{i}"), format!("ZX{i}"));
    g.table(false, &q7.1, &[]);
    let (n1, n2) = (g.num(), g.num());
    g.base += &format!(
        "tableextension {n1} \"ZEX{i}\" extends ZNE.\"{}\"\n{{\n    fields {{ field({n1}; \"{}\"; Code[10]) {{ }} }}\n}}\n\n",
        q7.1, q7.2
    );
    g.base += &format!(
        "page {n2} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZEC{i}\"; Rec.\"{}\") {{ }} }} }}\n}}\n\n",
        q7.0, q7.1, q7.2
    );
    let n = g.num();
    g.completion_files.push((
        format!("Q7_{i}.al"),
        format!(
            "namespace ZNE;\n\ntable {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            q7.1
        ),
    ));
    // (q8) a `using` in an `#if` arm (sol r12, finding 3): a `ZNC8` file with
    // `#if X using ZNS; #endif` names `T`, and both `ZNS.T` and a global `T`
    // are loaded. With `X` the `using` tier takes `ZNS.T`, without it the
    // global tier the global `T`: `ZNS.T`'s row is `namespace-not-decided`
    // in every workspace, never a match.
    i += 1;
    let q8 = (format!("ZUC{i}"), format!("ZUT{i}"));
    g.table(false, &q8.1, &["Code"]);
    let (n1, n2) = (g.num(), g.num());
    g.base_files.push((
        format!("Q8g_{i}.al"),
        format!(
            "table {n1} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            q8.1
        ),
    ));
    g.base_files.push((
        format!("Q8_{i}.al"),
        format!(
            "namespace ZNC8;\n\n#if X\nusing ZNS;\n#endif\n\npage {n2} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n",
            q8.0, q8.1
        ),
    ));
    // (q9) a table extension inside an `#if` arm gives the host `V` (Fable
    // r12 adversarial pass, `e1.al`): only some builds have it, so both the
    // global's `V.HasValue` and the host's `V` are `host-field-differs-by-arm`.
    i += 1;
    let q9 = (
        format!("ZOP{i}"),
        format!("ZOH{i}"),
        format!("ZOG{i}"),
        format!("ZV{i}"),
    );
    g.table(false, &q9.1, &[]);
    g.table(false, &q9.2, &["HasValue"]);
    let (n1, n2) = (g.num(), g.num());
    g.base += &format!(
        "#if X\ntableextension {n1} \"ZOX{i}\" extends \"{}\"\n{{\n    fields {{ field({n1}; \"{}\"; Media) {{ }} }}\n}}\n#endif\n\n",
        q9.1, q9.3
    );
    g.base += &format!(
        "page {n2} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{}\";\n}}\n\n",
        q9.0,
        q9.1,
        q9.2,
        v = q9.3
    );
    // (q10) a bare column name whose host field is in an `#if` arm, with a
    // global of that name (Fable r12 adversarial pass, `e1.al`'s `Flag`):
    // `host-field-differs-by-arm`, never a confirm.
    i += 1;
    let q10 = (format!("ZBP{i}"), format!("ZBH{i}"), format!("ZBF{i}"));
    let n = g.num();
    g.base += &format!(
        "table {n} \"{}\"\n{{\n    fields\n    {{\n        field(1; Id; Code[10]) {{ }}\n#if X\n        field(2; \"{}\"; Boolean) {{ }}\n#endif\n    }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n",
        q10.1, q10.2
    );
    g.asks.push(q10.1.clone());
    g.ask_numbers.insert(q10.1.clone(), n);
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; \"{f}\") {{ }} }} }}\n    var\n        \"{f}\": Boolean;\n}}\n\n",
        q10.0,
        q10.1,
        f = q10.2
    );
    // (q17) a file under `#pragma implicitwith disable` (Fable r15, `i1.al`):
    // a page on a host with a field `V` and a global `V: Record G` reads
    // `V.HasValue` on the global (a match), never the host's `V` (no row).
    i += 1;
    let q17 = (
        format!("ZIP{i}"),
        format!("ZIH{i}"),
        format!("ZIG{i}"),
        format!("ZV{i}"),
    );
    g.table(false, &q17.1, &[q17.3.as_str()]);
    g.table(false, &q17.2, &["HasValue"]);
    let n = g.num();
    g.base_files.push((
        format!("Q17_{i}.al"),
        format!(
            "namespace ZNS;\n\n#pragma implicitwith disable\npage {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{}\";\n}}\n",
            q17.0,
            q17.1,
            q17.2,
            v = q17.3
        ),
    ));
    // (q18) field `Access` (Fable r16): a page column on its host's
    // `Internal` field (one app: a match), `Local` field (another object: no
    // row) and `Protected` field (another object, not an extension:
    // `access-not-decided`, never a match). Fable r17: `Access` in an `#if`
    // arm (another build has `Public`): `Internal` there is a match in every
    // build of one app (`ZQ`), `Local` a candidate (`ZS`).
    i += 1;
    let q18 = (format!("ZAP{i}"), format!("ZAH{i}"));
    let n = g.num();
    g.base += &format!(
        "table {n} \"{}\"\n{{\n    fields\n    {{\n        field(1; Id; Code[10]) {{ }}\n        field(2; ZN; Code[10]) {{ Access = Internal; }}\n        field(3; ZL; Code[10]) {{ Access = Local; }}\n        field(4; ZR; Code[10]) {{ Access = Protected; }}\n        field(5; ZQ; Code[10])\n        {{\n#if X\n            Access = Internal;\n#endif\n        }}\n        field(6; ZS; Code[10])\n        {{\n#if X\n            Access = Local;\n#endif\n        }}\n    }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n",
        q18.1
    );
    g.asks.push(q18.1.clone());
    g.ask_numbers.insert(q18.1.clone(), n);
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; Rec.ZN) {{ }} field(\"ZD{i}\"; Rec.ZL) {{ }} field(\"ZE{i}\"; Rec.ZR) {{ }} field(\"ZF{i}\"; Rec.ZQ) {{ }} field(\"ZG{i}\"; Rec.ZS) {{ }} }} }}\n}}\n\n",
        q18.0, q18.1
    );
    // (q15) a table renamed per `#if` arm (one id, `ZRA` / `ZRB`; Fable r14
    // finding 1, `n1.al`): a page per arm reads its arm's name, and each
    // column `Rec.Code` is a match, whichever name the lookups indexed.
    i += 1;
    let q15 = (format!("ZRP{i}"), format!("ZRA{i}"), format!("ZRB{i}"));
    let n = g.num();
    let table = |name: &str| {
        format!(
            "table {n} \"{name}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n"
        )
    };
    let page = |name: &str, pn: i64| {
        format!(
            "page {pn} \"{}\"\n{{\n    SourceTable = \"{name}\";\n    layout {{ area(Content) {{ field(\"ZK{i}\"; Rec.Code) {{ }} }} }}\n}}\n",
            q15.0
        )
    };
    let pn = g.num();
    g.base += &format!(
        "#if X\n{}#else\n{}#endif\n\n#if X\n{}#else\n{}#endif\n\n",
        table(&q15.1),
        table(&q15.2),
        page(&q15.1, pn),
        page(&q15.2, pn)
    );
    g.asks.push(q15.1.clone());
    g.ask_numbers.insert(q15.1.clone(), n);
    // (q16) two DIFFERENT table extensions in `#if`/`#else` give the host `V`
    // and `W` under one number (Fable r14 finding 2, `x2.al`), `V` in the
    // first or the second: both asks of the global's `V.HasValue` are
    // `host-field-differs-by-arm`.
    let mut q16s: Vec<(String, String, String, String)> = Vec::new();
    for v_first in [true, false] {
        i += 1;
        let q = (
            format!("ZYP{i}"),
            format!("ZYH{i}"),
            format!("ZYG{i}"),
            format!("ZV{i}"),
        );
        g.table(false, &q.1, &[]);
        g.table(false, &q.2, &["HasValue"]);
        let (n1, n2, nf) = (g.num(), g.num(), g.num());
        let (a, b) = if v_first {
            (q.3.clone(), format!("ZW{i}"))
        } else {
            (format!("ZW{i}"), q.3.clone())
        };
        g.base += &format!(
            "#if X\ntableextension {n1} \"ZYA{i}\" extends \"{h}\"\n{{\n    fields {{ field({nf}; \"{a}\"; Media) {{ }} }}\n}}\n#else\ntableextension {n2} \"ZYB{i}\" extends \"{h}\"\n{{\n    fields {{ field({nf}; \"{b}\"; Media) {{ }} }}\n}}\n#endif\n\n",
            h = q.1
        );
        let n = g.num();
        g.base += &format!(
            "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{}\";\n}}\n\n",
            q.0,
            q.1,
            q.2,
            v = q.3
        );
        q16s.push(q);
    }
    // (q11) a table extension gives the host `V` under a number another arm's
    // field `W` shares (sol r13 finding 2, Fable r13 finding 1, `x1.al`): as
    // two whole fields in `#if`/`#else`, or as one split header; `V` first or
    // second. The merge keeps every name, so both asks are
    // `host-field-differs-by-arm`.
    let mut q11s: Vec<(String, String, String, String)> = Vec::new();
    for (split, v_first) in [(false, true), (false, false), (true, true), (true, false)] {
        i += 1;
        let q = (
            format!("ZXP{i}"),
            format!("ZXH{i}"),
            format!("ZXG{i}"),
            format!("ZV{i}"),
        );
        g.table(false, &q.1, &[]);
        g.table(false, &q.2, &["HasValue"]);
        let n1 = g.num();
        let (a, b) = if v_first {
            (q.3.clone(), format!("ZW{i}"))
        } else {
            (format!("ZW{i}"), q.3.clone())
        };
        let fields = if split {
            format!(
                "#if X\n        field({n1}; \"{a}\"; Media)\n#else\n        field({n1}; \"{b}\"; Media)\n#endif\n        {{ }}\n"
            )
        } else {
            format!(
                "#if X\n        field({n1}; \"{a}\"; Media) {{ }}\n#else\n        field({n1}; \"{b}\"; Media) {{ }}\n#endif\n"
            )
        };
        g.base += &format!(
            "tableextension {n1} \"ZXX{i}\" extends \"{}\"\n{{\n    fields\n    {{\n{fields}    }}\n}}\n\n",
            q.1
        );
        let n = g.num();
        g.base += &format!(
            "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{}\";\n}}\n\n",
            q.0,
            q.1,
            q.2,
            v = q.3
        );
        q11s.push(q);
    }
    // (q12) a bare column name over a host field only some builds declare,
    // whose other binding is a built-in (`Today`) or a page procedure (sol
    // r13 finding 3, Fable r13 finding 3): `host-field-differs-by-arm`.
    let mut q12s: Vec<(String, String, String)> = Vec::new();
    for procedure in [false, true] {
        i += 1;
        let f = if procedure {
            format!("ZPr{i}")
        } else {
            "Today".to_string()
        };
        let q = (format!("ZTP{i}"), format!("ZTH{i}"), f.clone());
        let n = g.num();
        g.base += &format!(
            "table {n} \"{}\"\n{{\n    fields\n    {{\n        field(1; Id; Code[10]) {{ }}\n#if X\n        field(2; \"{f}\"; Date) {{ }}\n#endif\n    }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n",
            q.1
        );
        g.asks.push(q.1.clone());
        g.ask_numbers.insert(q.1.clone(), n);
        let n = g.num();
        let proc_text = if procedure {
            format!("\n    procedure {f}(): Date\n    begin\n        exit(Today);\n    end;\n")
        } else {
            String::new()
        };
        g.base += &format!(
            "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {f}) {{ }} }} }}\n{proc_text}}}\n\n",
            q.0, q.1
        );
        q12s.push(q);
    }
    // (q13) a table declared once per `#if` arm, `V` in one copy only, either
    // order (sol r13 finding 1, Fable's `t1-rev.al`): the global's
    // `V.HasValue` is `host-field-differs-by-arm`, never a match.
    let mut q13s: Vec<(String, String, String)> = Vec::new();
    for v_first in [true, false] {
        i += 1;
        let q = (format!("ZDP{i}"), format!("ZDH{i}"), format!("ZDG{i}"));
        let v = format!("ZV{i}");
        g.table(false, &q.2, &["HasValue"]);
        let n = g.num();
        let with = format!(
            "table {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; \"{v}\"; Media) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            q.1
        );
        let without = format!(
            "table {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n",
            q.1
        );
        let (a, b) = if v_first {
            (with, without)
        } else {
            (without, with)
        };
        g.base += &format!("#if X\n{a}#else\n{b}#endif\n\n");
        let n = g.num();
        g.base += &format!(
            "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{}\";\n}}\n\n",
            q.0, q.1, q.2
        );
        q13s.push(q);
    }
    // (q14) a page extension's column `V.HasValue`, `V` the base page's
    // `protected var` (Fable r13 finding 2, `p1.al`), the host field `V` in
    // an `#if` arm: both asks `host-field-differs-by-arm`.
    i += 1;
    let q14 = (
        format!("ZQE{i}"),
        format!("ZQH{i}"),
        format!("ZQG{i}"),
        format!("ZV{i}"),
    );
    let n = g.num();
    g.base += &format!(
        "table {n} \"{}\"\n{{\n    fields\n    {{\n        field(1; Id; Code[10]) {{ }}\n#if X\n        field(2; \"{}\"; Media) {{ }}\n#endif\n    }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n",
        q14.1, q14.3
    );
    g.asks.push(q14.1.clone());
    g.ask_numbers.insert(q14.1.clone(), n);
    g.table(false, &q14.2, &["HasValue"]);
    let (n1, n2) = (g.num(), g.num());
    g.base += &format!(
        "page {n1} \"ZQB{i}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ }} }}\n    protected var\n        {}: Record \"{}\";\n}}\n\n",
        q14.1, q14.3, q14.2
    );
    g.base += &format!(
        "pageextension {n2} \"{}\" extends \"ZQB{i}\"\n{{\n    layout {{ addlast(Content) {{ field(\"ZC{i}\"; {}.HasValue) {{ }} }} }}\n}}\n\n",
        q14.0, q14.3
    );
    // (q5) a split field header (`V` in one arm, `W` in the other), in both
    // orders (sol r12, finding 4; Fable r12's `s.al`): the host field `V` is
    // in some builds only; both asks `host-field-differs-by-arm`.
    let mut q5s: Vec<(String, String, String, String)> = Vec::new();
    // A third form: three arms (`#if`/`#elif`/`#else`), `V` in the last.
    for form in 0..3 {
        i += 1;
        let q5 = (
            format!("ZSP{i}"),
            format!("ZSH{i}"),
            format!("ZSG{i}"),
            format!("ZV{i}"),
        );
        g.table(false, &q5.2, &["HasValue"]);
        let (v, w, u) = (q5.3.clone(), format!("ZW{i}"), format!("ZU{i}"));
        let header = |n: &str| format!("        field(3; \"{n}\"; Code[10])\n");
        let split = match form {
            0 => format!("#if X\n{}#else\n{}#endif\n", header(&v), header(&w)),
            1 => format!("#if X\n{}#else\n{}#endif\n", header(&w), header(&v)),
            _ => format!(
                "#if X\n{}#elif Y\n{}#else\n{}#endif\n",
                header(&w),
                header(&u),
                header(&v)
            ),
        };
        let n = g.num();
        g.base += &format!(
            "table {n} \"{}\"\n{{\n    fields\n    {{\n        field(1; Id; Code[10]) {{ }}\n{split}        {{\n        }}\n    }}\n    keys {{ key(PK; Id) {{ }} }}\n}}\n\n",
            q5.1
        );
        g.asks.push(q5.1.clone());
        g.ask_numbers.insert(q5.1.clone(), n);
        let n = g.num();
        g.base += &format!(
            "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; {v}.HasValue) {{ }} }} }}\n    var\n        {v}: Record \"{}\";\n}}\n\n",
            q5.0,
            q5.1,
            q5.2,
            v = q5.3
        );
        q5s.push(q5);
    }
    // (q6) a primary key whose member list holds an `#if` group: a relation
    // to the table alone is a `relation-key-field-not-decided` candidate for
    // its fields, never a match.
    i += 1;
    let q6 = (format!("ZKR{i}"), format!("ZKC{i}"));
    let n = g.num();
    g.base += &format!(
        "table {n} \"{}\"\n{{\n    fields {{ field(1; Id; Code[10]) {{ }} field(2; Code; Code[10]) {{ }} }}\n    keys\n    {{\n        key(PK;\n#if X\n            Id\n#else\n            Code\n#endif\n            )\n        {{\n        }}\n    }}\n}}\n\n",
        q6.1
    );
    g.asks.push(q6.1.clone());
    let n = g.num();
    g.base += &format!(
        "table {n} \"{}\"\n{{\n    fields {{ field(1; \"ZX{i}\"; Code[10]) {{ TableRelation = \"{}\"; }} }}\n}}\n\n",
        q6.0, q6.1
    );
    // The matrix's candidate cells that had no check (sol r11: every H or C
    // cell names its check). Objects whose rows are `table-not-resolved`
    // with every package loaded, for (w).
    let mut unread_objs: Vec<String> = Vec::new();
    // (hq) a quoted variable name, matched like a field: the host field
    // `"ZV Q"` binds before the global of that name.
    i += 1;
    let hq = (
        format!("ZHP{i}"),
        format!("ZHQ{i}"),
        format!("ZGQ{i}"),
        format!("ZV Q{i}"),
    );
    g.table(false, &hq.1, &[hq.3.as_str()]);
    g.table(false, &hq.2, &["HasValue"]);
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    SourceTable = \"{}\";\n    layout {{ area(Content) {{ field(\"ZC{i}\"; \"{v}\".HasValue) {{ }} }} }}\n    var\n        \"{v}\": Record \"{}\";\n}}\n\n",
        hq.0,
        hq.1,
        hq.2,
        v = hq.3
    );
    // (d1) to (d4) a dataitem's table, read by a request page column `D.Code`:
    // qualified and quoted (a match), qualified without quotes (unread: the
    // lowerer's text cannot tell it from a quoted name with a `.`, ENG-222),
    // by number (a match), escaped (a match).
    let mut dataitem_cases: Vec<(String, String, Option<&str>)> = Vec::new();
    for k in 0..4 {
        i += 1;
        let dt = match k {
            3 => format!("ZDT{i} \"\"Q\"\""),
            _ => format!("ZDT{i}"),
        };
        let dn = g.table(false, &dt, &["Code"]);
        let (spell, want) = match k {
            0 => (format!("ZNS.\"{dt}\""), None),
            1 => (format!("ZNS.{dt}"), Some("table-not-resolved")),
            2 => (dn.to_string(), None),
            _ => (format!("\"{dt}\""), None),
        };
        let obj = format!("ZRD{i}");
        if want.is_some() {
            unread_objs.push(obj.clone());
        }
        let n = g.num();
        g.base += &format!(
            "report {n} \"{obj}\"\n{{\n    dataset {{ dataitem(ZD{i}; {spell}) {{ }} }}\n    requestpage\n    {{\n        layout {{ area(Content) {{ field(\"ZQ{i}\"; ZD{i}.Code) {{ }} }} }}\n    }}\n}}\n\n"
        );
        dataitem_cases.push((obj, dt, want));
    }
    // (p2) a part qualified with a namespace links its page's table. (p1, a
    // part by number, is left out: tree-sitter-al 88bb6871 parses
    // `part(X; 50162)` as an ERROR that swallows the next object, though alc
    // 18.0.41 compiles it (probe r11b-part-number); tree-sitter-al #51.)
    let mut part_cases: Vec<(String, String, Option<&str>)> = Vec::new();
    {
        i += 1;
        let pt = format!("ZPT{i}");
        g.table(false, &pt, &["Code"]);
        let ph = format!("ZPH{i}");
        g.table(false, &ph, &["Code"]);
        let pn = g.num();
        g.base += &format!("page {pn} \"ZPL{i}\"\n{{\n    SourceTable = \"{pt}\";\n}}\n\n");
        let obj = format!("ZPS{i}");
        let n = g.num();
        g.base += &format!(
            "page {n} \"{obj}\"\n{{\n    SourceTable = \"{ph}\";\n    layout {{ area(Content) {{ part(\"ZPX{i}\"; ZNS.\"ZPL{i}\") {{ SubPageLink = Code = field(Code); }} }} }}\n}}\n\n"
        );
        part_cases.push((obj, pt, None));
    }
    // (c1) a global's `Record` type, (c2) a `RunObject`, (c3) a linked page's
    // `SourceTable`, each with a comment inside: not one name, so a candidate.
    i += 1;
    let c1 = (format!("ZCG{i}"), format!("ZGC{i}"));
    g.table(false, &c1.1, &["HasValue"]);
    unread_objs.push(c1.0.clone());
    let n = g.num();
    g.base += &format!(
        "page {n} \"{}\"\n{{\n    layout {{ area(Content) {{ field(\"ZC{i}\"; ZV{i}.HasValue) {{ }} }} }}\n    var\n        ZV{i}: Record ZNS./* c */ \"{}\";\n}}\n\n",
        c1.0, c1.1
    );
    i += 1;
    let c2 = (format!("ZCR{i}"), format!("ZCT{i}"));
    g.table(false, &c2.1, &["Code"]);
    let ch2 = format!("ZCH{i}");
    g.table(false, &ch2, &["Code"]);
    let (n1, n2) = (g.num(), g.num());
    g.base += &format!(
        "page {n1} \"ZCL{i}\"\n{{\n    SourceTable = \"{}\";\n}}\n\n",
        c2.1
    );
    g.base += &format!(
        "page {n2} \"{}\"\n{{\n    SourceTable = \"{ch2}\";\n    actions {{ area(Processing) {{ action(\"ZCA{i}\") {{ RunObject = page /* c */ \"ZCL{i}\"; RunPageLink = Code = field(Code); }} }} }}\n}}\n\n",
        c2.0
    );
    i += 1;
    let c3 = (format!("ZCK{i}"), format!("ZCU{i}"));
    g.table(false, &c3.1, &["Code"]);
    let ch3 = format!("ZCH{i}");
    g.table(false, &ch3, &["Code"]);
    unread_objs.push(c3.0.clone());
    let (n1, n2) = (g.num(), g.num());
    g.base += &format!(
        "page {n1} \"ZCM{i}\"\n{{\n    SourceTable = ZNS./* c */ \"{}\";\n}}\n\n",
        c3.1
    );
    g.base += &format!(
        "page {n2} \"{}\"\n{{\n    SourceTable = \"{ch3}\";\n    actions {{ area(Processing) {{ action(\"ZCB{i}\") {{ RunObject = page \"ZCM{i}\"; RunPageLink = Code = field(Code); }} }} }}\n}}\n\n",
        c3.0
    );
    assert!(i >= 140, "the generator's cases: {i}");

    // The three workspaces.
    let lib = DEP_LIB_AL_FOR_TEST;
    // Every generated object is in namespace `ZNS` (so `ZNS."T"` is valid AL);
    // the extra files carry their own.
    let base = format!("namespace ZNS;\n\n{}", g.base);
    let write_base = |dir: &Path| {
        dd::write_own_lib(dir, &base, lib);
        for (f, text) in &g.base_files {
            std::fs::write(dir.join("src").join(f), text).unwrap();
        }
    };
    let complete = tempfile::tempdir().unwrap();
    write_base(complete.path());
    let missing = tempfile::tempdir().unwrap();
    write_base(missing.path());
    let app = std::fs::read_to_string(missing.path().join("app.json")).unwrap();
    let app = app.replacen(
        "\"dependencies\":[",
        "\"dependencies\":[{\"id\":\"16316316-0000-4000-8000-0000000001eb\",\"name\":\"ZG Missing\",\"publisher\":\"DR\",\"version\":\"1.0.0.0\"},",
        1,
    );
    assert!(
        app.contains("ZG Missing"),
        "fixture: the package is declared"
    );
    std::fs::write(missing.path().join("app.json"), app).unwrap();
    let completed = tempfile::tempdir().unwrap();
    write_base(completed.path());
    std::fs::write(
        completed.path().join("src/Completion.al"),
        format!("namespace ZNS;\n\n{}", g.completion),
    )
    .unwrap();
    // Prefixed: a completion file may share its case's base file name.
    for (f, text) in &g.completion_files {
        std::fs::write(completed.path().join("src").join(format!("C_{f}")), text).unwrap();
    }
    let target = |dir: &Path| {
        let inputs = al_sem::program::inputs::WorkspaceInputs::read(dir, &Default::default());
        let needs = al_sem::engine::batch::job::ViewNeeds {
            declared_refs: true,
            ..al_sem::engine::batch::job::ViewNeeds::MODEL
        };
        al_sem::engine::gate::run::AnalysisTarget::build_needs(&inputs, false, false, needs, "t")
            .expect("target")
    };
    let (tc, tm, tx) = (
        target(complete.path()),
        target(missing.path()),
        target(completed.path()),
    );
    let (mc, mm, mx) = (tc.resolved(), tm.resolved(), tx.resolved());
    assert!(
        !mc.dependency_package_not_loaded && mm.dependency_package_not_loaded,
        "fixture: only the second workspace misses a package"
    );
    let mut asks: Vec<(String, String)> = Vec::new();
    let mut ids: std::collections::HashMap<String, String> = Default::default();
    for tn in &g.asks {
        let number = g.ask_numbers.get(tn).copied();
        let t = mc
            .workspace
            .tables
            .iter()
            .find(|t| {
                !t.is_extension_stub
                    && name_key(&t.name) == name_key(tn)
                    && number.is_none_or(|n| t.table_number == n)
            })
            .unwrap_or_else(|| panic!("fixture: table {tn}"));
        ids.insert(tn.clone(), t.id.clone());
        for f in &t.fields {
            asks.push((tn.clone(), f.name.clone()));
        }
    }
    let (ac, am, ax) = (
        answers(mc, &asks, &ids),
        answers(mm, &asks, &ids),
        answers(mx, &asks, &ids),
    );
    let rows = |a: &Answers| a.values().map(|r| r.len()).sum::<usize>();
    // Rows by reason ("" a match), for the fixture checks' messages.
    let by_reason = |a: &Answers| {
        let mut m: std::collections::BTreeMap<&str, usize> = Default::default();
        for (r, _) in a.values().flat_map(|r| r.values()) {
            *m.entry(r.unwrap_or("")).or_default() += 1;
        }
        m
    };
    assert!(
        rows(&ac) > 50 && rows(&am) > 50 && rows(&ax) > 50,
        "fixture: rows {} / {} / {}; loaded {:?}; missing {:?}; completed {:?}; asks {}",
        rows(&ac),
        rows(&am),
        rows(&ax),
        by_reason(&ac),
        by_reason(&am),
        by_reason(&ax),
        asks.len()
    );

    let mut bad: Vec<String> = Vec::new();
    let empty = Default::default();
    let reason = |a: &Answers, ask: &(String, String), row: &RowKey| {
        a.get(ask).and_then(|r| r.get(row)).map(|(c, _)| *c)
    };
    for (ask, rc) in &ac {
        let rm = am.get(ask).unwrap_or(&empty);
        for (row, (r, _)) in rc {
            if *r == Some("field-list-incomplete") {
                bad.push(format!(
                    "(a) {ask:?} {row:?}: field-list-incomplete with every package loaded"
                ));
            }
            if r.is_none() && !rm.contains_key(row) {
                bad.push(format!(
                    "(c) {ask:?} {row:?}: confirmed loaded, gone with a package missing"
                ));
            }
        }
    }
    for (ask, rm) in &am {
        for (row, (r, _)) in rm {
            if r.is_some() {
                continue;
            }
            if reason(&ac, ask, row) != Some(None) {
                bad.push(format!(
                    "(b) {ask:?} {row:?}: confirmed with a package missing, {:?} loaded",
                    reason(&ac, ask, row)
                ));
            }
            if reason(&ax, ask, row) != Some(None) {
                bad.push(format!(
                    "(s) {ask:?} {row:?}: confirmed with a package missing, {:?} completed",
                    reason(&ax, ask, row)
                ));
            }
        }
    }
    // (d): a row confirmed in the completed workspace, for a table of the
    // base (every asked table is), is still there with the package missing:
    // a missing package never drops a true reference (review Fable r7).
    for (ask, rx) in &ax {
        let rm = am.get(ask).unwrap_or(&empty);
        for (row, (r, _)) in rx {
            if r.is_none() && !rm.contains_key(row) {
                bad.push(format!(
                    "(d) {ask:?} {row:?}: confirmed completed, gone with a package missing"
                ));
            }
        }
    }
    for (label, a) in [("loaded", &ac), ("missing", &am), ("completed", &ax)] {
        // (p)
        let on = |tn: &str, obj: String| -> Vec<Option<&str>> {
            a.get(&(tn.to_string(), "Code".to_string()))
                .into_iter()
                .flatten()
                .filter(|(row, _)| row.0 == obj)
                .map(|(_, (r, _))| *r)
                .collect()
        };
        for (i, want) in &arm_cases {
            let got = on(&format!("ZLI{i}"), format!("ZLH{i}"));
            if got != [*want] {
                bad.push(format!("(p) {label} case {i}: {got:?}, want [{want:?}]"));
            }
            // (o): a page only a sibling arm runs, or none runs, links nothing.
            let other = on(&format!("ZLOI{i}"), format!("ZLH{i}"));
            if !other.is_empty() {
                bad.push(format!(
                    "(o) {label} case {i}: {other:?} for the other page"
                ));
            }
        }
        // (k): a `SourceTable` with a comment inside stays a candidate; the
        // relation, whose comment is trivia, confirms (a package missing may
        // add a table named `Code`, its last segment).
        let (ci, hc) = &comment_case;
        let got = on(hc, format!("ZCM{ci}"));
        if got != [Some("table-not-resolved")] {
            bad.push(format!(
                "(k) {label} column: {got:?}, want table-not-resolved"
            ));
        }
        let got = on(hc, format!("ZCR{ci}"));
        let want = if label == "missing" {
            Some("field-list-incomplete")
        } else {
            None
        };
        if got != [want] {
            bad.push(format!("(k) {label} relation: {got:?}, want [{want:?}]"));
        }
        // (u): a commented host may be any table, so it may have the field
        // `V`: the global's `V.HasValue` is never confirmed (it shadows), and
        // a loaded host's own `V` keeps its row; both `table-not-resolved`
        // (review sol r8, finding 1).
        let on_f = |tn: &str, f: &str, obj: String| -> Vec<Option<&str>> {
            a.get(&(tn.to_string(), f.to_string()))
                .into_iter()
                .flatten()
                .filter(|(row, _)| row.0 == obj)
                .map(|(_, (r, _))| *r)
                .collect()
        };
        for (i, gname, hn, v, s) in &commented_hosts {
            let got = on_f(gname, "HasValue", format!("ZPG{i}"));
            if got != [Some("table-not-resolved")] {
                bad.push(format!(
                    "(u) {label} case {i} ({s:?}) global: {got:?}, want table-not-resolved"
                ));
            }
            if matches!(s, Seg::Loaded) {
                let got = on_f(hn, v, format!("ZPG{i}"));
                if got != [Some("table-not-resolved")] {
                    bad.push(format!(
                        "(u) {label} case {i} host: {got:?}, want table-not-resolved"
                    ));
                }
            }
        }
        // (z): a dotted digits segment is a name: the table numbered so never
        // gets a row; the table named so, when loaded, confirms.
        for (i, x, nx, named_loaded) in &numeric_cases {
            let got = on(x, format!("ZQN{i}"));
            if !got.is_empty() {
                bad.push(format!(
                    "(z) {label} case {i}: {got:?} for the table numbered {nx}"
                ));
            }
            if *named_loaded {
                let got = on(nx, format!("ZQN{i}"));
                if got != [None] {
                    bad.push(format!(
                        "(z) {label} case {i}: {got:?} for the table named {nx}"
                    ));
                }
            }
        }
        // (y): a host set in some builds only: both asks are
        // `source-table-differs-by-arm` candidates, in every workspace.
        for (obj, hn, gname, v) in &absent_cases {
            for (t, f) in [(gname, "HasValue"), (hn, v.as_str())] {
                let got = on_f(t, f, obj.clone());
                if got != [Some("source-table-differs-by-arm")] {
                    bad.push(format!(
                        "(y) {label} {obj} ({t}, {f}): {got:?}, want source-table-differs-by-arm"
                    ));
                }
            }
        }
        // (x1) a number never reads the table named so; (x2) a page number
        // never the page named so.
        let got = on(&x1.1, x1.0.clone());
        if !got.is_empty() {
            bad.push(format!(
                "(x1) {label}: {got:?} for the table named {}",
                x1.1
            ));
        }
        let got = on(&x2.1, x2.0.clone());
        if got != [None] {
            bad.push(format!(
                "(x2) {label}: {got:?} for page's table, want [None]"
            ));
        }
        let got = on(&x2.2, x2.0.clone());
        if !got.is_empty() {
            bad.push(format!("(x2) {label}: {got:?} for the named page's table"));
        }
        // (h) a host field in some builds only: both asks are candidates.
        for (obj, hn, gname, v) in &cond_field_cases {
            for (t, f) in [(gname, "HasValue"), (hn, v.as_str())] {
                let got = on_f(t, f, obj.clone());
                if got != [Some("host-field-differs-by-arm")] {
                    bad.push(format!(
                        "(h) {label} {obj} ({t}, {f}): {got:?}, want host-field-differs-by-arm"
                    ));
                }
            }
        }
        // (v1) a qualified target of another namespace never reads the loaded
        // table of that name.
        let got = on_f(&v1.1, "Amount", v1.0.clone());
        if !got.is_empty() {
            bad.push(format!("(v1) {label}: {got:?} for {}", v1.1));
        }
        // (v3), (v4) a qualified host or `Record` type of another namespace
        // never reads the loaded table of that name.
        let got = on(&v3.1, v3.0.clone());
        if !got.is_empty() {
            bad.push(format!("(v3) {label}: {got:?} for {}", v3.1));
        }
        let got = on_f(&v4.1, "HasValue", v4.0.clone());
        if !got.is_empty() {
            bad.push(format!("(v4) {label}: {got:?} for {}", v4.1));
        }
        // (v2) an unqualified name a missing package's own-namespace table
        // would take.
        let want: Vec<Option<&str>> = match label {
            "loaded" => vec![None],
            "missing" => vec![Some("namespace-not-decided")],
            _ => vec![],
        };
        let got = on(&v2.1, v2.0.clone());
        if got != want {
            bad.push(format!("(v2) {label}: {got:?}, want {want:?}"));
        }
        // (e1), (e2) an extension by number reads its base; (e3) one of
        // another namespace's table never the loaded one.
        for obj in [&e.0, &e.2] {
            let got = on(&e.1, obj.clone());
            if got != [None] {
                bad.push(format!("(e) {label} {obj}: {got:?}, want [None]"));
            }
        }
        let got = on(&e3.1, e3.0.clone());
        if !got.is_empty() {
            bad.push(format!("(e3) {label}: {got:?} for {}", e3.1));
        }
        // (q1) a linked page with no rows keeps its qualified source table.
        let got = on(&q1.1, q1.0.clone());
        if got != [None] {
            bad.push(format!("(q1) {label}: {got:?}, want [None]"));
        }
        // (q2) an uncertain linked page neither confirms nor rules out.
        let want: Vec<Option<&str>> = match label {
            "loaded" => vec![],
            "missing" => vec![Some("namespace-not-decided")],
            _ => vec![None],
        };
        let got = on(&q2.1, q2.0.clone());
        if got != want {
            bad.push(format!("(q2) {label}: {got:?}, want {want:?}"));
        }
        // (q3) a table of a namespace the file does not see is never it;
        // (q3b) one its `using` sees is, certain only with every package.
        let got = on(&q3.1, q3.0.clone());
        if !got.is_empty() {
            bad.push(format!("(q3) {label}: {got:?} for {}", q3.1));
        }
        let want: Vec<Option<&str>> = match label {
            "missing" => vec![Some("namespace-not-decided")],
            _ => vec![None],
        };
        let got = on(&q3b.1, q3b.0.clone());
        if got != want {
            bad.push(format!("(q3b) {label}: {got:?}, want {want:?}"));
        }
        // (q4) a host an extension by number gives `V`: the host binds.
        let got = on_f(&q4.1, "HasValue", q4.0.clone());
        if !got.is_empty() {
            bad.push(format!("(q4) {label}: {got:?}, want no row"));
        }
        // (q4b) an extension the merge placed nowhere may give the host `V`.
        let got = on_f(&q4b.1, "HasValue", q4b.0.clone());
        if got != [Some("extension-base-not-decided")] {
            bad.push(format!(
                "(q4b) {label}: {got:?}, want extension-base-not-decided"
            ));
        }
        // (q8) a `using` some builds have: never a match.
        let got = on(&q8.1, q8.0.clone());
        if got != [Some("namespace-not-decided")] {
            bad.push(format!("(q8) {label}: {got:?}, want namespace-not-decided"));
        }
        let arms = Some("host-field-differs-by-arm");
        // (q17) under `#pragma implicitwith disable`: the global's field.
        let got = on_f(&q17.2, "HasValue", q17.0.clone());
        if got != [None] {
            bad.push(format!("(q17) {label} global: {got:?}, want [None]"));
        }
        let got = on_f(&q17.1, &q17.3, q17.0.clone());
        if !got.is_empty() {
            bad.push(format!("(q17) {label} host: {got:?}, want no row"));
        }
        // (q18) field `Access`: Internal a match, Local no row, Protected a
        // candidate; in an arm, Internal a match, Local a candidate.
        for (f, want) in [
            ("ZN", vec![None]),
            ("ZL", vec![]),
            ("ZR", vec![Some("access-not-decided")]),
            ("ZQ", vec![None]),
            ("ZS", vec![Some("access-not-decided")]),
        ] {
            let got = on_f(&q18.1, f, q18.0.clone());
            if got != want {
                bad.push(format!("(q18) {label} {f}: {got:?}, want {want:?}"));
            }
        }
        // (q15) a table renamed per arm: both arms' columns are matches.
        let got = on(&q15.1, q15.0.clone());
        if got != [None, None] {
            bad.push(format!("(q15) {label}: {got:?}, want [None, None]"));
        }
        // (q16) two different extensions' fields under one number.
        for q in &q16s {
            for (t, f) in [(&q.2, "HasValue"), (&q.1, q.3.as_str())] {
                let got = on_f(t, f, q.0.clone());
                if got != [arms] {
                    bad.push(format!("(q16) {label} ({t}, {f}): {got:?}, want {arms:?}"));
                }
            }
        }
        // (q11) every name of a number an extension declares in two arms.
        for q in &q11s {
            for (t, f) in [(&q.2, "HasValue"), (&q.1, q.3.as_str())] {
                let got = on_f(t, f, q.0.clone());
                if got != [arms] {
                    bad.push(format!("(q11) {label} ({t}, {f}): {got:?}, want {arms:?}"));
                }
            }
        }
        // (q12) a bare name whose other binding is a built-in or a procedure.
        for q in &q12s {
            let got = on_f(&q.1, &q.2, q.0.clone());
            if got != [arms] {
                bad.push(format!("(q12) {label} ({}): {got:?}, want {arms:?}", q.2));
            }
        }
        // (q13) a table declared per arm, either order: the global's column.
        for q in &q13s {
            let got = on_f(&q.2, "HasValue", q.0.clone());
            if got != [arms] {
                bad.push(format!("(q13) {label} ({}): {got:?}, want {arms:?}", q.1));
            }
        }
        // (q14) an inherited `protected var` over a host field in an arm: the
        // host's field never confirmed; the variable's table (a type the
        // extension cannot see) a candidate, never dropped.
        let got = on_f(&q14.1, &q14.3, q14.0.clone());
        if got != [arms] {
            bad.push(format!("(q14) {label} host: {got:?}, want {arms:?}"));
        }
        let got = on_f(&q14.2, "HasValue", q14.0.clone());
        if !matches!(got.as_slice(), [Some(_)]) {
            bad.push(format!("(q14) {label} variable: {got:?}, want a candidate"));
        }
        // (q9) a host field from an extension in an `#if` arm: both asks.
        for (t, f) in [(&q9.2, "HasValue"), (&q9.1, q9.3.as_str())] {
            let got = on_f(t, f, q9.0.clone());
            if got != [Some("host-field-differs-by-arm")] {
                bad.push(format!(
                    "(q9) {label} ({t}, {f}): {got:?}, want host-field-differs-by-arm"
                ));
            }
        }
        // (q10) a bare name over a host field in an arm, with a global.
        let got = on_f(&q10.1, &q10.2, q10.0.clone());
        if got != [Some("host-field-differs-by-arm")] {
            bad.push(format!(
                "(q10) {label}: {got:?}, want host-field-differs-by-arm"
            ));
        }
        // (q7) a field an extension of a missing namespace's table lent the
        // loaded table of its name: never a match while the package is missing.
        if label == "missing" {
            let got = on_f(&q7.1, &q7.2, q7.0.clone());
            if got != [Some("extension-base-not-decided")] {
                bad.push(format!(
                    "(q7) {label}: {got:?}, want extension-base-not-decided"
                ));
            }
        }
        // (q5) a split field header, either order: both asks.
        for q5 in &q5s {
            for (t, f) in [(&q5.2, "HasValue"), (&q5.1, q5.3.as_str())] {
                let got = on_f(t, f, q5.0.clone());
                if got != [Some("host-field-differs-by-arm")] {
                    bad.push(format!(
                        "(q5) {label} ({t}, {f}): {got:?}, want host-field-differs-by-arm"
                    ));
                }
            }
        }
        // (q6) a conditional primary key: never a match.
        for f in ["Id", "Code"] {
            let got = on_f(&q6.1, f, q6.0.clone());
            if got != [Some("relation-key-field-not-decided")] {
                bad.push(format!(
                    "(q6) {label} {f}: {got:?}, want relation-key-field-not-decided"
                ));
            }
        }
        // (hq) a quoted variable name: the host field binds.
        let got = on_f(&hq.1, &hq.3, hq.0.clone());
        if got != [None] {
            bad.push(format!("(hq) {label} host: {got:?}, want [None]"));
        }
        let got = on_f(&hq.2, "HasValue", hq.0.clone());
        if !got.is_empty() {
            bad.push(format!("(hq) {label} global: {got:?}, want no row"));
        }
        // (d1)-(d4) a dataitem's table in each spelling.
        for (obj, dt, want) in &dataitem_cases {
            let got = on(dt, obj.clone());
            if got != [*want] {
                bad.push(format!("(d) {label} {obj}: {got:?}, want [{want:?}]"));
            }
        }
        // (p2) a qualified part.
        for (obj, pt, want) in &part_cases {
            let got = on(pt, obj.clone());
            if got != [*want] {
                bad.push(format!("(pt) {label} {obj}: {got:?}, want [{want:?}]"));
            }
        }
        // (c1)-(c3) a comment inside a `Record` type, a `RunObject`, a linked
        // page's `SourceTable`.
        for (t, f, obj, want) in [
            (&c1.1, "HasValue", &c1.0, "table-not-resolved"),
            (&c2.1, "Code", &c2.0, "linked-page-not-resolved"),
            (&c3.1, "Code", &c3.0, "table-not-resolved"),
        ] {
            let got = on_f(t, f, obj.clone());
            if got != [Some(want)] {
                bad.push(format!("(c) {label} {obj}: {got:?}, want {want}"));
            }
        }
        // (r) a request page's column confirms in every form; (m) an arm
        // resolving nowhere leaves the other arm's table a candidate.
        for (i, rn) in &request_cases {
            let got = on(rn, format!("ZRP{i}"));
            if got != [None] {
                bad.push(format!("(r) {label} case {i}: {got:?}, want [None]"));
            }
        }
        for (i, an) in &multi_cases {
            let got = on(an, format!("ZMP{i}"));
            if got != [Some("source-table-differs-by-arm")] {
                bad.push(format!(
                    "(m) {label} case {i}: {got:?}, want source-table-differs-by-arm"
                ));
            }
        }
        // (t)
        for ((tn, fname), rs) in a {
            for (row, (r, tables)) in rs {
                // (q): a candidate names tables, never a reference's text:
                // not wrapped in quotes and no doubled one (a logical name may
                // hold a single `"`, even last: the escaped form's `ZT4 "Q"`).
                if tables.iter().any(|t| {
                    (t.len() > 1 && t.starts_with('"') && t.ends_with('"')) || t.contains("\"\"")
                }) {
                    bad.push(format!(
                        "(q) {label} ({tn}, {fname}) {row:?}: {r:?} names {tables:?}"
                    ));
                }
                if r.is_some()
                    && !tables.is_empty()
                    && !tables.iter().any(|t| name_key(t) == name_key(tn))
                {
                    bad.push(format!(
                        "(t) {label} ({tn}, {fname}) {row:?}: {r:?} names {tables:?}"
                    ));
                }
                // (w): every generated reference but the commented ones (k),
                // (u) is one name or number, and a name that resolves nowhere
                // is not the asked table.
                if label == "loaded"
                    && *r == Some("table-not-resolved")
                    && row.0 != format!("ZCM{}", comment_case.0)
                    && !commented_hosts
                        .iter()
                        .any(|c| row.0 == format!("ZPG{}", c.0))
                    && !unread_objs.contains(&row.0)
                {
                    bad.push(format!(
                        "(w) ({tn}, {fname}) {row:?}: table-not-resolved for a reference lookup reads"
                    ));
                }
            }
        }
        // (n): a case's rows, by the asked table's role and the asked field's.
        let signature = |obj: &str, tn: &str, fname: &str, var: &str| {
            let mut s: Vec<(&str, String, &str, Option<&str>)> = Vec::new();
            for ((t, f), rs) in a {
                let role = if t == tn {
                    "T"
                } else if t == fname {
                    "F"
                } else {
                    continue;
                };
                // A field name is logical, the case's as written.
                let frole = if name_key(f) == name_key(fname) {
                    "F".to_string()
                } else if !var.is_empty() && f == var {
                    "V".to_string()
                } else {
                    f.clone()
                };
                for (row, (r, _)) in rs {
                    if row.0 == obj {
                        s.push((role, frole.clone(), row.2, *r));
                    }
                }
            }
            s.sort();
            s
        };
        let mut by_key: std::collections::BTreeMap<&str, Vec<(i32, Vec<_>)>> = Default::default();
        for (key, i, obj, tn, fname, var) in &cases {
            by_key
                .entry(key.as_str())
                .or_default()
                .push((*i, signature(obj, tn, fname, var)));
        }
        for (key, sigs) in &by_key {
            for (i, s) in &sigs[1..] {
                if *s != sigs[0].1 {
                    bad.push(format!(
                        "(n) {label} {key}: case {i} {s:?} differs from case {} {:?}",
                        sigs[0].0, sigs[0].1
                    ));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} violations:\n{}",
        bad.len(),
        bad.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// Review sol r8 / Fable r8: Fable's probes (`a.al` compiles with alc
/// 18.0.41; `b.al`'s `W1` is valid AL only with `X` defined), expected rows
/// stated by hand:
/// - (1) `SourceTable = Probe.Ns./* c */ "P Host"` (not one name) with a
///   global `Pic: Record "P Glob"`: the column `Pic.HasValue` may be the
///   host's `Pic`, so it is a candidate for both asks, never a confirmed
///   `"P Glob".HasValue`; the clean page binds the host's `Pic`.
/// - (2) `TableRelation = "50100".Code` names the table NAMED "50100", never
///   the table numbered 50100 ("P Host").
/// - (3) `RunObject = #if X page "P Clean" #endif ;`: a build runs no page, so
///   the link is `linked-page-differs-by-arm`.
#[test]
fn review_r8_probes() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        r#"{"id":"16316316-0000-4000-8000-0000000008a8","name":"R8 Probe","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem"}"#,
    )
    .unwrap();
    std::fs::write(d.path().join("src/a.al"), R8_A).unwrap();
    std::fs::write(d.path().join("src/b.al"), R8_B).unwrap();
    let holders = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = rows(p)
            .iter()
            .filter(|r| r["role"] == "primary")
            .map(|r| {
                (
                    r["holder"].as_str().unwrap_or("").to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        v.sort();
        v
    };
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    // (1)
    let p = touches(d.path(), "P Glob", "HasValue", &[]);
    assert_eq!(holders(&p), [s("C1", "table-not-resolved")], "{p}");
    let p = touches(d.path(), "P Host", "Pic", &[]);
    assert_eq!(
        holders(&p),
        [s("C1", "table-not-resolved"), s("D1", "")],
        "{p}"
    );
    // (2), (3), and the probe's `Rec.Code` columns.
    let p = touches(d.path(), "P Host", "Code", &[]);
    assert_eq!(
        holders(&p),
        [
            s("C2", "table-not-resolved"),
            s("D2", ""),
            s("W1", "linked-page-differs-by-arm")
        ],
        "{p}"
    );
}

/// Fable r9: a table whose name holds a quote (`"Q ""X"" T"`, compiles with
/// alc 18.0.41, probe `r9-probe/b.al`, beside r8's `a.al`). Its dotted
/// references arrive with the inner quote doubled; read by key, each is a
/// match, as the page column on it is. Expected rows stated by hand.
#[test]
fn review_r9_probes() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        r#"{"id":"16316316-0000-4000-8000-0000000009a9","name":"R9 Probe","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem"}"#,
    )
    .unwrap();
    std::fs::write(d.path().join("src/a.al"), R8_A).unwrap();
    std::fs::write(d.path().join("src/b.al"), R9_B).unwrap();
    let holders = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = rows(p)
            .iter()
            .filter(|r| r["role"] == "primary")
            .map(|r| {
                (
                    r["holder"].as_str().unwrap_or("").to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        v.sort();
        v
    };
    let s = |a: &str| (a.to_string(), String::new());
    // `TableRelation = "Q ""X"" T".Code`, the relation to the table alone
    // (its one-field key), the sum's filter `Code`, and the page column. C2
    // (r8's page whose `SourceTable` holds a comment) is a candidate for
    // every table's `Code`: the spec's rule for a host that is not one name.
    let p = touches(d.path(), "Q \"X\" T", "Code", &[]);
    assert_eq!(
        holders(&p),
        [
            ("C2".to_string(), "table-not-resolved".to_string()),
            s("H1"),
            s("QRel"),
            s("QRel2"),
            s("QSum")
        ],
        "{p}"
    );
    // The sum's source.
    let p = touches(d.path(), "Q \"X\" T", "Amt", &[]);
    assert_eq!(holders(&p), [s("QSum")], "{p}");
}

/// Fable r10: extensions naming their base by number (`extends 50140`,
/// `extends 50122`; both compile with alc 18.0.41, probes `r10-probe/c.al`,
/// `d.al`). The base's fields are read through them like through an
/// extension by name. Expected rows stated by hand.
#[test]
fn review_r10_probes() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        r#"{"id":"16316316-0000-4000-8000-000000000a10","name":"R10 Probe","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem"}"#,
    )
    .unwrap();
    std::fs::write(d.path().join("src/c.al"), R10_C).unwrap();
    std::fs::write(d.path().join("src/d.al"), R10_D).unwrap();
    let holders = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = rows(p)
            .iter()
            .filter(|r| r["role"] == "primary")
            .map(|r| {
                (
                    r["holder"].as_str().unwrap_or("").to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        v.sort();
        v
    };
    let s = |a: &str| (a.to_string(), String::new());
    // `d.al`: a relation's `where(Ref = field(Code))` on each extension of
    // "F Base", one by number, one by name: both read "F Base".Code.
    let p = touches(d.path(), "F Base", "Code", &[]);
    assert_eq!(holders(&p), [s("FRel"), s("FRelN")], "{p}");
    // `c.al`: the page's column, the relation to the table alone (its key),
    // and the page extension by number's `Rec.Code`; its `Rec.Ref`.
    let p = touches(d.path(), "E Base", "Code", &[]);
    assert_eq!(holders(&p), [s("B1"), s("ERel"), s("X2")], "{p}");
    let p = touches(d.path(), "E Base", "Ref", &[]);
    assert_eq!(holders(&p), [s("X1")], "{p}");
}

/// Fable r11's probes (`r11-probe/`; each compiles with alc 18.0.41, the
/// `Item` twins only across apps), expected rows stated by hand:
/// - `h.al`: a conditional host field (both asks `host-field-differs-by-arm`);
///   a qualifier of another namespace (`Vendor.Inventory."H Glob"`) gives no
///   row, the right one (`Probe.Ns."H Glob"`) confirms.
/// - `l.al` + `v.al`: a linked page with no rows, `SourceTable =
///   Vendor.Item`, in `Local` (which holds an `Item` too): the link reads
///   `Vendor.Item` (table 50150), never `Local.Item` (50151).
/// - `m.al`: an extension by number gives `"M Base"` a `Pic` (the merge binds
///   a number since ENG-194/ENG-218): the host field binds, the global's
///   `Pic.HasValue` gives no row.
#[test]
fn review_r11_probes() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        r#"{"id":"16316316-0000-4000-8000-000000000a11","name":"R11 Probe","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem"}"#,
    )
    .unwrap();
    for (f, text) in [
        ("h.al", R11_H),
        ("l.al", R11_L),
        ("v.al", R11_V),
        ("m.al", R11_M),
    ] {
        std::fs::write(d.path().join("src").join(f), text).unwrap();
    }
    let holders = |p: &Value| -> Vec<(String, String, String)> {
        let mut v: Vec<(String, String, String)> = rows(p)
            .iter()
            .filter(|r| r["role"] == "primary")
            .map(|r| {
                (
                    r["holder"].as_str().unwrap_or("").to_string(),
                    r["kind"].as_str().unwrap_or("").to_string(),
                    r["candidate"]["reason"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        v.sort();
        v
    };
    let s = |h: &str, k: &str, c: &str| (h.to_string(), k.to_string(), c.to_string());
    let arms = "host-field-differs-by-arm";
    let p = touches(d.path(), "H Glob", "HasValue", &[]);
    assert_eq!(holders(&p), [s("C1", "column", arms)], "{p}");
    let p = touches(d.path(), "H Host", "Pic", &[]);
    assert_eq!(holders(&p), [s("C1", "column", arms)], "{p}");
    let p = touches(d.path(), "H Glob", "Amount", &[]);
    assert_eq!(holders(&p), [s("S2", "calc-formula-source", "")], "{p}");
    let p = touches(d.path(), "H Glob", "Code", &[]);
    assert_eq!(
        holders(&p),
        [
            s("R2", "table-relation-target", ""),
            s("R3", "table-relation-target", ""),
            s("S2", "calc-formula-filter", "")
        ],
        "{p}"
    );
    // The link filter of each action reads the linked page's table; the link
    // value the host page's (`Local.Item`).
    let p = touches(d.path(), "50150", "Code", &[]);
    assert_eq!(
        holders(&p),
        [
            s("A1", "link-filter", ""),
            s("A2", "link-filter", ""),
            s("R1", "column", "")
        ],
        "{p}"
    );
    let p = touches(d.path(), "50151", "Code", &[]);
    assert_eq!(
        holders(&p),
        [s("A1", "link-value", ""), s("A2", "link-value", "")],
        "{p}"
    );
    // The extension by number gives `"M Base"` its `Pic`, so the host field
    // binds `Pic.HasValue` and the global gives no row.
    let p = touches(d.path(), "M Glob", "HasValue", &[]);
    assert!(holders(&p).is_empty(), "{p}");
    let p = touches(d.path(), "M Base", "Pic", &[]);
    assert_eq!(holders(&p), [s("C1", "column", "")], "{p}");
}

/// A one-app workspace of `files` (no dependency, every package loaded).
fn r12_ws(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        r#"{"id":"16316316-0000-4000-8000-000000000a12","name":"R12 Probe","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem"}"#,
    )
    .unwrap();
    for (f, text) in files {
        std::fs::write(d.path().join("src").join(f), text).unwrap();
    }
    d
}

/// Every row of `p` (any role) as (object, holder, kind, candidate reason;
/// "" a match), sorted.
fn r12_rows(p: &Value) -> Vec<(String, String, String, String)> {
    let mut v: Vec<(String, String, String, String)> = rows(p)
        .iter()
        .map(|r| {
            let s = |x: &Value| x.as_str().unwrap_or("").to_string();
            (
                s(&r["object"]),
                s(&r["holder"]),
                s(&r["kind"]),
                s(&r["candidate"]["reason"]),
            )
        })
        .collect();
    v.sort();
    v
}

/// Review sol r12 and Fable r12's adversarial pass: each probe compiles with
/// alc 18.0.41 (`/work/.al-sem/tools-notes/eng163/r12-probe/`, `adv-r12/`).
/// - `s.al`, in both header orders: a split field header named `Pic` in one
///   arm only; the global `Pic`'s `Pic.HasValue` and the host's `Pic` are
///   both `host-field-differs-by-arm`, never a confirm.
/// - `e1.al`: a table extension in an `#if` arm gives the host `Pic`: the
///   same pair; a bare column `Flag` whose host field is in an arm, with a
///   global `Flag`: `host-field-differs-by-arm`, not a confirm.
/// - `t1.al`: a table declared once per arm, one with `Pic`: never a confirm
///   of the host's `Pic`, never the global dropped.
#[test]
fn review_r12_probes() {
    let arms = "host-field-differs-by-arm";
    let r = |o: &str, h: &str, k: &str, c: &str| {
        (o.to_string(), h.to_string(), k.to_string(), c.to_string())
    };
    for (label, text) in [
        ("Other first", R12_S.to_string()),
        (
            "Pic first",
            R12_S
                .replacen("field(2; Other; Media)", "field(2; Tmp; Media)", 1)
                .replacen("field(2; Pic; Media)", "field(2; Other; Media)", 1)
                .replacen("field(2; Tmp; Media)", "field(2; Pic; Media)", 1),
        ),
    ] {
        assert_eq!(text.matches("field(2; Pic; Media)").count(), 1, "{label}");
        let d = r12_ws(&[("s.al", &text)]);
        let page = "Page \"S Page\"";
        let p = touches(d.path(), "S Glob", "HasValue", &[]);
        assert_eq!(
            r12_rows(&p),
            [r(page, "C1", "column", arms)],
            "{label}: {p}"
        );
        let p = touches(d.path(), "S Host", "Pic", &[]);
        assert_eq!(
            r12_rows(&p),
            [r(page, "C1", "column", arms)],
            "{label}: {p}"
        );
    }
    let d = r12_ws(&[("e1.al", R12_E1)]);
    let page = "Page \"U Page\"";
    let p = touches(d.path(), "U Glob", "HasValue", &[]);
    assert_eq!(r12_rows(&p), [r(page, "C1", "column", arms)], "{p}");
    let p = touches(d.path(), "U Host", "Pic", &[]);
    assert_eq!(r12_rows(&p), [r(page, "C1", "column", arms)], "{p}");
    let p = touches(d.path(), "U Host", "Flag", &[]);
    assert_eq!(r12_rows(&p), [r(page, "C2", "column", arms)], "{p}");
    let d = r12_ws(&[("t1.al", R12_T1)]);
    for (t, f) in [("T Glob", "HasValue"), ("50100", "Pic")] {
        let p = touches(d.path(), t, f, &[]);
        let got = r12_rows(&p);
        let c1: Vec<_> = got.iter().filter(|x| x.1 == "C1").collect();
        assert!(
            c1.len() == 1 && !c1[0].3.is_empty(),
            "{t}.{f}: the column is a candidate, never a confirm or dropped: {got:?}"
        );
    }
    // Sol r13, finding 1: the arms reversed (`Pic` in the FIRST copy, the
    // lookups index the last): the global's column is still not confirmed.
    let reversed = format!(
        "#if X\n{}#else\n{}#endif\n{}",
        R12_T1_WITH_PIC, R12_T1_WITHOUT_PIC, R12_T1_REST
    );
    assert_eq!(
        format!(
            "#if X\n{}#else\n{}#endif\n{}",
            R12_T1_WITHOUT_PIC, R12_T1_WITH_PIC, R12_T1_REST
        ),
        R12_T1,
        "fixture: the parts make `t1.al`"
    );
    let d = r12_ws(&[("t1.al", &reversed)]);
    let page = "Page \"T Page\"";
    let p = touches(d.path(), "T Glob", "HasValue", &[]);
    assert_eq!(
        r12_rows(&p),
        [r(page, "C1", "column", arms)],
        "reversed: {p}"
    );
    // Sol r13, finding 3: a bare `Today` over a host field `Today` only some
    // builds declare: without the field the built-in binds, so never a
    // confirm (no global is involved).
    let d = r12_ws(&[("today.al", R13_TODAY)]);
    let p = touches(d.path(), "Y Host", "Today", &[]);
    assert_eq!(
        r12_rows(&p),
        [r("Page \"Y Page\"", "C1", "column", arms)],
        "{p}"
    );
}

/// Fable r13's probes (`/work/.al-sem/tools-notes/eng163/adv-r13/`, each
/// compiling with alc 18.0.41 in both builds):
/// - `x1.al`: a table extension's `#if`/`#else` fields `Other` and `Pic`
///   share a number: both asks of the column `Pic.HasValue` are candidates.
/// - `p1.al`: a page extension's `Prot.HasValue`, `Prot` the base page's
///   `protected var`, the host field `Prot` in an arm; a bare `Calc` whose
///   other binding is the page's procedure: candidates.
/// - `t1-rev.al`: `t1.al` with the arms reversed, and two whole fields sharing
///   a number in a table: the global's columns are candidates.
#[test]
fn review_r13_probes() {
    let arms = "host-field-differs-by-arm";
    let by_holder = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            r12_rows(p).into_iter().map(|(_, h, _, c)| (h, c)).collect();
        v.sort();
        v
    };
    let hc = |h: &str| (h.to_string(), arms.to_string());
    let d = r12_ws(&[("x1.al", R13_X1)]);
    let p = touches(d.path(), "X Glob", "HasValue", &[]);
    assert_eq!(by_holder(&p), [hc("C1")], "{p}");
    let p = touches(d.path(), "X Host", "Pic", &[]);
    assert_eq!(by_holder(&p), [hc("C1")], "{p}");
    let d = r12_ws(&[("p1.al", R13_P1)]);
    let p = touches(d.path(), "V Host", "Prot", &[]);
    assert_eq!(by_holder(&p), [hc("X1")], "{p}");
    let p = touches(d.path(), "V Host", "Calc", &[]);
    assert_eq!(by_holder(&p), [hc("B2")], "{p}");
    let p = touches(d.path(), "V Glob", "HasValue", &[]);
    let got = by_holder(&p);
    assert!(
        got.iter().any(|(h, _)| h == "X1") && got.iter().all(|(_, c)| !c.is_empty()),
        "the inherited variable's column and the report extension's are candidates: {got:?}"
    );
    let d = r12_ws(&[("t1-rev.al", R13_T1_REV)]);
    let p = touches(d.path(), "T Glob", "HasValue", &[]);
    assert_eq!(by_holder(&p), [hc("C1"), hc("C2")], "{p}");
}

/// Fable r14's probes (`/work/.al-sem/tools-notes/eng163/adv-r14/`, each
/// compiling with alc 18.0.41 in both builds):
/// - `n1.al`: a table named `"New Name"` in one arm and `"Old Name"` in the
///   other (one id), with a page and a relation per arm by each name and a
///   page by number: all five references are matches, and either name
///   selects the table.
/// - `n2.al`: a table extension of the renamed table: the global's column
///   is a candidate (it answered right before r14 too). Since ENG-1201 its
///   reason is the base: a table with another name in another build isn't
///   surely the extension's.
/// - `x2.al`: two different extensions in `#if`/`#else` sharing a field
///   number: both asks of the column `Other.HasValue` are candidates.
#[test]
fn review_r14_probes() {
    let arms = "host-field-differs-by-arm";
    let by_holder = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            r12_rows(p).into_iter().map(|(_, h, _, c)| (h, c)).collect();
        v.sort();
        v
    };
    let m = |h: &str| (h.to_string(), String::new());
    let hc = |h: &str| (h.to_string(), arms.to_string());
    let d = r12_ws(&[("n1.al", R14_N1)]);
    for t in ["50100", "New Name", "Old Name"] {
        let p = touches(d.path(), t, "Code", &[]);
        assert_eq!(
            by_holder(&p),
            [m("C1"), m("C1"), m("D1"), m("R"), m("R")],
            "{t}: {p}"
        );
    }
    let d = r12_ws(&[("n2.al", R14_N2)]);
    let p = touches(d.path(), "N Glob", "HasValue", &[]);
    let base = "extension-base-not-decided".to_string();
    assert_eq!(by_holder(&p), [("C1".to_string(), base)], "{p}");
    let d = r12_ws(&[("x2.al", R14_X2)]);
    let p = touches(d.path(), "Y Glob", "HasValue", &[]);
    assert_eq!(by_holder(&p), [hc("C1")], "{p}");
    let p = touches(d.path(), "Y Host", "Other", &[]);
    assert_eq!(by_holder(&p), [hc("C1")], "{p}");
}

/// The CDO census shape (r15 sample: 604 of 612 `namespace-not-decided`
/// rows): a table Microsoft moved (Base Application's `"No. Series"`,
/// `ObsoleteState = Moved`, its file inside `#if not CLEANSCHEMA27`, so its
/// namespace is not known) beside the live copy in Business Foundation. App
/// `M` holds the moved copy, app `L` the live one in the same namespace; the
/// workspace's `TableRelation = "MV Series"` (through `using`) is the live
/// table's key, never `namespace-not-decided`, and never the moved copy's.
#[test]
fn review_r15_moved_table() {
    const M: &str = "a0a0a0a0-0000-4000-8000-000000000a15";
    const L: &str = "b1b1b1b1-0000-4000-8000-000000000a15";
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        format!(
            r#"{{"id":"16316316-0000-4000-8000-000000000f15","name":"R15 Moved","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem",
            "dependencies":[{{"id":"{M}","name":"M","publisher":"probe","version":"1.0.0.0"}},{{"id":"{L}","name":"L","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        d.path().join("src/W.al"),
        "namespace Ws;\n\nusing Mv.Ns;\n\ntable 50610 \"W Rel\"\n{\n    fields { field(1; R; Code[20]) { TableRelation = \"MV Series\"; } field(2; R2; Code[20]) { TableRelation = \"MV Only\"; } }\n    keys { key(PK; R) { } }\n}\n",
    )
    .unwrap();
    let m_src = format!(
        "#if not CLEANX\nnamespace Mv.Ns;\n\ntable 50600 \"MV Series\"\n{{\n    ObsoleteState = Moved;\n    MovedTo = '{L}';\n    fields {{ field(1; Code; Code[20]) {{ }} }}\n    keys {{ key(PK; Code) {{ }} }}\n}}\n#endif\n"
    );
    let l_src = "namespace Mv.Ns;\n\ntable 50600 \"MV Series\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let table = |props: &str| {
        format!(
            r#"{{"Id":50600,"Name":"MV Series","Properties":[{props}],"Fields":[{{"Id":1,"Name":"Code","TypeDefinition":{{"Name":"Code"}}}}]}}"#
        )
    };
    // The only `"MV Only"` there is, its file inside an `#if` arm too: its
    // namespace is not known and another build may lack it, so a relation to
    // it stays a candidate (the coordinator's decision on the census's 8 rows).
    let m_only = "#if not CLEANX\nnamespace Mv.Ns;\n\ntable 50601 \"MV Only\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n#endif\n";
    let m_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Namespaces":[{{"Name":"Mv.Ns","Tables":[{},{}]}}],"AppId":"{M}","Name":"M","Publisher":"probe","Version":"1.0.0.0"}}"#,
        table(r#"{"Name":"ObsoleteState","Value":"Moved"}"#),
        r#"{"Id":50601,"Name":"MV Only","Fields":[{"Id":1,"Name":"Code","TypeDefinition":{"Name":"Code"}}]}"#
    );
    let l_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Namespaces":[{{"Name":"Mv.Ns","Tables":[{}]}}],"AppId":"{L}","Name":"L","Publisher":"probe","Version":"1.0.0.0"}}"#,
        table("")
    );
    let pk = d.path().join(".alpackages");
    crate::symbol_app::write_source_app(
        &pk.join("probe_L_1.0.0.0.app"),
        L,
        "L",
        "1.0.0.0",
        &l_symbols,
        &[("src/L.al", l_src)],
        "",
    );
    crate::symbol_app::write_source_app(
        &pk.join("probe_M_1.0.0.0.app"),
        M,
        "M",
        "1.0.0.0",
        &m_symbols,
        &[("src/M.al", &m_src), ("src/M2.al", m_only)],
        &format!(
            r#"<Dependencies><Dependency Id="{L}" Name="L" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        ),
    );
    let live = format!("{L}/table/50600");
    let moved = format!("{M}/table/50600");
    let p = touches(d.path(), &live, "Code", &[]);
    let got = r12_rows(&p);
    assert!(
        got.iter()
            .any(|x| x.1 == "R" && x.2 == "table-relation-target" && x.3.is_empty()),
        "the live table's key is the relation's field: {got:?}"
    );
    let p = touches(d.path(), &moved, "Code", &[]);
    assert!(
        r12_rows(&p).iter().all(|x| x.1 != "R"),
        "the moved copy is never the relation's table: {p}"
    );
    let p = touches(d.path(), &format!("{M}/table/50601"), "Code", &[]);
    let got = r12_rows(&p);
    assert!(
        got.iter()
            .any(|x| x.1 == "R2" && x.3 == "namespace-not-decided"),
        "the only copy, declared in an #if arm, is a candidate: {got:?}"
    );
}

/// A source dependency: (id, name, its files, extra manifest XML).
type R16Dep<'a> = (&'a str, &'a str, Vec<(&'a str, String)>, String);

/// A workspace (`R16 Acc`) that depends on the source apps `deps`
/// (`(guid, name, files, manifest extra)`), with `files` of its own.
fn r16_ws(own: &[(&str, &str)], deps: &[R16Dep<'_>]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    let dep_list: Vec<String> = deps
        .iter()
        .map(|(g, n, _, _)| {
            format!(r#"{{"id":"{g}","name":"{n}","publisher":"probe","version":"1.0.0.0"}}"#)
        })
        .collect();
    std::fs::write(
        d.path().join("app.json"),
        format!(
            r#"{{"id":"{R16_WS}","name":"R16 Acc","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem","dependencies":[{}]}}"#,
            dep_list.join(",")
        ),
    )
    .unwrap();
    for (f, text) in own {
        std::fs::write(d.path().join("src").join(f), text).unwrap();
    }
    for (g, n, files, extra) in deps {
        let symbols = format!(
            r#"{{"RuntimeVersion":"14.0","AppId":"{g}","Name":"{n}","Publisher":"probe","Version":"1.0.0.0"}}"#
        );
        let sources: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
        crate::symbol_app::write_source_app(
            &d.path().join(format!(".alpackages/probe_{n}_1.0.0.0.app")),
            g,
            n,
            "1.0.0.0",
            &symbols,
            &sources,
            extra,
        );
    }
    d
}

const R16_WS: &str = "16316316-0000-4000-8000-000000000016";

/// Fable r16's probes (`/work/.al-sem/tools-notes/eng163/adv-r16/`, each
/// compiling with alc 18.0.41): alc skips what the referrer may not access
/// and binds the next candidate.
/// - `fieldaccess/`: a dependency table's field `Hid` is `Access = Internal`;
///   the workspace page's global `Hid: Record "Fa Glob"` binds `Hid.Zed`.
///   With the dependency listing the workspace in `internalsVisibleTo`, the
///   host field binds instead.
/// - `access/`: an internal `Ws."Acc T"` in one dependency and a public
///   `NsB."Acc T"` in another; the workspace page in `Ws` (`using NsB`)
///   reads `NsB."Acc T"`, never the internal one in its own namespace.
#[test]
fn review_r16_access() {
    const FA: &str = "fafafafa-0000-4000-8000-000000000016";
    let by_holder = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            r12_rows(p).into_iter().map(|(_, h, _, c)| (h, c)).collect();
        v.sort();
        v
    };
    let m = |h: &str| (h.to_string(), String::new());
    let fa_dep = "table 50100 \"Fa Host\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Hid; Media) { Access = Internal; }\n    }\n    keys { key(PK; Code) { } }\n}\n";
    let fa_ws = "table 50110 \"Fa Glob\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; Zed; Boolean) { } }\n    keys { key(PK; Code) { } }\n}\npage 50111 \"Fa Page\"\n{\n    SourceTable = \"Fa Host\";\n    layout { area(Content) { field(C1; Hid.Zed) { } } }\n    var\n        Hid: Record \"Fa Glob\";\n}\n";
    let d = r16_ws(
        &[("w.al", fa_ws)],
        &[(
            FA,
            "FaDep",
            vec![("src/dep.al", fa_dep.to_string())],
            String::new(),
        )],
    );
    let p = touches(d.path(), "Fa Glob", "Zed", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "the global binds: {p}");
    let p = touches(d.path(), "Fa Host", "Hid", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "the internal field is never named: {p}"
    );
    // The dependency trusts the workspace: the host field binds.
    let friend = format!(
        r#"<InternalsVisibleTo><Module Id="{R16_WS}" Name="R16 Acc" Publisher="DR" /></InternalsVisibleTo>"#
    );
    let d = r16_ws(
        &[("w.al", fa_ws)],
        &[(
            FA,
            "FaDep",
            vec![("src/dep.al", fa_dep.to_string())],
            friend,
        )],
    );
    let p = touches(d.path(), "Fa Host", "Hid", &[]);
    assert_eq!(
        by_holder(&p),
        [m("C1")],
        "a friend names the internal field: {p}"
    );
    let p = touches(d.path(), "Fa Glob", "Zed", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "a friend: the host field binds: {p}"
    );

    const A: &str = "acacacac-0000-4000-8000-000000000016";
    const B: &str = "bcbcbcbc-0000-4000-8000-000000000016";
    // Each dependency also has a page `"Acc P"` (the internal one in `Ws`, a
    // public one in `NsB`); the workspace links to it by name: the link
    // reads the public page's table.
    let a_src = "namespace Ws;\ntable 50100 \"Acc T\"\n{\n    Access = Internal;\n    fields { field(1; Code; Code[20]) { } field(2; OnlyInternal; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\npage 50102 \"Acc P\"\n{\n    Access = Internal;\n    SourceTable = \"Acc T\";\n}\n";
    let b_src = "namespace NsB;\ntable 50101 \"Acc T\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; OnlyPublic; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\npage 50103 \"Acc P\"\n{\n    SourceTable = \"Acc T\";\n}\n";
    let w_src = "namespace Ws;\nusing NsB;\npage 50110 \"Acc Page\"\n{\n    SourceTable = \"Acc T\";\n    layout { area(Content) { field(C1; Rec.OnlyPublic) { } field(C2; Rec.Code) { } } }\n    actions { area(Processing) { action(A1) { RunObject = page \"Acc P\"; RunPageLink = Code = field(Code); } } }\n}\n";
    let d = r16_ws(
        &[("w.al", w_src)],
        &[
            (
                A,
                "AccA",
                vec![("src/a.al", a_src.to_string())],
                String::new(),
            ),
            (
                B,
                "AccB",
                vec![("src/b.al", b_src.to_string())],
                String::new(),
            ),
        ],
    );
    let p = touches(d.path(), &format!("{B}/table/50101"), "Code", &[]);
    // Its column, and the link to the public page: filter (its table) and
    // value (the host's, the same table here).
    assert_eq!(
        by_holder(&p),
        [m("A1"), m("A1"), m("C2")],
        "the public table and page: {p}"
    );
    let p = touches(d.path(), &format!("{B}/table/50101"), "OnlyPublic", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "the public table: {p}");
    let p = touches(d.path(), &format!("{A}/table/50100"), "Code", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "the internal table is never named: {p}"
    );
}

/// Fable r17 (`/work/.al-sem/tools-notes/eng163/adv-r17/`, alc 18.0.41):
/// - `friend/`: an `internalsVisibleTo` entry with the workspace's id but
///   another name and publisher (a stale entry) makes no friend: alc binds
///   the global `Hid`, so `"Fa Host".Hid` has no row and `"Fa Glob".Zed` is
///   the match. The rule, from `r17-friend-probe.sh` (nine entries): alc
///   reads the id and the publisher, both ignoring case, and not the name;
///   a wrong publisher alone is no friend, a stale name with the right id
///   and publisher is one.
/// - An `Access` only some builds have (an `#if` around the line, or one arm
///   of a split header): the other build has the field public, so a read
///   from another app is `access-not-decided`, never "no row".
#[test]
fn review_r17_access() {
    const FA: &str = "fafafafa-0000-4000-8000-000000000017";
    let by_holder = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            r12_rows(p).into_iter().map(|(_, h, _, c)| (h, c)).collect();
        v.sort();
        v
    };
    let m = |h: &str| (h.to_string(), String::new());
    let fa_dep = "table 50100 \"Fa Host\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Hid; Media) { Access = Internal; }\n    }\n    keys { key(PK; Code) { } }\n}\n";
    let fa_ws = "table 50110 \"Fa Glob\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; Zed; Boolean) { } }\n    keys { key(PK; Code) { } }\n}\npage 50111 \"Fa Page\"\n{\n    SourceTable = \"Fa Host\";\n    layout { area(Content) { field(C1; Hid.Zed) { } } }\n    var\n        Hid: Record \"Fa Glob\";\n}\n";
    let with_friend = |module: String| {
        r16_ws(
            &[("w.al", fa_ws)],
            &[(
                FA,
                "FaDep",
                vec![("src/dep.al", fa_dep.to_string())],
                format!("<InternalsVisibleTo>{module}</InternalsVisibleTo>"),
            )],
        )
    };
    // A stale entry: the id alone matches (Fable's `friend/`).
    let d = with_friend(format!(
        r#"<Module Id="{R16_WS}" Name="Other" Publisher="x" />"#
    ));
    let p = touches(d.path(), "Fa Host", "Hid", &[]);
    assert!(by_holder(&p).is_empty(), "a stale entry is no friend: {p}");
    let p = touches(d.path(), "Fa Glob", "Zed", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "the global binds: {p}");
    // The publisher alone wrong: no friend (alc AL0161).
    let d = with_friend(format!(
        r#"<Module Id="{R16_WS}" Name="R16 Acc" Publisher="x" />"#
    ));
    let p = touches(d.path(), "Fa Host", "Hid", &[]);
    assert!(by_holder(&p).is_empty(), "a wrong publisher: {p}");
    // The id in upper case, the publisher in another case and a stale name:
    // a friend (alc reads id and publisher, ignoring case, not the name).
    let d = with_friend(format!(
        r#"<Module Id="{}" Name="Old Name" Publisher="dr" />"#,
        R16_WS.to_ascii_uppercase()
    ));
    let p = touches(d.path(), "Fa Host", "Hid", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "id and publisher match: {p}");

    // `Access` in some builds only, read from the workspace (another app).
    let arms_dep = "table 50100 \"Fa Arms\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Hc; Code[20])\n        {\n#if X\n            Access = Internal;\n#endif\n        }\n#if X\n        field(3; Sp; Code[20])\n        {\n            Access = Internal;\n#else\n        field(3; Sp; Code[20])\n        {\n#endif\n        }\n        field(4; Al; Code[20]) { Access = Internal; }\n    }\n    keys { key(PK; Code) { } }\n}\n";
    let arms_ws = "page 50111 \"Fa Arms Page\"\n{\n    SourceTable = \"Fa Arms\";\n    layout { area(Content) { field(C1; Rec.Hc) { } field(C2; Rec.Sp) { } field(C3; Rec.Al) { } } }\n}\n";
    let d = r16_ws(
        &[("w.al", arms_ws)],
        &[(
            FA,
            "FaDep",
            vec![("src/dep.al", arms_dep.to_string())],
            String::new(),
        )],
    );
    let nd = |h: &str| (h.to_string(), "access-not-decided".to_string());
    let p = touches(d.path(), "Fa Arms", "Hc", &[]);
    assert_eq!(by_holder(&p), [nd("C1")], "an `#if` around the line: {p}");
    let p = touches(d.path(), "Fa Arms", "Sp", &[]);
    assert_eq!(by_holder(&p), [nd("C2")], "one arm of a split header: {p}");
    let p = touches(d.path(), "Fa Arms", "Al", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "internal in every build: no row: {p}"
    );
}

/// The r17 CDO census (3 rows, Microsoft's Base Application naming System
/// Application's internal `Plan` table in a `TableRelation` and a
/// `CalcFormula`) and its alc probe (`r17-meta-probe.sh`): there alc names
/// another app's `Access = Internal` table with warning AL0602 only, so the
/// reference stands; an internal field there is an error (AL0161 in a
/// `TableRelation`, AL0186 in a `CalcFormula`), and an internal table as a
/// `SourceTable` is AL0161 (`review_r16_access`).
#[test]
fn review_r17_metadata_access() {
    const DEP: &str = "fadfadfa-0000-4000-8000-000000000017";
    let by_holder = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            r12_rows(p).into_iter().map(|(_, h, _, c)| (h, c)).collect();
        v.sort();
        v
    };
    let dep = "table 50100 \"In T\"\n{\n    Access = Internal;\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\ntable 50101 \"Pub T\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; Hid2; Code[20]) { Access = Internal; } }\n    keys { key(PK; Code) { } }\n}\n";
    let ws = "table 50110 W\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; R; Code[20]) { TableRelation = \"In T\".Code; }\n        field(3; C; Code[20]) { FieldClass = FlowField; CalcFormula = lookup(\"In T\".Code where(Code = field(Code))); }\n        field(4; H; Code[20]) { TableRelation = \"Pub T\".Hid2; }\n    }\n    keys { key(PK; Code) { } }\n}\n";
    let d = r16_ws(
        &[("w.al", ws)],
        &[(
            DEP,
            "MetaDep",
            vec![("src/dep.al", dep.to_string())],
            String::new(),
        )],
    );
    let p = touches(d.path(), "In T", "Code", &[]);
    let got = by_holder(&p);
    for h in ["R", "C"] {
        assert!(
            got.contains(&(h.to_string(), String::new())),
            "the internal table in a {h} metadata reference is a match: {got:?} {p}"
        );
    }
    let p = touches(d.path(), "Pub T", "Hid2", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "an internal field in a TableRelation is never named: {p}"
    );

    // Fable r18 (`adv-r18/rel-*.al`, `r18-calc-probe.sh`): an internal
    // `Ws."Acc T"` beside a public `NsB."Acc T"`, read from `namespace Ws`
    // with `using NsB`. alc takes the public table (no AL0602) in a
    // `TableRelation` and a `CalcFormula`: the internal one only when no
    // accessible table has the name.
    const A: &str = "acacacac-0000-4000-8000-000000000018";
    const B: &str = "bcbcbcbc-0000-4000-8000-000000000018";
    let a_src = "namespace Ws;\ntable 50100 \"Acc T\"\n{\n    Access = Internal;\n    fields { field(1; Code; Code[20]) { } field(2; OnlyInternal; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let b_src = "namespace NsB;\ntable 50101 \"Acc T\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; OnlyPublic; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let w_src = "namespace Ws;\nusing NsB;\ntable 50110 W\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; R; Code[20]) { TableRelation = \"Acc T\".Code; }\n        field(3; P; Code[20]) { TableRelation = \"Acc T\".OnlyPublic; }\n        field(4; C; Code[20]) { FieldClass = FlowField; CalcFormula = lookup(\"Acc T\".Code where(Code = field(Code))); }\n        field(5; D; Code[20]) { FieldClass = FlowField; CalcFormula = lookup(\"Acc T\".OnlyPublic where(Code = field(Code))); }\n    }\n    keys { key(PK; Code) { } }\n}\n";
    let d = r16_ws(
        &[("w.al", w_src)],
        &[
            (
                A,
                "AccA",
                vec![("src/a.al", a_src.to_string())],
                String::new(),
            ),
            (
                B,
                "AccB",
                vec![("src/b.al", b_src.to_string())],
                String::new(),
            ),
        ],
    );
    let p = touches(d.path(), &format!("{B}/table/50101"), "Code", &[]);
    let got = by_holder(&p);
    for h in ["R", "C", "D"] {
        assert!(
            got.contains(&(h.to_string(), String::new())),
            "the public table wins in {h}: {got:?} {p}"
        );
    }
    let p = touches(d.path(), &format!("{B}/table/50101"), "OnlyPublic", &[]);
    let got = by_holder(&p);
    for h in ["P", "D"] {
        assert!(
            got.contains(&(h.to_string(), String::new())),
            "the public table's own field in {h}: {got:?} {p}"
        );
    }
    let p = touches(d.path(), &format!("{A}/table/50100"), "Code", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "the internal table is not named beside an accessible one: {p}"
    );

    // Fable r19 (`adv-r19/rel-nousing.al`, `calc-twin.al`) and
    // `r19-tier-probe.sh`: without `using NsB` the public twin is out of
    // reach, so alc binds the internal `Ws."Acc T"` (AL0602) in both a
    // `TableRelation` and a `CalcFormula`. A public twin in the global
    // namespace, which the file reaches, wins over the internal one in the
    // file's own namespace (no AL0602): access first, then the tiers.
    let rc = "table 50110 W\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; R; Code[20]) { TableRelation = \"Acc T\".Code; }\n        field(4; C; Code[20]) { FieldClass = FlowField; CalcFormula = lookup(\"Acc T\".Code where(Code = field(Code))); }\n    }\n    keys { key(PK; Code) { } }\n}\n";
    let dep = |g: &'static str, n: &'static str, s: &str| -> R16Dep<'static> {
        (g, n, vec![("src/d.al", s.to_string())], String::new())
    };
    let nousing = format!("namespace Ws;\n{rc}");
    let d = r16_ws(
        &[("w.al", &nousing)],
        &[dep(A, "AccA", a_src), dep(B, "AccB", b_src)],
    );
    let p = touches(d.path(), &format!("{A}/table/50100"), "Code", &[]);
    let got = by_holder(&p);
    for h in ["R", "C"] {
        assert!(
            got.contains(&(h.to_string(), String::new())),
            "no using: the internal table binds in {h}: {got:?} {p}"
        );
    }
    let p = touches(d.path(), &format!("{B}/table/50101"), "Code", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "no using: the public twin is out of reach: {p}"
    );
    const G: &str = "9c9c9c9c-0000-4000-8000-000000000019";
    let g_src = "table 50102 \"Acc T\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let d = r16_ws(
        &[("w.al", &nousing)],
        &[dep(A, "AccA", a_src), dep(G, "AccG", g_src)],
    );
    let p = touches(d.path(), &format!("{G}/table/50102"), "Code", &[]);
    let got = by_holder(&p);
    for h in ["R", "C"] {
        assert!(
            got.contains(&(h.to_string(), String::new())),
            "a global public twin wins in {h}: {got:?} {p}"
        );
    }
    let p = touches(d.path(), &format!("{A}/table/50100"), "Code", &[]);
    assert!(
        by_holder(&p).is_empty(),
        "a global public twin: the internal table is not named: {p}"
    );

    // Fable r20: with the public twin's package declared but not loaded, the
    // internal table is only a candidate: the twin, in a tier the file
    // reaches, would win (soundness: a confirmed row with a package missing
    // is the same confirmed row once it is loaded). The single-segment
    // `count` target is Fable's `calc-twin.al`.
    let count = "namespace Ws;\nusing NsB;\ntable 50110 W\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(4; C; Integer) { FieldClass = FlowField; CalcFormula = count(\"Acc T\" where(Code = field(Code))); }\n    }\n    keys { key(PK; Code) { } }\n}\n";
    let d = r16_ws(&[("w.al", count)], &[dep(A, "AccA", a_src)]);
    let app = std::fs::read_to_string(d.path().join("app.json")).unwrap();
    let app = app.replacen(
        "\"dependencies\":[",
        &format!(
            "\"dependencies\":[{{\"id\":\"{B}\",\"name\":\"AccB\",\"publisher\":\"probe\",\"version\":\"1.0.0.0\"}},"
        ),
        1,
    );
    assert!(
        app.contains("AccB"),
        "fixture: the twin's package is declared"
    );
    std::fs::write(d.path().join("app.json"), app).unwrap();
    let p = touches(d.path(), &format!("{A}/table/50100"), "Code", &[]);
    let got = by_holder(&p);
    assert!(
        !got.is_empty() && got.iter().all(|(_, r)| !r.is_empty()),
        "a package missing: the internal table is a candidate, never confirmed: {got:?} {p}"
    );
    let d = r16_ws(
        &[("w.al", count)],
        &[dep(A, "AccA", a_src), dep(B, "AccB", b_src)],
    );
    let p = touches(d.path(), &format!("{B}/table/50101"), "Code", &[]);
    assert!(
        by_holder(&p).contains(&("C".to_string(), String::new())),
        "every package loaded: the public twin is confirmed: {p}"
    );

    // Fable r20, `r20-moved-probe.sh`: a public twin that is Moved
    // (`ObsoleteState = Moved`, gone) gives way to the live internal table:
    // alc binds the internal one (AL0602), in a `TableRelation` and a
    // `CalcFormula`.
    let moved_src = "namespace NsB;\ntable 50101 \"Acc T\"\n{\n    ObsoleteState = Moved;\n    ObsoleteReason = 'moved';\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let using = format!("namespace Ws;\nusing NsB;\n{rc}");
    let d = r16_ws(
        &[("w.al", &using)],
        &[dep(A, "AccA", a_src), dep(B, "AccB", moved_src)],
    );
    let p = touches(d.path(), &format!("{A}/table/50100"), "Code", &[]);
    let got = by_holder(&p);
    for h in ["R", "C"] {
        assert!(
            got.contains(&(h.to_string(), String::new())),
            "a moved public twin: the internal table binds in {h}: {got:?} {p}"
        );
    }
}

/// The CDO census r15 shape (`TableRelation = "Reason Code".SystemId`): an AL
/// system field every table has, which the model's field lists do not carry.
/// A relation to `T.SystemId`, a `CalcFormula` on `T.SystemCreatedAt` and a
/// column `Rec.SystemId` are references (the census counts them resolved),
/// never "names no field".
#[test]
fn system_fields_are_never_no_field() {
    let d = r12_ws(&[(
        "s.al",
        "table 50700 \"SF Tab\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\ntable 50701 \"SF Rel\"\n{\n    fields\n    {\n        field(1; R; Guid) { TableRelation = \"SF Tab\".SystemId; }\n        field(2; M; DateTime) { FieldClass = FlowField; CalcFormula = max(\"SF Tab\".SystemCreatedAt); }\n    }\n    keys { key(PK; R) { } }\n}\npage 50702 \"SF Page\"\n{\n    SourceTable = \"SF Tab\";\n    layout { area(Content) { field(C1; Rec.SystemId) { } } }\n}\n",
    )]);
    let out = Command::new(env!("CARGO_BIN_EXE_aldump"))
        .args(["--field-census", d.path().to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let p = &v["declaredReferencesByRole"]["primary"];
    assert_eq!(
        p["noField"], 0,
        "no system-field row is 'names no field': {p}"
    );
    assert_eq!(
        p["resolved"], 3,
        "the three system-field rows are references: {p}"
    );
}

/// Fable r15's probe `i1.al` (`#pragma implicitwith disable`; alc 18.0.41
/// compiles it, AL0132 without the pragma): `Pic` is the global, so the
/// column `Pic.Zed` confirms `"I Glob".Zed` and gives the host's `Pic` no row;
/// a bare `Code` under the pragma is no host field either. With the pragma
/// restored before the page, implicit `with` is back (the host binds). With a
/// pragma inside the page, which reading applies is not known: a candidate.
#[test]
fn review_r15_probes() {
    let by_holder = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            r12_rows(p).into_iter().map(|(_, h, _, c)| (h, c)).collect();
        v.sort();
        v
    };
    let m = |h: &str| (h.to_string(), String::new());
    let d = r12_ws(&[("i1.al", R15_I1)]);
    let p = touches(d.path(), "I Glob", "Zed", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "{p}");
    let p = touches(d.path(), "I Host", "Pic", &[]);
    assert!(by_holder(&p).is_empty(), "{p}");
    let p = touches(d.path(), "I Host", "Code", &[]);
    assert!(
        by_holder(&p).iter().all(|(h, _)| h != "C2"),
        "a bare name under the pragma: {p}"
    );
    // Restored before the page: implicit `with` again (the host field binds;
    // the column then names no field of `"I Glob"`).
    let restored = R15_I1.replacen("page 50102", "#pragma implicitwith restore\npage 50102", 1);
    assert_ne!(restored, R15_I1, "fixture: the restore is placed");
    let d = r12_ws(&[("i1.al", &restored)]);
    let p = touches(d.path(), "I Host", "Pic", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "restored: {p}");
    let p = touches(d.path(), "I Glob", "Zed", &[]);
    assert!(by_holder(&p).is_empty(), "restored: {p}");
    // A pragma inside the page. ENG-595 (reviews r1, alc probe `partial2`): alc reads the state
    // where the object starts, so the inner `restore` changes nothing: the pragma before the
    // page holds, and `Pic` is the global (was: not known, a candidate).
    let inside = R15_I1.replacen(
        "    var\n        Pic",
        "#pragma implicitwith restore\n    var\n        Pic",
        1,
    );
    assert_ne!(inside, R15_I1, "fixture: the inner pragma is placed");
    let d = r12_ws(&[("i1.al", &inside)]);
    let p = touches(d.path(), "I Glob", "Zed", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "inside: {p}");
    // ENG-595 twin: a pragma in an `#if` arm before the page: which state holds where the page
    // starts depends on the build, so which reading applies is not known: a candidate.
    let in_arm = R15_I1.replacen(
        "page 50102",
        "#if X\n#pragma implicitwith restore\n#endif\npage 50102",
        1,
    );
    assert_ne!(in_arm, R15_I1, "fixture: the pragma in an arm is placed");
    let d = r12_ws(&[("i1.al", &in_arm)]);
    let p = touches(d.path(), "I Glob", "Zed", &[]);
    assert_eq!(
        by_holder(&p),
        [("C1".to_string(), "implicit-with-not-decided".to_string())],
        "in an arm: {p}"
    );
}

/// ENG-595 (reviews r2, F1): a report's columns sit in its request page, where implicit `with`
/// is on when the request page's state OR the report's is on (alc 18.0.41, probe `partial2`).
/// Hand-stated precondition: the pragma before the report disables it, a `restore` before
/// `requestpage` turns it back on there, so the request page's `C2` (`Code`) and `C1`
/// (`Pic.Zed`, `Pic` also a host field) bind the host table "I Host".
#[test]
fn eng595_a_request_page_reads_its_own_implicit_with() {
    let by_holder = |p: &Value| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> =
            r12_rows(p).into_iter().map(|(_, h, _, c)| (h, c)).collect();
        v.sort();
        v
    };
    let m = |h: &str| (h.to_string(), String::new());
    let report = |restore: &str| {
        format!(
            "{}report 50103 \"I Rep\"\n{{\n{restore}    requestpage\n    {{\n        SourceTable = \"I Host\";\n        layout {{ area(Content) {{ field(C1; Pic.Zed) {{ }} field(C2; Code) {{ }} }} }}\n    }}\n    var\n        Pic: Record \"I Glob\";\n}}\n",
            R15_I1.split("page 50102").next().unwrap()
        )
    };
    // Report off, request page on: on in the request page.
    let d = r12_ws(&[("i1.al", &report("#pragma implicitwith restore\n"))]);
    let p = touches(d.path(), "I Host", "Code", &[]);
    assert!(by_holder(&p).contains(&m("C2")), "request page on: {p}");
    let p = touches(d.path(), "I Host", "Pic", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "request page on: {p}");
    // Twin: both off, the request page too: the global's field, never the host's.
    let d = r12_ws(&[("i1.al", &report(""))]);
    let p = touches(d.path(), "I Host", "Code", &[]);
    assert!(
        by_holder(&p).iter().all(|(h, _)| h != "C2"),
        "both off: {p}"
    );
    let p = touches(d.path(), "I Glob", "Zed", &[]);
    assert_eq!(by_holder(&p), [m("C1")], "both off: {p}");
}

/// Fable r15's probe `i1.al`, with a bare column `C2` added.
const R15_I1: &str = r#"#pragma implicitwith disable
table 50100 "I Host"
{
    fields { field(1; Code; Code[20]) { } field(2; Pic; Media) { } }
    keys { key(PK; Code) { } }
}
table 50101 "I Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; Zed; Boolean) { } }
    keys { key(PK; Code) { } }
}
page 50102 "I Page"
{
    SourceTable = "I Host";
    layout { area(Content) { field(C1; Pic.Zed) { } field(C2; Code) { } } }
    var
        Pic: Record "I Glob";
}
"#;

/// Fable r14's probe `n1.al`.
const R14_N1: &str = r#"#if X
table 50100 "New Name"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
#else
table 50100 "Old Name"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
#endif
#if X
page 50101 "N Page"
{
    SourceTable = "New Name";
    layout { area(Content) { field(C1; Rec.Code) { } } }
}
#else
page 50101 "N Page"
{
    SourceTable = "Old Name";
    layout { area(Content) { field(C1; Rec.Code) { } } }
}
#endif
table 50102 "N Rel"
{
    fields
    {
#if X
        field(1; R; Code[20]) { TableRelation = "New Name".Code; }
#else
        field(1; R; Code[20]) { TableRelation = "Old Name".Code; }
#endif
    }
}
page 50103 "N Num"
{
    SourceTable = 50100;
    layout { area(Content) { field(D1; Rec.Code) { } } }
}
"#;

/// Fable r14's probe `n2.al`.
const R14_N2: &str = r#"#if X
table 50100 "New Name"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
tableextension 50103 "N Ext" extends "New Name"
{
    fields { field(50103; Pic; Media) { } }
}
#else
table 50100 "Old Name"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
#endif
table 50101 "N Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }
    keys { key(PK; Code) { } }
}
page 50102 "N Page"
{
    SourceTable = 50100;
    layout { area(Content) { field(C1; Pic.HasValue) { } } }
    var
        Pic: Record "N Glob";
}
"#;

/// Fable r14's probe `x2.al`.
const R14_X2: &str = r#"table 50100 "Y Host"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50101 "Y Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }
    keys { key(PK; Code) { } }
}
#if X
tableextension 50103 "Y Ext A" extends "Y Host"
{
    fields { field(50103; Pic; Media) { } }
}
#else
tableextension 50104 "Y Ext B" extends "Y Host"
{
    fields { field(50103; Other; Media) { } }
}
#endif
page 50102 "Y Page"
{
    SourceTable = "Y Host";
    layout { area(Content) { field(C1; Other.HasValue) { } } }
    var
        Other: Record "Y Glob";
}
"#;

/// Fable r13's probe `x1.al`.
const R13_X1: &str = r#"table 50100 "X Host"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50101 "X Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }
    keys { key(PK; Code) { } }
}
tableextension 50103 "X Ext" extends "X Host"
{
    fields
    {
#if X
        field(50103; Other; Media) { }
#else
        field(50103; Pic; Media) { }
#endif
    }
}
page 50102 "X Page"
{
    SourceTable = "X Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } } }
    var
        Pic: Record "X Glob";
}
"#;

/// Fable r13's probe `p1.al`.
const R13_P1: &str = r#"table 50100 "V Host"
{
    fields
    {
        field(1; Code; Code[20]) { }
#if X
        field(2; Prot; Media) { }
        field(3; Calc; Integer) { }
        field(4; Itm; Media) { }
#endif
    }
    keys { key(PK; Code) { } }
}
table 50101 "V Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }
    keys { key(PK; Code) { } }
}
page 50102 "V Base"
{
    SourceTable = "V Host";
    layout { area(Content) { field(B1; Rec.Code) { } field(B2; Calc) { } } }
    protected var
        Prot: Record "V Glob";
    procedure Calc(): Integer
    begin
        exit(1);
    end;
}
pageextension 50103 "V PExt" extends "V Base"
{
    layout { addlast(Content) { field(X1; Prot.HasValue) { } } }
}
report 50105 "V Rep"
{
    dataset { dataitem(Itm; "V Glob") { } }
    requestpage
    {
        SourceTable = "V Host";
        layout { area(Content) { group(G) { field(Q1; Rec.Code) { } } } }
    }
}
reportextension 50106 "V RExt" extends "V Rep"
{
    requestpage { layout { addlast(G) { field(E2; Itm.HasValue) { } } } }
}
"#;

/// Fable r13's probe `t1-rev.al`.
const R13_T1_REV: &str = r#"#if X
table 50100 "T Host"
{
    fields { field(1; Code; Code[20]) { } field(2; Pic; Media) { } }
    keys { key(PK; Code) { } }
}
#else
table 50100 "T Host"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
#endif
table 50101 "T Glob"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; HasValue; Boolean) { }
#if X
        field(3; Other; Media) { }
#else
        field(3; Pic2; Media) { }
#endif
    }
    keys { key(PK; Code) { } }
}
page 50102 "T Page"
{
    SourceTable = "T Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } } }
    var
        Pic: Record "T Glob";
}
page 50103 "T Page2"
{
    SourceTable = "T Glob";
    layout { area(Content) { field(C2; Pic2.HasValue) { } } }
    var
        Pic2: Record "T Glob";
}
"#;

/// Review sol r12, finding 2 (app visibility): apps `D1` and `D2` are both
/// the workspace's dependencies, `D1` (with source) does not depend on
/// `D2`. `D1`'s page in namespace `N` reads `"Item"`: `D1`'s own global
/// `Item` (alc: `N.Item` of `D2` is not visible to `D1`). `D2`'s `N.Item` is
/// never the one meant, though it is the own-namespace tier.
#[test]
fn review_r12_app_visibility() {
    const D1: &str = "d1d1d1d1-0000-4000-8000-000000000a12";
    const D2: &str = "d2d2d2d2-0000-4000-8000-000000000a12";
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        format!(
            r#"{{"id":"16316316-0000-4000-8000-000000000b12","name":"R12 Vis","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem",
            "dependencies":[{{"id":"{D1}","name":"D1","publisher":"probe","version":"1.0.0.0"}},{{"id":"{D2}","name":"D2","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        d.path().join("src/W.al"),
        "table 50390 \"W Tab\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n",
    )
    .unwrap();
    let d1_item = "table 50340 \"Item\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; A; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let d1_page = "namespace N;\n\npage 50341 \"D1 Page\"\n{\n    SourceTable = \"Item\";\n    layout { area(Content) { field(C1; Rec.A) { } } }\n}\n";
    let field = |id: u32, n: &str| {
        format!(r#"{{"Id":{id},"Name":"{n}","TypeDefinition":{{"Name":"Code"}}}}"#)
    };
    let d1_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Tables":[{{"Id":50340,"Name":"Item","Fields":[{},{}]}}],"Namespaces":[{{"Name":"N","Pages":[{{"Id":50341,"Name":"D1 Page","Properties":[{{"Name":"SourceTable","Value":"Item"}}]}}]}}],"AppId":"{D1}","Name":"D1","Publisher":"probe","Version":"1.0.0.0"}}"#,
        field(1, "Code"),
        field(2, "A")
    );
    let d2_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Namespaces":[{{"Name":"N","Tables":[{{"Id":50350,"Name":"Item","Fields":[{},{}]}}]}}],"AppId":"{D2}","Name":"D2","Publisher":"probe","Version":"1.0.0.0"}}"#,
        field(1, "Code"),
        field(2, "A")
    );
    crate::symbol_app::write_source_app(
        &d.path().join(".alpackages/probe_D1_1.0.0.0.app"),
        D1,
        "D1",
        "1.0.0.0",
        &d1_symbols,
        &[("src/Item.al", d1_item), ("src/Page.al", d1_page)],
        "",
    );
    crate::symbol_app::write_symbol_app(
        &d.path().join(".alpackages/probe_D2_1.0.0.0.app"),
        D2,
        "D2",
        "1.0.0.0",
        &d2_symbols,
    );
    let page = "Page \"D1 Page\"";
    // D1's own `Item`: the column's table (a match).
    let p = touches(d.path(), "50340", "A", &[]);
    assert_eq!(
        r12_rows(&p),
        [(
            page.to_string(),
            "C1".to_string(),
            "column".to_string(),
            String::new()
        )],
        "{p}"
    );
    // D2's `N.Item`: not visible to D1, so no row.
    let p = touches(d.path(), "50350", "A", &[]);
    assert!(r12_rows(&p).is_empty(), "{p}");
}

/// Fable r12 adversarial pass, finding 3 (a field's app visibility): the
/// workspace depends on `B` and `C`; `C` depends on `B` and extends `B`'s
/// table `"B Host"` with a field `Pic`; `B` does not depend on `C`. `B`'s
/// page on `"B Host"` has a global `Pic: Record "B Glob"` and a column
/// `Pic.HasValue`: in `B`'s build the host has no `Pic`, so the global binds
/// (a match), and the merged `Pic` is never confirmed there.
#[test]
fn review_r12_field_visibility() {
    const B: &str = "b0b0b0b0-0000-4000-8000-000000000a12";
    const C: &str = "c0c0c0c0-0000-4000-8000-000000000a12";
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        format!(
            r#"{{"id":"16316316-0000-4000-8000-000000000d12","name":"R12 FVis","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem",
            "dependencies":[{{"id":"{B}","name":"B","publisher":"probe","version":"1.0.0.0"}},{{"id":"{C}","name":"C","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        d.path().join("src/W.al"),
        "table 50490 \"W Tab\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n",
    )
    .unwrap();
    let b_src = "table 50400 \"B Host\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n\ntable 50401 \"B Glob\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }\n    keys { key(PK; Code) { } }\n}\n\npage 50402 \"B Page\"\n{\n    SourceTable = \"B Host\";\n    layout { area(Content) { field(C1; Pic.HasValue) { } } }\n    var\n        Pic: Record \"B Glob\";\n}\n";
    let c_src = "tableextension 50410 \"C Ext\" extends \"B Host\"\n{\n    fields { field(50410; Pic; Media) { } }\n}\n";
    let code = r#"{"Id":1,"Name":"Code","TypeDefinition":{"Name":"Code"}}"#;
    let b_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Tables":[{{"Id":50400,"Name":"B Host","Fields":[{code}]}},{{"Id":50401,"Name":"B Glob","Fields":[{code},{{"Id":2,"Name":"HasValue","TypeDefinition":{{"Name":"Boolean"}}}}]}}],"Pages":[{{"Id":50402,"Name":"B Page","Properties":[{{"Name":"SourceTable","Value":"B Host"}}]}}],"AppId":"{B}","Name":"B","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let c_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","TableExtensions":[{{"Id":50410,"Name":"C Ext","TargetObject":"B Host","Fields":[{{"Id":50410,"Name":"Pic","TypeDefinition":{{"Name":"Media"}}}}]}}],"AppId":"{C}","Name":"C","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_source_app(
        &d.path().join(".alpackages/probe_B_1.0.0.0.app"),
        B,
        "B",
        "1.0.0.0",
        &b_symbols,
        &[("src/B.al", b_src)],
        "",
    );
    crate::symbol_app::write_source_app(
        &d.path().join(".alpackages/probe_C_1.0.0.0.app"),
        C,
        "C",
        "1.0.0.0",
        &c_symbols,
        &[("src/C.al", c_src)],
        &format!(
            r#"<Dependencies><Dependency Id="{B}" Name="B" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        ),
    );
    let page = "Page \"B Page\"".to_string();
    let p = touches(d.path(), "B Glob", "HasValue", &[]);
    assert_eq!(
        r12_rows(&p),
        [(page, "C1".to_string(), "column".to_string(), String::new())],
        "{p}"
    );
    let p = touches(d.path(), "B Host", "Pic", &[]);
    assert!(r12_rows(&p).iter().all(|x| x.0 != "Page \"B Page\""), "{p}");
}

/// Fable r13, finding 4 (visibility is declared dependencies, not the
/// closure; alc 18.0.41: A → B → C, A naming C's table is AL0185 unless B
/// propagates). The workspace A depends on B and D; B depends on C; C
/// depends on D and extends D's table `"D Host"` with a field `Pic`. A's page
/// on `"D Host"` has a global `Pic: Record "D Glob"` and a column
/// `Pic.HasValue`: alc gives A no `Pic` on the host (the global binds), but
/// the engine cannot read propagation, so the column is a candidate, never
/// the host field confirmed nor the global's row dropped.
#[test]
fn review_r13_transitive_visibility() {
    const B: &str = "b1b1b1b1-0000-4000-8000-000000000a13";
    const C: &str = "c1c1c1c1-0000-4000-8000-000000000a13";
    const D: &str = "d1d1d1d1-0000-4000-8000-000000000a13";
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        format!(
            r#"{{"id":"16316316-0000-4000-8000-000000000e13","name":"R13 Trans","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem",
            "dependencies":[{{"id":"{B}","name":"B","publisher":"probe","version":"1.0.0.0"}},{{"id":"{D}","name":"D","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        d.path().join("src/A.al"),
        "page 50590 \"A Page\"\n{\n    SourceTable = \"D Host\";\n    layout { area(Content) { field(C1; Pic.HasValue) { } } }\n    var\n        Pic: Record \"D Glob\";\n}\n",
    )
    .unwrap();
    let code = r#"{"Id":1,"Name":"Code","TypeDefinition":{"Name":"Code"}}"#;
    let dep = |id: &str, name: &str| {
        format!(
            r#"<Dependencies><Dependency Id="{id}" Name="{name}" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        )
    };
    let d_src = "table 50500 \"D Host\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n\ntable 50501 \"D Glob\"\n{\n    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let d_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Tables":[{{"Id":50500,"Name":"D Host","Fields":[{code}]}},{{"Id":50501,"Name":"D Glob","Fields":[{code},{{"Id":2,"Name":"HasValue","TypeDefinition":{{"Name":"Boolean"}}}}]}}],"AppId":"{D}","Name":"D","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let c_src = "tableextension 50510 \"C Ext\" extends \"D Host\"\n{\n    fields { field(50510; Pic; Media) { } }\n}\n";
    let c_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","AppId":"{C}","Name":"C","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let b_src = "table 50520 \"B Tab\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    let b_symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Tables":[{{"Id":50520,"Name":"B Tab","Fields":[{code}]}}],"AppId":"{B}","Name":"B","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let pk = d.path().join(".alpackages");
    crate::symbol_app::write_source_app(
        &pk.join("probe_D_1.0.0.0.app"),
        D,
        "D",
        "1.0.0.0",
        &d_symbols,
        &[("src/D.al", d_src)],
        "",
    );
    crate::symbol_app::write_source_app(
        &pk.join("probe_C_1.0.0.0.app"),
        C,
        "C",
        "1.0.0.0",
        &c_symbols,
        &[("src/C.al", c_src)],
        &dep(D, "D"),
    );
    crate::symbol_app::write_source_app(
        &pk.join("probe_B_1.0.0.0.app"),
        B,
        "B",
        "1.0.0.0",
        &b_symbols,
        &[("src/B.al", b_src)],
        &dep(C, "C"),
    );
    let p = touches(d.path(), "D Glob", "HasValue", &[]);
    let got = r12_rows(&p);
    assert!(
        got.len() == 1 && got[0].1 == "C1" && !got[0].3.is_empty(),
        "the global's column is a candidate, never dropped: {got:?}"
    );
}

/// Fable r12 adversarial pass, finding 5: a symbol-only dependency page
/// `"S Card"` (namespace `DepB`, whose file imports `DepA`; the symbols keep
/// no `using`) has `SourceTable = "S Item"` of `DepA`. A workspace action
/// links to it: the link filter on `"S Item".Code` is never dropped.
#[test]
fn review_r12_symbol_only_linked_page() {
    const DEP: &str = "dededede-0000-4000-8000-000000000a12";
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("src")).unwrap();
    std::fs::write(
        d.path().join("app.json"),
        format!(
            r#"{{"id":"16316316-0000-4000-8000-000000000c12","name":"R12 Sym","publisher":"DR","version":"1.0.0.0","runtime":"14.0","target":"OnPrem",
            "dependencies":[{{"id":"{DEP}","name":"SymDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        d.path().join("src/W.al"),
        "namespace Ws;\n\nusing DepA;\nusing DepB;\n\ntable 50110 \"W Tab\"\n{\n    fields { field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n\npage 50111 \"W Page\"\n{\n    SourceTable = \"W Tab\";\n    actions { area(Processing) { action(A1) { RunObject = page \"S Card\"; RunPageLink = Code = field(Code); } } }\n}\n",
    )
    .unwrap();
    let symbols = format!(
        r#"{{"RuntimeVersion":"14.0","Namespaces":[{{"Name":"DepA","Tables":[{{"Id":50100,"Name":"S Item","Fields":[{{"Id":1,"Name":"Code","TypeDefinition":{{"Name":"Code"}}}}]}}]}},{{"Name":"DepB","Pages":[{{"Id":50101,"Name":"S Card","Properties":[{{"Name":"SourceTable","Value":"S Item"}}]}}]}}],"AppId":"{DEP}","Name":"SymDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_symbol_app(
        &d.path().join(".alpackages/probe_SymDep_1.0.0.0.app"),
        DEP,
        "SymDep",
        "1.0.0.0",
        &symbols,
    );
    let p = touches(d.path(), "50100", "Code", &[]);
    let got = r12_rows(&p);
    assert!(
        got.iter()
            .any(|x| x.0 == "Page \"W Page\"" && x.1 == "A1" && x.2 == "link-filter"),
        "the link filter is a row (a match or a candidate), never dropped: {got:?}"
    );
}

/// Fable r12's probe `s.al` (a split field header, `Other` then `Pic`).
const R12_S: &str = r#"table 50100 "S Host"
{
    fields
    {
        field(1; Code; Code[20]) { }
#if X
        field(2; Other; Media)
#else
        field(2; Pic; Media)
#endif
        { }
    }
    keys { key(PK; Code) { } }
}
table 50101 "S Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }
    keys { key(PK; Code) { } }
}
page 50102 "S Page"
{
    SourceTable = "S Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } } }
    var
        Pic: Record "S Glob";
}
"#;

/// Fable r12's adversarial probe `e1.al` (an object and a field in an arm).
const R12_E1: &str = r#"table 50100 "U Host"
{
    fields
    {
        field(1; Code; Code[20]) { }
#if X
        field(3; Flag; Boolean) { }
#endif
    }
    keys { key(PK; Code) { } }
}
table 50101 "U Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }
    keys { key(PK; Code) { } }
}
#if X
tableextension 50103 "U Ext" extends "U Host"
{
    fields { field(50103; Pic; Media) { } }
}
#endif
page 50102 "U Page"
{
    SourceTable = "U Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } field(C2; Flag) { } } }
    var
        Pic: Record "U Glob";
        Flag: Boolean;
}
"#;

/// Fable r12's adversarial probe `t1.al` (a table declared once per arm).
const R12_T1: &str = r#"#if X
table 50100 "T Host"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
#else
table 50100 "T Host"
{
    fields { field(1; Code; Code[20]) { } field(2; Pic; Media) { } }
    keys { key(PK; Code, Pic) { } }
}
#endif
table 50101 "T Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } field(3; Ref; Code[20]) { TableRelation = "T Host"; } }
    keys { key(PK; Code) { } }
}
page 50102 "T Page"
{
    SourceTable = "T Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } } }
    var
        Pic: Record "T Glob";
}
"#;

/// `t1.al`'s parts, to put its arms in the other order (sol r13).
const R12_T1_WITHOUT_PIC: &str = r#"table 50100 "T Host"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
"#;
const R12_T1_WITH_PIC: &str = r#"table 50100 "T Host"
{
    fields { field(1; Code; Code[20]) { } field(2; Pic; Media) { } }
    keys { key(PK; Code, Pic) { } }
}
"#;
const R12_T1_REST: &str = r#"table 50101 "T Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } field(3; Ref; Code[20]) { TableRelation = "T Host"; } }
    keys { key(PK; Code) { } }
}
page 50102 "T Page"
{
    SourceTable = "T Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } } }
    var
        Pic: Record "T Glob";
}
"#;

/// Sol r13's shape: a host field `Today` in an `#if` arm, a bare `Today`
/// column (the built-in where the field is absent).
const R13_TODAY: &str = r#"table 50120 "Y Host"
{
    fields
    {
        field(1; Code; Code[20]) { }
#if X
        field(2; Today; Date) { }
#endif
    }
    keys { key(PK; Code) { } }
}
page 50121 "Y Page"
{
    SourceTable = "Y Host";
    layout { area(Content) { field(C1; Today) { } } }
}
"#;

/// Fable r11's probe `h.al`.
const R11_H: &str = r#"namespace Probe.Ns;

table 50100 "H Host"
{
    fields
    {
        field(1; Code; Code[20]) { }
#if X
        field(2; Pic; Media) { }
#endif
    }
    keys { key(PK; Code) { } }
}

table 50101 "H Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } field(3; Amount; Decimal) { } }
    keys { key(PK; Code) { } }
}

page 50102 "H Page"
{
    SourceTable = "H Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } } }
    var
        Pic: Record "H Glob";
}

table 50103 "H Calc"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; S1; Decimal) { FieldClass = FlowField; CalcFormula = sum(Vendor.Inventory."H Glob".Amount where(Code = field(Code))); }
        field(3; S2; Decimal) { FieldClass = FlowField; CalcFormula = sum(Probe.Ns."H Glob".Amount where(Code = field(Code))); }
        field(4; R1; Code[20]) { TableRelation = Vendor.Inventory."H Glob"; }
        field(5; R2; Code[20]) { TableRelation = Probe.Ns."H Glob"; }
        field(6; R3; Code[20]) { TableRelation = "H Glob".Code; }
    }
}

page 50104 "H Other"
{
    SourceTable = Vendor.Inventory."H Glob";
    layout { area(Content) { field(O1; Rec.Amount) { } } }
}
"#;

/// Fable r11's probe `l.al`.
const R11_L: &str = r#"namespace Local;
table 50151 Item
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
page 50152 "L Bare"
{
    SourceTable = Vendor.Item;
}
page 50153 "L Rows"
{
    SourceTable = Vendor.Item;
    layout { area(Content) { field(R1; Rec.Code) { } } }
}
page 50154 "L Host"
{
    SourceTable = Item;
    actions { area(Processing) {
        action(A1) { RunObject = page "L Bare"; RunPageLink = Code = field(Code); }
        action(A2) { RunObject = page "L Rows"; RunPageLink = Code = field(Code); }
    } }
}
"#;

/// Fable r11's probe `v.al`.
const R11_V: &str = r#"namespace Vendor;
table 50150 Item
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
"#;

/// Fable r11's probe `m.al`.
const R11_M: &str = r#"table 50140 "M Base"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50141 "M Glob"
{
    fields { field(1; Code; Code[20]) { } field(2; HasValue; Boolean) { } }
    keys { key(PK; Code) { } }
}

tableextension 50142 "M Ext" extends 50140
{
    fields { field(50142; Pic; Media) { } field(50143; Extra; Code[20]) { } }
}

page 50144 "M Page"
{
    SourceTable = "M Base";
    layout { area(Content) { field(C1; Pic.HasValue) { } field(C2; Rec.Extra) { } } }
    var
        Pic: Record "M Glob";
}
"#;

/// Fable r10's probe `c.al`.
const R10_C: &str = r#"namespace Probe.Ns;

table 50120 "E Base"
{
    fields { field(1; Code; Code[20]) { } field(2; Ref; Code[20]) { } }
    keys { key(PK; Code) { } }
}

tableextension 50121 "E Ext" extends 50120
{
    fields { field(50121; ERel; Code[20]) { TableRelation = "E Base"; } }
}

page 50122 "E Page"
{
    SourceTable = "E Base";
    layout { area(Content) { field(B1; Rec.Code) { } } }
}

pageextension 50123 "E PExt" extends 50122
{
    layout { addlast(Content) { field(X1; Rec.Ref) { } field(X2; Rec.Code) { } } }
}

page 50124 "E Cond"
{
#if X
    SourceTable = "P Host";
#endif
    layout { area(Content) { field(K1; Pic.HasValue) { } } }
    var
        Pic: Record "P Glob";
}
"#;

/// Fable r10's probe `d.al`.
const R10_D: &str = r#"table 50140 "F Base"
{
    fields { field(1; Code; Code[20]) { } field(2; Ref; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50141 "F Other"
{
    fields { field(1; Code; Code[20]) { } field(2; Ref; Code[20]) { } }
    keys { key(PK; Code) { } }
}

tableextension 50142 "F Ext" extends 50140
{
    fields
    {
        field(50142; FRel; Code[20]) { TableRelation = "F Other" where(Ref = field(Code)); }
    }
}

tableextension 50143 "F ExtN" extends "F Base"
{
    fields
    {
        field(50143; FRelN; Code[20]) { TableRelation = "F Other" where(Ref = field(Code)); }
    }
}
"#;

/// Fable r9's probe `b.al` (r8's with the quoted-name table).
const R9_B: &str = r#"namespace Probe.Ns;

table 50110 "50100"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50113 "Q ""X"" T"
{
    fields { field(1; Code; Code[20]) { } field(2; Amt; Decimal) { } }
    keys { key(PK; Code) { } }
}

table 50112 "P Rel"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(3; ByName; Code[20]) { TableRelation = "50100".Code; }
        field(4; QRel; Code[20]) { TableRelation = "Q ""X"" T".Code; }
        field(5; QRel2; Code[20]) { TableRelation = "Q ""X"" T"; }
        field(6; QSum; Decimal) { FieldClass = FlowField; CalcFormula = sum("Q ""X"" T".Amt where(Code = field(Code))); }
    }
}

page 50114 "P QHost"
{
    SourceTable = "Q ""X"" T";
    layout { area(Content) { field(H1; Rec.Code) { } } }
}

page 50111 "P Act"
{
    SourceTable = "P Glob";
    actions
    {
        area(Processing)
        {
            action(W1)
            {
                RunObject =
#if X
                    page "P Clean"
#endif
                    ;
                RunPageLink = Code = field(Code);
            }
        }
    }
}
"#;

/// Fable r8's probe `a.al`.
const R8_A: &str = r#"namespace Probe.Ns;

table 50100 "P Host"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Pic; Media) { }
    }
    keys { key(PK; Code) { } }
}

table 50101 "P Glob"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; HasValue; Boolean) { }
    }
    keys { key(PK; Code) { } }
}

page 50102 "P Commented"
{
    SourceTable = Probe.Ns./* c */ "P Host";
    layout { area(Content) { field(C1; Pic.HasValue) { } field(C2; Rec.Code) { } } }
    var
        Pic: Record "P Glob";
}

page 50103 "P Clean"
{
    SourceTable = Probe.Ns."P Host";
    layout { area(Content) { field(D1; Pic.HasValue) { } field(D2; Rec.Code) { } } }
    var
        Pic: Record Probe.Ns."P Glob";
}
"#;

/// Fable r8's probe `b.al`.
const R8_B: &str = r#"namespace Probe.Ns;

table 50110 "50100"
{
    fields
    {
        field(1; Code; Code[20]) { }
    }
    keys { key(PK; Code) { } }
}

table 50112 "P Rel"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(3; ByName; Code[20]) { TableRelation = "50100".Code; }
    }
}

page 50111 "P Act"
{
    SourceTable = "P Glob";
    actions
    {
        area(Processing)
        {
            action(W1)
            {
                RunObject =
#if X
                    page "P Clean"
#endif
                    ;
                RunPageLink = Code = field(Code);
            }
        }
    }
}
"#;

/// The dependency's `Lib.al` (`dd`'s, which the workspace calls).
const DEP_LIB_AL_FOR_TEST: &str = r#"codeunit 10 "Dep Lib"
{
    procedure Outer()
    begin
        Inner();
    end;

    procedure Inner()
    var
        Cust: Record Customer;
    begin
        Cust.Insert();
        Commit();
    end;

    [IntegrationEvent(false, false)]
    procedure OnDepEvent()
    begin
    end;
}
"#;

/// `explain --field`: the summary line after the writers, the rows only under
/// `--detail`, and the JSON object the query's builder makes.
#[test]
fn explain_field_lists_declared_references() {
    let w = fixture();
    let w = w.to_str().unwrap();
    let base = ["explain", "--table", "DR Item", "--field", "Code"];
    let (text, code) = run(&[&base[..], &[w]].concat());
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains(
            "  declared references (metadata, not code): 30 in 7 objects — column 11, \
             request-page column 1, CalcFormula filter value 10, TableRelation target 4, link \
             value 4; candidates: 1 (source-table-differs-by-arm 1) (all: \
             --detail"
        ),
        "{text}"
    );
    assert!(
        !text.contains("column \"C1\""),
        "rows only under --detail: {text}"
    );
    let (detail, _) = run(&[&base[..], &[w, "--detail"]].concat());
    assert!(
        detail.contains("Page \"DR Card\": column \"C1\""),
        "{detail}"
    );
    let (json, code) = run(&[&base[..], &["--format", "json", "--", w]].concat());
    assert_eq!(code, 0, "{json}");
    let v: Value = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}: {json}"));
    let e = &v["field"]["declaredReferences"];
    let q = touches(&fixture(), "DR Item", "Code", &[]);
    assert_eq!(e["counts"], declared(&q)["counts"]);
    // The query document drops null keys and explain keeps them; the rows are
    // the same rows.
    let key = |v: &Value| -> Vec<(String, String, Value, Value)> {
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["holder"].as_str().unwrap().to_string(),
                    r["kind"].as_str().unwrap().to_string(),
                    r["site"].clone(),
                    r["candidate"].clone(),
                )
            })
            .collect()
    };
    assert_eq!(key(e), key(declared(&q)));
    // A declared reference is never a writer.
    assert!(v["field"]["writers"].as_array().unwrap().is_empty());
}
