//! ENG-1368: `policy check` says so where a rule names a table or a field that isn't found. Such a rule
//! matched nothing and looked like one that was checked and kept.
//!
//! Each row of [`ROWS`] is one rule: its `when` and `except`, and the lines that the text shows for it.

use std::path::Path;

use serde_json::Value;

const OWN: &str = r#"table 53801 "Kiln"
{
    fields
    {
        field(1; Mark; Integer) { }
        field(2; "Heat Now"; Integer) { }
        field(3; "Lid ""A"""; Integer) { }
        field(4; """Nail"""; Integer) { }
    }
    keys { key(PK; Mark) { } }
}
tableextension 53802 "Far Kiln Ext" extends "Far Kiln"
{
    fields { field(53802; Ash; Integer) { } }
}
codeunit 53803 "Kiln Hand"
{
    procedure Warm(var K: Record "Kiln") begin K."Heat Now" := 1; K.Modify(); end;
    procedure Shut(var K: Record "Kiln") begin K."Lid ""A""" := 1; K.Modify(); end;
    procedure Hang(var K: Record "Kiln") begin K."""Nail""" := 1; K.Modify(); end;
    procedure Sweep(var F: Record "Far Kiln") begin F.Ash := 1; F.Modify(); end;
}
"#;
const FAR: &str = r#"table 53811 "Far Kiln"
{
    fields { field(1; Mark; Integer) { } field(2; Soot; Integer) { } }
    keys { key(PK; Mark) { } }
}
table 53812 "Far Bin"
{
    fields { field(1; Mark; Integer) { } }
    keys { key(PK; Mark) { } }
}
"#;
const PIN: &str = "    requires:\n      rule.kind: TestField\n";

const COUNTED: &str = "counted";
const NOT: &str = "not checked";

/// `(id, when, except, whether it is a pin, what the text shows)`.
type Row = (
    &'static str,
    &'static str,
    &'static str,
    bool,
    &'static [&'static str],
);
const ROWS: &[Row] = &[
    // Names that are found: no note, in any letter case and from an extension too.
    (
        "a-found",
        "write.table: kiln, write.field: HEAT NOW",
        "",
        true,
        &[COUNTED],
    ),
    (
        "a-of-ext",
        "write.table: Far Kiln, write.field: ash",
        "",
        true,
        &[COUNTED],
    ),
    (
        "a-system",
        "write.table: Kiln, write.field: SystemId",
        "",
        true,
        &[COUNTED],
    ),
    (
        "a-system-row",
        "write.table: Kiln, write.field: systemRowVersion",
        "",
        true,
        &[COUNTED],
    ),
    ("a-any-table", "write.field: Ash", "", true, &[COUNTED]),
    (
        "a-pattern",
        "write.table: Kl*, write.field: Hoot?",
        "",
        true,
        &[COUNTED],
    ),
    (
        "a-fact",
        "capability.op: modify, capability.resource.table.name: Kiln",
        "",
        false,
        &[COUNTED],
    ),
    // A table that our code never uses.
    ("a-unused", "write.table: Far Bin", "", true, &[COUNTED]),
    // The field is looked up in the table beside it, not in the rule's first one.
    (
        "a-not-other",
        "write.table: Kiln, not: { write.table: Far Kiln, write.field: Ash }",
        "",
        true,
        &[COUNTED],
    ),
    // Tables.
    (
        "b-pin",
        "write.table: Kilm, write.field: Heat Now",
        "",
        true,
        &[NOT, "when: no loaded app has the table \"Kilm\"."],
    ),
    (
        "b-extension",
        "write.table: Far Kiln Ext",
        "",
        true,
        &[NOT, "when: no loaded app has the table \"Far Kiln Ext\"."],
    ),
    (
        "b-fact",
        "capability.op: modify, capability.resource.table.name: [Kilm, Kilns]",
        "",
        false,
        &[
            NOT,
            "when: no loaded app has the table \"Kilm\".",
            "when: no loaded app has the table \"Kilns\".",
        ],
    ),
    (
        "b-some",
        "capability.op: modify, capability.resource.table.name: [Kiln, Kilm]",
        "",
        false,
        &[COUNTED, "when: no loaded app has the table \"Kilm\"."],
    ),
    (
        "b-not",
        "capability.op: modify, not: { capability.resource.table.name: Kilm }",
        "",
        false,
        &[
            COUNTED,
            "when, under a not: no loaded app has the table \"Kilm\".",
        ],
    ),
    (
        "b-number",
        "write.table: \"53801\"",
        "",
        true,
        &[
            NOT,
            "when: no loaded app has the table \"53801\". A table's number isn't understood here: write the table's \
             name.",
        ],
    ),
    (
        "b-except",
        "capability.op: modify",
        "capability.resource.table.name: Kilm",
        false,
        &[COUNTED, "except: no loaded app has the table \"Kilm\"."],
    ),
    (
        "b-except-number",
        "capability.op: modify",
        "capability.resource.table.name: \"53801\"",
        false,
        &[
            COUNTED,
            "except: no loaded app has the table \"53801\". A table's number isn't understood here: write the \
             table's name.",
        ],
    ),
    // An exception for every known table leaves nothing of a rule about tables, in each way to write one.
    (
        "b-except-not",
        "capability.op: modify",
        "not: { capability.resource.table.name: Kilm }",
        false,
        &[
            NOT,
            "except, under a not: no loaded app has the table \"Kilm\".",
        ],
    ),
    (
        "b-except-kind",
        "any: [{ capability.resourceKind: table }, { capability.op: [insert, modify] }]",
        "not: { capability.resource.table.name: Kilm }",
        false,
        &[
            NOT,
            "except, under a not: no loaded app has the table \"Kilm\".",
        ],
    ),
    // But a commit or an HTTP call has no table, so it stays in the rule.
    (
        "b-except-commit",
        "capability.op: [modify, commit]",
        "not: { capability.resource.table.name: Kilm }",
        false,
        &[
            COUNTED,
            "except, under a not: no loaded app has the table \"Kilm\".",
        ],
    ),
    (
        "b-except-http",
        "any: [{ capability.op: modify }, { capability.resourceKind: http }]",
        "not: { capability.resource.table.name: Kilm }",
        false,
        &[
            COUNTED,
            "except, under a not: no loaded app has the table \"Kilm\".",
        ],
    ),
    (
        "b-except-some",
        "capability.op: modify",
        "any: [{ capability.resource.table.name: Kiln }, { not: { capability.resource.table.name: [Kiln, Kilm] } }]",
        false,
        &[
            COUNTED,
            "except, under a not: no loaded app has the table \"Kilm\".",
        ],
    ),
    (
        "b-empty",
        "write.table: []",
        "",
        true,
        &[NOT, "its list of names is empty."],
    ),
    (
        "b-half-quoted",
        "write.table: '\"Kiln'",
        "",
        true,
        &[NOT, "when: no loaded app has the table \"\"Kiln\"."],
    ),
    // Two quotes with nothing between them stay as written.
    (
        "b-only-quotes",
        "write.table: '\"\"'",
        "",
        true,
        &[NOT, "when: no loaded app has the table \"\"\"\"."],
    ),
    // Fields.
    (
        "c-pin",
        "write.table: Kiln, write.field: Heat",
        "",
        true,
        &[
            NOT,
            "when: the table \"Kiln\" does not have the field \"Heat\".",
        ],
    ),
    (
        "c-of-another",
        "write.table: Kiln, write.field: Ash",
        "",
        true,
        &[
            NOT,
            "when: the table \"Kiln\" does not have the field \"Ash\".",
        ],
    ),
    (
        "c-any-table",
        "write.field: Hoot",
        "",
        true,
        &[NOT, "when: no loaded table has the field \"Hoot\"."],
    ),
    // A pattern that fits a table, and one that fits none.
    (
        "c-pattern",
        "write.table: Kil*, write.field: Ash",
        "",
        true,
        &[
            NOT,
            "when: no table that the rule names has the field \"Ash\".",
        ],
    ),
    (
        "c-no-pattern",
        "write.table: Klin*, write.field: Hoot",
        "",
        true,
        &[NOT, "when: no loaded table has the field \"Hoot\"."],
    ),
    (
        "c-some",
        "write.table: Kiln, any: [{ write.field: Heat }, { write.field: Heat Now }]",
        "",
        true,
        &[
            COUNTED,
            "when: the table \"Kiln\" does not have the field \"Heat\".",
        ],
    ),
    (
        "c-except",
        "write.table: Kiln",
        "write.field: Heat",
        true,
        &[
            COUNTED,
            "except: the table \"Kiln\" does not have the field \"Heat\".",
        ],
    ),
    (
        "c-not",
        "write.table: Kiln, not: { write.field: Heat }",
        "",
        true,
        &[
            COUNTED,
            "when, under a not: the table \"Kiln\" does not have the field \"Heat\".",
        ],
    ),
    (
        "c-except-not",
        "write.table: Kiln",
        "not: { write.field: Heat }",
        true,
        &[
            NOT,
            "except, under a not: the table \"Kiln\" does not have the field \"Heat\".",
        ],
    ),
    // One true part of an `any` is enough.
    (
        "c-except-any",
        "write.table: Kiln",
        "any: [{ write.field: Mark }, { not: { write.field: Heat } }]",
        true,
        &[
            NOT,
            "except, under a not: the table \"Kiln\" does not have the field \"Heat\".",
        ],
    ),
    (
        "c-except-too",
        "write.table: Kiln, write.field: Heat",
        "write.table: Kilm",
        true,
        &[
            NOT,
            "when: the table \"Kiln\" does not have the field \"Heat\".",
            "except: no loaded app has the table \"Kilm\".",
        ],
    ),
    (
        "c-list",
        "write.table: [Kiln, Kilm], write.field: Ash",
        "",
        true,
        &[
            NOT,
            "when: no loaded app has the table \"Kilm\".",
            "when: no table that the rule names has the field \"Ash\".",
        ],
    ),
    // The same with the tables in an `any`.
    (
        "c-any-tables",
        "any: [{ write.table: Kiln }, { write.table: Far Bin }], write.field: Ash",
        "",
        true,
        &[
            NOT,
            "when: no table that the rule names has the field \"Ash\".",
        ],
    ),
    (
        "c-branches",
        "any: [{ write.table: Kiln, write.field: Ash }, { write.table: Far Kiln, write.field: Heat Now }]",
        "",
        true,
        &[
            NOT,
            "when: the table \"Kiln\" does not have the field \"Ash\".",
            "when: the table \"Far Kiln\" does not have the field \"Heat Now\".",
        ],
    ),
];

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn app_json(id: char, name: &str, deps: &str) -> String {
    format!(
        r#"{{"id":"13680000-0000-4000-8000-00000000000{id}","name":"{name}","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{deps}]}}"#
    )
}

const FAR_ID: &str = "13680000-0000-4000-8000-00000000000f";

/// `alsem policy check` of `rows` over the program above and `more`; `far`: with the app Far loaded.
fn check(rows: &[&Row], far: bool, more: &str, format: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let ws = own_app(dir.path(), OWN);
    write(&ws.join("src/More.al"), more);
    if far {
        write(
            &ws.join("al-sem.dependencies.json"),
            r#"{"sources":["../far"]}"#,
        );
        write(&dir.path().join("far/app.json"), &app_json('f', "Far", ""));
        write(&dir.path().join("far/src/Far.al"), FAR);
    }
    run(&ws, rows, format)
}

/// The workspace with `own` as its code; it depends on Far.
fn own_app(dir: &Path, own: &str) -> std::path::PathBuf {
    let ws = dir.join("ws");
    let dep = format!(r#"{{"id":"{FAR_ID}","name":"Far","publisher":"t","version":"1.0.0.0"}}"#);
    write(&ws.join("app.json"), &app_json('a', "Kilns", &dep));
    write(&ws.join("src/Own.al"), own);
    ws
}

fn run(ws: &Path, rows: &[&Row], format: &str) -> String {
    let rules: String = (rows.iter())
        .map(|(id, when, except, pin, _)| {
            let except = match *except {
                "" => String::new(),
                e => format!("    except: {{ {e} }}\n"),
            };
            let pin = if *pin { PIN } else { "" };
            format!(
                "  - id: {id}\n    severity: medium\n    onUnknown: fail-open\n    when: {{ {when} }}\n{except}{pin}"
            )
        })
        .collect();
    write(
        &ws.join("own.yaml"),
        &format!("version: 2\nrules:\n{rules}"),
    );
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check", ws.to_str().unwrap(), "--policy"])
        .arg(ws.join("own.yaml"))
        .args(["--format", format])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    String::from_utf8(out.stdout).unwrap()
}

/// The rule's own line, [`COUNTED`] for its counts, and the lines under it.
fn shown(text: &str, id: &str) -> Vec<String> {
    let head = format!("\t{id}: ");
    let mut lines = text.lines().skip_while(|l| !l.starts_with(&head));
    let own = lines.next().unwrap().strip_prefix(&head).unwrap();
    let own = if own.starts_with("evaluated=") {
        COUNTED
    } else {
        own
    };
    (std::iter::once(own).chain(lines.map_while(|l| l.strip_prefix("\t\t"))))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_rule_says_which_of_its_names_are_not_found() {
    let rows: Vec<&Row> = ROWS.iter().collect();
    let text = check(&rows, true, "", "human");
    for (id, .., want) in ROWS {
        assert_eq!(shown(&text, id), *want, "{id}\n{text}");
    }
}

/// A name in the policy may have AL's quotes: the rule then finds what it finds without them.
/// DISCRIMINATION: without `without_al_quotes` the quoted rules find nothing; without the name as written in
/// `name_match`, `""Nail""`, which 3.1.0 finds, finds nothing.
#[test]
fn a_name_in_al_quotes_is_the_same_name() {
    let report_except = |when: &'static str, except: &'static str, pin: bool| {
        let row: Row = ("quoted", when, except, pin, &[]);
        let text = check(&[&row], true, "", "json");
        let v: Value = serde_json::from_str(&text).unwrap();
        (v["ruleSummaries"].clone(), v["findings"].clone())
    };
    let report = |when, pin| report_except(when, "", pin);
    for (plain, quoted, pin) in [
        (
            "write.table: Kiln, write.field: Heat Now",
            "write.table: '\"Kiln\"', write.field: '\"Heat Now\"'",
            true,
        ),
        (
            "write.table: Kiln, write.field: 'Lid \"\"A\"\"'",
            "write.table: Kiln, write.field: '\"Lid \"\"A\"\"\"'",
            true,
        ),
        (
            "write.table: Kiln, write.field: '\"\"Nail\"\"'",
            "write.table: Kiln, write.field: '\"\"\"Nail\"\"\"'",
            true,
        ),
        (
            "write.table: Kil*, write.field: Heat*",
            "write.table: '\"Kil*\"', write.field: '\"Heat*\"'",
            true,
        ),
        (
            "capability.op: modify, capability.resource.table.name: Far Kiln",
            "capability.op: modify, capability.resource.table.name: ['\"Far Kiln\"']",
            false,
        ),
    ] {
        let want = report(plain, pin);
        assert_eq!(want.0[0]["findingsEmitted"], 1, "{plain}: {want:#?}");
        assert_eq!(report(quoted, pin), want, "{quoted}");
    }
    // In `except` too: what it names is taken out.
    let heat = "write.table: Kiln, write.field: Heat Now";
    let want = report_except(heat, "write.field: Heat Now", true);
    assert_eq!(want.0[0]["findingsEmitted"], 0, "{want:#?}");
    let quoted = "write.field: '\"Heat Now\"'";
    assert_eq!(report_except(heat, quoted, true), want);
}

/// A rule that wasn't checked is no all-clear, and a run with every name found still is one.
#[test]
fn a_run_with_an_unchecked_rule_gives_no_all_clear() {
    let of = |id: &str| ROWS.iter().find(|r| r.0 == id).unwrap();
    let text = check(&[of("b-pin")], true, "", "human");
    assert!(
        text.contains("No policy findings, but not every rule was checked."),
        "{text}"
    );
    let text = check(&[of("a-system")], true, "", "human");
    assert!(text.contains("No policy findings.\n"), "{text}");
}

/// Less knowledge makes nothing firmer: a field may be in an app that isn't loaded, and a field or a table in
/// a file that can't be read whole.
/// DISCRIMINATION: each of `has_every_app` and `lost_code` in `no_field`, and `lost_code` in `no_table`, is the
/// only one that keeps its rows from saying "does not have" or "no loaded app has".
#[test]
fn a_name_that_may_be_elsewhere_could_not_be_checked() {
    let of = |id: &str| ROWS.iter().find(|r| r.0 == id).unwrap();
    let rows = [
        of("c-pin"),
        of("c-any-table"),
        of("a-found"),
        of("b-pin"),
        of("b-except"),
    ];
    let torn = "codeunit 53805 \"Torn\"\n{\n    procedure P() begin end;\n}\n@@@ { (\n";
    for (far, more, why) in [
        (
            false,
            "",
            "an app isn't loaded, or only in an older version",
        ),
        (true, torn, "some code can't be read"),
    ] {
        let text = check(&rows, far, more, "human");
        let table = |what: &str| {
            if far {
                format!("alsem could not check whether a loaded app has {what}, since {why}.")
            } else {
                format!("no loaded app has {what}.")
            }
        };
        let kilm = table("the table \"Kilm\"");
        let mut except = vec![COUNTED.to_string(), format!("except: {kilm}")];
        if far {
            // ENG-1365: this rule asks about calls too, and the one procedure that passes is in the torn file.
            except.push(
                "For 1 of 1 passed procedures, alsem didn't see everything they run: code lost to a parse error (1). \
                 With `requireCoverage: complete` they don't pass."
                    .to_string(),
            );
        }
        let want = [
            (
                "c-pin",
                vec![
                    NOT.to_string(),
                    format!(
                        "when: alsem could not check whether the table \"Kiln\" has the field \"Heat\", since {why}."
                    ),
                ],
            ),
            (
                "c-any-table",
                vec![
                    NOT.to_string(),
                    format!(
                        "when: alsem could not check whether a table has the field \"Hoot\", since {why}."
                    ),
                ],
            ),
            ("a-found", vec![COUNTED.to_string()]),
            ("b-pin", vec![NOT.to_string(), format!("when: {kilm}")]),
            ("b-except", except),
        ];
        for (id, lines) in want {
            assert_eq!(shown(&text, id), lines, "far {far}: {id}\n{text}");
        }
    }
}

/// An app that is loaded in an older version than asked for may lack the field as well.
#[test]
fn a_field_may_be_in_the_newer_version_that_is_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let ws = own_app(dir.path(), OWN);
    let dep = format!(r#"{{"id":"{FAR_ID}","name":"Far","publisher":"t","version":"2.0.0.0"}}"#);
    write(&ws.join("app.json"), &app_json('a', "Kilns", &dep));
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[],"AppId":"{FAR_ID}","Name":"Far","Publisher":"t","Version":"1.0.0.0"}}"#
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/t_Far_1.0.0.0.app"),
        FAR_ID,
        "Far",
        "1.0.0.0",
        &symbols,
    );
    let of = ROWS.iter().find(|r| r.0 == "c-pin").unwrap();
    let text = run(&ws, &[of], "human");
    assert_eq!(
        shown(&text, "c-pin"),
        [
            NOT,
            "when: alsem could not check whether the table \"Kiln\" has the field \"Heat\", since an app isn't loaded, \
             or only in an older version."
        ],
        "{text}"
    );
}

/// Our code changes a record of a table that isn't loaded. A rule on that table leaves it open, and an exception
/// for every known table doesn't take it out: neither rule is "not checked".
/// DISCRIMINATION: each of the two conditions on the results in `not_checked` is the only one for its rule.
#[test]
fn a_rule_that_found_or_left_something_open_keeps_its_counts() {
    let rows: [Row; 2] = [
        (
            "open",
            "capability.op: modify, capability.resource.table.name: Far Kiln",
            "",
            false,
            &[],
        ),
        (
            "found",
            "capability.op: modify",
            "not: { capability.resource.table.name: Kilm }",
            false,
            &[],
        ),
    ];
    let rows: Vec<&Row> = rows.iter().collect();
    let text = check(&rows, false, "", "human");
    assert_eq!(shown(&text, "open")[0], COUNTED, "{text}");
    assert_eq!(shown(&text, "found")[0], COUNTED, "{text}");
    let v: Value = serde_json::from_str(&check(&rows, false, "", "json")).unwrap();
    let results: Vec<_> = (v["ruleSummaries"].as_array().unwrap().iter())
        .map(|s| {
            (
                s["findingsEmitted"].as_u64(),
                s["routinesSkippedUnknown"].as_u64(),
            )
        })
        .collect();
    // In the order of their ids: "found", "open".
    assert_eq!(results, [(Some(1), Some(0)), (Some(0), Some(1))], "{v:#?}");
}

/// A rule on `capability.via` is asked about each way that a procedure reaches the change (ENG-1370). A name that
/// isn't found leaves nothing of it for any way; an exception that holds for one way only leaves the other.
/// DISCRIMINATION: with one way only, "by-call" or "by-run" has no finding; without the exception in
/// `nothing_left`, "all-out" shows its counts.
#[test]
fn a_rule_about_the_way_is_not_checked_either_when_nothing_is_left() {
    const TWO_WAYS: &str = r#"codeunit 53804 "Kiln Boy"
{
    procedure Twice(var K: Record "Kiln") var Hand: Codeunit "Kiln Hand"; begin Hand.Warm(K); Codeunit.Run(Codeunit::"Kiln Lad"); end;
}
codeunit 53805 "Kiln Lad"
{
    trigger OnRun() var K: Record "Kiln"; begin K.Modify(); end;
}
"#;
    const KILM: &str = "no loaded app has the table \"Kilm\".";
    const BY_CALL: &str = "capability.op: modify, capability.via: call";
    const BOTH: &str = "capability.op: modify, capability.via: [call, object-run]";
    let on = |way: &str, table: &str| format!("{way}, capability.resource.table.name: {table}");
    let not_kilm = "not: { capability.resource.table.name: Kilm }";
    let by_run = on("capability.op: modify, capability.via: object-run", "Kiln");
    // The rule, its `when` and `except`, its findings, and what stands under it.
    let cases = [
        ("by-call", on(BY_CALL, "Kiln"), String::new(), 1, None),
        ("by-run", by_run, String::new(), 1, None),
        ("typo", on(BOTH, "Kilm"), String::new(), 0, Some("when")),
        (
            "all-out",
            BOTH.to_string(),
            not_kilm.to_string(),
            0,
            Some("except, under a not"),
        ),
        (
            "one-way-out",
            BOTH.to_string(),
            format!("capability.via: call, {not_kilm}"),
            1,
            Some("except, under a not"),
        ),
    ];
    let rows: Vec<Row> = (cases.iter())
        .map(|(id, when, except, ..)| {
            let text = |t: &String| -> &'static str { t.clone().leak() };
            (*id, text(when), text(except), false, &[] as &[&str])
        })
        .collect();
    let rows: Vec<&Row> = rows.iter().collect();
    let text = check(&rows, true, TWO_WAYS, "human");
    let v: Value = serde_json::from_str(&check(&rows, true, TWO_WAYS, "json")).unwrap();
    let summaries = v["ruleSummaries"].as_array().unwrap();
    for (id, _, _, findings, part) in cases {
        let s = (summaries.iter()).find(|s| s["ruleId"] == id).unwrap();
        assert_eq!(s["findingsEmitted"], findings, "{id}\n{text}");
        let own = if findings == 0 { NOT } else { COUNTED };
        let note = part.map(|p| format!("{p}: {KILM}"));
        let want: Vec<String> = (std::iter::once(own.to_string()).chain(note)).collect();
        assert_eq!(shown(&text, id), want, "{id}\n{text}");
    }
}

/// An extension whose fields alsem can't connect with their table stands in the way of a flat "does not have"
/// for the tables that it may extend, and for no other. In a package without source that is each extension;
/// its own name is no table's.
/// DISCRIMINATION: without `unplaced` the rows of Far Kiln say "does not have"; with every extension of
/// `unplaced` counted, whatever its base, those of Kiln say "could not check".
#[test]
fn an_extension_that_is_not_connected_makes_its_own_table_unsure() {
    let row = |id, when| -> Row { (id, when, "", true, &[]) };
    let rows = [
        row("far-ash", "write.table: Far Kiln, write.field: Ember"),
        row("far-none", "write.table: Far Kiln, write.field: Hoot"),
        row("kiln", "write.table: Kiln, write.field: Hoot"),
        row("any", "write.field: Hoot"),
        row("name", "write.table: Far Ext"),
    ];
    let rows: Vec<&Row> = rows.iter().collect();
    let unsure = |table: &str, field: &str| {
        format!(
            "when: alsem could not check whether {table} has the field \"{field}\", since alsem can't connect \
             the fields of an extension with their table."
        )
    };
    let flat = "when: the table \"Kiln\" does not have the field \"Hoot\".".to_string();
    for (target, kiln) in [
        (r#""TargetObject":"Far Kiln","#, flat.clone()),
        (
            r##""TargetObject":"#13680000-0000-4000-8000-00000000000f#Far Kiln","##,
            flat.clone(),
        ),
        (
            r##""TargetObject":"#13680000-0000-4000-8000-00000000000f#Mill.\"Far Kiln\"","##,
            flat.clone(),
        ),
        (r#""TargetObject":"53811","#, flat),
        // No base to read, or an empty one.
        ("", unsure("the table \"Kiln\"", "Hoot")),
        (
            r#""TargetObject":"","#,
            unsure("the table \"Kiln\"", "Hoot"),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ws = own_app(dir.path(), OWN);
        let symbols = format!(
            r#"{{"RuntimeVersion":"13.0",
"Tables":[{{"Id":53811,"Name":"Far Kiln","Fields":[{{"Id":1,"Name":"Mark","TypeDefinition":{{"Name":"Integer"}}}}],"Keys":[{{"Name":"PK","FieldNames":["Mark"]}}]}}],
"TableExtensions":[{{"Id":53813,"Name":"Far Ext",{target}"Fields":[{{"Id":53813,"Name":"Ember","TypeDefinition":{{"Name":"Integer"}}}}]}}],
"AppId":"{FAR_ID}","Name":"Far","Publisher":"t","Version":"1.0.0.0"}}"#
        );
        crate::symbol_app::write_symbol_app(
            &ws.join(".alpackages/t_Far_1.0.0.0.app"),
            FAR_ID,
            "Far",
            "1.0.0.0",
            &symbols,
        );
        let text = run(&ws, &rows, "human");
        let far = "the table \"Far Kiln\"";
        for (id, want) in [
            ("far-ash", unsure(far, "Ember")),
            ("far-none", unsure(far, "Hoot")),
            ("kiln", kiln),
            ("any", unsure("a table", "Hoot")),
            (
                "name",
                "when: no loaded app has the table \"Far Ext\".".to_string(),
            ),
        ] {
            assert_eq!(
                shown(&text, id),
                [NOT.to_string(), want],
                "{target} {id}\n{text}"
            );
        }
    }
}

/// The same with source, where a base's name fits two tables (ENG-1201): each has the extension's fields as
/// possible ones, so a rule on them finds its name.
#[test]
fn an_extension_of_one_of_two_tables_makes_both_unsure() {
    let bell = |ns: &str, n: u32| {
        format!(
            "namespace {ns};\ntable {n} Bell {{ fields {{ field(1; Mark; Integer) {{ }} }} keys {{ key(PK; Mark) {{ }} }} }}\n"
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let ws = own_app(dir.path(), OWN);
    write(&dir.path().join("far/app.json"), &app_json('f', "Far", ""));
    write(&dir.path().join("far/src/Far.al"), FAR);
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../far"]}"#,
    );
    write(&ws.join("src/One.al"), &bell("One", 53821));
    write(&ws.join("src/Two.al"), &bell("Two", 53822));
    write(
        &ws.join("src/Rope.al"),
        "using One;\nusing Two;\ntableextension 53823 \"Bell Ext\" extends Bell { fields { field(53823; Rope; Integer) { } } }\n",
    );
    let rows: [Row; 3] = [
        (
            "rope",
            "write.table: Bell, write.field: Rope",
            "",
            true,
            &[],
        ),
        (
            "bell",
            "write.table: Bell, write.field: Hoot",
            "",
            true,
            &[],
        ),
        (
            "kiln",
            "write.table: Kiln, write.field: Hoot",
            "",
            true,
            &[],
        ),
    ];
    let text = run(&ws, &rows.iter().collect::<Vec<_>>(), "human");
    for (id, want) in [
        ("rope", &[COUNTED][..]),
        (
            "bell",
            &[
                NOT,
                "when: alsem could not check whether the table \"Bell\" has the field \"Hoot\", since alsem can't \
                 connect the fields of an extension with their table.",
            ],
        ),
        (
            "kiln",
            &[
                NOT,
                "when: the table \"Kiln\" does not have the field \"Hoot\".",
            ],
        ),
    ] {
        assert_eq!(shown(&text, id), want, "{id}\n{text}");
    }
}

/// In a package without source, an extension may have the number and the name of a table of its own app. The
/// table is still one.
/// DISCRIMINATION: without the question for a table of that name in `of_an_extension`, no app has Far Kiln.
#[test]
fn a_table_stays_one_beside_an_extension_with_its_number_and_name() {
    let dir = tempfile::tempdir().unwrap();
    let ws = own_app(dir.path(), OWN);
    let table = |n: u32, name: &str| {
        format!(
            r#"{{"Id":{n},"Name":"{name}","Fields":[{{"Id":1,"Name":"Mark","TypeDefinition":{{"Name":"Integer"}}}}],"Keys":[{{"Name":"PK","FieldNames":["Mark"]}}]}}"#
        )
    };
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{},{}],
"TableExtensions":[{{"Id":53811,"Name":"Far Kiln","TargetObject":"Far Bin","Fields":[{{"Id":53813,"Name":"Ember","TypeDefinition":{{"Name":"Integer"}}}}]}}],
"AppId":"{FAR_ID}","Name":"Far","Publisher":"t","Version":"1.0.0.0"}}"#,
        table(53811, "Far Kiln"),
        table(53812, "Far Bin")
    );
    crate::symbol_app::write_symbol_app(
        &ws.join(".alpackages/t_Far_1.0.0.0.app"),
        FAR_ID,
        "Far",
        "1.0.0.0",
        &symbols,
    );
    let row: Row = ("table", "write.table: Far Kiln", "", true, &[]);
    let text = run(&ws, &[&row], "human");
    assert_eq!(shown(&text, "table"), [COUNTED], "{text}");
}

/// A table keeps the first of two fields with one number: the other one is declared all the same.
/// DISCRIMINATION: without the `declare` part of `an_extension_may_add`, Cord is "does not have".
#[test]
fn a_field_whose_number_is_taken_is_not_denied() {
    let ext = |n: u32, name: &str| {
        format!(
            "tableextension {n} \"{name} Ext\" extends Kiln {{ fields {{ field(53830; {name}; Integer) {{ }} }} }}\n"
        )
    };
    let more = format!("{}{}", ext(53831, "Rope"), ext(53832, "Cord"));
    let row = |id, when| -> Row { (id, when, "", true, &[]) };
    let rows = [
        row("rope", "write.table: Kiln, write.field: Rope"),
        row("cord", "write.table: Kiln, write.field: Cord"),
        row("hoot", "write.table: Kiln, write.field: Hoot"),
    ];
    let text = check(&rows.iter().collect::<Vec<_>>(), true, &more, "human");
    assert_eq!(shown(&text, "rope"), [COUNTED], "{text}");
    assert_eq!(
        shown(&text, "cord"),
        [
            NOT,
            "when: alsem could not check whether the table \"Kiln\" has the field \"Cord\", since alsem can't \
             connect the fields of an extension with their table."
        ],
        "{text}"
    );
    assert_eq!(
        shown(&text, "hoot"),
        [
            NOT,
            "when: the table \"Kiln\" does not have the field \"Hoot\"."
        ],
        "{text}"
    );
}

/// AL's quotes are taken off the name of a table or a field only: in any other value they are still part of it,
/// and no note says that such a value fits nothing.
/// DISCRIMINATION: with `name_match` for every field, the event's name in quotes is found too.
#[test]
fn quotes_around_another_value_are_part_of_it() {
    const BELL: &str = r#"codeunit 53806 "Kiln Bell"
{
    procedure Ring() begin OnRung(); end;
    [IntegrationEvent(false, false)]
    local procedure OnRung() begin end;
}
"#;
    let found = |name: &str| {
        let when = format!("capability.op: publish, capability.resource.event.name: {name}");
        let row: Row = ("event", String::leak(when), "", false, &[]);
        let v: Value = serde_json::from_str(&check(&[&row], true, BELL, "json")).unwrap();
        v["ruleSummaries"][0]["findingsEmitted"].as_u64().unwrap()
    };
    assert!(found("OnRung") > 0);
    assert_eq!(found("'\"OnRung\"'"), 0);
}

/// A quoted name takes out under a `not` what it finds elsewhere.
/// DISCRIMINATION: without `without_al_quotes` the rule keeps its finding in Kiln.
#[test]
fn a_quoted_name_under_a_not_takes_its_table_out() {
    let found = |name: &str| {
        let when =
            format!("capability.op: modify, not: {{ capability.resource.table.name: {name} }}");
        let row: Row = ("under", String::leak(when), "", false, &[]);
        let v: Value = serde_json::from_str(&check(&[&row], true, "", "json")).unwrap();
        v["findings"].clone()
    };
    let want = found("Kiln");
    assert_eq!(want.as_array().unwrap().len(), 1, "{want:#?}");
    assert_eq!(found("'\"Kiln\"'"), want);
}

#[test]
fn json_and_sarif_name_what_is_not_found() {
    let of = |id: &str| ROWS.iter().find(|r| r.0 == id).unwrap();
    let rows = [
        of("a-found"),
        of("b-pin"),
        of("b-except"),
        of("c-some"),
        of("c-except-too"),
    ];
    let v: Value = serde_json::from_str(&check(&rows, true, "", "json")).unwrap();
    let rule = |id: &str| {
        let s = (v["ruleSummaries"].as_array().unwrap().iter()).find(|s| s["ruleId"] == id);
        let s = s.unwrap();
        (
            s.get("unknownTables").cloned(),
            s.get("unknownFields").cloned(),
            s.get("notChecked").cloned(),
        )
    };
    let names = |n: &str| Some(serde_json::json!([n]));
    assert_eq!(rule("a-found"), (None, None, None));
    assert_eq!(
        rule("b-pin"),
        (names("Kilm"), None, Some(Value::Bool(true)))
    );
    assert_eq!(rule("b-except"), (names("Kilm"), None, None));
    assert_eq!(rule("c-some"), (None, names("Heat"), None));
    assert_eq!(
        rule("c-except-too"),
        (names("Kilm"), names("Heat"), Some(Value::Bool(true)))
    );

    let v: Value = serde_json::from_str(&check(&rows, true, "", "sarif")).unwrap();
    let notes = v["runs"][0]["invocations"][0]["toolExecutionNotifications"]
        .as_array()
        .unwrap();
    let of_rule = |id: &str| {
        (notes.iter())
            .filter(|n| n["associatedRule"]["id"] == format!("policy-{id}"))
            .map(|n| n["message"]["text"].as_str().unwrap())
            .collect::<Vec<_>>()
    };
    assert!(of_rule("a-found").is_empty(), "{notes:?}");
    assert_eq!(
        of_rule("b-pin"),
        ["The rule was not checked.", of("b-pin").4[1]]
    );
    assert_eq!(of_rule("b-except"), [of("b-except").4[1]]);
    assert_eq!(
        of_rule("c-except-too"),
        [
            "The rule was not checked.",
            of("c-except-too").4[1],
            of("c-except-too").4[2]
        ]
    );
}
