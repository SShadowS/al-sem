//! ENG-1279: code may open a page that says `Editable = false` with an assignment, `CurrPage.Editable := true`,
//! as well as with the call `CurrPage.Editable(true)`. Then a user may edit through the page. `impact`, `tests`,
//! `explain` and `prove ... callers-have-pending-writes` read the same fact, so each row asks all four.

use crate::clean_env::command;

/// The page is `Mill Page`; a row adds its properties and its `OnOpenPage`, and other objects.
fn source(properties: &str, on_open: &str, more: &str) -> String {
    format!(
        r#"table 50100 "Mill Grain"
{{
    fields {{ field(1; Sack; Code[20]) {{ }} }}
    keys {{ key(PK; Sack) {{ }} }}
    trigger OnInsert() begin end;
    trigger OnModify() begin end;
}}
table 50101 "Mill Stone"
{{
    fields {{ field(1; Place; Integer) {{ }} field(2; Sharp; Boolean) {{ }} field(3; Editable; Boolean) {{ }} }}
    keys {{ key(PK; Place) {{ }} }}
}}
table 50102 "Mill Log" {{ fields {{ field(1; Line; Integer) {{ }} }} }}
page 50110 "Mill Page"
{{
    SourceTable = "Mill Grain";
    Editable = false;
    {properties}
    trigger OnOpenPage()
    begin
        {on_open}
    end;

    trigger OnModifyRecord(): Boolean
    var
        Places: Codeunit "Mill Places";
    begin
        Places.InPage();
    end;
}}
codeunit 50120 "Mill Places"
{{
    procedure InPage() begin end;

    [EventSubscriber(ObjectType::Page, Page::"Mill Page", 'OnModifyRecordEvent', '', false, false)]
    local procedure Writes()
    var
        Log: Record "Mill Log";
    begin
        Log.Insert();
    end;
}}
codeunit 50121 "Mill Run" {{ trigger OnRun() begin Page.Run(Page::"Mill Page"); end; }}
codeunit 50190 "Mill Tests"
{{
    Subtype = Test;

    [Test]
    procedure WeighOnThePage()
    var
        P: TestPage "Mill Page";
    begin
        P.OpenEdit();
    end;
}}
{more}
"#
    )
}

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .args(["--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

/// Which of the four readers say that a user may modify a record through the page.
fn readers(source: &str) -> Vec<&'static str> {
    readers_of(&[("Mill.al", source)])
}

/// [`readers`] of a program in several files, (name, text).
fn readers_of(files: &[(&str, &str)]) -> Vec<&'static str> {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"12790000-0000-4000-8000-000000001279","name":"Mill","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    for (name, text) in files {
        std::fs::write(ws.join("src").join(name), text).unwrap();
    }
    let w = ws.to_str().unwrap();
    let modify = "\"Mill Grain\"::OnModify";
    let mut out = Vec::new();
    let impact = alsem(&["impact", w, "--routine", modify, "--no-tests", "--detail"]);
    // Where code was lost, every routine is reached over the hub: only the way over the page is `local`.
    let entries = impact["roots"][0]["up"]["entries"].as_array();
    if (entries.into_iter().flatten())
        .flat_map(|e| e["first"].as_array().into_iter().flatten())
        .any(|n| n["tier"] == "local" && n.to_string().contains("Mill Run"))
    {
        out.push("impact");
    }
    let tests = alsem(&["tests", w, "--routine", modify]);
    if tests["runFirst"].to_string().contains("WeighOnThePage") {
        out.push("tests");
    }
    let explain = alsem(&["explain", w, "--routine", modify]);
    if explain["cards"][0]["runBy"]["potentialUiSurfaces"]
        .to_string()
        .contains("Mill Page")
    {
        out.push("explain");
    }
    let prove = alsem(&[
        "prove",
        w,
        "Mill Places::InPage",
        "callers-have-pending-writes",
        "--no-dependents",
    ]);
    match prove["payload"]["result"]["answer"].as_str() {
        Some("unknown") => out.push("prove"),
        Some("no") => {}
        other => panic!("prove: {other:?}: {prove:#}"),
    }
    out
}

const EVERY: &[&str] = &["impact", "tests", "explain", "prove"];

/// A page on `Mill Stone` whose action runs `code` with `P`, a variable of `Mill Page`.
fn opened_by_a_page(code: &str) -> String {
    format!(
        r#"page 50111 "Mill Office"
{{
    SourceTable = "Mill Stone";
    actions
    {{
        area(Processing)
        {{
            action(Weigh)
            {{
                trigger OnAction()
                var
                    P: Page "Mill Page";
                begin
                    {code}
                end;
            }}
        }}
    }}
}}"#
    )
}

/// DISCRIMINATION: fails with no walk over the statements, with `Rec` as any page, and with only the first
/// declaration of a name.
#[test]
fn an_assignment_to_editable_opens_the_page_for_every_reader() {
    let by_page = |code: &str| opened_by_a_page(code);
    // (row, properties, code of `OnOpenPage`, other objects, who says that a user may modify)
    let rows: Vec<(&str, &str, &str, String, &[&str])> = vec![
        ("no setter", "", "", String::new(), &[]),
        ("call", "", "CurrPage.Editable(true);", String::new(), EVERY),
        (
            "assigned as the page opens",
            "",
            "CurrPage.Editable := true;",
            String::new(),
            EVERY,
        ),
        (
            "assigned a value that isn't a literal, no new rows",
            "InsertAllowed = false;",
            "CurrPage.Editable := Rec.IsEmpty();",
            String::new(),
            EVERY,
        ),
        (
            "assigned on a page variable",
            "",
            "",
            by_page("P.Editable := true; P.Run();"),
            EVERY,
        ),
        (
            "assigned on a page variable under a condition",
            "",
            "",
            by_page("if Rec.IsEmpty() then P.Editable := true; P.Run();"),
            EVERY,
        ),
        // Two routines use the name `P`, the first for another page.
        (
            "one name for two pages",
            "",
            "",
            "page 50112 \"Mill Other\" { SourceTable = \"Mill Stone\"; }\ncodeunit 50122 \"Mill Two\"\n{\n    procedure \
             One() var P: Page \"Mill Other\"; begin P.Run(); end;\n    procedure Two() var P: Page \"Mill Page\"; \
             begin P.Editable := true; P.Run(); end;\n}"
                .into(),
            EVERY,
        ),
        // Nobody can add or change a row here, whatever `Editable` says.
        (
            "assigned, no new and no changed rows",
            "InsertAllowed = false; ModifyAllowed = false;",
            "CurrPage.Editable := true;",
            String::new(),
            &[],
        ),
        // A table's own field of that name, on the record that the platform declares.
        (
            "a field called Editable",
            "",
            "",
            by_page("Rec.Editable := true; Rec.Modify();"),
            &[],
        ),
    ];
    let mut wrong = String::new();
    for (row, properties, on_open, more, want) in &rows {
        let got = readers(&source(properties, on_open, more));
        if got != *want {
            wrong.push_str(&format!("{row}: {got:?} (want {want:?})\n"));
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// A plain `false` only never opens a page. It closes none that its own properties leave open: every other
/// caller still finds it open. Each row with the call and with the assignment.
#[test]
fn a_literal_false_neither_opens_nor_closes_a_page() {
    // (row, closed by its own properties, the values that callers set, who says that a user may modify)
    let rows: &[(&str, bool, &[&str], &[&str])] = &[
        ("open, set to false", false, &["false"], EVERY),
        ("closed, set to false", true, &["false"], &[]),
        (
            "closed, set to false and to true",
            true,
            &["false", "true"],
            EVERY,
        ),
        // Only the literal counts.
        ("closed, set to a value", true, &["Rec.Sharp"], EVERY),
    ];
    let mut wrong = String::new();
    for (row, closed, values, want) in rows {
        for form in ["call", "assignment"] {
            let code: String = values
                .iter()
                .map(|v| match form {
                    "call" => format!("P.Editable({v}); "),
                    _ => format!("P.Editable := {v}; "),
                })
                .collect();
            let text = source("", "", &opened_by_a_page(&format!("{code}P.Run();")));
            let own = "    Editable = false;\n";
            assert!(text.contains(own));
            let text = if *closed { text } else { text.replace(own, "") };
            let got = readers(&text);
            if got != *want {
                wrong.push_str(&format!("{row}, {form}: {got:?} (want {want:?})\n"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// Code that the parser lost may open any page, also where the file's only object is lost with it.
///
/// DISCRIMINATION: fails for `impact` and `tests` where the sited graph passes `false` to `page_ui_blocks`, and for
/// `explain` where the model does. `prove` is `unknown` here in any case: lost code may call the routine.
#[test]
fn a_page_may_be_opened_by_code_that_was_not_read() {
    let opens = |header: &str, code: &str| {
        format!(
            "{header}\n{{\n    procedure Go()\n    var\n        P: Page \"Mill Page\";\n    begin\n        {code}\n        \
             P.Run();\n    end;\n}}\n"
        )
    };
    let unit = "codeunit 50122 \"Mill Opens\"";
    // (row, the second file, who says that a user may modify). Every row sets a plain `false`: what the parser
    // does read opens nothing.
    let rows: [(&str, String, &[&str]); 3] = [
        ("read whole", opens(unit, "P.Editable(false);"), &[]),
        (
            "after the broken start of a statement",
            opens(unit, "if then ; := ) P.Editable(false);"),
            EVERY,
        ),
        (
            "an object that is not read at all",
            opens("codeunit \"Mill Opens", "P.Editable(false);"),
            EVERY,
        ),
    ];
    let mut wrong = String::new();
    for (row, second, want) in &rows {
        let got = readers_of(&[
            ("Mill.al", &source("", "", "")),
            ("Opens.al", second.as_str()),
        ]);
        if got != *want {
            wrong.push_str(&format!("{row}: {got:?} (want {want:?})\n"));
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}
