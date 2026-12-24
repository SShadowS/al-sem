//! ENG-1059: an object that names itself in a run (`CurrPage.RunModal()`, `CurrReport.Run()`,
//! `currXMLport.Export()`, `this.Run()`, a bare `Run()`) runs itself, not "some object chosen at
//! run time". Each form must reach what a variable of the object's type reaches, and no hub.
//!
//! alc 18.0.41 accepts every form below. BC 28.4: a report, XMLport and codeunit run their own
//! triggers in the same instance (Linux, test session); a page's call opens that page and a page
//! extension's the page it extends, in the same instance, and raises an error on a page that is
//! already open (Windows, web client).

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

/// (object header, its body, the variable type that names it, a start through that variable, the forms)
const OBJECTS: &[(&str, &str, &str, &str, &[&str])] = &[
    (
        "page 50100 P",
        "trigger OnOpenPage() begin Commit(); end;",
        "Page P",
        "V.RunModal();",
        &[
            "CurrPage.Run();",
            "CurrPage.RunModal();",
            "CurrPage.RunModal;",
            "if CurrPage.RunModal() = Action::OK then;",
            "Run();",
            "RunModal();",
            "this.Run();",
            "this.RunModal();",
        ],
    ),
    (
        "pageextension 50101 PE extends Base",
        "",
        "Page Base",
        "V.RunModal();",
        &["CurrPage.RunModal();", "RunModal();", "this.RunModal();"],
    ),
    (
        "report 50100 R",
        "ProcessingOnly = true; dataset { dataitem(A; T) { trigger OnAfterGetRecord() begin Commit(); end; } } trigger OnPreReport() begin end;",
        "Report R",
        "V.RunModal();",
        &[
            "CurrReport.Run();",
            "CurrReport.RunModal();",
            "CurrReport.SaveAsPdf('x');",
            "Run();",
            "RunModal();",
            "SaveAsPdf('x');",
            "this.Run();",
            "this.RunModal();",
        ],
    ),
    (
        "xmlport 50100 X",
        "schema { textelement(Root) { } } trigger OnPreXmlPort() begin Commit(); end;",
        "XmlPort X",
        "V.Export();",
        &[
            "currXMLport.Run();",
            "currXMLport.Import();",
            "currXMLport.Export();",
            "Run();",
            "Import();",
            "Export();",
            "this.Run();",
            "this.Import();",
            "this.Export();",
        ],
    ),
    (
        "codeunit 50100 C",
        "trigger OnRun() begin Commit(); end;",
        "Codeunit C",
        "V.Run();",
        &["this.Run();", "Run();", "if this.Run() then;"],
    ),
];

/// Other objects of each kind, so a hub would reach more than the object itself, and the calls that
/// must stay as they are.
const REST: &str = r#"
table 50100 T { fields { field(1; K; Integer) { } } }
page 50102 Base { trigger OnOpenPage() begin Commit(); end; }
page 50103 Other { trigger OnOpenPage() begin end; }
report 50103 OtherR { ProcessingOnly = true; trigger OnPreReport() begin end; }
xmlport 50103 OtherX { schema { textelement(Root) { } } trigger OnPreXmlPort() begin end; }
codeunit 50103 OtherC { trigger OnRun() begin end; }
page 50104 Keep
{
    trigger OnOpenPage() begin end;
    procedure ById(Id: Integer) begin Page.RunModal(Id); end;
}
codeunit 50104 HasRun
{
    trigger OnRun() begin end;
    procedure Bare() begin Run(1); end;
    procedure This() begin this.Run(1); end;
    procedure Arity() begin Run(); end;
    procedure ThisArity() begin this.Run(); end;
    procedure Run(A: Integer) begin end;
}
pageextension 50105 OwnProc extends Base
{
    procedure Named() begin RunModal(1); end;
    procedure ThisNamed() begin this.RunModal(1); end;
    local procedure RunModal(A: Integer) begin end;
}
codeunit 50107 LocalRun
{
    trigger OnRun() begin end;
    procedure LocalBare() begin Run(1); end;
    procedure LocalThis() begin this.Run(1); end;
    local procedure Run(A: Integer) begin end;
}
codeunit 50106 HasWith
{
    trigger OnRun() begin end;
    procedure InWith() var X: Codeunit NotLoaded; begin with X do Run(); end;
}
table 50110 HasField { fields { field(1; K; Integer) { } field(2; Run; Boolean) { } } }
page 50110 NoTrigger
{
    SourceTable = HasField;
    procedure ReadsField(): Boolean begin exit(Run); end;
}
page 50111 WithTrigger
{
    SourceTable = HasField;
    trigger OnOpenPage() begin end;
    procedure ReadsField2(): Boolean begin exit(Run); end;
    procedure WrongKind() begin CurrReport.Run(); end;
}
codeunit 50112 FieldArg
{
    trigger OnRun() begin end;
    procedure Arg() var X: Record NotLoaded; begin X.SetRange(Run, true); end;
}
report 50113 Saves
{
    ProcessingOnly = true;
    trigger OnPreReport() begin end;
    procedure SaveOther(Id: Integer) begin Report.SaveAsPdf(Id, 'x'); end;
    procedure AskOther(Id: Integer): Text begin exit(Report.RunRequestPage(Id)); end;
    procedure Parens(Id: Integer) begin (Report).RunModal(Id); end;
}
"#;

/// Every routine's callees over [`OBJECTS`] and [`REST`], `Object::Member` for a routine and the
/// id for a hub.
fn callees() -> BTreeMap<String, BTreeSet<String>> {
    let mut src = REST.to_string();
    let mut tests = String::new();
    for (i, (header, body, ty, start, forms)) in OBJECTS.iter().enumerate() {
        src += &format!("{header}\n{{\n    {body}\n");
        let mut calls = String::new();
        for (n, f) in forms.iter().enumerate() {
            src += &format!("    procedure F{i}x{n}() begin {f} end;\n");
            calls += &format!("V.F{i}x{n}(); ");
        }
        src += "}\n";
        tests += &format!("    procedure Var{i}() var V: {ty}; begin {start} end;\n");
        tests +=
            &format!("    [Test] procedure T{i}() var V: {ty}; begin Var{i}(); {calls} end;\n");
    }
    src += &format!(
        "codeunit 50105 Tests\n{{\n    Subtype = Test;\n{tests}\
         [Test] procedure Kept() var K: Page Keep; H: Codeunit HasRun; W: Codeunit HasWith; \
         N: Page NoTrigger; O: Page WithTrigger; A: Codeunit FieldArg; S: Report Saves; B: Page Base; L: Codeunit LocalRun; \
         begin K.ById(1); H.Bare(); H.This(); H.Arity(); H.ThisArity(); B.Named(); B.ThisNamed(); L.LocalBare(); L.LocalThis(); W.InWith(); if N.ReadsField() then; O.WrongKind(); \
         if O.ReadsField2() then; A.Arg(); S.SaveOther(1); S.AskOther(1); S.Parens(1); end;\n}}\n"
    );
    graph(&src, "[]")
}

fn workspace(src: &str, dependencies: &str) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        format!(
            r#"{{"id":"e1059000-0000-4000-8000-0000000000dd","name":"E1059","publisher":"t","version":"1.0.0.0","dependencies":{dependencies}}}"#
        ),
    )
    .unwrap();
    std::fs::write(t.path().join("a.al"), src).unwrap();
    t
}

/// Every routine's callees in `src`.
fn graph(src: &str, dependencies: &str) -> BTreeMap<String, BTreeSet<String>> {
    let t = workspace(src, dependencies);
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["graph", t.path().to_str().unwrap()])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows: Vec<serde_json::Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut name: BTreeMap<String, String> = BTreeMap::new();
    // A hub is a node with no object: it keeps its id (`h:run:page`).
    for v in rows
        .iter()
        .filter(|r| r["t"] == "node" && !r["v"]["objectType"].is_null())
        .map(|r| &r["v"])
    {
        name.insert(
            v["id"].as_str().unwrap().to_string(),
            format!(
                "{} {}::{}",
                v["objectType"].as_str().unwrap_or_default(),
                v["objectName"].as_str().unwrap_or_default(),
                v["memberName"].as_str().unwrap_or_default()
            ),
        );
    }
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for v in rows.iter().filter(|r| r["t"] == "edge").map(|r| &r["v"]) {
        let (from, to) = (v["caller"].as_str().unwrap(), v["callee"].as_str().unwrap());
        let from = name.get(from).cloned().unwrap_or_else(|| from.to_string());
        let member = from.rsplit("::").next().unwrap_or_default().to_string();
        out.entry(member)
            .or_default()
            .insert(name.get(to).cloned().unwrap_or_else(|| to.to_string()));
    }
    out
}

#[test]
fn an_object_that_names_itself_runs_itself() {
    let c = callees();
    for (i, (header, _, _, _, forms)) in OBJECTS.iter().enumerate() {
        let through_variable = &c[&format!("Var{i}")];
        assert!(
            !through_variable.is_empty() && !through_variable.iter().any(|x| x.starts_with("h:")),
            "{header}: the run through a variable names its object: {through_variable:?}"
        );
        for (n, form) in forms.iter().enumerate() {
            assert_eq!(
                c.get(&format!("F{i}x{n}")),
                Some(through_variable),
                "{header}: {form}"
            );
        }
    }
    // A page chosen at run time stays one; the object's own procedure of the name wins.
    assert!(
        c["ById"].iter().any(|x| x == "h:run:page"),
        "{:?}",
        c["ById"]
    );
    let own = BTreeSet::from(["Codeunit HasRun::Run".to_string()]);
    assert_eq!(c["Bare"], own);
    assert_eq!(c["This"], own);
    let own = BTreeSet::from(["PageExtension OwnProc::RunModal".to_string()]);
    assert_eq!(c["Named"], own);
    assert_eq!(c["ThisNamed"], own);
    let own = BTreeSet::from(["Codeunit LocalRun::Run".to_string()]);
    assert_eq!(c["LocalBare"], own);
    assert_eq!(c["LocalThis"], own);
    assert!(
        c["SaveOther"].iter().any(|x| x == "h:run:report"),
        "{:?}",
        c["SaveOther"]
    );
    // Not the object itself: inside a `with` on an object that is not loaded, a field named
    // `Run`, a field argument on a table that is not loaded, another kind's `Curr…`, a procedure
    // `Run` with other parameters, an extension's own procedure, a report chosen by its number
    // (also with the keyword in parentheses, which the call's shape does not show).
    for (routine, object) in [
        ("InWith", "Codeunit HasWith::"),
        ("ReadsField", "Page NoTrigger::"),
        ("ReadsField2", "Page WithTrigger::"),
        ("Arg", "Codeunit FieldArg::"),
        ("WrongKind", "Page WithTrigger::"),
        ("Arity", "Codeunit HasRun::OnRun"),
        ("ThisArity", "Codeunit HasRun::OnRun"),
        ("Named", "Page Base::"),
        ("ThisNamed", "Page Base::"),
        ("AskOther", "Report Saves::"),
        ("Parens", "Report Saves::"),
    ] {
        assert!(
            !names(&c, routine, object),
            "{routine}: {:?}",
            c.get(routine)
        );
    }
}

/// A page with no trigger shows no callee, so the graph can't tell its run from a field read.
#[test]
fn a_field_named_run_opens_no_window() {
    let src = r#"
table 50400 T { fields { field(1; K; Integer) { } field(2; Run; Boolean) { } } }
page 50400 Reads { SourceTable = T; procedure F(): Boolean begin exit(Run); end; }
page 50401 Runs { procedure F() begin Run(); end; }
"#;
    let t = workspace(src, "[]");
    for (routine, want) in [("Reads::F", "no"), ("Runs::F", "yes")] {
        let v: serde_json::Value =
            serde_json::from_str(&alsem(t.path(), &["prove", routine, "reaches-ui"])).unwrap();
        assert_eq!(v["payload"]["result"]["answer"], want, "{routine}: {v}");
    }
}

/// Whether `routine` has a callee in `object` (`Page P::`).
fn names(c: &BTreeMap<String, BTreeSet<String>>, routine: &str, object: &str) -> bool {
    c.get(routine)
        .is_some_and(|t| t.iter().any(|x| x.starts_with(object)))
}

/// A bare `Run()` stays open where a package that is not loaded may hold a procedure of the name
/// for the implicit record, and in a request page. A codeunit with no record is not affected.
#[test]
fn a_bare_run_stays_open_where_something_else_may_take_it() {
    let src = r#"
table 50300 T { fields { field(1; K; Integer) { } } }
page 50300 P { SourceTable = T; trigger OnOpenPage() begin end; procedure OpenP() begin Run(); end; }
codeunit 50300 WithRec { TableNo = T; trigger OnRun() begin Bare(); Run(); end; local procedure Bare() begin end; }
reportextension 50301 E extends R { procedure Save() begin SaveAsPdf('x'); end; }
codeunit 50301 NoRec { trigger OnRun() begin end; procedure RunC() begin Run(); end; }
report 50300 R { ProcessingOnly = true; requestpage { trigger OnOpenPage() begin Run(); end; } trigger OnPreReport() begin end; }
codeunit 50302 Tests
{
    Subtype = Test;
    [Test] procedure All() var P: Page P; W: Codeunit WithRec; N: Codeunit NoRec; R: Report R; T: Record T;
    begin P.OpenP(); W.Run(T); N.RunC(); R.RunModal(); end;
}
"#;
    let missing = r#"[{"id":"e1059000-0000-4000-8000-0000000000ee","name":"Gone","publisher":"t","version":"1.0.0.0"}]"#;
    let (whole, open) = (graph(src, "[]"), graph(src, missing));
    assert!(names(&whole, "OpenP", "Page P::"), "{whole:?}");
    let stays_open = |c, routine| names(c, routine, "h:run:");
    assert!(!names(&open, "OpenP", "Page P::"), "{open:?}");
    assert!(stays_open(&open, "OpenP"), "{open:?}");
    assert!(stays_open(&open, "OnRun"), "{open:?}");
    assert!(
        !names(&open, "OnRun", "Codeunit WithRec::OnRun"),
        "{open:?}"
    );
    for c in [&whole, &open] {
        assert!(names(c, "RunC", "Codeunit NoRec::"), "{c:?}");
        assert!(!names(c, "OnOpenPage", "Report R::"), "{c:?}");
        assert!(stays_open(c, "OnOpenPage"), "{c:?}");
    }
    // A bare `SaveAsPdf()` is as open there, not a decided "nothing runs".
    let t = workspace(src, missing);
    let v: serde_json::Value =
        serde_json::from_str(&alsem(t.path(), &["prove", "E::Save", "may-commit"])).unwrap();
    let blocked = v["payload"]["result"]["blockedBy"].to_string();
    assert!(blocked.contains("unresolved-callsite"), "{v}");
}

/// (object, its start trigger's header and what stands before it, then per call: through a
/// variable `V` of the object's own type, then each form in which the object names itself).
const FACTS: &[(&str, &str, &str, &[&[&str]])] = &[
    (
        "page",
        "",
        "OnOpenPage",
        &[
            &["V.Run();", "CurrPage.Run();", "this.Run();", "Run();"],
            &[
                "V.RunModal();",
                "CurrPage.RunModal();",
                "this.RunModal();",
                "RunModal();",
            ],
            &[
                "if V.RunModal() = Action::OK then;",
                "if CurrPage.RunModal() = Action::OK then;",
                "if this.RunModal() = Action::OK then;",
                "if RunModal() = Action::OK then;",
            ],
        ],
    ),
    (
        "report",
        "ProcessingOnly = true;",
        "OnPreReport",
        &[
            &["V.Run();", "CurrReport.Run();", "this.Run();", "Run();"],
            &[
                "V.RunModal();",
                "CurrReport.RunModal();",
                "this.RunModal();",
                "RunModal();",
            ],
            &[
                "Ok := V.RunRequestPage() <> '';",
                "Ok := CurrReport.RunRequestPage() <> '';",
                "Ok := this.RunRequestPage() <> '';",
                "Ok := RunRequestPage() <> '';",
            ],
            &[
                "V.SaveAsPdf('x');",
                "CurrReport.SaveAsPdf('x');",
                "SaveAsPdf('x');",
            ],
        ],
    ),
    (
        "xmlport",
        "schema { textelement(Root) { } }",
        "OnPreXmlPort",
        &[
            &["V.Run();", "currXMLport.Run();", "this.Run();", "Run();"],
            &[
                "V.Export();",
                "currXMLport.Export();",
                "this.Export();",
                "Export();",
            ],
            &[
                "if V.Import() then;",
                "if currXMLport.Import() then;",
                "if this.Import() then;",
                "if Import() then;",
            ],
        ],
    ),
    (
        "codeunit",
        "",
        "OnRun",
        &[
            &["V.Run();", "this.Run();", "Run();"],
            &["if V.Run() then;", "if this.Run() then;", "if Run() then;"],
            &["Ok := V.Run();", "Ok := this.Run();", "Ok := Run();"],
            &["if V.Run then;", "if this.Run then;", "if Run then;"],
        ],
    ),
];

/// Every fact about the run, not only its target: the answers of all of `prove`'s questions equal
/// those for the run through a variable (a commit of its own, the error trap, the window, …).
#[test]
fn a_self_run_has_every_fact_of_a_run_through_a_variable() {
    let mut src = "table 50500 Log { fields { field(1; K; Integer) { } } }\n".to_string();
    let mut calls = String::new();
    // (its number, the form, the number of its variable form)
    let mut all: Vec<(usize, &str, usize)> = Vec::new();
    for (kind, head, trigger, groups) in FACTS {
        for forms in *groups {
            let variable = 50501 + all.len();
            for form in *forms {
                let n = 50501 + all.len();
                all.push((n, form, variable));
                src += &format!(
                    "{kind} {n} O{n}\n{{\n    {head}\n    trigger {trigger}() var D: Codeunit D{n}; begin D.Deep(); end;\n    \
                     procedure F() var V: {kind} O{n}; L: Record Log; Ok: Boolean; begin L.Insert(); {form} end;\n}}\n"
                );
                let deep = n + 500;
                src += &format!(
                    "codeunit {deep} D{n} {{ procedure Deep() var L: Record Log; begin L.Insert(); if L.K = 0 then Error('x'); end; }}\n"
                );
                calls += &format!("    procedure C{n}() var V: {kind} O{n}; begin V.F(); end;\n");
            }
        }
    }
    src += &format!("codeunit 50499 Entry\n{{\n{calls}}}\n");
    let t = workspace(&src, "[]");
    let out_dir = tempfile::tempdir().unwrap();
    let questions = [
        ("O", "F", "may-commit"),
        ("O", "F", "commits-on-success-path"),
        ("O", "F", "reaches-ui"),
        ("O", "F", "throws-error"),
        ("O", "F", "writes-table:Log"),
        ("D", "Deep", "callers-have-pending-writes"),
        ("D", "Deep", "callers-intercept-errors"),
        ("D", "Deep", "callers-may-run-noninteractive"),
    ];
    let file = |n: usize, q: usize| out_dir.path().join(format!("{n}-{q}.json"));
    let mut jobs = Vec::new();
    for (n, _, _) in &all {
        for (q, (object, routine, question)) in questions.iter().enumerate() {
            jobs.push(serde_json::json!({
                "argv": ["prove", t.path().to_str().unwrap(), format!("{object}{n}::{routine}"),
                         question, "--format", "json", "--deterministic"],
                "stdout": file(*n, q).to_str().unwrap(),
                "stderr": out_dir.path().join(format!("{n}-{q}.err")).to_str().unwrap(),
            }));
        }
    }
    let manifest = out_dir.path().join("jobs.json");
    std::fs::write(&manifest, serde_json::json!({ "jobs": jobs }).to_string()).unwrap();
    let (_xdg, xdg) = crate::cli_batch_writes::temp_cache_home();
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg("batch")
        .arg(&manifest)
        .env("XDG_CACHE_HOME", &xdg)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let answer = |n: usize, q: usize| -> (String, String) {
        let text = std::fs::read_to_string(file(n, q)).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| {
            panic!(
                "{n} {}: {e}: {text}{}",
                questions[q].2,
                String::from_utf8_lossy(&out.stderr)
            )
        });
        let r = &v["payload"]["result"];
        (
            r["answer"].as_str().unwrap().to_string(),
            // What stands in the way, without the number that tells the objects apart.
            r["blockedBy"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|b| format!("{}: {}; ", b["kind"], b["detail"]))
                .collect::<String>()
                .replace(&n.to_string(), "#"),
        )
    };
    let mut wrong = Vec::new();
    for (n, form, variable) in &all {
        for (q, (_, _, question)) in questions.iter().enumerate() {
            let (is, want) = (answer(*n, q), answer(*variable, q));
            if is != want {
                wrong.push(format!("{form} {question}: {is:?}, variable: {want:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // What is compared differs from form to form: a tested codeunit run commits and traps. The
    // last form of a spelling: the codeunit's `Run();`.
    let of = |form: &str, q: usize| {
        let n = all.iter().rfind(|(_, f, _)| *f == form).unwrap().0;
        answer(n, q).0
    };
    assert_eq!(of("if Run() then;", 0), "yes");
    assert_ne!(of("Run();", 0), "yes");
    assert_eq!(of("RunModal();", 2), "yes");
    assert_eq!(of("if Run() then;", 6), "yes");
    assert_ne!(of("Run();", 6), "yes");
}

fn alsem(ws: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .arg(args[0])
        .arg(ws)
        .args(&args[1..])
        .args(["--format", "json"])
        // `tests` has no such switch.
        .args((args[0] != "tests").then_some("--deterministic"))
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    String::from_utf8(out.stdout).unwrap()
}

/// The run is a cycle in the call graph: `prove` and `digest` end, with one answer.
#[test]
fn an_object_that_runs_itself_gets_one_answer() {
    let src = r#"
table 50200 Log { fields { field(1; K; Integer) { } } }
codeunit 50200 C
{
    trigger OnRun() var L: Record Log; begin L.Insert(); if L.K < 3 then Again(); end;
    procedure Again() begin Run(); end;
}
report 50200 R
{
    ProcessingOnly = true;
    trigger OnPreReport() var L: Record Log; begin L.Insert(); if L.K < 3 then Again(); end;
    procedure Again() begin CurrReport.RunModal(); end;
}
"#;
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e1059000-0000-4000-8000-0000000000de","name":"E1059C","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("a.al"), src).unwrap();
    for routine in ["Codeunit C::Again", "Report R::Again"] {
        let ask = |args: &[&str]| -> serde_json::Value {
            let out = alsem(t.path(), args);
            serde_json::from_str(&out).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
        };
        let prove = || ask(&["prove", routine, "writes-table:Log"]);
        let first = prove();
        assert_eq!(
            first["payload"]["result"]["answer"], "yes",
            "{routine}: {first}"
        );
        assert_eq!(first, prove(), "{routine}");
        let digest = || ask(&["digest", "--routine", routine]);
        assert_eq!(digest(), digest(), "{routine}");
    }
}

/// A test whose only way to a page's `OnOpenPage` is the page running itself is still selected; a
/// test of another page that runs itself no longer is.
#[test]
fn a_test_is_selected_through_a_page_that_runs_itself() {
    let page = |id: u32, name: &str| {
        format!(
            "page {id} {name}\n{{\n    trigger OnOpenPage() begin Changed(); end;\n    \
             procedure Changed() begin end;\n    procedure Again() begin CurrPage.RunModal(); end;\n}}\n"
        )
    };
    let src = page(50300, "P")
        + &page(50301, "Q")
        + r#"
codeunit 50302 Tests
{
    Subtype = Test;

    [Test]
    procedure ThroughP() var V: Page P; begin V.Again(); end;

    [Test]
    procedure ThroughQ() var V: Page Q; begin V.Again(); end;
}
"#;
    let t = tempfile::tempdir().unwrap();
    std::fs::write(
        t.path().join("app.json"),
        r#"{"id":"e1059000-0000-4000-8000-0000000000df","name":"E1059T","publisher":"t","version":"1.0.0.0","dependencies":[]}"#,
    )
    .unwrap();
    std::fs::write(t.path().join("a.al"), src).unwrap();
    for (asked, selected, not) in [
        ("Page P::Changed", "ThroughP", "ThroughQ"),
        ("Page Q::Changed", "ThroughQ", "ThroughP"),
    ] {
        let out = alsem(t.path(), &["tests", "--routine", asked]);
        assert!(out.contains(selected), "{asked}: {out}");
        assert!(!out.contains(not), "{asked}: {out}");
    }
}
