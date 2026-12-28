//! What an edge that only may run proves for the callers questions ([`super`]): each wrong `yes` beside
//! the ones that must stay.
use crate::engine::l5::prove::{ProveJob, ProveRunResult};

const PENDING: &str = "callers-have-pending-writes";
const TRAPS: &str = "callers-intercept-errors";
const NO_USER: &str = "callers-may-run-noninteractive";

/// `M Log` or the isolated storage is written, or `M Asked::R` called, by a subscriber that leaves at
/// once for a temporary `M Row` (of `M Trig`: without `RunTrigger`), and by one of the text filter event.
const COMMON: &str = r#"table 50100 "M Row" { fields { field(1; K; Integer) { } field(2; T; Text[50]) { } field(3; N; Integer) { } } }
table 50101 "M Log" { fields { field(1; K; Integer) { } } }
table 50102 "M Other" { fields { field(1; K; Integer) { } } }
table 50103 "M Trig" { fields { field(1; K; Integer) { } } }
codeunit 2000000007 "Filter Helper Triggers"
{
    [BusinessEvent(false)]
    procedure MakeTextFilter(var TextFilterText: Text) begin end;
}
codeunit 50104 "M Asked" { Access = Internal; procedure R() begin end; procedure Text() begin end; }
codeunit 50105 "M Subs"
{
    [EventSubscriber(ObjectType::Table, Database::"M Row", 'OnAfterDeleteEvent', '', false, false)]
    local procedure WriteOnDelete(var Rec: Record "M Row"; RunTrigger: Boolean)
    var L: Record "M Log";
    begin
        if Rec.IsTemporary() then exit;
        L.Insert();
    end;

    [EventSubscriber(ObjectType::Table, Database::"M Row", 'OnAfterModifyEvent', '', false, false)]
    local procedure AskOnModify(var Rec: Record "M Row"; var xRec: Record "M Row"; RunTrigger: Boolean)
    var A: Codeunit "M Asked";
    begin
        if Rec.IsTemporary() then exit;
        A.R();
    end;

    [EventSubscriber(ObjectType::Table, Database::"M Row", 'OnAfterInsertEvent', '', false, false)]
    local procedure StoreOnInsert(var Rec: Record "M Row"; RunTrigger: Boolean)
    begin
        if Rec.IsTemporary() then exit;
        IsolatedStorage.Set('K', 'V');
    end;

    [EventSubscriber(ObjectType::Table, Database::"M Row", 'OnAfterValidateEvent', 'N', false, false)]
    local procedure AskOnValidate(var Rec: Record "M Row"; var xRec: Record "M Row"; CurrFieldNo: Integer)
    var A: Codeunit "M Asked";
    begin
        if Rec.IsTemporary() then exit;
        A.R();
    end;

    [EventSubscriber(ObjectType::Table, Database::"M Trig", 'OnAfterModifyEvent', '', false, false)]
    local procedure AskOnTrigger(var Rec: Record "M Trig"; var xRec: Record "M Trig"; RunTrigger: Boolean)
    var A: Codeunit "M Asked";
    begin
        if not RunTrigger then exit;
        A.R();
    end;

    [EventSubscriber(ObjectType::Table, Database::"M Trig", 'OnAfterRenameEvent', '', false, false)]
    local procedure AskOnRename(var Rec: Record "M Trig"; var xRec: Record "M Trig"; RunTrigger: Boolean)
    var A: Codeunit "M Asked";
    begin
        if not RunTrigger then exit;
        A.R();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Filter Helper Triggers", 'MakeTextFilter', '', false, false)]
    local procedure OnFilter(var TextFilterText: Text)
    var A: Codeunit "M Asked"; L: Record "M Log";
    begin
        A.Text();
        L.Insert();
    end;
}
"#;

/// The answer about `routine` for the workspace of [`COMMON`] and `code`, nobody depending on it.
fn ask(code: &str, routine: &str, question: &str) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let app = r#"{ "id": "aaaaaaaa-0000-4000-8000-0000000000e1", "name": "M", "publisher": "t", "version": "1.0.0.0" }"#;
    for (name, text) in [("app.json", app), ("Common.al", COMMON), ("Case.al", code)] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let needs = crate::program::inputs::WorkspaceNeeds {
        build_only: false,
        fingerprint_rows: true,
    };
    let inputs = crate::program::inputs::WorkspaceInputs::read(dir.path(), &needs);
    let job = ProveJob {
        detectors: crate::engine::l5::detectors::default_detectors(),
        inputs: &inputs,
        routine_selector: routine,
        question_text: question,
        alsem_ver: "test",
        deterministic: true,
        single_app: false,
        closed_world: false,
        assume_no_dependents: true,
        human: false,
        detail: true,
        out: None,
        slice: None,
        surface: Default::default(),
    };
    let r = crate::engine::batch::run_doc(&job)
        .one::<Result<ProveRunResult, String>>()
        .unwrap()
        .unwrap_or_else(|e| panic!("prove failed: {e}"));
    assert_eq!(r.exit_code, 0, "answered: {}", r.human_text);
    let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
    let answer = v["payload"]["result"]["answer"].as_str().unwrap();
    (answer.to_string(), r.human_text)
}

fn check(cases: &[(&str, &str, &str, &str)], wrap: impl Fn(&str) -> String) {
    let mut wrong = Vec::new();
    for &(expected, routine, question, body) in cases {
        let (got, text) = ask(&wrap(body), routine, question);
        if got != expected {
            wrong.push(format!(
                "{question}: {body}\n  {expected}, not {got}:\n{text}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn cu(body: &str) -> String {
    format!("codeunit 50110 \"M C\"\n{{\n    Access = Internal;\n    {body}\n}}\n")
}

/// KNOWN LIMIT, not what is right: only temporary records are written before `Target`, so the answer
/// should be `no`. A write in a procedure below counts as one of a stored record, whatever record the call
/// hands over. When this is mended the test fails: change it then.
#[test]
fn a_temporary_record_filled_by_a_procedure_below_still_counts_as_stored() {
    let build = |helper: &str| {
        cu(&format!(
            "procedure Go() var Rows: Record \"M Row\" temporary; Logs: Record \"M Log\" temporary; begin Build(Rows, Logs); Target(); end; \
             procedure Build(var Rows: Record \"M Row\" temporary; var Logs: Record \"M Log\" temporary) begin Rows.DeleteAll(); AddLine(Logs); end; \
             local procedure AddLine(var L: Record \"M Log\"{helper}) begin L.Insert(); end; \
             local procedure Target() begin end;"
        ))
    };
    let answer = |helper: &str| ask(&build(helper), "M C::Target", PENDING).0;
    assert_eq!(answer(""), "yes");
    assert_eq!(answer(" temporary"), "unknown");
}

/// The write before the call is the subscriber's alone: a sure one only where the record is stored.
///
/// Discrimination (2026-12-27): with `drop_unsure` returning at once every `unknown` here is `yes`;
/// with `surely_writes` true for all code that writes the table, the nested one.
#[test]
fn a_write_in_a_subscriber_that_may_leave_at_once_is_no_sure_pending_write() {
    let t = "local procedure Target() begin end;";
    let fill = "procedure Fill(var Rows: Record \"M Row\" temporary)";
    let nested = format!(
        "{fill} begin Empty(Rows); Target(); end; local procedure Empty(var Rows: Record \"M Row\" temporary) begin Rows.DeleteAll(); end; {t}"
    );
    let cases = [
        (
            "unknown",
            format!("{fill} begin Rows.DeleteAll(); Target(); end; {t}"),
        ),
        (
            "unknown",
            format!(
                "procedure Go() var Rows: Record \"M Row\" temporary; begin Fill(Rows); end; {fill} begin Rows.DeleteAll(); Target(); end; {t}"
            ),
        ),
        (
            "unknown",
            format!(
                "{fill} var I: Integer; begin for I := 1 to 2 do begin Target(); Rows.DeleteAll(); end; end; {t}"
            ),
        ),
        (
            "unknown",
            format!(
                "{fill} begin if Rows.FindFirst() then Rows.Delete() else exit; Target(); end; {t}"
            ),
        ),
        ("unknown", nested.clone()),
        // A stored record, handed over or its own; another write; the write of a caller above.
        (
            "yes",
            format!(
                "procedure Go() var Rows: Record \"M Row\"; begin Fill(Rows); end; {fill} begin Rows.DeleteAll(); Target(); end; {t}"
            ),
        ),
        (
            "yes",
            format!("procedure Go() var Rows: Record \"M Row\"; begin Fill(Rows); end; {nested}"),
        ),
        (
            "yes",
            format!(
                "procedure Fill() var Rows: Record \"M Row\"; begin Rows.DeleteAll(); Target(); end; {t}"
            ),
        ),
        (
            "yes",
            format!(
                "{fill} var O: Record \"M Other\"; begin O.Insert(); Rows.DeleteAll(); Target(); end; {t}"
            ),
        ),
        (
            "yes",
            format!(
                "procedure Top(var Rows: Record \"M Row\" temporary) var O: Record \"M Other\"; begin O.Insert(); Fill(Rows); end; {fill} begin Rows.DeleteAll(); Target(); end; {t}"
            ),
        ),
        // Its own temporary record, and a write only after the call.
        (
            "no",
            format!(
                "procedure Fill() var Rows: Record \"M Row\" temporary; begin Rows.DeleteAll(); Target(); end; {t}"
            ),
        ),
        (
            "no",
            format!("{fill} begin Target(); Rows.DeleteAll(); end; {t}"),
        ),
        // A filter text that only may hold a token, and one that does.
        (
            "unknown",
            format!(
                "procedure Fill(F: Text) var Rows: Record \"M Row\"; begin Rows.SetFilter(T, F); Target(); end; {t}"
            ),
        ),
        (
            "yes",
            format!(
                "procedure Fill() var Rows: Record \"M Row\"; begin Rows.SetFilter(T, '%MYTOKEN'); Target(); end; {t}"
            ),
        ),
    ];
    let cases = cases
        .each_ref()
        .map(|(a, body)| (*a, "M C::Target", PENDING, body.as_str()));
    check(&cases, cu);
}

/// ENG-1243: `Mixed` writes the log over an event that a temporary record leaves, and over a call of which
/// the build chooses the overload. Neither way is sure, so the write is not.
///
/// Discrimination: without `is_by_build_call` in `finds_sure_write` the last case is `yes`.
#[test]
fn a_write_behind_a_call_that_the_build_decides_is_no_sure_pending_write() {
    // Before the call, and in another subscriber of the event that runs the target.
    let before =
        "procedure Fill(var Rows: Record \"M Row\" temporary) begin Mixed(Rows); Target(); end;";
    let on = "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"M C\", 'Sent', '', false, false)] local procedure";
    let beside = format!(
        "procedure Fill(var Rows: Record \"M Row\" temporary) begin Sent(Rows); end; \
         [InternalEvent(false)] local procedure Sent(var Rows: Record \"M Row\" temporary) begin end; \
         {on} One(var Rows: Record \"M Row\" temporary) begin Target(); end; \
         {on} Two(var Rows: Record \"M Row\" temporary) begin Mixed(Rows); end;"
    );
    let code = |count: &str, fill: &str| {
        format!(
            "table 50120 \"M Crate\" {{ fields {{ field(1; K; Integer) {{ }} }} {count} }}\n{}",
            cu(&format!(
                "procedure Go() var Rows: Record \"M Row\" temporary; begin Fill(Rows); end; \
                 {fill} \
                 procedure Mixed(var Rows: Record \"M Row\" temporary) var C: Record \"M Crate\"; begin Rows.DeleteAll(); Show(C.Count()); end; \
                 local procedure Show(T: Text) var L: Record \"M Log\"; begin L.Insert(); end; \
                 local procedure Show(N: Integer) begin end; \
                 local procedure Target() begin end;"
            ))
        )
    };
    let every = "procedure Count(): Text begin end;";
    let one = format!("\n#if OLD\n    {every}\n#endif\n");
    for fill in [before, &beside] {
        // In the second the overload that writes runs in every build.
        for (expected, count) in [("unknown", one.as_str()), ("yes", every)] {
            let (answer, text) = ask(&code(count, fill), "M C::Target", PENDING);
            assert_eq!(answer, expected, "{count}\n{fill}:\n{text}");
        }
    }
    // Unknown code is not looked for behind a checked run, so here only the search itself decides. Exact
    // would be `no`: such a run commits or rolls back its own writes (ENG-475). It must not be `yes`.
    let run = "procedure Fill(var Rows: Record \"M Row\" temporary) begin Helper(); Target(); end; \
               local procedure Helper() begin if Codeunit.Run(Codeunit::\"M Runner\") then; end;";
    let runner = "codeunit 50121 \"M Runner\" { trigger OnRun() var Rows: Record \"M Row\" temporary; C: Codeunit \"M C\"; begin C.Mixed(Rows); end; }";
    let source = format!("{}{runner}\n", code(&one, run));
    let (answer, text) = ask(&source, "M C::Target", PENDING);
    assert_eq!(answer, "unknown", "behind a checked run:\n{text}");
}

/// The caller above the event: its write, trap or background start counts only where the event surely
/// runs the code, on some way.
///
/// Discrimination (2026-12-27): with `only_may_run` false every `unknown` here is `yes`; with
/// `MAY_RUN` left out of the key of `evals`, the last case of `M Asked::R` is `unknown`.
#[test]
fn what_is_above_an_event_that_may_not_run_the_code_is_no_sure_witness() {
    let fill = "procedure Fill(var Rows: Record \"M Row\" temporary) var O: Record \"M Other\"; begin O.Insert(); Rows.Modify(); end;";
    let try_it = "[TryFunction] procedure TryIt(var Rows: Record \"M Row\" temporary) begin Rows.Modify(); end;";
    let job = |rows: &str| {
        format!(
            "procedure Go() var S: Integer; begin StartSession(S, Codeunit::\"M Job\"); end; }} codeunit 50111 \"M Job\" {{ trigger OnRun() begin H.It(Rows); end; var H: Codeunit \"M H\"; Rows: Record \"M Row\"{rows}; }} codeunit 50112 \"M H\" {{ Access = Internal; procedure It(var Rows: Record \"M Row\" temporary) begin Rows.Modify(); end;"
        )
    };
    let page = |rows: &str| {
        format!(
            "procedure Go() begin if Open() then; end; [TryFunction] local procedure Open() begin Page.RunModal(Page::\"M P\"); end; }} page 50113 \"M P\" {{ trigger OnOpenPage() begin H.It(Rows); end; var H: Codeunit \"M H\"; Rows: Record \"M Row\"{rows}; }} codeunit 50112 \"M H\" {{ Access = Internal; procedure It(var Rows: Record \"M Row\" temporary) begin Rows.Modify(); end;"
        )
    };
    let trig = |run: &str| {
        format!(
            "procedure Go(B: Boolean) begin if Do(B) then; end; [TryFunction] procedure Do(B: Boolean) var T: Record \"M Trig\"; begin T.{run}; end;"
        )
    };
    let cases = [
        ("unknown", PENDING, fill.to_string()),
        (
            "yes",
            PENDING,
            format!("procedure Go() var Rows: Record \"M Row\"; begin Fill(Rows); end; {fill}"),
        ),
        // Another caller that needs no event.
        (
            "yes",
            PENDING,
            format!(
                "{fill} procedure Direct() var O: Record \"M Other\"; A: Codeunit \"M Asked\"; begin O.Insert(); A.R(); end;"
            ),
        ),
        (
            "unknown",
            TRAPS,
            format!(
                "procedure Go(var Rows: Record \"M Row\" temporary) begin if TryIt(Rows) then; end; {try_it}"
            ),
        ),
        (
            "yes",
            TRAPS,
            format!(
                "procedure Go() var Rows: Record \"M Row\"; begin if TryIt(Rows) then; end; {try_it}"
            ),
        ),
        // Past a page, whose step keeps few of the path's bits.
        ("unknown", TRAPS, page(" temporary")),
        ("yes", TRAPS, page("")),
        ("unknown", NO_USER, job(" temporary")),
        ("yes", NO_USER, job("")),
        ("unknown", TRAPS, trig("Modify(B)")),
        ("yes", TRAPS, trig("Modify(true)")),
        // Every event is raised, so nothing hides a caller; none with a trap reaches the code.
        (
            "no",
            TRAPS,
            format!(
                "{} procedure Other() var T: Record \"M Trig\"; R: Record \"M Row\"; begin T.Rename(1); R.Modify(); R.Validate(N, 1); end;",
                trig("Modify(false)")
            ),
        ),
        ("yes", TRAPS, trig("Rename(1)")),
        // The trap is reached over the event first, then over the longer way that surely runs.
        (
            "yes",
            TRAPS,
            "procedure Go(var Rows: Record \"M Row\" temporary) begin if Both(Rows) then; end; [TryFunction] procedure Both(var Rows: Record \"M Row\" temporary) begin Rows.Modify(); One(); end; local procedure One() begin Two(); end; local procedure Two() begin Three(); end; local procedure Three() begin Four(); end; local procedure Four() var A: Codeunit \"M Asked\"; begin A.R(); end;".to_string(),
        ),
    ];
    let cases = cases
        .each_ref()
        .map(|(a, q, body)| (*a, "M Asked::R", *q, body.as_str()));
    check(&cases, cu);

    let cases = [
        (
            "unknown",
            TRAPS,
            "procedure Go(F: Text) begin if Do(F) then; end; [TryFunction] procedure Do(F: Text) var Rows: Record \"M Row\"; begin Rows.SetFilter(T, F); end;",
        ),
        (
            "yes",
            TRAPS,
            "procedure Go() begin if Do() then; end; [TryFunction] procedure Do() var Rows: Record \"M Row\"; begin Rows.SetFilter(T, '%MYTOKEN'); end;",
        ),
        (
            "no",
            TRAPS,
            "procedure Go(F: Text) var Rows: Record \"M Row\"; begin Rows.SetFilter(T, F); end;",
        ),
    ];
    let cases = cases.map(|(a, q, body)| (a, "M Asked::Text", q, body));
    check(&cases, cu);
}

/// A background start leads to the code over such an event, and also over a run whose number is not
/// known. The answer names the second way too, so the reason must not say that there is only one.
#[test]
fn the_reason_does_not_say_that_the_way_over_the_event_is_the_only_one() {
    let code = cu(
        "procedure Go() var S: Integer; begin StartSession(S, Codeunit::\"M Job\"); end; } codeunit 50111 \"M Job\" { trigger OnRun() var A: Codeunit \"M Any\"; Rows: Record \"M Row\" temporary; begin H.It(Rows); A.Start(50114); end; var H: Codeunit \"M H\"; } codeunit 50112 \"M H\" { Access = Internal; procedure It(var Rows: Record \"M Row\" temporary) begin Rows.Modify(); end; } codeunit 50113 \"M Any\" { procedure Start(Which: Integer) begin Codeunit.Run(Which); end; } codeunit 50114 \"M Last\" { trigger OnRun() var A: Codeunit \"M Asked\"; begin A.R(); end;",
    );
    let (answer, text) = ask(&code, "M Asked::R", NO_USER);
    assert_eq!(answer, "unknown", "{text}");
    for part in [
        "[via-hub] codeunit OnRun [context: background session or task]: Codeunit \"M Job\"",
        "Codeunit \"M Job\" is a background-start entry; one way found goes through an event that may not run the code behind it",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }

    // Here the event stands between the caller and its write, not between the caller and the code asked.
    let code = cu(
        "procedure Fill(var Rows: Record \"M Row\" temporary) begin Rows.DeleteAll(); Target(); end; local procedure Target() begin end;",
    );
    let text = ask(&code, "M C::Target", PENDING).1;
    let part =
        "before the call; one way found goes through an event that may not run the code behind it";
    assert!(text.contains(part), "{part}\n{text}");
}

/// What the page's `OnQueryClosePage` leaves open for its `OnClosePage`: the sure write counts, also
/// where a table with a smaller number is written beside it that only may be.
///
/// Discrimination (2026-12-27, before the repair): the first three cases were `unknown`, the last one
/// `yes`. The one with two exits is `yes` with `write_sites` in place of `sure_write_sites`, and when a
/// temporary record that is handed over counts.
#[test]
fn a_sure_write_of_the_closing_page_counts_beside_one_that_only_may_run() {
    let page = |body: &str| {
        format!(
            r#"page 50110 "M P" {{ SourceTable = "M Other"; layout {{ area(Content) {{ field(K; Rec.K) {{ }} }} }}
    trigger OnQueryClosePage(How: Action): Boolean var H: Codeunit "M H"; O: Record "M Other"; begin {body} end;
    trigger OnClosePage() var H: Codeunit "M H"; begin H.Target(); end;
    var Tmp: Record "M Row" temporary; }}
codeunit 50111 "M H" {{ Access = Internal;
    procedure Empty(var R: Record "M Row" temporary) begin R.DeleteAll(); end;
    procedure Fill(var R: Record "M Row" temporary) begin R.Insert(); end;
    procedure Both(var R: Record "M Row" temporary) var O: Record "M Other"; begin R.DeleteAll(); O.Insert(); end;
    procedure Target() begin end; }}
"#
        )
    };
    let cases = [
        ("yes", "H.Empty(Tmp); O.Insert(); exit(true);"),
        ("yes", "H.Empty(Tmp); IsolatedStorage.Set('K', 'V'); exit(true);"),
        ("yes", "H.Both(Tmp); exit(true);"),
        ("yes", "O.Insert(); exit(true);"),
        ("unknown", "H.Empty(Tmp); exit(true);"),
        // The sure write is made on the other way out only: that close is refused.
        (
            "unknown",
            "if How = Action::OK then begin H.Empty(Tmp); exit(true); end; O.Insert(); exit(false);",
        ),
        // A write with no table to name.
        ("unknown", "H.Fill(Tmp); exit(true);"),
    ]
    .map(|(a, body)| (a, "M H::Target", PENDING, body));
    check(&cases, page);

    // The same write before a call.
    let before = |go: &str| {
        format!(
            "procedure Go({go}; begin Fill(Rows); Target(); end; local procedure Fill(var Rows: Record \"M Row\" temporary) begin Rows.Insert(); end; local procedure Target() begin end;"
        )
    };
    let cases = [
        ("unknown", before("var Rows: Record \"M Row\" temporary)")),
        ("no", before(") var Rows: Record \"M Row\" temporary")),
        ("yes", before(") var Rows: Record \"M Row\"")),
    ];
    let cases = cases
        .each_ref()
        .map(|(a, body)| (*a, "M C::Target", PENDING, body.as_str()));
    check(&cases, cu);
}

/// The raising record is a stored one though the operation itself does not say so: the result of a
/// function, a RecordRef opened on a table, the `Rec` of a subscriber that has left for a temporary one.
///
/// Discrimination (2026-12-27, before the repair): every `yes` here was `unknown`; with `returns_stored`,
/// `hands_back_only`, `opened_stored` or the check of `is_stored` always true, or any call result taken
/// for a run of the trigger, the `unknown` ones are `yes`.
#[test]
fn an_event_raised_for_a_record_that_is_surely_stored_is_a_sure_edge() {
    let try_it = |rest: &str| {
        format!(
            "procedure Go(var P: Record \"M Row\" temporary; B: Boolean) begin if TryIt(P, B) then; end; [TryFunction] local procedure TryIt(var P: Record \"M Row\" temporary; B: Boolean) {rest}"
        )
    };
    let get = |result: &str| format!("local procedure GetRow() R: Record {result}; begin end;");
    let row = get("\"M Row\"");
    let temporary = get("\"M Row\" temporary");
    let trig = get("\"M Trig\"");
    let result = |value: &str| {
        try_it(&format!(
            "begin GetRow().Modify(); end; local procedure GetRow(): Record \"M Row\" var S: Record \"M Row\"; X: array[2] of Record \"M Row\" temporary; begin if S.Get(1) then exit(S); exit({value}); end; local procedure Inner() I: Record \"M Row\" temporary begin end;"
        ))
    };
    let field = |bind: &str| {
        try_it(&format!(
            "var Rw: Record \"M Row\"; RR: RecordRef; F: FieldRef; begin {bind} F := RR.Field(3); F.Validate(1); end;"
        ))
    };
    let looped = |bind: &str| {
        try_it(&format!(
            "var RR: RecordRef; begin {bind} if RR.FindFirst() then RR.Modify(); end;"
        ))
    };
    let chain = |guard: &str| {
        try_it(&format!(
            "var R: Record \"M Row\"; begin R.Insert(); end; [EventSubscriber(ObjectType::Table, Database::\"M Row\", 'OnBeforeInsertEvent', '', false, false)] local procedure Chain(var Rec: Record \"M Row\"; RunTrigger: Boolean) begin {guard} Rec.Modify(); end;"
        ))
    };
    let cases = [
        (
            "yes",
            try_it(&format!("begin GetRow().Modify(); end; {row}")),
        ),
        (
            "yes",
            try_it(&format!("begin GetRow().Validate(N, 1); end; {row}")),
        ),
        (
            "yes",
            try_it(&format!("begin GetRow().Modify(true); end; {trig}")),
        ),
        (
            "unknown",
            try_it(&format!("begin GetRow().Modify(B); end; {trig}")),
        ),
        (
            "unknown",
            try_it(&format!("begin GetRow().Modify(); end; {temporary}")),
        ),
        (
            "unknown",
            try_it(
                "begin GetRow().Modify(); end; local procedure GetRow(): Record \"M Row\" var R: Record \"M Row\" temporary; begin exit(R); end;",
            ),
        ),
        ("yes", result("S")),
        ("unknown", result("X[1]")),
        ("unknown", result("Inner()")),
        ("yes", field("RR.Open(Database::\"M Row\");")),
        ("yes", field("RR.GetTable(Rw);")),
        ("unknown", field("RR.GetTable(P);")),
        ("unknown", field("RR.Open(Database::\"M Row\", B);")),
        ("yes", looped("RR.Open(Database::\"M Row\");")),
        ("unknown", looped("RR.Open(Database::\"M Row\", B);")),
        ("yes", chain("if Rec.IsTemporary() then exit;")),
        ("unknown", chain("")),
    ];
    let cases = cases
        .each_ref()
        .map(|(a, body)| (*a, "M Asked::R", TRAPS, body.as_str()));
    check(&cases, cu);
}
