//! ENG-1365: `policy check` says how many routines pass a rule although alsem didn't see everything they run.
//! They used to count as passed like any other.

use std::path::Path;

use serde_json::{Value, json};

const FAR: &str = "70470470-0000-4000-8000-000000001365";

/// `Seen` does nothing. `Faced` calls an interface that another app may implement, `Under` calls `Faced`.
/// `Twice` has that gap and a second one: code of an app that is loaded without source. `Breaks` has a gap too,
/// but breaks the rule itself.
const PEAT: &str = r#"interface "IPeat" { procedure Dig(); }
codeunit 50910 "Peat Work"
{
    procedure Seen() begin end;
    procedure Faced(P: Interface "IPeat") begin P.Dig(); end;
    procedure Under(P: Interface "IPeat") begin Faced(P); end;
    procedure Twice(P: Interface "IPeat") var F: Codeunit "Far Peat"; begin P.Dig(); F.Cut(); end;
    procedure Breaks(P: Interface "IPeat") begin P.Dig(); Commit(); end;
}
"#;
const SEEN: &str = r#"codeunit 50910 "Peat Work"
{
    procedure Seen() begin end;
}
"#;
/// An object header cut by `#if`: alsem can't read the object, so no rule lets anything pass.
const CUT: &str = r#"codeunit 50911
#if CLEAN
"Peat Old"
#else
"Peat New"
#endif
{
    procedure Lost() begin end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// `policy check` of `files` with one rule against a commit, `more` being further text of the rule.
fn run(files: &[(&str, &str)], more: &str, args: &[&str]) -> String {
    let rule = format!("{more}    when:\n      capability.op: commit\n");
    run_rule(files, 1, &rule, args)
}

/// The same with a rule of its own, for a policy of that `version`.
fn run_rule(files: &[(&str, &str)], version: u8, rule: &str, args: &[&str]) -> String {
    let far = json!([{"id": FAR, "name": "Far", "publisher": "probe", "version": "1.0.0.0"}]);
    run_with(far, files, version, rule, args)
}

/// `Far` lies beside our app in every run; `needs` is what our app declares.
fn run_with(
    needs: Value,
    files: &[(&str, &str)],
    version: u8,
    rule: &str,
    args: &[&str],
) -> String {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    let app = json!({
        "id": "70470470-0000-4000-8000-000000001366", "name": "Peat", "publisher": "t", "version": "1.0.0.0",
        "dependencies": needs,
    });
    write(&ws.join("app.json"), &app.to_string());
    for (name, code) in files {
        write(&ws.join("src").join(name), code);
    }
    let symbols = json!({
        "RuntimeVersion": "13.0", "AppId": FAR, "Name": "Far", "Publisher": "probe", "Version": "1.0.0.0",
        "Codeunits": [{"Id": 50950, "Name": "Far Peat", "Methods": [{"Id": 1, "Name": "Cut"}]}],
    });
    let far = ws.join(".alpackages/far.app");
    let symbols = symbols.to_string();
    crate::symbol_app::write_source_app(&far, FAR, "Far", "1.0.0.0", &symbols, &[], "");
    let policy = ws.join("own.yaml");
    write(
        &policy,
        &format!(
            "version: {version}\nrules:\n  - id: no-commit\n    severity: high\n    onUnknown: fail-open\n{rule}"
        ),
    );
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["policy", "check", ws.to_str().unwrap(), "--policy"])
        .arg(&policy)
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    String::from_utf8(out.stdout).unwrap()
}

/// The rule's own entry in the JSON.
fn rule(files: &[(&str, &str)], more: &str, args: &[&str]) -> Value {
    let args = [&["--format", "json"], args].concat();
    let v: Value = serde_json::from_str(&run(files, more, &args)).unwrap();
    v["ruleSummaries"][0].clone()
}

/// How many were not fully seen, each reason with its count, and the names in alphabetical order.
fn seen(rule: &Value) -> (u64, Vec<(String, u64)>, Vec<String>) {
    let v = &rule["passedNotFullySeen"];
    let text = |v: &Value| v.as_str().unwrap().to_string();
    let reasons = (v["reasons"].as_array().unwrap().iter())
        .map(|r| (text(&r["reason"]), r["routines"].as_u64().unwrap()))
        .collect();
    let mut first: Vec<String> = v["first"].as_array().unwrap().iter().map(text).collect();
    first.sort();
    (v["routines"].as_u64().unwrap(), reasons, first)
}

fn named(names: &[&str]) -> Vec<String> {
    (names.iter())
        .map(|n| format!(r#"Codeunit "Peat Work"::{n}"#))
        .collect()
}

const ONE_FILE: &[(&str, &str)] = &[("peat.al", PEAT)];

/// A gap in the routine or below it counts, once for each routine and once for each of its reasons. One that
/// breaks the rule doesn't count, nor does one that was fully seen.
#[test]
fn a_pass_with_a_gap_is_counted_with_its_reasons() {
    let r = rule(ONE_FILE, "", &[]);
    let want = vec![
        ("interface-open-world".to_string(), 3),
        ("opaque-dependency".to_string(), 1),
    ];
    assert_eq!(
        seen(&r),
        (3, want, named(&["Faced", "Twice", "Under"])),
        "{r:#}"
    );
    assert_eq!(r["passedNotFullySeen"].get("routinesNotListed"), None);
    assert_eq!(r["routinesMatched"], 1, "{r:#}");

    let text = run(ONE_FILE, "", &["--format", "human"]);
    let passed = r["routinesPassed"].as_u64().unwrap();
    let line = format!(
        "\t\tFor 3 of {passed} passed procedures, alsem didn't see everything they run: an interface that other code may implement (3), a procedure without source (1). With `requireCoverage: complete` they don't pass.\n"
    );
    assert!(text.contains(&line), "{text}");
    let sarif = run(ONE_FILE, "", &["--format", "sarif"]);
    assert!(!sarif.contains("didn't see everything"), "{sarif}");
}

/// Nothing is said where every pass was fully seen, where the rule lets no gap pass, and where it asks only for
/// the routine's own body.
#[test]
fn no_gap_says_nothing() {
    for (files, more) in [
        (&[("peat.al", SEEN)][..], ""),
        (ONE_FILE, "    requireCoverage: complete\n"),
        (ONE_FILE, "    facts: direct\n"),
    ] {
        let r = rule(files, more, &[]);
        assert!(r["routinesPassed"].as_u64().unwrap() > 0, "{more}: {r:#}");
        assert_eq!(r.get("passedNotFullySeen"), None, "{more}: {r:#}");
        let text = run(files, more, &["--format", "human"]);
        assert!(!text.contains("didn't see everything"), "{more}: {text}");
    }
}

/// The counts of a rule that isn't checked, because alsem doesn't find the table it names, say nothing. So
/// nothing is said about its passes either. The same rule with a table that is there says it.
#[test]
fn a_rule_that_is_not_checked_says_nothing_about_passes() {
    let table = r#"table 50913 "Peat Bog" { fields { field(1; Nr; Integer) { } } }"#;
    let files = &[("peat.al", PEAT), ("bog.al", table)][..];
    for (name, checked) in [("Peat Bog", true), ("Peat Bag", false)] {
        let rule = format!(
            "    when:\n      capability.op: insert\n      capability.resource.table.name: {name}\n"
        );
        let json = run_rule(files, 1, &rule, &["--format", "json"]);
        let v: Value = serde_json::from_str(&json).unwrap();
        let r = &v["ruleSummaries"][0];
        assert_eq!(r.get("notChecked").is_none(), checked, "{name}: {r:#}");
        let told = r.get("passedNotFullySeen").is_some();
        assert_eq!(told, checked, "{name}: {r:#}");
        let text = run_rule(files, 1, &rule, &["--format", "human"]);
        let told = text.contains("didn't see everything");
        assert_eq!(told, checked, "{name}: {text}");
    }
}

/// Where an object could not be read, no routine passes, so none passes with a gap.
#[test]
fn an_object_that_is_not_read_takes_every_pass_back() {
    let r = rule(&[("peat.al", PEAT), ("cut.al", CUT)], "", &[]);
    assert_eq!(r["routinesPassed"], 0, "{r:#}");
    assert_eq!(r.get("passedNotFullySeen"), None, "{r:#}");
}

/// A run of an object by number has two reasons. The text says only the one that tells why; the JSON keeps both.
#[test]
fn a_run_by_number_is_told_once_in_the_text() {
    for (more, want) in [
        ("", 1),
        (
            "    procedure Later(No: Integer) begin Codeunit.Run(No); end;\n",
            2,
        ),
    ] {
        let code = format!(
            "codeunit 50910 \"Peat Work\"\n{{\n    procedure Started(No: Integer) begin Codeunit.Run(No); end;\n{more}}}\n"
        );
        let files = &[("peat.al", code.as_str())][..];
        let r = rule(files, "", &[]);
        let (routines, mut reasons, _) = seen(&r);
        reasons.sort();
        let both = ["dynamic-dispatch", "object-run-unresolved"].map(|r| (r.to_string(), want));
        assert_eq!((routines, reasons), (want, both.to_vec()), "{r:#}");
        let text = run(files, "", &["--format", "human"]);
        let why = format!("run: an object that is only known at run time ({want}). With `require");
        assert!(text.contains(&why), "{text}");
    }
}

/// An object that the code names is not "only known at run time": it is in an app that isn't read.
#[test]
fn a_run_of_a_named_object_is_not_called_unknown() {
    let code = r#"codeunit 50910 "Peat Work"
{
    procedure Started() begin Codeunit.Run(Codeunit::"Far Peat"); end;
}
"#;
    let text = run(
        &[("peat.al", code)],
        "",
        &["--single-app", "--format", "human"],
    );
    let why = "run: a call that alsem can't follow (1). With --single-app, calls";
    assert!(text.contains(why), "{text}");
}

/// `Cuts` has an `#if` inside a statement: alsem reads one of the two. `Under` calls it.
const CUTS: &str = r#"codeunit 50910 "Peat Work"
{
    procedure Cuts()
    begin
        if
#if OLD
            Ready()
#else
            Codeunit.Run(Codeunit::"Peat Help")
#endif
        then;
    end;
    procedure Under() begin Cuts(); end;
    local procedure Ready(): Boolean begin exit(true); end;
}
codeunit 50912 "Peat Help" { }
"#;

/// A rule that only the procedure's own body can break counts the gaps of that body, and no other: with
/// `facts: direct`, with `capability.via: self`, and with `requires`. The last can't ask for a full view.
#[test]
fn a_rule_about_the_own_body_counts_the_gaps_of_that_body() {
    let direct = "    facts: direct\n    when:\n      capability.op: insert\n";
    let via = "    when:\n      capability.op: insert\n      capability.via: self\n";
    let pin = "    when:\n      write.field: Size\n    requires:\n      rule.kind: TestField\n";
    for (version, text, strict) in [(1, direct, true), (1, via, true), (2, pin, false)] {
        let files = &[("peat.al", CUTS)][..];
        let json = run_rule(files, version, text, &["--format", "json"]);
        let v: Value = serde_json::from_str(&json).unwrap();
        let why = vec![("statement-varies-by-build".to_string(), 1)];
        let want = (1, why, named(&["Cuts"]));
        assert_eq!(seen(&v["ruleSummaries"][0]), want, "{text}: {v:#}");
        let human = run_rule(files, version, text, &["--format", "human"]);
        assert!(human.contains("varies by build (1)."), "{text}: {human}");
        let advice = human.contains("With `requireCoverage: complete`");
        assert_eq!(advice, strict, "{text}: {human}");
        // Another app's code can't change what this body does.
        let args = ["--format", "human", "--single-app"];
        let alone = run_rule(files, version, text, &args);
        let told = alone.contains("With --single-app");
        assert!(
            alone.contains("varies by build (1).") && !told,
            "{text}: {alone}"
        );

        let files = ONE_FILE;
        let json = run_rule(files, version, text, &["--format", "json"]);
        assert!(!json.contains("passedNotFullySeen"), "{text}: {json}");
    }
}

/// The other gaps of a body: an `#if` in a call, a record that only one build declares, a parse error.
#[test]
fn every_gap_of_the_own_body_is_counted() {
    let direct = "    facts: direct\n    when:\n      capability.op: insert\n";
    for (reasons, code) in [
        (
            // The call is a statement, and the `#if` stands inside it.
            &["call-varies-by-build", "statement-varies-by-build"][..],
            r#"codeunit 50910 "Peat Work"
{
    procedure Cuts()
    begin
        Dig(
#if OLD
            1
#else
            2
#endif
        );
    end;
    local procedure Dig(Deep: Integer) begin end;
}
"#,
        ),
        (
            &["own-record-varies-by-build"][..],
            r#"table 50913 "Peat Row"
{
    fields { field(1; Nr; Integer) { } }
    keys { key(PK; Nr) { } }
    procedure Cuts()
    var
        Deep: Integer;
#if OLD
        Rec: Record "Peat Row";
#endif
    begin
        Rec.Modify();
    end;
}
"#,
        ),
        (
            &["parse-incomplete"][..],
            r#"codeunit 50910 "Peat Work"
{
    procedure Cuts() var Deep: Integer; begin Deep := ; Deep := 2; end;
}
"#,
        ),
    ] {
        let json = run_rule(&[("peat.al", code)], 1, direct, &["--format", "json"]);
        let v: Value = serde_json::from_str(&json).unwrap();
        let (routines, mut told, _) = seen(&v["ruleSummaries"][0]);
        told.sort();
        let want: Vec<_> = reasons.iter().map(|r| (r.to_string(), 1)).collect();
        assert_eq!((routines, told), (1, want), "{v:#}");
    }
}

/// `--single-app` leaves the other apps out: the line says so, and without a gap there is no line.
#[test]
fn a_run_without_the_other_apps_says_so() {
    let text = run(
        &[("peat.al", SEEN)],
        "",
        &["--single-app", "--format", "human"],
    );
    assert!(!text.contains("--single-app"), "{text}");

    let r = rule(ONE_FILE, "", &["--single-app"]);
    let (routines, reasons, _) = seen(&r);
    assert_eq!((routines, reasons[1].1), (3, 1), "{r:#}");
    assert_eq!(reasons[1].0, "external-target", "{r:#}");
    let text = run(ONE_FILE, "", &["--single-app", "--format", "human"]);
    let want =
        "(1). With --single-app, calls into other apps are not followed. With `requireCoverage";
    assert!(text.contains(want), "{text}");
}

/// The sentence about other apps stands only where ours needs one that is loaded. Here one lies beside ours
/// that ours doesn't need, so a run without `--single-app` wouldn't follow a call into it either.
#[test]
fn an_app_that_ours_does_not_need_is_not_left_out() {
    let code = r#"interface "IPeat" { procedure Dig(); }
codeunit 50910 "Peat Work"
{
    procedure Given(P: Interface "IPeat") begin P.Dig(); end;
}
"#;
    let rule = "    when:\n      capability.op: insert\n";
    for (needs, told) in [
        (json!([]), false),
        (
            json!([{"id": FAR, "name": "Far", "publisher": "probe", "version": "1.0.0.0"}]),
            true,
        ),
    ] {
        let args = ["--single-app", "--format", "human"];
        let text = run_with(needs, &[("peat.al", code)], 1, rule, &args);
        assert!(text.contains("For 1 of "), "{text}");
        assert_eq!(text.contains("With --single-app"), told, "{text}");
    }
}

/// The list has 100 names and says how many it leaves out.
#[test]
fn a_long_list_says_how_many_it_leaves_out() {
    let body: String = (0..103)
        .map(|n| format!("    procedure Row{n}(P: Interface \"IPeat\") begin P.Dig(); end;\n"))
        .collect();
    let code = format!(
        "interface \"IPeat\" {{ procedure Dig(); }}\ncodeunit 50910 \"Peat Work\"\n{{\n{body}}}\n"
    );
    let r = rule(&[("peat.al", &code)], "", &[]);
    let (routines, _, first) = seen(&r);
    assert_eq!((routines, first.len()), (103, 100), "{r:#}");
    assert_eq!(r["passedNotFullySeen"]["routinesNotListed"], 3, "{r:#}");
}
