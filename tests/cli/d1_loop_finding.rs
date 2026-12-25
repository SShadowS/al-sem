//! ENG-1024: what the one d1 finding of a loop says: its entries, the other loops, its identity, and
//! what an `al-sem-ignore` comment at one operation leaves of it. Through the real binary.

use serde_json::Value;
use std::process::Command;

/// Tables `T1` to `T8`, and a procedure that writes the first `n` of them for each `Write<n>`.
fn source(procedures: &str) -> String {
    let mut s = String::new();
    for t in 1..=8 {
        s += &format!(
            "table 5102{t} \"T{t}\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n}}\n"
        );
    }
    s += "codeunit 51024 \"Loops\"\n{\n";
    s += procedures;
    s + "}\n"
}

/// `local procedure <name>` with one statement per line; `R1` to `R8` are records of the tables.
fn procedure(name: &str, body: &str) -> String {
    let vars: String = (1..=8)
        .map(|t| format!(" R{t}: Record \"T{t}\";"))
        .collect();
    format!(
        "    procedure {name}()\n    var i: Integer; j: Integer;{vars}\n    begin\n{body}\n    end;\n"
    )
}

fn analyze(source: &str, args: &[&str]) -> Vec<Value> {
    let v = report(source, args);
    v["payload"]["findings"].as_array().unwrap().clone()
}

fn report(source: &str, args: &[&str]) -> Value {
    report_files(&[("Loops.al", source)], args)
}

fn report_files(files: &[(&str, &str)], args: &[&str]) -> Value {
    let text = output(files, "json", args);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

fn output(files: &[(&str, &str)], format: &str, args: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"11111111-0000-0000-0000-000000001024","name":"E1024","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "--detector", "d1-db-op-in-loop"])
        .args(["--format", format])
        .args(args)
        .arg(dir.path())
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    assert!(
        !out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// ENG-963: accepts `before`, with `edit` made to the baseline file, and analyzes `after` against it.
fn since(before: &str, after: &str, edit: impl Fn(String) -> String) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("baseline.json");
    let baseline = ["--baseline", file.to_str().unwrap()];
    let update = [baseline[0], baseline[1], "--update-baseline"];
    assert_eq!(analyze(&source(before), &update), Vec::<Value>::new());
    let accepted = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, edit(accepted)).unwrap();
    let v = report(&source(after), &baseline);
    serde_json::json!({ "findings": v["payload"]["findings"], "diagnostics": v["diagnostics"] })
}

/// `Main` with a loop that calls each of `calls`, for each of them in turn.
fn loops(calls: &[&str]) -> String {
    let mut s = String::new();
    for (i, calls) in calls.iter().enumerate() {
        s += &procedure(
            &format!("Main{i}"),
            &format!("for i := 1 to 9 do begin\n{calls}\nend;"),
        );
    }
    for t in 1..=4 {
        s += &procedure(&format!("Get{t}"), &format!("if R{t}.FindFirst() then;"));
    }
    s
}

#[test]
fn an_accepted_loop_comes_back_with_an_operation_nobody_accepted() {
    let before = loops(&["Get1();", "Get2();"]);
    let same = since(&before, &before, |b| b);
    assert_eq!(same["findings"], serde_json::json!([]));

    let after = loops(&["Get1();\nGet3();", "Get2();"]);
    let p = since(&before, &after, |b| b);
    let found = p["findings"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{found:#?}");
    let f = &found[0];
    let new = operations(f).iter().position(|o| *o == "FindFirst on T3");
    assert_eq!(
        f["changedSinceAccepted"],
        serde_json::json!({
            "newOperations": [f["operations"][new.unwrap()]["id"]],
            "maybeRenamed": false,
            "worseOperations": [],
            "ranksHigher": false,
        })
    );
    let text = f["rootCause"].as_str().unwrap();
    let last = text.lines().last().unwrap();
    assert!(
        last.starts_with("Changed since the baseline: 1 new operation (line ")
            && last.ends_with(" FindFirst on T3)"),
        "{last}"
    );

    // One that went to another loop is still there, so the new one is no renamed one.
    let before = loops(&["Get1();\nGet2();", "Get4();"]);
    let after = loops(&["Get1();\nGet3();", "Get2();\nGet4();"]);
    let p = since(&before, &after, |b| b);
    let text = p["findings"][0]["rootCause"].as_str().unwrap();
    assert!(text.ends_with(" FindFirst on T3)"), "{text}");
}

/// The operation was accepted at the other loop, so the finding stays away and the run counts it.
#[test]
fn an_operation_accepted_at_another_loop_is_only_counted() {
    let before = loops(&["Get1();", "Get2();\nGet3();"]);
    let after = loops(&["Get1();\nGet3();", "Get2();"]);
    let p = since(&before, &after, |b| b);
    assert_eq!(p["findings"], serde_json::json!([]));
    let note = "the baseline: d1 now lists 1 accepted operation at another accepted loop";
    let said = p["diagnostics"].as_array().unwrap();
    assert!(said.iter().any(|d| d["message"] == note), "{said:#?}");
}

/// ENG-1023 shows at most `medium`. The file holds d1's own severity, so a detector that leaves the cap
/// brings nothing back.
#[test]
fn a_baseline_holds_the_severity_before_the_cap() {
    let code = procedure("Main", "for i := 1 to 9 do\nR1.Insert();");
    assert_eq!(only(&code)["severity"], "medium");
    let own = "\"severity\": \"high\"";
    let same = since(&code, &code, |b| {
        assert_eq!(b.matches(own).count(), 1, "{b}");
        assert_eq!(
            b.matches("\": \"high\"").count(),
            2,
            "and the insert's: {b}"
        );
        b
    });
    assert_eq!(same["findings"], serde_json::json!([]));

    let p = since(&code, &code, |b| b.replace(own, "\"severity\": \"low\""));
    let f = &p["findings"][0];
    assert_eq!(
        f["changedSinceAccepted"],
        serde_json::json!({
            "newOperations": [],
            "maybeRenamed": false,
            "worseOperations": [],
            "ranksHigher": true,
        })
    );
    let text = f["rootCause"].as_str().unwrap();
    let why = "\nChanged since the baseline: ranks higher than when it was accepted";
    assert!(text.ends_with(why), "{text}");

    // A file from before the two fields: the fingerprint alone decides, whatever the loop reaches now.
    let more = code.replace("R1.Insert();", "begin\nR1.Insert();\nR2.Insert();\nend;");
    assert_eq!(
        since(&code, &more, |b| b)["findings"][0]["severity"],
        "medium"
    );
    let old = since(&code, &more, |b| {
        let mut v: Value = serde_json::from_str(&b).unwrap();
        let entry = v["entries"][0].as_object_mut().unwrap();
        assert!(entry.remove("severity").is_some() && entry.remove("operations").is_some());
        v.to_string()
    });
    assert_eq!(old["findings"], serde_json::json!([]));
}

/// `baseline-before-loops/baseline.json` was written by the alsem of 68744a847, the last with one d1
/// finding per operation: two of d1 (one loop) and one of d34. Against it d1's loop is new, d34's is not,
/// and a note says why, until the file is written again.
#[test]
fn a_baseline_from_before_the_loops_says_why_d1_is_new() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/baseline-before-loops"
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("baseline.json");
    std::fs::copy(format!("{fixture}/baseline.json"), &file).unwrap();
    let run = |more: &[&str]| -> (Vec<String>, bool, Option<i32>) {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["analyze", &format!("{fixture}/ws"), "--format", "json"])
            .args(["--baseline", file.to_str().unwrap()])
            .args(more)
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        let found = v["payload"]["findings"].as_array().unwrap().iter();
        let said = v["diagnostics"].as_array().unwrap();
        (
            found
                .map(|f| f["detector"].as_str().unwrap().to_string())
                .collect(),
            said.iter().any(|d| {
                d["message"]
                    == "the baseline is from before d1 reported a loop once, so every d1 finding counts \
                        as new; write it again with --update-baseline"
            }),
            out.status.code(),
        )
    };
    // The same finding with the note, and from a file without d1's entries, which gives none: the note
    // does not move the exit code.
    let old = std::fs::read_to_string(&file).unwrap();
    let mut without: Value = serde_json::from_str(&old).unwrap();
    let entries = without["entries"].as_array_mut().unwrap();
    entries.retain(|e| e["detector"] != "d1-db-op-in-loop");
    assert_eq!(entries.len(), 1);
    without["fingerprints"] = serde_json::json!([entries[0]["fingerprint"]]);
    let d1 = || vec!["d1-db-op-in-loop".to_string()];
    for (args, code) in [
        (&[][..], 0),
        (&["--fail-on", "high"], 0),
        (&["--fail-on", "medium"], 1),
    ] {
        std::fs::write(&file, &old).unwrap();
        assert_eq!(run(args), (d1(), true, Some(code)), "{args:?}");
        std::fs::write(&file, without.to_string()).unwrap();
        assert_eq!(run(args), (d1(), false, Some(code)), "{args:?}");
    }
    std::fs::write(&file, &old).unwrap();
    run(&["--update-baseline"]);
    assert_eq!(run(&[]), (vec![], false, Some(0)));

    // A file of today, and a loop nobody accepted: new, with no such note.
    let one = procedure("Main", "for i := 1 to 9 do\nR1.Insert();");
    let two = procedure("Other", "for i := 1 to 9 do\nR2.Insert();");
    let p = since(&one, &(one.clone() + &two), |b| b);
    assert_eq!(p["findings"].as_array().unwrap().len(), 1);
    assert!(!p["diagnostics"].to_string().contains("from before d1"));
}

/// The one finding of `procedures`.
fn only(procedures: &str) -> Value {
    let found = analyze(&source(procedures), &[]);
    assert_eq!(found.len(), 1, "{found:#?}");
    found[0].clone()
}

/// The text's lines after the first sentence, `line <n>` made relative to the loop's line.
fn listed(f: &Value) -> Vec<String> {
    let at = f["primaryLocation"]["line"].as_u64().unwrap();
    let text = f["rootCause"].as_str().unwrap();
    text.split('\n')
        .skip(1)
        .map(|l| {
            let Some((n, rest)) = l
                .strip_prefix("line ")
                .and_then(|r| r.split_once([',', ':']))
            else {
                return l.to_string();
            };
            let sep = &l["line ".len() + n.len()..][..1];
            format!("+{}{sep}{rest}", n.parse::<u64>().unwrap() - at)
        })
        .collect()
}

fn operations(f: &Value) -> Vec<&str> {
    let all = f["operations"].as_array().unwrap();
    all.iter()
        .map(|o| o["operation"].as_str().unwrap())
        .collect()
}

#[test]
fn an_entry_is_a_line_and_a_table_with_the_writes_first() {
    let f = only(
        &(procedure(
            "Main",
            "for i := 1 to 9 do begin\nif R1.FindFirst() then;\nWork();\nend;",
        ) + &procedure(
            "Work",
            "if R2.FindFirst() then;\nif R2.FindFirst() then;\nR2.Insert();\nR3.Modify();",
        )),
    );
    let entries = listed(&f);
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert!(
        entries.contains(&"+2, calls Work: T2 (Insert 1, FindFirst 2) [medium]".to_string()),
        "{entries:?}"
    );
    assert!(entries.contains(&"+2, calls Work: T3 (Modify 1) [medium]".to_string()));
    assert_eq!(entries[2], "+1: T1 (FindFirst 1) [medium]");
    // ENG-1023: no entry, and no operation, above the finding.
    assert_eq!(f["severity"], "medium");
    let all = f["operations"].as_array().unwrap();
    assert!(all.iter().all(|o| o["severity"] == "medium"), "{all:#?}");
    assert_eq!(operations(&f).len(), 5);
}

/// ENG-1110: the severity shown is not that of the operations on temporary records, so they are counted
/// apart. They are listed because `T9`'s trigger writes a stored table.
#[test]
fn an_entry_counts_temporary_records_apart() {
    let entry = |body: &str| {
        let al = format!(
            "    procedure Main()\n    var i: Integer;\n    begin\nfor i := 1 to 9 do\nWork();\n    end;\n\
             \x20   local procedure Work()\n    var C: Record \"T9\"; T: Record \"T9\" temporary;\n    begin\n\
             {body}\n    end;\n}}\ntable 51029 \"T9\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} }}\n    \
             keys {{ key(PK; \"No.\") {{ }} }}\n    trigger OnModify()\n    var L: Record \"T8\";\n    begin\n\
             L.Insert();\n    end;\n"
        );
        let f = only(&al);
        let entries = listed(&f).into_iter();
        let of_t9: Vec<String> = entries.filter(|e| e.contains(": T9 (")).collect();
        let all = operations(&f).into_iter();
        (of_t9, all.filter(|o| o.ends_with(" on T9")).count())
    };
    let (stored, temporary) = ("C.Modify(true);\n", "T.Modify(true);\n");
    for (body, text, operations) in [
        (stored.to_string(), "(Modify 1) [medium]", 1),
        (
            format!("{temporary}{stored}"),
            "(Modify 1) [medium]; 1 more on a temporary record",
            2,
        ),
        (
            format!("{temporary}{stored}{temporary}"),
            "(Modify 1) [medium]; 2 more on temporary records",
            3,
        ),
        (temporary.repeat(2), "(Modify 2) [info]", 2),
    ] {
        let want = vec![format!("+1, calls Work: T9 {text}")];
        assert_eq!(entry(&body), (want, operations), "{body}");
    }
}

/// ENG-1110: a `Get` of a setup table counts as `info`, like an operation on a temporary record. The entry
/// names the call to the stored one, whichever of the two sorts first.
#[test]
fn an_entry_names_the_call_to_the_stored_record() {
    for (a, b, stored) in [
        ("T.Modify(true);", "if C.Get('') then;", "Bbb"),
        ("if C.Get('') then;", "T.Modify(true);", "Aaa"),
    ] {
        let callee = |name: &str, body: &str| {
            format!(
                "    local procedure {name}()\n    var C: Record \"T9 Setup\"; T: Record \"T9 Setup\" \
                 temporary;\n    begin\n{body}\n    end;\n"
            )
        };
        let al = format!(
            "    procedure Main()\n    var i: Integer;\n    begin\nfor i := 1 to 9 do begin\nAaa(); Bbb();\n\
             end;\n    end;\n{}{}}}\ntable 51029 \"T9 Setup\"\n{{\n    fields {{ field(1; \"No.\"; Code[20]) {{ }} \
             }}\n    keys {{ key(PK; \"No.\") {{ }} }}\n    trigger OnModify()\n    var L: Record \"T8\";\n    \
             begin\nL.Insert();\n    end;\n",
            callee("Aaa", a),
            callee("Bbb", b)
        );
        let entries = listed(&only(&al));
        let want =
            format!("+1, calls {stored}: T9 Setup (Get 1) [info]; 1 more on a temporary record");
        assert!(entries.contains(&want), "{a} {entries:?}");
    }
}

fn writes(tables: std::ops::RangeInclusive<u32>) -> String {
    let all: Vec<String> = tables.map(|t| format!("R{t}.Insert();")).collect();
    all.join("\n")
}

#[test]
fn one_line_shows_five_tables() {
    let main = "for i := 1 to 9 do\nWork();";
    let f = only(&(procedure("Main", main) + &procedure("Work", &writes(1..=7))));
    let entries = listed(&f);
    assert_eq!(entries.len(), 6, "{entries:?}");
    assert!(
        entries[..5]
            .iter()
            .all(|e| e.starts_with("+1, calls Work: T"))
    );
    assert_eq!(entries[5], "2 more tables behind the same line");
}

/// The first line alone has five of the worst entries.
#[test]
fn every_line_shows_its_worst_table_before_one_shows_a_second() {
    let main =
        "for i := 1 to 9 do begin\nWork();\nif R7.FindFirst() then;\nif R8.FindFirst() then;\nend;";
    let f = only(&(procedure("Main", main) + &procedure("Work", &writes(1..=6))));
    let entries = listed(&f);
    assert_eq!(entries.len(), 6, "{entries:?}");
    assert!(
        entries[..3]
            .iter()
            .all(|e| e.ends_with("(Insert 1) [medium]"))
    );
    assert_eq!(entries[3], "+2: T7 (FindFirst 1) [medium]");
    assert_eq!(entries[4], "+3: T8 (FindFirst 1) [medium]");
    assert_eq!(entries[5], "3 more tables behind these lines");
}

#[test]
fn lines_left_out_are_counted_apart() {
    let main = format!("for i := 1 to 9 do begin\n{}\nend;", writes(1..=7));
    let entries = listed(&only(&procedure("Main", &main)));
    assert_eq!(entries.len(), 6, "{entries:?}");
    assert_eq!(
        entries[5],
        "2 more lines in the loop with database operations"
    );
}

/// `Small` is nested once less, so it stands for nothing. It reaches one operation of `One` and two of
/// `Two`, whichever of them has the first id.
#[test]
fn a_loop_without_a_finding_is_named_once_where_most_of_its_operations_went() {
    for (one, two) in [("Aaa", "Zzz"), ("Zzz", "Aaa")] {
        let nested =
            |body: &str| format!("for i := 1 to 9 do\nfor j := 1 to 9 do begin\n{body}\nend;");
        let al = source(
            &(procedure(one, &nested("W1();"))
                + &procedure(two, &nested("W2();\nW3();"))
                + &procedure(
                    "Small",
                    "for i := 1 to 9 do begin\nW1();\nW2();\nW3();\nend;",
                )
                + &procedure("W1", "R1.Insert();")
                + &procedure("W2", "R2.Insert();")
                + &procedure("W3", "R3.Insert();")),
        );
        let found = analyze(&al, &[]);
        let small = al[..al.find("procedure Small").unwrap()].lines().count() + 3;
        let mut said = 0;
        for f in &found {
            let others: Vec<_> = f["otherLoops"].as_array().unwrap().iter().collect();
            let names_small = others.iter().any(|o| o["routineName"] == "Small");
            let in_two = f["primaryLocation"]["routineName"] == two;
            assert_eq!(names_small, in_two, "{f:#}");
            if names_small {
                said += 1;
                let text = f["rootCause"].as_str().unwrap();
                assert!(
                    text.contains(&format!("ws:Loops.al:{small}")),
                    "{small}: {text}"
                );
            }
        }
        assert_eq!(said, 1, "{found:#?}");
    }
}

/// `Own` also reaches the insert that `Nested` took, and has a finding for its other one.
#[test]
fn a_loop_with_a_finding_is_not_named_on_another() {
    let nested = "for i := 1 to 9 do\nfor j := 1 to 9 do\nWork();";
    let own = "for i := 1 to 9 do begin\nWork();\nR2.Insert();\nend;";
    let found = analyze(
        &source(
            &(procedure("Nested", nested)
                + &procedure("Own", own)
                + &procedure("Work", "R1.Insert();")),
        ),
        &[],
    );
    assert_eq!(found.len(), 2, "{found:#?}");
    for f in &found {
        assert_eq!(f["otherLoops"], serde_json::json!([]), "{f:#}");
        assert_eq!(operations(f).len(), 1);
    }
}

#[test]
fn the_identity_is_the_loop_not_what_is_in_it() {
    let key = |f: &Value| {
        ["id", "fingerprint", "looseFingerprint"].map(|k| f[k].as_str().unwrap().to_string())
    };
    let over = |r: u32, body: &str| {
        format!("if R{r}.FindSet() then\nrepeat\n{body}\nuntil R{r}.Next() = 0;")
    };
    let one = key(&only(&procedure("Main", &over(1, "R2.Insert();"))));
    // Another operation, on another line; and a loop over another record above it.
    let other = key(&only(&procedure("Main", &over(1, "i := 2;\nR3.Modify();"))));
    assert_eq!(one, other);
    let below = over(4, "i := 1;") + "\n" + &over(1, "R2.Insert();");
    assert_eq!(one, key(&only(&procedure("Main", &below))));
    // Stated: a second loop over the same record above it moves it, but not its loose fingerprint.
    let below = over(1, "i := 1;") + "\n" + &over(1, "R2.Insert();");
    let moved = key(&only(&procedure("Main", &below)));
    assert_ne!(one[1], moved[1]);
    assert_eq!(one[2], moved[2]);
    // The loose one tells loops over two tables apart.
    let another = key(&only(&procedure("Main", &over(4, "R2.Insert();"))));
    assert_ne!(one[2], another[2]);
}

#[test]
fn with_evidence_every_operation_has_its_path() {
    let al = source(
        &(procedure("Main", "for i := 1 to 9 do\nWork();")
            + &procedure("Work", "R1.Insert();\nR2.Insert();")),
    );
    let plain = analyze(&al, &[]);
    assert!(plain[0]["operations"][0].get("evidencePath").is_none());
    let found = analyze(&al, &["--with-evidence"]);
    for o in found[0]["operations"].as_array().unwrap() {
        let path = o["evidencePath"].as_array().unwrap();
        assert_eq!(path.last().unwrap()["note"], o["operation"]);
        assert_eq!(path.len(), 3, "the loop, the call, the operation");
        assert_eq!(o["inLoop"]["note"], "calls Work");
    }
}

/// Every format a person reads lists the loop's operations.
#[test]
fn the_other_formats_list_the_entries_too() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"11111111-0000-0000-0000-000000001024","name":"E1024","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let body = "for i := 1 to 9 do begin\nR1.Insert();\nR2.Insert();\nend;";
    std::fs::write(
        dir.path().join("Loops.al"),
        source(&procedure("Main", body)),
    )
    .unwrap();
    for format in ["terminal", "html", "sarif", "pr-summary"] {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(["analyze", "--detector", "d1-db-op-in-loop"])
            .args(["--format", format])
            .arg(dir.path())
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        let text = String::from_utf8(out.stdout).unwrap();
        for table in ["T1", "T2"] {
            let entry = format!(": {table} (Insert 1) [medium]");
            assert!(text.contains(&entry), "{format}: {text}");
        }
    }
}

const IGNORE: &str = "// al-sem-ignore d1-db-op-in-loop: checked";

/// A read in the loop and a write in a helper, with a comment above the lines named.
fn commented(above: &[&str], args: &[&str]) -> Vec<Value> {
    let mut al = source(
        &(procedure(
            "Main",
            "i := 0;\nfor i := 1 to 9 do begin\nif R1.FindFirst() then;\ni := i;\nWork();\nend;",
        ) + &procedure("Work", "R2.Insert();")),
    );
    for line in above {
        assert_eq!(al.matches(&format!("\n{line}")).count(), 1, "{line}");
        al = al.replace(&format!("\n{line}"), &format!("\n{IGNORE}\n{line}"));
    }
    analyze(&al, args)
}

#[test]
fn a_comment_at_an_operation_takes_it_out() {
    let all = commented(&[], &[]);
    assert_eq!(operations(&all[0]), ["Insert on T2", "FindFirst on T1"]);
    // In the loop: the write is left.
    let write = commented(&["if R1.FindFirst() then;"], &[]);
    assert_eq!(operations(&write[0]), ["Insert on T2"]);
    assert_eq!(write[0]["severity"], "medium", "as reported, not d1's own");
    // In the helper: the read is left, and it decides the title's text and the tables.
    let read = commented(&["R2.Insert();"], &[]);
    assert_eq!(operations(&read[0]), ["FindFirst on T1"]);
    assert_eq!(read[0]["affectedTables"].as_array().unwrap().len(), 1);
    let text = read[0]["rootCause"].as_str().unwrap();
    assert!(text.contains("reaches FindFirst on T1"), "{text}");
    assert!(
        text.ends_with("\n1 more operation silenced by al-sem-ignore comments"),
        "{text}"
    );
    for key in ["id", "fingerprint"] {
        assert_eq!(all[0][key], read[0][key]);
    }
}

/// The filters see the severity that is left: here that of a lock.
#[test]
fn a_filter_reads_the_severity_of_what_is_left() {
    let al = |comment: &str| {
        let main =
            format!("for i := 1 to 9 do begin\nR1.LockTable();\n{comment}\nR2.Insert();\nend;");
        source(&procedure("Main", &main))
    };
    let medium = ["--min-severity", "medium"];
    assert_eq!(analyze(&al(""), &medium).len(), 1);
    assert_eq!(analyze(&al(IGNORE), &medium), Vec::<Value>::new());
    assert_eq!(analyze(&al(IGNORE), &[])[0]["severity"], "low");
}

/// What a run notes on a finding after d1 is there too when a comment leaves another operation.
#[test]
fn what_is_left_keeps_its_binding_undecided_note() {
    let al = |comment: &str| {
        let main = format!("for i := 1 to 9 do begin\n{comment}\nR3.Insert();\nWork();\nend;");
        let work = "if R1.FindFirst() then;\nwith R2 do Commit();";
        source(&(procedure("Main", &main) + &procedure("Work", work)))
    };
    let capped = |comment: &str| {
        let found = analyze(&al(comment), &[]);
        assert_eq!(found.len(), 1, "{found:#?}");
        found[0]["confidence"]["cappedBy"]
            .as_array()
            .is_some_and(|c| c.iter().any(|c| c == "binding-undecided"))
    };
    assert!(!capped(""), "the insert is not in the undecided routine");
    assert!(capped(IGNORE));
}

#[test]
fn a_finding_goes_when_no_operation_is_left() {
    let both = ["if R1.FindFirst() then;", "R2.Insert();"];
    assert_eq!(commented(&both, &[]).len(), 0);
}

#[test]
fn a_comment_at_the_loop_silences_all_of_it() {
    assert_eq!(commented(&["for i := 1 to 9 do begin"], &[]).len(), 0);
}

/// One that covers an operation of d1 speaks for that operation, though a loop is there too.
#[test]
fn a_comment_at_an_operation_does_not_speak_for_a_loop_there() {
    let left = |main: &str| -> Vec<String> {
        let al = source(&(procedure("Main", main) + &procedure("Work", "R2.Insert();")));
        let found = analyze(&al, &[]);
        let all = found.iter().flat_map(operations);
        all.map(str::to_string).collect()
    };
    // The loop's own condition.
    let condition = "while R1.FindFirst() do begin\nWork();\nR1.Delete();\nend;";
    assert_eq!(left(condition).len(), 3);
    let rest = left(&format!("{IGNORE}\n{condition}"));
    assert_eq!(rest, ["Insert on T2", "Delete on T1"]);
    // The line before another loop.
    let before = |comment: &str| {
        format!(
            "for i := 1 to 9 do begin\nR1.Modify(); {comment}\nfor j := 1 to 9 do begin\ni := i;\n\
             R3.Insert();\nend;\nend;"
        )
    };
    assert_eq!(left(&before("")).len(), 2);
    assert_eq!(left(&before(IGNORE)), ["Insert on T3"]);
    // It covers no operation: it speaks for the loop.
    let repeat = |comment: &str| {
        format!("if R1.FindSet() then\n{comment}\nrepeat\nWork();\nuntil R1.Next() = 0;")
    };
    assert!(left(&repeat("")).contains(&"Insert on T2".to_string()));
    assert_eq!(left(&repeat(IGNORE)), Vec::<String>::new());
}

/// The run's notes on what comments hide.
fn hidden(v: &Value) -> Vec<String> {
    let notes = v["diagnostics"].as_array().unwrap().iter();
    let notes = notes.map(|d| d["message"].as_str().unwrap().to_string());
    notes.filter(|m| m.contains("al-sem-ignore")).collect()
}

/// The note leaves out what a filter or a baseline would have dropped without the comment too.
#[test]
fn the_note_counts_what_the_run_would_have_shown() {
    let calls = |name: &str, comment: &str, body: &str| {
        let body = format!("{comment}\nfor i := 1 to 9 do begin\n{body}\nend;");
        procedure(name, &body)
    };
    let work = procedure("Lock", "R1.LockTable();") + &procedure("Work", "R2.Insert();");
    let old = calls("Aaa", IGNORE, "Lock();") + &work;
    let new =
        calls("Aaa", IGNORE, "Lock();\nWork();") + &calls("Bbb", "", "Lock();\nWork();") + &work;
    let silence = |v: &Value| -> Option<String> {
        let note = hidden(v).pop()?;
        let n = note.split(" silence ").nth(1).unwrap();
        Some(n[..1].to_string())
    };
    for (least, n) in [("info", Some("2")), ("medium", Some("1")), ("high", None)] {
        let v = report(&source(&new), &["--min-severity", least]);
        assert_eq!(v["payload"]["findings"], serde_json::json!([]), "{least}");
        assert_eq!(silence(&v).as_deref(), n, "{least}");
    }
    // Accepted with the lock only; and with the insert.
    for (accepted, n) in [(&old, Some("1")), (&new, None)] {
        let v = since(accepted, &new, |b| b);
        assert_eq!(v["findings"], serde_json::json!([]), "{accepted}");
        assert_eq!(silence(&v).as_deref(), n, "{accepted}");
    }
}

/// A comment at every loop that reaches it leaves nothing to say.
#[test]
fn a_loop_with_its_own_comment_is_not_named() {
    let two = |second: &str| {
        let body = "for i := 1 to 9 do\nWork();";
        source(
            &(procedure("Aaa", &format!("{IGNORE}\n{body}"))
                + &procedure("Bbb", &format!("{second}\n{body}"))
                + &procedure("Work", "R1.Insert();")),
        )
    };
    assert_eq!(hidden(&report(&two(""), &[])).len(), 1);
    assert_eq!(hidden(&report(&two(IGNORE), &[])).len(), 0);
    // Nested loops are not two places that reach it.
    for body in ["R1.Insert();", "Work();"] {
        let left = |outer: &str, inner: &str| {
            let nested = format!(
                "{outer}\nfor i := 1 to 9 do\n{inner}\nfor j := 1 to 9 do begin\ni := i;\n{body}\nend;"
            );
            let v = report(
                &source(&(procedure("Aaa", &nested) + &procedure("Work", "R1.Insert();"))),
                &[],
            );
            assert_eq!(hidden(&v), Vec::<String>::new(), "{nested}");
            v["payload"]["findings"].as_array().unwrap().len()
        };
        assert_eq!(
            left(IGNORE, "") + left("", IGNORE),
            1,
            "one of the two has it"
        );
    }
}

/// Three are named, in every format.
#[test]
fn the_note_names_three_operations() {
    let body = "for i := 1 to 9 do\nWork();";
    let work = (1..=5).map(|t| format!("R{t}.Insert();\n"));
    let al = source(
        &(procedure("Aaa", &format!("{IGNORE}\n{body}"))
            + &procedure("Bbb", body)
            + &procedure("Work", &work.collect::<String>())),
    );
    for format in ["json", "terminal", "html", "sarif", "pr-summary"] {
        let text = output(&[("Loops.al", &al)], format, &[]);
        assert!(
            text.contains("comments in loops silence 5 d1 operations"),
            "{format}: {text}"
        );
        assert_eq!(
            text.matches("also from the loop at").count(),
            3,
            "{format}: {text}"
        );
        assert!(text.contains("; and 2 more"), "{format}: {text}");
    }
}

/// An operation belongs to one loop, so a comment there hides it for the others: the run says so.
#[test]
fn a_run_says_what_comments_hide_from_other_loops() {
    let touch =
        "    local procedure Touch(var R: Record \"T1\")\n    begin\nR.Insert();\n    end;\n";
    let said = |record: &str, at: &str| -> (usize, Vec<String>, String) {
        let calls = |name: &str, record: &str| {
            let var = "    var i: Integer; C: Record \"T1\"; T: Record \"T1\" temporary;";
            let body =
                format!("for i := 1 to 9 do begin // {name}\ni := i;\nTouch({record});\nend;");
            format!("    procedure {name}()\n{var}\n    begin\n{body}\n    end;\n")
        };
        let al = source(&(calls("Aaa", "C") + &calls("Bbb", record) + touch));
        assert_eq!(al.matches(at).count(), 1);
        let v = report(&al.replace(at, &format!("{IGNORE}\n{at}")), &[]);
        let found = v["payload"]["findings"].as_array().unwrap().len();
        (found, hidden(&v), al)
    };
    let line = |al: &str, text: &str| al[..al.find(text).unwrap()].matches('\n').count() + 1;
    let at_loop = "for i := 1 to 9 do begin // Aaa";
    let (found, notes, al) = said("C", at_loop);
    assert_eq!(found, 0);
    // The comment's own line moves what is below it by one.
    let (insert, other) = (line(&al, "R.Insert();") + 1, line(&al, "begin // Bbb") + 1);
    assert_eq!(
        notes,
        [format!(
            "al-sem-ignore comments in loops silence 1 d1 operation that other loops reach too, so no loop \
             shows it: Insert on T1 at ws:Loops.al:{insert}, also from the loop at ws:Loops.al:{other}"
        )]
    );
    // The other one only writes a temporary record.
    assert_eq!(said("T", at_loop).1, Vec::<String>::new());
    // A comment at the operation itself speaks for every loop: nothing to say.
    let (found, notes, _) = said("C", "R.Insert();");
    assert_eq!((found, notes), (0, Vec::new()));
}

/// `Small` is named for the operation it shares with `Two`, until a comment takes that one out.
#[test]
fn a_loop_is_not_named_for_what_a_comment_took_out() {
    let named = |comment: &str| {
        let nested = "for i := 1 to 9 do\nfor j := 1 to 9 do begin\nWork();\nR4.Insert();\nend;";
        let al = source(
            &(procedure("Two", nested)
                + &procedure("Small", "for i := 1 to 9 do\nWork();")
                + &procedure("Work", &format!("{comment}\nR2.Insert();"))),
        );
        let found = analyze(&al, &[]);
        assert_eq!(found.len(), 1, "{found:#?}");
        found[0]["otherLoops"].as_array().unwrap().len()
    };
    assert_eq!((named(""), named(IGNORE)), (1, 0));
}

/// The baseline compares what the comments leave.
#[test]
fn a_silenced_operation_does_not_bring_an_accepted_loop_back() {
    let main = |more: &str| {
        let body = format!("for i := 1 to 9 do begin\nif R1.FindFirst() then;\n{more}\nend;");
        procedure("Main", &body)
    };
    let back = |more: &str| since(&main(""), &main(more), |b| b)["findings"].clone();
    assert_eq!(back("R2.Insert();").as_array().unwrap().len(), 1);
    let silenced = format!("i := i;\n{IGNORE}\nR2.Insert();");
    assert_eq!(back(&silenced), serde_json::json!([]));
}

/// ENG-963, one level down: the loop's worst severity stays, one operation's does not. On a temporary
/// record the `Modify` counts as `info`, and is listed because its trigger writes a real table.
#[test]
fn an_accepted_loop_comes_back_when_one_operation_gets_worse() {
    let table = "table 51029 \"T9\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \
                 \"No.\") { } }\n    trigger OnModify()\n    var L: Record \"T8\";\n    begin\nL.Insert();\n    \
                 end;\n";
    let with = |record: &str| {
        let var =
            "    var i: Integer; C: Record \"T9\"; T: Record \"T9\" temporary; R1: Record \"T1\";";
        let body = format!("for i := 1 to 9 do begin\nR1.Insert();\nTouch({record});\nend;");
        // `source` closes the last object.
        format!(
            "    procedure Main()\n{var}\n    begin\n{body}\n    end;\n    local procedure Touch(var R: \
             Record \"T9\")\n    begin\nR.Modify(true);\n    end;\n}}\n{table}"
        )
    };
    let worse = since(&with("T"), &with("C"), |b| b);
    let f = &worse["findings"][0];
    let modify = operations(f).iter().position(|o| *o == "Modify on T9");
    assert_eq!(
        f["changedSinceAccepted"],
        serde_json::json!({
            "newOperations": [],
            "maybeRenamed": false,
            "worseOperations": [f["operations"][modify.unwrap()]["id"]],
            "ranksHigher": false,
        })
    );
    let text = f["rootCause"].as_str().unwrap();
    assert!(
        text.contains("\nChanged since the baseline: 1 operation worse than accepted (line "),
        "{text}"
    );
    // Better, or as it was.
    for (then, now) in [("C", "T"), ("T", "T")] {
        let same = since(&with(then), &with(now), |b| b);
        assert_eq!(same["findings"], serde_json::json!([]), "{then} {now}");
    }
}

/// A read above the loop takes the number of the loop's own: the finding comes back, and says that it
/// may be no more than that. Not with a new write beside it.
#[test]
fn a_renumbered_operation_is_not_called_new_without_a_word() {
    let read = "if R1.FindFirst() then;";
    let main = |above: &str, more: &str| {
        let body = format!("{above}\nfor i := 1 to 9 do begin\n{read}\n{more}\nend;");
        procedure("Main", &body)
    };
    let said = |after: &str| {
        let v = since(&main("", ""), after, |b| b);
        let f = &v["findings"][0];
        let text = f["rootCause"].as_str().unwrap().to_string();
        (text, f["changedSinceAccepted"]["maybeRenamed"].clone())
    };
    let may = "may only have been renumbered or renamed";
    let (renumbered, flag) = said(&main(read, ""));
    assert!(
        renumbered.contains("1 new operation (") && renumbered.contains(may),
        "{renumbered}"
    );
    assert_eq!(flag, true);
    let (mixed, flag) = said(&main(read, "R2.Insert();"));
    assert!(
        mixed.contains("2 new operations (") && !mixed.contains(may),
        "{mixed}"
    );
    assert_eq!(flag, false);
}

/// `--group-by table` takes the first.
#[test]
fn the_worst_operations_table_comes_first() {
    let first = |body: &str| {
        let f = only(&procedure(
            "Main",
            &format!("for i := 1 to 9 do begin\n{body}\nend;"),
        ));
        assert_eq!(f["affectedTables"].as_array().unwrap().len(), 2);
        f["affectedTables"][0].to_string()
    };
    assert!(first("if R1.FindFirst() then;\nR2.Insert();").contains("51022"));
    assert!(first("if R2.FindFirst() then;\nR1.Insert();").contains("51021"));
}

/// Two equally severe loops in two files: the order of the files decides nothing.
#[test]
fn the_files_order_does_not_choose_the_loop() {
    let work = source(&procedure("Work", "R1.Insert();").replace("local ", ""));
    let caller = |id: u32| {
        format!(
            "codeunit {id} \"C{id}\"\n{{\n    procedure Main()\n    var i: Integer; L: Codeunit \
             \"Loops\";\n    begin\nfor i := 1 to 9 do\nL.Work();\n    end;\n}}\n"
        )
    };
    let (one, two) = (caller(51031), caller(51032));
    let said = |files: [(&str, &str); 3]| {
        let v = report_files(&files, &[]);
        let found = v["payload"]["findings"].as_array().unwrap().clone();
        assert_eq!(found.len(), 1, "{found:#?}");
        let first_line = found[0]["rootCause"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .unwrap();
        (
            found[0]["id"].clone(),
            found[0]["fingerprint"].clone(),
            first_line.to_string(),
        )
    };
    assert_eq!(
        said([("a.al", &one), ("b.al", &two), ("c.al", &work)]),
        said([("c.al", &one), ("b.al", &work), ("a.al", &two)])
    );
}

/// d1 reported a workspace operation at the operation, never at the call.
#[test]
fn a_comment_at_a_call_in_the_workspace_silences_nothing() {
    assert_eq!(operations(&commented(&["Work();"], &[])[0]).len(), 2);
}
