//! ENG-1302: an object named with its namespace (`Codeunit::Mill.Crane`, `Database::Mill.Crate`,
//! `part(Sub; Mill.Board)`) is the loaded object of that last name only when that object is surely in
//! the namespace. al-sem once kept the last name alone, so our own `Crane` stood in for the one of an
//! app that isn't loaded, and what the real one does was a firm `no`.
//!
//! Two apps have the same names: `Harbour` is ours, `Mill` the dependency. alc 18.0.41 wants a written
//! namespace in full (AL0791) and refuses a dot inside a quoted part of it (AL0379).

use std::path::Path;

use crate::clean_env::command;

const OURS: &str = r#""id":"13021302-0000-4000-8000-000000001301","name":"Harbour App","publisher":"t","version":"1.0.0.0""#;
const DEP: &str = r#""id":"13021302-0000-4000-8000-000000001302","name":"Mill App","publisher":"t","version":"1.0.0.0""#;

/// The trigger `name`: with `loud` it commits, writes `Crate`, shows a message and raises an error.
fn trigger(name: &str, loud: bool) -> String {
    let code = if loud {
        "        Commit();\n        C.Insert();\n        Message('x');\n        Error('x');\n"
    } else {
        ""
    };
    format!("    trigger {name}\n    var\n        C: Record Crate;\n    begin\n{code}    end;\n")
}

/// The objects of the namespace `ns`, numbered from `b`.
fn objects(ns: &str, b: u32, loud: bool) -> String {
    let commit = if loud { "Commit();" } else { "" };
    let [table, crane, haul, board, tally, slate] = [20, 10, 11, 12, 13, 14].map(|n| b + n);
    let [run, open, report, port] =
        ["OnRun()", "OnOpenPage()", "OnPreReport()", "OnPreXmlPort()"].map(|t| trigger(t, loud));
    format!(
        "namespace {ns};
table {table} Crate
{{
    fields {{ field(1; No; Integer) {{ }} }}
    trigger OnDelete()
    begin
        {commit}
    end;
}}
codeunit {crane} Crane
{{
{run}
    [IntegrationEvent(false, false)]
    procedure OnLift()
    begin
    end;
}}
codeunit {haul} Haul
{{
    TableNo = Crate;
{run}}}
page {board} Board
{{
    PageType = CardPart;
{open}}}
report {tally} Tally
{{
    ProcessingOnly = true;
{report}}}
xmlport {slate} Slate
{{
    schema {{ textelement(Root) {{ }} }}
{port}}}
"
    )
}

const LOG: &str = "namespace Harbour;
table 50430 Log
{
    fields { field(1; No; Integer) { } }
}
";

/// Our app (quiet or `loud`) with `files`, over Mill's loud one, which is loaded or not.
fn workspace(loud: bool, loaded: bool, files: &[&str]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let write = |at: &str, text: &str| {
        let at = t.path().join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    };
    write(
        "dep/app.json",
        &format!(r#"{{{DEP},"runtime":"15.0","dependencies":[]}}"#),
    );
    write("dep/src/mill.al", &objects("Mill", 50500, true));
    if loaded {
        write("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#);
    }
    write(
        "ws/app.json",
        &format!(r#"{{{OURS},"runtime":"15.0","target":"OnPrem","dependencies":[{{{DEP}}}]}}"#),
    );
    write("ws/src/harbour.al", &objects("Harbour", 50400, loud));
    write("ws/src/log.al", LOG);
    for (i, text) in files.iter().enumerate() {
        write(&format!("ws/src/e{i}.al"), text);
    }
    t
}

/// What `prove` answers to each `(routine, question)`, over one build.
fn answers(t: &tempfile::TempDir, asks: &[(String, &str)]) -> Vec<String> {
    let ws = t.path().join("ws");
    let jobs: Vec<_> = (asks.iter())
        .map(|(routine, question)| {
            let mut argv = vec!["prove", ws.to_str().unwrap(), routine];
            argv.extend(question.split_whitespace());
            if question.starts_with("callers-") {
                argv.push("--no-dependents");
            }
            argv.extend(["--format", "json"]);
            serde_json::json!({ "argv": argv })
        })
        .collect();
    let manifest = t.path().join("jobs.json");
    std::fs::write(&manifest, serde_json::json!({ "jobs": jobs }).to_string()).unwrap();
    let out = t.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let run = alsem(&["batch", path(&manifest), "--out-dir", path(&out)]);
    (0..asks.len())
        .map(|i| {
            let text = std::fs::read(out.join(format!("0.{i}.stdout")))
                .unwrap_or_else(|e| panic!("{:?}: {e}; {run:?}", asks[i]));
            let v: serde_json::Value = serde_json::from_slice(&text)
                .unwrap_or_else(|e| panic!("{:?}: {e}; {run:?}", asks[i]));
            (v["payload"]["result"]["answer"].as_str())
                .unwrap_or_else(|| panic!("{:?} has no answer: {v}", asks[i]))
                .to_string()
        })
        .collect()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn alsem(args: &[&str]) -> std::process::Output {
    command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap()
}

/// Asserts each row's answer; the message lists every wrong one.
fn check(what: &str, t: &tempfile::TempDir, rows: &[(String, &str, &str)]) {
    let asks: Vec<_> = rows.iter().map(|(r, q, _)| (r.clone(), *q)).collect();
    let wrong: Vec<String> = (answers(t, &asks).iter().zip(rows))
        .filter(|(got, (.., want))| got != want)
        .map(|(got, (r, q, want))| format!("{r} {q}: {got}, not {want}"))
        .collect();
    assert!(wrong.is_empty(), "{what}:\n{}", wrong.join("\n"));
}

/// Each way to start an object by its name; `@` is the namespace.
const WAYS: [(&str, &str, &str); 10] = [
    ("CuRun", "", "Codeunit.Run(Codeunit::@.Crane);"),
    ("CuIf", "", "if Codeunit.Run(Codeunit::@.Crane) then;"),
    (
        "CuRec",
        "L: Record Crate;",
        "Codeunit.Run(Codeunit::@.Haul, L);",
    ),
    ("PgRun", "", "Page.Run(Page::@.Board);"),
    ("PgModal", "", "Page.RunModal(Page::@.Board);"),
    ("RpRun", "", "Report.Run(Report::@.Tally);"),
    ("RpModal", "", "Report.RunModal(Report::@.Tally);"),
    ("XpRun", "", "Xmlport.Run(Xmlport::@.Slate);"),
    ("PartPg", "H: Page Host;", "H.Run();"),
    (
        "RefDel",
        "R: RecordRef;",
        "R.Open(Database::@.Crate);\n        R.Delete(true);",
    ),
];

/// A codeunit with one procedure per way, and the page with a part.
fn asker(ns: &str) -> String {
    let ways: String = (WAYS.iter())
        .map(|(name, var, code)| {
            let var = if var.is_empty() {
                String::new()
            } else {
                format!("    var\n        {var}\n")
            };
            format!("    procedure {name}()\n{var}    begin\n        {code}\n    end;\n\n")
        })
        .collect();
    format!(
        "namespace Harbour;\ncodeunit 50401 Asker\n{{\n{ways}}}\npage 50402 Host\n{{\n    layout {{ \
         area(Content) {{ part(Sub; @.Board) {{ }} }} }}\n}}\n"
    )
    .replace('@', ns)
}

fn ask(routine: &str) -> String {
    format!("Codeunit \"Asker\"::{routine}")
}

#[test]
fn an_object_of_an_app_that_is_not_loaded_is_not_our_own_of_that_name() {
    // `if Codeunit.Run(..)` commits by itself, a page or report run shows it whatever it is, and
    // `Open` raises an error itself.
    let sure = |way: &str, question: &str| match question {
        "may-commit" => way == "CuIf",
        "reaches-ui" => matches!(way, "PgRun" | "PgModal" | "RpRun" | "RpModal" | "PartPg"),
        "throws-error" => way == "RefDel",
        _ => false,
    };
    let rows: Vec<_> = (WAYS.iter())
        .flat_map(|(way, ..)| {
            [
                "may-commit",
                "writes-table:Crate",
                "reaches-ui",
                "throws-error",
            ]
            .map(|question| {
                let want = if sure(way, question) {
                    "yes"
                } else {
                    "unknown"
                };
                (ask(way), question, want)
            })
        })
        .collect();
    check(
        "Mill's, not loaded",
        &workspace(false, false, &[&asker("Mill")]),
        &rows,
    );
    // Ours stand in Mill in one build only; in the other, the name is Mill's own object.
    let t = workspace(false, false, &[&asker("Mill")]);
    let arms = "#if A\nnamespace Mill;\n#else\nnamespace Harbour;\n#endif";
    let ours = objects("Harbour", 50400, false).replacen("namespace Harbour;", arms, 1);
    std::fs::write(t.path().join("ws/src/harbour.al"), ours).unwrap();
    check("Mill's in one build", &t, &rows);
}

/// The reason names the object as it is written: neither our own of that name nor a target that is
/// only known at run time.
#[test]
fn an_unknown_run_is_named_with_its_namespace() {
    let t = workspace(false, false, &[&asker("Mill")]);
    let ws = t.path().join("ws");
    let run = alsem(&["prove", path(&ws), &ask("CuRun"), "may-commit"]);
    let text = String::from_utf8_lossy(&run.stdout);
    assert!(text.contains("Codeunit.Run(Mill.Crane)"), "{text}");
}

/// The left side of a part's link is a field of the page of the written namespace. Mill's app isn't
/// loaded: it may have the page that our `Moved` one gives way to.
#[test]
fn a_parts_link_reads_the_page_of_its_namespace() {
    let moved = "ObsoleteState = Moved;\n    ObsoleteReason = 'moved';\n    MovedTo = '13021302-0000-4000-8000-000000001302';\n    ";
    for (ns, state, candidate) in [
        ("Mill", "", Some("linked-page-not-resolved")),
        ("Harbour", "", None),
        ("Harbour /* ours */", "", None),
        ("Harbour", moved, Some("namespace-not-decided")),
    ] {
        let pages = format!(
            "namespace Harbour;
page 50460 Ledge
{{
    {state}PageType = ListPart;
    SourceTable = Crate;
}}
page 50461 Bench
{{
    SourceTable = Log;
    layout {{ area(Content) {{ part(Sub; {ns}.Ledge) {{ SubPageLink = No = field(No); }} }} }}
}}
"
        );
        let t = workspace(false, false, &[&pages]);
        let ws = t.path().join("ws");
        let run = alsem(&[
            "query",
            "touches",
            path(&ws),
            "--table",
            "Crate",
            "--field",
            "No",
            "--format",
            "json",
        ]);
        let v = crate::as_v3(serde_json::from_slice(&run.stdout).unwrap());
        let counts = &v["payload"]["declaredReferences"]["counts"];
        if let Some(why) = candidate {
            let found = &counts["candidatesByReason"][why];
            assert_eq!(found.as_u64(), Some(1), "{ns} {state}: {counts}");
        }
        let sure = counts["references"].as_u64();
        let want = u64::from(candidate.is_none());
        assert_eq!(sure, Some(want), "{ns} {state}: {counts}");
    }
}

#[test]
fn our_own_object_named_with_our_namespace_is_known() {
    let rows: Vec<_> = (WAYS.iter())
        .map(|(way, ..)| (ask(way), "may-commit", "yes"))
        .collect();
    check("ours", &workspace(true, false, &[&asker("Harbour")]), &rows);
    // In another letter case, too.
    check(
        "ours, in capitals",
        &workspace(true, false, &[&asker("HARBOUR")]),
        &rows,
    );
    // Quiet ones: only `if Codeunit.Run(..)` commits, by itself.
    let quiet: Vec<_> = (WAYS.iter())
        .map(|(way, ..)| {
            let want = if *way == "CuIf" { "yes" } else { "no" };
            (ask(way), "may-commit", want)
        })
        .collect();
    let t = workspace(false, false, &[&asker("Harbour")]);
    check("ours, quiet", &t, &quiet);
}

#[test]
fn a_caller_of_the_other_codeunit_is_no_sure_caller_of_ours() {
    let caller = |run: &str| {
        format!(
            "namespace Harbour;\ncodeunit 50401 Asker\n{{\n    procedure Ask()\n    var\n        \
             C: Record Crate;\n    begin\n        C.Insert();\n        {run}\n    end;\n}}\n"
        )
    };
    let guarded = "if Codeunit.Run(Codeunit::@.Crane) then;";
    let plain = "Codeunit.Run(Codeunit::@.Crane);";
    // (the run, the namespace, whether an error is caught, whether writes are pending)
    for (run, ns, caught, pending) in [
        (guarded, "Mill", "unknown", "unknown"),
        (guarded, "Harbour", "yes", "no"),
        (plain, "Mill", "unknown", "unknown"),
        // Surely ours, and nobody who calls it catches its error.
        (plain, "Harbour", "no", "yes"),
    ] {
        let run = run.replace('@', ns);
        check(
            &run,
            &workspace(false, false, &[&caller(&run)]),
            &[
                (ours_on_run(), "callers-intercept-errors", caught),
                (ours_on_run(), "callers-have-pending-writes", pending),
            ],
        );
    }
}

fn ours_on_run() -> String {
    "Codeunit \"Crane\"::OnRun".to_string()
}

/// How a record's or a check's table is written.
const SPELLINGS: [(&str, &str); 3] = [
    ("Plain", "Crate"),
    ("Harb", "Harbour.Crate"),
    ("Mill", "Mill.Crate"),
];

/// The three checks on the table a RecordRef holds, each writing `Log` where the check lets it.
const CHECKS: [(&str, &str); 3] = [
    (
        "Case",
        "case R.Number of\n            Database::@:\n                ;\n            else\n                L.Insert();\n        end;",
    ),
    (
        "Only",
        "case R.Number of\n            Database::@:\n                L.Insert();\n        end;",
    ),
    (
        "Exit",
        "if R.Number <> Database::@ then\n            exit;\n        L.Insert();",
    ),
];

/// The codeunit `name`: a record declared as `held`, handed to each check on `checked`.
fn guards(number: usize, name: &str, held: &str, checked: &str) -> String {
    let mut code = String::new();
    for (check, body) in CHECKS {
        let body = body.replace('@', checked);
        code += &format!(
            "    local procedure {check}Ref(R: RecordRef)
    var
        L: Record Log;
    begin
        {body}
    end;

    local procedure {check}Var(V: Variant)
    var
        L: Record Log;
        R: RecordRef;
    begin
        R.GetTable(V);
        {body}
    end;

    procedure Ask{check}Ref()
    var
        C: Record {held};
        R: RecordRef;
    begin
        R.GetTable(C);
        {check}Ref(R);
    end;

    procedure Ask{check}Var()
    var
        C: Record {held};
    begin
        {check}Var(C);
    end;

"
        );
    }
    format!("namespace Harbour;\ncodeunit {number} {name}\n{{\n{code}}}\n")
}

/// A check rules a table out only when both names say so: two plain ones, or two whole ones. With a
/// namespace on one side, the same last name may be either table. While one of the two isn't loaded its
/// number isn't known, so nothing is ruled out (ENG-1315).
#[test]
fn a_check_on_a_record_refs_table_compares_whole_names() {
    for loaded in [true, false] {
        let mut files = Vec::new();
        let mut rows = Vec::new();
        for (i, (h, held)) in SPELLINGS.iter().enumerate() {
            for (j, (c, checked)) in SPELLINGS.iter().enumerate() {
                let name = format!("{h}{c}");
                files.push(guards(50440 + i * 3 + j, &name, held, checked));
                let whole = held.contains('.') && checked.contains('.');
                let other_table = loaded && whole && held != checked;
                let same_plain = held == checked && !held.contains('.');
                for (way, no) in [
                    ("CaseRef", false),
                    ("CaseVar", same_plain),
                    ("OnlyRef", false),
                    ("OnlyVar", other_table),
                    ("ExitRef", other_table),
                    ("ExitVar", false),
                ] {
                    let want = if no { "no" } else { "yes" };
                    rows.push((
                        format!("Codeunit \"{name}\"::Ask{way}"),
                        "writes-table:Log",
                        want,
                    ));
                }
            }
        }
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let what = if loaded { "both loaded" } else { "ours alone" };
        check(what, &workspace(false, loaded, &files), &rows);
    }
}

/// A background start names our codeunit by its declared name and another app's as it is written. Only
/// ours surely runs without a client.
#[test]
fn a_background_start_runs_the_codeunit_of_its_namespace() {
    let starter = "namespace Harbour;
codeunit 50401 Asker
{
    procedure Go()
    begin
        TaskScheduler.CreateTask(Codeunit::@.Crane, 0);
    end;
}
";
    for (ns, name, runs) in [
        ("Harbour", "Codeunit Crane", "yes"),
        ("Mill", "Codeunit Mill.Crane", "unknown"),
    ] {
        let t = workspace(false, false, &[&starter.replace('@', ns)]);
        let ws = t.path().join("ws");
        let run = alsem(&["explain", path(&ws), "--routine", "Asker::Go"]);
        let text = String::from_utf8_lossy(&run.stdout);
        assert!(text.contains(&format!("starts {name}")), "{ns}: {text}");
        check(
            ns,
            &t,
            &[(ours_on_run(), "callers-may-run-noninteractive", runs)],
        );
    }
}

/// A page part of a page that isn't loaded: a call into it, over `CurrPage`, is not known.
#[test]
fn a_call_into_a_part_reaches_the_page_of_its_namespace() {
    let host = "namespace Harbour;
page 50402 Host
{
    layout { area(Content) { part(Sub; @.Board) { } } }
    procedure Go()
    begin
        CurrPage.Sub.Page.Stow();
    end;
}
pageextension 50403 Stower extends Board
{
    procedure Stow()
    begin
    end;
}
";
    let go = || "Page \"Host\"::Go".to_string();
    for (ns, want) in [("Mill", "unknown"), ("Harbour", "no")] {
        let t = workspace(false, false, &[&host.replace('@', ns)]);
        check(ns, &t, &[(go(), "may-commit", want)]);
    }
}

/// A field filtered through a FieldRef is one of the table opened under its namespace: of Mill's, which
/// isn't loaded, it may be a FlowField; ours has none.
#[test]
fn a_field_ref_filters_the_table_of_its_namespace() {
    let code = "namespace Harbour;
codeunit 50440 Sift
{
    procedure Go()
    var
        R: RecordRef;
        F: FieldRef;
    begin
        R.Open(Database::@.Crate);
        F := R.Field(1);
        F.SetRange(1);
    end;
}
";
    for (ns, open) in [("Mill", true), ("Harbour", false)] {
        let t = workspace(false, false, &[&code.replace('@', ns)]);
        let ws = t.path().join("ws");
        let run = alsem(&["query", "effects", path(&ws), "--routine", "Go", "--all"]);
        let text = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "{run:?}");
        assert_eq!(text.contains("may be a FlowField"), open, "{ns}: {text}");
    }
}

/// A namespace with quoted parts is compared part by part: another whole name is another table; with
/// the same one, or a plain one, it may be that table. The same whole name isn't surely the same table:
/// two apps may have it ([`two_apps_may_have_a_table_of_the_same_whole_name`]).
#[test]
fn a_quoted_namespace_part_is_compared_as_it_is_written() {
    // (the record's table, the checked one, whether they are the same table: `None` not known)
    let pairs = [
        (r#"Harbour."Quay".Crate"#, "Harbour.Quay.Crate", None),
        (r#"Harbour."Quay".Crate"#, "Crate", None),
        (
            r#"Harbour."Quay B".Crate"#,
            r#"Harbour."Quay B".Crate"#,
            None,
        ),
        (r#"Harbour."Quay B".Crate"#, "Crate", None),
        (r#""Harbour".Crate"#, "Harbour.Crate", None),
        (r#""Harbour".Crate"#, "Crate", None),
        (r#"Harbour."Crate""#, "Mill.Crate", Some(false)),
        // AL allows white space, a comment and a line break around the dots.
        ("Mill . Crate", "Mill.Crate", None),
        (r#"Harbour./* a "B." */"Crate""#, "Harbour.Crate", None),
        ("Harbour.\n    \"Crate\"", "Mill.Crate", Some(false)),
        ("Crate /* v1.2 */", "Crate", Some(true)),
        // `"Mill.Crate"` may be a table with a dot in its name, or lose its quotes.
        (r#""Mill.Crate""#, "Mill.Crate", None),
        ("Mill.Crate", r#""Mill.Crate""#, None),
        (r#""No. Crate""#, r#""No. Crate""#, Some(true)),
        // Quotes and a dot in the table's own name: it looks like one with a namespace.
        (r#""Mill ""B"".Crate""#, r#""Mill ""B"".Crate""#, None),
        // Our namespace's table `"Mill.Crate"`, named with and without it.
        (r#""Mill.Crate""#, r#"Harbour."Mill.Crate""#, None),
    ];
    // Another table is sure only where Mill's is loaded too (ENG-1315).
    for loaded in [true, false] {
        let mut files = Vec::new();
        let mut rows = Vec::new();
        for (i, (held, checked, same)) in pairs.into_iter().enumerate() {
            let name = format!("Pair{i}");
            files.push(guards(50440 + i, &name, held, checked));
            for (way, no) in [
                ("CaseVar", same == Some(true)),
                ("OnlyVar", loaded && same == Some(false)),
                ("ExitRef", loaded && same == Some(false)),
            ] {
                rows.push((
                    format!("Codeunit \"{name}\"::Ask{way}"),
                    "writes-table:Log",
                    if no { "no" } else { "yes" },
                ));
            }
        }
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let what = format!("quoted, Mill loaded: {loaded}");
        check(&what, &workspace(false, loaded, &files), &rows);
    }

    // The dot in the name of a table that is loaded is no namespace's.
    let table = "table 50480 \"Mill.Crate\" { fields { field(1; No; Integer) { } } }\n";
    let held = guards(50440, "Loaded", r#""Mill.Crate""#, r#""Mill.Crate""#);
    let row = |way: &str, want| {
        (
            format!("Codeunit \"Loaded\"::Ask{way}"),
            "writes-table:Log",
            want,
        )
    };
    check(
        "a loaded table with a dot",
        &workspace(
            false,
            false,
            &[&format!("namespace Harbour;\n{table}"), &held],
        ),
        &[row("CaseVar", "no"), row("OnlyVar", "yes")],
    );
}

/// Our app `ws` and the apps loaded with it, each with the apps it declares and its code. One that is
/// declared and not listed isn't loaded. With a `*` behind them, the app hands its dependencies on.
fn program(apps: &[(&str, &str, &str)]) -> tempfile::TempDir {
    let id = |name: &str| {
        let n: u32 = name.bytes().map(u32::from).sum();
        format!(
            r#""id":"13021302-0000-4000-8000-{n:012}","name":"{name}","publisher":"t","version":"1.0.0.0""#
        )
    };
    let t = tempfile::tempdir().unwrap();
    for (name, needs, code) in apps {
        let src = t.path().join(name).join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.al"), code).unwrap();
        let handed_on = needs.contains('*');
        let needs: Vec<_> = (needs.split_whitespace().filter(|n| *n != "*"))
            .map(|n| format!("{{{}}}", id(n)))
            .collect();
        let app = format!(
            r#"{{{},"runtime":"15.0","propagateDependencies":{handed_on},"dependencies":[{}]}}"#,
            id(name),
            needs.join(",")
        );
        std::fs::write(t.path().join(name).join("app.json"), app).unwrap();
    }
    let sources: Vec<_> = (apps[1..].iter())
        .map(|(name, ..)| format!(r#""../{name}""#))
        .collect();
    std::fs::write(
        t.path().join("ws/al-sem.dependencies.json"),
        format!(r#"{{"sources":[{}]}}"#, sources.join(",")),
    )
    .unwrap();
    t
}

/// While a dependency isn't loaded, only our own objects are surely meant, and only those that every build
/// has. The name may mean one in the missing app: alc 18.0.41 doesn't see `far`'s unless `near` hands
/// it on (AL0118), passes over a loaded one that is `Internal`, and in a build without ours takes the
/// other app's. Beside our own it refuses a second one of the name (AL0197).
#[test]
fn while_an_app_is_missing_only_our_own_object_is_surely_meant() {
    let ours = asker("Mill").replace("Record Crate", "Record Mill.Crate");
    let mill = objects("Mill", 50500, false);
    let tug = "namespace Quay;\ncodeunit 50530 Tug\n{\n}\n";
    let (_, asks) = ours.split_once('\n').unwrap();
    let (_, quiet) = mill.split_once('\n').unwrap();
    let mut other_names = quiet.to_string();
    for name in ["Crate", "Crane", "Haul", "Board", "Tally", "Slate"] {
        other_names = other_names.replace(name, &format!("{name}Two"));
    }
    let own = format!("{mill}{asks}");
    let in_one_build = format!("namespace Mill;\n#if A\n{quiet}#endif\n{asks}");
    let renamed = format!("namespace Mill;\n#if A\n{quiet}#else\n{other_names}#endif\n{asks}");
    let ours = ours.as_str();
    // (what, the apps, whether `gone` is there with symbols that can't be read, whether it's sure)
    let programs = [
        (
            "our own app has them",
            [
                ("ws", "gone near", own.as_str()),
                ("near", "far", tug),
                ("far", "", tug),
            ],
            false,
            true,
        ),
        (
            "our own app has them in one build",
            [
                ("ws", "gone near", &in_one_build),
                ("near", "far", tug),
                ("far", "", tug),
            ],
            false,
            false,
        ),
        (
            "our own app's have other names in one build",
            [
                ("ws", "gone near", &renamed),
                ("near", "far", tug),
                ("far", "", tug),
            ],
            false,
            false,
        ),
        (
            "our own dependency isn't loaded",
            [
                ("ws", "gone near", ours),
                ("near", "far", tug),
                ("far", "", &mill),
            ],
            false,
            false,
        ),
        (
            "the symbols of our own dependency can't be read",
            [
                ("ws", "gone near", ours),
                ("near", "far", tug),
                ("far", "", &mill),
            ],
            true,
            false,
        ),
        (
            "a dependency of `near` isn't loaded",
            [
                ("ws", "near", ours),
                ("near", "gone far *", tug),
                ("far", "", &mill),
            ],
            false,
            false,
        ),
        (
            "all are loaded",
            [
                ("ws", "near", ours),
                ("near", "far *", tug),
                ("far", "", &mill),
            ],
            false,
            true,
        ),
        (
            "our own dependency has them, another isn't loaded",
            [
                ("ws", "gone near", ours),
                ("near", "far", &mill),
                ("far", "", tug),
            ],
            false,
            false,
        ),
    ];
    for (what, apps, unreadable, sure) in programs {
        let t = program(&apps);
        if unreadable {
            crate::symbol_app::write_symbol_app(
                &t.path().join("ws/.alpackages/t_gone_1.0.0.0.app"),
                "13021302-0000-4000-8000-000000000425",
                "gone",
                "1.0.0.0",
                "{ not json",
            );
        }
        let mut rows: Vec<_> = (WAYS.iter())
            .map(|(way, ..)| {
                // `if Codeunit.Run(..)` commits by itself.
                let want = match (*way, sure) {
                    ("CuIf", _) => "yes",
                    (_, true) => "no",
                    (_, false) => "unknown",
                };
                (ask(way), "may-commit", want)
            })
            .collect();
        let writes = if sure { "yes" } else { "unknown" };
        rows.push((ask("RefDel"), "writes-table:Crate", writes));
        check(what, &t, &rows);
    }
}

/// alc 18.0.41 takes our own `Moved` table beside the one of its whole name in the app it moved to, and a
/// dependency's `Internal` object beside another one's public one: the name then means the other.
#[test]
fn an_object_that_gives_way_to_another_app_is_not_surely_meant() {
    let table = |id: u32, more: &str, body: &str| {
        format!(
            "table {id} Crate\n{{\n{more}    fields {{ field(1; No; Integer) {{ }} }}\n    trigger OnDelete()\n    begin\n        {body}\n    end;\n}}\n"
        )
    };
    let crane = |id: u32, more: &str, body: &str| {
        format!(
            "codeunit {id} Crane\n{{\n{more}    trigger OnRun()\n    begin\n        {body}\n    end;\n}}\n"
        )
    };
    let asks = "codeunit 50401 Asker
{
    procedure CuRun()
    begin
        Codeunit.Run(Codeunit::Mill.Crane);
    end;

    procedure RefDel()
    var
        R: RecordRef;
    begin
        R.Open(Database::Mill.Crate);
        R.Delete(true);
    end;
}
";
    let moved = "    ObsoleteState = Moved;\n    ObsoleteReason = 'moved';\n    MovedTo = '13021302-0000-4000-8000-000000000425';\n";
    let own = |crates: String| format!("namespace Mill;\n{crates}{}{asks}", crane(50410, "", ""));
    let live = table(50411, "", "");
    let gone = table(50411, moved, "");
    // `gone` isn't loaded.
    for (what, crates, want) in [
        ("live", live.clone(), "no"),
        ("moved", gone.clone(), "unknown"),
        (
            "moved in one build",
            format!("#if A\n{live}#else\n{gone}#endif\n"),
            "unknown",
        ),
    ] {
        let t = program(&[("ws", "gone", &own(crates))]);
        let rows = [
            (ask("RefDel"), "may-commit", want),
            (ask("CuRun"), "may-commit", "no"),
        ];
        check(what, &t, &rows);
    }
    let internal = "    Access = Internal;\n";
    let hidden = table(50511, internal, "") + &crane(50510, internal, "");
    let public = table(50611, "", "Commit();") + &crane(50610, "", "Commit();");
    let [near, far] = [hidden, public].map(|o| format!("namespace Mill;\n{o}"));
    let ours = format!("namespace Harbour;\n{asks}");
    let t = program(&[
        ("ws", "near far", &ours),
        ("near", "", &near),
        ("far", "", &far),
    ]);
    let rows = ["RefDel", "CuRun"].map(|r| (ask(r), "may-commit", "unknown"));
    check("one of them internal", &t, &rows);
}

/// A page extension follows a part of the page it extends. The part is of the app `gone`, which isn't
/// loaded; the page `Mill.Board` that is loaded is another app's (alc 18.0.41 takes all four).
#[test]
fn a_part_of_the_extended_page_is_not_another_apps_page() {
    let host = "namespace Quay;\npage 50500 Host\n{\n    layout { area(Content) { part(Lines; Mill.Board) { } } }\n}\n";
    let far = "namespace Mill;\npage 50600 Board\n{\n    PageType = CardPart;\n    procedure DoIt()\n    begin\n    end;\n}\n";
    let ours = "namespace Harbour;
pageextension 50400 HostExt extends Quay.Host
{
    trigger OnOpenPage()
    begin
        CurrPage.Lines.Page.DoIt();
    end;
}
";
    let t = program(&[
        ("ws", "gone far near", ours),
        ("near", "gone *", host),
        ("far", "", far),
    ]);
    let ask = r#"PageExtension "HostExt"::OnOpenPage"#.to_string();
    check("a part", &t, &[(ask, "may-commit", "unknown")]);
}

/// Of the loaded pages of its last name, a part shows the one in the written namespace alone, also
/// where a second app uses that namespace. alc 18.0.41 takes all of these but `both` (AL0275), and
/// knows no `Access` on a page, so none is passed over.
#[test]
fn a_part_shows_only_the_loaded_page_of_its_namespace() {
    let page = |ns: &str, number: u32, name: &str, loud: bool| {
        let code = if loud { "Commit();" } else { "" };
        format!(
            "namespace {ns};\npage {number} {name}\n{{\n    PageType = CardPart;\n    trigger OnOpenPage()\n    begin\n        {code}\n    end;\n}}\n"
        )
    };
    let host =
        "page 50700 Host\n{\n    layout { area(Content) { part(Sub; Mill.Board) { } } }\n}\n";
    let go = "codeunit 50440 Asker\n{\n    procedure Go()\n    begin\n        Page.Run(Page::Host);\n    end;\n}\n";
    for loud in [false, true] {
        let want = if loud { "yes" } else { "no" };
        let mill = page("Mill", 50500, "Board", loud);
        // Ours stands in another namespace, and does the opposite.
        let ours = page("Harbour", 50400, "Board", !loud) + host + go;
        let pier = page("Mill", 50600, "Pier", !loud);
        let t = program(&[
            ("ws", "gone near", &ours),
            ("near", "", &mill),
            ("gone", "", &pier),
        ]);
        check("ours beside it", &t, &[(ask("Go"), "may-commit", want)]);
        // The host is `near`'s, which doesn't see `far`'s page of the whole name.
        let far = page("Mill", 50600, "Board", !loud);
        let t = program(&[
            (
                "ws",
                "gone near far",
                &format!("namespace Harbour;\nusing Quay;\n{go}"),
            ),
            ("near", "gone", &format!("namespace Quay;\n{host}")),
            ("gone", "", &mill),
            ("far", "", &far),
        ]);
        check("another app's host", &t, &[(ask("Go"), "may-commit", want)]);
        let both = format!("namespace Harbour;\n{host}{go}");
        let t = program(&[
            ("ws", "gone near", &both),
            ("near", "", &mill),
            ("gone", "", &far),
        ]);
        // One of the two commits: never `no`.
        check("both", &t, &[(ask("Go"), "may-commit", "yes")]);
    }
}

/// With both pages of the last name loaded, a part's link is on the table of the one in the written
/// namespace, and surely not on the other's (alc 18.0.41 takes it).
#[test]
fn a_parts_link_is_not_on_the_other_loaded_pages_table() {
    let ledge = |ns: &str, table: &str, number: u32| {
        let page = number + 1;
        format!(
            "namespace {ns};\ntable {number} {table}\n{{\n    fields {{ field(1; No; Integer) {{ }} }}\n}}\npage {page} Ledge\n{{\n    PageType = ListPart;\n    SourceTable = {table};\n}}\n"
        )
    };
    let bench = "page 50461 Bench\n{\n    SourceTable = Log;\n    layout { area(Content) { part(Sub; Mill.Ledge) { SubPageLink = No = field(No); } } }\n}\n";
    let log = LOG.split_once(";\n").unwrap().1;
    let ours = ledge("Harbour", "Crate", 50420) + bench + log;
    let t = program(&[
        ("ws", "near", &ours),
        ("near", "", &ledge("Mill", "Sack", 50500)),
    ]);
    let ws = t.path().join("ws");
    for (table, sure) in [("Sack", 1), ("Crate", 0)] {
        let field = ["--table", table, "--field", "No", "--format", "json"];
        let run = alsem(&[&["query", "touches", path(&ws)][..], &field].concat());
        let v = crate::as_v3(serde_json::from_slice(&run.stdout).unwrap());
        let counts = &v["payload"]["declaredReferences"]["counts"];
        assert_eq!(
            counts["references"].as_u64(),
            Some(sure),
            "{table}: {counts}"
        );
        let open = counts["candidatesByReason"].as_object();
        assert!(open.is_none_or(|o| o.is_empty()), "{table}: {counts}");
    }
}

/// Two dependencies that don't know each other each have a table `Mill."Crate B"`: alc 18.0.41 takes
/// them, and our app between them, which names neither table (AL0275 if it did). It hands the record of
/// the one to the check of the other, whose `else` then runs: a firm `no` is wrong.
#[test]
fn two_apps_may_have_a_table_of_the_same_whole_name() {
    let sender = r#"namespace Mill;
table 50500 "Crate B"
{
    fields { field(1; No; Integer) { } }
}
interface ICarrier
{
    procedure Carry(Load: Variant);
}
codeunit 50501 Sender
{
    procedure Send(Carrier: Interface ICarrier)
    var
        C: Record Mill."Crate B";
    begin
        Carrier.Carry(C);
    end;
}
"#;
    let gate = r#"namespace Mill;
table 50510 "Crate B"
{
    fields { field(1; No; Integer) { } }
}
table 50511 Log
{
    fields { field(1; No; Integer) { } }
}
codeunit 50512 Gate
{
    procedure Pass(Load: Variant)
    var
        L: Record Log;
        R: RecordRef;
    begin
        R.GetTable(Load);
        case R.Number of
            Database::Mill."Crate B":
                ;
            else
                L.Insert();
        end;
    end;
}
"#;
    let ours = "namespace Harbour;
codeunit 50400 Lorry implements Mill.ICarrier
{
    procedure Go()
    var
        S: Codeunit Mill.Sender;
        L: Codeunit Lorry;
    begin
        S.Send(L);
    end;

    procedure Carry(Load: Variant)
    var
        G: Codeunit Mill.Gate;
    begin
        G.Pass(Load);
    end;
}
";
    let t = program(&[
        ("ws", "one two", ours),
        ("one", "", sender),
        ("two", "", gate),
    ]);
    let ws = t.path().join("ws");
    // Closed: an app that isn't loaded may give `Send` a carrier of its own.
    let run = alsem(&[
        "prove",
        path(&ws),
        "Codeunit \"Lorry\"::Go",
        "writes-table:Log",
        "--closed-world",
        "--format",
        "json",
    ]);
    let v: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(v["payload"]["result"]["answer"], "yes", "{v}");
}

/// A setup of the global triggers names its table by the last name alone, as a record does: read more
/// exactly on one side only, a trigger that runs would be left out (ENG-1288). `unknown`: the insert
/// surely runs the trigger, which `prove` doesn't follow.
#[test]
fn a_global_triggers_setup_names_a_table_by_its_last_name() {
    let setup = "namespace Harbour;
using System.Environment;
codeunit 50440 Setup
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure S(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        case TableId of
            Database::@:
                OnDatabaseInsert := true;
        end;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]
    local procedure I(RecRef: RecordRef)
    begin
        Commit();
    end;

    procedure Put()
    var
        C: Record Crate;
    begin
        C.Insert();
    end;
}
";
    // By its number: `Record Crate` beside Mill's loaded one has no table for al-sem, and `Put` then
    // gives a wrong `no`, as before (ENG-1209).
    let setup = setup.replace("Record Crate", "Record 50420");
    let events = |t: &tempfile::TempDir, table: &str| {
        let ws = t.path().join("ws");
        let run = alsem(&["events", "table", path(&ws), "--table", table]);
        String::from_utf8_lossy(&run.stdout).to_string()
    };
    for (table, want) in [
        ("Harbour.Crate", "unknown"),
        ("Crate", "unknown"),
        // Right is `no`, and `off` for `events table`: the setup means Mill's (ENG-1288).
        ("Mill.Crate", "unknown"),
    ] {
        for loaded in [true, false] {
            let t = workspace(false, loaded, &[&setup.replace('@', table)]);
            let put = "Codeunit \"Setup\"::Put".to_string();
            check(table, &t, &[(put, "may-commit", want)]);
            let text = events(&t, "50420");
            assert!(text.contains("global triggers: on"), "{table}: {text}");
        }
    }
    // The table's own namespace differs between builds: it may be the one that the setup means. Right
    // for `events table` is `unknown` (ENG-1288).
    let sack = "#if A
namespace Mill;
#else
namespace Harbour;
#endif
table 50470 Sack
{
    fields { field(1; No; Integer) { } }
}
";
    let code = (setup.replace('@', "Mill.Sack")).replace("Record 50420", "Record 50470");
    let (head, rest) = code.split_once("        case").unwrap();
    let (_, tail) = rest.split_once("        end;\n").unwrap();
    let guard = "        if TableId <> Database::Mill.Sack then\n            exit;\n        OnDatabaseInsert := true;\n";
    let guarded = format!("{head}{guard}{tail}");
    for code in [&code, &guarded] {
        let t = workspace(false, false, &[sack, code]);
        let put = "Codeunit \"Setup\"::Put".to_string();
        check(code, &t, &[(put, "may-commit", "unknown")]);
        let text = events(&t, "50470");
        assert!(text.contains("global triggers: on"), "{code}: {text}");
    }
    // A `Sack` surely in Mill, in an app that the setup's app doesn't know, is no reason to pass over
    // the one that may be: alc 18.0.41 takes these apps.
    let go = "namespace Orchard;\ncodeunit 50400 Asker\n{\n    procedure Go()\n    var\n        S: Codeunit 50440;\n    begin\n        S.Put();\n    end;\n}\n";
    let other =
        "namespace Mill;\ntable 50530 Sack\n{\n    fields { field(1; No; Integer) { } }\n}\n";
    let t = program(&[("ws", "one two", go), ("one", "", other), ("two", "", "")]);
    std::fs::write(t.path().join("two/src/a.al"), sack).unwrap();
    std::fs::write(t.path().join("two/src/b.al"), &code).unwrap();
    check("two sacks", &t, &[(ask("Go"), "may-commit", "unknown")]);
}

/// A write runs the trigger of a setup that names the same table, whatever is loaded. A table opened by
/// a name that isn't surely a loaded one's has no table, so the setup is asked about the name.
#[test]
fn a_write_on_the_table_that_a_setup_names_may_run_its_trigger() {
    let code = "namespace Harbour;
using System.Environment;
codeunit 50440 Asker
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure S(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        case TableId of
            Database::Mill.Crate:
                OnDatabaseInsert := true;
        end;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Global Triggers\", 'OnDatabaseInsert', '', false, false)]
    local procedure I(RecRef: RecordRef)
    begin
        Commit();
    end;

    procedure ByRecord()
    var
        C: Record Mill.Crate;
    begin
        C.Insert();
    end;

    procedure ByRef()
    var
        R: RecordRef;
    begin
        R.Open(Database::Mill.Crate);
        R.Insert();
    end;

    procedure OtherRef()
    var
        R: RecordRef;
    begin
        R.Open(Database::Mill.Barrel);
        R.Insert();
    end;

    procedure OtherOperation()
    var
        R: RecordRef;
    begin
        R.Open(Database::Mill.Crate);
        R.Modify();
    end;

    procedure AnyRef(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
        R.Insert();
    end;
}
";
    let guard = "        if TableId <> Database::Mill.Crate then\n            exit;\n        OnDatabaseInsert := true;\n";
    let (head, rest) = code.split_once("        case").unwrap();
    let (_, tail) = rest.split_once("        end;\n").unwrap();
    let guarded = format!("{head}{guard}{tail}");
    let table = |ns: &str, n: u32| {
        format!(
            "namespace {ns};\ntable {n} Crate\n{{\n    fields {{ field(1; No; Integer) {{ }} }}\n}}\n"
        )
    };
    let mill = table("Mill", 50500);
    for code in [code, &guarded] {
        // Mill's is loaded beside an app that isn't; only our own of the name is loaded.
        let near = program(&[("ws", "gone near", code), ("near", "", &mill)]);
        let own = program(&[("ws", "gone", code)]);
        std::fs::write(own.path().join("ws/src/b.al"), table("Harbour", 50420)).unwrap();
        for (what, t) in [("near", &near), ("own", &own)] {
            let rows = [
                ("ByRecord", "unknown"),
                ("ByRef", "unknown"),
                ("OtherRef", "no"),
                ("OtherOperation", "no"),
                // With an exception, as before: the setup turns on one table, and it may be any.
                ("AnyRef", "no"),
            ];
            let rows = rows.map(|(r, want)| (ask(r), "may-commit", want));
            check(what, t, &rows);
            let ws = t.path().join("ws");
            let any = ask("AnyRef");
            let run = alsem(&["prove", path(&ws), &any, "may-commit", "--format", "human"]);
            let text = String::from_utf8_lossy(&run.stdout);
            let except = text.contains("except may via global trigger: ");
            assert!(except, "{what}: {text}");
        }
    }
    // A table of two names in two builds, which the setup names by its number.
    let by_number = code.replace("Database::Mill.Crate:\n", "50420:\n").replace(
        "Open(Database::Mill.Crate)",
        "Open(Database::Harbour.Crate)",
    );
    assert_eq!(by_number.matches("50420:").count(), 1);
    let ours = table("Harbour", 50420);
    let bag = ours.replace("Crate", "Bag");
    for (first, second) in [(&bag, &ours), (&ours, &bag)] {
        let t = program(&[("ws", "gone", &by_number)]);
        let both = format!("#if A\n{first}#else\n{second}#endif\n");
        std::fs::write(t.path().join("ws/src/b.al"), both).unwrap();
        check("two names", &t, &[(ask("ByRef"), "may-commit", "unknown")]);
    }
}

/// A record whose `#if` arms name two tables of one namespace, both with a space in the name, is of
/// neither for sure. The builds disagree about a NAME, so what a check on it lets through is not known:
/// neither `yes` nor `no`.
#[test]
fn a_record_of_two_tables_in_two_builds_passes_each_check() {
    let arms = "#if A\n        C: Record Quay.\"Crate A\";\n#else\n        C: Record Quay.\"Crate B\";\n#endif\n";
    let code = |checked: &str| {
        guards(50440, "Arms", "Crate", checked).replace("        C: Record Crate;\n", arms)
    };
    for checked in ["Quay.\"Crate A\"", "Quay.\"Crate B\""] {
        let rows = ["CaseVar", "OnlyVar", "ExitRef"].map(|way| {
            (
                format!("Codeunit \"Arms\"::Ask{way}"),
                "writes-table:Log",
                "unknown",
            )
        });
        check(checked, &workspace(false, false, &[&code(checked)]), &rows);
    }
}

/// Mill's app from its symbols only, beside ours: a run named with a namespace is Mill's or ours.
#[test]
fn an_app_of_symbols_only_is_told_apart_by_its_namespace() {
    let symbols = r#"{"RuntimeVersion":"15.0","Namespaces":[{"Name":"Mill","Tables":[{"Id":50520,"Name":"Crate","Fields":[{"Id":1,"Name":"No","TypeDefinition":{"Name":"Integer"}}]}],"Codeunits":[{"Id":50510,"Name":"Crane","Methods":[]},{"Id":50511,"Name":"Hoist","Methods":[]}]}],"AppId":"13021302-0000-4000-8000-000000001302","Name":"Mill App","Publisher":"t","Version":"1.0.0.0"}"#;
    let code = "namespace Harbour;
codeunit 50401 Asker
{
    procedure Mills()
    begin
        Codeunit.Run(Codeunit::Mill.Crane);
    end;

    procedure Ours()
    begin
        Codeunit.Run(Codeunit::Harbour.Crane);
    end;

    procedure Fits()
    begin
        Codeunit.Run(Codeunit::Mill.Hoist);
    end;

    procedure Misses()
    begin
        Codeunit.Run(Codeunit::Harbour.Hoist);
    end;
}
";
    let with_symbols = |files: &[&str]| {
        let t = workspace(false, false, files);
        crate::symbol_app::write_symbol_app(
            &t.path().join("ws/.alpackages/t_Mill App_1.0.0.0.app"),
            "13021302-0000-4000-8000-000000001302",
            "Mill App",
            "1.0.0.0",
            symbols,
        );
        t
    };
    let t = with_symbols(&[code, &guards(50440, "Both", "Mill.Crate", "Harbour.Crate")]);
    // Its `Hoist` is the only one, so the namespace alone decides.
    for (routine, followed) in [("Fits", true), ("Misses", false)] {
        let ws = t.path().join("ws");
        let run = alsem(&["explain", path(&ws), "--routine", &ask(routine)]);
        let text = String::from_utf8_lossy(&run.stdout);
        let reached = text.contains("limits: symbol-only-dependency 1");
        assert_eq!(reached, followed, "{routine}: {text}");
    }
    // Code without source may open the page whose number our code hands on.
    for (ns, want) in [("Harbour", "unknown"), ("Mill", "no")] {
        let hands_on = format!(
            "namespace Harbour;\ncodeunit 50402 Giver\n{{\n    procedure Give(): Integer\n    \
             begin\n        exit(Page::{ns}.Board);\n    end;\n}}\n"
        );
        let opened = "Page \"Board\"::OnOpenPage".to_string();
        let row = [(opened, "callers-intercept-errors", want)];
        check(ns, &with_symbols(&[&hands_on]), &row);
    }
    check(
        "symbols",
        &t,
        &[
            (ask("Mills"), "may-commit", "unknown"),
            // Right is `no`: the name says which one it is. Two loaded objects of the last name are
            // not told apart yet, as before (ENG-1288).
            (ask("Ours"), "may-commit", "unknown"),
            (
                "Codeunit \"Both\"::AskOnlyVar".to_string(),
                "writes-table:Log",
                "no",
            ),
        ],
    );
}

/// `alsem graph` shows a part's page only where it is the one of the written namespace.
#[test]
fn the_graph_shows_the_part_of_its_namespace() {
    for (ns, shown) in [("Mill", false), ("Harbour", true)] {
        let t = workspace(false, false, &[&asker(ns)]);
        let ws = t.path().join("ws");
        let run = alsem(&["graph", path(&ws)]);
        let graph = crate::cli_graph_export::Graph::parse(&String::from_utf8_lossy(&run.stdout));
        let edges: Vec<String> = (graph.edges.iter())
            .map(|e| {
                let label = |end: &str| graph.label(e[end].as_str().unwrap());
                format!("{} -> {}", label("caller"), label("callee"))
            })
            .filter(|e| e.starts_with("Host") && e.contains("-> Board"))
            .collect();
        assert_eq!(!edges.is_empty(), shown, "{ns}: {edges:?}");
    }
}

/// A table's number handed on as a value: `@A` is checked, `@B` handed over.
const VALUES: &str = r#"namespace Harbour;
codeunit 50401 Asker
{
    local procedure Skip(T: Integer)
    var
        L: Record Log;
    begin
        case T of
            Database::@A:
                ;
            else
                L.Insert();
        end;
    end;

    local procedure Only(T: Integer)
    var
        L: Record Log;
    begin
        case T of
            Database::@A:
                L.Insert();
        end;
    end;

    local procedure SkipIf(T: Integer)
    var
        L: Record Log;
    begin
        if T = Database::@A then
            exit;
        L.Insert();
    end;

    procedure AskSkip()
    begin
        Skip(Database::@B);
    end;

    procedure AskOnly()
    begin
        Only(Database::@B);
    end;

    procedure AskSkipIf()
    begin
        SkipIf(Database::@B);
    end;
}
"#;

#[test]
fn a_tables_number_named_with_a_namespace_equals_no_other_for_sure() {
    for (checked, handed) in [
        ("Mill.Crate", "Harbour.Crate"),
        ("Harbour.Crate", "Mill.Crate"),
        ("Harbour.Crate", "Crate"),
        ("Crate", "Mill.Crate"),
    ] {
        let code = VALUES.replace("@A", checked).replace("@B", handed);
        let rows = ["AskSkip", "AskOnly", "AskSkipIf"].map(|r| (ask(r), "writes-table:Log", "yes"));
        for loaded in [true, false] {
            let t = workspace(false, loaded, &[&code]);
            check(&format!("{handed} against {checked}"), &t, &rows);
        }
    }
    // Two plain names are equal while every app is loaded. Without one, no such number is known: right is
    // still `no` (one file, one name), and al-sem said it before ENG-1315.
    let code = VALUES.replace("@A", "Crate").replace("@B", "Crate");
    let both = |want| ["AskSkip", "AskSkipIf"].map(|r| (ask(r), "writes-table:Log", want));
    check(
        "plain, an app missing",
        &workspace(false, false, &[&code]),
        &both("yes"),
    );
    let ours = "namespace Harbour;\n".to_string()
        + &[LOG, &code, &objects("Harbour", 50400, false)]
            .concat()
            .replace("namespace Harbour;\n", "");
    check(
        "plain, all loaded",
        &program(&[("ws", "", &ours)]),
        &both("no"),
    );
}

/// One app may have two tables of one name, each in its own `#if` arm and namespace.
#[test]
fn one_app_with_two_tables_of_the_name_decides_nothing() {
    let arms = "#if A
namespace Mill;
table 50470 Sack
{
    fields { field(1; No; Integer) { } }
    trigger OnDelete()
    begin
        Commit();
    end;
}
#else
namespace Harbour;
table 50471 Sack
{
    fields { field(1; No; Integer) { } }
    trigger OnDelete()
    begin
        Commit();
    end;
}
#endif
";
    let code = VALUES
        .replace("@A", "Harbour.Sack")
        .replace("@B", "Harbour.Sack");
    let open = "namespace Harbour;
codeunit 50402 Opener
{
    procedure Go()
    var
        R: RecordRef;
    begin
        R.Open(Database::Harbour.Sack);
        R.Delete(true);
    end;
}
";
    check(
        "two arms",
        &workspace(false, false, &[arms, &code, open]),
        &[
            (ask("AskSkip"), "writes-table:Log", "yes"),
            (ask("AskOnly"), "writes-table:Log", "yes"),
            (ask("AskSkipIf"), "writes-table:Log", "yes"),
            (
                "Codeunit \"Opener\"::Go".to_string(),
                "may-commit",
                "unknown",
            ),
        ],
    );
}

/// A subscriber's publisher keeps its old reading, by the last name alone (ENG-1206, ENG-1209).
#[test]
fn a_subscribers_publisher_answers_as_before() {
    let code = "namespace Harbour;
codeunit 50401 Asker
{
    [EventSubscriber(ObjectType::Table, Database::@.Crate, 'OnAfterInsertEvent', '', false, false)]
    local procedure S()
    begin
        Commit();
    end;

    procedure Put()
    var
        C: Record Crate;
    begin
        C.Insert();
    end;
}
";
    for ns in ["Mill", "Harbour"] {
        let t = workspace(false, false, &[&code.replace('@', ns)]);
        check(ns, &t, &[(ask("Put"), "may-commit", "yes")]);
    }
}

/// ENG-1315: a table moved to another app (`ObsoleteState = Moved`) keeps its number there, under another
/// namespace or name, and `R.Number` is compared by number. Two names are two tables only when a table
/// of each is loaded and the numbers differ in every build. alc 18.0.41 takes a record of the moved
/// table beside a check on the new one, and refuses `Database::` with the moved one (AL0797).
#[test]
fn a_moved_table_keeps_its_number_under_another_name() {
    let fields = "fields { field(1; No; Integer) { } }";
    let moved = "ObsoleteState = Moved;\n    ObsoleteReason = 'x';\n    MovedTo = '13021302-0000-4000-8000-000000000430';";
    let table = |n: u32, name: &str, more: &str| {
        format!("table {n} {name}\n{{\n    {more}\n    {fields}\n}}\n")
    };
    let new = [
        "namespace Mill;\n".to_string(),
        table(50710, "Crate", ""),
        table(50711, "Basket", ""),
        table(50713, "Tub", ""),
        table(50715, "Vat", ""),
    ]
    .concat();
    let old = [
        "namespace Quay;\n".to_string(),
        table(50710, "Crate", moved),
        table(50711, "Hamper", moved),
        table(50712, "Tub", moved),
        "#if ODD\n".to_string(),
        table(50714, "Vat", moved),
        "#else\n".to_string(),
        table(50715, "Vat", moved),
        "#endif\n".to_string(),
    ]
    .concat();
    let porter = "namespace Quay;
codeunit 50720 Porter
{
    procedure Hold(var R: RecordRef)
    var
        C: Record Quay.Crate;
    begin
        R.GetTable(C);
    end;
}
";
    let hands_on = "namespace Harbour;
codeunit 50460 Asker
{
    procedure Go()
    var
        P: Codeunit Quay.Porter;
        R: RecordRef;
    begin
        P.Hold(R);
        Check(R);
    end;

    local procedure Check(R: RecordRef)
    begin
        if R.Number <> Database::Mill.Crate then
            exit;
        Commit();
    end;
}
";
    let mut files = vec![LOG.to_string(), hands_on.to_string()];
    let mut rows = vec![(ask("Go"), "may-commit", "yes")];
    let pairs = [
        ("SameName", "Quay.Crate", "Mill.Crate", "yes"),
        ("NewName", "Quay.Hamper", "Mill.Basket", "yes"),
        ("OtherTable", "Quay.Hamper", "Mill.Crate", "no"),
        ("NewNumber", "Quay.Tub", "Mill.Tub", "no"),
        ("NumberByBuild", "Quay.Vat", "Mill.Vat", "yes"),
        ("NotLoaded", "Quay.Crate", "Mill.Ghost", "yes"),
    ];
    for (i, (name, held, checked, want)) in pairs.into_iter().enumerate() {
        files.push(guards(50440 + i, name, held, checked));
        for way in ["ExitRef", "OnlyVar"] {
            rows.push((
                format!("Codeunit \"{name}\"::Ask{way}"),
                "writes-table:Log",
                want,
            ));
        }
    }
    // One namespace line for the whole file.
    let ours = files.concat().replace("namespace Harbour;\n", "");
    let ours = format!("namespace Harbour;\n{ours}");
    let t = program(&[
        ("ws", "mill quay port", &ours),
        ("mill", "", &new),
        ("quay", "mill", &old),
        ("port", "quay", porter),
    ]);
    check("moved", &t, &rows);
}

/// While an app is missing (`gone`), a whole name means the loaded table only where the compiler would
/// refuse a second one: our own app or one we declare has it, in every build, and it isn't `Internal`.
/// Alc 18.0.41: AL0275 for `Mill.Crate` in two declared apps.
#[test]
fn while_an_app_is_missing_a_whole_name_means_a_declared_apps_table() {
    let table = |n: u32, name: &str, more: &str| {
        format!(
            "table {n} {name}\n{{\n    {more}\n    fields {{ field(1; No; Integer) {{ }} }}\n}}\n"
        )
    };
    let mill = "namespace Mill;\n".to_string() + &table(50710, "Crate", "");
    let quay = [
        "namespace Quay;\n".to_string(),
        table(50711, "Sack", ""),
        table(50712, "Keg", "Access = Internal;"),
        "#if ODD\n".to_string(),
        table(50713, "Cask", ""),
        "#endif\n".to_string(),
    ]
    .concat();
    let pairs = [
        ("Declared", r#"Quay."Sack""#, "Mill.Crate"),
        ("OurOwn", r#"Harbour."Bin""#, "Mill.Crate"),
        ("OurHidden", r#"Harbour."Chest""#, "Mill.Crate"),
        ("Hidden", r#"Quay."Keg""#, "Mill.Crate"),
        ("OneBuild", r#"Quay."Cask""#, "Mill.Crate"),
        // The same without quotes. The model lost them, so this may be a table `"Quay.Sack"` of `gone`.
        // Right is `no` for the first three; ENG-1288 keeps the quotes and can say it again.
        ("DeclaredBare", "Quay.Sack", "Mill.Crate"),
        ("OurOwnBare", "Harbour.Bin", "Mill.Crate"),
        ("OurHiddenBare", "Harbour.Chest", "Mill.Crate"),
        ("HiddenBare", "Quay.Keg", "Mill.Crate"),
        ("OneBuildBare", "Quay.Cask", "Mill.Crate"),
    ];
    let mut files = vec![
        LOG.to_string(),
        table(50461, "Bin", ""),
        table(50462, "Chest", "Access = Internal;"),
    ];
    for (i, (name, held, checked)) in pairs.into_iter().enumerate() {
        files.push(guards(50440 + i, name, held, checked));
    }
    let ours =
        "namespace Harbour;\n".to_string() + &files.concat().replace("namespace Harbour;\n", "");
    // (what `port` needs, the answers for `pairs`): an app that lacks `gone` and doesn't declare the
    // tables' apps may write their names for `gone`'s tables. Right for the first three is `no`
    // with it too: our own code wrote both names. Which app wrote a name isn't kept, so al-sem says `yes`.
    for (port, want) in [
        ("quay", ["no", "no", "no", "yes", "yes"]),
        ("gone", ["yes", "yes", "yes", "yes", "yes"]),
    ] {
        let want = want.into_iter().chain(["yes"; 5]);
        let t = program(&[
            ("ws", "mill quay port gone", &ours),
            ("mill", "", &mill),
            ("quay", "", &quay),
            ("port", port, "codeunit 50720 Porter\n{\n}\n"),
        ]);
        let rows: Vec<_> = (pairs.iter().zip(want))
            .map(|((name, ..), want)| {
                let ask = format!("Codeunit \"{name}\"::AskExitRef");
                (ask, "writes-table:Log", want)
            })
            .collect();
        check(port, &t, &rows);
    }
}

/// The same without namespaces: only the name changed on the move. Our own code can't name the moved
/// table then (AL0797), but an app compiled before the move still hands a record of it on.
#[test]
fn a_moved_table_without_a_namespace_keeps_its_number_too() {
    let table = |n: u32, name: &str, more: &str| {
        format!(
            "table {n} {name}\n{{\n    {more}\n    fields {{ field(1; No; Integer) {{ }} }}\n}}\n"
        )
    };
    let moved = "ObsoleteState = Moved;\n    MovedTo = '13021302-0000-4000-8000-000000000430';";
    let old = table(50710, "Crate", moved) + &table(50711, "Sack", "");
    let hold = |n: u32, name: &str| {
        format!(
            "codeunit {n} Hold{name}\n{{\n    procedure Hold(var R: RecordRef)\n    var\n        C: Record {name};\n    begin\n        R.GetTable(C);\n    end;\n}}\n"
        )
    };
    let go = |name: &str| {
        format!(
            "    procedure Go{name}()\n    var\n        P: Codeunit Hold{name};\n        R: RecordRef;\n    begin\n        P.Hold(R);\n        Check(R);\n    end;\n"
        )
    };
    let ours = format!(
        "codeunit 50460 Asker\n{{\n{}{}    local procedure Check(R: RecordRef)\n    begin\n        if R.Number <> Database::Basket then\n            exit;\n        Commit();\n    end;\n}}\n",
        go("Crate"),
        go("Sack")
    );
    // `gone` is declared and not loaded, by us or by `port`, which doesn't declare Basket's app: two
    // lone names are still two tables, a loaded one or not.
    let lone = LOG.replace("namespace Harbour;\n", "")
        + &table(50461, "Bin", "")
        + &guards(50440, "Lone", "Bin", "Ghost").replace("namespace Harbour;\n", "");
    let ours = ours + &lone;
    for (needs, port_needs) in [
        ("mill quay port", "quay"),
        ("mill quay port gone", "quay"),
        ("mill quay port gone", "quay gone"),
    ] {
        let t = program(&[
            ("ws", needs, &ours),
            ("mill", "", &table(50710, "Basket", "")),
            ("quay", "mill", &old),
            (
                "port",
                port_needs,
                &(hold(50720, "Crate") + &hold(50721, "Sack")),
            ),
        ]);
        check(
            &format!("{needs}, port: {port_needs}"),
            &t,
            &[
                (ask("GoCrate"), "may-commit", "yes"),
                (ask("GoSack"), "may-commit", "no"),
                (
                    r#"Codeunit "Lone"::AskExitRef"#.to_string(),
                    "writes-table:Log",
                    "no",
                ),
            ],
        );
    }
}

/// `gone` is missing. Its `Quay.Vat` may be the table that moved to `Mill.Crate`; the loaded `Vat` has a
/// namespace that depends on the build, so it doesn't settle which table `Quay.Vat` is.
#[test]
fn a_loaded_table_whose_namespace_is_not_known_does_not_settle_a_whole_name() {
    let table = |n: u32, name: &str| {
        format!("table {n} {name}\n{{\n    fields {{ field(1; No; Integer) {{ }} }}\n}}\n")
    };
    let pairs = [
        ("Unclear", r#"Quay."Vat""#, "Mill.Crate", "yes"),
        ("Clear", r#"Quay."Sack""#, "Mill.Crate", "no"),
        // One name without a namespace: the `using` may mean `gone`'s Basket, with Sack's number. Right
        // is then `yes`; al-sem says `no`, as before ENG-1315 (ENG-1316).
        ("OnePlain", r#"Quay."Sack""#, "Basket", "no"),
        // Without quotes on the held name. Right is `no` for the first; ENG-1288 can say it again. The
        // second is right by accident (the lost quotes, not the `using`): no guard for ENG-1316.
        ("ClearBare", "Quay.Sack", "Mill.Crate", "yes"),
        ("OnePlainBare", "Quay.Sack", "Basket", "yes"),
        // Only a table extension is loaded under the name; its number is no table's.
        ("Extension", r#"Quay."Lid""#, "Mill.Crate", "yes"),
    ];
    let mut ours = "namespace Harbour;\nusing Gone;\n".to_string();
    ours += &LOG.replace("namespace Harbour;\n", "");
    ours += "tableextension 50461 Lid extends Mill.Crate\n{\n    fields { field(50461; Top; Integer) { } }\n}\n";
    for (i, (name, held, checked, _)) in pairs.into_iter().enumerate() {
        ours += &guards(50440 + i, name, held, checked).replace("namespace Harbour;\n", "");
    }
    let mill = "namespace Mill;\n".to_string() + &table(50710, "Crate") + &table(50715, "Basket");
    let quay = "namespace Quay;\n".to_string() + &table(50711, "Sack");
    let reed = "#if ODD\nnamespace Quay;\n#else\nnamespace Reed;\n#endif\n".to_string()
        + &table(50714, "Vat");
    let t = program(&[
        ("ws", "mill quay reed gone", &ours),
        ("mill", "", &mill),
        ("quay", "", &quay),
        ("reed", "", &reed),
    ]);
    let rows: Vec<_> = (pairs.into_iter())
        .map(|(name, .., want)| {
            let ask = format!("Codeunit \"{name}\"::AskExitRef");
            (ask, "writes-table:Log", want)
        })
        .collect();
    check("gone is missing", &t, &rows);
}

/// `Record "Mill.Crate"` is a table of that very name, not the `Crate` of `Mill`. Two loaded apps have
/// one, both moved away, so the record's table isn't settled: Quay's is `Mill.Tub` now.
#[test]
fn a_moved_table_with_a_dot_in_its_name_keeps_its_number() {
    let table = |n: u32, name: &str, more: &str| {
        format!(
            "table {n} {name}\n{{\n    {more}\n    fields {{ field(1; No; Integer) {{ }} }}\n}}\n"
        )
    };
    let moved = "ObsoleteState = Moved;\n    MovedTo = '13021302-0000-4000-8000-000000000430';";
    let hold = |n: u32, name: &str, table: &str| {
        format!(
            "codeunit {n} Hold{name}\n{{\n    procedure Hold(var R: RecordRef)\n    var\n        C: Record {table};\n    begin\n        R.GetTable(C);\n    end;\n}}\n"
        )
    };
    let go = |name: &str| {
        format!(
            "    procedure Go{name}()\n    var\n        P: Codeunit Hold{name};\n        R: RecordRef;\n    begin\n        P.Hold(R);\n        Check(R);\n    end;\n"
        )
    };
    let ours = format!(
        "namespace Harbour;\nusing Pier;\ncodeunit 50460 Asker\n{{\n{}{}    local procedure Check(R: RecordRef)\n    begin\n        if R.Number <> Database::Mill.Tub then\n            exit;\n        Commit();\n    end;\n}}\n",
        go("Dotted"),
        go("Sack")
    );
    let mill =
        "namespace Mill;\n".to_string() + &table(50710, "Tub", "") + &table(50716, "Crate", "");
    let quay = "namespace Quay;\n".to_string()
        + &table(50710, "\"Mill.Crate\"", moved)
        + &table(50712, "Sack", "");
    let reed = "namespace Reed;\n".to_string() + &table(50711, "\"Mill.Crate\"", moved);
    let port = "namespace Pier;\nusing Quay;\n".to_string()
        + &hold(50720, "Dotted", "\"Mill.Crate\"")
        + &hold(50721, "Sack", "Sack");
    let t = program(&[
        ("ws", "mill quay reed port", &ours),
        ("mill", "", &mill),
        ("quay", "mill", &quay),
        ("reed", "mill", &reed),
        ("port", "quay reed", &port),
    ]);
    check(
        "a dot in the name",
        &t,
        &[
            (ask("GoDotted"), "may-commit", "yes"),
            (ask("GoSack"), "may-commit", "no"),
        ],
    );

    // The dotted table's app `gone` isn't loaded: the loaded `Crate` of `Mill` doesn't settle the name.
    let port = "namespace Pier;\nusing Gone;\n".to_string()
        + &hold(50720, "Dotted", "\"Mill.Crate\"")
        + &hold(50721, "Sack", "Mill.\"Crate\"");
    let t = program(&[
        ("ws", "mill port gone", &ours),
        ("mill", "", &mill),
        ("port", "gone mill", &port),
    ]);
    check(
        "a dot in the name of a missing app's table",
        &t,
        &[
            (ask("GoDotted"), "may-commit", "yes"),
            (ask("GoSack"), "may-commit", "no"),
        ],
    );

    // `--single-app` reads our own tables only, so the package's dotted table isn't known there either.
    let ours = "namespace Mill;\nusing Gone;\n".to_string()
        + &table(50710, "Tub", "")
        + &table(50716, "Crate", "")
        + "codeunit 50460 Asker\n{\n    procedure Go()\n    var\n        C: Record \"Mill.Crate\";\n        R: RecordRef;\n    begin\n        R.GetTable(C);\n        Check(R);\n    end;\n\n    local procedure Check(R: RecordRef)\n    begin\n        if R.Number <> Database::Mill.Tub then\n            exit;\n        Commit();\n    end;\n}\n";
    let gone = "namespace Gone;\n".to_string() + &table(50710, "\"Mill.Crate\"", moved);
    check(
        "a dot in the name, --single-app",
        &program(&[("ws", "gone", &ours), ("gone", "", &gone)]),
        &[
            (ask("Go"), "may-commit", "yes"),
            (ask("Go"), "may-commit --single-app", "yes"),
        ],
    );
}

/// `Database::Basket` handed on as a number, or compared with one. While `gone` is missing the `using`
/// may mean its Basket, whose number isn't known; 50715 is the loaded one's.
#[test]
fn a_table_number_handed_on_is_known_only_with_every_app_loaded() {
    let ours = "namespace Harbour;\nusing Gone;\ncodeunit 50460 Asker\n{\n    procedure Handed()\n    begin\n        Take(Database::Basket);\n    end;\n\n    procedure Compared()\n    begin\n        Match(50711);\n    end;\n\n    local procedure Take(T: Integer)\n    begin\n        if T <> 50711 then\n            exit;\n        Commit();\n    end;\n\n    local procedure Match(T: Integer)\n    begin\n        if T <> Database::Basket then\n            exit;\n        Commit();\n    end;\n}\n";
    let mill =
        "namespace Mill;\ntable 50715 Basket\n{\n    fields { field(1; No; Integer) { } }\n}\n";
    for (needs, using, want) in [("mill gone", "Gone", "yes"), ("mill", "Mill", "no")] {
        let ours = ours.replace("using Gone", &format!("using {using}"));
        let t = program(&[("ws", needs, &ours), ("mill", "", mill)]);
        check(
            needs,
            &t,
            &[
                (ask("Handed"), "may-commit", want),
                (ask("Compared"), "may-commit", want),
            ],
        );
    }

    // Every package is there, but `--single-app` reads our own tables only: `Crate` is Mill's (50520),
    // not our own of the namespace Harbour (50420).
    let ours = ours
        .replace(
            "namespace Harbour;\nusing Gone;",
            "namespace Pier;\nusing Mill;",
        )
        .replace("Basket", "Crate")
        .replace("50711", "50520");
    let row = |r| (ask(r), "may-commit --single-app", "yes");
    check(
        "single-app",
        &workspace(false, true, &[&ours]),
        &[row("Handed"), row("Compared")],
    );
}

/// A table that is always temporary is never written (ENG-1047), but only where `prove` reads every app: one
/// that it doesn't read may have a stored table of the name, which may be digits, or of the number, when ours
/// has moved there (alc 18.0.41 accepts a temporary one that moved to a stored one).
#[test]
fn a_temporary_table_is_never_written_only_with_every_app_loaded() {
    let table = |n, name, kind| {
        format!("table {n} {name}\n{{\n{kind}    fields {{ field(1; No; Integer) {{ }} }}\n}}\n")
    };
    let kind = "    TableType = Temporary;\n";
    let moved = format!(
        "{kind}    ObsoleteState = Moved;\n    ObsoleteReason = 'moved';\n    MovedTo = '13021302-0000-4000-8000-{:012}';\n",
        "mill".bytes().map(u32::from).sum::<u32>()
    );
    let ours = format!(
        "namespace Harbour;\n{}{}{}{}codeunit 50460 Asker\n{{\n    procedure Into(var R: RecordRef)\n    begin\n        R.Insert();\n    end;\n}}\n",
        table(50420, "Basket", kind),
        table(50421, "Tray", kind),
        table(50422, "\"007\"", kind),
        table(50716, "Crate", &moved),
    );
    let mill = format!(
        "namespace Mill;\n{}{}{}",
        table(50715, "Basket", ""),
        table(50717, "\"007\"", ""),
        table(50716, "Crate", "")
    );
    let row = |question, want| (ask("Into"), question, want);
    check(
        "every app loaded, and --single-app",
        &program(&[("ws", "mill", &ours), ("mill", "", &mill)]),
        &[
            row("writes-table:Basket", "unknown"),
            row("writes-table:Tray", "no"),
            row("writes-table:50420", "no"),
            row("writes-table:Basket --single-app", "unknown"),
            row("writes-table:007 --single-app", "unknown"),
            row("writes-table:50716 --single-app", "unknown"),
        ],
    );
    check(
        "an app not loaded",
        &program(&[("ws", "mill", &ours)]),
        &[
            row("writes-table:Basket", "unknown"),
            row("writes-table:007", "unknown"),
            row("writes-table:50716", "unknown"),
            // Right is `no`, but al-sem doesn't know every app here.
            row("writes-table:Tray", "unknown"),
            row("writes-table:50420", "unknown"),
        ],
    );
}

/// The app a table moved to may need ours, and then nothing in ours says that it isn't loaded (alc 18.0.41
/// accepts such a table without a dependency). Its table is stored, under the same number.
#[test]
fn a_temporary_table_that_may_have_moved_can_be_written() {
    let table = |n, name, marks| {
        format!(
            "table {n} {name}\n{{\n    TableType = Temporary;\n{marks}    fields {{ field(1; No; Integer) {{ }} }}\n}}\n"
        )
    };
    let moved = "    ObsoleteState = Moved;\n    ObsoleteReason = 'moved';\n    MovedTo = '13021302-0000-4000-8000-000000000001';\n";
    let ours = format!(
        "namespace Harbour;\n{}{}{}{}#if OLD\n{}#else\n{}#endif\ncodeunit 50460 Asker\n{{\n    procedure Into(var R: RecordRef)\n    begin\n        R.Insert();\n    end;\n}}\n",
        table(50420, "Tray", ""),
        table(
            50421,
            "Later",
            "    ObsoleteState = PendingMove;\n    ObsoleteReason = 'moves';\n    MovedTo = '13021302-0000-4000-8000-000000000001';\n"
        ),
        table(50422, "Crate", moved),
        table(50423, "Arm", &format!("#if MOVED\n{moved}#endif\n")),
        table(50424, "Copy", ""),
        table(50424, "Copy", moved),
    );
    let row = |question, want| (ask("Into"), question, want);
    check(
        "a moved table, its new app not declared",
        &program(&[("ws", "", &ours)]),
        &[
            row("writes-table:50422", "unknown"),
            row("writes-table:Crate", "unknown"),
            row("writes-table:50423", "unknown"),
            row("writes-table:50424", "unknown"),
            row("writes-table:50420", "no"),
            row("writes-table:Tray", "no"),
            row("writes-table:50421", "no"),
        ],
    );
}
