//! ENG-1024: which loop a d1 finding stands on when several loops reach one operation.

use al_sem::engine::l5::detectors::registered_detectors;
use al_sem::engine::l5::finding::Finding;
use al_sem::engine::l5::registry::run_detectors;
use al_sem::program::model::program_calls::assemble_and_resolve_inline_program_default;

const APP_GUID: &str = "11111111-0000-0000-0000-000000001024";

/// Both loops reach the one `Modify` in here.
const HELPER: &str = r#"
    local procedure Touch(var C: Record "E1024 Cust")
    begin
        C.Modify();
    end;
"#;

fn d1(body: &str) -> Vec<Finding> {
    let src = format!(
        r#"
table 51024 "E1024 Cust"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ }} }}
}}

codeunit 51024 "E1024 Loops"
{{
{HELPER}
{body}
}}
"#
    );
    let files = [("src/E1024.al".to_string(), src)];
    let resolved = assemble_and_resolve_inline_program_default(&files, APP_GUID);
    let d1: Vec<_> = registered_detectors()
        .into_iter()
        .filter(|d| d.name == "d1-db-op-in-loop")
        .collect();
    assert_eq!(d1.len(), 1);
    run_detectors(&resolved, &d1).findings
}

/// The routine whose loop each finding stands on.
fn standing(body: &str) -> Vec<String> {
    d1(body)
        .iter()
        .map(|f| {
            let rest = f.root_cause.strip_prefix("A loop in ").expect("d1's text");
            rest[..rest.find(" reaches").unwrap()].to_string()
        })
        .collect()
}

/// `depth` loops, one in the other, around a call of the helper with `record`.
fn looping(attribute: &str, name: &str, depth: usize, record: &str) -> String {
    let loops = "for i := 1 to 9 do ".repeat(depth);
    format!(
        r#"
    {attribute}
    procedure {name}()
    var C: Record "E1024 Cust"; T: Record "E1024 Cust" temporary; i: Integer;
    begin
        {loops}Touch({record});
    end;
"#
    )
}

const OBSOLETE: &str = "[Obsolete('Use the other one.', '1.0')]";

#[test]
fn an_obsolete_loop_without_a_caller_steps_back() {
    // Nested, so it is the more severe one.
    let old = looping(OBSOLETE, "Old", 2, "C");
    let current = looping("", "Current", 1, "C");
    assert_eq!(standing(&format!("{old}{current}")), ["Current"]);
    // The same without the mark: the nested one stands.
    let unmarked = looping("", "Old", 2, "C");
    assert_eq!(standing(&format!("{unmarked}{current}")), ["Old"]);
}

/// `#if` arms of one procedure share an id. One arm without the mark keeps the procedure in front.
#[test]
fn it_is_obsolete_only_when_every_arm_is() {
    let current = looping("", "Current", 1, "C");
    for (one, other, stands) in [
        (OBSOLETE, OBSOLETE, "Current"),
        (OBSOLETE, "", "Old"),
        ("", OBSOLETE, "Old"),
    ] {
        let (one, other) = (looping(one, "Old", 2, "C"), looping(other, "Old", 2, "C"));
        let body = format!("#if CLEAN\n{one}\n#else\n{other}\n#endif\n{current}");
        assert_eq!(standing(&body), [stands], "{body}");
    }
}

/// Equally severe loops share a class, which shows its first loop: either name may come first.
#[test]
fn it_steps_back_from_an_equally_severe_loop_too() {
    for (old, current) in [("Aaa", "Zzz"), ("Zzz", "Aaa")] {
        let body = looping(OBSOLETE, old, 1, "C") + &looping("", current, 1, "C");
        assert_eq!(standing(&body), [current]);
    }
}

#[test]
fn the_only_loop_keeps_its_finding() {
    assert_eq!(standing(&looping(OBSOLETE, "Old", 1, "C")), ["Old"]);
}

#[test]
fn a_caller_keeps_it_in_front() {
    let loops = looping(OBSOLETE, "Old", 2, "C") + &looping("", "Current", 1, "C");
    let called = "    procedure Uses() begin Old(); end;\n";
    assert_eq!(standing(&format!("{loops}{called}")), ["Old"]);
    // A call al-sem cannot name may mean it.
    let maybe = "    procedure Uses() var M: Codeunit \"Not Loaded\"; begin M.Old(); end;\n";
    assert_eq!(standing(&format!("{loops}{maybe}")), ["Old"]);
}

/// The platform calls a subscriber, and al-sem sees no call.
#[test]
fn an_obsolete_subscriber_stays_in_front() {
    let subscribes = "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"Elsewhere\", 'OnRun2', '', false, false)]";
    let old = looping(&format!("{OBSOLETE}\n    {subscribes}"), "Old", 2, "C");
    let body = old + &looping("", "Current", 1, "C");
    assert_eq!(standing(&body), ["Old"]);
}

#[test]
fn a_call_to_itself_is_no_caller() {
    let old =
        looping(OBSOLETE, "Old", 2, "C").replace("    begin\n", "    begin\n        Old();\n");
    assert!(old.contains("Old();\n"));
    let body = old + &looping("", "Current", 1, "C");
    assert_eq!(standing(&body), ["Current"]);
}

/// Else the finding would show the harmless path and hide the real table.
#[test]
fn it_does_not_step_back_behind_a_temporary_record() {
    let body = looping(OBSOLETE, "Old", 1, "C") + &looping("", "Current", 1, "T");
    let found = d1(&body);
    assert_eq!(found.len(), 1);
    assert!(
        found[0].root_cause.starts_with("A loop in Old reaches"),
        "{}",
        found[0].root_cause
    );
    assert_eq!(
        found[0].severity, "medium",
        "a temporary record's is `info`"
    );
}
