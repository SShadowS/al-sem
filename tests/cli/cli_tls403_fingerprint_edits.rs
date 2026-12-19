//! TLS-403 (CentralGauge Q-10): which source edits a finding's `fingerprint` and `looseFingerprint` survive.
//!
//! Each case analyzes one workspace in a base state and in an edited state through the real binary and compares, per
//! finding (detector and routine; the fixture has at most one finding of a detector per routine), both keys. The
//! table this pins is in `docs/fingerprints.md` ("What an edit does to the keys"):
//!
//! - the object moved to another file, and the routines reordered within it: both keys survive;
//! - a local variable the finding does not name, renamed: both survive;
//! - an unrelated statement (another kind, variable or callee) added above the finding: both survive;
//! - the finding's own record variable renamed: `fingerprint` changes; `looseFingerprint` survives (every family here;
//!   the tables are known);
//! - a statement of the finding's own class (the same operation on the same variable) added above it: that finding's
//!   `fingerprint` changes (ENG-28's `#n`), its `looseFingerprint` survives.
//!
//! `--baseline` matches `fingerprint` only (`gate::baseline::apply_baseline`), so the last two are the edits a baseline
//! does not survive.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// The workspace's files: path under `ws/` → text.
type Files = Vec<(&'static str, String)>;

/// A finding's (`fingerprint`, `looseFingerprint`).
type Keys = (String, String);

/// (detector, `routine#n`) → the finding's keys.
type Findings = BTreeMap<(String, String), Keys>;

fn analyze(dir: &Path, files: &Files) -> Findings {
    let ws = dir.join("ws");
    let _ = std::fs::remove_dir_all(&ws);
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"e4030000-0000-4000-8000-000000000403","name":"T403","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    for (path, text) in files {
        let p = ws.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "ws", "--single-app", "--format", "json"])
        .current_dir(dir)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("analyze json: {e}"));
    // (detector, routine) → the findings' (line, keys), in line order: no edit here reorders a routine's lines.
    let mut groups: BTreeMap<(String, String), Vec<(u64, Keys)>> = BTreeMap::new();
    for f in v["payload"]["findings"].as_array().unwrap() {
        let loc = &f["primaryLocation"];
        groups
            .entry((
                f["detector"].as_str().unwrap().to_string(),
                loc["routineName"].as_str().unwrap_or("").to_string(),
            ))
            .or_default()
            .push((
                loc["line"].as_u64().unwrap(),
                (
                    f["fingerprint"].as_str().unwrap().to_string(),
                    f["looseFingerprint"].as_str().unwrap().to_string(),
                ),
            ));
    }
    let mut by = BTreeMap::new();
    for ((d, r), mut v) in groups {
        v.sort();
        for (n, (_, keys)) in v.into_iter().enumerate() {
            by.insert((d.clone(), format!("{r}#{n}")), keys);
        }
    }
    by
}

const TABLES: &str = r#"table 50403 "T403 Item"
{
    fields
    {
        field(1; No; Integer) { }
        field(2; Qty; Decimal) { }
        field(3; Total; Decimal) { FieldClass = FlowField; CalcFormula = sum("T403 Entry".Qty where(Item = field(No))); }
    }
    keys { key(PK; No) { } }
}

table 50404 "T403 Entry"
{
    fields { field(1; Id; Integer) { } field(2; Item; Integer) { } field(3; Qty; Decimal) { } field(4; Note; Text[50]) { } }
    keys { key(PK; Id) { } }
}

table 50406 "T403 Setup"
{
    fields { field(1; Code; Code[10]) { } field(2; Rate; Decimal) { } field(3; Name; Text[50]) { } }
    keys { key(PK; Code) { } }
}
"#;

/// The codeunit: `Work` holds the findings (record ops, a repeated literal lookup, a FlowField read with no
/// CalcFields and a commit in a loop; retrievals with no SetLoadFields; an ignored TryFunction result). `above` is
/// inserted before its loop; `item` names the loop's record variable (and prefixes the lookup's, `{item}Setup`);
/// `note` names an unrelated local; `swap` puts `TryIt` before `Work`. `Entry` is never renamed: its d3 finding is the
/// control of the rename case.
fn codeunit(above: &str, item: &str, note: &str, swap: bool) -> String {
    let work = format!(
        r#"    procedure Work()
    var
        {item}: Record "T403 Item";
        {item}Setup: Record "T403 Setup";
        Entry: Record "T403 Entry";
        {note}: Text;
        Sum: Decimal;
    begin
        {note} := 'x';
        if Entry.FindFirst() then
            Sum := Entry.Qty;
{above}
        if {item}.FindSet() then
            repeat
                {item}Setup.Get('A');
                Sum += {item}Setup.Rate;
                {item}Setup.Get('A');
                Sum += {item}.Total;
                {item}.Qty := Sum;
                {item}.Modify();
                Commit();
            until {item}.Next() = 0;
        TryIt();
    end;
"#
    );
    let try_it = r#"    [TryFunction]
    local procedure TryIt()
    begin
        Error('x');
    end;
"#;
    let (first, second) = if swap {
        (try_it, work.as_str())
    } else {
        (work.as_str(), try_it)
    };
    format!("codeunit 50405 \"T403 Cu\"\n{{\n{first}\n{second}}}\n")
}

fn base() -> Files {
    vec![
        ("src/tables.al", TABLES.to_string()),
        ("src/cu.al", codeunit("", "Item", "Note", false)),
    ]
}

/// The detector-id prefixes (`d1-`) of the base state's findings.
fn families(by: &Findings) -> Vec<String> {
    let mut f: Vec<String> = by
        .keys()
        .map(|(d, _)| d.split('-').next().unwrap().to_string())
        .collect();
    f.dedup();
    f
}

/// The CentralGauge families this fixture must fire (a fixture that stops firing one fails here).
const FAMILIES: &[&str] = &["d1", "d3", "d4", "d10", "d22", "d34", "d53"];

fn base_state(dir: &Path) -> Findings {
    let b = analyze(dir, &base());
    let fam = families(&b);
    for f in FAMILIES {
        assert!(
            fam.iter().any(|x| x == f),
            "precondition: the base fires {f}: {b:#?}"
        );
    }
    b
}

/// Edit 1: the codeunit moved to another file (a folder of its own), its routines reordered. Neither a path nor a
/// position is in either key.
#[test]
fn object_moved_to_another_file_keeps_both_keys() {
    let t = tempfile::tempdir().unwrap();
    let before = base_state(t.path());
    let after = analyze(
        t.path(),
        &vec![
            ("src/tables.al", TABLES.to_string()),
            ("src/moved/elsewhere.al", codeunit("", "Item", "Note", true)),
        ],
    );
    assert_eq!(after, before);
}

/// Edit 2a: a local the findings do not name, renamed. Its name is in no key.
#[test]
fn unrelated_local_renamed_keeps_both_keys() {
    let t = tempfile::tempdir().unwrap();
    let before = base_state(t.path());
    let after = analyze(
        t.path(),
        &vec![
            ("src/tables.al", TABLES.to_string()),
            ("src/cu.al", codeunit("", "Item", "Remark", false)),
        ],
    );
    assert_eq!(after, before);
}

/// Edit 3a: a statement of another class added above the findings (a `Message` call and an op on another variable).
#[test]
fn unrelated_statement_above_keeps_both_keys() {
    let t = tempfile::tempdir().unwrap();
    let before = base_state(t.path());
    let after = analyze(
        t.path(),
        &vec![
            ("src/tables.al", TABLES.to_string()),
            (
                "src/cu.al",
                codeunit("        Message('start');", "Item", "Note", false),
            ),
        ],
    );
    assert_eq!(after, before);
}

/// How one finding's keys compare between two states.
#[derive(Debug, PartialEq)]
enum Moved {
    /// Both keys equal.
    Neither,
    /// `fingerprint` changed, `looseFingerprint` equal.
    StrictOnly,
    /// Both changed.
    Both,
    /// Only in the edited state (the edit itself is a new problem).
    New,
}

fn moved(before: &Findings, after: &Findings) -> BTreeMap<String, Moved> {
    for k in before.keys() {
        assert!(
            after.contains_key(k),
            "precondition: every base finding is still there: {k:?}"
        );
    }
    after
        .iter()
        .map(|(k, (s2, l2))| {
            let m = match before.get(k) {
                None => Moved::New,
                Some((s, l)) => match (s == s2, l == l2) {
                    (true, true) => Moved::Neither,
                    (false, true) => Moved::StrictOnly,
                    (false, false) => Moved::Both,
                    (true, false) => panic!("loose moved with strict kept: {k:?}"),
                },
            };
            (format!("{} {}", k.0, k.1), m)
        })
        .collect()
}

fn table<const N: usize>(rows: [(&str, Moved); N]) -> BTreeMap<String, Moved> {
    rows.into_iter().map(|(k, m)| (k.to_string(), m)).collect()
}

/// Edit 2b: the findings' own record variables renamed (`Item` → `Itm`, `ItemSetup` → `ItmSetup`). The variable is in
/// the site key, so every finding on them moves its `fingerprint`; every `looseFingerprint` stays (their tables are
/// known). `Entry`'s d3 finding and the findings on no record variable (d34's commit, d53's call) keep both.
#[test]
fn own_record_variable_renamed() {
    let t = tempfile::tempdir().unwrap();
    let before = base_state(t.path());
    let after = analyze(
        t.path(),
        &vec![
            ("src/tables.al", TABLES.to_string()),
            ("src/cu.al", codeunit("", "Itm", "Note", false)),
        ],
    );
    use Moved::*;
    let expected = table([
        ("d1-db-op-in-loop Work#0", StrictOnly),
        ("d1-db-op-in-loop Work#1", StrictOnly),
        ("d1-db-op-in-loop Work#2", StrictOnly),
        ("d10-self-modifying-loop Work#0", StrictOnly),
        ("d22-flowfield-without-calcfields Work#0", StrictOnly),
        ("d3-missing-setloadfields Work#0", Neither),
        ("d3-missing-setloadfields Work#1", StrictOnly),
        ("d34-commit-in-loop Work#0", Neither),
        ("d4-repeated-lookup-in-loop Work#0", StrictOnly),
        ("d53-ignored-tryfunction-result Work#0", Neither),
    ]);
    let m = moved(&before, &after);
    assert_eq!(m, expected, "{m:#?}");
}

/// Edit 3b: a statement of a finding's own class added above it: `Item.Modify()` before the loop makes the loop's
/// `Modify` the second of its class (ENG-28's `#n`). The findings on that op (d1's third, d10) move their
/// `fingerprint`; every `looseFingerprint` stays; the findings on other ops keep both. The added `Modify` is itself a
/// new d11 finding.
#[test]
fn same_class_statement_above() {
    let t = tempfile::tempdir().unwrap();
    let before = base_state(t.path());
    let after = analyze(
        t.path(),
        &vec![
            ("src/tables.al", TABLES.to_string()),
            (
                "src/cu.al",
                codeunit("        Item.Modify();", "Item", "Note", false),
            ),
        ],
    );
    use Moved::*;
    let expected = table([
        ("d1-db-op-in-loop Work#0", Neither),
        ("d1-db-op-in-loop Work#1", Neither),
        ("d1-db-op-in-loop Work#2", StrictOnly),
        ("d10-self-modifying-loop Work#0", StrictOnly),
        ("d11-modify-without-get Work#0", New),
        ("d22-flowfield-without-calcfields Work#0", Neither),
        ("d3-missing-setloadfields Work#0", Neither),
        ("d3-missing-setloadfields Work#1", Neither),
        ("d34-commit-in-loop Work#0", Neither),
        ("d4-repeated-lookup-in-loop Work#0", Neither),
        ("d53-ignored-tryfunction-result Work#0", Neither),
    ]);
    let m = moved(&before, &after);
    assert_eq!(m, expected, "{m:#?}");
}
