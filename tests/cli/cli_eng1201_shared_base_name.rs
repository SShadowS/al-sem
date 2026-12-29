//! ENG-1201: an extension of an object whose name another object has too, in another namespace of
//! another app (one app can't declare a name twice, AL0197). With both loaded, which one the extension
//! extends is not known, whatever the namespaces say, and each answer that rests on it is open. The one
//! exception is an object that moved to another app.
//!
//! al-sem once took two objects of the name for "extends nothing": a call without parentheses to a
//! procedure of the base was dropped as the read of a value, and what the procedure does had no
//! caller. That gave a firm `no`.
//!
//! The programs compile with alc 18.0.41, the ones of `EITHER` with `A` (without it too, but for code
//! that names what only One's object has).

use std::path::Path;

use serde_json::Value;

use crate::clean_env::command;

const DEP: &str = r#""id":"12011201-0000-4000-8000-000000001202","name":"D1201","publisher":"t","version":"1.0.0.0""#;

/// `Line` and `H` are what a name in an extension's code may mean; both run `X5::Work`.
const ONE: &str = r#"namespace One;
table 50100 "Log"
{
    fields { field(1; K; Integer) { AutoIncrement = true; } }
    keys { key(PK; K) { } }
}
codeunit 50105 "R5"
{
    trigger OnRun()
    var
        X: Codeunit "X5";
    begin
        X.Work();
    end;
}
codeunit 50106 "X5"
{
    procedure Work()
    var
        D: Record "Done";
    begin
        D.Insert();
    end;
}
table 50108 "Done"
{
    fields { field(1; K; Integer) { AutoIncrement = true; } }
    keys { key(PK; K) { } }
}
table 50107 "T5"
{
    fields { field(1; No; Code[20]) { } field(2; Kind; Integer) { } }
    keys { key(PK; No) { } }
    protected var
        H: Codeunit "R5";

    procedure Line(): Boolean
    var
        X: Codeunit "X5";
    begin
        X.Work();
    end;

    procedure IsEmpty(): Boolean
    var
        X: Codeunit "X5";
    begin
        X.Work();
    end;
}
page 50107 "P5"
{
    // By its number: which `T5` the name means al-sem doesn't read yet (ENG-1206).
    SourceTable = 50107;
    protected var
        H: Codeunit "R5";

    procedure Line(): Boolean
    var
        X: Codeunit "X5";
    begin
        X.Work();
    end;
}
report 50107 "R5"
{
    protected var
        H: Codeunit "R5";

    procedure Line(): Boolean
    var
        X: Codeunit "X5";
    begin
        X.Work();
    end;
}
"#;

/// The other objects of those names.
const TWO: &str = r#"namespace Two;
table 50207 "T5"
{
    fields { field(1; No; Code[20]) { } field(2; Kind; Integer) { } }
    keys { key(PK; No) { } }
}
page 50207 "P5"
{
}
report 50207 "R5"
{
}
"#;

/// A workspace with `ONE` and `files`, over an app with `dependency`.
fn workspace(dependency: &str, files: &[&str]) -> tempfile::TempDir {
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
    write("dep/src/two.al", dependency);
    write("ws/al-sem.dependencies.json", r#"{"sources":["../dep"]}"#);
    write(
        "ws/app.json",
        &format!(
            r#"{{"id":"12011201-0000-4000-8000-000000001201","name":"E1201","publisher":"t","version":"1.0.0.0","runtime":"15.0","target":"OnPrem","dependencies":[{{{DEP}}}]}}"#
        ),
    );
    write("ws/src/one.al", ONE);
    for (i, text) in files.iter().enumerate() {
        write(&format!("ws/src/e{i}.al"), text);
    }
    t
}

fn alsem(ws: &Path, args: &[&str]) -> Value {
    let (verb, rest) = args.split_at(args.iter().take_while(|a| !a.starts_with('-')).count());
    // The workspace goes after the subcommand, before what it asks.
    let subcommand = match verb[0] {
        "query" | "events" => 2,
        _ => 1,
    };
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(&verb[..subcommand])
        .arg(ws)
        .args(&verb[subcommand..])
        .args(rest)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

fn prove(t: &tempfile::TempDir, routine: &str, question: &str) -> Value {
    let mut ask = vec!["prove", routine, question];
    if question.starts_with("callers-") {
        ask.push("--no-dependents");
    }
    alsem(&t.path().join("ws"), &ask)["payload"]["result"].clone()
}

/// The header of the extension `E` of `base` in the namespace `which`; `EITHER`: the build picks it.
fn header(kind: &str, which: &str, base: &str) -> String {
    let extends = format!("{kind} 50110 \"E\" extends");
    match which {
        EITHER => format!(
            "namespace Ext;\n#if A\nusing One;\n#else\nusing Two;\n#endif\n{extends} \"{base}\"\n"
        ),
        _ => format!("namespace Ext;\nusing One;\n{extends} {which}.\"{base}\"\n"),
    }
}

const EITHER: &str = "either";
/// The app beside `ONE` without a second object of those names.
const NONE: &str = "namespace Two;\n";

/// The code of an extension that writes and then runs `code`.
fn body(code: &str) -> String {
    format!(
        "{{\n    procedure Go()\n    var\n        L: Record One.\"Log\";\n    begin\n        \
         L.Insert();\n        {code}\n    end;\n}}\n"
    )
}

const PENDING: &str = "callers-have-pending-writes";
const SAID: &str = "the name of the object this extension extends doesn't say which one it is";
/// Each `unknown` names the extension and what it may extend, with the app of each.
const BOTH_TABLES: &str = "tableextension 50110 \"E\" (E1201) may extend table 50107 \"T5\" (E1201) or \
                           table 50207 \"T5\" (D1201)";

/// Whether the answer names both tables, in any order.
fn names_both(v: &Value) -> bool {
    let text = v.to_string().replace("\\\"", "\"");
    let (head, or) = BOTH_TABLES.split_once(" may extend ").unwrap();
    let (a, b) = or.split_once(" or ").unwrap();
    text.contains(BOTH_TABLES) || text.contains(&format!("{head} may extend {b} or {a}"))
}

/// What the code of the extension calls is its base's, in each kind of extension and each form of the
/// call; open when two objects have the base's name.
///
/// DISCRIMINATION: without `build::mark_shared_bases`, `if Line then` and `if H.Run then` answer
/// `no`; without the undecided `table_procedure` in `full.rs`, both `IsEmpty` do; without
/// `shared_bases_blocker` in `prove.rs` or `callers_context.rs`, some `unknown` names no table.
#[test]
fn a_name_that_either_base_may_declare_is_not_ruled_out() {
    let mut wrong = Vec::new();
    for (kind, base) in [
        ("tableextension", "T5"),
        ("pageextension", "P5"),
        ("reportextension", "R5"),
    ] {
        for code in [
            "if Line then;",
            "if Line() then;",
            "if H.Run then;",
            "H.Run();",
            // The platform has a method of this name too.
            "if IsEmpty then;",
            "if IsEmpty() then;",
        ] {
            if code.contains("IsEmpty") && base != "T5" {
                continue;
            }
            for (dependency, which, right) in [
                (TWO, "One", "unknown"),
                (TWO, EITHER, "unknown"),
                (NONE, "One", "yes"),
            ] {
                let extension = header(kind, which, base) + &body(code);
                let t = workspace(dependency, &[&extension]);
                let mut answers = vec![prove(&t, "E::Go", "writes-table:Done")];
                // `if H.Run then` with an open write is an error in BC, so nothing is pending there.
                if code != "if H.Run then;" {
                    answers.push(prove(&t, "X5::Work", PENDING));
                }
                for r in answers {
                    if r["answer"] != right
                        || (base == "T5" && right == "unknown" && !names_both(&r))
                    {
                        wrong.push(format!("{kind}, {which}: {code}: not {right}: {r}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The header may name its base in other ways, and an `#if` may pick the namespace.
#[test]
fn the_header_says_which_one_in_many_ways() {
    // Only `One."T5"` has the procedure.
    let go = body("\n#if A\n        if Line then;\n#endif\n");
    let header = |base: &str| format!("tableextension 50110 \"E\" extends {base}");
    let picked = format!(
        "namespace Ext;\n#if A\nusing One;\n#else\nusing Two;\n#endif\n{}\n{go}",
        header("\"T5\"")
    );
    let one_arm_says = format!(
        "namespace Ext;\nusing Two;\n#if A\n{}\n#else\n{}\n#endif\n{go}",
        header("One.\"T5\""),
        header("\"T5\"")
    );
    let copy = |context: &str| format!("{context}\n{}\n{go}\n#endif\n", header("\"T5\""));
    let (own, other) = (
        copy("#if A\nnamespace One;"),
        copy("#if not A\nnamespace Ext;\nusing Two;"),
    );
    let mut wrong = Vec::new();
    for (what, files) in [
        ("a `using` per arm", vec![picked.as_str()]),
        ("a namespace in one arm", vec![one_arm_says.as_str()]),
        ("two files", vec![own.as_str(), other.as_str()]),
    ] {
        let r = prove(&workspace(TWO, &files), "X5::Work", PENDING);
        if r["answer"] != "unknown" || !r.to_string().contains(SAID) {
            wrong.push(format!("{what}: {r}"));
        }
        let r = prove(&workspace("namespace Two;\n", &files), "X5::Work", PENDING);
        if r["answer"] != "yes" {
            wrong.push(format!("{what}, one object: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Every command says why, in words that fit: no build decides here.
///
/// DISCRIMINATION: without `NamesVary::BaseName` in `program_calls.rs`, each row fails.
#[test]
fn every_reader_says_that_two_objects_have_the_name() {
    let extension =
        header("tableextension", EITHER, "T5") + &body("if Line then;\n        Commit();");
    let t = workspace(TWO, &[&extension]);
    let ws = t.path().join("ws");
    let at = |code: &str| {
        let line = extension.lines().position(|l| l.contains(code)).unwrap() + 1;
        format!("src/e0.al:{line}")
    };
    let (after, before) = (at("L.Insert();"), at("Commit();"));
    let json = ["--format", "json"];
    let ask = |args: &[&str]| alsem(&ws, &[args, &json].concat());
    let answers = [
        ("throws-error", prove(&t, "E::Go", "throws-error")),
        (PENDING, prove(&t, "X5::Work", PENDING)),
        (
            "commit-between",
            alsem(
                &ws,
                &[
                    "prove",
                    "E::Go",
                    "commit-between",
                    "--after",
                    &after,
                    "--before",
                    &before,
                ],
            )["payload"]["result"]
                .clone(),
        ),
        ("digest", ask(&["digest", "--routine", "E::Go"])),
        (
            "query effects",
            ask(&["query", "effects", "--routine", "E::Go"]),
        ),
        (
            "query touches",
            ask(&["query", "touches", "--table", "Log"]),
        ),
        (
            "query touches, a field",
            ask(&["query", "touches", "--table", "Log", "--field", "K"]),
        ),
    ];
    let mut wrong = Vec::new();
    for (what, v) in answers {
        let text = v.to_string();
        // `yes` needs no reason.
        let said = v["answer"] == "yes" || (text.contains(SAID) && names_both(&v));
        if v["answer"] == "no" || !said || text.contains("another build") {
            wrong.push(format!("{what}: {v}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A header that names its base with a namespace in one build and without in the other: a relation that
/// filters on a field of the base may mean either table's. The second header stands in a file the parser reads
/// with errors.
///
/// DISCRIMINATION: with `extends` of `ModelObject::namespace` as written, `query` leaves Two's table
/// out.
#[test]
fn a_namespace_that_one_build_names_decides_nothing() {
    let arms = |one: &str, two: &str, code: &str| {
        format!(
            "namespace Two;\n{one}\n{two}\n{{\n    fields {{ field(50110; X; Integer) {{ TableRelation = \
             One.\"Log\".K where(K = field(Kind)); }} }}\n\n    procedure Go()\n    \
             begin\n        {code}\n    end;\n}}\n"
        )
    };
    let whole = "tableextension 50110 \"E\" extends";
    let split = arms(
        &format!("#if A\n{whole} One.\"T5\"\n#else"),
        &format!("{whole} \"T5\"\n#endif"),
        "if Line then;",
    );
    let inside = arms(
        &format!("{whole}\n#if A\nOne.\"T5\"\n#else"),
        "\"T5\"\n#endif",
        "if Line then;",
    );
    let certain = arms(&format!("{whole} One.\"T5\""), "", "if Line then;");
    let mut wrong = Vec::new();
    for (what, extension, one, two) in [
        ("in one arm", &split, true, true),
        ("inside the header", &inside, true, true),
        ("in every build", &certain, true, false),
    ] {
        let t = workspace(TWO, &[extension]);
        for (table, named) in [
            ("12011201-0000-4000-8000-000000001201/table/50107", one),
            ("12011201-0000-4000-8000-000000001202/table/50207", two),
        ] {
            let ask = ["query", "touches", "--table", table, "--field", "Kind"];
            let r = alsem(
                &t.path().join("ws"),
                &[&ask[..], &["--format", "json"]].concat(),
            );
            // The parser loses the base of a header split inside (ENG-1211): no row, and `query` says so.
            let text = match what {
                "inside the header" => r["payload"]["absence"]["reasons"].to_string(),
                _ => r["payload"]["declaredReferences"]["rows"].to_string(),
            };
            if text.contains("src/e0.al") != named {
                wrong.push(format!("{what}, {table}: {named} expected: {r}"));
            }
        }
        let r = prove(&t, "E::Go", "writes-table:Done");
        if r["answer"] != "unknown" {
            wrong.push(format!("{what}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A page saves its record in the code of an extension: the page's own trigger runs, with the insert
/// open. Two's page has no trigger.
///
/// DISCRIMINATION: without the arm `Key::Routine` of `either_base` in `project.rs`, rows of two pages
/// answer `yes`.
#[test]
fn the_save_of_either_page_may_run_its_trigger() {
    let page = "namespace One;\npage 50109 \"S5\"\n{\n    SourceTable = 50107;\n    trigger \
                OnModifyRecord(): Boolean\n    var\n        X: Codeunit \"X5\";\n    begin\n        \
                X.Work();\n    end;\n}\n";
    let extension = |which: &str, code: &str| {
        header("pageextension", which, "S5")
            + &format!(
                "{{\n    \
             actions\n    {{\n        addlast(Processing)\n        {{\n            action(Go)\n            \
             {{\n                trigger OnAction()\n                var\n                    L: Record \
             One.\"Log\";\n               begin\n                    {code}\n                end;\n            \
             }}\n        }}\n    }}\n\n    [TryFunction]\n    local procedure TrySave()\n    begin\n        \
             Rec.Kind := 1;\n        CurrPage.SaveRecord();\n    end;\n}}\n"
            )
    };
    let two = format!("{TWO}page 50209 \"S5\"\n{{\n    SourceTable = \"T5\";\n}}\n");
    let mut wrong = Vec::new();
    for (question, code) in [
        (PENDING, "L.Insert(); Rec.Kind := 1; CurrPage.SaveRecord();"),
        // A change for certain, whatever the table is.
        (PENDING, "L.Insert(); Rec.Init(); CurrPage.SaveRecord();"),
        // A user is present in an action, not where a web service calls `TrySave`.
        ("callers-may-run-noninteractive", ""),
        ("callers-intercept-errors", "if TrySave() then;"),
    ] {
        for (dependency, base, right) in [
            (two.as_str(), "One", "unknown"),
            (two.as_str(), "Two", "unknown"),
            (two.as_str(), EITHER, "unknown"),
            (NONE, "One", "yes"),
        ] {
            // Whether a procedure's row has an unsaved change is not known, with one page too.
            if right != "unknown" && question != PENDING {
                continue;
            }
            let t = workspace(dependency, &[page, &extension(base, code)]);
            let roots = r#"{"version":1,"roots":[{"id":"a","kinds":["web-service-exposed"],"target":{"objectId":"12011201-0000-4000-8000-000000001201/PageExtension/50110","routineName":"TrySave"}}]}"#;
            std::fs::write(t.path().join("ws/roots.config.json"), roots).unwrap();
            let r = prove(&t, "X5::Work", question);
            if r["answer"] != right {
                wrong.push(format!("{question}, {base}'s: not {right}: {r}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The base may be another app's: then its app and the second object's are both dependencies.
#[test]
fn the_base_may_stand_in_another_app() {
    let app = r#"{"id":"12011201-0000-4000-8000-000000001203","name":"F1201","publisher":"t","version":"1.0.0.0","runtime":"15.0","target":"OnPrem","dependencies":[{"id":"12011201-0000-4000-8000-000000001201","name":"E1201","publisher":"t","version":"1.0.0.0"}]}"#;
    let code = "{\n    procedure Go()\n    begin\n        if Line then;\n    end;\n}\n";
    for (dependency, which, right) in [
        (TWO, "One", "unknown"),
        (TWO, EITHER, "unknown"),
        (NONE, "One", "yes"),
    ] {
        let extension = header("tableextension", which, "T5") + code;
        let t = workspace(dependency, &[]);
        let top = t.path().join("top");
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(top.join("app.json"), app).unwrap();
        let sources = r#"{"sources":["../ws","../dep"]}"#;
        std::fs::write(top.join("al-sem.dependencies.json"), sources).unwrap();
        std::fs::write(top.join("src/u.al"), extension).unwrap();
        let r = alsem(&top, &["prove", "E::Go", "writes-table:Done"]);
        let r = &r["payload"]["result"];
        assert_eq!(r["answer"], right, "{which}: {r}");
    }
}

/// An extension of a `T5` adds a field `Flag`. When that isn't `One."T5"`, the page's table by its
/// number, `if Flag then` runs the page's procedure. The extension's own app may see both tables, or
/// only its own.
///
/// DISCRIMINATION: without `mark_shared_bases` for the dependencies' extensions, the third answers
/// `no`.
#[test]
fn what_it_adds_may_stand_on_either_table() {
    let user = "namespace One;\npage 50311 \"Use\"\n{\n    SourceTable = 50107;\n    procedure \
                Flag(): Boolean\n    var\n        X: Codeunit \"X5\";\n    begin\n        X.Work();\n    \
                end;\n\n    procedure Go()\n    begin\n        if Flag then;\n    end;\n}\n";
    let field = "{\n    fields { field(50110; Flag; Boolean) { } }\n}\n";
    let mine = header("tableextension", "Two", "T5") + field;
    let either = header("tableextension", EITHER, "T5") + field;
    let theirs = format!("{TWO}tableextension 50210 \"DE\" extends \"T5\"\n{field}");
    let mut wrong = Vec::new();
    for (what, dependency, files, right) in [
        ("sees both", TWO, vec![user, mine.as_str()], "unknown"),
        ("of either", TWO, vec![user, either.as_str()], "unknown"),
        ("sees its own", theirs.as_str(), vec![user], "unknown"),
        ("no extension", TWO, vec![user], "yes"),
    ] {
        let r = prove(
            &workspace(dependency, &files),
            "Use::Go",
            "writes-table:Done",
        );
        if r["answer"] != right {
            wrong.push(format!("{what}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The extension's trigger runs for its base alone, or may run for either object: an insert, a run of
/// the report, and a save of the page by its own code. With an insert open, what the trigger calls may
/// have it pending.
///
/// DISCRIMINATION: with the trigger's own route for a shared name in `resolve_implicit_trigger`, in the
/// run of an object, or in `page_save.rs`, its rows of two objects answer `yes`; with no route, `no`.
#[test]
fn its_trigger_may_run_for_either() {
    // Not over `T5`: a user's insert on such a page would run Two's trigger with a write open.
    let two = format!(
        "{TWO}table 50208 \"T6\"\n{{\n    fields {{ field(1; No; Code[20]) {{ }} }}\n}}\n\
         page 50209 \"S5\"\n{{\n    SourceTable = \"T6\";\n}}\n"
    );
    let runs = |kind: &str, which: &str, base: &str, trigger: &str| {
        header(kind, which, base)
            + &format!(
                "{{\n    trigger {trigger}\n    \
             var\n        X: Codeunit One.\"X5\";\n   begin\n        X.Work();\n    end;\n}}\n"
            )
    };
    let use_ = |variables: &str, code: &str| {
        format!(
            "namespace Ext;\nusing One;\ncodeunit 50312 \"Use\"\n{{\n    procedure Go()\n    var\n        \
             L: Record \"Log\";\n        {variables}\n    begin\n        L.Insert();\n        {code}\n    \
             end;\n}}\n"
        )
    };
    // In an action: whether a procedure's row has an unsaved change is never known.
    let page = "namespace One;\npage 50109 \"S5\"\n{\n    SourceTable = 50107;\n    actions\n    {\n        \
                area(Processing)\n        {\n            action(Go)\n            {\n                trigger \
                OnAction()\n                var\n                    L: Record \"Log\";\n                begin\n                    \
                L.Insert();\n                    Rec.Kind := 1;\n                    CurrPage.SaveRecord();\n                \
                end;\n            }\n        }\n    }\n}\n";
    let mut wrong = Vec::new();
    for (what, user, asked, kind, base, trigger) in [
        (
            "an insert",
            // One's, by its number.
            use_("T: Record 50107;", "T.Insert(true);"),
            Some("Use::Go"),
            "tableextension",
            "T5",
            "OnAfterInsert()",
        ),
        (
            "a run",
            // Without a request page, so that it may run with a write open.
            use_("", "Report.Run(50107, false);"),
            Some("Use::Go"),
            "reportextension",
            "R5",
            "OnPreReport()",
        ),
        (
            "a save",
            page.to_string(),
            None,
            "pageextension",
            "S5",
            "OnModifyRecord(): Boolean",
        ),
    ] {
        for (dependency, extends, right) in [
            (two.as_str(), "One", "unknown"),
            (two.as_str(), "Two", "unknown"),
            (two.as_str(), EITHER, "unknown"),
            (NONE, "One", "yes"),
        ] {
            let extension = runs(kind, extends, base, trigger);
            let t = workspace(dependency, &[&user, &extension]);
            let mut answers = Vec::new();
            if let Some(asked) = asked {
                answers.push(prove(&t, asked, "writes-table:Done"));
            }
            answers.push(prove(&t, "X5::Work", PENDING));
            for r in answers {
                if r["answer"] != right {
                    wrong.push(format!("{what}, {extends}: not {right}: {r}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// How sure `alsem graph` is of each edge of the kind `via` from the object `from` to the object `to`.
fn edges(t: &tempfile::TempDir, via: &str, from: &str, to: &str) -> Vec<String> {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(["graph".as_ref(), t.path().join("ws").as_os_str()])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let rows: Vec<Value> = (text.lines())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let is = |id: &Value, name: &str| {
        (rows.iter())
            .any(|r| r["t"] == "node" && r["v"]["id"] == *id && r["v"]["objectName"] == name)
    };
    (rows.iter())
        .filter(|r| r["t"] == "edge" && r["v"]["via"] == via)
        .map(|r| &r["v"])
        .filter(|v| is(&v["caller"], from) && is(&v["callee"], to))
        .map(|v| v["confidence"].as_str().unwrap().to_string())
        .collect()
}

/// The extension brings a page into the run of its base: a part of its own, a hidden part that it
/// shows, or the lookup page of its table. That page's trigger runs for its base alone, or may run for
/// either; also when only one of the bases that the builds pick between has a name of two objects.
///
/// DISCRIMINATION: without `base_name_is_shared` in `resolver::parts_shown` or `source_lookup_pages`,
/// their rows of `EITHER` answer `yes` going down; without `site_either_base` in `project.rs`, the
/// graph has the parts as sure; without `lookup_page_unsure`, the lookup's says `no`.
#[test]
fn a_page_that_the_extension_shows_may_run_for_either() {
    let shown = "namespace One;\npage 50120 \"Shown\"\n{\n    trigger OnOpenPage()\n    var\n        X: \
                 Codeunit \"X5\";\n    begin\n        X.Work();\n    end;\n}\n";
    let host = |ns: &str, id: i32, part: &str| {
        format!(
            "namespace {ns};\npage {id} \"S7\"\n{{\n    layout {{ area(Content) {{ part(Sub; {part}) {{ \
             Visible = false; }} }} }}\n}}\n"
        )
    };
    let two = format!(
        "{TWO}{}",
        host("Two", 50220, "50207").replacen("namespace Two;\n", "", 1)
    );
    let use_ = |variables: &str, run: &str| {
        format!(
            "namespace Ext;\nusing One;\ncodeunit 50312 \"Use\"\n{{\n    procedure Go()\n    var\n        L: \
             Record \"Log\";\n        {variables}\n    begin\n        L.Insert();\n        {run}\n    \
             end;\n}}\n"
        )
    };
    let own_part = "{\n    layout { addlast(Content) { part(Mine; 50120) { } } }\n}\n";
    let shows = "{\n    layout { modify(Sub) { Visible = true; } }\n}\n";
    let lookup = "{\n    LookupPageId = 50120;\n}\n";
    let insert = "{\n    trigger OnAfterInsert()\n    var\n        X: Codeunit One.\"X5\";\n    begin\n        \
                  X.Work();\n    end;\n}\n";
    let split = "namespace Ext;\nusing Two;\n#if A\ntableextension 50110 \"E\" extends \"T5\"\n#else\n\
                 tableextension 50110 \"E\" extends One.\"Log\"\n#endif\n";
    let page = use_("", "Page.Run(50121);");
    let mut rows = Vec::new();
    for (what, user, kind, base, code) in [
        ("a part", page.clone(), "pageextension", "S7", own_part),
        ("a hidden part", page, "pageextension", "S7", shows),
        (
            "a lookup page",
            use_("T: Record 50107;", "Page.Run(0, T);"),
            "tableextension",
            "T5",
            lookup,
        ),
    ] {
        for (dependency, which, right) in [
            (NONE, "One", "yes"),
            (two.as_str(), "One", "unknown"),
            (two.as_str(), EITHER, "unknown"),
        ] {
            let extension = header(kind, which, base) + code;
            rows.push((what, dependency, which, user.clone(), extension, right));
        }
    }
    // One's `T5` has the trigger in no build.
    rows.push((
        "one of two bases",
        two.as_str(),
        "Two",
        use_("T: Record 50107;", "T.Insert(true);"),
        format!("{split}{insert}"),
        "unknown",
    ));
    let mut wrong = Vec::new();
    for (what, dependency, which, user, extension, right) in rows {
        let hosts = host("One", 50121, "50120");
        let t = workspace(dependency, &[shown, &hosts, &user, &extension]);
        // Going up, `prove` stops at a page's event; the call graph has the page.
        let edge = match what {
            "a lookup page" => Some(("run", "Use")),
            "one of two bases" => None,
            _ => Some(("part", "S7")),
        };
        for (asked, question) in [("Use::Go", "writes-table:Done"), ("X5::Work", PENDING)] {
            if edge.is_some() && question == PENDING {
                continue;
            }
            let r = prove(&t, asked, question);
            // An `unknown` names the extension.
            if r["answer"] != right || (right == "unknown" && !r.to_string().contains("may extend"))
            {
                wrong.push(format!("{what}, {which}, {asked}: not {right}: {r}"));
            }
        }
        if let Some((via, from)) = edge {
            let want: &[&str] = match (what, right) {
                // An override only may show it (ENG-869).
                ("a hidden part", "yes") => &["OverApprox"],
                (_, "yes") => &["Resolved"],
                (_, "unknown") => &["Open"],
                _ => &[],
            };
            let got = edges(&t, via, from, "Shown");
            if got != want {
                wrong.push(format!(
                    "{what}, {which}: the graph has {got:?}, not {want:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A run of a page shows its fields, and a field's caption may run code. Two pages have the name, and
/// either may be the one whose table has such a field.
///
/// DISCRIMINATION: with the last object of a name only in `combined_graph::expression_run_gaps`, one of
/// the two answers `no`.
#[test]
fn a_run_of_either_page_may_run_a_field_expression() {
    // `caption`: the page's own table has an expression that commits.
    let objects = |ns: &str, id: i32, caption: bool| {
        let class = if caption {
            "CaptionClass = Calc();"
        } else {
            ""
        };
        format!(
            "namespace {ns};\ntable {id} \"{ns} T\"\n{{\n    fields {{ field(1; No; Code[20]) {{ {class} }} \
             }}\n\n    procedure Calc(): Text\n    begin\n        Commit();\n    end;\n}}\npage {id} \
             \"S6\"\n{{\n    SourceTable = \"{ns} T\";\n    layout {{ area(Content) {{ field(No; Rec.No) {{ \
             }} }} }}\n}}\n"
        )
    };
    let mut wrong = Vec::new();
    for (page, one, two, right) in [
        (50130, true, false, "unknown"),
        (50230, false, true, "unknown"),
        (50130, false, false, "no"),
    ] {
        let user = format!(
            "namespace Ext;\ncodeunit 50312 \"Use\"\n{{\n    procedure Go()\n    begin\n        \
             Page.Run({page});\n    end;\n}}\n"
        );
        let t = workspace(
            &objects("Two", 50230, two),
            &[&objects("One", 50130, one), &user],
        );
        let r = prove(&t, "Use::Go", "may-commit");
        if r["answer"] != right {
            wrong.push(format!("{page}, {one}, {two}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// With two objects of the name, the extension's own record is not surely One's table, and its trigger
/// is not surely run by One's table.
///
/// DISCRIMINATION: with `TableScope::rivals` giving `None`, the page's write answers `yes`; without
/// `shared` in `table_events.rs`, the trigger is listed as One's.
#[test]
fn the_record_of_either_table_is_not_known() {
    const ONES: &str = "12011201-0000-4000-8000-000000001201/table/50107";
    let mut wrong = Vec::new();
    for (dependency, writes, triggers) in [(NONE, "yes", 1), (TWO, "unknown", 0)] {
        let which = "One";
        let table = header("tableextension", which, "T5")
            + "{\n    trigger OnAfterInsert()\n    begin\n    end;\n\n    procedure Go()\n    begin\n        \
               Rec.Modify();\n    end;\n}\n";
        let page = header("pageextension", which, "P5")
            + "{\n    procedure Go()\n    begin\n        Rec.Modify();\n    end;\n}\n";
        let asked = "writes-table:50107";
        let r = prove(&workspace(dependency, &[&page]), "E::Go", asked);
        if r["answer"] != writes {
            wrong.push(format!("{writes} expected: {r}"));
        }
        // A table's `Rec` may be temporary, so no `yes` with one table either.
        let t = workspace(dependency, &[&table]);
        let r = prove(&t, "E::Go", asked);
        if r["answer"] != "unknown" {
            wrong.push(format!("the table's: {r}"));
        }
        let ask = ["events", "table", "--table", ONES, "--format", "json"];
        let r = alsem(&t.path().join("ws"), &ask);
        let insert = &r["tables"][0]["operations"]["insert"];
        if insert["triggers"].as_array().map(Vec::len) != Some(triggers)
            || (triggers == 0) != names_both(&insert["mayMatch"])
        {
            wrong.push(format!("{triggers} triggers expected: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// An extension known from its symbols only, of one of two tables of a name: its triggers are not
/// seen, so neither table's list is whole.
///
/// DISCRIMINATION: with `base_of` for `bases_of` in `table_events.rs`, both say that every trigger is
/// seen.
#[test]
fn a_symbol_only_extension_of_either_table_may_have_triggers_for_both() {
    let id = |n: i32| format!("12011201-0000-4000-8000-00000000120{n}");
    let t = workspace(TWO, &[]);
    let ws = t.path().join("ws");
    let entry = |n: i32| {
        format!(
            r#"{{"id":"{}","name":"P{n}","publisher":"probe","version":"1.0.0.0"}},"#,
            id(n)
        )
    };
    let manifest = std::fs::read_to_string(ws.join("app.json")).unwrap();
    let start = r#""dependencies":["#;
    let more = format!("{start}{}{}", entry(3), entry(4));
    std::fs::write(ws.join("app.json"), manifest.replace(start, &more)).unwrap();
    std::fs::write(ws.join("src/one.al"), "namespace Own;\n").unwrap();
    // One's table in a package with source; the extension in one without, which sees both tables.
    let one =
        "namespace One;\ntable 50307 \"T5\"\n{\n    fields { field(1; No; Code[20]) { } }\n}\n";
    let depends = format!(
        r#"<Dependencies><Dependency Id="{}" Name="D1201" Publisher="t" MinVersion="1.0.0.0" /><Dependency Id="{}" Name="P3" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#,
        id(2),
        id(3)
    );
    let extension = r#""TableExtensions":[{"Id":50310,"Name":"SE","TargetObject":"T5"}],"#;
    let source = [("src/one.al", one)];
    for (n, objects, source, more) in [
        (3, "", &source[..], ""),
        (4, extension, &[][..], depends.as_str()),
    ] {
        crate::symbol_app::write_source_app(
            &ws.join(format!(".alpackages/probe_P{n}_1.0.0.0.app")),
            &id(n),
            &format!("P{n}"),
            "1.0.0.0",
            &format!(
                r#"{{"RuntimeVersion":"15.0",{objects}"AppId":"{}","Name":"P{n}","Publisher":"probe","Version":"1.0.0.0"}}"#,
                id(n)
            ),
            source,
            more,
        );
    }
    let ask = ["events", "table", "--table", "50307", "--table", "50207"];
    let r = alsem(&ws, &[&ask[..], &["--format", "json"]].concat());
    let tables = r["tables"].as_array().unwrap();
    assert_eq!(tables.len(), 2, "{r}");
    let unseen = |t: &Value| t["operations"]["insert"]["triggersUnseen"] == true;
    assert!(tables.iter().all(unseen), "{r}");
}

/// Each operation that may run an extension's trigger, on a table or page named by its number, so that
/// only the extension's base is in doubt.
///
/// DISCRIMINATION: without `base_name_is_shared` in `full::table_code_not_loaded`, each row of a table
/// answers `no` for `EITHER`; without `has_trigger` there, the extension without a trigger `unknown`.
#[test]
fn every_operation_may_run_the_trigger_of_either() {
    let work = "var X: Codeunit One.\"X5\"; begin X.Work(); end;";
    let on = |trigger: &str| format!("trigger {trigger}() {work}");
    let field = format!("fields {{ modify(Kind) {{ {} }} }}", on("OnAfterValidate"));
    let table = "tableextension";
    let mut wrong = Vec::new();
    for (code, kind, body, runs) in [
        ("T.Insert(true);", table, on("OnBeforeInsert"), true),
        ("T.Insert();", table, on("OnBeforeInsert"), false),
        (
            "T.Insert(true);",
            table,
            "fields { field(50110; Flag; Boolean) { } }".to_string(),
            false,
        ),
        ("T.Modify(true);", table, on("OnAfterModify"), true),
        (
            "T.ModifyAll(Kind, 1, true);",
            table,
            on("OnAfterModify"),
            true,
        ),
        ("T.Delete(true);", table, on("OnAfterDelete"), true),
        ("T.DeleteAll(true);", table, on("OnBeforeDelete"), true),
        ("T.Rename('B');", table, on("OnAfterRename"), true),
        ("T.Validate(Kind, 1);", table, field.clone(), true),
        ("New().Insert(true);", table, on("OnAfterInsert"), true),
        (
            "R.Open(50107); R.Insert(true);",
            table,
            on("OnAfterInsert"),
            true,
        ),
        (
            "R.Open(50107); F := R.Field(2); F.Validate(1);",
            table,
            field,
            true,
        ),
        ("Page.Run(50107);", "pageextension", on("OnOpenPage"), true),
        (
            "Report.Run(50107);",
            "reportextension",
            on("OnPreReport"),
            true,
        ),
    ] {
        let user = format!(
            "namespace Ext;\nusing One;\ncodeunit 50312 \"Use\"\n{{\n    procedure Go()\n    var\n        \
             T: Record 50107;\n        R: RecordRef;\n        F: FieldRef;\n    begin\n        {code}\n    \
             end;\n\n    local procedure New() T: Record 50107\n    begin\n    end;\n}}\n"
        );
        let base = match kind {
            "pageextension" => "P5",
            "reportextension" => "R5",
            _ => "T5",
        };
        for (dependency, which, right) in [
            (NONE, "One", if runs { "yes" } else { "no" }),
            (TWO, "Two", if runs { "unknown" } else { "no" }),
            (TWO, EITHER, if runs { "unknown" } else { "no" }),
        ] {
            let extension = header(kind, which, base) + &format!("{{ {body} }}\n");
            let r = prove(
                &workspace(dependency, &[&user, &extension]),
                "Use::Go",
                "writes-table:Done",
            );
            if r["answer"] != right {
                wrong.push(format!("{code} {which}: not {right}: {r}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

const FOUNDATION: &str = r#""id":"f3552374-a1f2-4356-848e-196002525837","name":"Business Foundation","publisher":"Microsoft","version":"27.0.0.0""#;
const BASE: &str = r#""id":"437dbf0e-84ff-417a-965d-ed2bb9650972","name":"Base Application","publisher":"Microsoft","version":"27.0.0.0""#;
/// What a table says that moved to [`FOUNDATION`].
const MOVED: &str = "ObsoleteState = Moved;\n    MovedTo = 'f3552374-a1f2-4356-848e-196002525837';";

/// An app with `code` that declares `sees`, and the source of Business Foundation and Base Application.
fn beside_microsofts_apps(
    sees: &str,
    in_foundation: &str,
    in_base: &str,
    code: &str,
) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let app = format!(
        r#"{{"id":"12011201-0000-4000-8000-000000001204","name":"G1201","publisher":"t","version":"1.0.0.0","runtime":"15.0",{sees}}}"#
    );
    for (at, text) in [
        ("bf/app.json", &*format!("{{{FOUNDATION}}}")),
        ("bf/s.al", in_foundation),
        (
            "base/app.json",
            &*format!(r#"{{{BASE},"dependencies":[{{{FOUNDATION}}}]}}"#),
        ),
        ("base/s.al", in_base),
        ("ws/app.json", &*app),
        (
            "ws/al-sem.dependencies.json",
            r#"{"sources":["../bf","../base"]}"#,
        ),
        ("ws/e.al", code),
    ] {
        let at = t.path().join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
    t
}

/// ENG-1285: what an app's own extension of a moved table does stays certain, with the old table written
/// as Microsoft does: the same answers as without it.
///
/// DISCRIMINATION: without `with_the_file` in `surely_live`, five of the nine answers are `unknown`.
#[test]
fn an_own_extension_of_a_moved_table_is_answered_as_with_one_table() {
    const LIVE: &str = "namespace Microsoft.Foundation.NoSeries;\ntable 308 \"No. Series\"\n{\n    fields { \
                        field(1; Code; Code[20]) { } }\n    keys { key(PK; Code) { } }\n}\n";
    const CODE: &str = r#"namespace Ext;
using Microsoft.Foundation.NoSeries;
tableextension 50405 "Series Ext" extends "No. Series"
{
    fields
    {
        field(50405; Approved; Boolean)
        {
            trigger OnValidate()
            var
                S: Record "Series Log";
            begin
                S.Insert();
            end;
        }
    }

    procedure Approve()
    begin
        Rec.Approved := true;
        Rec.Modify();
    end;
}
table 50406 "Series Log"
{
    fields { field(1; Entry; Integer) { AutoIncrement = true; } }
}
codeunit 50407 "Approval"
{
    procedure Assigns()
    var
        N: Record "No. Series";
    begin
        N.Get('A');
        N.Approved := true;
        N.Modify();
    end;

    procedure Validates()
    var
        N: Record "No. Series";
    begin
        N.Get('A');
        N.Validate(Approved, true);
        N.Modify();
    end;

    procedure CallsOwn()
    var
        N: Record "No. Series";
    begin
        N.Get('A');
        N.Approve();
    end;
}
"#;
    let old = format!(
        "#if not CLEANSCHEMA27\n{}#endif\n",
        LIVE.replacen('{', &format!("{{\n    {MOVED}"), 1)
    );
    let mut wrong = Vec::new();
    for (what, in_base) in [("one table", ""), ("moved", &*old)] {
        let t = beside_microsofts_apps(r#""application":"27.0.0.0""#, LIVE, in_base, CODE);
        for (routine, log) in [("Assigns", "no"), ("Validates", "yes"), ("CallsOwn", "no")] {
            for (question, right) in [
                ("writes-table:No. Series", "yes"),
                ("writes-table:Series Log", log),
                ("may-commit", "no"),
            ] {
                let r = prove(&t, &format!("Approval::{routine}"), question);
                if r["answer"] != right {
                    wrong.push(format!("{what}, {routine}, {question}: not {right}: {r}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Base App still has a table that moved to Business Foundation, with the state `Moved`: an extension
/// extends the live one, and an insert runs its trigger. `application` alone declares both apps. It is not
/// known when the live one is only passed on, or internal, or when the two may not be the same table.
///
/// DISCRIMINATION: without `surely_live`, the first row answers `unknown`; without its check of the direct
/// dependencies, of `Access`, of the namespace or of the builds, one of the others answers `yes`.
#[test]
fn a_table_that_moved_to_another_app_is_the_live_one() {
    const LIVE: &str =
        "namespace Moved;\ntable 50401 \"Series\"\n{\n    fields { field(1; K; Integer) { } }\n}\n";
    let live = |property: &str| LIVE.replacen('{', &format!("{{\n    {property}"), 1);
    let gone = live(MOVED);
    let in_one_build = live(&format!("\n#if A\n    {MOVED}\n#endif\n"));
    let elsewhere = gone.replace("namespace Moved", "namespace Another");
    let internal = live("Access = Internal;");
    let wrapped = |table: &str| format!("#if not CLEANSCHEMA27\n{table}#endif\n");
    let extension = "namespace Ext;\nusing Moved;\ntableextension 50402 \"SE\" extends \"Series\"\n{\n    \
                     trigger OnAfterInsert()\n    var\n        D: Record \"Mark\";\n    begin\n        \
                     D.Insert();\n    end;\n}\ntable 50403 \"Mark\"\n{\n    fields { field(1; K; Integer) \
                     { } }\n}\ncodeunit 50404 \"Use\"\n{\n    procedure Go()\n    var\n        S: Record \
                     Moved.\"Series\";\n    begin\n        S.Insert(true);\n    end;\n}\n";
    let application = r#""application":"27.0.0.0""#.to_string();
    let base_only = format!(r#""dependencies":[{{{BASE}}}]"#);
    let mut wrong = Vec::new();
    for (what, sees, in_foundation, in_base, right) in [
        ("declared", &application, LIVE, &gone, "yes"),
        ("passed on", &base_only, LIVE, &gone, "unknown"),
        (
            "internal",
            &application,
            internal.as_str(),
            &gone,
            "unknown",
        ),
        (
            "another namespace",
            &application,
            LIVE,
            &elsewhere,
            "unknown",
        ),
        // ENG-1285: as Microsoft writes the old table.
        (
            "in a file that one `#if` holds",
            &application,
            LIVE,
            &wrapped(&gone),
            "yes",
        ),
        (
            "another namespace, in such a file",
            &application,
            LIVE,
            &wrapped(&elsewhere),
            "unknown",
        ),
        (
            "moved in one build",
            &application,
            LIVE,
            &in_one_build,
            "unknown",
        ),
    ] {
        let t = beside_microsofts_apps(sees, in_foundation, in_base, extension);
        let r = prove(&t, "Use::Go", "writes-table:Mark");
        if r["answer"] != right {
            wrong.push(format!("{what}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A guard on a field number doesn't rule a table out when an extension may add that field to it.
///
/// DISCRIMINATION: without `maybe_fields` in `l5/field_guard.rs`, the row of two tables answers `no`.
#[test]
fn a_guard_on_a_field_that_the_extension_may_add_rules_nothing_out() {
    let extension =
        |member: &str| header("tableextension", "One", "T5") + &format!("{{ {member} }}\n");
    let user = "namespace One;\ncodeunit 50312 \"Use\"\n{\n    procedure Go()\n    var\n        T: Record \
                50107;\n        R: RecordRef;\n    begin\n        R.GetTable(T);\n        Mark(R);\n    \
                end;\n\n    local procedure Mark(var R: RecordRef)\n    begin\n        if not \
                R.FieldExist(50110) then\n            exit;\n        R.Modify();\n    end;\n}\n";
    let mut wrong = Vec::new();
    for (dependency, member, right) in [
        (NONE, "fields { field(50111; Flag; Boolean) { } }", "no"),
        (NONE, "fields { field(50110; Flag; Boolean) { } }", "yes"),
        (TWO, "fields { field(50110; Flag; Boolean) { } }", "unknown"),
    ] {
        let t = workspace(dependency, &[user, &extension(member)]);
        let r = prove(&t, "Use::Go", "writes-table:50107");
        if r["answer"] != right {
            wrong.push(format!("{member}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The object of the base's name may have another name in another build, by an `#if` in its header or by
/// a whole copy: then the extension may extend something else there.
///
/// DISCRIMINATION: without the check of `other_names` in `mark_shared_bases`, the first row answers
/// `yes`; without `other_names` in `dedup_objects`, the second.
#[test]
fn an_object_with_two_names_is_not_surely_the_base() {
    let table = |name: &str| format!("table 50401 \"{name}\"");
    let members = "{\n    fields { field(1; K; Integer) { AutoIncrement = true; } }\n}\n";
    let header = format!(
        "namespace One;\n#if A\n{}\n#else\n{}\n#endif\n{members}",
        table("New"),
        table("Old")
    );
    let copies = format!(
        "namespace One;\n#if A\n{}\n{members}#else\n{}\n{members}#endif\n",
        table("New"),
        table("Old")
    );
    let one = format!("namespace One;\n{}\n{members}", table("New"));
    let extension = "namespace One;\ntableextension 50402 \"NE\" extends \"New\"\n{\n    trigger \
                     OnAfterInsert()\n    var\n        X: Codeunit \"X5\";\n    begin\n        X.Work();\n    \
                     end;\n}\ncodeunit 50404 \"Use\"\n{\n    procedure Go()\n    var\n        T: Record \
                     50401;\n    begin\n        T.Insert(true);\n    end;\n}\n";
    let mut wrong = Vec::new();
    for (what, table, base, right) in [
        ("a split header", &header, "New", "unknown"),
        ("two copies", &copies, "New", "unknown"),
        ("a split header", &header, "Old", "unknown"),
        ("two copies", &copies, "Old", "unknown"),
        ("one name", &one, "New", "yes"),
    ] {
        let extension = extension.replace("\"New\"", &format!("\"{base}\""));
        let r = prove(
            &workspace(NONE, &[table, &extension]),
            "Use::Go",
            "writes-table:Done",
        );
        if r["answer"] != right {
            wrong.push(format!("{what}, {base}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A codeunit writes and runs the report by its number: the row trigger of a data item that the
/// extension adds may run with that write open.
///
/// DISCRIMINATION: with the extension's triggers as sure ones in `dispatch_entry_trigger`'s routes
/// (`resolver.rs`), the row of two reports fails.
#[test]
fn a_row_trigger_that_either_report_may_run_may_see_the_write() {
    let user = "namespace One;\ncodeunit 50312 \"Use\"\n{\n    procedure Go()\n    var\n        L: Record \
                \"Log\";\n    begin\n        L.Insert();\n        Report.Run(50109);\n    end;\n}\n";
    let rows = "{\n    dataset\n    {\n        \
                addlast(First)\n        {\n            dataitem(Extra; Integer)\n            {\n                \
                trigger OnAfterGetRecord()\n                var\n                    X: Codeunit \
                One.\"X5\";\n                begin\n                    X.Work();\n                end;\n            \
                }\n        }\n    }\n}\n";
    let report = |ns: &str, id: u32| {
        format!(
            "namespace {ns};\nreport {id} \"G5\"\n{{\n    dataset {{ dataitem(First; Integer) {{ }} }}\n}}\n"
        )
    };
    let one = report("One", 50109);
    let two = report("Two", 50209);
    let mut wrong = Vec::new();
    for (dependency, right) in [(NONE, "yes"), (two.as_str(), "unknown")] {
        let extension = header("reportextension", "One", "G5") + rows;
        let t = workspace(dependency, &[&one, user, &extension]);
        let r = prove(&t, "Use::Go", "writes-table:Done");
        if r["answer"] != right {
            wrong.push(format!("the write below: not {right}: {r}"));
        }
        // A report's rows may follow a write of its own, so no `yes` with one report either.
        let r = prove(&t, "X5::Work", PENDING);
        if r["answer"] == "no" {
            wrong.push(format!("the open write: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The row trigger of a data item that the extension adds writes, and that write may be open in code that
/// runs later: a call after the report's run (BC 28.4: a report commits nothing at its end), and a row
/// trigger of a report that no code runs. There al-sem doesn't follow the rows, so one report is
/// `unknown` too, unless the extension adds nothing.
///
/// DISCRIMINATION: without `unseen` for such an extension in `row_code` of `project.rs`, the trigger's row
/// of two reports answers `no`; without `shared_bases_blocker` in `answer_once` (`callers_context.rs`), no
/// `unknown` names the extension.
#[test]
fn a_write_in_a_row_trigger_that_either_report_may_run_may_be_open() {
    let calm = "namespace One;\ncodeunit 50313 \"Calm\"\n{\n    procedure Look()\n    begin\n    end;\n}\n";
    let user = "codeunit 50312 \"Use\"\n{\n    procedure Go()\n    var\n        X: Codeunit \"Calm\";\n    \
                begin\n        Report.Run(50109);\n        X.Look();\n    end;\n}\n";
    let writes = "{\n    dataset\n    {\n        addlast(First)\n        {\n            dataitem(Extra; \
                  Integer)\n            {\n                trigger OnAfterGetRecord()\n                \
                  var\n                    L: Record One.\"Log\";\n                begin\n                    \
                  L.Insert();\n                end;\n            }\n        }\n    }\n}\n";
    let report = |ns: &str, id: u32, trigger: &str| {
        format!(
            "namespace {ns};\nreport {id} \"G5\"\n{{\n    dataset\n    {{\n        dataitem(First; \
             Integer)\n        {{\n{trigger}        }}\n    }}\n}}\n"
        )
    };
    let trigger = "            trigger OnAfterGetRecord()\n            var\n                X: Codeunit \
                   \"Calm\";\n            begin\n                X.Look();\n            end;\n";
    let two = report("Two", 50209, "");
    let mut wrong = Vec::new();
    for (what, own, user, added, right) in [
        ("a call after the run", "", user, writes, "yes"),
        ("a trigger of the report", trigger, "", writes, "unknown"),
        ("nothing added", trigger, "", "{\n}\n", "no"),
    ] {
        let extension = header("reportextension", "One", "G5") + added;
        let own = report("One", 50109, own);
        let calm = format!("{calm}{user}");
        for (dependency, right) in [(NONE, right), (two.as_str(), "unknown")] {
            let t = workspace(dependency, &[&own, &calm, &extension]);
            let r = prove(&t, "Calm::Look", PENDING);
            // With two reports the `unknown` names the extension.
            let named = r.to_string().contains("may extend");
            if r["answer"] != right || named != (dependency != NONE) {
                wrong.push(format!("{what}: not {right}: {r}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// `C.RecordId` is the record's own ID, so `RR` holds a `Crate` and `Guarded` leaves, unless the table has
/// a field of that name, which may hold the ID of any record. The table is given by its number, so the
/// record itself is known with two tables of the name too.
///
/// DISCRIMINATION: without the fields of an extension that is merged into no table in `own_id_tables`
/// (`recref_flow.rs`), the row of two tables answers `no`.
#[test]
fn a_field_that_the_extension_may_add_hides_the_record_id() {
    let one = "namespace One;\ntable 50410 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { \
               key(PK; K) { } }\n}\ncodeunit 50312 \"Use\"\n{\n    procedure Go()\n    var\n        C: Record \
               50410;\n        RR: RecordRef;\n        Id: RecordId;\n    begin\n        \
               RR.GetTable(C);\n        C.FindFirst();\n        Id := C.RecordId;\n        RR.Get(Id);\n        \
               Guarded(RR);\n    end;\n\n    local procedure Guarded(var R: RecordRef)\n    var\n        L: \
               Record \"Done\";\n    begin\n        if R.Number <> Database::\"Log\" then\n            \
               exit;\n        L.Insert();\n    end;\n}\n";
    let two =
        "namespace Two;\ntable 50411 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n}\n";
    let field = "{\n    fields { field(50110; RecordId; RecordId) { } }\n}\n";
    let mut wrong = Vec::new();
    for (what, dependency, added, right) in [
        ("no field", NONE, "{\n}\n", "no"),
        ("a field", NONE, field, "unknown"),
        ("a field of either", two, field, "unknown"),
        ("two tables, no field", two, "{\n}\n", "no"),
    ] {
        let extension = header("tableextension", "One", "Crate") + added;
        let t = workspace(dependency, &[one, &extension]);
        let r = prove(&t, "Use::Go", "writes-table:Done");
        if r["answer"] != right {
            wrong.push(format!("{what}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Two enums `K`, and an extension's value that has the implementation its enum says by default: One's
/// writes `Done`, Two's `Seen`. Which enum `K` names in code al-sem doesn't read yet (ENG-158), so
/// neither implementation may be ruled out.
///
/// DISCRIMINATION: without the check for a second enum in `EnumImpls::implementers`, one of the two
/// gets the other enum's default, and its own table a wrong `no`.
#[test]
fn a_value_of_either_enum_rules_no_implementation_out() {
    let enum_ = |ns: &str, id: i32, default: &str| {
        format!(
            "namespace {ns};\nusing Two;\nenum {id} \"K\" implements \"I\"\n{{\n    Extensible = true;\n    \
             DefaultImplementation = \"I\" = \"{default}\";\n    value(0; Plain) {{ }}\n}}\n"
        )
    };
    let one = enum_("One", 50120, "Loud")
        + "codeunit 50121 \"Loud\" implements \"I\"\n{\n    procedure Act()\n    var\n        X: Codeunit \
           \"X5\";\n    begin\n        X.Work();\n    end;\n}\n";
    let shared = "interface \"I\"\n{\n    procedure Act();\n}\ncodeunit 50221 \"Calm\" implements \"I\"\n{\n    \
                  procedure Act()\n    var\n        S: Record \"Seen\";\n    begin\n        S.Insert();\n    \
                  end;\n}\ntable 50222 \"Seen\"\n{\n    fields { field(1; K; Integer) { AutoIncrement = \
                  true; } }\n}\n";
    let user = |ns: &str| {
        format!(
            "namespace Ext;\nusing {ns};\nenumextension 50122 \"KE\" extends \"K\"\n{{\n    value(10; Extra) \
             {{ }}\n}}\ncodeunit 50123 \"Use\"\n{{\n    procedure Go()\n    begin\n        \
             Pick(\"K\"::Extra);\n    end;\n\n    local procedure Pick(V: Enum \"K\")\n    var\n        S: \
             Interface Two.\"I\";\n    begin\n        S := V;\n        S.Act();\n   end;\n}}\n"
        )
    };
    let two = format!("namespace Two;\n{shared}");
    let both = enum_("Two", 50220, "Calm").replace("using Two;\n", "") + shared;
    let mut wrong = Vec::new();
    for (dependency, ns, done, seen) in [
        (&both, "One", "yes", "yes"),
        (&both, "Two", "yes", "yes"),
        (&two, "One", "yes", "no"),
    ] {
        let t = workspace(dependency, &[&one, &user(ns)]);
        for (table, right) in [("Done", done), ("Seen", seen)] {
            let r = prove(&t, "Use::Go", &format!("writes-table:{table}"));
            if r["answer"] != right {
                wrong.push(format!("{ns}, {table}: not {right}: {r}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Code over `One."T5"`, named by its number, calls its own object's `Flag`. An extension of that table
/// adds a `Flag` that wins over the own one; one that may be another table's leaves it open.
///
/// DISCRIMINATION: without `build::mark_shared_bases`, every row of two tables answers `no`.
#[test]
fn what_the_extension_adds_may_hide_a_name() {
    let own = "procedure Flag(): Boolean var X: Codeunit \"X5\"; begin X.Work(); end;";
    let source = "SourceTable = 50107;";
    let bare = "procedure Go() begin if Flag then; end;";
    let codes = [
        (
            "a page",
            "Q::Go",
            format!("page 50311 \"Q\" {{ {source} {own} {bare} }}"),
        ),
        (
            "a page, with parentheses",
            "Q::Go",
            format!(
                "page 50311 \"Q\" {{ {source} {own} procedure Go() begin if Flag() then; end; }}"
            ),
        ),
        (
            "a page extension",
            "F::Go",
            format!(
                "page 50311 \"B\" {{ {source} }}\npageextension 50314 \"F\" extends \"B\" {{ {own} {bare} }}"
            ),
        ),
        (
            "the procedure of the base page",
            "F::Go",
            format!(
                "page 50311 \"B\" {{ {source} {own} }}\npageextension 50314 \"F\" extends \"B\" {{ {bare} }}"
            ),
        ),
        (
            "a codeunit with TableNo",
            "C::OnRun",
            format!(
                "codeunit 50312 \"C\" {{ TableNo = 50107; trigger OnRun() begin if Flag then; end; {own} }}"
            ),
        ),
        (
            "with",
            "C::Go",
            format!(
                "codeunit 50312 \"C\" {{ procedure Go() var T: Record 50107; begin with T do if Flag then; end; {own} }}"
            ),
        ),
    ];
    let mut wrong = Vec::new();
    for (added, member) in [
        ("a procedure", "procedure Flag(): Boolean begin end;"),
        ("a field", "fields { field(50110; Flag; Boolean) { } }"),
    ] {
        for (place, asked, code) in &codes {
            // A field has no parentheses: `Flag()` is the procedure in either case.
            if added == "a field" && place.contains("parentheses") {
                continue;
            }
            for (base, dependency, right) in [
                ("Two", TWO, "unknown"),
                ("One", TWO, "unknown"),
                (EITHER, TWO, "unknown"),
                ("One", NONE, "no"),
            ] {
                let code = format!("namespace One;\n{code}\n");
                let extension = header("tableextension", base, "T5") + &format!("{{ {member} }}\n");
                let t = workspace(dependency, &[&code, &extension]);
                let r = prove(&t, asked, "writes-table:Done");
                if r["answer"] != right {
                    wrong.push(format!("{place}, {base}'s gets {added}: not {right}: {r}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// `"Mode"::Fast` on a page means the field `Mode` of its record before the enum of that name (alc
/// 18.0.41). Whether the table has such a field is not known when the extension may be the other
/// table's. The option `Pace::Slow` is 1, which is `Fast` of the enum `Pace`.
///
/// DISCRIMINATION: with `FieldOf::Possible` read as `No` in `literal_values.rs`, the rows of two tables with
/// `"Pace"::Slow` answer `no`.
#[test]
fn a_field_that_the_extension_may_add_hides_an_enum() {
    let mode = "{\n    fields { field(50110; Mode; Enum \"Pace\") { } }\n}\n";
    let pace = "{\n    fields { field(50110; Pace; Option) { OptionMembers = Fast,Slow; } }\n}\n";
    let mut wrong = Vec::new();
    for (dependency, which, field, value, right) in [
        (NONE, "One", mode, "\"Mode\"::Fast", "yes"),
        (NONE, "One", mode, "\"Mode\"::Slow", "no"),
        (TWO, "One", mode, "\"Mode\"::Fast", "yes"),
        (TWO, EITHER, mode, "\"Mode\"::Fast", "yes"),
        (NONE, "One", pace, "\"Pace\"::Slow", "yes"),
        (TWO, "One", pace, "\"Pace\"::Slow", "yes"),
        (TWO, EITHER, pace, "\"Pace\"::Slow", "yes"),
    ] {
        let user = format!(
            "namespace One;\nenum 50320 \"Mode\"\n{{\n    value(0; Slow) {{ }}\n    value(1; Fast) {{ \
             }}\n}}\nenum 50321 \"Pace\"\n{{\n    value(0; Slow) {{ }}\n    value(1; Fast) {{ }}\n}}\n\
             codeunit 50322 \"Runner\"\n{{\n    procedure Act(P: Enum \"Pace\")\n    var\n        X: \
             Codeunit \"X5\";\n    begin\n        case P of\n            Enum::\"Pace\"::Fast:\n                \
             X.Work();\n        end;\n    end;\n}}\npage 50311 \"Use\"\n{{\n    SourceTable = 50107;\n\n    \
             procedure Go()\n    var\n        R: Codeunit \"Runner\";\n    begin\n        \
             R.Act({value});\n    end;\n}}\n"
        );
        let extension = header("tableextension", which, "T5") + field;
        let r = prove(
            &workspace(dependency, &[&user, &extension]),
            "Use::Go",
            "writes-table:Done",
        );
        if r["answer"] != right {
            wrong.push(format!("{which}, {value}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A read that only the extension causes: the data item it adds to a report that runs, a FlowField it
/// adds, calculated (also as a field whose number is not known) or filtered on, and a FlowField of the
/// table that it sets to be calculated on each read.
///
/// DISCRIMINATION: with the data item's table for a shared name in `dataset_effects`, the report of
/// `EITHER` answers `yes`; without the possible fields in `Tables::sel_reads` (`flow_fields.rs`) its own
/// FlowField does `no`, by name and by an unknown number; without `UNKNOWN_FIELD` in `shared_auto`, the
/// last one.
#[test]
fn what_the_extension_makes_the_platform_read_is_not_known() {
    let formula = "FieldClass = FlowField; CalcFormula = exist(\"Seen\");";
    let seen = "namespace Ext;\ntable 50320 \"Seen\"\n{\n    fields { field(1; K; Integer) { } }\n    \
                keys { key(PK; K) { } }\n}\n";
    let report = |id: &str| {
        format!("report {id} \"G5\"\n{{\n    dataset {{ dataitem(First; Integer) {{ }} }}\n}}\n")
    };
    let one = format!(
        "namespace One;\nusing Ext;\n{}table 50109 \"F5\"\n{{\n    fields {{ field(1; K; Integer) {{ }} \
         field(2; Sum; Boolean) {{ {formula} }} }}\n    keys {{ key(PK; K) {{ }} }}\n\n    procedure \
         Load()\n    begin\n        Rec.FindFirst();\n    end;\n}}\n",
        report("50109")
    );
    let two = format!(
        "{TWO}{}table 50209 \"F5\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ \
         key(PK; K) {{ }} }}\n}}\n",
        report("50209")
    );
    let user = |code: &str| {
        format!(
            "namespace Ext;\ncodeunit 50321 \"Use\"\n{{\n    procedure Go()\n    var\n        T: Record \
             50107;\n    begin\n        {code}\n    end;\n}}\n"
        )
    };
    let field = format!("{{\n    fields {{ field(50110; Z; Boolean) {{ {formula} }} }}\n}}\n");
    let by_number = "end;\n\n    procedure Other()\n    var\n        R: RecordRef;\n        F: FieldRef;\n        \
                     N: Integer;\n    begin\n        R.Open(50107);\n        F := R.Field(N);\n        F.CalcField();";
    let mut wrong = Vec::new();
    for (what, kind, base, added, code, asked) in [
        (
            "a data item",
            "reportextension",
            "G5",
            "{\n    dataset { addlast(First) { dataitem(I; \"Seen\") { } } }\n}\n",
            "Report.Run(50109);",
            "Use::Go",
        ),
        (
            "a FlowField, calculated",
            "tableextension",
            "T5",
            field.as_str(),
            "T.CalcFields(Z);",
            "Use::Go",
        ),
        (
            "a FlowField, filtered on",
            "tableextension",
            "T5",
            field.as_str(),
            "T.SetRange(Z, true);\n        T.FindFirst();",
            "Use::Go",
        ),
        (
            "a field by a number that is not known",
            "tableextension",
            "T5",
            field.as_str(),
            by_number,
            "Use::Other",
        ),
        (
            "a FlowField of the table, calculated on each read",
            "tableextension",
            "F5",
            "{\n    procedure Auto()\n    begin\n        Rec.SetAutoCalcFields(Sum);\n    end;\n}\n",
            "",
            "F5::Load",
        ),
    ] {
        for (dependency, which, right) in [
            // Which field an unknown number names is not known with one table either.
            (
                NONE,
                "One",
                if code == by_number { "unknown" } else { "yes" },
            ),
            (two.as_str(), "One", "unknown"),
            (two.as_str(), EITHER, "unknown"),
        ] {
            let extension = header(kind, which, base) + added;
            let t = workspace(dependency, &[seen, &one, &user(code), &extension]);
            let out = command(env!("CARGO_BIN_EXE_alsem"))
                .args(["query", "touches"])
                .arg(t.path().join("ws"))
                .args([
                    "--table",
                    "12011201-0000-4000-8000-000000001201/table/50320",
                ])
                .args(["--from", asked, "--direction", "down"])
                .env("RUST_LOG", "off")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            let answer = text.lines().find(|l| l.starts_with("answer:"));
            if !answer.is_some_and(|a| a.starts_with(&format!("answer: down: {right}"))) {
                wrong.push(format!("{what}, {which}: not {right}: {text}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Code of an extension calls a procedure on a variable of a table or page that it may extend. A
/// `protected` one takes the call only if it does extend it, else a public overload or the
/// platform's method does. So the call has no target at all. Asked down (what the call writes) and up
/// (whether `X5::Work` runs with a write open). With one object of the name the answers are firm.
///
/// DISCRIMINATION: with `Extends::NotKnown` read as `No` in `object_access_visible_from`, the rows of
/// two objects answer a firm `yes` for `Soft` and `no` upwards; read as `Yes`, a firm `yes` for `Done`.
/// Without its test in `select_overload`, `SetRecFilter()`, `Count()` and `Close()` are `yes` upwards.
#[test]
fn a_protected_procedure_of_a_possible_base_may_take_the_call() {
    let mut wrong = Vec::new();
    let number = "X: Integer";
    for (object, method, parameter, value) in [
        ("table", "Weigh", number, "(N)"),
        ("table", "SetRecFilter", "", "()"),
        ("table", "SetRecFilter", "", ""),
        ("table", "SetRecFilter", number, "(7)"),
        ("table", "Count", "", "()"),
        ("page", "Weigh", number, "(N)"),
        ("page", "Close", "", "()"),
    ] {
        let table = object == "table";
        let fields = if table {
            "    fields { field(1; K; Integer) { } }\n"
        } else {
            ""
        };
        let soft = if method == "Weigh" {
            "    procedure Weigh(X: Decimal)\n    var\n        S: Record \"Soft\";\n    begin\n        \
             S.Insert();\n    end;\n"
        } else {
            ""
        };
        let base = format!(
            "namespace One;\ntable 50409 \"Soft\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n}}\n\
             {object} 50410 \"Crate\"\n{{\n{fields}{soft}    protected procedure {method}({parameter})\n    \
             var\n        W: Codeunit \"X5\";\n    begin\n        W.Work();\n    end;\n}}\n"
        );
        let variable = if table { "Record" } else { "Page" };
        let extension = format!(
            "namespace One;\n{object}extension 50412 \"CE\" extends \"Crate\"\n{{\n    procedure Go()\n    \
             var\n        C: {variable} 50410;\n        L: Record \"Log\";\n        N: Integer;\n    begin\n        \
             L.Insert();\n        C.{method}{value};\n    end;\n}}\ncodeunit 50413 \"TE\"\n{{\n    Subtype = Test;\n    [Test]\n    \
             procedure Goes()\n    var\n        C: {variable} 50410;\n    begin\n        C.Go();\n    end;\n}}\n"
        );
        let other = format!("namespace Two;\n{object} 50411 \"Crate\"\n{{\n{fields}}}\n");
        for (dependency, two) in [(NONE, false), (other.as_str(), true)] {
            let t = workspace(dependency, &[&base, &extension]);
            for (routine, question, alone) in [
                ("CE::Go", "writes-table:Done", "yes"),
                ("CE::Go", "writes-table:Soft", "no"),
                ("X5::Work", PENDING, "yes"),
            ] {
                let right = if two { "unknown" } else { alone };
                let r = prove(&t, routine, question);
                if r["answer"] != right {
                    wrong.push(format!(
                        "{object} {method}{value}, two: {two}, {question}: not {right}: {r}"
                    ));
                }
            }
            // `tests` selects the test behind the call, or says that its selection isn't complete.
            let ws = t.path().join("ws");
            let v = alsem(&ws, &["tests", "--routine", "X5::Work", "--format", "json"]);
            let found =
                (v["runFirst"].as_array().unwrap().iter()).any(|r| r["procedure"] == "Goes");
            if !found && (!two || v["selectionComplete"] != false) {
                wrong.push(format!(
                    "{object} {method}{value}, two: {two}: `tests` lost the test: {v}"
                ));
            }
            let got = edges(&t, "call", "CE", "Crate");
            if two == got.iter().any(|c| c == "Resolved") {
                wrong.push(format!(
                    "{object} {method}{value}, two: {two}: the graph has {got:?}"
                ));
            }
            // `impact` keeps the caller, undecided or not.
            if method != "Weigh" {
                let asked = format!("{object} \"Crate\"::{method}");
                let v = alsem(&ws, &["impact", "--routine", &asked, "--format", "json"]);
                // An open call counts apart, not as a direct caller.
                let up = &v["roots"][0]["up"];
                let only_open = up["ancestors"]["onlyOpen"].as_u64().unwrap();
                let direct = up["callers"]["count"].as_u64().unwrap();
                let kept = if two {
                    direct == 0 && only_open > 0
                } else {
                    direct == 1
                };
                if !kept {
                    wrong.push(format!("{asked}{value}, two: {two}: impact: {v}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Code of an extension calls `Count()` on a table it may extend and hands the result on: a `Text` from
/// the table's `protected` procedure, an Integer from the platform, and so another `Take`. And it
/// calls a procedure of its own record that is named like a method of the platform.
///
/// DISCRIMINATION: without the test in `select_overload`, the first is a firm `yes`; without
/// `a_possible_own_table_declares` at a method call, the others `no` upwards.
#[test]
fn a_method_name_of_a_possible_base_may_be_the_platforms() {
    let mut wrong = Vec::new();
    for (procedure, call) in [
        ("protected procedure Count(): Text", "S.Take(C.Count());"),
        ("procedure SetRecFilter()", "Rec.SetRecFilter();"),
        ("protected procedure SetRecFilter()", "Rec.SetRecFilter();"),
        ("procedure SetRecFilter()", "SetRecFilter();"),
        ("procedure Count(): Integer", "if Rec.Count() = 0 then;"),
    ] {
        let work = if call.starts_with("S.") {
            ""
        } else {
            "        W.Work();\n"
        };
        let base = format!(
            "namespace One;\ntable 50410 \"Crate\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    \
             {procedure}\n    var\n        W: Codeunit \"X5\";\n    begin\n{work}    end;\n}}\n\
             codeunit 50414 \"Sorter\"\n{{\n    procedure Take(X: Text)\n    var\n        W: Codeunit \
             \"X5\";\n    begin\n        W.Work();\n    end;\n\n    procedure Take(X: Integer)\n    begin\n    \
             end;\n}}\n"
        );
        let extension = format!(
            "namespace One;\ntableextension 50412 \"CE\" extends \"Crate\"\n{{\n    procedure Go()\n    var\n        \
             C: Record 50410;\n        L: Record \"Log\";\n        S: Codeunit \"Sorter\";\n    begin\n        \
             L.Insert();\n        {call}\n    end;\n}}\n"
        );
        let other = "namespace Two;\ntable 50411 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n}\n";
        for (dependency, right) in [(NONE, "yes"), (other, "unknown")] {
            let t = workspace(dependency, &[&base, &extension]);
            for (routine, question) in [("CE::Go", "writes-table:Done"), ("X5::Work", PENDING)] {
                let r = prove(&t, routine, question);
                if r["answer"] != right {
                    wrong.push(format!("{procedure}, {call} {question}: not {right}: {r}"));
                }
            }
            // `impact` keeps the caller of the overload that may run, undecided or not.
            if call.starts_with("S.") {
                let asked = ["impact", "--routine", "Sorter::Take(Text)", "--format"];
                let ws = t.path().join("ws");
                let v = alsem(&ws, &[&asked[..], &["json"]].concat());
                let up = &v["roots"][0]["up"];
                let direct = up["callers"]["count"].as_u64().unwrap();
                let only_open = up["ancestors"]["onlyOpen"].as_u64().unwrap();
                if direct + only_open == 0 {
                    wrong.push(format!("{procedure}, {call}, {right}: impact: {v}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// An extension calls its own `Rename`, which may be the platform's: not decided, whichever table it
/// extends. `impact` still names that possible caller, and marks it.
#[test]
fn an_own_procedure_of_such_an_extension_keeps_its_possible_caller() {
    let extension = "namespace One;\ntableextension 50410 \"CE\" extends \"T5\"\n{\n    procedure Rename(Nr: \
                     Decimal)\n    var\n        W: Codeunit \"X5\";\n    begin\n        W.Work();\n    end;\n\n    \
                     procedure Go()\n    var\n        L: Record \"Log\";\n    begin\n        L.Insert();\n        \
                     Rename(0);\n    end;\n}\n";
    for dependency in [NONE, TWO] {
        let t = workspace(dependency, &[extension]);
        let ws = t.path().join("ws");
        let v = alsem(
            &ws,
            &["impact", "--routine", "CE::Rename", "--format", "json"],
        );
        let up = &v["roots"][0]["up"];
        assert_eq!(up["callers"]["count"], 1, "{up:#}");
        assert_eq!(up["callers"]["first"][0]["possible"], true, "{up:#}");
        let r = prove(&t, "X5::Work", PENDING);
        assert_eq!(r["answer"], "unknown", "{r}");
    }
}

/// `C.Insert` without parentheses reads the table's field of that name, whatever the extension
/// extends (alc 18.0.41): the platform's insert doesn't run. `unknown`, since no routine of an extension
/// whose base isn't known gets a `no`.
///
/// DISCRIMINATION: without the check of `ImplicitTrigger` at `unseen_call` in `full.rs`, all rows but
/// the first of each answer `yes`.
#[test]
fn a_field_named_like_an_operation_is_read() {
    let base = "namespace One;\ntable 50410 \"Crate\"\n{\n    fields\n    {\n        field(1; K; Integer) { \
                }\n        field(2; Insert; Boolean) { }\n    }\n}\n";
    let other =
        "namespace Two;\ntable 50411 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n}\n";
    let listens = "namespace One;\ncodeunit 50413 \"Listens\"\n{\n    [EventSubscriber(ObjectType::Table, 50410, \
                   'OnAfterInsertEvent', '', false, false)]\n    local procedure OnCrate()\n    var\n        X: \
                   Codeunit \"X5\";\n    begin\n        X.Work();\n    end;\n}\n";
    let mut wrong = Vec::new();
    for read in [
        "if C.Insert then;",
        "with C do\n            if Insert then;",
    ] {
        let crate_ = "tableextension 50412 \"CE\" extends \"Crate\"\n";
        let by_build = format!(
            "#if A\n{crate_}#else\n{}#endif\n",
            crate_.replace("Crate", "Log")
        );
        for (dependency, header, right) in [
            (NONE, crate_, "no"),
            (other, crate_, "unknown"),
            (NONE, &by_build, "unknown"),
        ] {
            let extension = format!(
                "namespace One;\n{header}{{\n    procedure Go()\n    var\n        C: Record 50410;\n    \
                 begin\n        {read}\n    end;\n}}\n"
            );
            let t = workspace(dependency, &[base, listens, &extension]);
            let r = prove(&t, "CE::Go", "writes-table:Done");
            if r["answer"] != right {
                wrong.push(format!("{read}, {header}: not {right}: {r}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The extension's `Rec` is as temporary as its page's: with two pages of the name, or one that has
/// another name in some build, that can't be told, so what gets `Rec` isn't sure to write the table. It
/// is no `no` either, as for all code of such an extension. That holds for stored pages too, where `yes`
/// was right. An extension of one page keeps its answer, also when that page's two copies differ.
///
/// DISCRIMINATION: without `unsure` in `resolve_routine_record_types` (`record_types.rs`), the four
/// rows of another page or name answer `yes`; with it for each page whose flag isn't known, the two
/// copies answer `unknown`.
#[test]
fn the_record_of_either_page_may_be_temporary() {
    let page = |header: &str, temporary: &str| {
        format!("{header}\n{{\n    SourceTable = \"Buf\";\n    {temporary}\n}}\n")
    };
    const TEMPORARY: &str = "SourceTableTemporary = true;";
    let card = "page 50421 \"Card\"";
    let one = page(card, TEMPORARY);
    let stored = page(card, "");
    let renamed = page(
        "#if A\npage 50421 \"Card\"\n#else\npage 50421 \"Card Old\"\n#endif",
        TEMPORARY,
    );
    let copies = format!("#if A\n{one}#else\n{stored}#endif\n");
    let other = "namespace Two;\npage 50422 \"Card\" { }\n";
    let mut wrong = Vec::new();
    for (what, page, dependency, far, right) in [
        ("one page", &one, NONE, NONE, "no"),
        ("one stored page", &stored, NONE, NONE, "yes"),
        ("another, seen", &one, other, NONE, "unknown"),
        ("another, not seen", &one, NONE, other, "unknown"),
        ("another name", &renamed, NONE, NONE, "unknown"),
        ("another, both stored", &stored, other, NONE, "unknown"),
        ("two copies", &copies, NONE, NONE, "yes"),
    ] {
        let source = format!(
            "namespace One;\ntable 50420 \"Buf\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n}}\n{page}codeunit \
             50423 \"Helper\"\n{{\n    procedure Save(var R: Record \"Buf\")\n    begin\n        R.Insert();\n    \
             end;\n}}\npageextension 50424 \"CE\" extends \"Card\"\n{{\n    procedure Go()\n    var\n        H: Codeunit \
             \"Helper\";\n    begin\n        H.Save(Rec);\n    end;\n}}\n"
        );
        let t = workspace(dependency, &[&source]);
        // An app that this one doesn't depend on.
        let write = |at: &str, text: &str| std::fs::write(t.path().join(at), text).unwrap();
        std::fs::create_dir_all(t.path().join("far/src")).unwrap();
        write(
            "far/app.json",
            r#"{"id":"12011201-0000-4000-8000-000000001203","name":"F1201","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}"#,
        );
        write("far/src/far.al", far);
        write(
            "ws/al-sem.dependencies.json",
            r#"{"sources":["../dep","../far"]}"#,
        );
        let r = prove(&t, "CE::Go", "writes-table:Buf");
        if r["answer"] != right {
            wrong.push(format!("{what}: not {right}: {r}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A run of either page may run the extension's own trigger: the call graph has it as an open edge, not
/// as one that is there.
#[test]
fn a_trigger_of_the_extension_may_run_for_either_page() {
    let page = |ns: &str, id: i32| format!("namespace {ns};\npage {id} \"S7\"\n{{\n}}\n");
    let two = page("Two", 50220);
    let extension = header("pageextension", "One", "S7")
        + "{\n    trigger OnOpenPage()\n    var\n        X: Codeunit \"X5\";\n    begin\n        X.Work();\n    \
           end;\n}\n";
    // The graph leaves out a page that nothing runs.
    let user = "codeunit 50404 \"Use\"\n{\n    procedure Go()\n    begin\n        Page.Run(50121);\n    \
                end;\n}\n";
    for (dependency, want) in [(NONE, "OverApprox"), (two.as_str(), "Open")] {
        let t = workspace(dependency, &[&page("One", 50121), user, &extension]);
        let got = edges(&t, "lifecycle", "S7", "E");
        assert!(!got.is_empty(), "{dependency}: no edge");
        assert!(got.iter().all(|c| c == want), "{dependency}: {got:?}");
    }
}

/// The receiver of a second call has the type that the first returns: a codeunit from the table's
/// `protected` procedure, a `RecordId` from the platform.
#[test]
fn a_chain_through_a_possible_base_is_not_certain() {
    let base = "namespace One;\ntable 50410 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n    \
                protected procedure RecordId(): Codeunit \"Teller\"\n    begin\n    end;\n}\n\
                codeunit 50414 \"Teller\"\n{\n    procedure TableNo(): Integer\n    var\n        W: \
                Codeunit \"X5\";\n    begin\n        W.Work();\n    end;\n}\n";
    let extension = "namespace One;\ntableextension 50412 \"CE\" extends \"Crate\"\n{\n    procedure Go()\n    \
                     var\n        C: Record 50410;\n        I: Integer;\n    begin\n        \
                     I := C.RecordId().TableNo();\n    end;\n}\n";
    let other =
        "namespace Two;\ntable 50411 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n}\n";
    for (dependency, right) in [(NONE, "yes"), (other, "unknown")] {
        let t = workspace(dependency, &[base, extension]);
        let r = prove(&t, "CE::Go", "writes-table:Done");
        assert_eq!(r["answer"], right, "{r}");
    }
}

/// A `local` procedure that only such a `protected` one calls isn't dead: the extension may run it.
/// `Alone` has no caller at all. d32 isn't asked, since it judges `local` procedures only.
#[test]
fn what_a_possible_base_runs_is_not_dead() {
    let base = "namespace One;\ntable 50410 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n    \
                protected procedure SetRecFilter()\n    begin\n        Inner();\n    end;\n\n    \
                local procedure Inner()\n    begin\n    end;\n\n    local procedure Alone()\n    begin\n    \
                end;\n}\n";
    let extension = "namespace One;\ntableextension 50412 \"CE\" extends \"Crate\"\n{\n    trigger OnInsert()\n    \
                     var\n        C: Record 50410;\n    begin\n        C.SetRecFilter();\n    end;\n}\n";
    let other =
        "namespace Two;\ntable 50411 \"Crate\"\n{\n    fields { field(1; K; Integer) { } }\n}\n";
    for dependency in [NONE, other] {
        let t = workspace(dependency, &[base, extension]);
        let ask = [
            "analyze",
            "--detector",
            "d14-dead-routine",
            "--format",
            "json",
        ];
        let v = alsem(&t.path().join("ws"), &ask);
        let found = v["payload"]["findings"].to_string();
        assert!(!found.contains("Inner"), "{dependency}: {found}");
        assert!(found.contains("Alone"), "{dependency}: {found}");
    }
}

/// An event that such an extension publishes is not dead when a subscription names an object that it
/// may extend.
///
/// DISCRIMINATION: when `PublisherExtensions` (`index.rs`) leaves out an extension of a shared name, the
/// event is reported although a subscription names a possible base.
#[test]
fn a_subscription_to_a_possible_base_keeps_the_event_alive() {
    let table = |name: &str, n: i64| {
        format!(
            "namespace {name};\ntable {n} \"Crate\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n}}\n"
        )
    };
    let extension = "namespace One;\ntableextension 50412 \"CE\" extends \"Crate\"\n{\n    \
                     [IntegrationEvent(false, false)]\n    procedure OnPacked()\n    begin\n    end;\n}\n";
    let other = table("Two", 50411);
    for (publisher, dead) in [
        ("", true),
        ("Database::\"Crate\"", false),
        ("Database::One.\"Crate\"", false),
        ("50410", false),
    ] {
        for dependency in [NONE, &other] {
            let subscriber = match publisher {
                "" => String::new(),
                p => format!(
                    "namespace One;\ncodeunit 50413 \"Sub\"\n{{\n    [EventSubscriber(ObjectType::Table, {p}, \
                     'OnPacked', '', false, false)]\n    local procedure Packed()\n    begin\n    end;\n}}\n"
                ),
            };
            let t = workspace(dependency, &[&table("One", 50410), extension, &subscriber]);
            let d12 = "d12-dead-integration-event";
            let ask = ["analyze", "--detector", d12, "--format", "json"];
            let v = alsem(&t.path().join("ws"), &ask);
            let found = v["payload"]["findings"].as_array().unwrap();
            assert_eq!(
                !found.is_empty(),
                dead,
                "{publisher}, {dependency}: {found:?}"
            );
        }
    }
}

/// ENG-1237: an object whose header is cut by `#if` is not read. When that is the table, one object
/// seems to have the name of the base. The `yes` pinned here is WRONG (ENG-1269): the extension extends
/// the other table in one build only, so `unknown` is right. When it is the extension, its code is not
/// known, and the answer is `unknown`.
#[test]
fn a_table_that_is_not_read_does_not_share_its_name() {
    let rest = "    fields { field(1; K; Integer) { AutoIncrement = true; } }\n}\n";
    let extension = "tableextension 50422 \"DE\" extends \"Depot\"\n";
    let mut moved = Vec::new();
    for (what, table, header) in [
        (
            "the name in arms",
            "table 50420\n#if A\n\"Depot\"\n#else\n\"Depot Old\"\n#endif\n{\n",
            extension,
        ),
        (
            "the number and the name in arms",
            "table\n#if A\n50420 \"Depot\"\n#else\n50421 \"Depot Old\"\n#endif\n{\n",
            extension,
        ),
        (
            "a brace in each arm",
            "#if A\ntable 50420 \"Depot\" {\n#else\ntable 50420 \"Depot Old\" {\n#endif\n",
            extension,
        ),
        (
            "`extends` in arms",
            "table 50420 \"Shed\"\n{\n",
            "tableextension 50422 \"DE\"\n#if A\nextends \"Shed\"\n#else\nextends \"Depot\"\n#endif\n",
        ),
    ] {
        let table = format!("namespace One;\n{table}{rest}");
        let extension = format!(
            "namespace One;\nusing Two;\n{header}{{\n    trigger OnAfterInsert()\n    var\n        X: Codeunit \
             \"X5\";\n    begin\n        X.Work();\n    end;\n}}\n"
        );
        let user = "namespace One;\ncodeunit 50424 \"Use\"\n{\n    procedure Go()\n    var\n        T: \
                    Record Two.\"Depot\";\n    begin\n        T.Insert(true);\n    end;\n}\n";
        let other = format!("namespace Two;\ntable 50423 \"Depot\"\n{{\n{rest}");
        let r = prove(
            &workspace(&other, &[&table, &extension, user]),
            "Use::Go",
            "writes-table:Done",
        );
        let today = if what.starts_with("`extends`") {
            "unknown"
        } else {
            "yes"
        };
        if r["answer"] != today {
            moved.push(format!("{what}: not {today}: {r}"));
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n\n"));
}
