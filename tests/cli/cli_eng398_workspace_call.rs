//! ENG-398: a workspace loop that reaches database operations in dependency code has its d1 finding in
//! the workspace, at both scopes, and lists the operations behind each call. Since ENG-1024 it is one
//! finding per loop, not per call.

use serde_json::Value;
use std::process::Command;

const DEP: &str = r#"table 70398 "E398 Log"
{
    fields
    {
        field(1; "No."; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}

table 70397 "E398 More"
{
    fields { field(1; "No."; Integer) { } }
    keys { key(PK; "No.") { } }
}

codeunit 70398 "E398 Other"
{
    procedure ReadOther()
    var
        M: Record "E398 More";
    begin
        if M.FindFirst() then;
    end;
}

codeunit 70399 "E398 Dep"
{
    procedure WriteTwo(var L: Record "E398 Log")
    var
        M: Record "E398 More";
    begin
        L.Modify();
        M.Insert();
    end;

    procedure ReadOne()
    var
        L: Record "E398 Log";
    begin
        if L.FindFirst() then;
    end;

    procedure ReadAndWrite()
    var
        L: Record "E398 Log";
    begin
        if L.FindFirst() then;
        L.Insert();
    end;

    procedure WriteIt(var L: Record "E398 Log")
    begin
        L.Modify();
    end;

    // d1 does not follow the calls of a dependency's loop.
    procedure DepLoops()
    var
        i: Integer;
        j: Integer;
    begin
        for i := 1 to 2 do
            for j := 1 to 2 do
                ReadShared();
    end;

    procedure ReadShared()
    var
        L: Record "E398 Log";
    begin
        if L.FindFirst() then;
    end;

    procedure OwnLoopOnly()
    var
        L: Record "E398 Log";
        i: Integer;
    begin
        for i := 1 to 2 do
            if L.FindFirst() then;
    end;
}
"#;

const DEP_SYMBOLS: &str = r#"{"AppId":"a8040398-0000-4000-8000-0000000000cb","Name":"E398 Dep App","Publisher":"t","Version":"1.0.0.0",
"Tables":[{"Id":70398,"Name":"E398 Log","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Integer"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]},{"Id":70397,"Name":"E398 More","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Integer"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]}],
"Codeunits":[{"Id":70398,"Name":"E398 Other","Methods":[{"Id":1,"Name":"ReadOther"}]},{"Id":70399,"Name":"E398 Dep","Methods":[{"Id":7,"Name":"WriteTwo","Parameters":[{"Name":"L","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Id":70398,"Name":"E398 Log"}}}]},{"Id":1,"Name":"ReadOne"},{"Id":2,"Name":"ReadAndWrite"},{"Id":3,"Name":"WriteIt","Parameters":[{"Name":"L","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Id":70398,"Name":"E398 Log"}}}]},{"Id":4,"Name":"DepLoops"},{"Id":5,"Name":"ReadShared"},{"Id":6,"Name":"OwnLoopOnly"}]}]}"#;

/// d1's findings of [`report`].
fn d1(dep: &str, scope: &str, procedures: &str) -> Vec<Value> {
    let v = report(dep, scope, procedures);
    let found = v["payload"]["findings"].as_array().unwrap().clone();
    let rank = |s: &str| {
        let levels = ["info", "low", "medium", "high", "critical"];
        levels.iter().position(|l| *l == s).unwrap()
    };
    for f in &found {
        let own = rank(f["severity"].as_str().unwrap());
        for (operation, severity, _) in operations(f) {
            assert!(rank(severity) <= own, "{operation} is above {f:#}");
        }
    }
    found
}

/// d1's run over a workspace codeunit with the given procedures. The dependency's app id, so its
/// routine ids, sort before the workspace's.
fn report(dep: &str, scope: &str, procedures: &str) -> Value {
    let ws = format!("codeunit 50398 \"E398 Loops\"\n{{\n{procedures}\n}}\n");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e8040398-0000-4000-8000-0000000000ca","name":"E398","publisher":"t","version":"1.0.0.0",
            "dependencies":[{"id":"a8040398-0000-4000-8000-0000000000cb","name":"E398 Dep App","publisher":"t","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("E398.al"), ws).unwrap();
    crate::symbol_app::write_source_app(
        &dir.path().join(".alpackages/t_E398 Dep App_1.0.0.0.app"),
        "a8040398-0000-4000-8000-0000000000cb",
        "E398 Dep App",
        "1.0.0.0",
        DEP_SYMBOLS,
        &[("src/Dep.al", dep)],
        "",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "--detector", "d1-db-op-in-loop"])
        .args(["--scope", scope, "--format", "json"])
        .arg(dir.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

/// A procedure with one loop over `body`.
fn looping(name: &str, parameters: &str, body: &str) -> String {
    format!(
        "    procedure {name}({parameters})\n    var\n        D: Codeunit \"E398 Dep\";\n        i: Integer;\n        j: Integer;\n    begin\n        for i := 1 to 9 do\n            {body}\n    end;\n"
    )
}

fn operations(f: &Value) -> Vec<(&str, &str, &str)> {
    f["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| {
            (
                o["operation"].as_str().unwrap(),
                o["severity"].as_str().unwrap(),
                o["verdict"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn two_operations_behind_one_call_are_one_finding() {
    let found = d1(DEP, "primary", &looping("Both", "", "D.ReadAndWrite();"));
    assert_eq!(found.len(), 1, "{found:#?}");
    let f = &found[0];
    assert_eq!(f["primaryLocation"]["routineName"], "Both");
    assert_eq!(f["primaryLocation"]["line"], 9, "the loop");
    assert_eq!(f["operations"][0]["inLoop"]["location"]["line"], 10);
    assert_eq!(f["severity"], "medium");
    assert_eq!(
        operations(f),
        [
            ("Insert on E398 Log", "medium", "physical"),
            ("FindFirst on E398 Log", "medium", "physical")
        ]
    );
    assert_eq!(
        f["operations"][0]["location"]["routineName"],
        "ReadAndWrite"
    );
    let text = f["rootCause"].as_str().unwrap();
    assert!(text.contains("reaches Insert on E398 Log"), "{text}");
    assert!(
        text.ends_with("\nline 10, calls ReadAndWrite: E398 Log (Insert 1, FindFirst 1) [medium]"),
        "{text}"
    );
}

#[test]
fn two_calls_in_one_loop_are_two_entries_of_one_finding() {
    let body = "begin\n D.ReadOne();\n D.ReadAndWrite();\n end;";
    let found = d1(DEP, "primary", &looping("Two", "", body));
    assert_eq!(found.len(), 1, "{found:#?}");
    let text = found[0]["rootCause"].as_str().unwrap();
    assert!(
        text.ends_with(
            "\nline 12, calls ReadAndWrite: E398 Log (Insert 1, FindFirst 1) [medium]\
             \nline 11, calls ReadOne: E398 Log (FindFirst 1) [medium]"
        ),
        "{text}"
    );
}

/// ENG-1024: a comment at a call into a dependency still silences what is behind it, and nothing else.
#[test]
fn a_comment_at_the_call_takes_its_operations_out() {
    let body =
        "begin\n D.ReadOne();\n // al-sem-ignore d1-db-op-in-loop\n D.ReadAndWrite();\n end;";
    let found = d1(DEP, "primary", &looping("Two", "", body));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        operations(&found[0]),
        [("FindFirst on E398 Log", "medium", "physical")]
    );
    assert_eq!(found[0]["severity"], "medium");
    let only = "begin\n // al-sem-ignore d1-db-op-in-loop\n D.ReadAndWrite();\n end;";
    let found = d1(DEP, "primary", &looping("One", "", only));
    assert_eq!(found, Vec::<Value>::new());
}

#[test]
fn both_scopes_give_the_same_finding() {
    let ws = looping("Both", "", "D.ReadAndWrite();");
    let found = d1(DEP, "primary", &ws);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found, d1(DEP, "all", &ws));
}

/// A loop of the dependency has its finding at scope all only.
#[test]
fn each_loop_has_its_finding_where_it_is() {
    let ws = looping("OwnLoop", "", "OwnRead();")
        + "    local procedure OwnRead()\n    var\n        L: Record \"E398 Log\";\n    begin\n        if L.FindFirst() then;\n    end;\n"
        + "    procedure NoLoop()\n    var\n        D: Codeunit \"E398 Dep\";\n    begin\n        D.DepLoops();\n        D.OwnLoopOnly();\n    end;\n";
    let places = |scope| {
        let mut p: Vec<String> = d1(DEP, scope, &ws)
            .iter()
            .map(|f| {
                assert_eq!(operations(f).len(), 1, "{f:#}");
                f["primaryLocation"]["routineName"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        p.sort_unstable();
        p
    };
    assert_eq!(places("primary"), ["OwnLoop"]);
    assert_eq!(places("all"), ["OwnLoop", "OwnLoopOnly"]);
}

/// ENG-1024: where a loop of the workspace and one of the dependency reach an operation, the workspace's
/// has it, or scope primary would show it nowhere.
#[test]
fn a_loop_of_the_dependency_takes_no_operation_from_the_workspace() {
    let one = "for i := 1 to 2 do\n            if";
    assert_eq!(DEP.matches(one).count(), 1);
    // Two loops: as severe as with the workspace's loop around them.
    let two = DEP.replace(one, "for i := 1 to 2 do for i := 1 to 2 do\n            if");
    let ws = looping("Mine", "", "D.OwnLoopOnly();");
    let obsolete = format!("    [Obsolete('Old.', '1.0')]\n{ws}");
    for (dep, ws) in [(DEP, &ws), (DEP, &obsolete), (&two, &ws), (&two, &obsolete)] {
        for scope in ["primary", "all"] {
            let found = d1(dep, scope, ws);
            assert_eq!(found.len(), 1, "{scope} {ws}\n{found:#?}");
            assert_eq!(found[0]["primaryLocation"]["routineName"], "Mine");
            assert_eq!(operations(&found[0]).len(), 1);
        }
    }
}

/// ENG-1024: a comment in the workspace also hides the read from the dependency's own loop. The run says
/// so where it would report that loop.
#[test]
fn a_dependencys_loop_is_named_as_hidden_at_scope_all_only() {
    let ws = looping("Mine", "", "D.OwnLoopOnly();").replace(
        "        for i",
        "        // al-sem-ignore d1-db-op-in-loop\n        for i",
    );
    for (scope, notes) in [("primary", 0), ("all", 1)] {
        let v = report(DEP, scope, &ws);
        assert_eq!(v["payload"]["findings"], serde_json::json!([]), "{scope}");
        let said = v["diagnostics"].to_string();
        let said = said.matches("comments in loops silence 1 d1").count();
        assert_eq!(said, notes, "{scope}");
    }
}

/// ENG-1024: another loop does not pass the comment at this loop's call into the dependency.
#[test]
fn a_comment_at_a_call_hides_the_operation_from_the_other_loops_call() {
    let silenced = "// al-sem-ignore d1-db-op-in-loop\n            D.ReadOne();";
    // Findings and notes.
    let run = |ws: &str| {
        let v = report(DEP, "primary", ws);
        let said = v["diagnostics"].to_string();
        let notes = said.matches("comments in loops silence 1 d1").count();
        (v["payload"]["findings"].as_array().unwrap().len(), notes)
    };
    assert_eq!(run(&looping("One", "", silenced)), (0, 0));
    let two = |one, two| run(&(looping("One", "", one) + &looping("Two", "", two)));
    let mut either = [two(silenced, "D.ReadOne();"), two("D.ReadOne();", silenced)];
    either.sort_unstable();
    assert_eq!(
        either,
        [(0, 1), (1, 0)],
        "one of the two loops has the finding"
    );
    assert_eq!(two(silenced, silenced), (0, 0));
    // A loop around the same call passes it.
    let nested = looping("One", "", &format!("for j := 1 to 9 do\n{silenced}"));
    assert_eq!(run(&nested), (0, 0));
}

#[test]
fn an_undecided_record_counts_one_level_lower() {
    let ws = looping("Known", "", "D.ReadAndWrite();")
        + &looping("Undecided", "var L: Record \"E398 Log\"", "D.WriteIt(L);");
    let found = d1(DEP, "primary", &ws);
    let of = |name: &str| {
        found
            .iter()
            .find(|f| f["primaryLocation"]["routineName"] == name)
            .unwrap_or_else(|| panic!("{name}: {found:#?}"))
    };
    // `high` and one level lower: a report shows at most `medium` (ENG-1023). The read below shows it.
    assert_eq!(of("Known")["severity"], "medium");
    assert_eq!(of("Undecided")["severity"], "medium");
    assert_eq!(
        operations(of("Undecided")),
        [("Modify on E398 Log", "medium", "uncertain")]
    );
    let read = DEP.replace("L.Modify()", "if L.FindFirst() then");
    assert_ne!(read, DEP);
    let found = d1(&read, "primary", &ws);
    let low: Vec<_> = found.iter().filter(|f| f["severity"] == "low").collect();
    assert_eq!(low.len(), 1, "{found:#?}");
    assert_eq!(
        operations(low[0]),
        [("FindFirst on E398 Log", "low", "uncertain")]
    );
}

/// The certain write is the worst, though both writes are `high` alone and the other one comes first in the source.
#[test]
fn a_physical_operation_is_worse_than_an_undecided_one() {
    let ws = looping("Two", "var L: Record \"E398 Log\"", "D.WriteTwo(L);");
    let found = d1(DEP, "primary", &ws);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["severity"], "medium");
    assert_eq!(
        operations(&found[0]),
        [
            ("Insert on E398 More", "medium", "physical"),
            ("Modify on E398 Log", "medium", "uncertain")
        ]
    );
}

#[test]
fn a_finding_names_the_objects_and_tables_of_all_its_operations() {
    let ws = looping("One", "", "Both();")
        + "    local procedure Both()\n    var\n        D: Codeunit \"E398 Dep\";\n        O: Codeunit \"E398 Other\";\n    begin\n        D.ReadOne();\n        O.ReadOther();\n    end;\n";
    let found = d1(DEP, "primary", &ws);
    assert_eq!(found.len(), 1, "{found:#?}");
    let count = |key: &str| found[0][key].as_array().unwrap().len();
    assert_eq!(count("affectedTables"), 2);
    assert_eq!(count("affectedObjects"), 3, "the loop's and both callees'");
}

/// The report shows `medium` for all of them (ENG-1023), so the order shows what each counts with. The
/// chosen loop is in unused code: only what a live loop reaches too has a confidence above `possible`.
#[test]
fn critical_needs_a_confidence_above_possible() {
    let order = |live: &str| {
        let ws = looping("Unused", "", "for j := 1 to 9 do\n Both();").replacen(
            "procedure",
            "local procedure",
            1,
        ) + "    local procedure Both()\n    var\n        D: Codeunit \"E398 Dep\";\n    begin\n        D.ReadOne();\n        D.ReadAndWrite();\n    end;\n"
            + &looping("Live", "", live);
        let found = d1(DEP, "primary", &ws);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0]["severity"], "medium");
        operations(&found[0])
            .iter()
            .map(|o| o.0.split(' ').next().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    // The write is `critical` and sure.
    assert_eq!(
        order("D.ReadAndWrite();"),
        ["Insert", "FindFirst", "FindFirst"]
    );
    // The write counts as `high`, as the reads do: the surer read first, then the write.
    assert_eq!(order("D.ReadOne();"), ["FindFirst", "Insert", "FindFirst"]);
}

/// Of two equally severe operations the finding takes the one d1 is surer of, whichever id is first.
/// The chosen loop is in unused code, so an operation that a live loop also reaches is the surer one.
#[test]
fn the_surer_of_two_equally_severe_operations_stands_for_the_call() {
    let level = |live: &str| {
        let ws = looping("Unused", "", "for j := 1 to 9 do\n Both();").replacen(
            "procedure",
            "local procedure",
            1,
        ) + "    local procedure Both()\n    var\n        D: Codeunit \"E398 Dep\";\n    begin\n        D.ReadOne();\n        D.ReadShared();\n    end;\n"
            + &looping("Live", "", live);
        let found = d1(DEP, "primary", &ws);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0]["primaryLocation"]["routineName"], "Unused");
        let severities: Vec<_> = operations(&found[0]).iter().map(|o| o.1).collect();
        assert_eq!(severities, ["medium", "medium"]);
        found[0]["confidence"]["level"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(level("j := i;"), "possible");
    assert_eq!(level("D.ReadOne();"), "likely");
    assert_eq!(level("D.ReadShared();"), "likely");
}

#[test]
fn a_call_with_only_temporary_records_gives_no_finding() {
    let ws = "    procedure Temp()\n    var\n        L: Record \"E398 Log\" temporary;\n        D: Codeunit \"E398 Dep\";\n        i: Integer;\n    begin\n        for i := 1 to 9 do\n            D.WriteIt(L);\n    end;\n";
    assert_eq!(d1(DEP, "all", ws), Vec::<Value>::new());
    let physical = ws.replace(" temporary;", ";");
    assert_eq!(d1(DEP, "all", &physical).len(), 1, "control");
}

/// An update of the dependency that adds an operation on another table, moves the worst one and spells
/// the called routine's name in another letter case.
#[test]
fn the_dependency_can_change_without_changing_the_identity() {
    let ws = looping("One", "", "D.ReadOne();");
    let updated = DEP.replacen("procedure ReadOne(", "procedure READONE(", 1);
    assert_ne!(updated, DEP);
    let updated = updated.replacen(
        "        L: Record \"E398 Log\";\n    begin\n        if L.FindFirst() then;",
        "        L: Record \"E398 Log\";\n        M: Record \"E398 More\";\n    begin\n        M.Insert();\n        if L.FindFirst() then;",
        1,
    );
    let (old, new) = (d1(DEP, "primary", &ws), d1(&updated, "primary", &ws));
    assert_eq!((old.len(), new.len()), (1, 1));
    assert_eq!(
        (operations(&old[0]).len(), operations(&new[0]).len()),
        (1, 2)
    );
    assert_eq!(operations(&new[0])[0].0, "Insert on E398 More");
    for key in ["id", "fingerprint", "looseFingerprint"] {
        assert_eq!(old[0][key], new[0][key], "{key}");
    }
}
