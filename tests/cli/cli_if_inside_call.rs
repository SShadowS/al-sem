//! ENG-1026: an `#if` inside a call. al-sem reads one build's call there, so another build may call a
//! routine, and pass it a stored record, that al-sem never sees. Every name in the call's text counts as
//! called, and what the calling routine does is never fully known.

use std::process::Command;

/// `Fill` inserts its `var ... temporary` parameter in a loop; `Good` passes a temporary record. `Other`
/// is the same pair with no `#if` near it. `{bad}` is the routine whose call holds the `#if`.
const SOURCE: &str = r#"table 50300 "IC Row"
{
    fields { field(1; PK; Integer) { } }
    keys { key(PK; PK) { } }
}

table 50302 "IC Log"
{
    fields { field(1; PK; Integer) { } }
    keys { key(PK; PK) { } }

    trigger OnInsert()
    var
        Ops: Codeunit "IC Ops";
    begin
        Rec.Modify();
        Ops.AfterLog();
    end;
}

codeunit 50301 "IC Ops"
{
    procedure AfterLog()
    begin
    end;

    procedure LogGood()
    var
        Tmp: Record "IC Log" temporary;
    begin
        Tmp.Insert(true);
    end;

    local procedure Own(var X: Record "IC Row"; A: Integer)
    begin
        while X.PK < A do
            X.Insert();
    end;

    procedure OwnGood()
    var
        Tmp: Record "IC Row" temporary;
    begin
        Own(Tmp, 1);
    end;

    procedure Fill(var X: Record "IC Row" temporary; A: Integer)
    begin
        while X.PK < A do
            X.Insert();
        AfterFill();
    end;

    procedure AfterFill()
    begin
    end;

    procedure Good()
    var
        Tmp: Record "IC Row" temporary;
    begin
        Fill(Tmp, 1);
    end;

    procedure FillOld(var X: Record "IC Row"; A: Integer)
    begin
    end;

    procedure Other(var X: Record "IC Row" temporary; A: Integer)
    begin
        while X.PK < A do
            X.Insert();
    end;

    procedure OtherGood()
    var
        Tmp: Record "IC Row" temporary;
    begin
        Other(Tmp, 1);
    end;

    procedure Quiet(A: Integer; B: Integer)
    begin
    end;

    procedure Commits(): Integer
    begin
        Commit();
    end;

{bad}
}
"#;

/// Another build calls another procedure, spelled in capitals.
const OTHER_NAME: &str = r#"
    procedure Bad()
    var
        R: Record "IC Row";
    begin
#if OLD
        FillOld(R,
#else
        FILL(R,
#endif
            1);
    end;
"#;

/// Each arm ends the call itself, so only one arm's record is read.
const EACH_ARM_CLOSES: &str = r#"
    procedure Fill(A: Integer; var X: Record "IC Row" temporary)
    begin
        while X.PK < A do
            X.Insert();
    end;

    procedure GoodLast()
    var
        Tmp: Record "IC Row" temporary;
    begin
        Fill(1, Tmp);
    end;

    procedure Bad()
    var
        Tmp: Record "IC Row" temporary;
        R: Record "IC Row";
    begin
        Fill(1,
#if OLD
            Tmp);
#else
            R);
#endif
    end;
"#;

/// The arguments of all arms together fit another overload; the name stands in quotes.
const OTHER_OVERLOAD: &str = r#"
    procedure Fill(var X: Record "IC Row" temporary)
    begin
        while X.PK < 9 do
            X.Insert();
    end;

    procedure GoodAlone()
    var
        Tmp: Record "IC Row" temporary;
    begin
        Fill(Tmp);
    end;

    procedure Bad()
    var
        R: Record "IC Row";
    begin
        "Fill"(R
#if OLD
            , 1
#endif
        );
    end;
"#;

/// Another build commits, in an argument of the arm al-sem does not read; the call it reads resolves.
const COMMITS_IN_ONE_ARM: &str = r#"
    procedure Bad()
    begin
        Quiet(1,
#if OLD
            2);
#else
            Commits());
#endif
    end;
"#;

/// Another build passes a stored record to the `local` procedure.
const CALLS_THE_LOCAL_ONE: &str = r#"
    procedure Bad()
    var
        R: Record "IC Row";
    begin
#if OLD
        FillOld(R,
#else
        Own(R,
#endif
            1);
    end;
"#;

struct Ws(tempfile::TempDir);

impl Ws {
    fn new(bad: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"37373737-0000-4000-8000-000000000078","name":"IC","publisher":"t","version":"1.0.0.0"}"#,
        )
        .unwrap();
        let source = SOURCE.replace("{bad}", bad);
        // Each row needs the parser to read the file whole: lost code has its own rule (ENG-593).
        assert!(al_syntax::parse(&source).recovery.is_none(), "{source}");
        std::fs::write(dir.path().join("src/a.al"), source).unwrap();
        Self(dir)
    }

    fn json(&self, command: &str, args: &[&str]) -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args([command, self.0.path().to_str().unwrap()])
            .args(args)
            .args(["--format", "json"])
            .env("RUST_LOG", "off")
            .output()
            .expect("spawn alsem");
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{args:?}: {e}: {}", String::from_utf8_lossy(&out.stderr)))
    }

    /// The answer, and whether the `#if` is given as a reason.
    fn prove(&self, routine: &str, question: &str) -> (String, bool) {
        let selector = format!("IC Ops.{routine}");
        let doc = self.json("prove", &[&selector, question]);
        let result = &doc["payload"]["result"];
        let names_it = result["blockedBy"].to_string().contains("holds an #if");
        (
            result["answer"].as_str().unwrap_or("?").to_string(),
            names_it,
        )
    }

    /// The routines whose insert d1 reports.
    fn d1(&self) -> Vec<String> {
        let args = ["--detector", "d1-db-op-in-loop", "--scope", "all"];
        let doc = self.json("analyze", &args);
        let mut out: Vec<String> = doc["payload"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["primaryLocation"]["routineName"].to_string())
            .collect();
        out.sort();
        out
    }
}

/// Without a `Bad` every caller passes a temporary record, so d1 is silent; with it only `Fill`'s
/// insert comes back.
#[test]
fn d1_keeps_an_insert_that_a_call_with_an_if_may_reach() {
    assert!(Ws::new("").d1().is_empty(), "precondition");
    for (form, bad) in [
        ("other name", OTHER_NAME),
        ("each arm closes", EACH_ARM_CLOSES),
        ("other overload", OTHER_OVERLOAD),
    ] {
        let d1 = Ws::new(bad).d1();
        assert!(!d1.is_empty(), "{form}: d1 is silent");
        assert!(d1.iter().all(|r| r == "\"Fill\""), "{form}: {d1:?}");
    }
    // The rule for a `local` procedure without the keyword is another one.
    assert_eq!(Ws::new(CALLS_THE_LOCAL_ONE).d1(), ["\"Own\""]);
}

#[test]
fn prove_does_not_deny_what_another_build_may_do() {
    let unknown = ("unknown".to_string(), true);
    let ws = Ws::new(COMMITS_IN_ONE_ARM);
    assert_eq!(ws.prove("Bad", "may-commit"), unknown);
    for (form, bad) in [
        ("other name", OTHER_NAME),
        ("each arm closes", EACH_ARM_CLOSES),
        ("other overload", OTHER_OVERLOAD),
    ] {
        let ws = Ws::new(bad);
        let (answer, _) = ws.prove("Bad", "writes-table:IC Row");
        assert_ne!(answer, "no", "{form}");
        // `Bad` commits in no build al-sem can name, and it can't rule another build out.
        assert_eq!(ws.prove("Bad", "may-commit"), unknown, "{form}");
    }
}

/// `Fill` inserts before it calls `AfterFill`, and `OnInsert` modifies before it calls `AfterLog`: a
/// temporary record in every call al-sem reads. Another app may run the trigger, `#if` or not.
#[test]
fn a_write_another_build_may_store_stays_pending() {
    let question = "callers-have-pending-writes";
    for (asked, bad, want) in [
        ("AfterFill", "", "no"),
        ("AfterFill", OTHER_NAME, "unknown"),
        ("AfterLog", "", "unknown"),
    ] {
        let ws = Ws::new(bad);
        let selector = format!("IC Ops.{asked}");
        let args = [selector.as_str(), question, "--no-dependents"];
        let answer = &ws.json("prove", &args)["payload"]["result"]["answer"];
        assert_eq!(answer, want, "{asked}: {bad}");
    }
}

/// The `#if` puts only the names in its call in doubt.
#[test]
fn an_unrelated_routine_keeps_its_answers() {
    let no = ("no".to_string(), false);
    for bad in ["", OTHER_NAME, EACH_ARM_CLOSES, OTHER_OVERLOAD] {
        let ws = Ws::new(bad);
        assert_eq!(ws.prove("OtherGood", "writes-table:IC Row"), no, "{bad}");
        assert_eq!(ws.prove("OtherGood", "may-commit"), no, "{bad}");
        assert!(!ws.d1().iter().any(|r| r == "\"Other\""), "{bad}");
    }
}
