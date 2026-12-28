//! ENG-1104: a routine that writes its own `var ... temporary` parameter writes no table when every
//! caller there can be hands it a temporary record. `prove`, `explain` and `digest` say so together,
//! and none says `no` where another app, the platform or a caller nobody sees may hand over a stored one.

use crate::cli_record_writer_matrix::answers;

const SOURCE: &str = r#"table 50820 "ST Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50821 "ST Events"
{
    [IntegrationEvent(false, false)]
    procedure OnDo(var R: Record "ST Row" temporary)
    begin
    end;
}
interface "ST Sink"
{
    procedure Take(var R: Record "ST Row" temporary);
}
// Another app may call `Take` through the interface; alc lets it be `internal` before runtime 19.
codeunit 50823 "ST Impl" implements "ST Sink"
{
    internal procedure Take(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    internal procedure Other(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;
}
codeunit 50822 "ST Use"
{
    Subtype = Test;

    procedure Start()
    var
        T: Record "ST Row" temporary;
        U: Record "ST Row" temporary;
        Stored: Record "ST Row";
        Events: Codeunit "ST Events";
        Impl: Codeunit "ST Impl";
        Missing: Codeunit "ST Missing";
    begin
        Own(T);
        Shared(T);
        First(T);
        Public(T);
        Hands(T);
        Mixed(T);
        Mixed(Stored);
        Two(T, U);
        Plain(T);
        Unseen(T);
        Missing.Unseen(Stored);
        Subscriber(T);
        Events.OnDo(T);
        Handler(T);
        Impl.Take(T);
        Impl.Other(T);
    end;

    local procedure Own(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    internal procedure Shared(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    local procedure First(var R: Record "ST Row" temporary)
    begin
        Second(R);
    end;

    local procedure Second(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    procedure Public(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    procedure Hands(var R: Record "ST Row" temporary)
    begin
        BelowHands(R);
    end;

    local procedure BelowHands(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    // By value: a temporary copy, whoever calls it and with what (measured on BC 28.4).
    procedure Copies(R: Record "ST Row" temporary)
    begin
        BelowCopies(R);
    end;

    local procedure BelowCopies(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    procedure Uncalled(var R: Record "ST Row" temporary)
    begin
        BelowUncalled(R);
    end;

    local procedure BelowUncalled(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    local procedure Mixed(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    local procedure Two(var A: Record "ST Row" temporary; var B: Record "ST Row")
    begin
        Leaf(A);
        Leaf(B);
    end;

    // One write, with either record of `Two`.
    local procedure Leaf(var R: Record "ST Row")
    begin
        R.Insert();
    end;

    local procedure Plain(var R: Record "ST Row")
    begin
        R.Insert();
    end;

    internal procedure Unseen(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"ST Events", 'OnDo', '', false, false)]
    local procedure Subscriber(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;

    // No handler takes a record today; the platform would be its caller.
    [SendNotificationHandler]
    local procedure Handler(var R: Record "ST Row" temporary)
    begin
        R.Insert();
    end;
}
"#;

#[test]
fn a_parameter_every_caller_hands_a_temporary_record_writes_no_table() {
    let dir = tempfile::tempdir().unwrap();
    let friend = r#","internalsVisibleTo":[{"id":"11040000-0000-0000-0000-000000000002","name":"F","publisher":"Test"}]"#;
    for (name, friends) in [("alone", ""), ("friend", friend)] {
        let ws = dir.path().join(name);
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let app = format!(
            r#"{{"id":"11040000-0000-0000-0000-000000000001","name":"ST","publisher":"Test","version":"1.0.0.0"{friends}}}"#
        );
        std::fs::write(ws.join("app.json"), app).unwrap();
        std::fs::write(ws.join("src/a.al"), SOURCE).unwrap();
    }
    let rows = [
        ("alone", "Own", "no"),
        ("alone", "Shared", "no"),
        ("alone", "First", "no"),
        ("alone", "Second", "no"),
        ("alone", "Public", "unknown"),
        ("alone", "Hands", "unknown"),
        ("alone", "BelowHands", "unknown"),
        ("alone", "BelowUncalled", "unknown"),
        ("alone", "BelowCopies", "no"),
        ("alone", "Mixed", "yes"),
        ("alone", "Two", "unknown"),
        ("alone", "Plain", "unknown"),
        ("alone", "Unseen", "unknown"),
        ("alone", "Subscriber", "unknown"),
        ("alone", "Handler", "unknown"),
        ("alone", "Take", "unknown"),
        ("alone", "Other", "no"),
        ("friend", "Own", "no"),
        ("friend", "Shared", "unknown"),
    ];
    let mut jobs = Vec::new();
    for (ws, routine, _) in rows {
        let ws = dir.path().join(ws).to_str().unwrap().to_string();
        let object = match routine {
            "Take" | "Other" => "ST Impl",
            _ => "ST Use",
        };
        let routine = format!("{object}::{routine}");
        let mut ask = |args: &[&str]| {
            let args = args.iter().chain(&["--format", "json"]);
            jobs.push(args.map(|a| (*a).to_string()).collect::<Vec<_>>());
        };
        ask(&["prove", &ws, &routine, "writes-table:ST Row"]);
        ask(&[
            "prove",
            &ws,
            &routine,
            "writes-table:ST Row",
            "--op",
            "Insert",
        ]);
        ask(&[
            "prove",
            &ws,
            &routine,
            "writes-table:ST Row",
            "--single-app",
        ]);
        for command in ["explain", "digest"] {
            ask(&[
                command,
                &ws,
                "--routine",
                &routine,
                "--writes-table",
                "ST Row",
            ]);
        }
    }
    let docs = answers(&jobs, &dir.path().join("answers"));
    let mut wrong = Vec::new();
    for ((ws, routine, want), docs) in rows.iter().zip(docs.chunks(5)) {
        let got = [
            ("prove", &docs[0]["payload"]["result"]),
            ("prove --op", &docs[1]["payload"]["result"]),
            ("prove --single-app", &docs[2]["payload"]["result"]),
            ("explain", &docs[3]["cards"][0]["tableAnswers"][0]),
            (
                "digest",
                &docs[4]["payload"]["entries"][0]["tableAnswers"][0],
            ),
        ];
        for (command, v) in got {
            // A question about one kind of write asks no caller which record it hands over.
            let want = match (command, *want) {
                ("prove --op", "yes") => "unknown",
                _ => want,
            };
            if v["answer"] != want {
                wrong.push(format!(
                    "{ws} {routine} {command}: {}, not {want}",
                    v["answer"]
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Each writes the caller's temporary record and, elsewhere, a stored one of the same table (`Lost`:
/// one nothing is known of; `Quiet`: only another temporary one).
const STORED_SOURCE: &str = r#"table 50840 "SW Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50842 "SW Use"
{
    procedure Start()
    var
        T: Record "SW Row" temporary;
        Stored: Record "SW Row";
    begin
        NearFirst(T);
        NearLast(T);
        LevelFirst(T);
        LevelLast(T);
        Own(T);
        Lost(T);
        Quiet(T);
        Second(T, Stored);
    end;

    // The other record is stored too, and only the caller knows it.
    local procedure Second(var T: Record "SW Row" temporary; var Other: Record "SW Row")
    begin
        Put(T);
        Further(Other);
    end;

    local procedure Further(var R: Record "SW Row")
    begin
        R.Insert(true);
    end;

    local procedure NearFirst(var T: Record "SW Row" temporary)
    begin
        Put(T);
        Deep();
    end;

    local procedure NearLast(var T: Record "SW Row" temporary)
    begin
        Deep();
        Put(T);
    end;

    local procedure LevelFirst(var T: Record "SW Row" temporary)
    begin
        Put(T);
        Deeper();
    end;

    local procedure LevelLast(var T: Record "SW Row" temporary)
    begin
        Deeper();
        Put(T);
    end;

    local procedure Own(var T: Record "SW Row" temporary)
    begin
        T.Insert();
        Deep();
    end;

    local procedure Lost(var T: Record "SW Row" temporary)
    begin
        Put(T);
        Any(Database::"SW Row");
    end;

    local procedure Quiet(var T: Record "SW Row" temporary)
    var
        Mine: Record "SW Row" temporary;
    begin
        Put(T);
        Put(Mine);
    end;

    local procedure Put(var R: Record "SW Row")
    begin
        R.Insert();
    end;

    local procedure Deep()
    begin
        Deeper();
    end;

    local procedure Deeper()
    var
        Stored: Record "SW Row";
    begin
        Stored.Insert();
    end;

    local procedure Any(No: Integer)
    var
        R: RecordRef;
    begin
        R.Open(No);
        R.Insert();
    end;
}
"#;

/// The write on the caller's record shares its row with a stored one (`inherited_fact_key`), and the
/// nearer of the two names the row: it settles nothing while the routine also writes a stored record.
#[test]
fn a_settled_write_hides_no_stored_one() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"11040000-0000-0000-0000-000000000004","name":"SW","publisher":"Test","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), STORED_SOURCE).unwrap();
    // Routine, answer, answer with `--op Insert`, which looks at each site.
    let rows = [
        ("NearFirst", "unknown", "yes"),
        ("NearLast", "unknown", "yes"),
        ("LevelFirst", "unknown", "yes"),
        ("LevelLast", "yes", "yes"),
        ("Own", "yes", "yes"),
        ("Lost", "unknown", "unknown"),
        ("Second", "unknown", "unknown"),
        ("Quiet", "no", "no"),
    ];
    let ws = ws.to_str().unwrap();
    let mut jobs = Vec::new();
    for (routine, ..) in rows {
        let routine = format!("SW Use::{routine}");
        let prove = ["prove", ws, &routine, "writes-table:SW Row"];
        let table = ["--routine", &routine, "--writes-table", "SW Row"];
        for ask in [
            [&prove[..], &["--format", "json"]].concat(),
            [&prove[..], &["--format", "json", "--op", "Insert"]].concat(),
            [&["explain", ws], &table[..], &["--format", "json"]].concat(),
            [&["digest", ws], &table[..], &["--format", "json"]].concat(),
        ] {
            jobs.push(ask.into_iter().map(str::to_string).collect());
        }
    }
    let docs = answers(&jobs, &dir.path().join("answers"));
    let mut wrong = Vec::new();
    for ((routine, want, by_op), docs) in rows.iter().zip(docs.chunks(4)) {
        let got = [
            &docs[0]["payload"]["result"]["answer"],
            &docs[1]["payload"]["result"]["answer"],
            &docs[2]["cards"][0]["tableAnswers"][0]["answer"],
            &docs[3]["payload"]["entries"][0]["tableAnswers"][0]["answer"],
        ];
        if got != [want, by_op, want, want] {
            wrong.push(format!("{routine}: {got:?}, not {want}, {by_op}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `{own}`: a procedure some cases give the codeunit. "ON Row" comes from the case.
const OWN_NAME_USE: &str = r#"table 50851 "ON Seen"
{
    fields { field(1; K; Integer) { } }
}
codeunit 50856 "ON Run"
{
    TableNo = "ON Row";

    trigger OnRun()
    begin
        if not Rec.IsTemporary then
            Error('');
        Rec.Insert();
    end;
}
codeunit 50853 "ON Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"ON Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure Saw(var Rec: Record "ON Row"; RunTrigger: Boolean)
    var
        Seen: Record "ON Seen";
    begin
        if Rec.IsTemporary then
            exit;
        Seen.Insert();
    end;
}
codeunit 50852 "ON Use"
{
    procedure Start()
    var
        Stored: Record "ON Row";
    begin
        ByExit(Stored);
        ByError(Stored);
    end;

    procedure Raise()
    var
        T: Record "ON Row" temporary;
    begin
        T.Insert();
    end;

    local procedure ByExit(var X: Record "ON Row")
    begin
        if not X.IsTemporary then
            exit;
        X.Insert();
        BelowExit(X);
    end;

    local procedure ByError(var X: Record "ON Row")
    begin
        if not X.IsTemporary then
            Error('');
        X.Insert();
        BelowError(X);
    end;

    local procedure BelowExit(var Y: Record "ON Row" temporary)
    begin
        Y.Modify();
    end;

    local procedure BelowError(var Y: Record "ON Row" temporary)
    begin
        Y.Modify();
    end;
    {own}
}
"#;

/// A guard proves nothing when its `IsTemporary` or `Error` may be the program's own (alc 18.0.41): which
/// of six routines, each safe behind the platform's guard, still answer `no`.
#[test]
fn a_guard_by_the_programs_own_names_proves_nothing() {
    const ALL: [&str; 6] = [
        "ByExit",
        "BelowExit",
        "ByError",
        "BelowError",
        "Raise",
        "OnRun",
    ];
    const DEP: &str = "11040000-0000-0000-0000-0000000000d5";
    let table = |more: &str| {
        format!("table 50850 \"ON Row\"\n{{\n    fields {{ field(1; K; Integer) {{ }} {more}\n}}\n")
    };
    let plain = table("}");
    let extended = |body: &str| {
        format!("{plain}tableextension 50854 \"ON Ext\" extends \"ON Row\"\n{{\n    {body}\n}}\n")
    };
    let method = "procedure IsTemporary(): Boolean begin exit(true); end;";
    let error = "procedure Error(T: Text) begin end;";
    let in_table = table(&format!("}}\n    {method}"));
    let in_extension = extended(method);
    let field = table("field(2; IsTemporary; Boolean) { } }");
    let extension_field = extended("fields { field(50854; IsTemporary; Boolean) { } }");
    let table_error = table(&format!("}}\n    {error}"));
    let elsewhere =
        format!("{plain}codeunit 50855 \"ON Other\"\n{{\n    {error}\n    {method}\n}}\n");
    let symbols = |methods: &str| {
        Some(format!(
            r#"{{"RuntimeVersion":"13.0","Tables":[{{"Id":50850,"Name":"ON Row","Fields":[{{"Id":1,"Name":"K","TypeDefinition":{{"Name":"Integer"}}}}],"Methods":[{methods}]}}],"AppId":"{DEP}","Name":"ONDep","Publisher":"Test","Version":"1.0.0.0"}}"#
        ))
    };
    let with_it = symbols(
        r#"{"Name":"IsTemporary","Parameters":[],"ReturnTypeDefinition":{"Name":"Boolean"}}"#,
    );
    let with_field = symbols("").map(|s| {
        let own = r#""Fields":[{"Id":2,"Name":"IsTemporary","TypeDefinition":{"Name":"Boolean"}},"#;
        s.replace(r#""Fields":["#, own)
    });
    // A slip in the declaration: the parser may lose it.
    let damaged = in_table.replace("IsTemporary()", "IsTemporary(");
    // `ByExit` is safe here too; the engine does not tell the two forms apart.
    let no_error: &[&str] = &["Raise", "OnRun"];
    // Name (`missing`: a further dependency is not loaded), the program's own code, the codeunit's own
    // procedure, the dependency's symbols, who answers `no`.
    type Case<'a> = (&'a str, &'a str, &'a str, Option<String>, &'a [&'a str]);
    let cases: [Case; 14] = [
        ("the platform's", &plain, "", None, &ALL),
        ("in the table", &in_table, "", None, &[]),
        ("in an extension", &in_extension, "", None, &[]),
        ("a field", &field, "", None, &[]),
        ("an extension's field", &extension_field, "", None, &[]),
        ("own Error", &plain, error, None, no_error),
        ("the table's Error", &table_error, "", None, &["Raise"]),
        ("another codeunit's", &elsewhere, "", None, &ALL),
        ("symbols", "", "", symbols(""), &ALL),
        ("symbols with it", "", "", with_it, &[]),
        ("symbols with a field", "", "", with_field, &[]),
        ("a damaged table", &damaged, "", None, &[]),
        // An answer speaks of the loaded apps and names the missing one.
        ("missing, own table", &plain, "", None, &ALL),
        // `OnRun`: the call to `Error` does not resolve there, so it stays `unknown`.
        (
            "missing, a dependency's table",
            "",
            "",
            symbols(""),
            &ALL[..5],
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut jobs = Vec::new();
    for (i, (name, code, own, symbols, _)) in cases.iter().enumerate() {
        let ws = dir.path().join(format!("ws{i}"));
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let loaded = symbols.as_ref().map(|_| (DEP, "ONDep"));
        let missing = (name.starts_with("missing"))
            .then_some(("11040000-0000-0000-0000-0000000000d6", "ONGone"));
        let dependencies: Vec<String> = (loaded.into_iter().chain(missing))
            .map(|(id, name)| {
                format!(r#"{{"id":"{id}","name":"{name}","publisher":"Test","version":"1.0.0.0"}}"#)
            })
            .collect();
        let app = format!(
            r#"{{"id":"11040000-0000-0000-0000-000000000005","name":"ON","publisher":"Test","version":"1.0.0.0","dependencies":[{}]}}"#,
            dependencies.join(",")
        );
        std::fs::write(ws.join("app.json"), app).unwrap();
        let source = format!("{code}{}", OWN_NAME_USE.replace("{own}", own));
        std::fs::write(ws.join("src/a.al"), source).unwrap();
        if let Some(symbols) = symbols {
            let package = ws.join(".alpackages/Test_ONDep_1.0.0.0.app");
            crate::symbol_app::write_symbol_app(&package, DEP, "ONDep", "1.0.0.0", symbols);
        }
        for routine in ALL {
            let table = if routine == "Raise" {
                "writes-table:ON Seen"
            } else {
                "writes-table:ON Row"
            };
            let object = if routine == "OnRun" { "Run" } else { "Use" };
            let routine = format!("ON {object}::{routine}");
            let ask = ["prove", ws.to_str().unwrap(), &routine, table];
            jobs.push(
                (ask.iter().chain(&["--format", "json"]))
                    .map(|a| (*a).to_string())
                    .collect(),
            );
        }
    }
    let docs = answers(&jobs, &dir.path().join("answers"));
    let mut wrong = Vec::new();
    for ((name, .., want), docs) in cases.iter().zip(docs.chunks(ALL.len())) {
        let got: Vec<&str> = (ALL.iter().zip(docs))
            .filter(|(_, d)| d["payload"]["result"]["answer"] == "no")
            .map(|(r, _)| *r)
            .collect();
        if got != *want {
            wrong.push(format!("{name}: `no` from {got:?}, not {want:?}"));
        }
        let says_missing = |d: &serde_json::Value| {
            d["payload"]["result"]["scope"]["limits"]
                .to_string()
                .contains("ONGone")
        };
        if !docs
            .iter()
            .all(|d| says_missing(d) == name.starts_with("missing"))
        {
            wrong.push(format!("{name}: the missing app in `limits`"));
        }
        let on_run = &docs[5]["payload"]["result"]["answer"];
        if *name == "missing, a dependency's table" && on_run != "unknown" {
            wrong.push(format!("{name}: `OnRun` says {on_run}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The table's own `IsTemporary` writes before the subscriber leaves for `not RunTrigger`.
#[test]
fn a_subscribers_exit_hides_no_write_of_an_own_is_temporary() {
    const SOURCE: &str = r#"table 50860 "OW Row"
{
    fields { field(1; K; Integer) { } }

    procedure {name}(): Boolean
    var
        Log: Record "OW Log";
    begin
        Log.Insert();
        exit(false);
    end;
}
table 50861 "OW Log"
{
    fields { field(1; K; Integer) { } }
}
codeunit 50862 "OW Use"
{
    procedure Raise()
    var
        T: Record "OW Row";
    begin
        T.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::"OW Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure Saw(var Rec: Record "OW Row"; RunTrigger: Boolean)
    begin
        if Rec.IsTemporary() or not RunTrigger then
            exit;
    end;
}
"#;
    let dir = tempfile::tempdir().unwrap();
    let mut jobs = Vec::new();
    for name in ["IsTemporary", "Other"] {
        let ws = dir.path().join(name);
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            r#"{"id":"11040000-0000-0000-0000-000000000006","name":"OW","publisher":"Test","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(ws.join("src/a.al"), SOURCE.replace("{name}", name)).unwrap();
        let ask = ["prove", ws.to_str().unwrap(), "OW Use::Raise"];
        jobs.push(
            (ask.iter()
                .chain(&["writes-table:OW Log", "--format", "json"]))
            .map(|a| (*a).to_string())
            .collect(),
        );
    }
    let docs = answers(&jobs, &dir.path().join("answers"));
    let answer = |i: usize| docs[i]["payload"]["result"]["answer"].clone();
    // What the own procedure answers is not read, so whether the subscriber leaves is open (ENG-1227).
    assert_eq!((answer(0), answer(1)), ("unknown".into(), "no".into()));
}

/// A collectible `ErrorInfo` lets the routine go on with the stored record (ENG-80), and in one build
/// `X` is a `RecordRef` that may open a stored table: neither guard proves anything.
#[test]
fn a_guard_that_may_let_a_stored_record_through_proves_nothing() {
    const SOURCE: &str = r#"table 50870 "OC Row"
{
    fields { field(1; K; Integer) { } }
}
codeunit 50871 "OC Use"
{
    var
        Text: Label 'Only temporary: %1';
        Info: ErrorInfo;
        H: RecordRef;
        N: Record "OC Row";

    [ErrorBehavior(ErrorBehavior::Collect)]
    procedure Start()
    var
        Stored: Record "OC Row";
    begin
        Guarded(Stored);
    end;

    local procedure Guarded(var X: Record "OC Row")
    begin
        if not X.IsTemporary() then
            {guard};
        Below(X);
        Put(X);
    end;

    local procedure Below(var Y: Record "OC Row" temporary)
    begin
        Y.Modify();
    end;

    local procedure Put(var Y: Record "OC Row")
    begin
        Y.Insert();
    end;

    procedure OneArm()
    var
#if OLD
        H: Record "OC Row";
#endif
        K: Integer;
    begin
        if not H.IsTemporary() then
            exit;
        H.Insert();
    end;

    procedure Header(
#if OLD
        var H: Record "OC Row"
#endif
    )
    begin
        if not H.IsTemporary() then
            exit;
        UnderHeader(H);
    end;

    local procedure UnderHeader(var Y: Record "OC Row" temporary)
    begin
        Y.Modify();
    end;

    procedure HeaderTypes(
#if OLD
        var G: Record "OC Row"
#else
        var G: RecordRef
#endif
    )
    begin
        if not G.IsTemporary() then
            exit;
        UnderTypes(G);
    end;

    local procedure UnderTypes(var Y: Record "OC Row" temporary)
    begin
        Y.Modify();
    end;

    procedure Nested()
    var
#if OLD
#if OLDER
        N: RecordRef;
#endif
#endif
        K: Integer;
    begin
        if not N.IsTemporary() then
            exit;
        N.Insert();
    end;

    local procedure Reason(): ErrorInfo
    begin
        exit(Info);
    end;
}
tableextension 50872 "OC Ext" extends "OC Row"
{
    var
        Text: Label 'Only temporary: %1';
        Info: ErrorInfo;

    [ErrorBehavior(ErrorBehavior::Collect)]
    procedure Begins()
    var
        Stored: Record "OC Row";
    begin
        Through(Stored);
    end;

    local procedure Through(var X: Record "OC Row")
    begin
        if not X.IsTemporary() then
            {guard};
        Under(X);
    end;

    local procedure Under(var Y: Record "OC Row" temporary)
    begin
        Y.Modify();
    end;

    local procedure Reason(): ErrorInfo
    begin
        exit(Info);
    end;
}
"#;
    // What the guard does, and whether it proves the record temporary.
    const GUARDS: [(&str, bool); 7] = [
        ("Error('')", true),
        ("Error(Text)", true),
        ("Error(Text, X.TableCaption())", true),
        ("exit", true),
        ("Error(ErrorInfo.Create('No', true))", false),
        ("Error(Info)", false),
        ("Error(Reason())", false),
    ];
    // `Under`: the missing app may give the extension an `Error`, so that name does not settle.
    // From the fifth on, `X` may be a `RecordRef` in some build, so no guard helps.
    const ASKED: [&str; 8] = [
        "OC Use::Start",
        "OC Use::Guarded",
        "OC Use::Below",
        "OC Ext::Under",
        "OC Use::OneArm",
        "OC Use::UnderHeader",
        "OC Use::UnderTypes",
        "OC Use::Nested",
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut jobs = Vec::new();
    for (i, (guard, _)) in GUARDS.iter().enumerate() {
        let ws = dir.path().join(format!("ws{i}"));
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("app.json"),
            r#"{"id":"11040000-0000-0000-0000-000000000007","name":"OC","publisher":"Test","version":"1.0.0.0","dependencies":[{"id":"11040000-0000-0000-0000-0000000000d7","name":"OCGone","publisher":"Test","version":"1.0.0.0"}]}"#,
        )
        .unwrap();
        std::fs::write(ws.join("src/a.al"), SOURCE.replace("{guard}", guard)).unwrap();
        for routine in ASKED {
            let ask = ["prove", ws.to_str().unwrap(), routine];
            jobs.push(
                (ask.iter()
                    .chain(&["writes-table:OC Row", "--format", "json"]))
                .map(|a| (*a).to_string())
                .collect(),
            );
        }
    }
    let docs = answers(&jobs, &dir.path().join("answers"));
    let mut wrong = Vec::new();
    for ((guard, proves), docs) in GUARDS.iter().zip(docs.chunks(ASKED.len())) {
        for (routine, d) in ASKED.iter().zip(docs) {
            let says = &d["payload"]["result"]["answer"];
            let no = *proves && ASKED[..4].contains(routine);
            if (says == "no") != no {
                wrong.push(format!("{guard}: `{routine}` says {says}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `Guarded` writes only a table with a field 50 (G36), which "SO Row" lacks.
const OP_SOURCE: &str = r#"table 50830 "SO Row"
{
    fields { field(1; K; Integer) { } }
    keys { key(PK; K) { } }
}
codeunit 50832 "SO Use"
{
    procedure Start(No: Integer)
    var
        T: Record "SO Row" temporary;
        R: RecordRef;
    begin
        R.Open(No);
        Temp(T);
        Guarded(R);
        Both(T, R);
    end;

    local procedure Temp(var T: Record "SO Row" temporary)
    begin
        T.Modify();
    end;

    local procedure Guarded(var R: RecordRef)
    begin
        if not R.FieldExist(50) then
            exit;
        R.Modify();
    end;

    local procedure Both(var T: Record "SO Row" temporary; var R: RecordRef)
    begin
        T.Modify();
        if not R.FieldExist(50) then
            exit;
        R.Modify();
    end;
}
"#;

/// With `--op`, a write settled as temporary is counted as one and no longer listed as undecided;
/// any other undecided site stays, and the answer with it.
#[test]
fn a_question_about_one_operation_settles_only_the_temporary_writes() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(
        ws.join("app.json"),
        r#"{"id":"11040000-0000-0000-0000-000000000003","name":"SO","publisher":"Test","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(ws.join("src/a.al"), OP_SOURCE).unwrap();
    // Routine, operation, answer, temporary writes, other sites' undecided reasons (null: decided).
    let rows = [
        ("Temp", "Modify", "no", 1, serde_json::json!([])),
        ("Temp", "Insert", "no", 0, serde_json::json!([null])),
        (
            "Guarded",
            "Modify",
            "unknown",
            0,
            serde_json::json!(["unknown-table-write"]),
        ),
        (
            "Both",
            "Modify",
            "unknown",
            1,
            serde_json::json!(["unknown-table-write"]),
        ),
    ];
    let mut jobs = Vec::new();
    for (routine, op, ..) in &rows {
        let routine = format!("SO Use::{routine}");
        let ask = [
            "prove",
            ws.to_str().unwrap(),
            &routine,
            "writes-table:SO Row",
        ];
        for extra in [&["--format", "json"][..], &["--format", "json", "--op", op]] {
            jobs.push(ask.iter().chain(extra).map(|a| (*a).to_string()).collect());
        }
    }
    let docs = answers(&jobs, &dir.path().join("answers"));
    for ((routine, op, answer, temporary, undecided), docs) in rows.iter().zip(docs.chunks(2)) {
        assert_eq!(docs[0]["payload"]["result"]["answer"], "no", "{routine}");
        let v = &docs[1]["payload"];
        let sites = v["result"]["otherSites"].as_array().unwrap();
        let reasons: Vec<_> = sites.iter().map(|s| s["undecided"].clone()).collect();
        let got = serde_json::json!([
            v["result"]["answer"],
            v["slice"]["temporaryWrites"],
            reasons
        ]);
        assert_eq!(
            got,
            serde_json::json!([answer, temporary, undecided]),
            "{routine} {op}"
        );
    }
}
