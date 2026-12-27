//! ENG-1211: a data item that each `#if` arm opens itself, inside another data item. Its trigger's record
//! is of another table in each build, and never of the table of the data item round it. The lowerer reads
//! no such trigger: it counts as code lost to an error, so nothing about it is firm. Each test here is a
//! wrong firm answer that a draft gave which read the triggers halfway.

use serde_json::Value;

/// A report with `inside` in the data item `P` of table `V`, whose own properties are `outer`. The
/// trigger is `OnPreDataItem` and runs `code`.
fn report(outer: &str, inside: &str, code: &str) -> String {
    let inside = inside.replace(
        "{trigger}",
        &format!("trigger OnPreDataItem()\nbegin\n    {code}\nend;"),
    );
    let table = |id: u32, name: &str| {
        format!("table {id} {name} {{ fields {{ field(1; K; Integer) {{ }} }} }}\n")
    };
    format!(
        "{}{}{}report 50100 R\n{{\n    dataset\n    {{\n        dataitem(P; V)\n        {{\n{outer}\n{inside}\n        }}\n    }}\n}}\n",
        table(50100, "T"),
        table(50101, "U"),
        table(50102, "V")
    )
}

/// Whether the trigger writes `T`, `U` and `V`.
fn writes(source: &str) -> [String; 3] {
    ask(
        source,
        ["writes-table:T", "writes-table:U", "writes-table:V"],
    )
}

/// An app of `source` alone.
fn project(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"12110000-0000-4000-8000-000000001211","name":"Arms","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(src.join("a.al"), source).unwrap();
    dir
}

/// The answers to `questions` about the trigger.
fn ask<const N: usize>(source: &str, questions: [&str; N]) -> [String; N] {
    ask_of(source, "R::OnPreDataItem", questions)
}

/// The answers to `questions` about `routine`.
fn ask_of<const N: usize>(source: &str, routine: &str, questions: [&str; N]) -> [String; N] {
    let dir = project(source);
    questions.map(|question| {
        let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
            .args(["prove", dir.path().to_str().unwrap(), routine])
            .args([question, "--format", "json"])
            .env("RUST_LOG", "off")
            .output()
            .expect("alsem runs");
        let v: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        v["payload"]["result"]["answer"]
            .as_str()
            .unwrap_or("no answer")
            .to_string()
    })
}

const OPENED_PER_ARM: &str =
    "#if X\ndataitem(A; T)\n{\n#else\ndataitem(B; U)\n{\n#endif\n{trigger}\n}";

/// A bare call in the trigger is the record's first, and the report's own procedure only where the record
/// has none of that name. Taking the report's own `Commit()` for certain is a wrong `yes`.
#[test]
fn a_bare_call_in_a_data_item_opened_per_arm_is_not_the_reports_own_for_certain() {
    let commits = |inside: &str, name: &str, in_tables: &str| {
        let source = report("", inside, &format!("{name}();"));
        let fields = "{ fields { field(1; K; Integer) { } }";
        assert_eq!(source.matches(fields).count(), 3);
        let source = source.replace(fields, &format!("{fields} {in_tables}"));
        let own = format!("procedure {name}() begin Commit(); end;\n}}\n");
        let source = source.strip_suffix("}\n").expect("the end").to_string() + &own;
        ask(&source, ["may-commit"])
    };
    // The tables' own procedure, a method of every record, and one that a table may have.
    let table = "procedure Go() begin end;";
    for (name, in_tables) in [("Go", table), ("IsDirty", ""), ("Go", "")] {
        let is = commits(OPENED_PER_ARM, name, in_tables);
        assert_eq!(is, ["unknown"], "{name}, {in_tables}");
    }
    // Control: with one data item the table's procedure takes the call, and without one the own.
    let once = "dataitem(A; T)\n{\n{trigger}\n}";
    assert_eq!(commits(once, "Go", table), ["no"]);
    assert_eq!(commits(once, "Go", ""), ["yes"]);
}

/// The codeunit that only such a trigger calls is in a file of its own: the file with the trigger alone
/// tells nothing of it. (In a codeunit: `d14` reports nothing in a report.)
#[test]
fn what_only_such_a_trigger_calls_is_not_called_dead() {
    let dead = |inside: &str| {
        let source = report("", inside, "H.OnlyHere();");
        let source =
            source.strip_suffix("}\n").expect("the end").to_string() + "var H: Codeunit H;\n}\n";
        let dir = project(&source);
        std::fs::write(
            dir.path().join("src/h.al"),
            "codeunit 50100 H\n{\n    internal procedure OnlyHere() begin end;\n    internal procedure Dead() begin end;\n}\n",
        )
        .unwrap();
        let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
            .args(["analyze", dir.path().to_str().unwrap(), "--format", "json"])
            .args(["--detector", "d14-dead-routine"])
            .env("RUST_LOG", "off")
            .output()
            .expect("alsem runs");
        let said = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(said.contains("\"payload\""), "{said}");
        ["OnlyHere on", "Dead on"].map(|name| said.contains(name))
    };
    let elif = OPENED_PER_ARM.replace("#else", "#elif Y");
    for inside in [OPENED_PER_ARM, &elif] {
        assert_eq!(dead(inside), [false, false], "{inside}");
    }
    // Control: in a file read whole the one that nobody calls is reported.
    assert_eq!(dead("dataitem(A; T)\n{\n{trigger}\n}"), [false, true]);
}

/// The delete runs `OnDelete` of `T` or `U`, which do nothing, and never that of `V`, which commits.
#[test]
fn a_data_item_opened_per_arm_does_not_run_the_triggers_of_the_table_round_it() {
    let commits = |inside: &str| {
        let source = report("", inside, "Delete(true);");
        let v = "table 50102 V { fields { field(1; K; Integer) { } }";
        assert_eq!(source.matches(v).count(), 1);
        let on_delete = format!("{v} trigger OnDelete() begin Commit(); end;");
        ask(&source.replace(v, &on_delete), ["may-commit"])
    };
    assert_eq!(commits(OPENED_PER_ARM), ["unknown"]);
    // Control: `P`'s own trigger runs it.
    assert_eq!(commits("{trigger}"), ["yes"]);
}

#[test]
fn a_data_item_opened_per_arm_does_not_take_the_table_round_it() {
    for (what, outer, code) in [
        ("its record", "", "Delete();"),
        ("`Rec`", "", "Rec.Delete();"),
        // A stored record in every build, whatever the data item round it is.
        ("in a temporary one", "UseTemporary = true;", "Delete();"),
        ("by its name in one arm", "", "A.Delete();"),
    ] {
        let is = writes(&report(outer, OPENED_PER_ARM, code));
        assert_eq!(is, ["unknown"; 3], "{what}");
    }
}

/// The data item round it writes the database, though each arm's own data item is temporary.
#[test]
fn a_data_item_opened_per_arm_does_not_make_the_one_round_it_temporary() {
    let inner = "#if X\ndataitem(A; T)\n{\nUseTemporary = true;\n#else\ndataitem(B; U)\n{\nUseTemporary = true;\n#endif\n}";
    let is = writes(&report("", &format!("{inner}\n{{trigger}}"), "Delete();"));
    assert_eq!(is, ["unknown", "unknown", "yes"]);
    // Control: its own `UseTemporary` counts.
    let is = writes(&report("UseTemporary = true;", "{trigger}", "Delete();"));
    assert_eq!(is, ["no"; 3]);
}

/// Other code of the report uses such a data item by its name: no table is taken for it, not the first
/// arm's either. A global of the name is another record, of the builds without the data item.
#[test]
fn the_name_of_a_data_item_opened_per_arm_is_of_no_known_table() {
    const ALL: [&str; 3] = ["writes-table:T", "writes-table:U", "writes-table:V"];
    let per_arm = |second: &str, body: &str| {
        format!(
            "#if X\ndataitem(Cust; T)\n{{\n{body}\n#else\ndataitem({second})\n{{\n{body}\n#endif\n}}"
        )
    };
    let is = |inside: &str, code: &str, globals: &str| {
        let source = report("", inside, "");
        let source = source.strip_suffix("}\n").expect("the end").to_string()
            + &format!(
                "requestpage {{ layout {{ area(Content) {{ field(F; N) {{ trigger OnValidate() begin {code} end; }} }} }} }}\n"
            )
            + &format!(
                "var N: Integer; X: Codeunit C;\n{globals}\nprocedure Use() begin {code} end;\n}}\n"
            )
            + "codeunit 50100 C { procedure Del(var R: Record T) begin R.Delete(); end; }\n";
        ["R::Use", "R::OnValidate"].map(|routine| ask_of(&source, routine, ALL))
    };
    let once = "dataitem(Cust; T)\n{\n}";
    for code in ["Cust.Delete();", "X.Del(Cust);"] {
        assert_eq!(is(once, code, ""), [["yes", "no", "no"]; 2], "once, {code}");
        for second in ["Cust; U", "Cust; T", "Other; U"] {
            // Temporary in every build: a `yes` would be wrong for each table.
            for body in ["", "UseTemporary = true;"] {
                let inside = per_arm(second, body);
                let what = format!("{second}, {body}, {code}");
                assert_eq!(is(&inside, code, ""), [["unknown"; 3]; 2], "{what}");
            }
        }
    }
    let global = "#if not X\nCust: Record V;\n#endif";
    let is = is(&per_arm("Other; U", ""), "Cust.Delete();", global);
    assert_eq!(
        is,
        [["unknown", "unknown", "yes"]; 2],
        "a global in the other build"
    );
}

/// A file with a shape that is not read whole gives no firm `no`, though it parses without an error.
#[test]
fn a_file_not_read_whole_gives_no_firm_no() {
    let arm = "#if X\ndataitem(B; U) { }\n#endif";
    let in_arm = format!("#if Y\n{arm}\n#endif");
    let is = |after: &str| {
        let r = report("", "dataitem(A; T)\n{\n{trigger}\n}", "Delete();");
        let end = "        }\n    }\n}\n";
        let whole = r.strip_suffix(end).expect("the end of `P`");
        writes(&format!("{whole}        }}\n{after}\n    }}\n}}\n"))
    };
    assert_eq!(is(arm), ["yes", "no", "no"], "read whole");
    assert_eq!(
        is(&in_arm),
        ["yes", "unknown", "unknown"],
        "a group in a group"
    );
}

/// Where the trigger is of one data item in every build that has it, the answer is as exact as before.
#[test]
fn a_data_item_opened_once_keeps_its_table() {
    let same = "#if X\ndataitem(A; T)\n{\n{trigger}\n}\n#endif";
    let is = writes(&report("", same, "Delete();"));
    assert_eq!(is, ["yes", "no", "no"], "in one arm");
    let is = writes(&report("", "dataitem(A; T)\n{\n{trigger}\n}", "Delete();"));
    assert_eq!(is, ["yes", "no", "no"], "in no arm");
}
