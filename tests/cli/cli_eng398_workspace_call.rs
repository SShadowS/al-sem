//! ENG-398: a workspace loop that reaches database operations in dependency code is one d1 finding
//! per call inside the loop, placed on that call, at both scopes. It lists the operations behind it.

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

const DEP_SYMBOLS: &str = r#"{"AppId":"e8040398-0000-4000-8000-0000000000cb","Name":"E398 Dep App","Publisher":"t","Version":"1.0.0.0",
"Tables":[{"Id":70398,"Name":"E398 Log","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Integer"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]},{"Id":70397,"Name":"E398 More","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Integer"}}],"Keys":[{"Name":"PK","FieldNames":["No."]}]}],
"Codeunits":[{"Id":70398,"Name":"E398 Other","Methods":[{"Id":1,"Name":"ReadOther"}]},{"Id":70399,"Name":"E398 Dep","Methods":[{"Id":7,"Name":"WriteTwo","Parameters":[{"Name":"L","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Id":70398,"Name":"E398 Log"}}}]},{"Id":1,"Name":"ReadOne"},{"Id":2,"Name":"ReadAndWrite"},{"Id":3,"Name":"WriteIt","Parameters":[{"Name":"L","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Id":70398,"Name":"E398 Log"}}}]},{"Id":4,"Name":"DepLoops"},{"Id":5,"Name":"ReadShared"},{"Id":6,"Name":"OwnLoopOnly"}]}]}"#;

/// d1's findings over a workspace codeunit with the given procedures.
fn d1(dep: &str, scope: &str, procedures: &str) -> Vec<Value> {
    let ws = format!("codeunit 50398 \"E398 Loops\"\n{{\n{procedures}\n}}\n");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"e8040398-0000-4000-8000-0000000000ca","name":"E398","publisher":"t","version":"1.0.0.0",
            "dependencies":[{"id":"e8040398-0000-4000-8000-0000000000cb","name":"E398 Dep App","publisher":"t","version":"1.0.0.0"}]}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("E398.al"), ws).unwrap();
    crate::symbol_app::write_source_app(
        &dir.path().join(".alpackages/t_E398 Dep App_1.0.0.0.app"),
        "e8040398-0000-4000-8000-0000000000cb",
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
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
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
fn two_operations_behind_one_call_are_one_finding_on_the_call() {
    let found = d1(DEP, "primary", &looping("Both", "", "D.ReadAndWrite();"));
    assert_eq!(found.len(), 1, "{found:#?}");
    let f = &found[0];
    assert_eq!(f["primaryLocation"]["routineName"], "Both");
    assert_eq!(f["primaryLocation"]["line"], 10, "the call, not the loop");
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
        text.ends_with(" 1 more operation behind the same call."),
        "{text}"
    );
}

#[test]
fn two_calls_in_one_loop_are_two_findings() {
    let body = "begin\n D.ReadOne();\n D.ReadAndWrite();\n end;";
    let found = d1(DEP, "primary", &looping("Two", "", body));
    let mut lines: Vec<_> = found
        .iter()
        .map(|f| f["primaryLocation"]["line"].as_u64().unwrap())
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, [11, 12]);
}

#[test]
fn both_scopes_give_the_same_finding() {
    let ws = looping("Both", "", "D.ReadAndWrite();");
    let found = d1(DEP, "primary", &ws);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found, d1(DEP, "all", &ws));
}

/// An operation of the workspace, and a loop of the dependency, are as before.
#[test]
fn other_findings_are_not_folded() {
    let ws = looping("OwnLoop", "", "OwnRead();")
        + "    local procedure OwnRead()\n    var\n        L: Record \"E398 Log\";\n    begin\n        if L.FindFirst() then;\n    end;\n"
        + "    procedure NoLoop()\n    var\n        D: Codeunit \"E398 Dep\";\n    begin\n        D.DepLoops();\n        D.OwnLoopOnly();\n    end;\n";
    let places = |scope| {
        let mut p: Vec<String> = d1(DEP, scope, &ws)
            .iter()
            .map(|f| {
                assert!(f.get("operations").is_none(), "{f:#}");
                f["primaryLocation"]["routineName"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        p.sort_unstable();
        p
    };
    assert_eq!(places("primary"), ["OwnRead"]);
    assert_eq!(places("all"), ["OwnLoopOnly", "OwnRead"]);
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
