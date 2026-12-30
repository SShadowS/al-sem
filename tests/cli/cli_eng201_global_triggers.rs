//! ENG-201: `prove` follows no global database trigger, so a `no` whose writes may run one says so
//! (`no, except may via global trigger`), in the text and in the JSON. Measured on BC 28.4: a write of
//! a stored record to a table a setup turns on runs the `OnDatabase<Op>` subscribers, `RunTrigger`
//! false included; a write of a temporary record never does, nor does `Truncate`; the trigger of an
//! insert runs before the row is written.

use serde_json::Value;
use std::path::Path;

const LABEL: &str = "global-triggers-not-followed";

/// `Setup` turns on insert for `GT Lone`, rename for `GT Ren`, modify and delete for `GT Bulk`, by
/// number, and delete for a table no app declares, each only while it is bound, so none for certain.
/// One subscriber per operation.
const SETUP: &str = r#"
codeunit 50110 "GT Setup"
{
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure Setup(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        case TableId of
            Database::"GT Lone":
                OnDatabaseInsert := true;
            Database::"GT Ren":
                OnDatabaseRename := true;
            Database::"GT Bulk":
                begin
                    OnDatabaseModify := true;
                    OnDatabaseDelete := true;
                end;
            70000:
                OnDatabaseDelete := true;
        end;
    end;
}
codeunit 50191 "GT Runs"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseInsert', '', false, false)]
    local procedure DbInsert(RecRef: RecordRef)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseModify', '', false, false)]
    local procedure DbModify(RecRef: RecordRef)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseDelete', '', false, false)]
    local procedure DbDelete(RecRef: RecordRef)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseRename', '', false, false)]
    local procedure DbRename(RecRef: RecordRef; xRecRef: RecordRef)
    begin
    end;
}
"#;

const SOURCE: &str = r#"
table 50100 "GT Lone"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50101 "GT Quiet"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}
table 50102 "GT Ren"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    trigger OnRename()
    var
        W: Codeunit "GT Work";
    begin
        W.StepA(); // InTriggerA
    end;
}
table 50103 "GT Bulk"
{
    fields { field(1; Code; Code[20]) { } field(2; Text; Text[20]) { } }
    keys { key(PK; Code) { } }
}
table 50104 "GT Host"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }

    trigger OnInsert()
    var
        L: Record "GT Lone";
    begin
        L.Insert();
    end;
}
codeunit 50111 "GT Work"
{
    procedure ModifyAllBulk()
    var
        R: Record "GT Bulk";
    begin
        R.ModifyAll(Text, 'A');
    end;

    procedure DeleteAllBulk()
    var
        R: Record "GT Bulk";
    begin
        R.DeleteAll();
    end;

    procedure InsertLone()
    var
        R: Record "GT Lone";
    begin
        R.Insert();
    end;

    procedure InsertLoneNoTrigger()
    var
        R: Record "GT Lone";
    begin
        R.Insert(false);
    end;

    procedure InsertLoneTemp()
    var
        R: Record "GT Lone" temporary;
    begin
        R.Insert();
    end;

    procedure InsertHandedTemp()
    var
        R: Record "GT Lone" temporary;
    begin
        InsertParam(R);
    end;

    procedure InsertHandedStored()
    var
        R: Record "GT Lone";
    begin
        InsertParam(R);
    end;

    local procedure InsertParam(var R: Record "GT Lone")
    begin
        R.Insert();
    end;

    // Every caller hands `OwnTemp` a temporary record, one hands `OwnMixed` a stored one.
    procedure HandOut()
    var
        T: Record "GT Lone" temporary;
        Stored: Record "GT Lone";
    begin
        OwnTemp(T);
        OwnMixed(T);
        OwnMixed(Stored);
    end;

    local procedure OwnTemp(var R: Record "GT Lone" temporary)
    begin
        R.Insert();
    end;

    local procedure OwnMixed(var R: Record "GT Lone" temporary)
    begin
        R.Insert();
    end;

    // No setup names the table, but its trigger writes `GT Lone`.
    procedure InsertHost()
    var
        H: Record "GT Host";
    begin
        H.Insert(true);
    end;

    procedure InsertQuiet()
    var
        R: Record "GT Quiet";
    begin
        R.Insert();
    end;

    procedure RenameLone()
    var
        R: Record "GT Lone";
    begin
        R.Get('A');
        R.Rename('B');
    end;

    procedure RenameRen()
    var
        R: Record "GT Ren";
    begin
        R.Get('A');
        R.Rename('B');
    end;

    procedure TruncateBulk()
    var
        R: Record "GT Bulk";
    begin
        R.Truncate();
    end;

    procedure InsertAnyTable(TableNo: Integer)
    var
        RR: RecordRef;
    begin
        RR.Open(TableNo);
        RR.Insert();
    end;

    procedure DeleteAnyTable(TableNo: Integer)
    var
        RR: RecordRef;
    begin
        RR.Open(TableNo);
        RR.Delete();
    end;

    procedure InsertAndCommit()
    var
        R: Record "GT Lone";
    begin
        R.Insert();
        Commit();
    end;

    procedure InsertAndCallAny(Id: Integer)
    var
        R: Record "GT Lone";
    begin
        R.Insert();
        Codeunit.Run(Id);
    end;

    procedure InsertBehindFalse()
    begin
        InsertIf(false);
    end;

    local procedure InsertIf(Doing: Boolean)
    var
        R: Record "GT Lone";
    begin
        if Doing then
            R.Insert();
    end;

    procedure InsertIfAsked()
    var
        R: Record "GT Lone";
        Asked: Boolean;
    begin
        Asked := false;
        OnAsk(Asked);
        if Asked then
            R.Insert();
    end;

    [IntegrationEvent(false, false)]
    local procedure OnAsk(var Asked: Boolean)
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"GT Work", 'OnAsk', '', false, false)]
    local procedure HearAsk(var Asked: Boolean)
    begin
    end;

    procedure Between()
    var
        L: Record "GT Lone";
    begin
        StepA(); // BetweenA
        L.Insert(); // BetweenW
        StepB(); // BetweenB
        Commit();
    end;

    procedure Before()
    var
        L: Record "GT Lone";
    begin
        L.Insert(); // BeforeW
        StepA(); // BeforeA
        StepB(); // BeforeB
        Commit();
    end;

    procedure After()
    var
        L: Record "GT Lone";
    begin
        StepA(); // AfterA
        StepB(); // AfterB
        L.Insert(); // AfterW
        Commit();
    end;

    procedure EndsBefore(X: Boolean)
    var
        L: Record "GT Lone";
    begin
        StepA(); // EndsBeforeA
        if X then begin
            L.Insert();
            exit;
        end;
        StepB(); // EndsBeforeB
        Commit();
    end;

    procedure NoWrite()
    begin
        StepA(); // NoWriteA
        StepB(); // NoWriteB
        Commit();
    end;

    procedure BetweenTemp()
    var
        L: Record "GT Lone" temporary;
    begin
        StepA(); // BetweenTempA
        L.Insert();
        StepB(); // BetweenTempB
        Commit();
    end;

    procedure BetweenCalled()
    begin
        StepA(); // BetweenCalledA
        InsertLone();
        StepB(); // BetweenCalledB
        Commit();
    end;

    procedure InTrigger()
    var
        R: Record "GT Ren";
    begin
        R.Rename('A'); // InTriggerW
        StepB(); // InTriggerB
        Commit();
    end;

    procedure TriggerLast()
    var
        R: Record "GT Ren";
    begin
        StepB(); // TriggerLastB
        R.Rename('A');
        Commit();
    end;

    // No commit of its own: with one, the loop is a reason for `unknown` by itself.
    procedure Looped()
    var
        I: Integer;
    begin
        for I := 1 to 2 do
            OneRound();
    end;

    local procedure OneRound()
    var
        R: Record "GT Ren";
    begin
        StepB(); // LoopedB
        R.Rename('A');
    end;

    procedure Tail()
    begin
        StepB(); // TailB
        InTail();
        Commit();
    end;

    local procedure InTail()
    var
        L: Record "GT Lone";
    begin
        StepA(); // TailA
        L.Insert();
    end;

    procedure BetweenIfAsked()
    var
        L: Record "GT Lone";
        Asked: Boolean;
    begin
        Asked := false;
        OnAsk(Asked);
        StepA(); // BetweenIfAskedA
        if Asked then
            L.Insert();
        StepB(); // BetweenIfAskedB
        Commit();
    end;

    procedure StepA()
    begin
    end;

    procedure StepB()
    begin
    end;
}
"#;

/// `SOURCE` and `setup`, with app.json's `dependencies`.
fn write(setup: &str, dependencies: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{"id":"20120120-0000-4000-8000-000000000201","name":"GT","publisher":"t","version":"1.0.0.0","dependencies":[{dependencies}]}}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("src/a.al"), format!("{SOURCE}{setup}")).unwrap();
    dir
}

fn workspace() -> tempfile::TempDir {
    write(SETUP, "")
}

const DEP: &str = "20120120-0000-4000-8000-0000000002de";

/// A setup that turns insert on when a record says so, as a change log's does.
const DEP_SETUP: &str = r#"codeunit 50190 "Dep Log"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure Setup(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        if IsLogged(TableId) then
            OnDatabaseInsert := true;
    end;

    local procedure IsLogged(TableId: Integer): Boolean
    var
        Name: Text;
    begin
        exit(Name <> '');
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'OnDatabaseInsert', '', false, false)]
    local procedure DbInsert(RecRef: RecordRef)
    begin
    end;
}
"#;

/// `SOURCE` over the app `Dep Log`, whose symbols, as always, hold no local procedure.
fn with_dependency(id: &str, sources: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = write(
        "",
        &format!(r#"{{"id":"{id}","name":"Dep Log","publisher":"probe","version":"1.0.0.0"}}"#),
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":50190,"Name":"Dep Log","Methods":[]}}],"AppId":"{id}","Name":"Dep Log","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let app = dir.path().join(".alpackages/probe_DepLog_1.0.0.0.app");
    crate::symbol_app::write_source_app(&app, id, "Dep Log", "1.0.0.0", &symbols, sources, "");
    dir
}

fn alsem(args: &[&str]) -> String {
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .expect("alsem runs");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.stdout.is_empty(), "{args:?}: {err}");
    assert!(!err.contains("panicked"), "{args:?}: {err}");
    String::from_utf8(out.stdout).unwrap()
}

/// Every question `explain` and `digest` take about effects is answered: each builds only the facts it
/// declares, and one that reads a fact it did not declare stops (`explain --writes-table` did).
#[test]
fn explain_and_digest_answer_with_every_effect_flag() {
    let dir = workspace();
    let ws = dir.path().to_str().unwrap();
    let one = ["--routine", "InsertLone"];
    let table = ["--writes-table", "GT Quiet"];
    let callers = ["--callers-context"];
    let field = ["--table", "GT Lone", "--field", "Code"];
    let asked: [(&str, Vec<&str>); 9] = [
        ("explain", one.to_vec()),
        ("explain", [&one[..], &table].concat()),
        ("explain", [&one[..], &table, &["--single-app"]].concat()),
        ("explain", [&one[..], &callers].concat()),
        ("explain", [&one[..], &table, &callers].concat()),
        ("explain", field.to_vec()),
        ("explain", [&field[..], &["--emit-policy"]].concat()),
        ("digest", one.to_vec()),
        ("digest", [&one[..], &table].concat()),
    ];
    for (command, flags) in asked {
        let out = alsem(&[&[command, ws][..], &flags].concat());
        // In the JSON or in the text, whichever the command prints by default.
        let says = out.contains(LABEL) || out.contains("except may via global trigger");
        assert_eq!(says, flags.contains(&"--writes-table"), "{flags:?}: {out}");
    }
    // Every form of digest's JSON says it.
    for (schema, version) in [("5", "5.5.0"), ("4", "4.6.0"), ("3", "3.9.0")] {
        let form = ["--schema", schema, "--format", "json"];
        let out = alsem(&[&["digest", ws][..], &one, &table, &form].concat());
        assert!(
            out.contains(version) && out.contains("\"globalTriggers\"") && out.contains(LABEL),
            "schema {schema}: {out}"
        );
    }
}

/// `result` of prove's JSON answer.
fn prove(ws: &Path, routine: &str, question: &str, extra: &[&str]) -> Value {
    let args = [&["prove", ws.to_str().unwrap(), routine, question], extra].concat();
    let out = alsem(&[&args[..], &["--format", "json"]].concat());
    let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{routine}: {e}: {out}"));
    v["payload"]["result"].clone()
}

/// Whether `r`, which must be a `no`, says that it followed no global trigger: the key, the label and
/// the partial analysis always together.
fn excepts(r: &Value, what: &str) -> bool {
    assert_eq!(r["answer"], "no", "{what}: {r:#}");
    let label = (r["assumptions"].as_array().into_iter().flatten()).any(|a| a == LABEL);
    let key = r["globalTriggers"]["followed"] == Value::Bool(false);
    assert_eq!(
        label, key,
        "{what}: the label and the key go together: {r:#}"
    );
    if key {
        assert_eq!(r["scope"]["analysis"], "partial", "{what}: {r:#}");
        let some = r["globalTriggers"]["subscribers"].as_u64() > Some(0);
        let unread = r["globalTriggers"]["notSearchedAppIds"].is_array();
        assert!(some || unread, "{what}: {r:#}");
    }
    key
}

#[test]
fn a_no_names_the_global_triggers_its_writes_may_run() {
    let dir = workspace();
    let ws = dir.path();
    let rows = [
        ("InsertLone", true),
        // `RunTrigger` decides the table trigger only.
        ("InsertLoneNoTrigger", true),
        ("InsertLoneTemp", false),
        ("InsertHandedTemp", false),
        ("InsertHandedStored", true),
        ("InsertHost", true),
        // No setup turns it on.
        ("InsertQuiet", false),
        // The setup turns on another operation of the table.
        ("RenameLone", false),
        ("RenameRen", true),
        // Once per row, and `Truncate` never.
        ("ModifyAllBulk", true),
        ("DeleteAllBulk", true),
        ("TruncateBulk", false),
        // A table not known may be one a setup names, declared or not.
        ("InsertAnyTable", true),
        ("DeleteAnyTable", true),
        // No route runs the write.
        ("InsertBehindFalse", false),
    ];
    let wrong: Vec<String> = rows
        .iter()
        .filter(|(routine, want)| excepts(&prove(ws, routine, "may-commit", &[]), routine) != *want)
        .map(|(routine, want)| format!("{routine}: want {want}"))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The only table a setup turns delete on for is one no loaded app declares: a write to a table not
/// known may still be that one.
#[test]
fn a_table_only_a_setup_names_counts_for_a_write_to_a_table_not_known() {
    let both = "OnDatabaseModify := true;\n                    OnDatabaseDelete := true;";
    let setup = SETUP.replace(both, "OnDatabaseModify := true;");
    assert_ne!(setup, SETUP);
    let dir = write(&setup, "");
    for (routine, want) in [("DeleteAnyTable", true), ("DeleteAllBulk", false)] {
        let r = prove(dir.path(), routine, "may-commit", &[]);
        assert_eq!(excepts(&r, routine), want, "{r:#}");
    }
}

/// ENG-1104: a routine's own `temporary` parameter that every caller fills with a temporary record.
#[test]
fn an_own_parameter_that_is_always_temporary_runs_no_global_trigger() {
    let dir = workspace();
    for (routine, table, want) in [
        ("OwnTemp", "GT Lone", false),
        ("OwnTemp", "GT Quiet", false),
        ("OwnMixed", "GT Quiet", true),
        // It hands `OwnMixed` one record of each kind, for one operation.
        ("HandOut", "GT Quiet", true),
    ] {
        let r = prove(dir.path(), routine, &format!("writes-table:{table}"), &[]);
        assert_eq!(excepts(&r, routine), want, "{routine} {table}: {r:#}");
    }
    // The same for a question about anything else.
    for (routine, want) in [("OwnTemp", false), ("OwnMixed", true)] {
        let r = prove(dir.path(), routine, "may-commit", &[]);
        assert_eq!(excepts(&r, routine), want, "{routine}: {r:#}");
    }
}

/// A filter leaves the write out of the question, not its global trigger, whose code may do what is
/// asked: the insert's subscriber may delete.
#[test]
fn a_filtered_no_says_it_too() {
    let dir = workspace();
    for (routine, question, want) in [
        ("InsertLone", "writes-table:GT Lone", true),
        ("InsertAndCommit", "writes-table:GT Lone", true),
        ("OwnTemp", "writes-table:GT Lone", false),
        ("InsertLoneTemp", "writes-table:GT Lone", false),
    ] {
        let r = prove(dir.path(), routine, question, &["--op", "Delete"]);
        assert_eq!(excepts(&r, routine), want, "{routine}: {r:#}");
    }
}

/// A write to an always-logged table does not turn the usage error of a place the routine does not
/// reach into an answer.
#[test]
fn a_place_not_reached_stays_a_usage_error() {
    let dir = logged("29.0.0.0", BASE);
    let ws = dir.path().to_str().unwrap();
    let line = |m: &str| {
        let at = LOGGED.lines().position(|l| l.ends_with(&format!("// {m}")));
        format!("src/b.al:{}", at.unwrap() + 1)
    };
    let (a, b) = (line("OutsideA"), line("OutsideB"));
    let out = crate::clean_env::command(env!("CARGO_BIN_EXE_alsem"))
        .args(["prove", ws, "Always", "commit-between"])
        .args(["--after", &a, "--before", &b, "--format", "json"])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("which the root does not reach"), "{out:?}");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn only_a_no_says_it() {
    let dir = workspace();
    // Each of them writes a table a subscriber turned on.
    for (routine, want) in [("InsertAndCommit", "yes"), ("InsertAndCallAny", "unknown")] {
        let r = prove(dir.path(), routine, "may-commit", &[]);
        assert_eq!(r["answer"], want, "{r:#}");
        assert_eq!(r["globalTriggers"], Value::Null, "{r:#}");
        assert_eq!(r["assumptions"], Value::Null, "{r:#}");
    }
}

/// The answer line itself says it, so that nobody who reads only that line takes the `no` for a firm
/// one, and a table answer of `explain` says it as `prove` does.
#[test]
fn the_text_says_it_on_the_answer_line() {
    let dir = workspace();
    let ws = dir.path().to_str().unwrap();
    let text = alsem(&["prove", ws, "InsertLone", "may-commit", "--format", "human"]);
    let want = "no, except may via global trigger: 1 subscriber not followed";
    let line = text.lines().find(|l| l.starts_with("answer:")).unwrap();
    assert!(line.contains(want), "{text}");
    let partial = "analysis partial (global trigger: 1 subscriber not followed)";
    assert!(text.contains(partial), "{text}");

    let quiet = "GT Quiet";
    let r = prove(
        dir.path(),
        "InsertLone",
        &format!("writes-table:{quiet}"),
        &[],
    );
    assert!(excepts(&r, "writes-table"));
    let text = alsem(&[
        "explain",
        ws,
        "--routine",
        "InsertLone",
        "--writes-table",
        quiet,
        "--format",
        "human",
    ]);
    let want = format!("writes-table:{quiet}: {want}");
    assert!(text.contains(&want), "{text}");
}

/// A write that runs only if a subscriber that is not loaded changes a value is left out, because the
/// `no` states that assumption.
#[test]
fn a_write_the_loaded_subscribers_rule_out_leaves_their_assumption() {
    let dir = workspace();
    let r = prove(dir.path(), "InsertIfAsked", "may-commit", &[]);
    assert!(!excepts(&r, "InsertIfAsked"), "{r:#}");
    let labels = serde_json::json!(["loaded-subscribers"]);
    assert_eq!(r["assumptions"], labels, "{r:#}");
    let ws = dir.path().to_str().unwrap();
    let text = alsem(&[
        "prove",
        ws,
        "InsertIfAsked",
        "may-commit",
        "--format",
        "human",
    ]);
    assert!(
        text.contains("assumes no subscribers beyond those considered"),
        "{text}"
    );
}

#[test]
fn a_write_in_dependency_code_counts() {
    for (setup, want) in [
        (SETUP.replace("Database::\"GT Lone\"", "18"), true),
        (String::new(), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        // The fixture's workspace declares none of the tables: their case arms go by number.
        let setup = (setup.replace("Database::\"GT Ren\"", "50102"))
            .replace("Database::\"GT Bulk\"", "50103");
        crate::dep_dispatch_fixture::write_own(dir.path(), &setup);
        let r = prove(dir.path(), "RaiseDep", "may-commit", &[]);
        assert_eq!(excepts(&r, "RaiseDep"), want, "{r:#}");
    }
}

/// The same code gets no firmer an answer where less of it can be read; the JSON tells the two apart,
/// and a routine that writes no stored record gets the exception in neither.
#[test]
fn an_app_without_source_counts_as_one_that_may_turn_a_table_on() {
    let quiet = [
        "InsertLoneTemp",
        "InsertBehindFalse",
        "TruncateBulk",
        "StepA",
    ];
    for (sources, read) in [(&[("src/Log.al", DEP_SETUP)][..], true), (&[][..], false)] {
        let dir = with_dependency(DEP, sources);
        let r = prove(dir.path(), "InsertLone", "may-commit", &[]);
        assert!(excepts(&r, "InsertLone"), "source read: {read}: {r:#}");
        let g = &r["globalTriggers"];
        let want = match read {
            true => serde_json::json!({"followed": false, "subscribers": 1}),
            false => {
                serde_json::json!({"followed": false, "subscribers": 0, "notSearchedAppIds": [DEP]})
            }
        };
        assert_eq!(*g, want, "source read: {read}");
        for routine in quiet {
            let r = prove(dir.path(), routine, "may-commit", &[]);
            assert!(!excepts(&r, routine), "source read: {read}: {r:#}");
        }
        let ws = dir.path().to_str().unwrap();
        let text = alsem(&["prove", ws, "InsertLone", "may-commit", "--format", "human"]);
        let want = match read {
            true => "no, except may via global trigger: 1 subscriber not followed — ",
            false => "no, except may via global trigger: subscribers of Dep Log not readable — ",
        };
        assert!(text.contains(want), "{text}");
    }
}

/// The platform's own package has codeunits and never any source, but no AL code either.
#[test]
fn the_platform_package_is_no_app_without_source() {
    let dir = with_dependency("8874ed3a-0643-4247-9ced-7a7002f7135d", &[]);
    let r = prove(dir.path(), "InsertLone", "may-commit", &[]);
    assert!(!excepts(&r, "InsertLone"), "{r:#}");
}

fn line_of(marker: &str) -> String {
    let marker = format!("// {marker}");
    let at = SOURCE.lines().position(|l| l.ends_with(&marker)).unwrap();
    format!("src/a.al:{}", at + 1)
}

/// Every stored write of the routine counts, wherever it stands: a subscriber of its global trigger may
/// commit and run A or B itself. The text claims no more than that.
#[test]
fn commit_between_counts_every_stored_write() {
    let dir = workspace();
    let rows = [
        ("Between", "BetweenA", "BetweenB", true),
        ("Before", "BeforeA", "BeforeB", true),
        ("After", "AfterA", "AfterB", true),
        ("EndsBefore", "EndsBeforeA", "EndsBeforeB", true),
        ("NoWrite", "NoWriteA", "NoWriteB", false),
        ("BetweenTemp", "BetweenTempA", "BetweenTempB", false),
        ("BetweenCalled", "BetweenCalledA", "BetweenCalledB", true),
        ("Between", "BetweenW", "BetweenB", true),
        ("Between", "BetweenA", "BetweenW", true),
        // A runs in the table trigger, the write's global trigger after it.
        ("InTrigger", "InTriggerA", "InTriggerB", true),
        // The same with that write as B: its row is written after both.
        ("InTrigger", "InTriggerA", "InTriggerW", true),
        // The code never runs B after A, but a subscriber of the write after A may run B.
        ("Tail", "TailA", "TailB", true),
    ];
    let wrong: Vec<String> = rows
        .iter()
        .filter(|(routine, a, b, want)| {
            let (a, b) = (line_of(a), line_of(b));
            let extra = ["--after", &a, "--before", &b];
            excepts(
                &prove(dir.path(), routine, "commit-between", &extra),
                routine,
            ) != *want
        })
        .map(|row| format!("{row:?}"))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");

    let (a, b) = (line_of("BeforeA"), line_of("BeforeB"));
    let args = [
        "prove",
        dir.path().to_str().unwrap(),
        "Before",
        "commit-between",
        "--after",
        &a,
        "--before",
        &b,
        "--format",
        "human",
    ];
    let text = alsem(&args);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let want =
        "a stored write in this routine, or in what it calls, may run a global trigger subscriber";
    assert!(text.contains(want), "{text}");
}

/// The write is left out because the loaded subscribers keep `Asked` false: the filtered `no` says so,
/// though `may-commit` without the filter is a `yes`, which rests on no subscriber.
#[test]
fn a_filtered_no_states_the_loaded_subscribers_it_rests_on() {
    let dir = workspace();
    let (a, b) = (line_of("BetweenIfAskedA"), line_of("BetweenIfAskedB"));
    let extra = ["--after", &a, "--before", &b];
    let r = prove(dir.path(), "BetweenIfAsked", "commit-between", &extra);
    assert!(!excepts(&r, "BetweenIfAsked"), "{r:#}");
    let labels = serde_json::json!(["loaded-subscribers"]);
    assert_eq!(r["assumptions"], labels, "{r:#}");
}

/// An extension of another table in another build (ENG-1186) is `unknown`, and the exception, which is a
/// `no`'s, isn't said beside it. Of one table in every build, the same routine has the exception.
#[test]
fn a_base_per_build_is_unknown_without_the_exception() {
    let body = r#"{
    procedure Varied()
    var
        L: Record "GT Lone";
    begin
        Nothing(); // A
        L.Insert();
        Nothing(); // B
    end;

    procedure Nothing()
    begin
    end;
}
"#;
    let header = |base: &str| format!("tableextension 50113 \"GT Ext\" extends \"{base}\"\n");
    let (lone, quiet) = (header("GT Lone"), header("GT Quiet"));
    let ask = |al: &str, format: &str| {
        let dir = workspace();
        std::fs::write(dir.path().join("src/ext.al"), al).unwrap();
        let at = |marker: &str| {
            let line = al.lines().position(|l| l.ends_with(marker)).unwrap();
            format!("src/ext.al:{}", line + 1)
        };
        let (ws, a, b) = (dir.path().to_str().unwrap(), at("// A"), at("// B"));
        let question = ["prove", ws, "Varied", "commit-between"];
        let sites = ["--after", &a, "--before", &b, "--format", format];
        alsem(&[&question[..], &sites].concat())
    };
    let result =
        |out: &str| serde_json::from_str::<Value>(out).unwrap()["payload"]["result"].clone();

    let one = result(&ask(&format!("{quiet}{body}"), "json"));
    assert!(excepts(&one, "one base"), "{one:#}");

    let varied = format!("#if A\n{lone}#else\n{quiet}#endif\n{body}");
    let r = result(&ask(&varied, "json"));
    assert_eq!(r["answer"], "unknown", "{r:#}");
    let kinds = r["blockedBy"].as_array().unwrap();
    assert!(
        kinds.iter().any(|b| b["kind"] == "base-varies-by-build"),
        "{r:#}"
    );
    assert_eq!(r["globalTriggers"], Value::Null, "{r:#}");
    assert!(!r["assumptions"].to_string().contains(LABEL), "{r:#}");
    let text = ask(&varied, "human");
    assert!(!text.contains("except may via global trigger"), "{text}");
}

/// A write between A and B that runs only through a configured workflow's arm counts too.
#[test]
fn commit_between_counts_a_write_behind_a_configured_arm() {
    let (_t, ws) = crate::cli_eng762_configured_readers::edited(&[(
        "        Deep.Work();\n        Deep.CommitIt();\n",
        "        Deep.Work();\n",
    )]);
    let setup = SETUP.replace("Database::\"GT Lone\"", "52908");
    let setup =
        (setup.replace("Database::\"GT Ren\"", "70001")).replace("Database::\"GT Bulk\"", "70002");
    let root = r#"
codeunit 50112 "GT Around"
{
    procedure Around()
    var
        Handling: Codeunit "Workflow Response Handling";
        StepInstance: Record "Workflow Step Instance";
        V: Variant;
    begin
        Nothing(); // A
        Handling.ExecuteResponse(V, StepInstance, V);
        Nothing(); // B
    end;

    procedure Nothing()
    begin
    end;
}
"#;
    let al = Path::new(&ws).join("src/around.al");
    std::fs::write(al, format!("{root}{setup}")).unwrap();
    let at = |marker: &str| {
        let line = root.lines().position(|l| l.ends_with(marker)).unwrap();
        format!("src/around.al:{}", line + 1)
    };
    let extra = ["--after", &at("// A"), "--before", &at("// B")];
    let r = prove(Path::new(&ws), "Around", "commit-between", &extra);
    assert!(excepts(&r, "Around"), "{r:#}");
    // Turned on without a condition, it is certain there too.
    let al = Path::new(&ws).join("src/around.al");
    std::fs::write(al, format!("{root}{}", always_on(&setup))).unwrap();
    let r = prove(Path::new(&ws), "Around", "commit-between", &extra);
    assert_eq!(kind_of(&r, "Around"), "unknown", "{r:#}");
}

/// In a batch, an earlier job lets go of what no later job says it reads. A question about the callers
/// of a routine that isn't found reads no edges.
#[test]
fn a_routine_not_found_reads_no_edges_in_a_batch() {
    use crate::cli_batch_plan::{argv, assert_each_standalone, batch};
    let dir = workspace();
    let ws = dir.path().to_str().unwrap();
    let jobs = vec![
        argv(&["prove", ws, "InsertLone", "may-commit", "--deterministic"]),
        argv(&[
            "prove",
            ws,
            "NoSuchRoutine",
            "callers-may-run-noninteractive",
            "--deterministic",
        ]),
    ];
    assert_each_standalone(&batch(&jobs), &jobs, None);
}

const BASE: &str = "437dbf0e-84ff-417a-965d-ed2bb9650972";
const SYSTEM_APPLICATION: &str = "63ca2fa4-4f03-4f2b-a480-172fef340d3f";

/// Writes to tables Base Application's change log always logs (`Change Log Setup`, 402, and from 29.0 on
/// `Acc. Schedule Name`, 84; System Application's `User Plan`, 9005) and to one it does not.
const LOGGED: &str = r#"
codeunit 50130 "GT Logged"
{
    procedure Always()
    var
        R: Record "Change Log Setup";
    begin
        R.Insert(); // AlwaysW
    end;

    procedure AlwaysTwice()
    var
        R: Record "Change Log Setup";
        P: Record "User Plan";
    begin
        P.Delete();
        R.Insert();
        R.Insert();
    end;

    procedure ByNumber()
    var
        P: Record "User Plan";
    begin
        P.Modify();
    end;

    procedure Platform()
    var
        U: Record User;
    begin
        U.Modify();
    end;

    procedure SinceV29()
    var
        S: Record "Acc. Schedule Name";
    begin
        S.Insert();
    end;

    procedure Customer()
    var
        C: Record Customer;
    begin
        C.Insert();
    end;

    procedure Temp()
    var
        R: Record "Change Log Setup" temporary;
    begin
        R.Insert();
        Helper(R);
    end;

    procedure Stored()
    var
        R: Record "Change Log Setup";
    begin
        Helper(R);
    end;

    procedure Helper(var R: Record "Change Log Setup")
    begin
        R.Insert();
    end;

    procedure BehindFalse()
    begin
        AlwaysIf(false);
    end;

    local procedure AlwaysIf(Doing: Boolean)
    begin
        if Doing then
            Always();
    end;

    procedure AlwaysAndCommit()
    begin
        Always();
        Commit();
    end;

    procedure Around()
    begin
        Nothing(); // AroundA
        Always();
        Nothing(); // AroundB
        Always();
        Commit();
    end;

    procedure Outside()
    begin
        Always();
        Nothing(); // OutsideA
        Nothing(); // OutsideB
        Commit();
    end;

    procedure Nothing()
    begin
    end;

    // ENG-1302: the loaded table isn't surely in that namespace, so the write has no table.
    procedure Opened()
    var
        R: RecordRef;
    begin
        R.Open(Database::System.Diagnostics."Change Log Setup");
        R.Insert();
    end;

    [IntegrationEvent(false, false)]
    procedure OnAsked()
    begin
    end;
}
codeunit 50131 "GT Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    begin
        OnlyInstall();
        Shared();
        Unused.Always();
        Renamed(C, C, false);
        Unsure(1);
        Varies(1, 1);
        Under();
        Pick(1);
    end;

    // A trigger of its own: the call that isn't resolved makes this one `unknown` by itself.
    trigger OnInstallAppPerDatabase()
    begin
        CallsUnderAtInstall();
    end;

    local procedure Under()
    begin
        Unused.Always();
    end;

    // Not resolved: `Under` may be a procedure of the codeunit, which is not loaded.
    procedure CallsUnder()
    var
        Gone: Codeunit "GT Gone";
    begin
        with Gone do
            Under();
    end;

    // The same, but only the install makes that call.
    local procedure UnderAtInstall()
    begin
        Unused.Always();
    end;

    local procedure CallsUnderAtInstall()
    var
        Gone: Codeunit "GT Gone";
    begin
        with Gone do
            UnderAtInstall();
    end;

    local procedure Unsure(I: Integer)
    begin
        Unused.Always();
    end;

    // Not resolved: the call has an argument too many.
    procedure CallsUnsure()
    begin
        Unsure(1, 2);
    end;

    local procedure Varies(I: Integer; J: Integer)
    begin
        Unused.Always();
    end;

    local procedure Other(I: Integer; J: Integer)
    begin
    end;

    procedure CallsVaries()
    begin
#if A
        Other(1,
#else
        Varies(1,
#endif
            1);
    end;

    // ENG-1243: a public procedure runs `Pick(Integer)`, and so `Picked`, in one build only.
    local procedure Picked()
    begin
        Unused.Always();
    end;

    local procedure Pick(I: Integer)
    begin
        Picked();
    end;

    local procedure Pick(T: Text)
    begin
    end;

#if A
    local procedure Size(): Text
    begin
    end;
#else
    local procedure Size(): Integer
    begin
    end;
#endif

    procedure CallsPick()
    begin
        Pick(Size());
    end;

    trigger OnRun()
    begin
        Unused.Always();
    end;

    local procedure OnlyInstall()
    begin
        Deeper();
    end;

    local procedure Deeper()
    begin
        Unused.Always();
    end;

    local procedure Shared()
    begin
        Unused.Always();
    end;

    local procedure NobodyCalls()
    begin
        Unused.Always();
    end;

    procedure AnybodyMayCall()
    begin
        Shared();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"GT Logged", 'OnAsked', '', false, false)]
    local procedure Asked()
    begin
        Unused.Always();
    end;

    // The install calls it too, but a rename nobody here makes runs it in a normal session.
    [EventSubscriber(ObjectType::Table, Database::Customer, 'OnAfterRenameEvent', '', false, false)]
    local procedure Renamed(var Rec: Record Customer; var xRec: Record Customer; RunTrigger: Boolean)
    begin
        Unused.Always();
    end;

    var
        Unused: Codeunit "GT Logged";
        C: Record Customer;
}
"#;

/// `LOGGED` over a Base Application of `version` and System Application, both without source.
fn logged(version: &str, base: &str) -> tempfile::TempDir {
    let apps = [
        (
            base,
            "Base Application",
            version,
            vec![
                (18, "Customer"),
                (84, "Acc. Schedule Name"),
                (402, "Change Log Setup"),
            ],
        ),
        (
            SYSTEM_APPLICATION,
            "System Application",
            version,
            vec![(9005, "User Plan")],
        ),
        (
            "8874ed3a-0643-4247-9ced-7a7002f7135d",
            "System",
            version,
            vec![(2_000_000_120, "User")],
        ),
    ];
    let deps = apps.each_ref().map(|(id, name, v, _)| {
        format!(r#"{{"id":"{id}","name":"{name}","publisher":"probe","version":"{v}"}}"#)
    });
    let dir = write("", &deps.join(","));
    std::fs::write(dir.path().join("src/b.al"), LOGGED).unwrap();
    for (id, name, version, tables) in &apps {
        let tables = tables.iter().map(|(number, name)| {
            serde_json::json!({"Id": number, "Name": name, "Fields": [
                {"Id": 1, "Name": "Code", "TypeDefinition": {"Name": "Code[20]"}}]})
        });
        let symbols = serde_json::json!({
            "RuntimeVersion": "13.0", "AppId": id, "Name": name, "Publisher": "probe", "Version": version,
            "Tables": tables.collect::<Vec<_>>(),
            "Codeunits": [{"Id": 49, "Name": format!("{name} Code"), "Methods": []}],
        });
        let app = dir
            .path()
            .join(format!(".alpackages/probe_{name}_{version}.app"));
        crate::symbol_app::write_symbol_app(&app, id, name, version, &symbols.to_string());
    }
    dir
}

/// `unknown` (its reason checked), `except` or `no`.
fn kind_of(r: &Value, what: &str) -> String {
    if r["answer"] != "unknown" {
        return match r["answer"] == "no" && excepts(r, what) {
            true => "except".to_string(),
            false => r["answer"].as_str().unwrap_or_default().to_string(),
        };
    }
    let kinds = (r["blockedBy"].as_array().unwrap().iter()).map(|b| b["kind"].as_str().unwrap());
    assert!(
        kinds
            .into_iter()
            .all(|k| k == "global-trigger-not-followed"),
        "{what}: {r:#}"
    );
    // The key says what was not followed, as beside a `no`; the assumptions are a `no`'s, also the
    // `loaded-subscribers` of the table events these writes raise.
    assert_eq!(r["globalTriggers"]["followed"], false, "{what}: {r:#}");
    assert_eq!(r["assumptions"], Value::Null, "{what}: {r:#}");
    "unknown".to_string()
}

/// The answers that differ from `rows` of `(routine, want)`.
fn differ(ws: &Path, question: &str, rows: &[(&str, &str)]) -> Vec<String> {
    rows.iter()
        .filter_map(|(routine, want)| {
            let is = kind_of(&prove(ws, routine, question, &[]), routine);
            (is != *want).then(|| format!("{question} {routine}: {is}, want {want}"))
        })
        .collect()
}

/// A write that certainly runs a global trigger makes no `no`, not even one with an exception, but
/// where the change log does not log: while an app is installed or upgraded.
#[test]
fn a_write_to_a_table_that_is_always_logged_is_unknown() {
    let dir = logged("29.0.0.0", BASE);
    let rows = [
        ("Always", "unknown"),
        ("ByNumber", "unknown"),
        ("Platform", "unknown"),
        ("SinceV29", "unknown"),
        ("Stored", "unknown"),
        ("Helper", "unknown"),
        ("Opened", "unknown"),
        ("Customer", "except"),
        ("Temp", "no"),
        ("BehindFalse", "no"),
        ("AlwaysAndCommit", "yes"),
        // The codeunit that is run at an install.
        ("OnInstallAppPerCompany", "except"),
        ("OnlyInstall", "except"),
        ("Deeper", "except"),
        ("Shared", "unknown"),
        ("AnybodyMayCall", "unknown"),
        ("NobodyCalls", "unknown"),
        ("Asked", "unknown"),
        ("Renamed", "unknown"),
        ("GT Install::OnRun", "unknown"),
        // A public procedure calls it in one build only, or by a call that is not resolved.
        ("Varies", "unknown"),
        ("Picked", "unknown"),
        ("Under", "unknown"),
        ("UnderAtInstall", "except"),
    ];
    let mut wrong = differ(dir.path(), "may-commit", &rows);
    for question in [
        "commits-on-success-path",
        "reaches-ui",
        "throws-error",
        "writes-table:Customer",
    ] {
        let rows = [("ByNumber", "unknown"), ("GT Install::Deeper", "except")];
        // `Insert` and `Modify` raise errors of their own.
        let rows = &rows[..if question == "throws-error" { 0 } else { 2 }];
        wrong.extend(differ(dir.path(), question, rows));
    }
    // A call that may mean the routine and isn't resolved: never a bare `no`.
    let ws = dir.path().to_str().unwrap();
    let text = alsem(&["prove", ws, "Unsure", "may-commit", "--format", "human"]);
    let line = text.lines().find(|l| l.starts_with("answer:")).unwrap();
    let careful = line.contains("may via global trigger: ") || line.contains("unknown");
    assert!(careful, "{text}");
    // An upgrade is as an install is.
    let upgrade = LOGGED
        .replace("Subtype = Install;", "Subtype = Upgrade;")
        .replace("OnInstallAppPer", "OnUpgradePer");
    std::fs::write(dir.path().join("src/b.al"), upgrade).unwrap();
    let rows = [("OnUpgradePerCompany", "except"), ("Deeper", "except")];
    wrong.extend(differ(dir.path(), "may-commit", &rows));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The list goes by app and number, from the version it was read in.
#[test]
fn an_always_logged_table_is_known_by_app_number_and_version() {
    let mut wrong = Vec::new();
    for (version, base, always, since_v29) in [
        ("28.1.0.0", BASE, "unknown", "except"),
        ("29.0.0.0", BASE, "unknown", "unknown"),
        ("28.0.0.0", BASE, "except", "except"),
        // The same names and numbers in another app.
        ("29.0.0.0", DEP, "except", "except"),
    ] {
        let dir = logged(version, base);
        // `ByNumber`'s table is System Application's, but Base Application's change log logs it.
        let rows = [
            ("Always", always),
            ("ByNumber", always),
            ("SinceV29", since_v29),
        ];
        let of = differ(dir.path(), "may-commit", &rows);
        wrong.extend(of.iter().map(|w| format!("{version} {base}: {w}")));
    }
    // A table of the workspace with a listed number.
    let dir = logged("29.0.0.0", BASE);
    let own = LOGGED.replace("\"User Plan\"", "\"GT Numbered\"");
    let table = "table 9005 \"GT Numbered\"\n{\n    fields { field(1; Code; Code[20]) { } }\n}\n";
    std::fs::write(dir.path().join("src/b.al"), format!("{own}{table}")).unwrap();
    wrong.extend(differ(dir.path(), "may-commit", &[("ByNumber", "except")]));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// One reason per table and operation, at the first place, in the JSON and the text, in `prove` and in
/// the table answers of `explain`.
#[test]
fn the_reason_names_the_table_the_operation_and_the_place() {
    let dir = logged("29.0.0.0", BASE);
    let r = prove(dir.path(), "AlwaysTwice", "may-commit", &[]);
    let said: Vec<(&str, u64)> = (r["blockedBy"].as_array().unwrap().iter())
        .map(|b| {
            (
                b["detail"].as_str().unwrap(),
                b["anchor"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    let line = |text: &str| {
        let of = LOGGED.split("procedure AlwaysTwice()").next().unwrap();
        let after = &LOGGED[of.len()..];
        (of.matches('\n').count() + after[..after.find(text).unwrap()].matches('\n').count()) as u64
    };
    let reason = |what: &str| {
        format!(
            "every {what} runs a global trigger in a normal session, unless the record is temporary; \
             subscribers of Base Application and System Application not readable"
        )
    };
    let (insert, delete) = (
        reason("insert on Change Log Setup"),
        reason("delete on User Plan"),
    );
    let mut want = vec![
        (delete.as_str(), line("P.Delete()")),
        (insert.as_str(), line("R.Insert()")),
    ];
    // JSON lines are 1-based.
    want.iter_mut().for_each(|w| w.1 += 1);
    assert_eq!(said, want, "{r:#}");

    let ws = dir.path().to_str().unwrap();
    let text = alsem(&["prove", ws, "Always", "may-commit", "--format", "human"]);
    assert!(text.contains("global trigger not followed"), "{text}");
    assert!(!text.contains("except may"), "{text}");
    let table = ["--writes-table", "Customer", "--format", "human"];
    let text = alsem(&[&["explain", ws, "--routine", "Always"][..], &table].concat());
    assert!(text.contains("writes-table:Customer: unknown"), "{text}");
}

/// `setup` without what may keep it off.
fn always_on(setup: &str) -> String {
    let manual = "    EventSubscriberInstance = Manual;\n";
    assert_eq!(setup.matches(manual).count(), 1);
    setup.replace(manual, "")
}

/// A setup that turns a table on without a condition counts for every routine, at an install too.
#[test]
fn a_setup_without_a_condition_turns_its_table_on_for_certain() {
    let dir = write(&always_on(SETUP), "");
    let install = r#"
codeunit 50131 "GT Install"
{
    Subtype = Install;

    trigger OnInstallAppPerCompany()
    var
        R: Record "GT Lone";
    begin
        R.Insert();
    end;
}
"#;
    std::fs::write(dir.path().join("src/b.al"), install).unwrap();
    let rows = [
        ("InsertLone", "unknown"),
        ("OnInstallAppPerCompany", "unknown"),
        ("InsertLoneTemp", "no"),
        ("RenameLone", "no"),
        ("InsertAnyTable", "except"),
        ("InsertAndCommit", "yes"),
    ];
    let mut wrong = differ(dir.path(), "may-commit", &rows);

    // Turned on for every table: also for one that is not known.
    let every = r#"
codeunit 50110 "GT Setup"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Global Triggers", 'GetDatabaseTableTriggerSetup', '', false, false)]
    local procedure Setup(TableId: Integer; var OnDatabaseInsert: Boolean; var OnDatabaseModify: Boolean; var OnDatabaseDelete: Boolean; var OnDatabaseRename: Boolean)
    begin
        OnDatabaseInsert := true;
    end;
}
"#;
    let runs = &SETUP[SETUP.find("codeunit 50191").unwrap()..];
    let dir = write(&format!("{every}{runs}"), "");
    let rows = [
        ("InsertAnyTable", "unknown"),
        ("InsertQuiet", "unknown"),
        ("DeleteAnyTable", "no"),
    ];
    wrong.extend(differ(dir.path(), "may-commit", &rows));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Only such a write between A and B counts, B itself included: its trigger runs before its row.
#[test]
fn commit_between_is_unknown_for_a_certain_trigger_between() {
    let dir = logged("29.0.0.0", BASE);
    let at = |marker: &str| {
        let marker = format!("// {marker}");
        let line = LOGGED.lines().position(|l| l.ends_with(&marker)).unwrap();
        format!("src/b.al:{}", line + 1)
    };
    for (routine, a, b, want) in [
        ("Around", "AroundA", "AroundB", "unknown"),
        // Certain only of a write between the two.
        ("Outside", "OutsideA", "OutsideB", "except"),
    ] {
        let (a, b) = (at(a), at(b));
        let extra = ["--after", &a, "--before", &b];
        let r = prove(dir.path(), routine, "commit-between", &extra);
        assert_eq!(kind_of(&r, routine), want, "{r:#}");
    }

    // The same of a table that a setup turns on without a condition.
    let dir = write(&always_on(SETUP), "");
    let rows = [
        ("Between", "BetweenA", "BetweenB", "unknown"),
        ("Between", "BetweenA", "BetweenW", "unknown"),
        (
            "BetweenCalled",
            "BetweenCalledA",
            "BetweenCalledB",
            "unknown",
        ),
        // A runs in the write's table trigger, so the write's global trigger runs after A.
        ("InTrigger", "InTriggerA", "InTriggerB", "unknown"),
        ("InTrigger", "InTriggerA", "InTriggerW", "unknown"),
        // B runs again in the second round, after the write of the first.
        ("Looped", "InTriggerA", "LoopedB", "unknown"),
        // Not between them.
        ("Between", "BetweenW", "BetweenB", "except"),
        ("Before", "BeforeA", "BeforeB", "except"),
        ("After", "AfterA", "AfterB", "except"),
        ("EndsBefore", "EndsBeforeA", "EndsBeforeB", "except"),
        // B never runs after A, so nothing is between them: the write is B, is on A's way out, or holds A.
        ("Between", "BetweenB", "BetweenW", "except"),
        ("Tail", "TailA", "TailB", "except"),
        ("TriggerLast", "InTriggerA", "TriggerLastB", "except"),
    ];
    let mut wrong = Vec::new();
    for (routine, a, b, want) in rows {
        let (a, b) = (line_of(a), line_of(b));
        let extra = ["--after", &a, "--before", &b];
        let r = prove(dir.path(), routine, "commit-between", &extra);
        let is = kind_of(&r, routine);
        if is != want {
            wrong.push(format!("{routine} {a} {b}: {is}, want {want}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    // A in the table trigger, B in the `OnAfter` subscriber of the same write.
    let after = r#"
codeunit 50113 "GT After"
{
    [EventSubscriber(ObjectType::Table, Database::"GT Ren", 'OnAfterRenameEvent', '', false, false)]
    local procedure Renamed(var Rec: Record "GT Ren"; var xRec: Record "GT Ren"; RunTrigger: Boolean)
    var
        W: Codeunit "GT Work";
    begin
        W.StepB(); // RenamedB
    end;

    procedure OnlyRenames()
    var
        R: Record "GT Ren";
    begin
        R.Rename('A');
    end;
}
"#;
    let dir = write(&(always_on(SETUP) + after), "");
    let text = std::fs::read_to_string(dir.path().join("src/a.al")).unwrap();
    let b = text
        .lines()
        .position(|l| l.ends_with("// RenamedB"))
        .unwrap()
        + 1;
    let (a, b) = (line_of("InTriggerA"), format!("src/a.al:{b}"));
    let extra = ["--after", &a, "--before", &b];
    let r = prove(dir.path(), "OnlyRenames", "commit-between", &extra);
    assert_eq!(kind_of(&r, "OnlyRenames"), "unknown", "{r:#}");
}
