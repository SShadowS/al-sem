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
        // Declaration, its operation's receiver, and the state without the keyword.
        for (header, op, plain) in [
            ("(R: Record T)", "R", Some(false)),
            ("(var R: Record T)", "R", None),
            ("() R: Record T", "R", Some(false)),
            ("() var R: Record T;", "R", Some(false)),
            ("(var R: array[2] of Record T)", "R[1]", None),
            ("() var R: array[2] of Record T;", "R[1]", None),
        ] {
            let of = |ty: &str| known(&header.replace("Record T", ty), op);
            let ty = format!("Record {table}");
            assert_eq!(of(&ty), plain, "{header} {ty}");
            let ty = format!("{ty} temporary");
            assert_eq!(of(&ty), Some(true), "{header} {ty}");
        }
    }
}
