//! Writes a program as AL. Each place is one trigger that calls one procedure, and the procedure holds the
//! place's code: so every question about a place is a question about that procedure.
//! Fields have long names: validate events of a one-letter field never reach their subscribers.

use crate::program::{Kind, Place, Program, Way};

pub const APP_JSON: &str = r#"{
  "id": "11670000-0000-0000-0000-000000000001",
  "name": "Reference Check", "publisher": "Reference", "version": "1.0.0.0",
  "platform": "28.0.0.0", "runtime": "15.0", "target": "OnPrem",
  "idRanges": [{ "from": 50000, "to": 299999 }], "dependencies": []
}"#;

/// The procedure of a place in program number `n`.
pub fn routine(n: usize, place: Place) -> String {
    format!("P{n}{place:?}")
}

/// One file with all objects of the program. Nothing in it can be reached from outside but by the page.
pub fn al(n: usize, program: &Program, places: &[Place]) -> String {
    use Place::*;
    let places = places.iter().copied().filter(|p| !program.way.omits(*p));
    let places: Vec<Place> = places.collect();
    let has = |place| places.contains(&place);
    let call = |place| format!("Logic.{}();", routine(n, place));
    // A trigger of the tables or the page, left out when the list doesn't know its place.
    let trigger = |head: &str, place, end: &str| {
        let on_page = Place::on_page(place);
        let call = if on_page {
            format!("{}();", routine(n, place))
        } else {
            call(place)
        };
        if has(place) {
            format!("    trigger {head} begin {call}{end} end;\n")
        } else {
            String::new()
        }
    };
    let subscriber = |event: &str, field: &str, args: &str, place| {
        if !has(place) {
            return String::new();
        }
        let name = routine(n, place);
        format!(
            "    [EventSubscriber(ObjectType::Table, Database::\"P{n} Row\", '{event}', '{field}', false, false)]\n    local procedure On{name}({args}) begin {name}(); end;\n"
        )
    };
    let procedures = |on_page: bool| -> String {
        let here = |p: &&Place| p.on_page() == on_page && **p != CheckedCodeunit;
        let places = places.iter().filter(here);
        places.map(|p| procedure(n, program, *p)).collect()
    };

    let rec = format!("var Rec: Record \"P{n} Row\"");
    let xrec = format!("{rec}; var xRec: Record \"P{n} Row\"");
    let one = format!("{rec}; RunTrigger: Boolean");
    let two = format!("{xrec}; RunTrigger: Boolean");
    let validate = format!("{xrec}; CurrFieldNo: Integer");
    let subscribers = [
        subscriber("OnBeforeInsertEvent", "", &one, InsertBefore),
        subscriber("OnAfterInsertEvent", "", &one, InsertAfter),
        subscriber("OnBeforeModifyEvent", "", &two, ModifyBefore),
        subscriber("OnAfterModifyEvent", "", &two, ModifyAfter),
        subscriber("OnBeforeDeleteEvent", "", &one, DeleteBefore),
        subscriber("OnAfterDeleteEvent", "", &one, DeleteAfter),
        subscriber("OnBeforeRenameEvent", "", &two, RenameBefore),
        subscriber("OnAfterRenameEvent", "", &two, RenameAfter),
        subscriber("OnBeforeValidateEvent", "Row Key", &validate, KeyBefore),
        subscriber("OnAfterValidateEvent", "Row Key", &validate, KeyAfter),
        subscriber("OnBeforeValidateEvent", "Row Value", &validate, ValueBefore),
        subscriber("OnAfterValidateEvent", "Row Value", &validate, ValueAfter),
    ]
    .concat();
    let table_triggers = [
        trigger("OnInsert()", InsertTable, ""),
        trigger("OnModify()", ModifyTable, ""),
        trigger("OnDelete()", DeleteTable, ""),
        trigger("OnRename()", RenameTable, ""),
    ]
    .concat();
    let extension_triggers = [
        trigger("OnBeforeInsert()", InsertExtBefore, ""),
        trigger("OnAfterInsert()", InsertExtAfter, ""),
        trigger("OnBeforeModify()", ModifyExtBefore, ""),
        trigger("OnAfterModify()", ModifyExtAfter, ""),
        trigger("OnBeforeDelete()", DeleteExtBefore, ""),
        trigger("OnAfterDelete()", DeleteExtAfter, ""),
        trigger("OnBeforeRename()", RenameExtBefore, ""),
        trigger("OnAfterRename()", RenameExtAfter, ""),
    ]
    .concat();
    let page_triggers = [
        trigger("OnInit()", OnInit, ""),
        trigger("OnOpenPage()", OpenPage, ""),
        trigger("OnAfterGetRecord()", RowRead, ""),
        trigger("OnAfterGetCurrRecord()", CurrentRowRead, ""),
        trigger("OnNewRecord(BelowxRec: Boolean)", NewRecord, ""),
        trigger(
            "OnInsertRecord(BelowxRec: Boolean): Boolean",
            InsertRecord,
            " exit(true);",
        ),
        trigger("OnModifyRecord(): Boolean", ModifyRecord, " exit(true);"),
        trigger("OnDeleteRecord(): Boolean", DeleteRecord, " exit(true);"),
        trigger(
            "OnQueryClosePage(CloseAction: Action): Boolean",
            QueryClose,
            " exit(true);",
        ),
        trigger("OnClosePage()", ClosePage, ""),
    ]
    .concat();
    let key_trigger = trigger("OnValidate()", KeyTable, "");
    let value_trigger = trigger("OnValidate()", ValueTable, "");
    let shown = if has(RowExpression) {
        format!(
            "                field(Shown; {}()) {{ ApplicationArea = All; }}\n",
            routine(n, RowExpression)
        )
    } else {
        String::new()
    };
    let [row, mark, switch] = [0, 1, 2].map(|i| 50000 + 3 * n + i);
    let key_control = trigger("OnValidate()", KeyValidate, "");
    let value_control = trigger("OnValidate()", ValueValidate, "");
    let on_action = trigger("OnAction()", Action, "");
    let (kind, group) = match program.way {
        Way::ServiceCard => ("Card", "group"),
        Way::ServiceHeader => ("API", "repeater"),
        _ => ("List", "repeater"),
    };
    let is_lines = program.way == Way::ServiceHeader;
    let (header, link_field, link_key) = if is_lines {
        (
            header(n),
            "        field(3; \"Head Key\"; Integer) { }\n",
            "\"Head Key\", ",
        )
    } else {
        (String::new(), "", "")
    };
    let settings = if is_lines {
        api_settings(&format!("line{n}"))
    } else {
        "    ApplicationArea = All;\n    UsageCategory = Lists;\n".to_string()
    };
    let id = if is_lines { API_ID } else { "" };
    // The API page was logged without actions.
    let actions = if is_lines {
        String::new()
    } else {
        format!(
            r#"    actions
    {{
        area(Processing)
        {{
            action(DoIt)
            {{
                ApplicationArea = All;
{on_action}            }}
        }}
    }}
"#
        )
    };
    format!(
        r#"table {row} "P{n} Row"
{{
    Access = Internal;
    fields
    {{
        field(1; "Row Key"; Integer)
        {{
{key_trigger}        }}
        field(2; "Row Value"; Integer)
        {{
{value_trigger}        }}
{link_field}    }}
    keys {{ key(PK; {link_key}"Row Key") {{ }} }}
    var Logic: Codeunit "P{n} Logic";
{table_triggers}}}
tableextension {row} "P{n} Row Ext" extends "P{n} Row"
{{
    var Logic: Codeunit "P{n} Logic";
{extension_triggers}}}
table {mark} "P{n} Mark"
{{
    Access = Internal;
    fields {{ field(1; "Entry No."; Integer) {{ AutoIncrement = true; }} }}
    keys {{ key(PK; "Entry No.") {{ }} }}
}}
table {switch} "P{n} Switch"
{{
    Access = Internal;
    fields {{ field(1; "Switch Key"; Integer) {{ }} field(2; "Is On"; Boolean) {{ }} }}
    keys {{ key(PK; "Switch Key") {{ }} }}
}}
codeunit {row} "P{n} Logic"
{{
    Access = Internal;
    procedure P{n}IsOn(): Boolean
    var Switch: Record "P{n} Switch";
    begin if Switch.Get(0) then exit(Switch."Is On"); exit(false); end;
{logic}{subscribers}}}
codeunit {mark} "P{n} Checked"
{{
    Access = Internal;
    trigger OnRun() begin {checked_name}(); end;
{checked}    var Logic: Codeunit "P{n} Logic";
}}
page {row} "P{n} Page"
{{
    PageType = {kind};
    SourceTable = "P{n} Row";
    Extensible = false;
{settings}    layout
    {{
        area(Content)
        {{
            {group}(Rows)
            {{
{id}                field(RowKey; Rec."Row Key")
                {{
                    ApplicationArea = All;
{key_control}                }}
                field(RowValue; Rec."Row Value")
                {{
                    ApplicationArea = All;
{value_control}                }}
{shown}            }}
        }}
    }}
{actions}    var Logic: Codeunit "P{n} Logic";
{page_triggers}{page_code}}}
{header}"#,
        logic = procedures(false),
        checked_name = routine(n, CheckedCodeunit),
        checked = procedure(n, program, CheckedCodeunit),
        page_code = procedures(true),
    )
}

const API_ID: &str = "                field(id; Rec.SystemId) { ApplicationArea = All; }\n";

fn api_settings(entity: &str) -> String {
    format!(
        r#"    APIPublisher = 'reference';
    APIGroup = 'check';
    APIVersion = 'v1.0';
    EntityName = '{entity}';
    EntitySetName = '{entity}s';
    ODataKeyFields = SystemId;
    DelayedInsert = true;
"#
    )
}

/// The header's table and its API page, without any trigger, with the program's page as the lines part.
fn header(n: usize) -> String {
    let settings = api_settings(&format!("head{n}"));
    // Behind the numbers of all programs' other objects.
    let id = 250000 + n;
    format!(
        r#"table {id} "P{n} Head"
{{
    Access = Internal;
    fields {{ field(1; "Head Key"; Integer) {{ }} }}
    keys {{ key(PK; "Head Key") {{ }} }}
}}
page {id} "P{n} Head Page"
{{
    PageType = API;
    SourceTable = "P{n} Head";
    Extensible = false;
{settings}    layout
    {{
        area(Content)
        {{
            repeater(Rows)
            {{
{API_ID}                field(HeadKey; Rec."Head Key") {{ ApplicationArea = All; }}
                part(Lines; "P{n} Page")
                {{
                    EntityName = 'line{n}';
                    EntitySetName = 'line{n}s';
                    SubPageLink = "Head Key" = field("Head Key");
                }}
            }}
        }}
    }}
}}
"#
    )
}

/// Publishes the program's page as a web service, for the programs that need it. An API page is one already.
pub fn web_service(n: usize, program: &Program) -> Option<String> {
    let page = 50000 + 3 * n;
    let publish = program.way.is_service() && program.way != Way::ServiceHeader;
    publish.then(|| {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<ExportedData>
  <TenantWebServiceCollection>
    <TenantWebService>
      <ObjectType>Page</ObjectType>
      <ObjectID>{page}</ObjectID>
      <ServiceName>P{n}Service</ServiceName>
      <Published>true</Published>
    </TenantWebService>
  </TenantWebServiceCollection>
</ExportedData>
"#
        )
    })
}

fn procedure(n: usize, program: &Program, place: Place) -> String {
    let logic = if place.on_page() || place == Place::CheckedCodeunit {
        "Logic."
    } else {
        ""
    };
    let first = format!("{logic}{}();", routine(n, Place::First));
    let mut lines = String::new();
    for s in program.at(place) {
        let text = match s.kind {
            Kind::Write => "Mark.Init(); Mark.\"Entry No.\" := 0; Mark.Insert();".to_string(),
            Kind::WriteTemp => {
                "TempMark.Init(); TempMark.\"Entry No.\" := 0; if TempMark.Insert() then;"
                    .to_string()
            }
            Kind::Commit => "Commit();".to_string(),
            Kind::CheckedRun => format!("if Codeunit.Run(Codeunit::\"P{n} Checked\") then;"),
            Kind::Call => first.clone(),
            Kind::Exit => "exit;".to_string(),
            Kind::Change => "Rec.\"Row Value\" := 7;".to_string(),
            Kind::Save => "CurrPage.SaveRecord();".to_string(),
            Kind::Close => "CurrPage.Close();".to_string(),
        };
        lines += &if s.guarded {
            format!("        if {logic}P{n}IsOn() then begin {text} end;\n")
        } else {
            format!("        {text}\n")
        };
    }
    match place {
        Place::Action => lines += &format!("        {first}\n"),
        Place::First => lines += &format!("        {}();\n", routine(n, Place::Second)),
        _ => {}
    }
    let has = |kind| program.at(place).any(|s| s.kind == kind);
    let mut vars = String::new();
    if has(Kind::Write) {
        vars += &format!("        Mark: Record \"P{n} Mark\";\n");
    }
    if has(Kind::WriteTemp) {
        vars += &format!("        TempMark: Record \"P{n} Mark\" temporary;\n");
    }
    if !vars.is_empty() {
        vars = format!("    var\n{vars}");
    }
    let local = if place.on_page() { "local " } else { "" };
    let result = if place == Place::RowExpression {
        ": Integer"
    } else {
        ""
    };
    format!(
        "    {local}procedure {}(){result}\n{vars}    begin\n{lines}    end;\n",
        routine(n, place)
    )
}
