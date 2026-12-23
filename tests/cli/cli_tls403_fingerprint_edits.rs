//! TLS-403 (CentralGauge Q-10): which source edits a finding's `fingerprint` and `looseFingerprint` survive.
//!
//! Each case analyzes one workspace in a base state and in an edited state through the real binary and compares both
//! keys per finding, matched by detector and the `// @tag` comment on the finding's line (so the same source site in
//! both states). The table this pins is in `docs/fingerprints.md` ("What an edit does to the keys"):
//!
//! - the object moved to another file and its two routines swapped: both keys survive;
//! - a local the findings do not name, renamed: both survive;
//! - a `Message` call added above the findings: both survive;
//! - the findings' own record variables renamed: `fingerprint` changes; `looseFingerprint` survives (the tables are
//!   known);
//! - a `Modify` or a `Get` on the same variable added above: the findings on the operations it renumbers change
//!   `fingerprint` (ENG-28's `#n`), except d4 (its key names the loop and the variable); `looseFingerprint` survives.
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

/// (detector, the `// @tag` on the finding's line) → the finding's keys.
type Findings = BTreeMap<(String, String), Keys>;

/// The detectors the fixture's findings come from, named: some are opt-in.
const DETECTORS: &str = "d1-db-op-in-loop,d3-missing-setloadfields,d4-repeated-lookup-in-loop,\
                         d10-self-modifying-loop,d11-modify-without-get,\
                         d22-flowfield-without-calcfields,d34-commit-in-loop";

/// Analyze `files` and key each finding by the fixture tag (`// @tag`) on its primary line: the tag names the
/// statement, so a finding is matched to the same source site in both states whatever the edit renames or shifts.
fn analyze(dir: &Path, files: &Files) -> Findings {
    let ws = dir.join("ws");
    match std::fs::remove_dir_all(&ws) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("clear {}: {e}", ws.display()),
        _ => {}
    }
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
        .args(["--detector", DETECTORS])
        .current_dir(dir)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "analyze exit {:?}: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("analyze json: {e}"));
    let mut by = BTreeMap::new();
    for f in v["payload"]["findings"].as_array().unwrap() {
        let loc = &f["primaryLocation"];
        // `ws:src/cu.al`: the root's name, then the path under it.
        let file = loc["file"].as_str().unwrap();
        let path = ws.join(file.split_once(':').map_or(file, |(_, p)| p));
        let text = std::fs::read_to_string(&path).unwrap();
        let line = text
            .lines()
            .nth(loc["line"].as_u64().unwrap() as usize - 1)
            .unwrap();
        let tag = line
            .split_once("// @")
            .unwrap_or_else(|| panic!("precondition: a tag on every finding's line: {line:?}"))
            .1;
        let key = (f["detector"].as_str().unwrap().to_string(), tag.to_string());
        let keys = (
            f["fingerprint"].as_str().unwrap().to_string(),
            f["looseFingerprint"].as_str().unwrap().to_string(),
        );
        assert!(
            by.insert(key.clone(), keys).is_none(),
            "precondition: one finding of a detector per tagged statement: {key:?}"
        );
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
    keys { key(PK; No) { } key(ByQty; Qty) { } }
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
/// CalcFields and a commit in a loop; retrievals with no SetLoadFields). `above` is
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
        {note} := 'x'; // @note
        if Entry.FindFirst() then // @entry-find
            Sum := Entry.Qty; // @entry-read
{above}
        // Keeps d10 firing (FAMILIES): ENG-720, a loop that changes a field in no key is safe.
        {item}.SetCurrentKey(Qty); // @key
        if {item}.FindSet() then // @findset
            repeat
                {item}Setup.Get('A'); // @get1
                Sum += {item}Setup.Rate; // @rate
                {item}Setup.Get('A'); // @get2
                Sum += {item}.Total; // @total
                {item}.Qty := Sum; // @qty
                {item}.Modify(); // @modify
                Commit(); // @commit
            until {item}.Next() = 0; // @next
        TryIt(); // @try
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
const FAMILIES: &[&str] = &["d1", "d3", "d4", "d10", "d22", "d34"];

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

/// Edit 3a: a statement of another class added above the findings (a `Message` call).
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
                codeunit("        Message('start'); // @above", "Item", "Note", false),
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
/// known). `Entry`'s d3 finding and the finding on no record variable (d34's commit) keep both.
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
        ("d1-db-op-in-loop get1", StrictOnly),
        ("d1-db-op-in-loop get2", StrictOnly),
        ("d1-db-op-in-loop modify", StrictOnly),
        ("d10-self-modifying-loop modify", StrictOnly),
        ("d22-flowfield-without-calcfields total", StrictOnly),
        ("d3-missing-setloadfields entry-find", Neither),
        ("d3-missing-setloadfields get1", StrictOnly),
        ("d34-commit-in-loop commit", Neither),
        ("d4-repeated-lookup-in-loop get1", StrictOnly),
    ]);
    let m = moved(&before, &after);
    assert_eq!(m, expected, "{m:#?}");
}

/// Edit 3b: a statement of a finding's own class added above it: `Item.Modify()` before the loop makes the loop's
/// `Modify` the second of its class (ENG-28's `#n`). The findings on that op (d1, d10) move their `fingerprint`;
/// every `looseFingerprint` stays; the findings on other ops keep both. The added `Modify` is itself a new d11
/// finding.
#[test]
fn same_class_modify_above() {
    let t = tempfile::tempdir().unwrap();
    let before = base_state(t.path());
    let after = analyze(
        t.path(),
        &vec![
            ("src/tables.al", TABLES.to_string()),
            (
                "src/cu.al",
                codeunit("        Item.Modify(); // @above", "Item", "Note", false),
            ),
        ],
    );
    use Moved::*;
    let expected = table([
        ("d1-db-op-in-loop get1", Neither),
        ("d1-db-op-in-loop get2", Neither),
        ("d1-db-op-in-loop modify", StrictOnly),
        ("d10-self-modifying-loop modify", StrictOnly),
        ("d11-modify-without-get above", New),
        ("d22-flowfield-without-calcfields total", Neither),
        ("d3-missing-setloadfields entry-find", Neither),
        ("d3-missing-setloadfields get1", Neither),
        ("d34-commit-in-loop commit", Neither),
        ("d4-repeated-lookup-in-loop get1", Neither),
    ]);
    let m = moved(&before, &after);
    assert_eq!(m, expected, "{m:#?}");
}

/// Edit 3c: a `Get` on the lookup's own variable added above the loop makes both of the loop's `Get`s one later in
/// their class. The d1 and d3 findings on them move their `fingerprint`. d4 does not: its key names the loop and the
/// variable, not the `Get`'s place. Every `looseFingerprint` stays; the added `Get` is itself a new d3 finding, and it
/// takes over the keys the loop's first `Get` had.
#[test]
fn same_class_get_above() {
    let t = tempfile::tempdir().unwrap();
    let before = base_state(t.path());
    let after = analyze(
        t.path(),
        &vec![
            ("src/tables.al", TABLES.to_string()),
            (
                "src/cu.al",
                codeunit(
                    "        ItemSetup.Get('B'); // @above",
                    "Item",
                    "Note",
                    false,
                ),
            ),
        ],
    );
    use Moved::*;
    let expected = table([
        ("d1-db-op-in-loop get1", StrictOnly),
        ("d1-db-op-in-loop get2", StrictOnly),
        ("d1-db-op-in-loop modify", Neither),
        ("d10-self-modifying-loop modify", Neither),
        ("d22-flowfield-without-calcfields total", Neither),
        ("d3-missing-setloadfields above", New),
        ("d3-missing-setloadfields entry-find", Neither),
        ("d3-missing-setloadfields get1", StrictOnly),
        ("d34-commit-in-loop commit", Neither),
        ("d4-repeated-lookup-in-loop get1", Neither),
    ]);
    let m = moved(&before, &after);
    assert_eq!(m, expected, "{m:#?}");
    // Key reuse: the added `Get` is now the first `Get` of its variable, so its new d3 finding carries BOTH keys the
    // loop's first `Get` had. A strict baseline suppresses the new finding and reports the old one as new; pairing on
    // keys names the wrong one (the count is still right).
    let d3 = |s: &Findings, tag: &str| {
        s[&("d3-missing-setloadfields".to_string(), tag.to_string())].clone()
    };
    assert_eq!(d3(&after, "above"), d3(&before, "get1"));
}
