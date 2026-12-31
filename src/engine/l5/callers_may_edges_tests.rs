//! What an edge that only may run proves for the callers questions ([`super`]): each wrong `yes` beside
//! the ones that must stay.
use super::runs_page_on_stored;
use crate::engine::l5::prove::{ProveJob, ProveRunResult};
use crate::engine::l5::test_support::object_run_call_site;
use crate::program::body::features::{PCallSite, PCallee};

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

/// One program about a table event: `Go` raises `event` of `table` with its own record and calls `Target`;
/// `TryIt` raises it under a trap, and a background session's `OnRun` does too. The subscriber writes
/// `M Log` and calls `M Asked::R` behind `guard`.
#[derive(Clone, Copy)]
struct Shape<'a> {
    table: &'a str,
    event: &'a str,
    /// How the subscriber takes its records, and what follows them in its list.
    by: &'a str,
    tail: &'a str,
    guard: &'a str,
    /// More objects.
    extra: &'a str,
    /// What is done with the record `Tmp` instead of raising the event there.
    does: Option<&'a str>,
    /// More of `M C`.
    more: &'a str,
}

const LEAVES_FOR_TEMPORARY: &str = "if Rec.IsTemporary() then exit;";
const LEAVES_WITHOUT_TRIGGER: &str = "if not RunTrigger then exit;";
const PLAIN: Shape<'static> = Shape {
    table: "M Other",
    event: "Insert",
    by: "var ",
    tail: "; RunTrigger: Boolean",
    guard: LEAVES_FOR_TEMPORARY,
    extra: "",
    does: None,
    more: "",
};
const MODIFIED: Shape<'static> = Shape {
    event: "Modify",
    guard: LEAVES_WITHOUT_TRIGGER,
    ..PLAIN
};

impl Shape<'_> {
    fn code(&self) -> String {
        let Shape {
            table,
            event,
            by,
            tail,
            guard,
            extra,
            does,
            more,
        } = self;
        let raise = format!("Tmp.{event}();");
        let does = does.unwrap_or(&raise);
        let before = if *event == "Modify" {
            format!("; {by}xRec: Record \"{table}\"")
        } else {
            String::new()
        };
        let own = format!("var Tmp: Record \"{table}\" temporary; W: Codeunit \"M C\";");
        format!(
            r#"{extra}
codeunit 50110 "M C"
{{
    Access = Internal;
    procedure Go() {own} begin {does} Target(); end;
    procedure Trap() begin if TryIt() then; end;
    [TryFunction] local procedure TryIt() {own} begin {does} end;
    procedure Start() var S: Integer; begin StartSession(S, Codeunit::"M Job"); end;
    procedure Target() begin end;
    {more}
}}
codeunit 50111 "M Job" {{ Access = Internal; trigger OnRun() {own} begin {does} end; }}
codeunit 50112 "M Told" {{ Access = Internal; procedure R() begin end; }}
codeunit 50113 "M Hears"
{{
    Access = Internal;
    [EventSubscriber(ObjectType::Table, Database::"{table}", 'OnAfter{event}Event', '', false, false)]
    local procedure Changed({by}Rec: Record "{table}"{before}{tail})
    var L: Record "M Log"; A: Codeunit "M Told";
    begin
        {guard}
        L.Insert();
        A.R();
    end;
}}
"#
        )
    }

    /// Pending writes before `Target`, a trap and a background start above `M Asked::R`, and whether `Go`
    /// writes `M Log`. The third is `unknown` for [`PLAIN`] too (nobody calls `Go`): there it shows only that
    /// no shape makes it a firm `yes`.
    fn answers(&self) -> [String; 4] {
        let code = self.code();
        [
            ("M C::Target", PENDING),
            ("M Told::R", TRAPS),
            ("M Told::R", NO_USER),
            ("M C::Go", "writes-table:M Log"),
        ]
        .map(|(routine, question)| ask(&code, routine, question).0)
    }
}

fn check_shapes(cases: &[(&str, Shape<'_>, [&str; 4])]) {
    let mut wrong = Vec::new();
    for (name, shape, want) in cases {
        let got = shape.answers();
        if got != *want {
            wrong.push(format!("{name}: {got:?}, not {want:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Only the table's own `IsTemporary`, its extension's included, stands in for the platform's. Another
/// table's leaves the guard as it is. (alc 18.0.41 binds the call to the record's own table.)
#[test]
fn another_tables_own_is_temporary_leaves_the_guard() {
    let method = "procedure IsTemporary(): Boolean begin exit(false); end;";
    let other =
        format!("table 50120 \"M Own\" {{ fields {{ field(1; K; Integer) {{ }} }} {method} }}");
    let field = "table 50120 \"M Own\" { fields { field(1; K; Integer) { } field(2; IsTemporary; Boolean) { } } }";
    let extension = format!("tableextension 50121 \"M Ext\" extends \"M Other\" {{ {method} }}");
    let extended_elsewhere =
        format!("tableextension 50121 \"M Ext\" extends \"M Row\" {{ {method} }}");
    let unread = format!(
        "tableextension 50121 \"M Ext\"\n#if X\nextends \"M Row\"\n#else\nextends \"M Other\"\n#endif\n{{ {method} }}"
    );
    // Without a caller nobody knows whether a user is there.
    let no = ["no", "no", "unknown", "no"];
    let with = |extra| Shape { extra, ..PLAIN };
    let modified = |extra| Shape { extra, ..MODIFIED };
    check_shapes(&[
        ("no such name", PLAIN, no),
        ("another table's procedure", with(&other), no),
        ("another table's field", with(field), no),
        ("another table's extension", with(&extended_elsewhere), no),
        ("no such name, RunTrigger", MODIFIED, no),
        (
            "another table's procedure, RunTrigger",
            modified(&other),
            no,
        ),
        ("another table's field, RunTrigger", modified(field), no),
        ("its own extension's", with(&extension), ["unknown"; 4]),
        // al-sem doesn't read such an object (ENG-1237), so the guard counts; the file's lost code keeps it open.
        ("an unread extension's", with(&unread), ["unknown"; 4]),
        // The guard never asks `Rec`, so the name does not matter.
        ("its own extension's, RunTrigger", modified(&extension), no),
    ]);
}

/// The same in a plain procedure, for both guards the engine reads there: one that leaves for a temporary
/// record, and one that raises an error for a stored one, so that what follows has a temporary record.
#[test]
fn the_tables_own_is_temporary_is_no_guard_in_a_plain_procedure() {
    let own = |table: &str| {
        format!(
            "tableextension 50121 \"M Ext\" extends \"{table}\" {{ procedure IsTemporary(): Boolean begin exit(false); end; }}"
        )
    };
    let mut wrong = Vec::new();
    for (guard, routine, question, no_guard) in [
        (
            "if Rw.IsTemporary() then exit;",
            "M C::Go",
            "writes-table:M Log",
            "yes",
        ),
        // Any caller's record, so never surely a stored one.
        (
            "if not Rw.IsTemporary() then Error('x');",
            "M C::Fill",
            "writes-table:M Other",
            "unknown",
        ),
    ] {
        let more = format!(
            "procedure Fill(var Rw: Record \"M Other\") var L: Record \"M Log\"; begin {guard} Rw.Insert(); L.Insert(); end;"
        );
        for (extra, want) in [
            (String::new(), "no"),
            (own("M Row"), "no"),
            (own("M Other"), no_guard),
        ] {
            let shape = Shape {
                does: Some("W.Fill(Tmp);"),
                more: &more,
                extra: &extra,
                ..PLAIN
            };
            let (got, _) = ask(&shape.code(), routine, question);
            if got != want {
                wrong.push(format!("{guard} {extra}: {got}, not {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What the code does not say gives no firm answer: the list of the subscriber varies by `#if`, so another
/// build may take a copy, or nobody measured what a copy of a `TableType = Temporary` record is.
#[test]
fn a_subscriber_that_may_leave_proves_nothing() {
    let varying = "\n#if X\n; RunTrigger: Boolean\n#endif\n";
    let buffer =
        "table 50122 \"M Buffer\" { TableType = Temporary; fields { field(1; K; Integer) { } } }";
    let copy = Shape { by: "", ..PLAIN };
    let open = ["unknown"; 4];
    let opens = Shape {
        does: Some("Page.RunModal(Page::\"M Page\");"),
        extra: "page 50123 \"M Page\" { SourceTable = \"M Other\"; SourceTableTemporary = true; layout { area(Content) { repeater(R) { field(K; Rec.K) { } } } } }",
        ..PLAIN
    };
    check_shapes(&[
        (
            "#if in the list",
            Shape {
                tail: varying,
                ..PLAIN
            },
            open,
        ),
        (
            "a copy of a TableType = Temporary record",
            Shape {
                table: "M Buffer",
                extra: buffer,
                ..copy
            },
            open,
        ),
        (
            "a TableType = Temporary record by `var`",
            Shape {
                table: "M Buffer",
                extra: buffer,
                ..PLAIN
            },
            ["no", "no", "unknown", "no"],
        ),
        // Measured: a copy of any other temporary record is a stored one.
        ("a copy", copy, ["yes"; 4]),
        // A page's own inserts into its temporary records.
        ("a page", opens, ["no", "no", "unknown", "no"]),
        (
            "a page, #if in the list",
            Shape {
                tail: varying,
                ..opens
            },
            // As on stored records: what the page's user does is no write of `Go`.
            ["no", "unknown", "unknown", "no"],
        ),
    ]);
    // Where only one build has the parameter, the guard asks a variable of the codeunit in the other.
    let head = "codeunit 50113 \"M Hears\"\n{\n    Access = Internal;";
    for (tail, want) in [(MODIFIED.tail, "no"), (varying, "unknown")] {
        let code = Shape { tail, ..MODIFIED }.code();
        assert!(code.contains(head));
        let code = code.replace(head, &format!("{head}\n    var RunTrigger: Boolean;"));
        for (routine, question) in [("M C::Go", "writes-table:M Log"), ("M Told::R", TRAPS)] {
            let got = ask(&code, routine, question).0;
            assert_eq!(got, want, "a guard on RunTrigger, {question}: {code}");
        }
    }
    // A `local` procedure that every caller hands a temporary record: the event stays where the
    // subscriber only may leave.
    // `Also` surely leaves for the same write, which says nothing of the other subscriber.
    let raises = |tail| Shape {
        extra: "codeunit 50124 \"M Also\" { [EventSubscriber(ObjectType::Table, Database::\"M Other\", 'OnAfterInsertEvent', '', false, false)] local procedure Also(var Rec: Record \"M Other\") begin if Rec.IsTemporary() then exit; end; }",
        does: Some("Raise(Tmp);"),
        more: "local procedure Raise(var Row: Record \"M Other\") begin Row.Insert(); end;",
        tail,
        ..PLAIN
    };
    // With an `#if` in the list the handover is undecided already; with the table's own `IsTemporary` only
    // the guard is.
    let own = "\ntableextension 50125 \"M Ext\" extends \"M Other\" { procedure IsTemporary(): Boolean begin exit(false); end; }";
    let anothers = own.replace("extends \"M Other\"", "extends \"M Row\"");
    for (tail, own, want) in [
        (PLAIN.tail, "", "no"),
        (varying, "", "unknown"),
        (PLAIN.tail, own, "unknown"),
        (PLAIN.tail, &anothers, "no"),
    ] {
        let code = raises(tail).code() + own;
        // `M Job` can't call it.
        let code = code.replace("OnRun() var Tmp: Record \"M Other\" temporary; W: Codeunit \"M C\"; begin Raise(Tmp); end;", "OnRun() begin end;");
        for (routine, question) in [("M C::Go", "writes-table:M Log"), ("M Told::R", TRAPS)] {
            let got = ask(&code, routine, question).0;
            assert_eq!(
                got, want,
                "a local procedure in between, {question}: {code}"
            );
        }
    }
}

/// The page of [`a_subscriber_that_may_leave_proves_nothing`] on stored records: its user may do nothing,
/// and what they do is no write of `Go`. So nothing above a page is sure, whatever the subscriber does.
#[test]
fn nothing_above_a_page_on_stored_records_is_sure() {
    let opens = Shape {
        does: Some("Page.RunModal(Page::\"M Page\");"),
        extra: "page 50123 \"M Page\" { SourceTable = \"M Other\"; layout { area(Content) { repeater(R) { field(K; Rec.K) { } } } } }",
        ..PLAIN
    };
    check_shapes(&[("a page", opens, ["no", "unknown", "unknown", "no"])]);
}

/// Behind its own guard a subscriber goes on with a stored `Rec`, so what it raises with it surely runs a
/// second one that leaves for a temporary record. One that only may have left can go on with a temporary.
#[test]
fn a_subscriber_that_may_have_left_goes_on_with_any_record() {
    for (tail, want) in [
        ("", "yes"),
        ("\n#if X\n; RunTrigger: Boolean\n#endif\n", "unknown"),
    ] {
        let code = format!(
            r#"codeunit 50110 "M C" {{ Access = Internal; procedure Go() var Tmp: Record "M Other" temporary; begin Tmp.Insert(); end; }}
codeunit 50112 "M Told" {{ Access = Internal; procedure R() begin end; }}
codeunit 50113 "M Hears"
{{
    Access = Internal;
    [EventSubscriber(ObjectType::Table, Database::"M Other", 'OnAfterInsertEvent', '', false, false)]
    local procedure Added(var Rec: Record "M Other"{tail}) var L: Record "M Log"; begin if Rec.IsTemporary() then exit; L.Insert(); Rec.Modify(); end;
    [EventSubscriber(ObjectType::Table, Database::"M Other", 'OnAfterModifyEvent', '', false, false)]
    local procedure Changed(var Rec: Record "M Other") var T: Codeunit "M Told"; begin if Rec.IsTemporary() then exit; T.R(); end;
}}
"#
        );
        let got = ask(&code, "M Told::R", PENDING).0;
        assert_eq!(got, want, "{code}");
    }
}

/// A `var` parameter that another `#if` build takes as a copy: a temporary record given to it leaves the
/// answer open, a stored one does not.
#[test]
fn a_parameter_that_some_build_copies_gets_no_sure_temporary_record() {
    const WRITES: &str = "writes-table:M Other";
    let go = "var Tmp: Record \"M Other\" temporary; Kept: Record \"M Other\";";
    // `Fill` takes a copy where `X` is defined; the other list has `var` in both builds.
    let copied = "#if not X\nvar Row: Record \"M Other\"\n#else\nRow: Record \"M Other\"\n#endif";
    let by_var =
        "#if X\nvar Row: Record \"M Other\" temporary\n#else\nvar Row: Record \"M Other\"\n#endif";
    let program = |does: &str, list: &str, guard: &str| {
        format!(
            "procedure Go() {go} begin {does} end; procedure Fill(\n{list}\n) begin {guard} Row.Insert(); Target(); end; local procedure Target() begin end;"
        )
    };
    let guard = "if Row.IsTemporary() then exit;";
    // The copy stands in the version that is read: that build writes it, whatever the call hands over.
    let copied_first =
        "#if not X\nRow: Record \"M Other\"\n#else\nvar Row: Record \"M Other\"\n#endif";
    let mut cases = Vec::new();
    for list in [copied, by_var, copied_first] {
        let handed_over = if list == copied_first {
            "yes"
        } else {
            "unknown"
        };
        for (want, does) in [
            (handed_over, "Fill(Tmp);"),
            ("yes", "Fill(Kept);"),
            ("yes", "Fill(Tmp); Fill(Kept);"),
        ] {
            for guard in ["", guard] {
                cases.push((want, "M C::Go", WRITES, program(does, list, guard)));
            }
            // For `Tmp` alone it is `unknown` without an `#if` too, so that says nothing.
            if want == "yes" {
                cases.push((want, "M C::Target", PENDING, program(does, list, "")));
            }
        }
    }
    // The same without `#if`: the caller's record decides.
    let plain = "var Row: Record \"M Other\"";
    cases.push(("no", "M C::Go", WRITES, program("Fill(Tmp);", plain, "")));
    cases.push((
        "yes",
        "M C::Go",
        WRITES,
        program("Fill(Kept);", plain, guard),
    ));
    // A subscriber gets it from an event of a codeunit and from one of a table.
    let hears = |of: &str, name: &str, event: &str| {
        format!(
            "[EventSubscriber(ObjectType::{of}, {name}, '{event}', '', false, false)] local procedure Hears(\n#if not X\nvar Rec: Record \"M Other\"\n#else\nRec: Record \"M Other\"\n#endif\n) begin Rec.Modify(); end;"
        )
    };
    let raised = hears("Codeunit", "Codeunit::\"M C\"", "OnFill");
    let written = hears("Table", "Database::\"M Other\"", "OnAfterDeleteEvent");
    // The other order of the two versions, and `var` in every build.
    let list = "#if not X\nvar Rec: Record \"M Other\"\n#else\nRec: Record \"M Other\"\n#endif";
    let swapped = "#if not X\nRec: Record \"M Other\"\n#else\nvar Rec: Record \"M Other\"\n#endif";
    assert_eq!(written.matches(list).count(), 1);
    for (record, always) in [("Tmp", "no"), ("Kept", "yes")] {
        for (want, list_of) in [("yes", swapped), (always, "var Rec: Record \"M Other\"")] {
            let sub = written.replace(list, list_of);
            cases.push((want, "M C::Go", WRITES, format!(
                "procedure Go() {go} begin {record}.Delete(); Target(); end; {sub} local procedure Target() begin end;"
            )));
        }
    }
    // An event is opened where it is raised, so a stored record keeps its answer.
    let event = "[IntegrationEvent(false, false)] local procedure OnFill(var Rec: Record \"M Other\") begin end;";
    for (record, want) in [("Tmp", "unknown"), ("Kept", "yes")] {
        cases.push((
            want,
            "M C::Go",
            WRITES,
            format!("procedure Go() {go} begin OnFill({record}); end; {event} {raised}"),
        ));
        cases.push((
            want,
            "M C::Go",
            WRITES,
            format!(
                "procedure Go() {go} begin {record}.Modify(); {record}.Delete(); end; {written}"
            ),
        ));
    }
    // However far below the routine that is asked about the record is handed over: in `depth` procedures.
    let target = "local procedure Target() begin end;";
    for depth in 1..=3 {
        for (record, want) in [("Tmp", "unknown"), ("Kept", "yes")] {
            for (does, more) in [
                (
                    format!("Fill({record});"),
                    format!("procedure Fill(\n{copied}\n) begin Row.Insert(); end;"),
                ),
                (format!("OnFill({record});"), format!("{event} {raised}")),
                (format!("{record}.Delete();"), written.clone()),
            ] {
                // A stored record's own `Delete` is a write too.
                let ups: String = (1..=depth)
                    .map(|n| {
                        let body = if n == depth {
                            does.clone()
                        } else {
                            format!("Up{}();", n + 1)
                        };
                        format!("local procedure Up{n}() {go} begin {body} end; ")
                    })
                    .collect();
                let body =
                    format!("procedure Go() begin Up1(); Target(); end; {ups}{more} {target}");
                cases.push((want, "M C::Go", WRITES, body.clone()));
                cases.push((want, "M C::Target", PENDING, body));
            }
        }
    }
    // A parameter that is only passed on may hold either, so a stored record loses its `yes` too.
    for record in ["Tmp", "Kept"] {
        cases.push(("unknown", "M C::Go", WRITES, format!(
            "procedure Go() {go} begin Pass({record}); Target(); end; local procedure Pass(var P: Record \"M Other\") begin Fill(P); end; procedure Fill(\n{copied}\n) begin Row.Insert(); end; {target}"
        )));
    }
    // An event that hands on a temporary record of its own, whatever it is raised with.
    for record in ["Tmp", "Kept"] {
        cases.push(("unknown", "M C::Go", WRITES, format!(
            "procedure Go() {go} begin OnFill({record}); end; [IntegrationEvent(false, false)] local procedure OnFill(Rec: Record \"M Other\" temporary) begin end; {raised}"
        )));
    }
    // Beside a second way to the same table, over a subscriber that asks the table's own `IsTemporary`:
    // two ways that only may write don't make a sure one. `Aside` hands `Fill` a stored record, away from
    // `Target`.
    for (record, want) in [("Tmp", "unknown"), ("Kept", "yes")] {
        cases.push((want, "M C::Target", PENDING, format!(
            "procedure Aside() {go} begin Fill(Kept); end; procedure Go() begin Up(); Target(); end; local procedure Up() {go} Own: Record \"M Own\"; begin Fill({record}); Own.Insert(); end; procedure Fill(\n{copied}\n) begin Row.Insert(); end; \
             [EventSubscriber(ObjectType::Table, Database::\"M Own\", 'OnAfterInsertEvent', '', false, false)] local procedure Told(var Rec: Record \"M Own\") var O: Record \"M Other\"; begin if Rec.IsTemporary() then exit; O.Insert(); end; {target} }}\n\
             table 50140 \"M Own\" {{ fields {{ field(1; K; Integer) {{ }} }} procedure IsTemporary(): Boolean begin exit(false); end;"
        )));
        // Nor is such a write named as the one that is pending.
        let (_, _, _, body) = cases.last().unwrap();
        let text = ask(&cu(body), "M C::Target", PENDING).1;
        for (table, named) in [("M Own", want == "unknown"), ("M Other", want == "yes")] {
            let line = format!("pending-write: Insert on \"{table}\"");
            assert_eq!(text.contains(&line), named, "{record}, {table}: {text}");
        }
    }
    // What the callee surely does besides is lost for this one call only.
    for (record, want) in [("Tmp", "unknown"), ("Kept", "yes")] {
        for question in ["writes-table:M Log", "may-commit"] {
            cases.push((want, "M C::Go", question, format!(
                "procedure Go() {go} begin Fill({record}); end; procedure Fill(\n{copied}\n) var L: Record \"M Log\"; begin Row.Insert(); L.Insert(); Commit(); end;"
            )));
        }
    }
    let cases: Vec<_> = (cases.iter())
        .map(|(want, routine, question, body)| (*want, *routine, *question, body.as_str()))
        .collect();
    check(&cases, cu);
    // Only the `#if` makes them `unknown`: with `var` in every build each has a firm answer. Four calls, two
    // events and eighteen below `Up1` write a temporary record only.
    let mut firm = vec!["no"; 4 + 2 + 18];
    // `Pass` with `Tmp` and with `Kept`, the event's own temporary record twice, the insert into `M Own`, and
    // what `Fill` does besides.
    firm.extend(["no", "yes", "no", "no", "yes", "yes", "yes"]);
    let same: Vec<_> = (cases.iter().filter(|c| c.0 == "unknown"))
        .map(|(_, routine, question, body)| {
            let same = body.replace(copied, plain).replace(by_var, plain);
            let same = same.replace(list, "var Rec: Record \"M Other\"");
            assert!(!same.contains("#if"), "{same}");
            (*routine, *question, same)
        })
        .collect();
    assert_eq!(same.len(), firm.len());
    let same: Vec<_> = (firm.iter().zip(&same))
        .map(|(want, (routine, question, body))| (*want, *routine, *question, body.as_str()))
        .collect();
    check(&same, cu);
    // The procedure's list and its calls vary together, and it raises the event itself.
    let old = "\n#if X\n; Old: Boolean\n#endif\n";
    let more = format!(
        "procedure Fill(var Row: Record \"M Other\" temporary{old}) begin Row.Insert(); Target(); end;"
    );
    let filled = Shape {
        does: Some("\n#if X\nW.Fill(Tmp, true);\n#else\nW.Fill(Tmp);\n#endif\n"),
        more: &more,
        ..PLAIN
    };
    let more = more.replace(old, "");
    let always = Shape {
        does: Some("W.Fill(Tmp);"),
        more: &more,
        ..PLAIN
    };
    // Only the last question shows the `#if`: the others look at `Fill` with any caller's record, so they are
    // open without it too.
    check_shapes(&[
        ("#if in the list and at the calls", filled, ["unknown"; 4]),
        ("no #if", always, ["unknown", "unknown", "unknown", "no"]),
    ]);
    // An `#if` in the list is enough, also around another parameter, in front of the record (3.1.0: a wrong `yes`).
    let front = "\n#if X\nA: Integer;\n#endif\n";
    let calls = "\n#if X\nW.Fill(1, Tmp);\n#else\nW.Fill(Tmp);\n#endif\n";
    for (front, calls, want) in [(front, calls, "unknown"), ("", "W.Fill(Tmp);", "no")] {
        let more = format!(
            "procedure Fill({front}var Row: Record \"M Other\") var L: Record \"M Log\"; begin if Row.IsTemporary() then exit; L.Insert(); end;"
        );
        let shape = Shape {
            does: Some(calls),
            more: &more,
            ..PLAIN
        };
        let (got, _) = ask(&shape.code(), "M C::Go", "writes-table:M Log");
        assert_eq!(got, want, "{calls}");
    }
    // Nor is the record in front taken for the one that is written.
    for (two, one) in [("Kept, Tmp", "Tmp"), ("Tmp, Kept", "Kept")] {
        let code = cu(&format!(
            "procedure Go() {go} begin\n#if X\nFill({two});\n#else\nFill({one});\n#endif\nend; procedure Fill(\n#if X\nvar Front: Record \"M Other\";\n#endif\nvar Row: Record \"M Other\") begin Row.Insert(); end;"
        ));
        assert_eq!(ask(&code, "M C::Go", WRITES).0, "unknown", "{two}");
    }
    // The whole call is open when any such record is handed over, also one behind the stored one it writes.
    // Both builds have as many parameters, so nothing else makes the call open.
    let buf = "Buf: Record \"M Other\"";
    for (buf, want) in [
        (
            format!("\n#if X\nvar {buf}\n#else\n{buf}\n#endif\n"),
            "unknown",
        ),
        (format!("var {buf}"), "yes"),
    ] {
        let code = cu(&format!(
            "procedure Go() {go} begin Fill(Kept, Tmp); end; procedure Fill(var Row: Record \"M Other\"; {buf}) begin Row.Insert(); end;"
        ));
        assert_eq!(ask(&code, "M C::Go", WRITES).0, want, "{buf}");
    }
    // `Fill` runs in every build, whichever way it takes the record: what it calls is under the trap, and in
    // the session without a user, for certain.
    for list in [copied, plain] {
        let more = format!(
            "procedure Fill(\n{list}\n) var A: Codeunit \"M Told\"; begin Row.Insert(); A.R(); end;"
        );
        let shape = Shape {
            does: Some("W.Fill(Tmp);"),
            more: &more,
            ..PLAIN
        };
        for question in [TRAPS, NO_USER] {
            let (got, _) = ask(&shape.code(), "M Told::R", question);
            assert_eq!(got, "yes", "{list} {question}");
        }
    }
}

/// A subscriber that takes `Rec` without `var` works on a stored copy, whatever record raised the event
/// (measured on BC 28.4, 2026-12-27): it never leaves for a temporary one, so its code surely runs. The
/// same programs with `var` stay open.
#[test]
fn a_subscriber_that_takes_a_copy_never_leaves_for_a_temporary_record() {
    let rows = "var Rows: Record \"M Other\" temporary";
    let cases = |by: &str| {
        let sub = |then: &str| {
            format!(
                "[EventSubscriber(ObjectType::Table, Database::\"M Other\", 'OnAfterModifyEvent', '', false, false)] local procedure Changed({by}Rec: Record \"M Other\"; {by}xRec: Record \"M Other\"; RunTrigger: Boolean) var A: Codeunit \"M Asked\"; L: Record \"M Log\"; begin if Rec.IsTemporary() then exit; {then} end;"
            )
        };
        let asks = sub("A.R();");
        [
            // The write above the event, and the subscriber's own.
            (
                "M Asked::R",
                PENDING,
                format!(
                    "procedure Fill({rows}) var L: Record \"M Log\"; begin L.Insert(); Rows.Modify(); end; {asks}"
                ),
            ),
            (
                "M C::Target",
                PENDING,
                format!(
                    "procedure Fill({rows}) begin Rows.Modify(); Target(); end; local procedure Target() begin end; {}",
                    sub("L.Insert();")
                ),
            ),
            (
                "M Asked::R",
                TRAPS,
                format!(
                    "procedure Go({rows}) begin if TryIt(Rows) then; end; [TryFunction] procedure TryIt({rows}) begin Rows.Modify(); end; {asks}"
                ),
            ),
            (
                "M Asked::R",
                NO_USER,
                format!(
                    "procedure Go() var S: Integer; begin StartSession(S, Codeunit::\"M Job\"); end; {asks} }} codeunit 50111 \"M Job\" {{ trigger OnRun() begin H.It(Rows); end; var H: Codeunit \"M H\"; Rows: Record \"M Other\" temporary; }} codeunit 50112 \"M H\" {{ Access = Internal; procedure It({rows}) begin Rows.Modify(); end;"
                ),
            ),
            // Its copy raises the next event, whose subscriber leaves for a temporary record.
            (
                "M Asked::R",
                TRAPS,
                format!(
                    "procedure Go(var P: Record \"M Row\" temporary) begin if TryIt(P) then; end; [TryFunction] procedure TryIt(var P: Record \"M Row\" temporary) begin P.Insert(); end; [EventSubscriber(ObjectType::Table, Database::\"M Row\", 'OnAfterInsertEvent', '', false, false)] local procedure Chain({by}Rec: Record \"M Row\"; RunTrigger: Boolean) begin if Rec.IsTemporary() then exit; Rec.Modify(); end;"
                ),
            ),
        ]
    };
    let (copy, by_var) = (cases(""), cases("var "));
    let expect = |answer, (r, q, body)| (answer, r, q, String::as_str(body));
    let copy = (copy.iter()).map(|(r, q, body)| expect("yes", (*r, *q, body)));
    let by_var = (by_var.iter()).map(|(r, q, body)| expect("unknown", (*r, *q, body)));
    check(&copy.chain(by_var).collect::<Vec<_>>(), cu);
}

/// ENG-1281: a subscriber of an event that code declares leaves first thing for a temporary record. Its
/// write is sure only where a stored one is handed over: beside the target in the same event, before the
/// call, or above the target.
///
/// Discrimination, each alone: `!may_leave` out of `eval_pending` makes the `beside` rows `yes`;
/// `leaves_for_handed` out of `may_leave_first` the `before` and `above` rows; `of` for `only_physical`
/// there the row of two raises before the call.
#[test]
fn a_subscriber_that_leaves_for_the_record_its_event_hands_it_is_no_sure_write() {
    let guard = "if Rec.IsTemporary() then exit;";
    let write = "L.Insert();";
    // `t`: how the event and its raiser declare the record.
    let program = |t: &str, go: &str, one: &str, two: &str| {
        let sub = |name: &str, body: &str| {
            format!(
                "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"M C\", 'Sent', '', false, false)] local procedure {name}(var Rec: Record \"M Row\"; RunTrigger: Boolean) var L: Record \"M Log\"; begin {body} end;"
            )
        };
        format!(
            "[InternalEvent(false)] local procedure Sent(var Rec: Record \"M Row\"; RunTrigger: Boolean) begin end; local procedure Target() begin end; procedure Go() var Rows: Record \"M Row\" {t}; L: Record \"M Log\"; begin {go} end; {} {}",
            sub("One", one),
            sub("Two", two)
        )
    };
    let temp = "temporary";
    let leaves = format!("{guard} {write}");
    let late = format!("{write} {guard} {write}");
    let asks_trigger = format!("if not RunTrigger then exit; {write}");
    let (raise, before) = ("Sent(Rows, true);", "Sent(Rows, true); Target();");
    let above = "L.Insert(); Sent(Rows, true);";
    let target = format!("{guard} Target();");
    let cases = [
        // Beside the target.
        ("unknown", program(temp, raise, "Target();", &leaves)),
        ("unknown", program("", raise, "Target();", &asks_trigger)),
        ("yes", program("", raise, "Target();", &leaves)),
        ("yes", program(temp, raise, "Target();", write)),
        ("yes", program(temp, raise, "Target();", &late)),
        // Before the call.
        ("unknown", program(temp, before, "", &leaves)),
        ("yes", program("", before, "", &leaves)),
        ("yes", program(temp, before, "", write)),
        ("yes", program(temp, before, write, &leaves)),
        // Another raise with a stored record says nothing of this one; beside the target it is a way.
        (
            "unknown",
            program(temp, before, "", &leaves)
                + " procedure Also() var Kept: Record \"M Row\"; begin Sent(Kept, true); end;",
        ),
        (
            "yes",
            program(temp, raise, "Target();", &leaves)
                + " procedure Also() var Kept: Record \"M Row\"; begin Sent(Kept, true); end;",
        ),
        // Above the target, which stands behind the guard.
        ("unknown", program(temp, above, &target, "")),
        ("yes", program("", above, &target, "")),
        ("yes", program(temp, above, "Target();", "")),
    ];
    let cases = (cases.iter()).map(|(a, body)| (*a, "M C::Target", PENDING, body.as_str()));
    check(&cases.collect::<Vec<_>>(), cu);
}

/// ENG-1281: what the answer gives as the reason that the write beside the target may not happen.
/// Discrimination: with `sure` for `!sure` where the reason is picked, the first text is gone.
#[test]
fn the_reason_names_why_the_subscriber_beside_may_not_write() {
    let program = |event: &str, t: &str| {
        let sub = |name: &str, body: &str| {
            format!(
                "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"M C\", 'Sent', '', false, false)] local procedure {name}(var Rec: Record \"M Row\") var L: Record \"M Log\"; begin {body} end;"
            )
        };
        cu(&format!(
            "{event} local procedure Sent(var Rec: Record \"M Row\") begin end; local procedure Target() begin end; procedure Go() var Rows: Record \"M Row\" {t}; begin Sent(Rows); end; {} {}",
            sub("One", "Target();"),
            sub("Two", "if Rec.IsTemporary() then exit; L.Insert();")
        ))
    };
    let isolated = "[IntegrationEvent(false, false, true)]";
    for (event, t, part) in [
        (
            "[InternalEvent(false)]",
            "temporary",
            "may write Table \"M Log\", unless it leaves at its start",
        ),
        (
            isolated,
            "",
            "may write Table \"M Log\", unless it runs in a transaction of its own",
        ),
    ] {
        let (answer, text) = ask(&program(event, t), "M C::Target", PENDING);
        assert_eq!(answer, "unknown", "{text}");
        assert!(text.contains(part), "{part}\n{text}");
    }
}

/// ENG-1281: a record of a `TableType = Temporary` table is temporary though no variable says so.
/// Discrimination: `takes_stored` always `true` makes both `unknown` rows `yes`.
#[test]
fn a_subscriber_that_leaves_for_a_record_of_a_temporary_table_is_no_sure_write() {
    let program = |kind: &str, check: &str, one: &str, go: &str| {
        let sub = |name: &str, body: &str| {
            format!(
                "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"M C\", 'Sent', '', false, false)] local procedure {name}(var Rec: Record \"M Tray\") var L: Record \"M Log\"; begin {body} end;"
            )
        };
        cu(&format!(
            "[InternalEvent(false)] local procedure Sent(var Rec: Record \"M Tray\") begin end; local procedure Target() begin end; procedure Go() var Rows: Record \"M Tray\"; begin Sent(Rows); {go} end; {} {}",
            sub("One", one),
            sub("Two", &format!("{check} L.Insert();"))
        )) + &format!("table 50120 \"M Tray\" {{ {kind} fields {{ field(1; K; Integer) {{ }} }} }}")
    };
    let (kind, leaves) = ("TableType = Temporary;", "if Rec.IsTemporary() then exit;");
    let mut cases = Vec::new();
    for (one, go) in [("Target();", ""), ("", "Target();")] {
        cases.push(("unknown", program(kind, leaves, one, go)));
        cases.push(("yes", program("", leaves, one, go)));
        cases.push(("yes", program(kind, "", one, go)));
    }
    let cases = (cases.iter()).map(|(a, code)| (*a, "M C::Target", PENDING, code.as_str()));
    check(&cases.collect::<Vec<_>>(), str::to_string);
}

/// ENG-1281: the other two questions read the same step: what catches an error, or runs without a user,
/// above a subscriber that may leave is no sure one for what stands behind its check.
/// Discrimination: `may_always_exit` for `may_leave_first` in `only_may_run` makes both `unknown` rows
/// `yes`.
#[test]
fn a_target_behind_a_check_may_not_run_for_the_other_questions_either() {
    let program = |t: &str| {
        format!(
            "[InternalEvent(false)] local procedure Sent(var Rec: Record \"M Row\") begin end; local procedure Target() begin end; [TryFunction] local procedure TryIt() var Rows: Record \"M Row\" {t}; begin Sent(Rows); end; procedure Go() var S: Integer; begin if TryIt() then; StartSession(S, Codeunit::\"M Job\"); end; internal procedure Night() var Rows: Record \"M Row\" {t}; begin Sent(Rows); end; [EventSubscriber(ObjectType::Codeunit, Codeunit::\"M C\", 'Sent', '', false, false)] local procedure One(var Rec: Record \"M Row\") begin if Rec.IsTemporary() then exit; Target(); end; }} codeunit 50111 \"M Job\" {{ trigger OnRun() var C: Codeunit \"M C\"; begin C.Night(); end;"
        )
    };
    let (temp, stored) = (program("temporary"), program(""));
    let cases = [TRAPS, NO_USER].map(|q| {
        [("unknown", temp.as_str()), ("yes", stored.as_str())]
            .map(|(a, body)| (a, "M C::Target", q, body))
    });
    check(&cases.concat(), cu);
}

/// ENG-1281 and ENG-1262 on one subscriber: its write is sure only when nothing has to bind its codeunit
/// AND it surely doesn't leave for the record. Beside the target in the same event, and before the call.
/// Discrimination, each alone: `!may_leave` out of `eval_pending` makes the fourth case beside the target
/// `yes`, `!bound_by_hand` there the second.
#[test]
fn a_subscriber_bound_by_hand_that_may_leave_needs_both_settled() {
    let guard = "if Rec.IsTemporary() then exit;";
    let sub = |name: &str, body: &str| {
        format!(
            "[EventSubscriber(ObjectType::Codeunit, Codeunit::\"M C\", 'Sent', '', false, false)] local procedure {name}(var Rec: Record \"M Row\") var L: Record \"M Log\"; begin {body} end;"
        )
    };
    // `how`: whether the writer's codeunit is bound by hand.
    let program = |t: &str, how: &str, one: &str, go: &str| {
        cu(&format!(
            "[InternalEvent(false)] local procedure Sent(var Rec: Record \"M Row\") begin end; local procedure Target() begin end; procedure Go() var Rows: Record \"M Row\" {t}; begin Sent(Rows); {go} end; {}",
            sub("One", one)
        )) + &format!(
            "codeunit 50111 \"M Hand\" {{ Access = Internal; {how} {} }}",
            sub("Two", &format!("{guard} L.Insert();"))
        )
    };
    let (temp, manual) = ("temporary", "EventSubscriberInstance = Manual;");
    let both = |t: &str, how: &str| {
        [("Target();", ""), ("", "Target();")].map(|(one, go)| program(t, how, one, go))
    };
    let cases = [
        ("yes", both("", "")),
        ("unknown", both("", manual)),
        ("unknown", both(temp, manual)),
        ("unknown", both(temp, "")),
    ];
    let cases = cases.map(|(a, two)| two.map(|code| (a, code)));
    let cases = cases.concat();
    let cases = (cases.iter()).map(|(a, code)| (*a, "M C::Target", PENDING, code.as_str()));
    check(&cases.collect::<Vec<_>>(), str::to_string);
}

/// ENG-1281: only `Page.Run` and `Page.RunModal` are judged as a run of a page. Stated by hand: today no
/// program has another call that leads into a page with an argument and surely runs what stands there.
/// Discrimination: with `PCallee::Member { .. } => true` the calls on `P` and `CurrPage` count.
#[test]
fn only_a_run_of_the_page_itself_is_judged() {
    let call = |receiver: &str, method: &str, args: usize| {
        let mut c = object_run_call_site("c", "Page", None);
        c.callee = PCallee::Member {
            receiver: receiver.to_string(),
            method: method.to_string(),
        };
        c.argument_texts = vec!["X".to_string(); args];
        c
    };
    let judged = |c: &PCallSite| runs_page_on_stored(c, |_| true);
    assert!(judged(&call("Page", "RunModal", 1)));
    assert!(!judged(&call("Page", "RunModal", 0)));
    assert!(!judged(&call("P", "SetRecord", 1)));
    assert!(!judged(&call("CurrPage", "Update", 1)));
}

/// ENG-1281: the same for a page's event, whose subscriber asks the table's own `IsTemporary`: what that
/// says is not read.
/// Discrimination: without `may_leave_first` in `caller_facts` the first row is `yes`.
#[test]
fn a_page_events_subscriber_that_may_leave_is_no_sure_write() {
    let program = |own: &str, body: &str| {
        cu(&format!(
            "procedure Go() begin Page.RunModal(Page::\"M Page\"); Target(); end; local procedure Target() begin end; [EventSubscriber(ObjectType::Page, Page::\"M Page\", 'OnOpenPageEvent', '', false, false)] local procedure OnOpen(var Rec: Record \"M Shelf\") var L: Record \"M Log\"; begin {body} end;"
        )) + &format!(
            "table 50120 \"M Shelf\" {{ fields {{ field(1; K; Integer) {{ }} }} {own} }} page 50123 \"M Page\" {{ SourceTable = \"M Shelf\"; layout {{ area(Content) {{ repeater(R) {{ field(K; Rec.K) {{ }} }} }} }} }}"
        )
    };
    let own = "procedure IsTemporary(): Boolean begin exit(true); end;";
    let leaves = "if Rec.IsTemporary() then exit; L.Insert();";
    let plain = "procedure Go() begin Page.RunModal(Page::\"M Page\");";
    let with = |t: &str| {
        format!(
            "procedure Go() var Rows: Record \"M Shelf\" {t}; begin Page.RunModal(Page::\"M Page\", Rows);"
        )
    };
    let below = |go: &str| {
        let open = go.replace("procedure Go()", "local procedure Open()");
        format!("{open} end; procedure Go() begin Open();")
    };
    // `Go` opens the page with a record declared `t`; another caller hands `Open` a stored one.
    let handed = |t: &str| {
        format!(
            "local procedure Open(var Rows: Record \"M Shelf\") begin Page.RunModal(Page::\"M Page\", Rows); end; procedure Also() var Kept: Record \"M Shelf\"; begin Open(Kept); end; procedure Go() var Mine: Record \"M Shelf\" {t}; begin Open(Mine);"
        )
    };
    let fields = "\"M Shelf\" { fields";
    let kind = "\"M Shelf\" { TableType = Temporary; fields";
    let manual = "Internal; EventSubscriberInstance = Manual;";
    let on = |body: &str, from: &str, to: &str| {
        let code = program("", body);
        assert_eq!(code.matches(from).count(), 1, "{from}");
        code.replace(from, to)
    };
    let cases = [
        ("unknown", program(own, leaves)),
        ("yes", program(own, "L.Insert();")),
        ("yes", program("", leaves)),
        // The page's own record: a temporary source table, or a temporary record handed to it.
        (
            "unknown",
            on(
                leaves,
                "SourceTable",
                "SourceTableTemporary = true; SourceTable",
            ),
        ),
        (
            "yes",
            on(
                "L.Insert();",
                "SourceTable",
                "SourceTableTemporary = true; SourceTable",
            ),
        ),
        ("unknown", on(leaves, plain, &with("temporary"))),
        ("yes", on(leaves, plain, &with(""))),
        ("yes", on("L.Insert();", plain, &with("temporary"))),
        // Opened by a procedure below.
        ("unknown", on(leaves, plain, &below(&with("temporary")))),
        ("yes", on(leaves, plain, &below(&with("")))),
        // Opened by a procedure that two callers hand a record.
        ("unknown", on(leaves, plain, &handed("temporary"))),
        ("yes", on(leaves, plain, &handed(""))),
        ("yes", on("L.Insert();", plain, &handed("temporary"))),
        // The table itself is a temporary one; the page is run without and with a record.
        ("unknown", on(leaves, fields, kind)),
        ("yes", on("L.Insert();", fields, kind)),
        (
            "unknown",
            on(leaves, fields, kind).replace(plain, &with("")),
        ),
        // ENG-1262: bound by hand, on a page's event.
        ("unknown", on("L.Insert();", "Internal;", manual)),
        ("unknown", on(leaves, "Internal;", manual)),
    ];
    // Ways to open the page that nobody has judged: a page variable, alone and given a record; another
    // page's action or part; a lookup page; a page chosen at run time; a run elsewhere on a temporary
    // record. Each is `yes` for a subscriber that asks nothing.
    let variable = |calls: &str| {
        format!(
            "procedure Go() var Rows: Record \"M Shelf\"; P: Page \"M Page\"; begin {calls} P.RunModal();"
        )
    };
    let table = "table 50121 \"M Bin\" { fields { field(1; K; Integer) { } } }";
    let host = |inner: &str| {
        format!(
            "{table} page 50124 \"M Host\" {{ PageType = Card; SourceTable = \"M Bin\"; {inner} }} page 50123"
        )
    };
    let other = |code: &str| format!("codeunit 50125 \"M Other\" {{ {code} }} page 50123");
    let openings = [
        (plain, variable("")),
        (plain, variable("P.SetTableView(Rows);")),
        (plain, variable("P.SetRecord(Rows);")),
        (
            "page 50123",
            host("actions { area(Processing) { action(Show) { RunObject = page \"M Page\"; } } }"),
        ),
        (
            "page 50123",
            host("layout { area(Content) { part(Lines; \"M Page\") { } } }"),
        ),
        (
            "page 50123",
            "table 50121 \"M Bin\" { LookupPageId = \"M Page\"; fields { field(1; K; Integer) { } } } page 50124 \"M Host\" { SourceTable = \"M Bin\"; layout { area(Content) { field(K; Rec.K) { } } } } page 50123".to_string(),
        ),
        (
            "page 50123",
            other("procedure Open(Which: Integer) begin Page.Run(Which); end;"),
        ),
        (
            "page 50123",
            other(
                "procedure Open() var Rows: Record \"M Shelf\" temporary; begin Page.Run(Page::\"M Page\", Rows); end;",
            ),
        ),
        // The implicit `Rec` of a codeunit and of a page: whoever runs that one decides.
        (
            "page 50123",
            other(
                "TableNo = \"M Shelf\"; trigger OnRun() begin Page.RunModal(Page::\"M Page\", Rec); end;",
            ),
        ),
        (
            "page 50123",
            "page 50124 \"M Host\" { SourceTable = \"M Shelf\"; trigger OnOpenPage() begin Page.RunModal(Page::\"M Page\", Rec); end; } page 50123"
                .to_string(),
        ),
    ];
    let unjudged = openings.iter().flat_map(|(from, to)| {
        [
            ("unknown", on(leaves, from, to)),
            ("yes", on("L.Insert();", from, to)),
        ]
    });
    // The page is in no loaded app, only an extension of it: nobody knows its source table.
    let page = program("", leaves);
    let unknown_page = page[..page.find("page 50123").expect("the page")]
        .replace("M Page", "Gone Page")
        + "pageextension 50124 \"M More\" extends \"Gone Page\" { }";
    // A second run that is judged takes nothing away.
    let judged = other("procedure Open() begin Page.Run(Page::\"M Page\"); end;");
    // A run elsewhere by a table event's subscriber, on its own `Rec`: a stored one once it has left for
    // a temporary one.
    let by_subscriber = |check: &str| {
        other(&format!(
            "[EventSubscriber(ObjectType::Table, Database::\"M Shelf\", 'OnAfterInsertEvent', '', false, false)] local procedure Show(var Rec: Record \"M Shelf\"; RunTrigger: Boolean) begin {check} Page.RunModal(Page::\"M Page\", Rec); end;"
        ))
    };
    let guarded = by_subscriber("if Rec.IsTemporary() then exit;");
    let cases: Vec<_> = (cases.into_iter())
        .chain(unjudged)
        .chain([("unknown", unknown_page)])
        .chain([
            ("yes", on(leaves, "page 50123", &guarded)),
            ("unknown", on(leaves, "page 50123", &by_subscriber(""))),
        ])
        .chain([("yes", on(leaves, "page 50123", &judged))])
        .collect();
    let cases = (cases.iter()).map(|(a, code)| (*a, "M C::Target", PENDING, code.as_str()));
    check(&cases.collect::<Vec<_>>(), str::to_string);
}

/// ENG-1307: the same page run on a `Rec` that is the opener's own in one build only. A stored one is enough: that
/// build leaves a write open. One that is temporary there, or the record of an extension whose base depends on the
/// build, proves nothing. So `opens_on_stored` needs no `record_varies`: only a surely stored record gives its `yes`.
/// The extension's `Rec` gets none because its state is `unknown`, also without the refusal of the page's own `Rec`.
#[test]
fn a_page_run_on_a_rec_that_varies_is_sure_only_where_a_build_hands_a_stored_one() {
    let program = |opener: &str, declared: &str, record: &str, body: &str| {
        cu(&format!(
            "[EventSubscriber(ObjectType::Page, Page::\"M Page\", 'OnOpenPageEvent', '', false, false)] local procedure OnOpen(var Rec: Record \"M Shelf\") var L: Record \"M Log\"; begin {body} end; procedure Target() begin end;"
        )) + &format!(
            "table 50120 \"M Shelf\" {{ fields {{ field(1; K; Integer) {{ }} }} }} page 50123 \"M Page\" {{ SourceTable = \"M Shelf\"; }}\n{opener} procedure Show() var A: Codeunit \"M C\";{declared} begin Page.RunModal(Page::\"M Page\", {record}); A.Target(); end; }}"
        )
    };
    let leaves = "if Rec.IsTemporary() then exit; L.Insert();";
    let host = "page 50124 \"M Host\" { SourceTable = \"M Shelf\"; SourceTableTemporary = true;";
    let extension = "page 50124 \"M Host\" { SourceTable = \"M Shelf\"; } page 50125 \"M Side\" { SourceTable = \"M Shelf\"; }\n#if OLD\npageextension 50126 \"M More\" extends \"M Host\"\n#else\npageextension 50126 \"M More\" extends \"M Side\"\n#endif\n{";
    let one = |ty: &str| format!("\n#if OLD\n    Rec: Record \"M Shelf\"{ty};\n#endif\n");
    let cases = [
        (
            "yes",
            program(host, "Kept: Record \"M Shelf\";", "Kept", leaves),
        ),
        (
            "unknown",
            program(host, "Kept: Record \"M Shelf\" temporary;", "Kept", leaves),
        ),
        ("yes", program(host, &one(""), "Rec", leaves)),
        ("unknown", program(host, &one(" temporary"), "Rec", leaves)),
        (
            "yes",
            program(host, &one(" temporary"), "Rec", "L.Insert();"),
        ),
        ("unknown", program(extension, "", "Rec", leaves)),
    ];
    let cases = (cases.iter()).map(|(a, code)| (*a, "M C::Target", PENDING, code.as_str()));
    check(&cases.collect::<Vec<_>>(), str::to_string);
}
