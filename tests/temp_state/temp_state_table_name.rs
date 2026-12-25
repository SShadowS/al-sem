//! ENG-970: only the `temporary` keyword makes a declared record temporary, never the word in its
//! table's name.

use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-000000000970";

/// The known temp state of `R` (`op` runs on it) in a procedure declared as `header`.
fn known(header: &str, op: &str) -> Option<bool> {
    let src = format!(
        r#"
table 50970 "Temporary Import Line"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
}}
table 50971 "My temporary table"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
}}
table 50972 Temporary
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
}}
codeunit 50970 "E970 Names"
{{
    procedure P{header}
    begin
        {op}.Modify();
    end;
}}
"#
    );
    let files = [("src/E970.al".to_string(), src)];
    let model = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let routine = model.routine_by_name("P").expect("P");
    let ops = routine.record_ops();
    assert_eq!(ops.len(), 1, "{header}: {ops:?}");
    assert!(ops[0].2.is_some(), "{header}: the table resolves: {ops:?}");
    routine.first_record_op_temp_known(&ops[0].1)
}

/// ENG-1026: d52 asks for the keyword, so it never reports a parameter that has it, also when a caller
/// passes a physical record. Break: drop `declared` from its skip.
#[test]
fn d52_takes_the_keyword_it_asks_for() {
    use al_sem::engine::l5::{detectors::registered_detectors, registry::run_detectors};
    let src = r#"
table 50973 "E1026 Row"
{
    fields { field(1; "No."; Code[20]) { } }
}
codeunit 50973 "E1026 Bulk"
{
    procedure Start()
    var
        R: Record "E1026 Row";
    begin
        Clean(R);
    end;

    local procedure Clean(var Buffer: Record "E1026 Row" temporary)
    begin
        Buffer.DeleteAll();
    end;
}
"#;
    let found = |src: String| {
        let model =
            assemble_and_resolve_inline_program_default(&[("src/E.al".into(), src)], APP_GUID);
        let mut d52 = registered_detectors();
        d52.retain(|d| d.name.starts_with("d52-"));
        assert_eq!(d52.len(), 1);
        run_detectors(&model, &d52).findings.len()
    };
    assert_eq!(found(src.replace(" temporary", "")), 1, "control");
    assert_eq!(found(src.to_string()), 0);
}

/// Breaks (2026-12-22): look for the word anywhere in a parameter's or a return value's type text
/// (`ir_walk.rs`), or as the last word of an array's element type (`record_types.rs`); set the
/// lowerer's parameter flag from the text, or its return flag for every return type; let
/// `declares_temporary` accept any type that holds the word. Each fails; restored, it passes.
#[test]
fn only_the_keyword_makes_a_record_temporary() {
    for table in [
        "\"Temporary Import Line\"",
        "\"My temporary table\"",
        "Temporary",
    ] {
        // Declaration, its operation's receiver, and the state without the keyword. With it: temporary,
        // but for a `var` parameter, which is its caller's record (ENG-1026).
        for (header, op, plain) in [
            ("(R: Record T)", "R", Some(false)),
            ("(var R: Record T)", "R", None),
            ("() R: Record T", "R", Some(false)),
            ("() var R: Record T;", "R", Some(false)),
            ("(var R: array[2] of Record T)", "R[1]", None),
            ("() var R: array[2] of Record T;", "R[1]", Some(false)),
        ] {
            let of = |ty: &str| known(&header.replace("Record T", ty), op);
            let ty = format!("Record {table}");
            assert_eq!(of(&ty), plain, "{header} {ty}");
            let ty = format!("{ty} temporary");
            let known = (!header.starts_with("(var ")).then_some(true);
            assert_eq!(of(&ty), known, "{header} {ty}");
        }
    }
}
