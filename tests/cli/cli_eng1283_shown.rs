//! ENG-1283: `policy check` of a procedure that a field, a column or the caption of its own page or report
//! calls. It is violated where that expression surely runs it with no check before; it isn't judged where a
//! trigger that may run before makes the check, or where an app that isn't loaded may bring one.
//!
//! DISCRIMINATION (2026-12-29), each alone, each red here: `may_run_before` taking no trigger, or also an
//! action's, a closing page's or `OnPostReport`; `shown_writer` without subscribers, raised
//! events, callees, other expressions or the scan's `unread` reasons (opaque rows, calls out of the model,
//! rows without a body, a check without a rule), or with one of them taken always; `surely_shown` without the
//! far triggers and subscribers, by name or by number, or with every page's; `sure_call` with
//! `ProcessingOnly` or a missing app left out, or without the extensions of other apps; `may_mean_it` for no
//! stop or for `ConfirmExit`, by the first condition, for another table's `TestField` or not for an unknown
//! one's, for one on any field or on none, or not for `Rec.Seal`; `pinned_atoms` without a list or without a
//! single text; the scan without `Dialog.Error`, quoted or not; `TableKey::or_unsure` without the number, a
//! name after a namespace or an unknown table.

use std::path::Path;

use serde_json::Value;

/// `TAB` stands for the case.
const TABLE: &str = r#"table NUM "TAB"
{
    fields
    {
        field(1; Mark; Integer) { }
        field(2; Seal; Option) { OptionMembers = Whole,Broken; }
        field(3; Fill; Decimal) { }
        field(4; "Seal No."; Integer) { }
    }
    keys { key(PK; Mark) { } }
}
"#;

/// The pinned check, on `Rec`.
const CHECK: &str = "Rec.TestField(Seal, Rec.Seal::Whole);";

const MAKES: &str = "code that may run before the page or report calls it makes the check";
const NOT_LOADED: &str =
    "an app that isn't loaded may extend the page or report and make the check before";
const MAY: &str = "code that may run before the page or report calls it may make the check";
const NOT_READ: &str =
    "alsem can't read all the code that may run before the page or report calls it";
const ONLY_UNREAD: &str =
    "alsem follows no call to it, and code that it can't follow may make the check";

/// Page `TAB Card` whose caption calls the writer. `code` stands beside it.
fn caption(code: &str) -> String {
    page("DataCaptionExpression = Total(Rec);", "", code)
}

/// The same with a field that calls it.
fn field(code: &str) -> String {
    page("", "field(Sum; Total(Rec)) { }", code)
}

fn page(head: &str, body: &str, code: &str) -> String {
    format!(
        "page NUM \"TAB Card\"\n{{\n    SourceTable = \"TAB\";\n    {head}\n    layout {{ area(Content) {{ {body} }} }}\n{code}\n    {TOTAL}\n}}\n"
    )
}

const TOTAL: &str =
    "local procedure Total(var C: Record \"TAB\"): Decimal begin C.Fill := 1; exit(C.Fill); end;";

/// Makes the check and has a value to show.
const SEALS: &str = "    local procedure Seals(var C: Record \"TAB\"): Boolean begin C.TestField(Seal, C.Seal::Whole); exit(true); end;";

/// Report `TAB Print` with `columns` on its dataitem `D`, the dataitem's `triggers`, and `code`.
fn report(columns: &str, triggers: &str, code: &str) -> String {
    format!(
        "report NUM \"TAB Print\"\n{{\n    dataset {{ dataitem(D; \"TAB\") {{ {columns} {triggers} }} }}\n{code}\n    {TOTAL}\n}}\n"
    )
}

const COLUMN: &str = "column(Sum; Total(D)) { }";

/// Every case: its name (the table's too), its code and the answer.
fn cases() -> Vec<(&'static str, String, &'static str)> {
    let trigger = |name: &str, body: &str| format!("    trigger {name}() begin {body} end;");
    let on_d = "D.TestField(Seal, D.Seal::Whole);";
    let extension = |body: &str| {
        format!(
            "{}pageextension NUM \"TAB Ext\" extends \"TAB Card\"\n{{\n{body}\n}}\n",
            caption("")
        )
    };
    let subscriber = |event: &str| {
        format!(
            "{}codeunit NUM \"TAB Ear\"\n{{\n    [EventSubscriber(ObjectType::Page, Page::\"TAB Card\", {event}, '', false, false)]\n    local procedure Hears(var Rec: Record \"TAB\") begin {CHECK} end;\n}}\n",
            caption("")
        )
    };
    let action = |body: &str| {
        format!(
            "    actions {{ area(Processing) {{ action(Do) {{ trigger OnAction() begin {body} end; }} }} }}"
        )
    };
    vec![
        ("Caption", caption(""), "violated"),
        ("Column", report(COLUMN, "", ""), "violated"),
        ("Field", field(""), "violated"),
        (
            "Caption Open",
            caption(&trigger("OnOpenPage", CHECK)),
            MAKES,
        ),
        (
            "Caption Row",
            caption(&trigger("OnAfterGetRecord", CHECK)),
            MAKES,
        ),
        ("Field Open", field(&trigger("OnOpenPage", CHECK)), MAKES),
        (
            "Field Row",
            field(&trigger("OnAfterGetRecord", CHECK)),
            MAKES,
        ),
        // Not measured on Business Central, so it may run before.
        (
            "Field New",
            field(&trigger("OnNewRecord", CHECK).replace("()", "(BelowxRec: Boolean)")),
            MAKES,
        ),
        (
            "Column Row",
            report(COLUMN, &trigger("OnAfterGetRecord", on_d), ""),
            MAKES,
        ),
        (
            "Column Pre",
            report(COLUMN, "", &trigger("OnPreReport", on_d)),
            MAKES,
        ),
        (
            "Helper",
            caption(&format!(
                "{}\n    local procedure Guard(var C: Record \"TAB\") begin Seals(C); end;\n    local procedure Seals(var C: Record \"TAB\") begin C.TestField(Seal, C.Seal::Whole); end;",
                trigger("OnOpenPage", "Guard(Rec);")
            )),
            MAKES,
        ),
        (
            "Raised",
            format!(
                "{}codeunit NUM \"TAB Ear\"\n{{\n    [EventSubscriber(ObjectType::Page, Page::\"TAB Card\", OnOpened, '', false, false)]\n    local procedure Hears(var C: Record \"TAB\") begin C.TestField(Seal, C.Seal::Whole); end;\n}}\n",
                caption(&format!(
                    "{}\n    [IntegrationEvent(false, false)]\n    local procedure OnOpened(var C: Record \"TAB\") begin end;",
                    trigger("OnOpenPage", "OnOpened(Rec);")
                ))
            ),
            MAKES,
        ),
        ("Extension", extension(&trigger("OnOpenPage", CHECK)), MAKES),
        (
            "Report Extension",
            format!(
                "{}reportextension NUM \"TAB Ext\" extends \"TAB Print\"\n{{\n    dataset {{ modify(D) {{ trigger OnBeforeAfterGetRecord() begin {on_d} end; }} }}\n}}\n",
                report(COLUMN, "", "")
            ),
            // `D` is a name of the report's, whose record the extension's rules don't have.
            NOT_READ,
        ),
        (
            "Report Extension Rec",
            format!(
                "{}reportextension NUM \"TAB Ext\" extends \"TAB Print\"\n{{\n    dataset {{ modify(D) {{ trigger OnBeforeAfterGetRecord() begin {CHECK} end; }} }}\n}}\n",
                report(COLUMN, "", "")
            ),
            MAKES,
        ),
        // A check that asks for a value that isn't known.
        (
            "Report Extension Want",
            format!(
                "{}reportextension NUM \"TAB Ext\" extends \"TAB Print\"\n{{\n    dataset {{ modify(D) {{ trigger OnBeforeAfterGetRecord() var Want: Option Whole,Broken; begin Rec.TestField(Seal, Want); end; }} }}\n}}\n",
                report(COLUMN, "", "")
            ),
            MAY,
        ),
        (
            "Report Extension Quiet",
            format!(
                "{}reportextension NUM \"TAB Ext\" extends \"TAB Print\"\n{{\n    dataset {{ modify(D) {{ trigger OnBeforeAfterGetRecord() begin Message(''); end; }} }}\n}}\n",
                report(COLUMN, "", "")
            ),
            "violated",
        ),
        (
            "Report Extension Error",
            format!(
                "{}reportextension NUM \"TAB Ext\" extends \"TAB Print\"\n{{\n    dataset {{ modify(D) {{ trigger OnBeforeAfterGetRecord() begin if D.Seal <> D.Seal::Whole then Error(''); end; }} }}\n}}\n",
                report(COLUMN, "", "")
            ),
            MAY,
        ),
        (
            "Request Page Condition",
            report(
                COLUMN,
                "",
                "    requestpage\n    {\n        SourceTable = \"TAB\";\n        layout { area(Content) { } }\n        trigger OnOpenPage() begin if Seal <> Seal::Whole then Error(''); end;\n    }",
            ),
            MAY,
        ),
        // The opposite: a check of something else.
        (
            "Report Read",
            report(
                COLUMN,
                &trigger("OnAfterGetRecord", "D.TestField(Mark);"),
                "",
            ),
            "violated",
        ),
        (
            "Report Extension Pre",
            format!(
                "{}reportextension NUM \"TAB Ext\" extends \"TAB Print\"\n{{\n    trigger OnPreReport() begin if D.Seal <> D.Seal::Whole then Error(''); end;\n}}\n",
                report(COLUMN, "", "")
            ),
            MAY,
        ),
        // A record of the page's own, which the extension's rules don't have.
        (
            "Extension Held",
            format!(
                "{}pageextension NUM \"TAB Ext\" extends \"TAB Card\"\n{{\n    trigger OnOpenPage() begin if Held.Seal <> Held.Seal::Whole then Error(''); end;\n}}\n",
                caption("    protected var Held: Record \"TAB\";")
            ),
            MAY,
        ),
        // A `TestField` shows its own check, whatever stands around it.
        (
            "Extension Condition",
            extension(
                "    trigger OnOpenPage() begin if Loaded then Rec.TestField(Mark); end;\n    var Loaded: Boolean;",
            ),
            "violated",
        ),
        // Without `Rec.`, which gives no rule.
        (
            "Bare Check",
            caption(&trigger("OnOpenPage", "TestField(Seal, Rec.Seal::Whole);")),
            NOT_READ,
        ),
        (
            "Bare Error",
            caption(&trigger(
                "OnOpenPage",
                "if Rec.Seal <> Rec.Seal::Whole then FieldError(Seal);",
            )),
            NOT_READ,
        ),
        // It makes no dataset.
        (
            "Processing Only",
            report(COLUMN, "", "").replace("    dataset", "    ProcessingOnly = true;\n    dataset"),
            ONLY_UNREAD,
        ),
        // Another expression of the same page or report: which one runs first wasn't measured.
        (
            "Two Fields",
            page("", "field(Ok; Seals(Rec)) { } field(Sum; Total(Rec)) { }", SEALS),
            MAKES,
        ),
        (
            "Two Columns",
            report("column(Ok; Seals(D)) { } column(Sum; Total(D)) { }", "", SEALS),
            MAKES,
        ),
        (
            "Caption And Visible",
            page(
                "DataCaptionExpression = Total(Rec);",
                "field(Mark; Rec.Mark) { Visible = Seals(Rec); }",
                SEALS,
            ),
            MAKES,
        ),
        (
            "Two Quiet Fields",
            page(
                "",
                "field(Ok; Other()) { } field(Sum; Total(Rec)) { }",
                "    local procedure Other(): Boolean begin end;",
            ),
            "violated",
        ),
        // Its own check, which only one of its writes has, isn't one that ran before.
        (
            "Own Check",
            field("").replace(
                "begin C.Fill := 1;",
                "begin if C.Mark > 5 then begin C.TestField(Seal, C.Seal::Whole); C.Fill := 2; exit(2); end; C.Fill := 1;",
            ),
            "violated",
        ),
        (
            "Field Of Extension",
            format!(
                "{}pageextension NUM \"TAB Ext\" extends \"TAB Card\"\n{{\n    layout {{ addlast(Content) {{ field(Ok; Seals(Rec)) {{ }} }} }}\n{SEALS}\n}}\n",
                field("")
            ),
            MAKES,
        ),
        // No expression calls it, and anyone may: its one known caller checks, and that decides too.
        (
            "Called Public",
            page(
                "",
                "",
                "    procedure Again(var C: Record \"TAB\") begin C.TestField(Seal, C.Seal::Whole); Total(C); end;",
            )
            .replace("local procedure Total", "procedure Total"),
            "passed",
        ),
        ("Subscriber", subscriber("OnOpenPageEvent"), MAKES),
        (
            "One Arm",
            caption(&trigger(
                "OnOpenPage",
                &format!("\n#if OLD\n{CHECK}\n#endif\n"),
            )),
            MAKES,
        ),
        (
            "Behind If",
            caption(&trigger(
                "OnOpenPage",
                &format!("if Rec.Mark > 5 then {CHECK}"),
            )),
            MAKES,
        ),
        // Anyone may call this one, but the known way in is the caption, behind the check.
        (
            "Public",
            caption(&trigger("OnOpenPage", CHECK))
                .replace("local procedure Total", "procedure Total"),
            MAKES,
        ),
        // The other direction: what checks something else, or runs later, or stands beside.
        (
            "Other Check",
            caption(&trigger("OnOpenPage", "Rec.TestField(Mark);")),
            "violated",
        ),
        (
            "Closed",
            caption(&trigger("OnClosePage", CHECK)),
            "violated",
        ),
        ("Pressed", caption(&action(CHECK)), "violated"),
        ("Close Event", subscriber("OnClosePageEvent"), "violated"),
        (
            "Printed",
            report(COLUMN, "", &trigger("OnPostReport", on_d)),
            "violated",
        ),
        (
            "Also Checked",
            caption(
                "    procedure Again(var C: Record \"TAB\") begin C.TestField(Seal, C.Seal::Whole); Total(C); end;",
            ),
            "violated",
        ),
        // Not sure to run it first, or at all.
        (
            "Two Calls",
            caption("    local procedure Other(var C: Record \"TAB\"): Decimal begin end;")
                .replace("= Total(Rec)", "= Format(Other(Rec) + Total(Rec))"),
            ONLY_UNREAD,
        ),
        (
            "Two In Column",
            report(
                "column(Sum; Other(D) + Total(D)) { }",
                "",
                "    local procedure Other(var C: Record \"TAB\"): Decimal begin end;",
            ),
            ONLY_UNREAD,
        ),
        (
            "Caption In Arm",
            page(
                "\n#if OLD\n    DataCaptionExpression = Total(Rec);\n#endif\n",
                "",
                "",
            ),
            ONLY_UNREAD,
        ),
        (
            "Request Page",
            report(
                "column(Mark; Mark) { }",
                "",
                "    requestpage { layout { area(Content) { field(Sum; Total(D)) { } } } }",
            ),
            ONLY_UNREAD,
        ),
    ]
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// One app per `(letter, code, letters of the apps it needs)`; the first is the workspace, and `z` is never
/// there. Code that starts with `{` is the symbols of an app without source. The answer per name of `names`: `violated`, `passed` or the reason it isn't judged.
fn answers(apps: &[(char, String, &str)], names: &[&str]) -> Vec<String> {
    answers_of("TestField", apps, names)
}

fn answers_of(kind: &str, apps: &[(char, String, &str)], names: &[&str]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let id = |c: char| format!("12830000-0000-4000-8000-00000000000{:x}", c as u32 % 16);
    let is_symbols = |code: &str| code.starts_with('{');
    for (c, code, needs) in apps {
        if is_symbols(code) {
            let ws = dir.path().join(apps[0].0.to_string());
            let app = ws.join(format!(".alpackages/t_App {c}_1.0.0.0.app"));
            let name = format!("App {c}");
            crate::symbol_app::write_symbol_app(&app, &id(*c), &name, "1.0.0.0", code);
            continue;
        }
        let needs: Vec<String> = (needs.chars())
            .map(|n| {
                let id = id(n);
                format!(r#"{{"id":"{id}","name":"App {n}","publisher":"t","version":"1.0.0.0"}}"#)
            })
            .collect();
        let at = dir.path().join(c.to_string());
        write(
            &at.join("app.json"),
            &format!(
                r#"{{"id":"{}","name":"App {c}","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{}]}}"#,
                id(*c),
                needs.join(",")
            ),
        );
        write(&at.join("src/Code.al"), code);
    }
    let ws = dir.path().join(apps[0].0.to_string());
    let sources: Vec<String> = (apps[1..].iter())
        .filter(|a| !is_symbols(&a.1))
        .map(|a| format!("\"../{}\"", a.0))
        .collect();
    write(
        &ws.join("al-sem.dependencies.json"),
        &format!(r#"{{"sources":[{}]}}"#, sources.join(",")),
    );
    let rule_id = |name: &str| format!("pin-{}", name.to_lowercase().replace(' ', "-"));
    // Both forms that name a key: one text, and a list.
    let atoms = match kind {
        "Error" => "[\"seal <> ::whole\", \"seal no. = 5\"]",
        _ => "\"seal <> ::whole\"",
    };
    let rules: String = (names.iter())
        .map(|name| {
            format!(
                "  - id: {}\n    severity: medium\n    onUnknown: fail-open\n    when:\n      routine.name: Total\n      write.table: \"{name}\"\n      write.field: Fill\n    requires:\n      rule.kind: {kind}\n      rule.atoms: {atoms}\n",
                rule_id(name)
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
        .args(["--format", "json"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    (names.iter())
        .map(|name| {
            let id = rule_id(name);
            let s = (v["ruleSummaries"].as_array().unwrap().iter())
                .find(|s| s["ruleId"] == *id)
                .unwrap();
            let open = (v["notJudged"]["first"].as_array().into_iter().flatten())
                .find(|n| n["ruleId"] == *id);
            let answer = match (s["findingsEmitted"].as_u64(), open) {
                (Some(1), None) => "violated".to_string(),
                (Some(0), Some(n)) => n["reason"].as_str().unwrap().to_string(),
                (Some(0), None) => "passed".to_string(),
                _ => format!("{s} {open:?}"),
            };
            format!("{name}: {answer}")
        })
        .collect()
}

#[test]
fn a_check_that_may_run_before_the_expression_leaves_the_answer_open() {
    ask_all("TestField", &cases(), "");
}

/// Any stop before may be the pinned check in another shape: with only `Whole` and `Broken`, most of these
/// are. So may a `TestField` that asks for the pinned field. One on something else isn't, whatever stands
/// around it.
#[test]
fn any_stop_before_the_expression_leaves_the_answer_open() {
    let shapes = [
        (
            "Other Value",
            "if Rec.Seal = Rec.Seal::Broken then Error('');",
            MAY,
        ),
        (
            "And",
            "if (Rec.Seal > Rec.Seal::Whole) and (Rec.Seal < 2) then Error('');",
            MAY,
        ),
        (
            "Nested",
            "if Rec.Seal > Rec.Seal::Whole then if Rec.Seal < 2 then Error('');",
            MAY,
        ),
        (
            "In A Row",
            "if Rec.Seal < Rec.Seal::Whole then Error(''); if Rec.Seal > Rec.Seal::Whole then Error('');",
            MAY,
        ),
        (
            "Or",
            "if (Rec.Seal <> Rec.Seal::Whole) or (Rec.Mark = 0) then Error('');",
            MAY,
        ),
        (
            "Early Exit",
            "if Rec.Seal = Rec.Seal::Whole then exit; Error('');",
            // alsem reads it as `Seal <> Whole` around the `Error`: the check as written.
            MAKES,
        ),
        (
            "Case Else",
            "case Rec.Seal of Rec.Seal::Whole: ; else Error(''); end;",
            MAY,
        ),
        ("Called", "Strictly(Rec.Seal <> Rec.Seal::Whole);", MAY),
        // The price: the caller goes on, but alsem doesn't tell a `[TryFunction]`'s stop apart.
        ("Tried", "if not Try(Rec) then Message('');", MAKES),
        ("Alone", "Error('');", MAY),
        ("Error Info", "if Rec.Mark = 0 then Error(Told);", MAY),
        (
            "Dialog",
            "if Rec.Seal <> Rec.Seal::Whole then Dialog.Error('');",
            NOT_READ,
        ),
        ("Dialog Quoted", "\"Dialog\".Error('');", NOT_READ),
        ("Confirm Error", "if not Confirm('') then Error('');", MAY),
        ("Confirm Exit", "if not Confirm('') then exit;", "violated"),
        (
            "Field Error",
            "if not Ok(Rec) then Rec.FieldError(Seal);",
            MAY,
        ),
        ("Test Same", "Rec.TestField(Seal, Rec.Seal::Whole);", MAY),
        ("Test Value", "Rec.TestField(Seal, Want);", MAY),
        ("Test Empty", "Rec.TestField(SEAL);", MAY),
        ("Test Qualified", "Rec.TestField(Rec.Seal, 0);", MAY),
        (
            "Test This",
            "\"H.eld\".TestField(this.\"H.eld\".Seal, 0);",
            MAY,
        ),
        ("Test Dotted", "Rec.TestField(\"Seal No.\", 5);", MAY),
        ("Test Handed", "Handed(Rec);", MAY),
        // Its rule stands on `Lid`, whose code it is.
        ("Test With", "Lid.Opens(Rec);", NOT_READ),
        (
            "Test Condition",
            "if Rec.Mark = 0 then Rec.TestField(Seal, 0);",
            MAY,
        ),
        (
            "No Stop",
            "if Rec.Seal <> Rec.Seal::Whole then Message('');",
            "violated",
        ),
        ("Test", "Rec.TestField(Mark);", "violated"),
        (
            "Test If",
            "if Rec.Mark = Loaded then Rec.TestField(Mark);",
            "violated",
        ),
        (
            "Test Called",
            "Kindly(Rec, Rec.Seal <> Rec.Seal::Whole);",
            "violated",
        ),
        (
            "Test Other Record",
            "Lid.TestField(Seal, Lid.Seal::Whole);",
            "violated",
        ),
    ];
    let cases: Vec<(&str, String, &str)> = (shapes.iter())
        .map(|(name, body, answer)| {
            let code = format!(
                "    trigger OnOpenPage() var Lid: Record Lid; Want: Option Whole,Broken; Told: ErrorInfo; begin {body} end;\n    var Loaded: Integer; \"H.eld\": Record \"TAB\";\n   [TryFunction]\n    local procedure Try(var C: Record \"TAB\") begin if C.Seal <> C.Seal::Whole then Error(''); end;\n    local procedure Handed(var C: Record \"TAB\") begin C.TestField(Seal, 0); end;\n    local procedure Ok(var C: Record \"TAB\"): Boolean begin end;\n    local procedure Strictly(Bad: Boolean) begin if Bad then Error(''); end;\n    local procedure Kindly(var C: Record \"TAB\"; Bad: Boolean) begin if Bad then C.TestField(Mark); end;"
            );
            (*name, caption(&code), *answer)
        })
        .collect();
    let lid = TABLE.replace("NUM", "53600").replace("TAB", "Lid");
    let opens = "    procedure Opens(var C: Record \"Test With\") begin with C do TestField(Seal, Seal::Whole); end;";
    let lid = format!("{}{opens}\n}}\n", lid.trim_end().strip_suffix('}').unwrap());
    ask_all("Error", &cases, &lid);
}

/// Asks the pin of `kind` for every case at once, `beside` in the same app.
fn ask_all(kind: &str, cases: &[(&str, String, &str)], beside: &str) {
    let mut num = 53600;
    let mut code = beside.to_string();
    for (name, objects, _) in cases {
        for part in format!("{TABLE}{objects}").split_inclusive("NUM") {
            num += 1;
            code += &part.replace("NUM", &num.to_string()).replace("TAB", name);
        }
    }
    let names: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let want: Vec<String> = (cases.iter())
        .map(|c| format!("{}: {}", c.0, c.2))
        .collect();
    assert_eq!(answers_of(kind, &[('a', code, "")], &names), want);
}

/// The record that makes the check may name its table by number or with its namespace.
#[test]
fn a_check_on_the_table_by_number_or_namespace_counts_too() {
    for (table, record, answer) in [
        ("Cask", "53601", MAKES),
        ("Cask", "My.Room.Cask", MAKES),
        ("Cask", "My.Room.\"Cask\"", MAKES),
        ("Oak Cask", "My.Room.\"Oak Cask\"", MAKES),
        ("Cask", "My.Room.Lid", "violated"),
        ("Cask", "My.Room.\"Oak Lid\"", "violated"),
        // ENG-1302: compared whole, not up to the space.
        ("Oak Cask", "My.Room.\"Oak Lid\"", "violated"),
        ("Cask", "53603", "violated"),
    ] {
        let guard = format!(
            "    trigger OnOpenPage() var C: Record {record}; begin C.TestField(Seal, C.Seal::Whole); end;"
        );
        let mut code = "namespace My.Room;\n".to_string();
        code += &TABLE.replace("NUM", "53601").replace("TAB", table);
        code += &TABLE.replace("NUM", "53603").replace("TAB", "Lid");
        code += &TABLE.replace("NUM", "53604").replace("TAB", "Oak Lid");
        code += &caption(&guard)
            .replace("NUM", "53602")
            .replace("TAB", table);
        assert_eq!(
            answers(&[('a', code, "")], &[table]),
            [format!("{table}: {answer}")],
            "{record}"
        );
    }
}

/// A rule's key has no space around a field's name, also where the table gives it one.
#[test]
fn a_field_whose_name_ends_with_a_space_is_the_one_that_the_rule_names() {
    let table = TABLE.replace("field(2; Seal;", "field(2; \"Seal \";");
    for (field, answer) in [
        ("\"Seal \"", MAKES),
        ("C.\"Seal \"", MAY),
        ("C.\"Seal No.\"", "violated"),
    ] {
        let value = if field.contains("No") {
            "5"
        } else {
            "C.\"Seal \"::Whole"
        };
        let guard = format!(
            "    trigger OnOpenPage() var C: Record \"TAB\"; begin C.TestField({field}, {value}); end;"
        );
        let page = caption(&guard).replace("NUM", "53622");
        let code = (table.replace("NUM", "53621") + &page).replace("TAB", "Cask");
        assert_eq!(
            answers(&[('a', code, "")], &["Cask"]),
            [format!("Cask: {answer}")],
            "{field}"
        );
    }
}

/// Two loaded pages have the name that an extension extends, so which one it extends isn't known (ENG-1201).
#[test]
fn an_extension_whose_base_is_not_known_shows_nothing_surely() {
    let table = TABLE.replace("NUM", "53611").replace("TAB", "Cask");
    let other = |ns: &str, number: &str| {
        format!(
            "namespace {ns};\npage {number} \"Cask Card\"\n{{\n    layout {{ area(Content) {{ }} }}\n}}\n"
        )
    };
    let total = TOTAL.replace("TAB", "Cask");
    // Its own field calls the writer.
    let shows = format!(
        "namespace Room;\nusing One;\nusing Two;\n{table}pageextension 53612 \"Cask Ext\" extends \"Cask Card\"\n{{\n    layout {{ addlast(Content) {{ field(Sum; Total(Held)) {{ }} }} }}\n    var Held: Record \"Cask\";\n    {total}\n}}\n"
    );
    let one = ('b', other("One", "53613"), "");
    let two = ('c', other("Two", "53614"), "");
    assert_eq!(
        answers(&[('a', shows.clone(), "b"), one.clone()], &["Cask"]),
        ["Cask: violated"]
    );
    assert_eq!(
        answers(&[('a', shows, "bc"), one, two.clone()], &["Cask"]),
        [format!("Cask: {ONLY_UNREAD}")]
    );
    // The page that it may extend calls the writer. The extension makes the check itself, or calls a procedure
    // of the page that does; or a subscriber to a page of that name makes it.
    let extension = |code: &str| {
        format!("pageextension 53616 \"Cask Ext\" extends \"Cask Card\"\n{{\n{code}\n}}\n")
    };
    let guard = SEALS.replace("local procedure", "procedure");
    for (code, answer) in [
        (
            extension("    trigger OnOpenPage() var C: Record \"Cask\"; begin C.TestField(Seal, C.Seal::Whole); end;"),
            MAKES,
        ),
        (
            extension("    trigger OnOpenPage() var C: Record \"Cask\"; begin Seals(C); end;"),
            NOT_READ,
        ),
        (
            extension("    layout { addlast(Content) { field(Ok; Seals(Held)) { } } }\n    var Held: Record \"Cask\";"),
            NOT_READ,
        ),
        (
            "codeunit 53617 \"Cask Ear\"\n{\n    [EventSubscriber(ObjectType::Page, Page::\"Cask Card\", OnOpenPageEvent, '', false, false)]\n    local procedure Hears(var Rec: Record \"Cask\") begin Rec.TestField(Seal, Rec.Seal::Whole); end;\n}\n".to_string(),
            NOT_READ,
        ),
    ] {
        let page = caption(&guard).replace("NUM", "53615").replace("TAB", "Cask");
        let app = format!("namespace Room;\nusing Two;\n{table}{page}{code}");
        assert_eq!(
            answers(&[('a', app, "c"), two.clone()], &["Cask"]),
            [format!("Cask: {answer}")],
            "{code}"
        );
    }
}

/// `analyze` (d65) and `explain --emit-policy` ask the same: with three writers that make the check, the
/// caption's writer lacks it only where no `TestField` before asks for the field.
///
/// DISCRIMINATION (2026-12-29): d65 or the drafted policy naming no field, each red.
#[test]
fn d65_and_the_drafted_policy_ask_for_the_field_too() {
    for (before, lacks) in [("Seal, 0", false), ("Mark", true)] {
        let open = format!("    trigger OnOpenPage() begin Rec.TestField({before}); end;");
        let mut code = format!("{TABLE}{}", caption(&open)).replace("TAB", "Cask");
        code += "codeunit 53603 \"Cask Setters\"\n{\n";
        for n in 1..=3 {
            code += &format!(
                "    procedure Set{n}(var C: Record Cask) begin if C.Seal <> C.Seal::Whole then Error(''); C.Fill := {n}; end;\n"
            );
        }
        code += "}\n";
        let code = code.replacen("NUM", "53601", 1).replacen("NUM", "53602", 1);
        let dir = tempfile::tempdir().unwrap();
        let app = r#"{"id":"e1283000-0000-4000-8000-000000000009","name":"Cask","publisher":"t","version":"1.0.0.0","runtime":"15.0"}"#;
        write(&dir.path().join("app.json"), app);
        write(&dir.path().join("src/Code.al"), &code);
        let ws = dir.path().to_str().unwrap();
        let run = |args: &[&str]| {
            let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
                .args(args)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "{args:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let d65 = "d65-guard-bypass";
        let found = run(&["analyze", ws, "--detector", d65, "--format", "json"]);
        let v: Value = serde_json::from_str(&found).unwrap();
        let found = v["payload"]["findings"].as_array().unwrap().len();
        assert_eq!(found, usize::from(lacks), "d65, {before}");
        let policy = run(&["explain", ws, "--emit-policy"]);
        let line = if lacks { "Without it" } else { "Not known" };
        let line = format!("  # {line}: Cask Card::Total.\n");
        assert!(policy.contains(&line), "{before}: {policy}");
    }
}

/// A bare field in other code that a page's trigger runs. A table's rule on it is read; in a table extension
/// or a codeunit with `TableNo` it leaves the answer open. (An XMLport's node trigger can't name one so.)
#[test]
fn a_bare_field_in_code_that_the_page_runs_counts_too() {
    let bare = "begin if Seal <> Seal::Whole then Error(''); end;";
    let of_mark = "begin TestField(Mark); end;";
    let on_insert = |body: &str| {
        let open = TABLE.trim_end().strip_suffix('}').unwrap();
        format!("{open}    trigger OnInsert() {body}\n}}\n")
    };
    let more = |body: &str| {
        format!(
            "{TABLE}tableextension NUM \"TAB More\" extends \"TAB\"\n{{\n    trigger OnBeforeInsert() {body}\n}}\n"
        )
    };
    let look = |body: &str| {
        format!(
            "{TABLE}codeunit NUM \"TAB Look\"\n{{\n    TableNo = \"TAB\";\n    trigger OnRun() {body}\n}}\n"
        )
    };
    let inserts = caption("    trigger OnOpenPage() begin Rec.Insert(true); end;");
    let runs =
        caption("    trigger OnOpenPage() begin Codeunit.Run(Codeunit::\"TAB Look\", Rec); end;");
    let error_pin = |table: String, page: &str| {
        let mut code = String::new();
        for (n, part) in format!("{table}{page}").split_inclusive("NUM").enumerate() {
            code += &part
                .replace("NUM", &(53600 + n).to_string())
                .replace("TAB", "Cask");
        }
        answers_of("Error", &[('a', code, "")], &["Cask"]).remove(0)
    };
    let rec = "begin if Rec.Seal <> Rec.Seal::Whole then Error(''); end;";
    let of_rec_mark = "begin Rec.TestField(Mark); end;";
    let (got, want): (Vec<_>, Vec<_>) = [
        ("table", on_insert(bare), &inserts, MAKES),
        ("table, Rec", on_insert(rec), &inserts, MAKES),
        ("table, else", on_insert(of_mark), &inserts, "violated"),
        ("extension", more(bare), &inserts, MAY),
        ("extension, Rec", more(rec), &inserts, MAKES),
        ("extension, else", more(of_rec_mark), &inserts, "violated"),
        ("codeunit", look(bare), &runs, MAY),
        ("codeunit, Rec", look(rec), &runs, MAKES),
        ("codeunit, else", look(of_rec_mark), &runs, "violated"),
    ]
    .into_iter()
    .map(|(what, code, page, want)| {
        (
            (what, error_pin(code, page)),
            (what, format!("Cask: {want}")),
        )
    })
    .unzip();
    assert_eq!(got, want);
}

/// A missing app can't extend a page of an app that needs it: apps can't need each other in a circle.
#[test]
fn an_app_that_is_not_loaded_may_bring_a_check_unless_the_pages_app_needs_it() {
    let table = TABLE.replace("NUM", "53600").replace("TAB", "Cask");
    let own = |text: &str| {
        let text = text.replacen("NUM", "53601", 1).replace("NUM", "53602");
        text.replace("TAB", "Cask")
    };
    let page = format!("{table}{}", own(&caption("")));
    let ask = |apps: &[(char, String, &str)]| answers(apps, &["Cask"]).remove(0);
    // The page's own app needs the missing one, itself or through another.
    assert_eq!(ask(&[('a', page.clone(), "z")]), "Cask: violated");
    let beside = "codeunit 53610 Beside { }".to_string();
    assert_eq!(
        ask(&[('a', page.clone(), "b"), ('b', beside.clone(), "z")]),
        "Cask: violated"
    );
    // An app that is loaded and builds on ours extends the page, and checks there.
    let theirs = format!(
        "pageextension 53611 \"Cask Ext\" extends \"Cask Card\"\n{{\n    trigger OnOpenPage() begin {CHECK} end;\n}}\n"
    );
    let builds_on = |code: String| ask(&[('a', page.clone(), ""), ('b', code, "a")]);
    // Our code doesn't lead to that trigger, so the model doesn't hold it.
    assert_eq!(builds_on(theirs.clone()), format!("Cask: {NOT_READ}"));
    assert_eq!(builds_on(beside.clone()), "Cask: violated");
    // Only another app needs it.
    assert_eq!(
        ask(&[('a', page, ""), ('b', beside.clone(), "z")]),
        format!("Cask: {NOT_LOADED}")
    );
    // An extension of ours on another app's page: that app needs nothing that is missing.
    let far = "table 53620 Far { fields { field(1; Mark; Integer) { } } }\npage 53621 \"Far Card\" { SourceTable = Far; layout { area(Content) { } } }\n";
    let extension = format!(
        "{table}pageextension 53622 \"Far Ext\" extends \"Far Card\"\n{{\n    layout {{ addlast(Content) {{ field(Sum; Total(Cask)) {{ }} }} }}\n    var Cask: Record Cask;\n    {}\n}}\n",
        TOTAL.replace("TAB", "Cask")
    );
    let with = |needs: &'static str, b: Option<&'static str>| {
        let mut apps = vec![('a', extension.clone(), needs), ('f', far.to_string(), "")];
        apps.extend(b.map(|needs| ('b', beside.clone(), needs)));
        ask(&apps)
    };
    assert_eq!(with("f", None), "Cask: violated");
    assert_eq!(with("fz", None), format!("Cask: {ONLY_UNREAD}"));
    assert_eq!(with("f", Some("z")), format!("Cask: {NOT_LOADED}"));
}

/// Code that alsem doesn't see runs before: what a dependency's procedure calls in turn, and the triggers of
/// a page that is known from its symbols alone.
#[test]
fn code_that_is_not_read_may_make_the_check() {
    let table = TABLE.replace("NUM", "53600").replace("TAB", "Cask");
    let greets = |call: &str| {
        let open = format!(
            "    var Hand: Codeunit \"Far Hand\";\n    trigger OnOpenPage() begin Hand.{call}(); end;"
        );
        let page = caption(&open)
            .replace("NUM", "53601")
            .replace("TAB", "Cask");
        let far = "codeunit 53620 \"Far Hand\"\n{\n    procedure Greet() begin Deeper(); end;\n    procedure Nod() begin end;\n    local procedure Deeper() begin end;\n}\n";
        let apps = [
            ('a', format!("{table}{page}"), "f"),
            ('f', far.to_string(), ""),
        ];
        answers(&apps, &["Cask"]).remove(0)
    };
    assert_eq!(greets("Greet"), format!("Cask: {NOT_READ}"));
    assert_eq!(greets("Nod"), "Cask: violated");
    let symbols = r#"{"Tables":[{"Id":53620,"Name":"Far","Fields":[{"Id":1,"Name":"Mark","TypeDefinition":{"Name":"Integer"}}]}],"Pages":[{"Id":53621,"Name":"Far Card","Properties":[{"Name":"SourceTable","Value":"53620"}]}]}"#;
    let extension = format!(
        "{table}pageextension 53622 \"Far Ext\" extends \"Far Card\"\n{{\n    layout {{ addlast(Content) {{ field(Sum; Total(Cask)) {{ }} }} }}\n    var Cask: Record Cask;\n    {}\n}}\n",
        TOTAL.replace("TAB", "Cask")
    );
    let apps = [
        ('a', extension.clone(), "f"),
        ('f', symbols.to_string(), ""),
    ];
    assert_eq!(answers(&apps, &["Cask"]), [format!("Cask: {NOT_READ}")]);
    // A codeunit known from its symbols alone.
    // Its symbols don't list an `OnRun`, so a run of it has no routine to lead to.
    let symbols =
        r#"{"Codeunits":[{"Id":53620,"Name":"Far Hand","Methods":[{"Id":1,"Name":"Greet"}]}]}"#;
    for call in ["Hand.Greet()", "Codeunit.Run(Codeunit::\"Far Hand\")"] {
        let open = format!(
            "    var Hand: Codeunit \"Far Hand\";\n    trigger OnOpenPage() begin {call}; end;"
        );
        let page = caption(&open)
            .replace("NUM", "53601")
            .replace("TAB", "Cask");
        let apps = [
            ('a', format!("{table}{page}"), "f"),
            ('f', symbols.to_string(), ""),
        ];
        let got = answers(&apps, &["Cask"]);
        assert_eq!(got, [format!("Cask: {NOT_READ}")], "{call}");
    }
    // The base page's app has source. Its own trigger, and another app's subscriber to its event, are in
    // the model only where our code leads to them.
    let on_far = |code: &str, theirs: &str| {
        let far = format!(
            "table 53620 Far {{ fields {{ field(1; Mark; Integer) {{ }} }} }}\npage 53621 \"Far Card\" {{ SourceTable = Far; layout {{ area(Content) {{ }} }} {code} }}\n"
        );
        let theirs = format!(
            "codeunit 53630 \"Far Ear\" {{ {theirs} local procedure Hears(var Rec: Record Far) begin end; }}\n"
        );
        let apps = [
            ('a', extension.clone(), "fb"),
            ('f', far, ""),
            ('b', theirs, "f"),
        ];
        answers(&apps, &["Cask"]).remove(0)
    };
    let hears = |event: &str| {
        format!(
            "[EventSubscriber(ObjectType::Page, Page::\"Far Card\", {event}, '', false, false)]"
        )
    };
    assert_eq!(on_far("", ""), "Cask: violated");
    assert_eq!(
        on_far("trigger OnOpenPage() begin end;", ""),
        format!("Cask: {NOT_READ}")
    );
    assert_eq!(
        on_far("", &hears("OnAfterGetRecordEvent")),
        format!("Cask: {NOT_READ}")
    );
    assert_eq!(on_far("", &hears("OnClosePageEvent")), "Cask: violated");
    let by_number = hears("OnAfterGetRecordEvent").replace("Page::\"Far Card\"", "53621");
    assert_eq!(on_far("", &by_number), format!("Cask: {NOT_READ}"));
    let another = hears("OnAfterGetRecordEvent").replace("Far Card", "Near Card");
    assert_eq!(on_far("", &another), "Cask: violated");
}
