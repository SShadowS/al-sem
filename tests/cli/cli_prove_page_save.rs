//! ENG-1126: a page that saves its own row from code. Measured in the BC 28.4 web client,
//! 2026-12-25: with a changed row `SaveRecord`, `Update()` and `Update(true)` write it and run the
//! page's `OnModifyRecord`, the table's `OnModify` and their subscribers inside the call; with
//! nothing changed, nothing runs. So the call counts where the routine shows the change.

use std::process::Command;

use crate::dep_dispatch_fixture as dd;

const APP: &str = r#"{"id":"11111111-1111-1111-1111-111111111111","name":"PS","publisher":"P","version":"1.0.0.0","platform":"27.0.0.0","runtime":"14.0","dependencies":[]}"#;

const SHARED: &str = r#"
table 50100 "PS Row"
{
    fields
    {
        field(1; K; Integer) { }
        field(2; V; Integer) { }
        field(3; Txt; Text[10]) { }
    }
}
table 50101 "PS Loud"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() var M: Codeunit "PS Mark"; begin M.InTable(); end;
}
table 50106 "PS Temp"
{
    TableType = Temporary;
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
}
table 50102 "PS In Page" { fields { field(1; K; Integer) { } } }
table 50103 "PS In Table" { fields { field(1; K; Integer) { } } }
table 50104 "PS In Table Sub" { fields { field(1; K; Integer) { } } }
table 50105 "PS In Page Sub" { fields { field(1; K; Integer) { } } }
codeunit 50100 "PS Mark"
{
    procedure AfterChanged() begin end;
    procedure AfterSame() begin end;
    procedure AfterTwo() begin end;
    procedure AfterLoops() begin end;
    procedure AfterRead() begin end;
    procedure AfterCall() begin end;
    procedure AfterMaybe() begin end;
    procedure AfterUpdated() begin end;
    procedure InPage() var X: Record "PS In Page"; begin X.Insert(); end;
    procedure InTable() var X: Record "PS In Table"; begin X.Insert(); end;

    [EventSubscriber(ObjectType::Table, Database::"PS Loud", 'OnAfterModifyEvent', '', false, false)]
    local procedure TableSub(var Rec: Record "PS Loud"; var xRec: Record "PS Loud"; RunTrigger: Boolean)
    var
        X: Record "PS In Table Sub";
    begin
        X.Insert();
    end;

    [EventSubscriber(ObjectType::Page, Page::"PS Runs", 'OnModifyRecordEvent', '', false, false)]
    local procedure PageSub(var Rec: Record "PS Loud"; var xRec: Record "PS Loud"; var AllowModify: Boolean)
    var
        X: Record "PS In Page Sub";
    begin
        X.Insert();
    end;
}
page 50099 "PS Runs"
{
    SourceTable = "PS Loud";
    actions
    {
        area(Processing)
        {
            action(Read) { trigger OnAction() begin Rec.V := 1; Rec.Find(); CurrPage.SaveRecord(); M.AfterRead(); end; }
            action(CallsRead) { trigger OnAction() begin ReadAndSave(); M.AfterCall(); end; }
            action(Stored) { trigger OnAction() begin Rec.V := 1; Rec.Modify(); CurrPage.SaveRecord(); end; }
            action(OnlyStored) { trigger OnAction() begin Rec.Modify(); CurrPage.SaveRecord(); end; }
            action(OnlyInserted) { trigger OnAction() begin Rec.Insert(); CurrPage.SaveRecord(); end; }
            action(OnlyRenamed) { trigger OnAction() begin Rec.Rename(2); CurrPage.SaveRecord(); end; }
            action(OnlyDeleted) { trigger OnAction() begin Rec.Delete(); CurrPage.SaveRecord(); end; }
            action(StoredAndRead) { trigger OnAction() begin Rec.V := 1; Rec.Modify(); Rec.Get(Rec.K); CurrPage.SaveRecord(); end; }
            action(StoredInALoop) { trigger OnAction() begin Rec.V := 1; repeat if Rec.Modify() then; until Flag; CurrPage.SaveRecord(); end; }
            action(Inserted) { trigger OnAction() begin Rec.V := 1; Rec.Insert(); CurrPage.SaveRecord(); end; }
            action(Renamed) { trigger OnAction() begin Rec.V := 1; Rec.Rename(2); CurrPage.SaveRecord(); end; }
            action(Deleted) { trigger OnAction() begin Rec.V := 1; Rec.Delete(); CurrPage.SaveRecord(); end; }
            action(Maybe) { trigger OnAction() begin Rec.V := 1; CurrPage.Update(Flag); Commit(); CurrPage.SaveRecord(); M.AfterMaybe(); end; }
            action(StoredAndSet) { trigger OnAction() begin Rec.V := 1; Rec.Modify(); Rec.V := 2; CurrPage.SaveRecord(); end; }
            action(StoredThenSet) { trigger OnAction() begin Modify; Rec.V := 1; CurrPage.SaveRecord(); end; }
            action(RenamedAndSet) { trigger OnAction() begin Rec.V := 1; Rec.Rename(2); Rec.V := 2; CurrPage.SaveRecord(); end; }
            action(Two) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); Commit(); CurrPage.SaveRecord(); M.AfterTwo(); end; }
            action(Updated)
            {
                trigger OnAction()
                begin
                    Rec.V := 1; CurrPage.Update(); Commit(); CurrPage.SaveRecord(); M.AfterUpdated();
                    Rec.V := 2; CurrPage.Update(true); Commit(); CurrPage.SaveRecord(); M.AfterUpdated();
                end;
            }
            action(Loops)
            {
                trigger OnAction()
                begin
                    repeat Rec.V := 1; if Flag then break; if I = 1 then continue; until Flag;
                    CurrPage.SaveRecord();
                    Commit();
                    while Flag do I := 1;
                    CurrPage.SaveRecord();
                    M.AfterLoops();
                end;
            }
            action(Caller) { trigger OnAction() begin InProcedure(); end; }
        }
    }
    var
        M: Codeunit "PS Mark";
        I: Integer;
        Flag: Boolean;
    trigger OnModifyRecord(): Boolean begin M.InPage(); end;
    layout { area(Content) { field(Changed; Rec.V) { trigger OnAssistEdit() begin Rec.V := 1; CurrPage.SaveRecord(); M.AfterChanged(); end; } } }
    trigger OnClosePage() begin CurrPage.SaveRecord(); M.AfterSame(); end;
    local procedure ReadAndSave() begin Rec.V := 1; Rec.Find(); CurrPage.SaveRecord(); end;
    local procedure InProcedure() begin Rec.V := 1; CurrPage.SaveRecord(); end;
}
pageextension 50099 "PS Extends" extends "PS Runs"
{
    trigger OnModifyRecord(): Boolean var X: Record "PS In Extension"; begin X.Insert(); end;
    actions { addlast(Processing) { action(Outside) { trigger OnAction() begin Rec.V := 1; CurrPage.Update(); end; } } }
}
table 50107 "PS In Extension" { fields { field(1; K; Integer) { } } }
"#;

/// The action `name` of the page `page`, as `prove` takes it.
fn action(page: &str, name: &str) -> String {
    format!(r#"Page "{page}".action({name})::OnAction"#)
}

/// A page's property, what its action `Go` does, and whether that writes the page's row.
const CODE: &[(&str, &str, &str)] = &[
    ("", "Rec.V := 1; CurrPage.SaveRecord();", "yes"),
    ("", "Rec.V := 1; CurrPage.Update();", "yes"),
    ("", "Rec.V := 1; CurrPage.Update(true);", "yes"),
    ("", "V := 1; CurrPage.SaveRecord();", "yes"),
    ("", "Rec.Txt[1] := 'x'; CurrPage.SaveRecord();", "yes"),
    ("", "Rec.Validate(V, 1); CurrPage.SaveRecord();", "yes"),
    // Either path may bring the change.
    ("", "if Flag then Rec.V := 1; CurrPage.SaveRecord();", "yes"),
    // The second round saves what the first changed.
    (
        "",
        "repeat CurrPage.SaveRecord(); Rec.V += 1; until Flag;",
        "yes",
    ),
    (
        "",
        "repeat Rec.V := 1; if Flag then break; exit; until Flag; CurrPage.SaveRecord();",
        "yes",
    ),
    (
        "",
        "Rec.TransferFields(Other, false); CurrPage.SaveRecord();",
        "yes",
    ),
    ("", "Clear(Rec.V); CurrPage.SaveRecord();", "yes"),
    ("", "Evaluate(Rec.V, '1'); CurrPage.SaveRecord();", "yes"),
    ("", "Validate(V, 1); SaveRecord();", "yes"),
    ("", "this.Rec.V := 1; CurrPage.SaveRecord();", "yes"),
    // A write is seen, but in a routine with a `with` no record is surely not temporary.
    ("", "with Rec do V := 1; CurrPage.SaveRecord();", "unknown"),
    (
        "",
        "Rec.V := 1; while Flag do CurrPage.SaveRecord();",
        "yes",
    ),
    (
        "",
        "case Extra of 1: Rec.V := 1; end; CurrPage.SaveRecord();",
        "yes",
    ),
    (
        "",
        "Rec.V := 1;\n#if A\nexit;\n#endif\nCurrPage.SaveRecord();",
        "yes",
    ),
    // `Update` is a variable here, not the page's.
    (
        "",
        "Rec.V := 1; if Update then CurrPage.SaveRecord();",
        "yes",
    ),
    ("", "Rec.V := 1; CurrPage.Update(Flag);", "yes"),
    // `Update(false)` doesn't save. What a save after it does with a change isn't settled, an older or
    // a new one; without a change there is nothing to settle.
    (
        "",
        "Rec.V := 1; CurrPage.Update(false); CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; CurrPage.Update(false); Rec.V := 2; CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "CurrPage.Update(false); Rec.V := 2; CurrPage.SaveRecord();",
        "unknown",
    ),
    // A second change after a save is like the first.
    (
        "",
        "Rec.V := 1; CurrPage.SaveRecord(); Rec.V := 2; CurrPage.SaveRecord();",
        "yes",
    ),
    ("", "CurrPage.Update(false); CurrPage.SaveRecord();", "no"),
    ("", "Rec.Init(); CurrPage.Update();", "yes"),
    // This clears the key too ([`a_save_after_a_changed_key_is_undecided`]).
    ("", "Clear(Rec); CurrPage.Update();", "unknown"),
    // Another page's save leaves this page's change.
    (
        "",
        "Rec.V := 1; Runs.SaveRecord(); CurrPage.SaveRecord();",
        "yes",
    ),
    // A loop's body may not run.
    (
        "",
        "Rec.V := 1; while Flag do exit; CurrPage.SaveRecord();",
        "yes",
    ),
    (
        "",
        "for Extra := 1 to 2 do Rec.V := Extra; CurrPage.SaveRecord();",
        "yes",
    ),
    (
        "",
        "repeat if Flag then begin Rec.V := 1; continue; end; exit; until Flag; CurrPage.SaveRecord();",
        "yes",
    ),
    (
        "",
        "case true of Evaluate(Rec.V, '1'): CurrPage.SaveRecord(); end;",
        "yes",
    ),
    // No path with the change reaches the save.
    (
        "",
        "Rec.V := 1; case Extra of 1: exit; else exit; end; CurrPage.SaveRecord();",
        "no",
    ),
    // A read from the database may have taken the change back.
    (
        "",
        "Rec.V := 1; Rec.Find(); CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; if Get(1) then CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; if Rec.Next() = 0 then; CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "repeat CurrPage.SaveRecord(); Rec.V := 1; Rec.Find(); until Flag;",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; if Rec.FindFirst() then CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; if Rec.FindLast() then CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; if Rec.FindSet() then CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; Rec.GetBySystemId(Rec.SystemId); CurrPage.SaveRecord();",
        "unknown",
    ),
    // A loop's condition runs before the next round.
    (
        "",
        "repeat CurrPage.SaveRecord(); Rec.V := 1; until Rec.Next() = 0;",
        "unknown",
    ),
    (
        "",
        "while Rec.Next() <> 0 do begin CurrPage.SaveRecord(); Rec.V := 1; end;",
        "unknown",
    ),
    (
        "",
        "repeat CurrPage.SaveRecord(); until not Evaluate(Rec.V, '1');",
        "yes",
    ),
    // A `break` starts no other round, a `continue` goes through the condition.
    (
        "",
        "repeat if Flag then CurrPage.SaveRecord(); if Update then begin Rec.V := 1; break; end; until Flag;",
        "no",
    ),
    (
        "",
        "repeat Rec.V := 1; if Flag then continue; until Rec.Next() = 0; CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "repeat CurrPage.SaveRecord(); if Flag then begin Rec.V := 1; continue; end; until Flag;",
        "yes",
    ),
    // Also on one path only, or before another change: it may be another row then.
    (
        "",
        "Rec.V := 1; if Flag then Rec.Find(); CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; Rec.Find(); Rec.V := 2; CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.FindLast(); Rec.V := 1; CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "if Flag then Rec.FindLast() else Rec.V := 1; CurrPage.SaveRecord();",
        "unknown",
    ),
    // A save doesn't bring the first row back.
    (
        "",
        "Rec.FindLast(); CurrPage.SaveRecord(); Rec.V := 1; CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1; Other.Find(); CurrPage.SaveRecord();",
        "yes",
    ),
    ("", "Rec.Find(); CurrPage.SaveRecord();", "no"),
    // Nothing changed.
    ("", "CurrPage.SaveRecord();", "no"),
    // Which record of the two has the field isn't looked up.
    (
        "",
        "with Other do V := 1; CurrPage.SaveRecord();",
        "unknown",
    ),
    (
        "",
        "Rec.V := 1;\n#if A\nexit;\n#else\nexit;\n#endif\nCurrPage.SaveRecord();",
        "no",
    ),
    ("", "CurrPage.SaveRecord(); Rec.V := 1;", "no"),
    ("", "Rec.V := 1; CurrPage.Update(false);", "no"),
    (
        "",
        "if Flag then begin Rec.V := 1; exit; end; CurrPage.SaveRecord();",
        "no",
    ),
    // Not a field of the row.
    ("", "Other.V := 1; CurrPage.SaveRecord();", "no"),
    ("", "Extra := 1; CurrPage.SaveRecord();", "no"),
    ("", "Other.Validate(V, 1); CurrPage.SaveRecord();", "no"),
    ("", "Clear(Extra); CurrPage.SaveRecord();", "no"),
    // The page's own variable hides the field of that name.
    ("", "Txt := 'x'; CurrPage.SaveRecord();", "no"),
    // Another page saves its own row, whatever that is.
    ("", "Rec.V := 1; Runs.SaveRecord();", "unknown"),
    // A temporary row is no write to the table.
    (
        "SourceTableTemporary = true;",
        "Rec.V := 1; CurrPage.SaveRecord();",
        "no",
    ),
    (
        "SourceTable = \"PS Temp\";",
        "Rec.V := 1; CurrPage.SaveRecord();",
        "no",
    ),
    // Never measured (ENG-1133).
    (
        "PageType = API;",
        "Rec.V := 1; CurrPage.SaveRecord();",
        "no",
    ),
];

/// The source of a page's field, one of its triggers, the trigger's body, and whether it writes the
/// page's row.
const CONTROLS: &[(&str, &str, &str, &str)] = &[
    // The user's value is in the row and not saved while its control validates.
    ("Rec.V", "OnValidate", "CurrPage.SaveRecord();", "yes"),
    ("V", "OnValidate", "CurrPage.Update();", "yes"),
    ("Rec.V", "OnValidate", "CurrPage.Update(false);", "no"),
    (
        "Rec.V",
        "OnValidate",
        "CurrPage.Update(false); CurrPage.SaveRecord();",
        "unknown",
    ),
    // A variable's value is not in the row.
    ("Extra", "OnValidate", "CurrPage.SaveRecord();", "no"),
    // A click: BC saved a typed value when its field was left, before the trigger starts.
    ("Rec.V", "OnAssistEdit", "CurrPage.SaveRecord();", "no"),
    ("Rec.V", "OnDrillDown", "CurrPage.SaveRecord();", "no"),
    ("Rec.V", "OnAction", "CurrPage.SaveRecord();", "no"),
    // Unless the trigger itself sets a field.
    (
        "Rec.V",
        "OnDrillDown",
        "Rec.Txt := 'x'; CurrPage.SaveRecord();",
        "yes",
    ),
];

fn alsem(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn writes(dir: &std::path::Path, routine: &str, table: &str) -> String {
    let question = format!("writes-table:{table}");
    let out = alsem(dir, &["prove", ".", routine, &question, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let answer = v["payload"]["result"]["answer"].as_str();
    answer.unwrap().to_string()
}

fn project(code: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.json"), APP).unwrap();
    std::fs::write(dir.path().join("a.al"), code).unwrap();
    dir
}

/// Page `n` with the given property, the members of its field `A`, its action's body, and `Go`'s.
fn page(n: usize, own: &str, source: &str, field: &str, action: &str, go: &str) -> String {
    let row = if own.contains("SourceTable =") {
        ""
    } else {
        "SourceTable = \"PS Row\";"
    };
    format!(
        r#"
page {} "PS {n}"
{{
    {row}
    {own}
    layout {{ area(Content) {{ field(A; {source}) {{ {field} }} }} }}
    actions {{ area(Processing) {{ action(Act) {{ trigger OnAction() begin {action} end; }} action(Go) {{ trigger OnAction() begin {go} end; }} }} }}
    var
        Extra: Integer;
        Flag: Boolean;
        Other: Record "PS Row";
        Txt: Text[10];
        Runs: Page "PS Runs";
        Update: Boolean;
}}
"#,
        50110 + n
    )
}

#[test]
fn a_page_that_saves_a_changed_row_writes_it() {
    let mut code = SHARED.to_string();
    let mut asked = Vec::new();
    for (own, go, want) in CODE {
        let n = asked.len();
        code += &page(n, own, "Extra", "", "", go);
        asked.push((
            action(&format!("PS {n}"), "Go"),
            format!("{own} {go}"),
            want,
        ));
    }
    for (source, trigger, body, want) in CONTROLS {
        let n = asked.len();
        let member = if *trigger == "OnAction" {
            code += &page(n, "", source, "", body, "");
            "action(Act)"
        } else {
            let field = format!("trigger {trigger}() begin {body} end;");
            code += &page(n, "", source, &field, "", "");
            "A"
        };
        asked.push((
            format!(r#"Page "PS {n}".{member}::{trigger}"#),
            format!("{source} {trigger} {body}"),
            want,
        ));
    }
    let dir = project(&code);
    let mut wrong = Vec::new();
    for (routine, what, want) in asked {
        let table = ["PS Row", "PS Temp"][usize::from(what.contains("PS Temp"))];
        let got = writes(dir.path(), &routine, table);
        if got != *want {
            wrong.push(format!("{what}: {got}, not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const NO_COMMIT: &str = r#"version: 1
rules:
  - id: no-commit-in-actions
    title: "Page actions must not commit"
    severity: high
    when:
      root.kinds: page-action
      capability.op: commit
    onUnknown: fail-closed
    facts: any
"#;

/// A policy that forbids a Commit in an action passed, and `fingerprint` listed the action as
/// complete without one, when the Commit was behind the save. A harmless trigger still passes.
#[test]
fn policy_check_and_fingerprint_see_what_a_save_runs() {
    let commits = "codeunit 50100 \"PS Sub\"\n{\n    \
        [EventSubscriber(ObjectType::Table, Database::\"PS Row\", 'OnAfterModifyEvent', '', false, false)]\n    \
        local procedure Take(var Rec: Record \"PS Row\"; var xRec: Record \"PS Row\"; RunTrigger: Boolean) begin Commit(); end;\n}\n";
    let mut wrong = Vec::new();
    for (place, on_table, on_page, other, commit) in [
        ("the page", "", "Commit();", "", true),
        ("the table", "Commit();", "", "", true),
        ("a subscriber", "", "", commits, true),
        ("nowhere", "Rec.K := Rec.K;", "exit(true);", "", false),
    ] {
        for save in ["SaveRecord()", "Update()", "Update(true)"] {
            let dir = project(&format!(
                "table 50100 \"PS Row\"\n{{\n    fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} }}\n    \
                 trigger OnModify() begin {on_table} end;\n}}\n\
                 page 50100 \"PS Page\"\n{{\n    SourceTable = \"PS Row\";\n    \
                 actions {{ area(Processing) {{ action(Act) {{ trigger OnAction() begin Rec.V := 1; CurrPage.{save}; end; }} }} }}\n    \
                 trigger OnModifyRecord(): Boolean begin {on_page} end;\n}}\n{other}"
            ));
            std::fs::write(dir.path().join("own.yaml"), NO_COMMIT).unwrap();
            // A finding is exit 1.
            let check = Command::new(env!("CARGO_BIN_EXE_alsem"))
                .args(["policy", "check", ".", "--policy", "own.yaml"])
                .current_dir(dir.path())
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&check.stdout);
            assert!(text.contains("no-commit-in-actions: evaluated="), "{text}");
            if text.contains("No policy findings") == commit {
                wrong.push(format!("policy, Commit in {place}, {save}: {text}"));
            }
            let prints = alsem(dir.path(), &["fingerprint", "."]);
            let action = prints
                .split("\n\n")
                .find(|b| b.contains("page-action"))
                .unwrap_or_else(|| panic!("no action in {prints}"));
            if action.contains("commit") != commit {
                wrong.push(format!("fingerprint, Commit in {place}, {save}: {action}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An undecided save is partly known code: `policy check` passes it with `requireCoverage: partial`
/// and reports it with `complete`, unless `onUnknown` is `fail-open`. A save it follows is reported
/// each time.
#[test]
fn policy_check_passes_an_undecided_save_unless_the_rule_asks_for_complete_coverage() {
    let mut wrong = Vec::new();
    for (own, extension, decided) in [
        ("Rec.V := 1; CurrPage.SaveRecord();", "", true),
        (
            "Rec.V := 1; Rec.Modify(); CurrPage.SaveRecord();",
            "",
            false,
        ),
        (
            "Rec.V := 1; CurrPage.Update(false); CurrPage.SaveRecord();",
            "",
            false,
        ),
        ("", "OnBeforeValidate", false),
        ("", "OnAfterValidate", false),
    ] {
        let mut code = format!(
            "table 50100 \"PS Row\"\n{{\n    fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} }}\n    \
             trigger OnModify() begin Commit(); end;\n}}\n\
             page 50100 \"PS Page\"\n{{\n    SourceTable = \"PS Row\";\n    \
             layout {{ area(Content) {{ field(V; Rec.V) {{ }} }} }}\n    \
             actions {{ area(Processing) {{ action(Act) {{ trigger OnAction() begin {own} end; }} }} }}\n}}\n"
        );
        if !extension.is_empty() {
            code += &format!(
                "pageextension 50100 \"PS More\" extends \"PS Page\"\n{{\n    \
                 layout {{ modify(V) {{ trigger {extension}() begin CurrPage.SaveRecord(); end; }} }}\n}}\n"
            );
        }
        let dir = project(&code);
        for (coverage, on_unknown) in [
            ("partial", "fail-closed"),
            ("complete", "fail-closed"),
            ("complete", "fail-open"),
        ] {
            let policy = NO_COMMIT
                .replace("page-action", "trigger-page")
                .replace("fail-closed", on_unknown)
                + &format!("    requireCoverage: {coverage}\n");
            std::fs::write(dir.path().join("own.yaml"), policy).unwrap();
            let check = Command::new(env!("CARGO_BIN_EXE_alsem"))
                .args(["policy", "check", ".", "--policy", "own.yaml"])
                .current_dir(dir.path())
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&check.stdout);
            assert!(text.contains("no-commit-in-actions: evaluated="), "{text}");
            let reported = !text.contains("No policy findings");
            if reported != (decided || (coverage, on_unknown) == ("complete", "fail-closed")) {
                wrong.push(format!("{own}{extension}, {coverage} {on_unknown}: {text}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What `Go` does, whether it writes the page's row, and the procedure the answer names.
const CALLS: &[(&str, &str, &str)] = &[
    // A procedure of the table, called on the row.
    ("Rec.SetIt(); CurrPage.SaveRecord();", "unknown", "SetIt"),
    ("Rec.SetIt; CurrPage.Update();", "unknown", "SetIt"),
    (
        "this.Rec.SetIt(); CurrPage.SaveRecord();",
        "unknown",
        "SetIt",
    ),
    ("SetIt(); CurrPage.SaveRecord();", "unknown", "SetIt"),
    (
        "with Rec do SetIt(); CurrPage.SaveRecord();",
        "unknown",
        "SetIt",
    ),
    (
        "Rec.SetInExtension(); CurrPage.SaveRecord();",
        "unknown",
        "SetInExtension",
    ),
    (
        "if Rec.SetIt() then CurrPage.SaveRecord();",
        "unknown",
        "SetIt",
    ),
    (
        "repeat CurrPage.SaveRecord(); Rec.SetIt(); until Flag;",
        "unknown",
        "SetIt",
    ),
    // `Rec` or a field of it handed over as `var`, to a run too.
    ("Tools.Take(Rec); CurrPage.SaveRecord();", "unknown", "Take"),
    (
        "Tools.TakeField(1, Rec.V); CurrPage.SaveRecord();",
        "unknown",
        "TakeField",
    ),
    ("OnTake(Rec); CurrPage.SaveRecord();", "unknown", "OnTake"),
    (
        "Codeunit.Run(Codeunit::\"PS Runner\", Rec); CurrPage.SaveRecord();",
        "unknown",
        "Run",
    ),
    // A procedure of the page that surely does no more than set a field outside the key, but not one
    // that does so through another.
    ("Own(); CurrPage.SaveRecord();", "yes", ""),
    ("this.Own(); CurrPage.SaveRecord();", "yes", ""),
    ("Deep(); CurrPage.SaveRecord();", "unknown", "Deep"),
    // One that does more, on any way out.
    (
        "SetsKey(); Rec.V := 1; CurrPage.SaveRecord();",
        "unknown",
        "SetsKey",
    ),
    ("Rec.V := 1; Saves(); CurrPage.SaveRecord();", "unknown", ""),
    ("Through(); CurrPage.SaveRecord();", "unknown", "Through"),
    ("Leaves(Flag); CurrPage.SaveRecord();", "unknown", "Leaves"),
    (
        "CallsItself(); CurrPage.SaveRecord();",
        "unknown",
        "CallsItself",
    ),
    (
        "Page.RunModal(Page::\"PS List\", Rec); CurrPage.SaveRecord();",
        "unknown",
        "RunModal",
    ),
    // Also of an object without code, or one that isn't known.
    (
        "Page.RunModal(Page::\"PS Plain\", Rec); CurrPage.SaveRecord();",
        "unknown",
        "RunModal",
    ),
    (
        "Page.RunModal(0, Rec); CurrPage.SaveRecord();",
        "unknown",
        "RunModal",
    ),
    (
        "Report.Run(Report::\"PS Report\", false, false, Rec); CurrPage.SaveRecord();",
        "unknown",
        "Run",
    ),
    ("Runner.Run(Rec); CurrPage.SaveRecord();", "unknown", "Run"),
    ("I.Do(Rec); CurrPage.SaveRecord();", "unknown", "Do"),
    ("Missing.Do(Rec); CurrPage.SaveRecord();", "unknown", "Do"),
    // Without a receiver or parentheses.
    (
        "Tools.TakeField(1, V); CurrPage.SaveRecord();",
        "unknown",
        "TakeField",
    ),
    (
        "if Rec.SetIt then CurrPage.SaveRecord();",
        "unknown",
        "SetIt",
    ),
    // The table's own procedure, not the platform's method of the name.
    (
        "Rec.ClearMarks(); CurrPage.SaveRecord();",
        "unknown",
        "ClearMarks",
    ),
    // An event that hands over the page, whose public procedure changes the row.
    ("OnPage(); CurrPage.SaveRecord();", "unknown", "OnPage"),
    // A platform method that changes the row, a field of it, or the variable it is given.
    (
        "Rec.SetPosition(T); CurrPage.SaveRecord();",
        "unknown",
        "SetPosition",
    ),
    ("Rec.Copy(Other); CurrPage.SaveRecord();", "unknown", "Copy"),
    (
        "Rec.B.CreateOutStream(Out); CurrPage.SaveRecord();",
        "unknown",
        "CreateOutStream",
    ),
    (
        "Lister.GetRecord(Rec); CurrPage.SaveRecord();",
        "unknown",
        "GetRecord",
    ),
    (
        "Ref.SetTable(Rec); CurrPage.SaveRecord();",
        "unknown",
        "SetTable",
    ),
    (
        "Dict.Get(1, Rec.V); CurrPage.SaveRecord();",
        "unknown",
        "Get",
    ),
    // Gives the old value back in the third argument.
    (
        "Dict.Set(1, 5, Rec.V); CurrPage.SaveRecord();",
        "unknown",
        "Set",
    ),
    ("System.Clear(Rec.V); CurrPage.SaveRecord();", "yes", ""),
    (
        "System.Evaluate(Rec.V, T); CurrPage.SaveRecord();",
        "yes",
        "",
    ),
    // A call without parentheses, on whose result another is made.
    (
        "N := StrLen(Rec.SetAndGet.Trim()); CurrPage.SaveRecord();",
        "unknown",
        "SetAndGet",
    ),
    // The platform's method, where the table has a procedure of the name for other arguments.
    ("Init(); CurrPage.SaveRecord();", "unknown", ""),
    ("Rec.Init(1); CurrPage.SaveRecord();", "unknown", "Init"),
    // As above, where the platform's method would leave the fields alone.
    ("Rec.Count(1); CurrPage.SaveRecord();", "unknown", "Count"),
    (
        "Other.IsEmpty(Rec.V); CurrPage.SaveRecord();",
        "unknown",
        "IsEmpty",
    ),
    (
        "with Other do SetPosition(T); CurrPage.SaveRecord();",
        "no",
        "",
    ),
    // Another object's `Update` saves nothing.
    (
        "Rec.V := 1; with Window do Update(); CurrPage.SaveRecord();",
        "unknown",
        "",
    ),
    // A field comes before a variable of its name there.
    ("with Rec do W := 1; CurrPage.SaveRecord();", "unknown", ""),
    // The row as a whole, a loop's variable, and a field that may be the other record's.
    ("Rec := Other; CurrPage.SaveRecord();", "unknown", ""),
    (
        "for Rec.V := 1 to 2 do N := 1; CurrPage.SaveRecord();",
        "yes",
        "",
    ),
    (
        "with Other do Evaluate(V, T); CurrPage.SaveRecord();",
        "unknown",
        "",
    ),
    (
        "with Other do SetIt(); CurrPage.SaveRecord();",
        "unknown",
        "SetIt",
    ),
    // Only a call before the save is named.
    (
        "if Flag then Rec.SetIt(); CurrPage.SaveRecord(); Rec.SetInExtension();",
        "unknown",
        "SetIt",
    ),
    // The routine's own change doesn't settle it, before or after.
    (
        "Rec.SetIt(); Rec.V := 1; CurrPage.SaveRecord();",
        "unknown",
        "SetIt",
    ),
    (
        "Rec.V := 1; Rec.SetIt(); CurrPage.SaveRecord();",
        "unknown",
        "SetIt",
    ),
    (
        "Rec.Copy(Other); Rec.V := 1; CurrPage.SaveRecord();",
        "unknown",
        "Copy",
    ),
    // Calls that leave the row alone, beside a change.
    (
        "Rec.SetRange(V, 1); Harmless(); Rec.V := 1; Tools.Look(Rec); CurrPage.SaveRecord();",
        "yes",
        "",
    ),
    // None of these gets at the row.
    (
        "Page.RunModal(Page::\"PS List\", Other); CurrPage.SaveRecord();",
        "no",
        "",
    ),
    ("Tools.Look(Rec); CurrPage.SaveRecord();", "no", ""),
    (
        "Tools.LookAtField(1, Rec.V); CurrPage.SaveRecord();",
        "no",
        "",
    ),
    ("Tools.Take(Other); CurrPage.SaveRecord();", "no", ""),
    ("Other.SetIt(); CurrPage.SaveRecord();", "no", ""),
    // Platform methods that leave the fields alone.
    ("Lister.SetRecord(Rec); CurrPage.SaveRecord();", "no", ""),
    ("Ref.GetTable(Rec); CurrPage.SaveRecord();", "no", ""),
    (
        "Rec.B.CreateInStream(Ins); CurrPage.SaveRecord();",
        "no",
        "",
    ),
    (
        "Evaluate(N, Rec.T.ToUpper()); if Evaluate(N, Rec.T) then CurrPage.SaveRecord();",
        "no",
        "",
    ),
    (
        "with Other do SetRange(V, 1); CurrPage.SaveRecord();",
        "no",
        "",
    ),
    (
        "Rec.SetRange(V, 1); Message(Rec.TableCaption()); CurrPage.Update();",
        "no",
        "",
    ),
    (
        "if Dict.Get(Rec.K, N) then Message(Rec.SystemId); CurrPage.SaveRecord();",
        "no",
        "",
    ),
    // Values of the row that a record's own `Get`, and a run, only read.
    (
        "if Other.Get(Rec.K, Rec.V) then; CurrPage.SaveRecord();",
        "no",
        "",
    ),
    (
        "Page.RunModal(Page::\"PS List\", Other, Rec.V); CurrPage.SaveRecord();",
        "no",
        "",
    ),
    ("Rec.LoadFields(V); CurrPage.SaveRecord();", "no", ""),
    // A field with a method's name is read.
    ("N := Rec.TransferFields; CurrPage.SaveRecord();", "no", ""),
    // A setting of the record, no field.
    ("Rec.FilterGroup := 2; CurrPage.Update();", "no", ""),
    ("FilterGroup := 2; CurrPage.Update();", "no", ""),
    ("Harmless(); CurrPage.SaveRecord();", "no", ""),
    ("CurrPage.SaveRecord(); Rec.SetIt();", "no", ""),
];

/// A save after a called procedure that may have changed the row is undecided, and the answer names
/// the procedure; one after a call that can't have keeps its `no`.
#[test]
fn a_save_after_a_procedure_that_may_change_the_row_is_undecided() {
    let mut code = r#"
table 50100 "PS Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } field(3; T; Text[50]) { } field(4; B; Blob) { } field(5; W; Integer) { } field(6; TransferFields; Integer) { } }
    procedure SetIt(): Boolean begin V := 1; end;
    procedure ClearMarks() begin V := 1; end;
    procedure Init(A: Integer) begin V := A; end;
    procedure Count(A: Integer) begin V := A; end;
    procedure IsEmpty(var A: Integer) begin A := 1; end;
    procedure SetAndGet(): Text begin V := 1; end;
}
interface "PS Any" { procedure Do(var R: Record "PS Row"); }
tableextension 50100 "PS Row More" extends "PS Row"
{
    procedure SetInExtension() begin V := 1; end;
}
codeunit 50100 "PS Tools"
{
    procedure Take(var R: Record "PS Row") begin R.V := 1; end;
    procedure TakeField(A: Integer; var B: Integer) begin B := 1; end;
    procedure Look(R: Record "PS Row") begin R.V := 1; end;
    procedure LookAtField(var A: Integer; B: Integer) begin B := 1; end;
}
codeunit 50101 "PS Runner" { TableNo = "PS Row"; trigger OnRun() begin Rec.V := 1; end; }
report 50100 "PS Report" { dataset { dataitem(R; "PS Row") { } } trigger OnPreReport() begin end; }
page 50190 "PS List" { SourceTable = "PS Row"; trigger OnOpenPage() begin end; }
page 50191 "PS Plain" { SourceTable = "PS Row"; }
page 50192 "PS Base" { SourceTable = "PS Row"; procedure SetsRow() begin Rec.V := 1; end; procedure Update() begin end; }
pageextension 50192 "PS Base More" extends "PS Base"
{
    procedure Go() begin SetsRow(); CurrPage.SaveRecord(); end;
    trigger OnOpenPage() begin Rec.V := 1; Update(); CurrPage.SaveRecord(); end;
}
page 50193 "PS Quiet"
{
    SourceTable = "PS Row";
    procedure Go() begin OnQuiet(); CurrPage.SaveRecord(); end;
    [IntegrationEvent(true, false)]
    local procedure OnQuiet() begin end;
}
pageextension 50193 "PS Quiet More" extends "PS Quiet"
{
    procedure SetsRow() begin Rec.V := 1; end;
}
"#
    .to_string();
    for (n, (body, _, _)) in CALLS.iter().enumerate() {
        let missing = if body.contains("Missing") {
            "Missing: Codeunit \"PS Missing\";"
        } else {
            ""
        };
        code += &format!(
            r#"page {id} "PS P{n}"
{{
    SourceTable = "PS Row";
    actions {{ area(Processing) {{ action(Go) {{
    trigger OnAction()
    var
        Tools: Codeunit "PS Tools"; Runner: Codeunit "PS Runner"; {missing} I: Interface "PS Any";
        Lister: Page "PS List"; Other: Record "PS Row"; Ref: RecordRef; Dict: Dictionary of [Integer, Integer];
        Ins: InStream; Out: OutStream; N: Integer; W: Integer; Window: Dialog; Flag: Boolean;
    begin {body} end; }} }} }}
    local procedure Deep() begin Own(); end;
    local procedure SetsKey() begin Rec.K := 1; end;
    local procedure Saves() begin CurrPage.SaveRecord(); end;
    procedure Public() begin Rec.V := 1; end;
    [IntegrationEvent(true, false)]
    local procedure OnPage() begin end;
    local procedure Own() begin Rec.V := 1; end;
    local procedure Through() begin Rec.SetIt(); end;
    local procedure Leaves(Flag: Boolean) begin if Flag then begin Rec.V := 1; exit; end; CurrPage.SaveRecord(); end;
    local procedure CallsItself() begin CallsItself(); end;
    local procedure Harmless() begin Rec.SetRange(V, 1); end;
    [IntegrationEvent(false, false)]
    local procedure OnTake(var R: Record "PS Row") begin end;
}}
"#,
            id = 50100 + n
        );
    }
    let dir = project(&code);
    let mut wrong = Vec::new();
    let mut asked: Vec<_> = (CALLS.iter().enumerate())
        .map(|(n, row)| (action(&format!("PS P{n}"), "Go"), row))
        .collect();
    // An extension that calls its base page.
    asked.push((
        "PS Base More.Go".to_string(),
        &("SetsRow(); CurrPage.SaveRecord();", "unknown", "SetsRow"),
    ));
    // The base page's own `Update` saves nothing, and isn't read.
    asked.push((
        "PS Base More.OnOpenPage".to_string(),
        &(
            "Rec.V := 1; Update(); CurrPage.SaveRecord();",
            "unknown",
            "Update",
        ),
    ));
    // An event that hands over the page, whose extension has the procedure that changes the row.
    asked.push((
        "PS Quiet.Go".to_string(),
        &("OnQuiet(); CurrPage.SaveRecord();", "unknown", "OnQuiet"),
    ));
    for (routine, (body, want, by)) in asked {
        let out = alsem(
            dir.path(),
            &[
                "prove",
                ".",
                &routine,
                "writes-table:PS Row",
                "--format",
                "json",
            ],
        );
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let got = v["payload"]["result"]["answer"].as_str().unwrap();
        let named = format!("called before the save, {by} may change the row");
        if got != *want || (!by.is_empty() && !out.contains(&named)) {
            let why = &v["payload"]["result"];
            wrong.push(format!("{body}: {got}, not {want} by {by:?}: {why}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The page's table, what `Go` does, and whether the save is followed: after a change of the primary
/// key BC may run the rename triggers, the modify triggers or both.
const KEYS: &[(&str, &str, bool)] = &[
    ("PS Keyed", "Rec.V := 1; CurrPage.SaveRecord();", true),
    // One of a second key, and one of a table extension.
    ("PS Keyed", "Rec.S := 1; CurrPage.SaveRecord();", true),
    ("PS Keyed", "Rec.More := 1; CurrPage.SaveRecord();", true),
    // The row doesn't store these.
    ("PS Keyed", "Rec.Sum := 1; CurrPage.SaveRecord();", false),
    ("PS Keyed", "Rec.Limit := 1; CurrPage.SaveRecord();", false),
    (
        "PS Keyed",
        "Rec.MoreLimit := 1; CurrPage.SaveRecord();",
        false,
    ),
    // The page may show another row then.
    (
        "PS Keyed",
        "CurrPage.SetRecord(Other); Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.V := 1; CurrPage.SetTableView(Other); CurrPage.SaveRecord();",
        false,
    ),
    // Not so with these, or on another page.
    (
        "PS Keyed",
        "CurrPage.SetSelectionFilter(Other); CurrPage.Editable(false); Typed.SetRecord(Other); Rec.V := 1; CurrPage.SaveRecord();",
        true,
    ),
    // The stored row may be gone or another then.
    (
        "PS Keyed",
        "Rec.DeleteAll(); Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.V := 1; Rec.ModifyAll(S, 1); CurrPage.SaveRecord();",
        false,
    ),
    // The row where it isn't looked for.
    (
        "PS Keyed",
        "(Flag ? Rec : Other).K := 3; Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.V := 1; (Flag ? Other : (Rec)).Validate(K, 1); CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Other := Rec; Rec.V := Flag ? Rec.S : Other.S; CurrPage.SaveRecord();",
        true,
    ),
    ("PS Keyed", "Rec.Init(); CurrPage.SaveRecord();", true),
    (
        "PS Keyed",
        "Rec.TransferFields(Other, false); CurrPage.SaveRecord();",
        true,
    ),
    ("PS Keyed", "Rec.K := 1; CurrPage.SaveRecord();", false),
    ("PS Keyed", "K := 1; CurrPage.Update();", false),
    // Its other field, in any way.
    ("PS Keyed", "Rec.L := 'x'; CurrPage.SaveRecord();", false),
    (
        "PS Keyed",
        "Rec.\"l\"[1] := 'x'; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.Validate(L, 'x'); CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Evaluate(Rec.L, 'x'); CurrPage.SaveRecord();",
        false,
    ),
    ("PS Keyed", "Clear(Rec); CurrPage.SaveRecord();", false),
    (
        "PS Keyed",
        "Rec.TransferFields(Other); CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.TransferFields(Other, true); CurrPage.SaveRecord();",
        false,
    ),
    // Another change beside it settles nothing, nor does a write, a read or `Update(false)`.
    (
        "PS Keyed",
        "Rec.K := 1; Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.V := 1; Rec.K := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "if Flag then Rec.K := 1 else Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec := Other; Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.K := 1; if Rec.Find() then; Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    (
        "PS Keyed",
        "Rec.K := 1; CurrPage.Update(false); Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    // No key declared: the first field, and the one with the lowest number.
    ("PS No Key", "Rec.First := 1; CurrPage.SaveRecord();", false),
    ("PS No Key", "Rec.Low := 1; CurrPage.SaveRecord();", false),
    ("PS No Key", "Rec.V := 1; CurrPage.SaveRecord();", true),
    // Another key in another build.
    ("PS Key In Arm", "Rec.V := 1; CurrPage.SaveRecord();", false),
    // No key declared, and another first field in another build.
    (
        "PS Fields In Arm",
        "Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
    // A key of a field that isn't there.
    (
        "PS Key Of Others",
        "Rec.V := 1; CurrPage.SaveRecord();",
        false,
    ),
];

#[test]
fn a_save_after_a_changed_key_is_undecided() {
    let on_change = "trigger OnModify() var M: Record \"PS In Modify\"; begin M.Insert(); end;\n    \
                     trigger OnRename() var M: Record \"PS In Rename\"; begin M.Insert(); end;";
    let mut code = format!(
        r#"
table 50100 "PS Keyed"
{{
    fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} field(3; L; Code[10]) {{ }} field(4; S; Integer) {{ }} field(5; Sum; Integer) {{ FieldClass = FlowField; CalcFormula = count("PS No Key"); }} field(6; Limit; Integer) {{ FieldClass = FlowFilter; }} }}
    keys {{ key(PK; K, L) {{ }} key(Second; S) {{ }} }}
    {on_change}
}}
tableextension 50100 "PS Keyed More" extends "PS Keyed" {{ fields {{ field(50100; More; Integer) {{ }} field(50101; MoreLimit; Integer) {{ FieldClass = FlowFilter; }} }} }}
table 50101 "PS No Key"
{{
    fields {{ field(5; First; Integer) {{ }} field(2; Low; Integer) {{ }} field(9; V; Integer) {{ }} }}
    {on_change}
}}
table 50102 "PS Key In Arm"
{{
    fields {{ field(1; K; Integer) {{ }} field(2; L; Integer) {{ }} field(3; V; Integer) {{ }} }}
    keys
    {{
#if A
        key(PK; K) {{ }}
#else
        key(PK; L) {{ }}
#endif
    }}
    {on_change}
}}
table 50105 "PS Fields In Arm"
{{
    fields
    {{
#if A
        field(1; K; Integer) {{ }}
#endif
        field(2; L; Integer) {{ }}
        field(3; V; Integer) {{ }}
    }}
    {on_change}
}}
table 50106 "PS Key Of Others"
{{
    fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} }}
    keys {{ key(PK; Other) {{ }} }}
    {on_change}
}}
table 50103 "PS In Modify" {{ fields {{ field(1; K; Integer) {{ }} }} }}
table 50104 "PS In Rename" {{ fields {{ field(1; K; Integer) {{ }} }} }}
page 50100 "PS Typed"
{{
    SourceTable = "PS Keyed";
    layout
    {{
        area(Content)
        {{
            field(InKey; Rec.L) {{ trigger OnValidate() begin CurrPage.Update(); end; }}
            field(NotInKey; Rec.V) {{ trigger OnValidate() begin CurrPage.Update(); end; }}
            field(NotStored; Rec.Limit) {{ trigger OnValidate() begin CurrPage.Update(); end; }}
        }}
    }}
    procedure InProcedure() begin Rec.V := 1; CurrPage.SaveRecord(); end;
    trigger OnOpenPage() begin Rec.V := 1; CurrPage.SaveRecord(); end;
    trigger OnNewRecord(BelowxRec: Boolean) begin Rec.V := 1; CurrPage.SaveRecord(); end;
    trigger OnInsertRecord(Below: Boolean): Boolean begin Rec.V := 1; CurrPage.SaveRecord(); end;
    trigger OnDeleteRecord(): Boolean begin Rec.V := 1; CurrPage.SaveRecord(); end;
}}
"#
    );
    let mut asked = vec![
        ("PS Typed.InKey::OnValidate".to_string(), "PS Keyed", false),
        (
            "PS Typed.NotInKey::OnValidate".to_string(),
            "PS Keyed",
            true,
        ),
        (
            "PS Typed.NotStored::OnValidate".to_string(),
            "PS Keyed",
            false,
        ),
        // Whoever calls it may have changed the key.
        ("PS Typed.InProcedure".to_string(), "PS Keyed", false),
        // In a trigger of the page the row may be new, not loaded yet or on its way out.
        ("PS Typed.OnOpenPage".to_string(), "PS Keyed", false),
        ("PS Typed.OnNewRecord".to_string(), "PS Keyed", false),
        ("PS Typed.OnInsertRecord".to_string(), "PS Keyed", false),
        ("PS Typed.OnDeleteRecord".to_string(), "PS Keyed", false),
    ];
    let typed = asked.len();
    for (n, (table, body, followed)) in KEYS.iter().enumerate() {
        code += &format!(
            "page {} \"PS P{n}\"\n{{\n    SourceTable = \"{table}\";\n    \
             actions {{ area(Processing) {{ action(Go) {{ trigger OnAction() var Other: Record \"{table}\"; Typed: Page \"PS Typed\"; Flag: Boolean; begin {body} end; }} }} }}\n}}\n",
            50101 + n
        );
        asked.push((action(&format!("PS P{n}"), "Go"), table, *followed));
    }
    let dir = project(&code);
    let mut wrong = Vec::new();
    for (n, (routine, own, followed)) in asked.iter().enumerate() {
        for (table, if_followed) in [
            (*own, "yes"),
            ("PS In Modify", "yes"),
            ("PS In Rename", "no"),
        ] {
            let body = n.checked_sub(typed).map_or("", |n| KEYS[n].1);
            let want = match *followed {
                true => if_followed,
                // `DeleteAll` and `ModifyAll` write the table themselves.
                false if table == *own && body.contains("All(") => "yes",
                false => "unknown",
            };
            let got = writes(dir.path(), routine, table);
            if got != want {
                wrong.push(format!(
                    "{routine} {body} writes {table}: {got}, not {want}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What the `OnValidate` of the table field `V` does, and whether it surely does no more to the row
/// than read it and set fields outside the key `K`. `Loud`'s own `OnValidate` is a `Modify()`.
const FIELD_TRIGGERS: &[(&str, bool)] = &[
    ("W := 1; Rec.W += 2;", true),
    ("TestField(K); Rec.CalcFields(W); FieldError(K);", true),
    ("if W <> xRec.W then Validate(W, 0);", true),
    ("case V of 1: W := K; else W := Other.K; end;", true),
    (
        "if GuiAllowed() then if not Confirm('?') then Error('');",
        true,
    ),
    ("Other.SetRange(W, V); Other.K := 2; Other := Rec;", true),
    ("W := Tools.Look(V); N := 1; Tools.Take(Other);", true),
    (
        "while N < 3 do N += 1; for N := 1 to 2 do W := N; exit;",
        true,
    ),
    // The key.
    ("K := 1;", false),
    ("Rec.\"k\" := 1;", false),
    ("Rec.Validate(K, 1);", false),
    ("for K := 1 to 2 do W := 1;", false),
    ("Clear(K);", false),
    ("Tools.TakeField(K);", false),
    // The row as a whole.
    ("Rec := Other;", false),
    ("Clear(Rec);", false),
    ("Tools.Take(Rec);", false),
    ("Rec.TransferFields(Other);", false),
    ("this.Own();", false),
    ("(N = 1 ? Rec : Other).K := 1;", false),
    // The database, in the table field's own trigger or behind another one.
    ("DeleteAll();", false),
    ("Rec.ModifyAll(W, 1);", false),
    ("Modify();", false),
    ("Modify;", false),
    ("if Rec.Modify then;", false),
    ("if Modify then;", false),
    ("Rec.Get(1);", false),
    ("if W = 1 then begin W := 2; Find(); end;", false),
    ("Validate(Loud, 1);", false),
    ("Validate(Through, 1);", false),
    // A procedure of the table.
    ("Own();", false),
    ("Rec.Own();", false),
    ("Own;", false),
    ("W := NewNo;", false),
    // On one path, in one build, and where a name may be another record's.
    ("repeat N += 1; if N = 2 then K := 1; until N = 3;", false),
    ("#if A\nModify();\n#endif\nW := 1;", false),
    ("with Other do W := 1;", false),
];

/// The table field's own `OnValidate` runs before the one of the page's control, and inside a
/// `Validate`: a save after it is followed only if that trigger is read and plain.
#[test]
fn a_validated_value_counts_where_the_fields_own_trigger_is_plain() {
    let table = |n: usize, body: &str| {
        format!(
            r#"
table {id} "PS T{n}"
{{
    fields
    {{
        field(1; K; Integer) {{ }}
        field(2; V; Integer) {{ trigger OnValidate() var Other: Record "PS T{n}"; Tools: Codeunit "PS Tools {n}"; N: Integer; begin {body} end; }}
        field(3; W; Integer) {{ trigger OnValidate() begin TestField(V); end; }}
        field(4; Loud; Integer) {{ trigger OnValidate() begin Modify(); end; }}
        field(5; Through; Integer) {{ trigger OnValidate() begin Validate(Loud); end; }}
    }}
    keys {{ key(PK; K) {{ }} }}
    procedure Own() begin K := 1; end;
    procedure NewNo(): Integer begin K := 1; exit(1); end;
    trigger OnModify() var X: Record "PS W{n}"; begin X.Insert(); end;
}}
table {written} "PS W{n}" {{ fields {{ field(1; K; Integer) {{ }} }} }}
codeunit {id} "PS Tools {n}"
{{
    procedure Look(A: Integer): Integer begin exit(A); end;
    procedure Take(var R: Record "PS T{n}") begin R.K := 1; end;
    procedure TakeField(var A: Integer) begin A := 1; end;
}}
page {id} "PS P{n}"
{{
    SourceTable = "PS T{n}";
    layout {{ area(Content) {{ field(A; Rec.V) {{ trigger OnValidate() begin CurrPage.SaveRecord(); end; }} }} }}
    actions
    {{
        area(Processing)
        {{
            action(Set) {{ trigger OnAction() begin Rec.Validate(V, 1); CurrPage.SaveRecord(); end; }}
            action(Plain) {{ trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; }}
        }}
    }}
}}
"#,
            id = 50100 + n,
            written = 50400 + n
        )
    };
    let mut code = String::new();
    let mut asked: Vec<(usize, &str, bool, bool)> = Vec::new();
    for (body, plain) in FIELD_TRIGGERS {
        code += &table(asked.len(), body);
        asked.push((asked.len(), *body, *plain, *plain));
    }
    // Other code that gets the row: what it is, and whether a typed value and one from `Validate`
    // still count.
    for (what, more, typed, set) in [
        (
            "a table extension's trigger",
            "tableextension 50100 \"PS X\" extends \"PS T@\" { fields { modify(V) { trigger OnAfterValidate() begin end; } } }",
            false,
            false,
        ),
        (
            "a subscriber to the field",
            "codeunit 50200 \"PS S\" { [EventSubscriber(ObjectType::Table, Database::\"PS T@\", 'OnAfterValidateEvent', 'V', false, false)] local procedure S(var Rec: Record \"PS T@\"; var xRec: Record \"PS T@\"; CurrFieldNo: Integer) begin end; }",
            false,
            false,
        ),
        (
            "a page extension's trigger",
            "pageextension 50100 \"PS X\" extends \"PS P@\" { layout { modify(A) { trigger OnBeforeValidate() begin end; } } }",
            false,
            true,
        ),
        (
            "a subscriber to the control",
            "codeunit 50200 \"PS S\" { [EventSubscriber(ObjectType::Page, Page::\"PS P@\", 'OnBeforeValidateEvent', 'A', false, false)] local procedure S(var Rec: Record \"PS T@\"; var xRec: Record \"PS T@\") begin end; }",
            false,
            true,
        ),
        (
            "a page extension's action",
            "pageextension 50100 \"PS X\" extends \"PS P@\" { actions { modify(Set) { trigger OnBeforeAction() begin end; } } }",
            true,
            false,
        ),
        (
            "a subscriber to the action",
            "codeunit 50200 \"PS S\" { [EventSubscriber(ObjectType::Page, Page::\"PS P@\", 'OnBeforeActionEvent', 'Set', false, false)] local procedure S(var Rec: Record \"PS T@\") begin end; }",
            true,
            false,
        ),
        // It runs after the control's own `OnValidate`.
        (
            "a page extension's later trigger",
            "pageextension 50100 \"PS X\" extends \"PS P@\" { layout { modify(A) { trigger OnAfterValidate() begin end; } } }",
            true,
            true,
        ),
    ] {
        let n = asked.len();
        code += &table(n, "");
        let id = format!(" {} \"PS X{n}\"", 50100 + n);
        code += &(more.replace('@', &n.to_string()))
            .replace(" 50100 \"PS X\"", &id)
            .replace(" 50200 \"PS S\"", &format!(" {} \"PS S{n}\"", 50200 + n));
        asked.push((n, what, typed, set));
    }
    // A field of an extension, with a trigger there and without one.
    code += r#"
table 50300 "PS Base" { fields { field(1; K; Integer) { } } }
tableextension 50300 "PS Quiet Field" extends "PS Base" { fields { field(50300; V; Integer) { } } }
page 50300 "PS On Quiet" { SourceTable = "PS Base"; actions { area(Processing) { action(Set) { trigger OnAction() begin Rec.Validate(V, 1); CurrPage.SaveRecord(); end; } } } }
table 50301 "PS Base 2" { fields { field(1; K; Integer) { } } }
tableextension 50301 "PS Loud Field" extends "PS Base 2" { fields { field(50300; V; Integer) { trigger OnValidate() begin end; } } }
page 50301 "PS On Loud" { SourceTable = "PS Base 2"; actions { area(Processing) { action(Set) { trigger OnAction() begin Rec.Validate(V, 1); CurrPage.SaveRecord(); end; } } } }
"#;
    let mut questions = vec![
        (
            "PS On Quiet.Set::OnAction".into(),
            "PS Base".into(),
            "",
            true,
        ),
        (
            "PS On Loud.Set::OnAction".into(),
            "PS Base 2".into(),
            "",
            false,
        ),
    ];
    for (n, what, typed, set) in asked {
        for (routine, counts) in [
            ("A::OnValidate", typed),
            ("Set::OnAction", set),
            // One before any action of the page counts for each.
            ("Plain::OnAction", !what.ends_with("action")),
        ] {
            questions.push((
                format!("PS P{n}.{routine}"),
                // Only the table's `OnModify` writes it, which a `Modify()` in code doesn't run.
                format!("PS W{n}"),
                what,
                counts,
            ));
        }
    }
    let dir = project(&code);
    let mut wrong = Vec::new();
    for (routine, table, what, counts) in questions {
        let want = if counts { "yes" } else { "unknown" };
        let got = writes(dir.path(), &routine, &table);
        if got != want {
            wrong.push(format!("{routine} {what}: {got}, not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_save_runs_the_triggers_and_subscribers_of_page_and_table() {
    let dir = project(SHARED);
    let mut wrong = Vec::new();
    for (routine, want) in [
        ("PS Runs.Changed::OnAssistEdit", "yes"),
        ("PS Extends.Outside::OnAction", "yes"),
        // What the caller of a procedure did to the row isn't known, and so neither is what the call
        // of one does.
        ("PS Runs.InProcedure", "unknown"),
        ("Caller", "unknown"),
        // Whether a save after the code's own `Modify` runs the triggers isn't settled, of a new
        // change neither.
        ("Stored", "unknown"),
        ("StoredAndRead", "unknown"),
        ("StoredAndSet", "unknown"),
        ("StoredThenSet", "unknown"),
        ("RenamedAndSet", "unknown"),
        // Every way out of the loop has stored it.
        ("StoredInALoop", "unknown"),
        // Nor is it settled after the code's other writes.
        ("Inserted", "unknown"),
        ("Renamed", "unknown"),
        ("Deleted", "unknown"),
        // Without a change before them: the triggers and subscribers they run get the row.
        ("OnlyStored", "unknown"),
        ("OnlyInserted", "unknown"),
        ("OnlyRenamed", "unknown"),
        ("OnlyDeleted", "unknown"),
        ("PS Runs.OnClosePage", "no"),
    ] {
        let routine = &match routine.contains('.') {
            true => routine.to_string(),
            false => action("PS Runs", routine),
        };
        for table in [
            "PS Loud",
            "PS In Page",
            "PS In Extension",
            "PS In Table",
            "PS In Table Sub",
            "PS In Page Sub",
        ] {
            // The code's own call writes the row, and a `Modify()` raises the event.
            let own = match table {
                "PS Loud" => {
                    want == "unknown"
                        && !["(Caller)", "InProcedure"]
                            .iter()
                            .any(|p| routine.contains(p))
                }
                "PS In Table Sub" => want == "unknown" && routine.contains("Stored"),
                _ => false,
            };
            let want = if own { "yes" } else { want };
            let got = writes(dir.path(), routine, table);
            if got != want {
                wrong.push(format!("{routine} writes {table}: {got}, not {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // An undecided save says so in its own words.
    let read = alsem(
        dir.path(),
        &[
            "prove",
            ".",
            &action("PS Runs", "Read"),
            "may-commit",
            "--format",
            "json",
        ],
    );
    assert!(
        read.contains("a page saves its row here, and whether the row has an unsaved change"),
        "{read}"
    );
    // The code after the save runs with the write open, if there was one.
    for (routine, want) in [
        ("PS Mark.AfterChanged", "yes"),
        ("PS Mark.AfterSame", "no"),
        ("PS Mark.AfterRead", "unknown"),
        ("PS Mark.AfterCall", "unknown"),
        // The first save left nothing for the second, and a `Commit` stands between them.
        ("PS Mark.AfterTwo", "no"),
        ("PS Mark.AfterLoops", "no"),
        // Nor do `Update()` and `Update(true)`.
        ("PS Mark.AfterUpdated", "no"),
        // The first may have been `Update(false)`, which leaves the change for the second.
        ("PS Mark.AfterMaybe", "unknown"),
    ] {
        let ask = "callers-have-pending-writes";
        let args = ["prove", ".", routine, ask, "--format", "json"];
        let out = alsem(dir.path(), &[&args[..], &["--no-dependents"]].concat());
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["payload"]["result"]["answer"], want, "{routine}: {out}");
    }
    // `alsem graph` has the same calls, each only as one that may run.
    let graph = alsem(dir.path(), &["graph", "."]);
    let rows: Vec<serde_json::Value> = graph
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let name = |id: &serde_json::Value| {
        let node = rows
            .iter()
            .find(|r| r["t"] == "node" && r["v"]["id"] == *id);
        let v = &node.unwrap()["v"];
        format!(
            "{}.{}",
            v["objectName"].as_str().unwrap(),
            v["memberName"].as_str().unwrap_or("")
        )
    };
    let mut runs: Vec<String> = rows
        .iter()
        .filter(|r| r["t"] == "edge")
        .map(|r| &r["v"])
        .filter(|e| {
            let caller = name(&e["caller"]);
            ["OnAssistEdit", "OnClosePage"]
                .iter()
                .any(|t| caller.ends_with(t))
        })
        .map(|e| {
            let sure = e["confidence"].as_str().unwrap();
            format!("{} > {}: {sure}", name(&e["caller"]), name(&e["callee"]))
        })
        .collect();
    runs.sort();
    assert_eq!(
        runs,
        [
            "PS Runs.OnAssistEdit > PS Extends.OnModifyRecord: OverApprox",
            "PS Runs.OnAssistEdit > PS Loud.OnAfterModifyEvent: OverApprox",
            "PS Runs.OnAssistEdit > PS Loud.OnModify: OverApprox",
            "PS Runs.OnAssistEdit > PS Mark.AfterChanged: Resolved",
            "PS Runs.OnAssistEdit > PS Runs.OnModifyRecord: OverApprox",
            "PS Runs.OnAssistEdit > PS Runs.OnModifyRecordEvent: OverApprox",
            "PS Runs.OnClosePage > PS Mark.AfterSame: Resolved",
        ]
    );
}

/// Extensions of a page with temporary rows, with a protected variable named as a field, and with a
/// control of the extension's own; and a page whose table is not loaded.
#[test]
fn a_save_in_an_extension_or_on_an_unknown_table() {
    let dir = project(
        r#"
table 50100 "PS Row" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } }
page 50100 "PS Scratch" { SourceTable = "PS Row"; SourceTableTemporary = true; }
pageextension 50100 "PS On Scratch" extends "PS Scratch"
{
    actions { addlast(Processing) { action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; } } }
}
page 50101 "PS Base" { SourceTable = "PS Row"; protected var V: Integer; }
pageextension 50101 "PS On Base" extends "PS Base"
{
    layout { addlast(Content) { field(Mine; Rec.V) { trigger OnValidate() begin CurrPage.Update(); end; } } }
    procedure Hidden() begin V := 1; CurrPage.SaveRecord(); end;
}
page 50102 "PS Lost"
{
    SourceTable = "PS Not There";
    trigger OnOpenPage() begin Rec.V := 1; CurrPage.SaveRecord(); end;
    procedure Same() begin CurrPage.SaveRecord(); end;
}
page 50103 "PS Clean"
{
    SourceTable = "PS Row";
    layout { area(Content) { field(K; Rec.K) { } field(V; Rec.V) { } field(Search; Search) { trigger OnAfterLookup(Selected: RecordRef) begin Rec.V := 1; CurrPage.SaveRecord(); end; } } }
    actions { area(Processing) { action(Post) { trigger OnAction() begin Rec.Delete(); end; } action(Look) { } } }
    procedure Own(Rec: Record "PS Row" temporary) begin Rec.V := 1; CurrPage.SaveRecord(); end;
    var Search: Integer;
}
pageextension 50103 "PS On Clean" extends "PS Clean"
{
    layout
    {
        modify(K) { trigger OnBeforeValidate() begin CurrPage.Update(); end; }
        modify(V)
        {
            trigger OnAfterValidate() begin CurrPage.Update(); end;
            trigger OnAssistEdit() begin Rec.V := 1; CurrPage.Update(); end;
        }
        modify(Search) { trigger OnAfterValidate() begin CurrPage.Update(); end; }
    }
    actions
    {
        modify(Post) { trigger OnAfterAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; }
        modify(Look) { trigger OnAfterAction() begin CurrPage.SaveRecord(); end; }
    }
}
table 50101 "PS Busy"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    procedure Update() begin end;
}
page 50104 "PS On Busy"
{
    SourceTable = "PS Busy";
    trigger OnOpenPage() begin V := 1; Update(); CurrPage.SaveRecord(); end;
}
table 50102 "PS Temp"
{
    TableType = Temporary;
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
}
page 50105 "PS On Temp"
{
    SourceTable = "PS Temp";
    actions { area(Processing) { action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); AfterTemp(); end; } } }
    procedure AfterTemp() begin end;
}
pageextension 50105 "PS More Temp" extends "PS On Temp"
{
    actions { addlast(Processing) { action(More) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; } } }
}
table 50103 "PS Commits"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } field(3; W; Integer) { } }
    trigger OnModify() begin Commit(); end;
}
page 50106 "PS With"
{
    SourceTable = "PS Commits";
    actions
    {
        area(Processing)
        {
            action(Row) { trigger OnAction() begin with Rec do W := 1; CurrPage.SaveRecord(); end; }
            action(RowNotVariable) { trigger OnAction() begin with Rec do V := 1; CurrPage.SaveRecord(); end; }
            action(Another) { trigger OnAction() var Other: Record "PS Commits"; begin with Other do W := 1; CurrPage.SaveRecord(); end; }
            action(NotThePage) { trigger OnAction() var Window: Dialog; begin Rec.W := 1; with Window do Update(); CurrPage.SaveRecord(); end; }
        }
    }
    var V: Integer;
}
"#,
    );
    let mut wrong = Vec::new();
    let writes_row = "writes-table:PS Row";
    for (routine, question, want) in [
        ("PS On Scratch.Go::OnAction", writes_row, "no"),
        ("PS On Base.Mine::OnValidate", writes_row, "yes"),
        ("PS On Base.Hidden", writes_row, "no"),
        // A page extension's trigger on a typed value: not settled, whatever the control's name.
        ("PS On Clean.K::OnBeforeValidate", writes_row, "unknown"),
        ("PS On Clean.V::OnAfterValidate", writes_row, "unknown"),
        ("PS On Clean.Search::OnAfterValidate", writes_row, "unknown"),
        (
            "PS On Clean.Search::OnAfterValidate",
            "may-commit",
            "unknown",
        ),
        // The base page's trigger, or another one, comes first and may have done anything to the row.
        ("PS On Clean.Post::OnAfterAction", writes_row, "unknown"),
        ("PS On Clean.V::OnAssistEdit", writes_row, "unknown"),
        ("PS Clean.Search::OnAfterLookup", writes_row, "unknown"),
        ("PS On Clean.Look::OnAfterAction", writes_row, "no"),
        ("PS Lost.OnOpenPage", writes_row, "unknown"),
        ("PS Lost.OnOpenPage", "may-commit", "unknown"),
        ("PS Lost.Same", writes_row, "no"),
        ("PS Clean.Own", writes_row, "no"),
        // The table's own `Update` saves nothing, and isn't read.
        ("PS On Busy.OnOpenPage", "writes-table:PS Busy", "unknown"),
        ("PS On Temp.AfterTemp", "callers-have-pending-writes", "no"),
        // The base page's row is temporary, so what its extension saves is too.
        ("PS More Temp.More::OnAction", "writes-table:PS Temp", "no"),
        // In a `with`, by what the save runs: whether it writes is `unknown` for all of these.
        ("PS With.Row::OnAction", "may-commit", "yes"),
        // The field comes before the page's variable of its name.
        ("PS With.RowNotVariable::OnAction", "may-commit", "yes"),
        // Which record of the two has the field isn't looked up.
        ("PS With.Another::OnAction", "may-commit", "unknown"),
        // Not the page's `Update`, which would be a sure save, nor a method that is known.
        ("PS With.NotThePage::OnAction", "may-commit", "unknown"),
    ] {
        let ask = ["prove", ".", routine, question, "--format", "json"];
        // Another app may call a public procedure with a write pending.
        let alone: &[&str] = match question {
            "callers-have-pending-writes" => &["--no-dependents"],
            _ => &[],
        };
        let out = alsem(dir.path(), &[&ask[..], alone].concat());
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let got = &v["payload"]["result"]["answer"];
        if got != want {
            wrong.push(format!("{routine} {question}: {got}, not {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A save that may do nothing blocks `commit-between` where it can run between the two places, and
/// anywhere else below the routine: what it runs may run A, commit and run B (ENG-1198).
#[test]
fn an_undecided_save_blocks_commit_between() {
    let mut wrong = Vec::new();
    let save = "Rec.V := 1; Rec.Find(); CurrPage.SaveRecord();";
    for (before, between, last, want) in [
        ("", save, "Log.Modify();", "unknown"),
        (save, "", "Log.Modify();", "unknown"),
        ("CurrPage.SaveRecord();", "", "Log.Modify();", "no"),
        ("", "CurrPage.SaveRecord();", "Log.Modify();", "no"),
        ("", save, "MaybeB(false);", "unknown"),
        ("", "", "MaybeB(false);", "no"),
    ] {
        let b = if last == "Log.Modify();" { 9 } else { 14 };
        let dir = project(&format!(
            r#"page 50100 "PS Page"
{{
    SourceTable = "PS Row";
    procedure Go()
    begin
        {before}
        Log.Insert();
        {between}
        {last}
    end;
    procedure MaybeB(F: Boolean)
    begin
        if F then
            Log.Modify();
    end;
    var Log: Record "PS Log";
}}
table 50100 "PS Row" {{ fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} }} }}
table 50101 "PS Log" {{ fields {{ field(1; K; Integer) {{ }} }} }}
"#
        ));
        let (a, b) = ("a.al:7".to_string(), format!("a.al:{b}"));
        let ask = ["prove", ".", "PS Page.Go", "commit-between"];
        let places = ["--after", &a, "--before", &b, "--format", "json"];
        let out = alsem(dir.path(), &[&ask[..], &places].concat());
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let result = &v["payload"]["result"];
        let said = result.to_string().contains("page-save-undecided");
        if result["answer"] != want || said != (want == "unknown") {
            wrong.push(format!(
                "{before} | {between} | {last}: {result}, not {want}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A page saves the row it shows: no "modify without a load" finding, unlike code's own `Modify`.
#[test]
fn a_save_is_no_modify_without_a_load() {
    let dir = project(
        r#"
table 50100 "PS Row" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } }
page 50100 "PS Page"
{
    SourceTable = "PS Row";
    actions { area(Processing) { action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.Update(); end; } } }
    trigger OnClosePage() var Own: Record "PS Row"; begin Own.V := 1; Own.Modify(); end;
}
"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", ".", "--format", "json"])
        .args(["--detector", "d11-modify-without-get"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let found: Vec<&str> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
        .collect();
    assert_eq!(found, ["OnClosePage"]);
}

/// What a page's save runs before it writes has no write open from it: the page's own code, the
/// "before" event and the table's trigger. Measured in a web client. Only the "after" event has.
#[test]
fn a_save_is_an_open_write_only_for_the_after_event() {
    let save = "Rec.V := 1; CurrPage.SaveRecord();";
    let log = "Log.Insert();";
    let mut wrong = Vec::new();
    let after_log = &format!("{log} {save}");
    let (y, n, u) = ("yes", "no", "unknown");
    // The action's code, what the page's trigger does first, what a subscriber to the page's event
    // does, and the answers for the page's trigger, the "before" event, the table's trigger, the
    // table extension's `OnAfterModify` and the "after" event. An event's is `no` for none: code
    // that isn't read raises it.
    for (go, page, sub, want) in [
        (save, "", "", [n, u, n, u, y]),
        // A write before the save is open in all of them.
        (after_log, "", "", [y; 5]),
        (&format!("{log} Commit(); {save}"), "", "", [n, u, n, u, y]),
        // The page's trigger wrote before the others ran, and is open in what it calls next.
        (save, log, "", [y, u, u, u, y]),
        // Or it may have committed what was open.
        (after_log, "Commit();", "", [n, u, u, u, y]),
        // The subscriber may have run before the page's trigger too.
        (save, "", log, [u, u, u, u, y]),
        (after_log, "", "Commit();", [u, u, u, u, y]),
        // The save of an earlier pass may still be open.
        (
            &format!("repeat {save} until Flag;"),
            "",
            "",
            [u, u, u, u, y],
        ),
        (
            &format!("repeat {save} Commit(); until Flag;"),
            "",
            "",
            [n, u, n, u, y],
        ),
        // A temporary row is no write in the database.
        (&format!("{save} // temporary"), "", "", [n, u, n, n, u]),
        (
            &format!("{after_log} // temporary"),
            "Commit();",
            "",
            [n, u, u, u, u],
        ),
        // The extension's `Commit` ends the save's write before the "after" event.
        (
            &format!("{save} // extension commits"),
            "",
            "",
            [n, u, n, u, u],
        ),
        (
            &format!("{after_log} // extension commits"),
            "",
            "",
            [y, y, y, y, u],
        ),
        // The save by code alone would be `no` up to the table's trigger, which writes after its call. But a
        // user may save this page too: then the table's `OnModify` is the code that writes, and ENG-344
        // doesn't use the order inside a user's save. For that trigger itself its own write is not open yet.
        // No `OnValidate` writes in any row of this table.
        (&format!("{save} // table writes"), "", "", [u, u, n, u, y]),
        // Code's own `Modify` is no page save.
        ("Rec.Modify(true);", "", "", [n, y, y, y, y]),
    ] {
        let temporary = go.contains("temporary");
        let table = if go.contains("table writes") { log } else { "" };
        let extension = if go.contains("extension commits") {
            "Commit();"
        } else {
            ""
        };
        let dir = project(&format!(
            r#"
table 50100 "PS Row"
{{
    fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} }}
    trigger OnInsert() var M: Codeunit "PS Mark"; begin M.TableInsert(); end;
    trigger OnModify() var M: Codeunit "PS Mark"; Log: Record "PS Log"; begin M.InTable(); {table} end;
}}
tableextension 50100 "PS More" extends "PS Row"
{{
    trigger OnAfterModify() var M: Codeunit "PS Mark"; begin M.InExtension(); {extension} end;
}}
table 50101 "PS Log" {{ fields {{ field(1; K; Integer) {{ }} }} }}
codeunit 50100 "PS Mark"
{{
    procedure InPage() begin end;
    procedure InBefore() begin end;
    procedure InTable() begin end;
    procedure InExtension() begin end;
    procedure InAfter() begin end;
    procedure TableInsert() begin end;
    procedure InsertEvent() begin end;

    [EventSubscriber(ObjectType::Table, Database::"PS Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure Inserted(var Rec: Record "PS Row"; RunTrigger: Boolean)
    begin
        InsertEvent();
    end;

    [EventSubscriber(ObjectType::Table, Database::"PS Row", 'OnBeforeModifyEvent', '', false, false)]
    local procedure Before(var Rec: Record "PS Row"; var xRec: Record "PS Row"; RunTrigger: Boolean)
    begin
        InBefore();
    end;

    [EventSubscriber(ObjectType::Table, Database::"PS Row", 'OnAfterModifyEvent', '', false, false)]
    local procedure After(var Rec: Record "PS Row"; var xRec: Record "PS Row"; RunTrigger: Boolean)
    begin
        InAfter();
    end;

    [EventSubscriber(ObjectType::Page, Page::"PS Page", 'OnModifyRecordEvent', '', false, false)]
    local procedure PageSub(var Rec: Record "PS Row"; var xRec: Record "PS Row"; var AllowModify: Boolean)
    var
        Log: Record "PS Log";
    begin
        {sub}
    end;
}}
page 50100 "PS Page"
{{
    SourceTable = "PS Row";
    SourceTableTemporary = {temporary};
    actions
    {{
        area(Processing)
        {{
            action(Go)
            {{
                trigger OnAction()
                begin
                    {go}
                end;
            }}
        }}
    }}
    var
        M: Codeunit "PS Mark";
        Log: Record "PS Log";
        Flag: Boolean;
    trigger OnModifyRecord(): Boolean begin {page} M.InPage(); end;
}}
"#
        ));
        // While a package is missing, a `Commit()` in a table extension may be a procedure nobody read.
        if go.contains("extension commits") {
            let app = APP.replace(r#""platform":"27.0.0.0","#, "");
            assert_ne!(app, APP);
            std::fs::write(dir.path().join("app.json"), app).unwrap();
        }
        // A save by code is a modify: it runs nothing of an insert. A user's save may be an insert, and
        // ENG-344 counts what a modify runs with it: the code that writes is the page's `OnModifyRecord`
        // (`page`), the subscriber to its event (`sub`) or the table's `OnModify` (`table`).
        let insert = if [page, sub, table].contains(&log) {
            u
        } else {
            n
        };
        let rows = ["InPage", "InBefore", "InTable", "InExtension", "InAfter"].into_iter();
        for (routine, want) in rows
            .zip(want)
            .chain([("TableInsert", insert), ("InsertEvent", u)])
        {
            let out = alsem(
                dir.path(),
                &[
                    "prove",
                    ".",
                    &format!("PS Mark.{routine}"),
                    "callers-have-pending-writes",
                    "--no-dependents",
                    "--format",
                    "json",
                ],
            );
            let v: serde_json::Value = serde_json::from_str(&out).unwrap();
            let got = &v["payload"]["result"]["answer"];
            if got != want {
                wrong.push(format!(
                    "{go} / {page} / {sub} / {routine}: {got}, not {want}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Code that runs in its own transaction fails with a write open. A save that may do nothing is no
/// finding, in the routine itself or behind a call.
#[test]
fn an_undecided_save_is_no_pending_write_finding() {
    let run = "if Codeunit.Run(Codeunit::\"PS Work\") then;";
    let dir = project(&format!(
        r#"
table 50100 "PS Row" {{ fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} }} }}
codeunit 50100 "PS Work" {{ trigger OnRun() begin end; }}
page 50100 "PS Page"
{{
    SourceTable = "PS Row";
    actions {{ area(Processing) {{ action(Go) {{ trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); {run} end; }} }} }}
    trigger OnClosePage() begin Rec.V := 1; Rec.Find(); CurrPage.SaveRecord(); {run} end;
    procedure Behind() begin Save(); {run} end;
    local procedure Save() begin Rec.V := 1; Rec.Find(); CurrPage.SaveRecord(); end;
}}
"#
    ));
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", ".", "--format", "json"])
        .args(["--detector", "d50-checked-run-implicit-commit"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let found: Vec<&str> = v["payload"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["primaryLocation"]["routineName"].as_str().unwrap())
        .collect();
    assert_eq!(found, ["OnAction"]);
}

/// The triggers of a page and a table in a dependency run too: read where its code is loaded, else
/// no `no`.
#[test]
fn a_save_follows_a_dependencys_triggers() {
    let own = r#"
table 50100 "PS Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() begin end;
}
page 50100 "PS Of Dependency"
{
    SourceTable = "Dep Row";
    actions
    {
        area(Processing)
        {
            action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; }
            action(InKey) { trigger OnAction() begin Rec.W := 1; CurrPage.SaveRecord(); end; }
            action(Flow) { trigger OnAction() begin Rec.F := 1; CurrPage.SaveRecord(); end; }
            action(Validated) { trigger OnAction() begin Rec.Validate(V, 1); CurrPage.SaveRecord(); end; }
            action(Extended) { trigger OnAction() begin Rec.X := 1; CurrPage.SaveRecord(); end; }
        }
    }
}
table 50101 "PS Row Above" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } }
codeunit 50101 "PS After"
{
    [EventSubscriber(ObjectType::Table, Database::"PS Row Above", 'OnAfterModifyEvent', '', false, false)]
    local procedure RowSaved(var Rec: Record "PS Row Above"; var xRec: Record "PS Row Above"; RunTrigger: Boolean)
    begin
    end;
}
page 50105 "PS Row Extended"
{
    SourceTable = "PS Row Above";
    actions
    {
        area(Processing)
        {
            action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; }
            action(Validated) { trigger OnAction() begin Rec.Validate(V, 1); CurrPage.SaveRecord(); end; }
        }
    }
}
page 50103 "PS Of No Key"
{
    SourceTable = "Dep No Key";
    actions
    {
        area(Processing)
        {
            action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; }
            action(First) { trigger OnAction() begin Rec.First := 1; CurrPage.SaveRecord(); end; }
            action(Low) { trigger OnAction() begin Rec.Low := 1; CurrPage.SaveRecord(); end; }
        }
    }
}
page 50104 "PS Extended Above"
{
    SourceTable = "PS Row";
    actions { area(Processing) { action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; } } }
}
pageextension 50101 "PS On Dependency" extends "Dep Page"
{
    actions { addlast(Processing) { action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; } } }
}
pageextension 50102 "PS On Bare" extends "Dep Bare Page"
{
    actions { addlast(Processing) { action(Go) { trigger OnAction() begin Rec.V := 1; CurrPage.SaveRecord(); end; } } }
}
"#;
    let source = r#"codeunit 10 "Dep Lib" { procedure Outer() begin end; }
table 11 "Dep Log" { fields { field(1; K; Integer) { } } }
table 12 "Dep Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } field(3; W; Integer) { } field(4; F; Integer) { FieldClass = FlowFilter; } }
    keys { key(PK; K, W) { } }
    trigger OnModify() var M: Codeunit "Dep Mark"; begin M.Mark(); end;
}
tableextension 16 "Dep More" extends "Dep Row" { fields { field(60; X; Integer) { } } }
table 14 "Dep No Key" { fields { field(5; First; Integer) { } field(2; Low; Integer) { } field(9; V; Integer) { } } }
table 13 "Dep Plain" { fields { field(1; K; Integer) { } field(2; V; Integer) { } } }
page 12 "Dep Page"
{
    SourceTable = "Dep Plain";
    trigger OnModifyRecord(): Boolean var M: Codeunit "Dep Mark"; begin M.Mark(); end;
}
codeunit 12 "Dep Mark" { procedure Mark() var L: Record "Dep Log"; begin L.Insert(); end; }
"#;
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":12,"Name":"Dep Row","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}},{{"Id":2,"Name":"V","TypeDefinition":{{"Name":"Integer"}}}},{{"Id":3,"Name":"W","TypeDefinition":{{"Name":"Integer"}}}},{{"Id":4,"Name":"F","TypeDefinition":{{"Name":"Integer"}},"Properties":[{{"Name":"FieldClass","Value":"FlowFilter"}}]}}],"Keys":[{{"Name":"PK","FieldNames":["K","W"]}}]}},{{"Id":14,"Name":"Dep No Key","Fields":[{{"Id":5,"Name":"First","TypeDefinition":{{"Name":"Integer"}}}},{{"Id":2,"Name":"Low","TypeDefinition":{{"Name":"Integer"}}}},{{"Id":9,"Name":"V","TypeDefinition":{{"Name":"Integer"}}}}]}}],"Pages":[{{"Id":12,"Name":"Dep Page","Properties":[{{"Name":"SourceTable","Value":"Dep Row"}}]}},{{"Id":13,"Name":"Dep Bare Page","Properties":[{{"Name":"SourceTable","Value":"PS Row"}}]}}],"PageExtensions":[{{"Id":15,"Name":"Dep Beside","TargetObject":"Dep Bare Page"}}],"TableExtensions":[{{"Id":16,"Name":"Dep More","TargetObject":"Dep Row","Fields":[{{"Id":60,"Name":"X","TypeDefinition":{{"Name":"Integer"}}}}]}}],"AppId":"{}","Name":"XBase","Publisher":"probe","Version":"1.0.0.0"}}"#,
        dd::DEP_GUID
    );
    let ask = |dir: &std::path::Path, routine: &str, question: &str| {
        let out = alsem(dir, &["prove", ".", routine, question, "--format", "json"]);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        v["payload"]["result"]["answer"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let loaded = tempfile::tempdir().unwrap();
    dd::write_own_lib(loaded.path(), own, source);
    let opaque = tempfile::tempdir().unwrap();
    dd::write_workspace(opaque.path(), own);
    crate::symbol_app::write_symbol_app(
        &opaque.path().join(".alpackages").join(dd::DEP_APP_FILE),
        dd::DEP_GUID,
        "XBase",
        "1.0.0.0",
        &symbols,
    );
    // An app without source that extends a page and a table of the workspace.
    const ABOVE: &str = "cccc7070-0000-0000-0000-000000000070";
    crate::symbol_app::write_source_app(
        &opaque.path().join(".alpackages/probe_Above_1.0.0.0.app"),
        ABOVE,
        "Above",
        "1.0.0.0",
        &format!(
            r#"{{"RuntimeVersion":"13.0","PageExtensions":[{{"Id":70100,"Name":"Above","TargetObject":"PS Extended Above"}}],"TableExtensions":[{{"Id":70101,"Name":"Above Row","TargetObject":"PS Row Above"}}],"AppId":"{ABOVE}","Name":"Above","Publisher":"probe","Version":"1.0.0.0"}}"#
        ),
        &[],
        &format!(
            r#"<Dependencies><Dependency Id="{}" Name="Ws70" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#,
            dd::WS_GUID
        ),
    );
    for routine in [
        "PS Of Dependency.Go::OnAction",
        "PS On Dependency.Go::OnAction",
    ] {
        assert_eq!(
            ask(loaded.path(), routine, "writes-table:Dep Log"),
            "yes",
            "{routine}"
        );
        assert_eq!(
            ask(opaque.path(), routine, "writes-table:PS Row"),
            "unknown",
            "{routine}"
        );
    }
    // The table's symbols name its key too, but not what a field's `OnValidate` does.
    for (routine, table, in_source, in_symbols) in [
        ("PS Of Dependency.Go", "Dep Row", "yes", "yes"),
        ("PS Of Dependency.InKey", "Dep Row", "unknown", "unknown"),
        ("PS Of Dependency.Flow", "Dep Row", "unknown", "unknown"),
        ("PS Of Dependency.Validated", "Dep Row", "yes", "unknown"),
        // An extension's field is never in the key.
        ("PS Of Dependency.Extended", "Dep Row", "yes", "yes"),
        // The extension may have an `OnAfterValidate`.
        ("PS Row Extended.Go", "PS Row Above", "yes", "yes"),
        (
            "PS Row Extended.Validated",
            "PS Row Above",
            "yes",
            "unknown",
        ),
        ("PS Of No Key.Go", "Dep No Key", "yes", "yes"),
        ("PS Of No Key.First", "Dep No Key", "unknown", "unknown"),
        ("PS Of No Key.Low", "Dep No Key", "unknown", "unknown"),
        // The extension may have an `OnBeforeAction`.
        ("PS Extended Above.Go", "PS Row", "yes", "unknown"),
    ] {
        let routine = &format!("{routine}::OnAction");
        let question = format!("writes-table:{table}");
        for (dir, want) in [(&loaded, in_source), (&opaque, in_symbols)] {
            let got = ask(dir.path(), routine, &question);
            assert_eq!(got, want, "{routine} in {dir:?}");
        }
    }
    // The page alone is not loaded (its table's code is), so its triggers may do anything. The action is
    // the workspace's, which `Dep Beside` can't see.
    let bare = ask(opaque.path(), "PS On Bare.Go::OnAction", "may-commit");
    assert_eq!(bare, "unknown");
    let bare = ask(
        opaque.path(),
        "PS On Bare.Go::OnAction",
        "writes-table:PS Row",
    );
    assert_eq!(bare, "yes");
    // The unseen trigger comes before the table's, and may write; an unseen extension's may commit
    // before the "after" event.
    for (dir, routine, want) in [
        (&opaque, "PS Row.OnModify", "unknown"),
        (&opaque, "PS After.RowSaved", "unknown"),
        (&loaded, "PS After.RowSaved", "yes"),
    ] {
        let args = ["prove", ".", routine, "callers-have-pending-writes"];
        let rest = ["--no-dependents", "--format", "json"];
        let out = alsem(dir.path(), &[&args[..], &rest].concat());
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["payload"]["result"]["answer"], want, "{out}");
        let unseen = out.contains("may run code that is not loaded first");
        assert_eq!(unseen, want == "unknown", "{out}");
    }
}

/// A commit that the page's trigger makes only through a configured workflow may have ended the
/// write that was open before the save.
#[test]
fn a_save_after_a_commit_by_a_configured_workflow_is_unknown() {
    let roots = "codeunit 52910 \"WF Roots\"\n{";
    let page = r#"
table 52950 "PS Row"
{
    fields { field(1; K; Integer) { } field(2; V; Integer) { } }
    trigger OnModify() var M: Codeunit "PS Mark"; begin M.InTable(); end;
}
codeunit 52950 "PS Mark" { procedure InTable() begin end; }
page 52950 "PS Page"
{
    SourceTable = "PS Row";
    actions { area(Processing) { action(Go) { trigger OnAction() var L: Record "WF Side Log"; begin L.Insert(); Rec.V := 1; CurrPage.SaveRecord(); end; } } }
    trigger OnModifyRecord(): Boolean var Roots: Codeunit "WF Roots"; begin Roots.ArmRoot(); end;
}
"#;
    let (_dir, ws) =
        crate::cli_eng762_configured_readers::edited(&[(roots, &format!("{page}{roots}"))]);
    let args = ["prove", &ws, "PS Mark.InTable"];
    let rest = [
        "callers-have-pending-writes",
        "--no-dependents",
        "--format",
        "json",
    ];
    let out = crate::cli_eng762_configured_readers::alsem(&[&args[..], &rest].concat());
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["payload"]["result"]["answer"], "unknown", "{out}");
}
