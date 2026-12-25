//! Fixtures for the callers' context questions (agent-tasks design §6.8).
//! Each workspace is written as AL source and answered through `alsem
//! prove`'s own job (the driver builds the cross-app program, its sited graph
//! and the model), so a test pins the USE, not a helper.

/// A one-app workspace (no dependency) with `files` under `src/`.
fn ws(files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(
        tmp.path().join("app.json"),
        r#"{"id":"0a5e0000-0000-0000-0000-00000000a001","name":"CallersWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{"from":50100,"to":50199}]}"#,
    )
    .unwrap();
    for (name, text) in files {
        std::fs::write(tmp.path().join("src").join(name), text).unwrap();
    }
    tmp
}

/// `alsem prove <ws> <routine> <question> --format json`, parsed.
fn prove_json(
    ws: &std::path::Path,
    routine: &str,
    question: &str,
    no_deps: bool,
) -> serde_json::Value {
    let (json, _) = prove_both(ws, routine, question, no_deps);
    json
}

fn prove_both(
    ws: &std::path::Path,
    routine: &str,
    question: &str,
    no_deps: bool,
) -> (serde_json::Value, String) {
    prove_mode(ws, routine, question, no_deps, false)
}

/// [`prove_both`] in cross-app mode (`single_app` false, the default) or
/// with `--single-app`.
fn prove_mode(
    ws: &std::path::Path,
    routine: &str,
    question: &str,
    no_deps: bool,
    single_app: bool,
) -> (serde_json::Value, String) {
    // The binary's read for prove (`FINGERPRINT_ROWS`).
    let needs = crate::program::inputs::WorkspaceNeeds {
        build_only: false,
        fingerprint_rows: true,
    };
    let inputs = crate::program::inputs::WorkspaceInputs::read(ws, &needs);
    let job = crate::engine::l5::prove::ProveJob {
        detectors: crate::engine::l5::detectors::default_detectors(),
        inputs: &inputs,
        routine_selector: routine,
        question_text: question,
        alsem_ver: "test",
        deterministic: true,
        single_app,
        closed_world: false,
        assume_no_dependents: no_deps,
        human: false,
        detail: true,
        out: None,
        slice: None,
        surface: Default::default(),
    };
    let r = crate::engine::batch::run_doc(&job)
        .one::<Result<crate::engine::l5::prove::ProveRunResult, String>>()
        .unwrap()
        .unwrap_or_else(|e| panic!("prove failed: {e}"));
    assert_eq!(r.exit_code, 0, "answered: {}", r.human_text);
    (serde_json::from_str(&r.json_text).unwrap(), r.human_text)
}

fn answer(v: &serde_json::Value) -> &str {
    v["payload"]["result"]["answer"].as_str().unwrap()
}

fn kinds(v: &serde_json::Value) -> Vec<String> {
    v["payload"]["result"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap().to_string())
        .collect()
}

fn blocked(v: &serde_json::Value) -> Vec<String> {
    v["payload"]["result"]["blockedByCounts"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn evidence_lines(v: &serde_json::Value) -> Vec<u64> {
    v["payload"]["result"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["evidence"]["line"].as_u64())
        .collect()
}

const TABLE: &str = r#"table 50100 "Pw Rec"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
}
"#;

const TARGET: &str = r#"codeunit 50101 "Pw Target"
{
    procedure R()
    begin
    end;
}
"#;

/// A-1, A-1b, A-1c, A-2, A-3, A-3b: one caller per rule, each a local
/// procedure of an internal codeunit, so nothing outside blocks a `no`.
const CALLERS: &str = r#"codeunit 50102 "Pw Callers"
{
    Access = Internal;

    local procedure WriteThenCall()
    var
        Rec: Record "Pw Rec";
        Target: Codeunit "Pw Target";
    begin
        Rec.Modify();
        Target.R();
    end;

    local procedure CallThenWrite()
    var
        Rec: Record "Pw Rec";
        Target: Codeunit "Pw Target";
    begin
        Target.R();
        Rec.Modify();
    end;
}
"#;

#[test]
fn pending_write_before_the_call_is_a_witness_after_is_not() {
    // A-1: the write before the call is the evidence (line 10); the caller
    // that writes after the call gives none.
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", TARGET),
        ("Callers.al", CALLERS),
    ]);
    let v = prove_json(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    assert_eq!(answer(&v), "yes", "{v:#}");
    let ev = &v["payload"]["result"]["evidence"];
    let writes: Vec<&serde_json::Value> = ev
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "pending-write")
        .collect();
    assert_eq!(writes.len(), 1, "only WriteThenCall pends: {ev:#}");
    assert_eq!(writes[0]["evidence"]["line"], 10, "{ev:#}");
    assert!(
        writes[0]["path"][0]["display"]
            .as_str()
            .unwrap()
            .ends_with("WriteThenCall"),
        "{ev:#}"
    );
}

/// An internal codeunit `name` (id `id`) holding `body` (procedures and
/// globals), so its local procedures have no external caller.
fn cu(id: u32, name: &str, body: &str) -> String {
    format!("codeunit {id} \"{name}\"\n{{\n    Access = Internal;\n{body}\n}}\n")
}

/// One local procedure `P` with a `Rec` and a `Target` variable.
fn caller(id: u32, name: &str, attrs: &str, stmts: &str) -> String {
    cu(
        id,
        name,
        &format!(
            "    {attrs}\n    local procedure P()\n    var\n        Rec: Record \"Pw Rec\";\n        \
             Target: Codeunit \"Pw Target\";\n    begin\n{stmts}\n    end;\n"
        ),
    )
}

fn pending(files: &[(&str, &str)]) -> serde_json::Value {
    let mut all = vec![("Rec.al", TABLE), ("Target.al", TARGET)];
    all.extend_from_slice(files);
    let w = ws(&all);
    prove_json(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    )
}

/// ENG-1026: `Fill` writes the record the event hands it, and `Go`, a subscriber of the same event,
/// calls R. That write is sure only when the event is raised with a stored record; one of `Fill`'s
/// own always is, and is the one named.
#[test]
fn a_sibling_that_writes_the_events_record_is_sure_only_of_a_stored_one() {
    const TWO: &str = "table 50102 \"Pw Two\"\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n}\n";
    let temporary = "    procedure Raise()\n    var\n        Buf: Record \"Pw Rec\" temporary;\n";
    let stored = "    procedure Raise()\n    var\n        Buf: Record \"Pw Rec\";\n";
    // Nobody is seen to call it.
    let not_known = "    procedure Raise(var Buf: Record \"Pw Rec\")\n";
    let (handed, both) = ("Buf.Insert();", "Buf.Insert(); Own.Insert();");
    for (raise, body, want, named) in [
        (temporary, handed, "unknown", ""),
        (not_known, handed, "unknown", ""),
        (stored, handed, "yes", "Pw Rec"),
        (temporary, both, "yes", "Pw Two"),
    ] {
        for keyword in [" temporary", ""] {
            let on = "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"C1\", 'OnFill', '', \
                      false, false)]\n    local procedure";
            let c = cu(
                50110,
                "C1",
                &format!(
                    "{raise}    begin\n        OnFill(Buf);\n    end;\n\n    \
                     [IntegrationEvent(false, false)]\n    internal procedure OnFill(var Buf: \
                     Record \"Pw Rec\"{keyword})\n    begin\n    end;\n\n{on} Fill(var \"BUF\": Record \
                     \"Pw Rec\"{keyword})\n    var\n        Own: Record \"Pw Two\";\n    begin\n        \
                     {body}\n    end;\n\n{on} Go()\n    var\n        T: Codeunit \"Pw Target\";\n    \
                     begin\n        T.R();\n    end;\n"
                ),
            );
            let v = pending(&[("Two.al", TWO), ("C.al", &c)]);
            let case = format!("{raise}{body}{keyword}: {v:#}");
            assert_eq!(answer(&v), want, "{case}");
            if want == "yes" {
                let evidence = v["payload"]["result"]["evidence"].to_string();
                assert!(evidence.contains(named), "{case}");
            } else {
                assert_eq!(blocked(&v), ["effects-incomplete"], "{case}");
                let why = v["payload"]["result"].to_string();
                let says = "may write Table \\\"Pw Rec\\\", unless its record is temporary";
                assert!(why.contains(says), "{case}");
            }
        }
    }
}

/// ENG-1026: `Fill` is handed two records of one table and writes only one, `B`: whether the event is
/// raised with a stored one is asked of that one.
#[test]
fn a_stored_record_the_sibling_only_gets_proves_no_write() {
    let on = "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"C1\", 'OnFill', '', false, \
              false)]\n    local procedure";
    let two = "(var A: Record \"Pw Rec\"; var B: Record \"Pw Rec\")";
    for (a, b, want) in [("", " temporary", "unknown"), (" temporary", "", "yes")] {
        let c = cu(
            50110,
            "C1",
            &format!(
                "    procedure Raise()\n    var\n        A: Record \"Pw Rec\"{a};\n        B: Record \
                 \"Pw Rec\"{b};\n    begin\n        OnFill(A, B);\n    end;\n\n    \
                 [IntegrationEvent(false, false)]\n    internal procedure OnFill{two}\n    begin\n    \
                 end;\n\n{on} Fill{two}\n    begin\n        if A.FindFirst() then;\n        \
                 B.Insert();\n    end;\n\n{on} Go()\n    var\n        T: Codeunit \"Pw Target\";\n    \
                 begin\n        T.R();\n    end;\n"
            ),
        );
        let v = pending(&[("C.al", &c)]);
        assert_eq!(answer(&v), want, "A{a}, B{b}: {v:#}");
    }
}

#[test]
fn a_caller_that_writes_only_after_the_call_answers_no() {
    // A-1 (no side): the whole cone is seen (no_deps), nothing pends.
    let c = caller(
        50110,
        "C1",
        "",
        "        Target.R();\n        Rec.Modify();",
    );
    let v = pending(&[("C.al", &c)]);
    assert_eq!(answer(&v), "no", "{v:#}");
}

#[test]
fn a_loop_counts_a_write_after_the_call_in_an_earlier_iteration() {
    // A-1b.
    let c = caller(
        50110,
        "C1",
        "",
        "        repeat\n            Target.R();\n            Rec.Modify();\n        until Rec.Next() = 0;",
    );
    let v = pending(&[("C.al", &c)]);
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert_eq!(kinds(&v), ["pending-write"], "{v:#}");
}

#[test]
fn a_commit_between_the_write_and_the_call_clears_it() {
    // A-1c: Modify; Commit; R -> nothing pending from this caller.
    let c = caller(
        50110,
        "C1",
        "",
        "        Rec.Modify();\n        Commit();\n        Target.R();",
    );
    let v = pending(&[("C.al", &c)]);
    assert_eq!(answer(&v), "no", "{v:#}");
    assert_eq!(v["payload"]["result"]["stopped"]["commit"], 1, "{v:#}");
}

#[test]
fn a_tryfunction_caller_blocks_no_on_its_own_row() {
    // A-1d: the tree walk would say nothing pends (the write is after); the
    // owner's rule says a TryFunction caller is not modelled.
    let c = cu(
        50110,
        "C1",
        "    [TryFunction]\n    local procedure P()\n    var\n        Rec: Record \"Pw Rec\";\n        \
         Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n        Rec.Modify();\n    \
         end;\n",
    );
    let (v, human) = prove_both(
        ws(&[("Rec.al", TABLE), ("Target.al", TARGET), ("C.al", &c)]).path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert_eq!(blocked(&v), ["tryfunction-caller"], "{v:#}");
    assert!(human.contains("TryFunction callers: 1"), "{human}");
}

#[test]
fn a_callee_before_the_call_that_writes_counts_one_after_does_not() {
    // A-2: `W(); R();` pends through W's cone; `R(); W();` does not.
    let w = cu(
        50111,
        "Pw Writer",
        "    procedure W()\n    var\n        Rec: Record \"Pw Rec\";\n    begin\n        Rec.Modify();\n    end;\n",
    );
    let before = caller(50110, "C1", "", "        Writer.W();\n        Target.R();").replace(
        "Target: Codeunit \"Pw Target\";",
        "Target: Codeunit \"Pw Target\";\n        Writer: Codeunit \"Pw Writer\";",
    );
    let v = pending(&[("W.al", &w), ("C.al", &before)]);
    assert_eq!(answer(&v), "yes", "{v:#}");
    let ev = &v["payload"]["result"]["evidence"][0];
    assert_eq!(ev["evidence"]["line"], 11, "the call to W: {v:#}");
    let after = before.replace(
        "        Writer.W();\n        Target.R();",
        "        Target.R();\n        Writer.W();",
    );
    let v = pending(&[("W.al", &w), ("C.al", &after)]);
    assert_eq!(answer(&v), "no", "{v:#}");
}

/// r3 H4 (c06): a pending write two calls deep names its own site (in the
/// callee's callee), the call it is inside with that call's location, and
/// the call to R with its own. Hand-stated: `C1.P` calls `Writer.W` (line
/// 11) then `R` (line 12); `W` only calls `Deep.D`, whose `Rec.Modify()` is
/// on line 8 of `D.al`.
///
/// DISCRIMINATION (2026-11-08): searching the callee alone (`deep_write_site`
/// not following the resolved calls: no `queue.push_back(to)`) fails the
/// first assert: the words name no write site; restored, passes.
#[test]
fn a_pending_write_inside_a_call_names_its_site_and_both_calls() {
    let d = cu(
        50112,
        "Pw Deep",
        "    procedure D()\n    var\n        Rec: Record \"Pw Rec\";\n    begin\n        Rec.Modify();\n    end;\n",
    );
    let w = cu(
        50111,
        "Pw Writer",
        "    procedure W()\n    var\n        Deep: Codeunit \"Pw Deep\";\n    begin\n        Deep.D();\n    end;\n",
    );
    let c = caller(50110, "C1", "", "        Writer.W();\n        Target.R();").replace(
        "Target: Codeunit \"Pw Target\";",
        "Target: Codeunit \"Pw Target\";\n        Writer: Codeunit \"Pw Writer\";",
    );
    let (v, human) = prove_both(
        ws(&[
            ("Rec.al", TABLE),
            ("Target.al", TARGET),
            ("D.al", &d),
            ("W.al", &w),
            ("C.al", &c),
        ])
        .path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    assert_eq!(answer(&v), "yes", "{v:#}");
    let line = human
        .lines()
        .find(|l| l.contains("pending-write:"))
        .unwrap_or_else(|| panic!("a pending-write line: {human}"));
    assert!(line.contains("Modify on \"Pw Rec\" at "), "{line}");
    assert!(
        line.contains("D.al:8, inside the call Writer.W at "),
        "{line}"
    );
    assert!(line.contains("C.al:11, before the call at "), "{line}");
    assert!(line.contains("C.al:12"), "{line}");
}

/// r3 §7 R3 (p09): a pending write the callee reaches only through an
/// event (not a resolved call) still names its own site. Hand-stated: `C1.P`
/// calls `Writer.W` (line 11) then `R` (line 12); `W` only raises `OnW`;
/// the subscriber `Pw Sub.S`'s `Rec.Insert()` is on line 9 of `S.al`.
///
/// DISCRIMINATION (2026-11-08): `deep_write_site` without its sited-graph
/// search (the resolved calls only, as before R3) fails the site assert
/// (`Insert on "Pw Rec", inside the call Writer.W at …`: no site);
/// restored, passes.
#[test]
fn a_pending_write_behind_an_event_names_its_own_site() {
    let w = cu(
        50111,
        "Pw Writer",
        "    procedure W()\n    begin\n        OnW();\n    end;\n\n    [IntegrationEvent(false, \
         false)]\n    local procedure OnW()\n    begin\n    end;\n",
    );
    let s = cu(
        50113,
        "Pw Sub",
        "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pw Writer\", 'OnW', '', false, \
         false)]\n    local procedure S()\n    var\n        Rec: Record \"Pw Rec\";\n    \
         begin\n        Rec.Insert();\n    end;\n",
    );
    let c = caller(50110, "C1", "", "        Writer.W();\n        Target.R();").replace(
        "Target: Codeunit \"Pw Target\";",
        "Target: Codeunit \"Pw Target\";\n        Writer: Codeunit \"Pw Writer\";",
    );
    assert_eq!(
        s.lines().position(|l| l.contains("Rec.Insert()")),
        Some(8),
        "precondition: the Insert is on line 9 of S.al: {s}"
    );
    let (v, human) = prove_both(
        ws(&[
            ("Rec.al", TABLE),
            ("Target.al", TARGET),
            ("W.al", &w),
            ("S.al", &s),
            ("C.al", &c),
        ])
        .path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    assert_eq!(answer(&v), "yes", "{v:#}");
    let line = human
        .lines()
        .find(|l| l.contains("pending-write:"))
        .unwrap_or_else(|| panic!("a pending-write line: {human}"));
    assert!(
        line.contains("Insert on \"Pw Rec\" at ")
            && line.contains("S.al:9, inside the call Writer.W at "),
        "{line}"
    );
    assert!(line.contains("C.al:11, before the call at "), "{line}");
}

/// A table whose `OnModify` calls R.
const TRIGGER_TABLE: &str = r#"table 50100 "Pw Rec"
{
    fields
    {
        field(1; "No."; Code[20]) { }
    }
    trigger OnModify()
    var
        Target: Codeunit "Pw Target";
    begin
        Target.R();
    end;
}
"#;

#[test]
fn a_trigger_of_a_physical_write_is_inside_write_a_temporary_one_is_not() {
    // A-3.
    let phys = caller(50110, "C1", "", "        Rec.Modify(true);");
    let w = ws(&[
        ("Rec.al", TRIGGER_TABLE),
        ("Target.al", TARGET),
        ("C.al", &phys),
    ]);
    let v = prove_json(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert!(kinds(&v).contains(&"inside-write".to_string()), "{v:#}");
    let temp = phys.replace("Record \"Pw Rec\";", "Record \"Pw Rec\" temporary;");
    let w = ws(&[
        ("Rec.al", TRIGGER_TABLE),
        ("Target.al", TARGET),
        ("C.al", &temp),
    ]);
    let v = prove_json(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    assert!(
        !kinds(&v).contains(&"inside-write".to_string()),
        "a temporary record's trigger proves no transaction: {v:#}"
    );
    assert_ne!(answer(&v), "yes", "{v:#}");
}

#[test]
fn a_checked_codeunit_run_between_the_writer_and_r_stops_the_path() {
    // A-3b: C writes, then runs `Pw Runner` checked; its OnRun calls R.
    let runner = "codeunit 50112 \"Pw Runner\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
                  Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}\n";
    let c = caller(
        50110,
        "C1",
        "",
        "        Rec.Modify();\n        if Codeunit.Run(Codeunit::\"Pw Runner\") then;",
    );
    let v = pending(&[("Runner.al", runner), ("C.al", &c)]);
    assert_ne!(answer(&v), "yes", "{v:#}");
    assert_eq!(v["payload"]["result"]["stopped"]["checked-run"], 1, "{v:#}");
}

#[test]
fn a_write_in_a_run_pages_part_is_pending_at_a_later_call() {
    // ENG-828: C runs `Pw Host`, whose part's OnOpenPage writes, then calls R:
    // the part's write ran before the call, as a page's own OnOpenPage's does.
    let writes = |id: u32, name: &str| {
        format!(
            "page {id} \"{name}\"\n{{\n    trigger OnOpenPage()\n    var\n        Rec: Record \"Pw Rec\";\n    \
             begin\n        Rec.Modify();\n    end;\n}}\n"
        )
    };
    let host = "page 50123 \"Pw Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n            \
                part(Lines; \"Pw Part\") { }\n        }\n    }\n}\n";
    let run = |page: &str| {
        caller(
            50110,
            "C1",
            "",
            &format!("        Page.Run(Page::\"{page}\");\n        Target.R();"),
        )
    };
    let own = writes(50122, "Pw Own");
    let control = pending(&[("Own.al", &own), ("C.al", &run("Pw Own"))]);
    assert_eq!(answer(&control), "yes", "precondition: {control:#}");
    let part = writes(50124, "Pw Part");
    let v = pending(&[
        ("Host.al", host),
        ("Part.al", &part),
        ("C.al", &run("Pw Host")),
    ]);
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert_eq!(kinds(&v), kinds(&control), "{v:#}");
}

/// ENG-837: C runs `Pw Host`, whose `OnOpenPageEvent` subscriber writes, then calls R: the
/// subscriber's write ran before the call. The run reaches it through the page's publisher,
/// which is no routine of the model.
///
/// Discrimination (2026-12-22): no page events raised -> `no`; the publisher step not followed
/// -> `no`; its label rule dropped -> the label assertion fails. Each restored, it passes.
#[test]
fn a_write_in_a_run_pages_event_subscriber_is_pending_at_a_later_call() {
    let page = "page 50123 \"Pw Host\"\n{\n}\n";
    let sub = |event: &str| {
        cu(
            50125,
            "Pw Subs",
            &format!(
                "    [EventSubscriber(ObjectType::Page, Page::\"Pw Host\", '{event}', '', false, false)]\n    \
                 local procedure H()\n    var\n        Rec: Record \"Pw Rec\";\n    begin\n        \
                 Rec.Modify();\n    end;\n"
            ),
        )
    };
    let c = caller(
        50110,
        "C1",
        "",
        "        Page.Run(Page::\"Pw Host\");\n        Target.R();",
    );
    let open = sub("OnOpenPageEvent");
    let v = pending(&[("Host.al", page), ("S.al", &open), ("C.al", &c)]);
    assert_eq!(answer(&v), "yes", "{v:#}");
    let user = sub("OnInsertRecordEvent");
    let v = pending(&[("Host.al", page), ("S.al", &user), ("C.al", &c)]);
    assert_ne!(answer(&v), "yes", "no run raises it: {v:#}");
}

/// ENG-873: C's record operation raises a table event whose subscriber writes a second table, then
/// C calls R. C's own record is temporary, so only the subscriber's write can pend. A subscriber
/// that the operation proves to exit at once, or of another field's event, writes nothing here.
///
/// Discrimination: the model's table-event edges not read -> each `yes` row fails; the graph's
/// publisher step taken for `tableEvent` sites instead -> each `no` row fails; an XmlPort
/// import's operation not read at the import -> the last row fails.
#[test]
fn a_write_in_a_table_events_subscriber_is_pending_at_a_later_call() {
    let table = "table 50126 \"Pw Two\"\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n        \
                 field(2; B; Code[20]) { }\n    }\n}\n";
    let sub = |event: &str, field: &str, first: &str| {
        let run = if field.is_empty() {
            "RunTrigger: Boolean"
        } else {
            "CurrFieldNo: Integer"
        };
        cu(
            50125,
            "Pw Subs",
            &format!(
                "    [EventSubscriber(ObjectType::Table, Database::\"Pw Two\", '{event}', '{field}', false, \
                 false)]\n    local procedure H(var Rec: Record \"Pw Two\"; {run})\n    var\n        \
                 Other: Record \"Pw Rec\";\n    begin\n{first}        Other.Modify();\n    end;\n"
            ),
        )
    };
    let port = "xmlport 50127 \"Pw Port\"\n{\n    schema\n    {\n        textelement(Root)\n        {\n            \
                tableelement(Two; \"Pw Two\")\n            {\n                UseTemporary = true;\n                \
                fieldelement(A; Two.A) { }\n            }\n        }\n    }\n}\n";
    let c = |op: &str| {
        cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    var\n        InS: InStream;\n        Two: Record \"Pw Two\" temporary;\n        \
                 Target: Codeunit \"Pw Target\";\n    begin\n        {op};\n        Target.R();\n    end;\n"
            ),
        )
    };
    let temp = "        if Rec.IsTemporary() then\n            exit;\n";
    let run = "        if not RunTrigger then\n            exit;\n";
    for (event, field, first, op, want) in [
        ("OnAfterInsertEvent", "", "", "Two.Insert()", true),
        ("OnAfterInsertEvent", "", temp, "Two.Insert()", false),
        ("OnAfterInsertEvent", "", run, "Two.Insert(true)", true),
        ("OnAfterInsertEvent", "", run, "Two.Insert(false)", false),
        ("OnAfterValidateEvent", "A", "", "Two.Validate(A)", true),
        ("OnAfterValidateEvent", "B", "", "Two.Validate(A)", false),
        (
            "OnAfterInsertEvent",
            "",
            "",
            "Xmlport.Import(Xmlport::\"Pw Port\", InS)",
            true,
        ),
    ] {
        let v = pending(&[
            ("Two.al", table),
            ("X.al", port),
            ("S.al", &sub(event, field, first)),
            ("C.al", &c(op)),
        ]);
        let what = format!("{event} {field} {op}: {v:#}");
        assert_eq!(answer(&v) == "yes", want, "{what}");
        assert!(want || answer(&v) == "no", "{what}");
        let named = v.to_string().contains("by a subscriber of the table event");
        assert_eq!(named, want && op.starts_with("Two."), "{what}");
    }
}

/// ENG-873: two operations raise table events whose subscribers write different tables; the
/// evidence names the one that writes the table it reports.
///
/// Discrimination: any operation whose subscriber writes taken -> the first one is named.
#[test]
fn the_evidence_names_the_operation_that_writes_the_reported_table() {
    let line = |first: &str, second: &str| {
        let v = pending(&[
            (
                "Two.al",
                "table 50126 \"Pw Two\"\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n}\n\
                 table 50129 \"Pw Three\"\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n}\n",
            ),
            (
                "S.al",
                &cu(
                    50125,
                    "Pw Subs",
                    "    [EventSubscriber(ObjectType::Table, Database::\"Pw Two\", 'OnAfterInsertEvent', '', \
                     false, false)]\n    local procedure H()\n    var\n        Other: Record \"Pw Rec\";\n    \
                     begin\n        Other.Modify();\n    end;\n\n    [EventSubscriber(ObjectType::Table, \
                     Database::\"Pw Two\", 'OnAfterModifyEvent', '', false, false)]\n    local procedure M()\n    \
                     var\n        Other: Record \"Pw Three\";\n    begin\n        Other.Modify();\n    end;\n",
                ),
            ),
            (
                "C.al",
                &cu(
                    50110,
                    "C1",
                    &format!(
                        "    local procedure P()\n    var\n        Two: Record \"Pw Two\" temporary;\n        \
                         Target: Codeunit \"Pw Target\";\n    begin\n        Two.{first}();\n        \
                         Two.{second}();\n        Target.R();\n    end;\n"
                    ),
                ),
            ),
        ])
        .to_string();
        let at = v
            .find(" by a subscriber of the table event that ")
            .unwrap_or_else(|| panic!("{v}"));
        let table = &v[v[..at].rfind("a write on ").expect("the table")..at];
        let table = if table.contains("Pw Rec") {
            "Insert"
        } else {
            "Modify"
        };
        assert!(
            v[at..].starts_with(&format!(
                " by a subscriber of the table event that {table} "
            )),
            "{v}"
        );
    };
    line("Insert", "Modify");
    line("Modify", "Insert");
}

/// The workflow dispatcher is Base App's: its app id is part of the catalog entry.
fn as_base_app(ws: &std::path::Path) {
    let app = ws.join("app.json");
    let json = std::fs::read_to_string(&app).unwrap();
    let base = json.replace(
        "0a5e0000-0000-0000-0000-00000000a001",
        "437dbf0e-84ff-417a-965d-ed2bb9650972",
    );
    assert_ne!(json, base);
    std::fs::write(&app, base).unwrap();
}

/// ENG-762 with ENG-873: `ExecuteResponse` is the catalogued dispatcher. In an arm it inserts a
/// record whose table-event subscriber writes, and then calls R. That write need not have run:
/// `unknown`, never `yes`. With a code operation whose subscriber writes the same table, `yes`,
/// and the evidence names the code operation, not the arm's earlier one.
///
/// Discrimination (2026-12-22): without `certain` on the table event's operation the evidence
/// names `Insert`; without `by_arm_only` on `effects`' forward sites the first row says `yes`.
/// Each restored, it passes.
#[test]
fn a_table_events_write_in_a_configured_arm_is_no_witness() {
    let ask = |code: &str| {
        let handling = format!(
            r#"table 50127 "Workflow Step Instance"
{{
    fields {{ field(1; ID; Guid) {{ }} }}
}}
table 50128 "Workflow Response"
{{
    fields {{ field(1; "Function Name"; Code[128]) {{ }} }}
}}
codeunit 50129 "Workflow Response Handling"
{{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
        Two: Record "Pw Two" temporary;
        Target: Codeunit "Pw Target";
    begin
        case WorkflowResponse."Function Name" of
            PostCode():
                Two.Insert();
        end;
{code}        Target.R();
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;
}}
"#
        );
        let sub = |event: &str, name: &str| {
            format!(
                "    [EventSubscriber(ObjectType::Table, Database::\"Pw Two\", '{event}', '', false, false)]\n    \
                 local procedure {name}()\n    var\n        Other: Record \"Pw Rec\";\n    begin\n        \
                 Other.Modify();\n    end;\n\n"
            )
        };
        let subs = sub("OnAfterInsertEvent", "I") + &sub("OnAfterModifyEvent", "M");
        let w = ws(&[
            ("Rec.al", TABLE),
            ("Target.al", TARGET),
            (
                "Two.al",
                "table 50126 \"Pw Two\"\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n}\n",
            ),
            ("S.al", &cu(50125, "Pw Subs", &subs)),
            ("H.al", &handling),
        ]);
        as_base_app(w.path());
        prove_json(
            w.path(),
            "Pw Target::R",
            "callers-have-pending-writes",
            true,
        )
    };
    let v = ask("");
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert!(
        blocked(&v).iter().any(|k| k == "configured-dispatch"),
        "{v:#}"
    );
    let v = ask("        Two.Modify();\n");
    assert_eq!(answer(&v), "yes", "{v:#}");
    let text = v.to_string();
    assert!(text.contains("table event that Modify raises"), "{v:#}");
    assert!(!text.contains("table event that Insert raises"), "{v:#}");
}

/// ENG-942, ENG-762: a table event's subscriber writes only through a branch of the workflow
/// dispatcher. That rules out `no`, on a variable, on a call's result (whose operation id is not
/// its statement site's) and in the operation's own trigger alike, and it is no witness.
#[test]
fn a_table_events_subscriber_that_writes_through_the_workflow_dispatcher() {
    let handling = r#"table 50127 "Workflow Step Instance"
{
    fields { field(1; ID; Guid) { } }
}
table 50128 "Workflow Response"
{
    fields { field(1; "Function Name"; Code[128]) { } }
}
codeunit 50129 "Workflow Response Handling"
{
    procedure ExecuteResponse(var Variant: Variant; ResponseWorkflowStepInstance: Record "Workflow Step Instance"; xVariant: Variant)
    var
        WorkflowResponse: Record "Workflow Response";
        Other: Record "Pw Rec";
    begin
        case WorkflowResponse."Function Name" of
            PostCode():
                Other.Modify();
        end;
    end;

    procedure PostCode(): Code[128]
    begin
        exit('POST');
    end;
}
"#;
    let sub = |event: &str, body: &str| {
        cu(
            50125,
            "Pw Subs",
            &format!(
                "    [EventSubscriber(ObjectType::Table, Database::\"Pw Two\", '{event}', 'A', \
                 false, false)]\n    local procedure H()\n    var\n        \
                 Handling: Codeunit \"Workflow Response Handling\";\n        \
                 StepInstance: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        \
                 {body}\n    end;\n"
            ),
        )
    };
    let arm = "Handling.ExecuteResponse(V, StepInstance, V);";
    let after = "OnAfterValidateEvent";
    // ENG-949: so does a write there with no table to name.
    let stored = handling.replace("Other.Modify();", "IsolatedStorage.Set('k', 'v');");
    assert_ne!(stored, handling);
    for handling in [handling, stored.as_str()] {
        for (event, op, body, want) in [
            (after, "Two.Validate(A, 'X'); Target.R()", arm, "unknown"),
            (
                after,
                "GetTwo().Validate(A, 'X'); Target.R()",
                arm,
                "unknown",
            ),
            (after, "GetTwo().Validate(A, 'X'); Target.R()", "", "no"),
            // ENG-942: R in the operation's own trigger.
            (
                "OnBeforeValidateEvent",
                "Two.Validate(A, 'X')",
                arm,
                "unknown",
            ),
            (after, "Two.Validate(A, 'X')", arm, "no"),
            // ENG-953: the write of an earlier pass.
            (after, "repeat Mid() until Two.Next() = 0", arm, "unknown"),
            (after, "repeat Mid() until Two.Next() = 0", "", "no"),
        ] {
            let mid = op.contains("Mid()");
            let mid_code = "\n    local procedure Mid()\n    var\n        Two: Record \"Pw Two\";\n        \
                            Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n        \
                            Two.Validate(A, 'X');\n    end;\n";
            let c = cu(
                50110,
                "C1",
                &format!(
                    "    local procedure P()\n    var\n        Two: Record \"Pw Two\";\n        \
                 Target: Codeunit \"Pw Target\";\n    begin\n        {op};\n    end;\n\n    \
                 local procedure GetTwo(): Record \"Pw Two\"\n    begin\n    end;\n{}",
                    if mid { mid_code } else { "" }
                ),
            );
            let w = ws(&[
                ("Rec.al", TABLE),
                ("Target.al", TARGET),
                (
                    "Two.al",
                    &format!(
                        "table 50126 \"Pw Two\"\n{{\n    fields\n    {{\n        field(1; A; Code[20]) {{ {} }}\n    }}\n}}\n",
                        if mid || op.contains("Target.R()") {
                            ""
                        } else {
                            "trigger OnValidate() var T: Codeunit \"Pw Target\"; begin T.R(); end;"
                        }
                    ),
                ),
                ("S.al", &sub(event, body)),
                ("H.al", handling),
                ("C.al", &c),
            ]);
            as_base_app(w.path());
            let v = prove_json(
                w.path(),
                "Pw Target::R",
                "callers-have-pending-writes",
                true,
            );
            assert_eq!(answer(&v), want, "{event} {op} {body}: {v:#}");
            let by_arm = blocked(&v).iter().any(|k| k == "configured-dispatch");
            assert_eq!(
                by_arm,
                want == "unknown" && !mid,
                "{event} {op} {body}: {v:#}"
            );
        }
    }
}

/// ENG-942: C's operation reaches R through its own trigger, and a subscriber of the same
/// operation writes `Pw Rec`. BC runs the "before" event first, then the trigger (measured on BC
/// 28.4 on Linux, 2026-12-22), so that write is pending in R; the "after" event's is not, but for
/// the record before in `DeleteAll` and `ModifyAll`. C's record is temporary where no `phys` is
/// said, so the operation itself is no write.
#[test]
fn a_write_in_a_before_events_subscriber_is_pending_in_the_operations_trigger() {
    let run_r = |t: &str| format!("trigger {t}() var T: Codeunit \"Pw Target\"; begin T.R(); end;");
    let table = format!(
        "table 50126 \"Pw Two\"\n{{\n    fields\n    {{\n        field(1; Key; Code[20]) {{ }}\n        \
         field(2; \"Long/event/Field\"; Code[20]) {{ {} }}\n    }}\n    {}\n    {}\n    {}\n    {}\n}}\n",
        run_r("OnValidate"),
        run_r("OnInsert"),
        run_r("OnModify"),
        run_r("OnDelete"),
        run_r("OnRename"),
    );
    let run = cu(
        50130,
        "Pw Run",
        "    trigger OnRun()\n    var\n        Other: Record \"Pw Rec\";\n    begin\n        Other.Modify();\n    end;\n",
    );
    let port = |id: u32, table: &str, temp: &str| {
        format!(
            "xmlport {id} \"Port {table}\"\n{{\n    schema\n    {{\n        textelement(Root)\n        {{\n            \
             tableelement(T; \"{table}\") {{ {temp} fieldelement(F; T.\"{}\") {{ }} }}\n        }}\n    }}\n}}\n",
            if temp.is_empty() { "No." } else { "Key" }
        )
    };
    let ports = port(50131, "Pw Rec", "") + &port(50132, "Pw Two", "UseTemporary = true;");
    let ask = |event: &str, extra: &str, body: &str, op: &str, phys: bool| {
        let field = if event.contains("Validate") {
            "Long/event/Field"
        } else {
            ""
        };
        let sub = cu(
            50125,
            "Pw Subs",
            &format!(
                "    {}\n    [EventSubscriber(ObjectType::Table, Database::\"Pw Two\", '{event}', \
                 '{field}', false, false)]\n    local procedure H(var Rec: Record \"Pw Two\")\n    \
                 var\n        Other: Record \"Pw Rec\";\n        \
                 Tmp: Record \"Pw Rec\" temporary;\n        InS: InStream;\n    begin\n        \
                 {body}\n    end;\n\n    \
                 local procedure Save()\n    begin\n        Commit();\n    end;\n\n    \
                 local procedure Write()\n    var\n        Other: Record \"Pw Rec\";\n    begin\n        \
                 Other.Modify();\n    end;\n",
                extra
            ),
        );
        let c = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    var\n        Two: Record \"Pw Two\"{};\n        \
                 Own: Record \"Pw Rec\";\n        InS: InStream;\n    begin\n        \
                 {op};\n    end;\n\n    local procedure GetTwo() Two: Record \"Pw Two\"\n    begin\n    end;\n",
                if phys { "" } else { " temporary" }
            ),
        );
        pending(&[
            ("Two.al", table.as_str()),
            ("S.al", &sub),
            ("C.al", &c),
            ("Run.al", &run),
            ("Ports.al", &ports),
        ])
    };
    let w = "Other.Modify();";
    let validate = "Two.Validate(\"Long/event/Field\", 'X')";
    let (bv, av) = ("OnBeforeValidateEvent", "OnAfterValidateEvent");
    for (event, body, op, phys, want) in [
        (bv, w, validate, true, "yes"),
        (bv, w, validate, false, "yes"),
        (
            bv,
            w,
            "GetTwo().Validate(\"Long/event/Field\", 'X')",
            false,
            "yes",
        ),
        (bv, "", validate, false, "no"),
        (av, w, validate, false, "no"),
        ("OnBeforeInsertEvent", w, "Two.Insert(true)", false, "yes"),
        ("OnBeforeInsertEvent", w, "Two.Insert(true)", true, "yes"),
        ("OnBeforeInsertEvent", w, "Two.Insert(false)", false, "no"),
        ("OnAfterInsertEvent", w, "Two.Insert(true)", false, "no"),
        ("OnBeforeModifyEvent", w, "Two.Modify(true)", false, "yes"),
        ("OnAfterModifyEvent", w, "Two.Modify(true)", false, "no"),
        ("OnBeforeDeleteEvent", w, "Two.Delete(true)", false, "yes"),
        ("OnBeforeDeleteEvent", w, "Two.Delete(true)", true, "yes"),
        ("OnAfterDeleteEvent", w, "Two.Delete(true)", false, "no"),
        ("OnBeforeRenameEvent", w, "Two.Rename('B')", false, "yes"),
        ("OnBeforeRenameEvent", w, "Two.Rename('B')", true, "yes"),
        ("OnAfterRenameEvent", w, "Two.Rename('B')", false, "no"),
        // One record after the other.
        (
            "OnBeforeDeleteEvent",
            w,
            "Two.DeleteAll(true)",
            false,
            "yes",
        ),
        ("OnAfterDeleteEvent", w, "Two.DeleteAll(true)", false, "yes"),
        (
            "OnBeforeModifyEvent",
            w,
            "Two.ModifyAll(\"Long/event/Field\", 'X', true)",
            false,
            "yes",
        ),
        (
            "OnAfterModifyEvent",
            w,
            "Two.ModifyAll(\"Long/event/Field\", 'X', true)",
            false,
            "yes",
        ),
        (
            av,
            w,
            "repeat Two.Validate(\"Long/event/Field\", 'X'); until Two.Next() = 0",
            false,
            "yes",
        ),
        (
            "OnAfterInsertEvent",
            w,
            "Xmlport.Import(Xmlport::\"Port Pw Two\", InS)",
            false,
            "unknown",
        ),
        // The loop is another one, or commits in each pass, or only may.
        (
            av,
            w,
            "Two.Validate(\"Long/event/Field\", 'X'); repeat until Two.Next() = 0",
            false,
            "no",
        ),
        (
            av,
            w,
            "repeat Two.Validate(\"Long/event/Field\", 'X'); Commit(); until Two.Next() = 0",
            false,
            "no",
        ),
        (
            av,
            w,
            "repeat Commit(); Two.Validate(\"Long/event/Field\", 'X'); until Two.Next() = 0",
            false,
            "no",
        ),
        (
            av,
            w,
            "repeat if Two.Key = 'Z' then Two.Validate(\"Long/event/Field\", 'X'); Commit(); until Two.Next() = 0",
            false,
            "no",
        ),
        (
            av,
            w,
            "repeat Two.Validate(\"Long/event/Field\", 'X'); if Two.Key = 'Z' then Commit(); until Two.Next() = 0",
            false,
            "yes",
        ),
        (
            av,
            w,
            "while Two.Next() <> 0 do begin Two.Validate(\"Long/event/Field\", 'X'); if Two.Key = 'Z' then continue; Commit(); end",
            false,
            "yes",
        ),
        (
            av,
            w,
            "repeat repeat Two.Validate(\"Long/event/Field\", 'X'); until Two.Next() = 0; Commit(); until Two.Next() = 0",
            false,
            "yes",
        ),
        // What the subscriber itself does with its write.
        (
            bv,
            "if Rec.Key = 'Z' then Other.Modify();",
            validate,
            false,
            "yes",
        ),
        (
            "OnBeforeInsertEvent",
            "if Rec.IsTemporary() then exit; Other.Modify();",
            "Two.Insert(true)",
            false,
            "no",
        ),
        (bv, "Other.Modify(); Commit();", validate, false, "no"),
        (
            bv,
            "if Rec.Key = '' then exit; Other.Modify(); Commit();",
            validate,
            false,
            "no",
        ),
        (
            bv,
            "Other.Modify(); if Rec.Key = '' then exit; Commit();",
            validate,
            false,
            "unknown",
        ),
        (
            bv,
            "Other.Modify(); Commit(); Tmp.Insert();",
            validate,
            false,
            "no",
        ),
        (bv, "Commit(); Other.Modify();", validate, false, "unknown"),
        (bv, "Commit(); Write();", validate, false, "unknown"),
        (
            bv,
            "Commit(); if Rec.Key = 'Z' then Other.Modify();",
            validate,
            false,
            "unknown",
        ),
        (
            bv,
            "Commit(); Xmlport.Import(Xmlport::\"Port Pw Rec\", InS);",
            validate,
            false,
            "unknown",
        ),
        (
            bv,
            "Other.Modify(); if Rec.Key = 'Z' then Commit();",
            validate,
            false,
            "unknown",
        ),
        (bv, "Other.Modify(); Save();", validate, false, "unknown"),
        (
            bv,
            "Other.Modify(); Codeunit.Run(Rec.Count());",
            validate,
            false,
            "unknown",
        ),
    ] {
        let v = ask(event, "", body, op, phys);
        assert_eq!(answer(&v), want, "{event} {body} {op} {phys}: {v:#}");
        let named = v.to_string().contains("H, a subscriber of the table event");
        let own_write = phys && !op.contains("Validate");
        assert_eq!(
            named,
            want != "no" && !own_write,
            "{event} {body} {op}: {v:#}"
        );
    }
    let commits = "Other.Modify(); Commit();";
    let ignore = "[CommitBehavior(CommitBehavior::Ignore)]";
    // P's own caller ignores commits, so the subscriber's ends nothing.
    let under = format!(
        "{validate};\n    end;\n\n    {ignore}\n    local procedure P0()\n    begin\n        P()"
    );
    let own = format!("Own.Modify(); {validate}");
    let dynamic = "Codeunit.Run(Rec.Count());";
    // A checked run commits what it wrote, or rolls it back.
    let checked = "if Codeunit.Run(Codeunit::\"Pw Run\") then;";
    let v = ask(bv, "", checked, validate, false);
    assert_eq!(answer(&v), "no", "{v:#}");
    for (extra, body, op, why) in [
        // Bound by hand, and nobody shows that it is.
        (
            "EventSubscriberInstance = Manual;",
            w,
            validate,
            "may not run",
        ),
        (ignore, commits, validate, "may commit"),
        ("", commits, &under, "under a CommitBehavior"),
        ("", checked, &under, "under a CommitBehavior"),
        // Its own write after the run is still open.
        (
            "",
            "if Codeunit.Run(Codeunit::\"Pw Run\") then; Other.Modify();",
            validate,
            "may commit",
        ),
        ("", dynamic, validate, "may run unknown code"),
        // It may also commit what P wrote before.
        (
            "",
            dynamic,
            &own,
            "H, a subscriber of the table event that Validate raises before the trigger, may run unknown code",
        ),
    ] {
        let v = ask(bv, extra, body, op, false);
        assert_eq!(answer(&v), "unknown", "{extra} {body} {op}: {v:#}");
        assert!(v.to_string().contains(why), "{extra} {body} {op}: {v:#}");
    }
    assert_eq!(answer(&ask(bv, "", "", &own, false)), "yes");
}

/// ENG-869: `Page.RunModal(0, Rec)` may show either lookup page. The first has an empty trigger;
/// the second has none, but shows a part whose trigger writes, and then C calls R.
///
/// Discrimination: a lookup page without a trigger not kept as a host beside one that has a
/// trigger -> `no`.
#[test]
fn a_write_in_a_part_of_the_second_lookup_page_is_pending_at_a_later_call() {
    let v = pending(&[
        (
            "T.al",
            "table 50126 \"Pw Two\"\n{\n    LookupPageId = \"Pw A\";\n    fields\n    {\n        \
             field(1; A; Code[20]) { }\n    }\n}\ntableextension 50128 \"Pw TX\" extends \"Pw Two\"\n{\n    \
             LookupPageId = \"Pw B\";\n}\n",
        ),
        (
            "P.al",
            "page 50130 \"Pw A\"\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\npage 50131 \"Pw B\"\n{\n    \
             layout\n    {\n        area(Content)\n        {\n            part(P; \"Pw Part\") { }\n        }\n    \
             }\n}\npage 50132 \"Pw Part\"\n{\n    trigger OnOpenPage()\n    var\n        Other: Record \"Pw Rec\";\n    \
             begin\n        Other.Modify();\n    end;\n}\n",
        ),
        (
            "C.al",
            &cu(
                50110,
                "C1",
                "    local procedure P()\n    var\n        Two: Record \"Pw Two\" temporary;\n        \
                 Target: Codeunit \"Pw Target\";\n    begin\n        Page.RunModal(0, Two);\n        \
                 Target.R();\n    end;\n",
            ),
        ),
    ]);
    assert_eq!(answer(&v), "yes", "{v:#}");
}

// ---------------------------------------------------------------------------
// callers-intercept-errors
// ---------------------------------------------------------------------------

/// R raises; `T` is a TryFunction calling R.
const TRY: &str = "codeunit 50113 \"Pw Try\"\n{\n    Access = Internal;\n    [TryFunction]\n    \
                   procedure T()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
                   Target.R();\n    end;\n}\n";

fn intercept(files: &[(&str, &str)], no_deps: bool) -> (serde_json::Value, String) {
    let mut all = vec![("Rec.al", TABLE), ("Target.al", TARGET)];
    all.extend_from_slice(files);
    let w = ws(&all);
    prove_both(
        w.path(),
        "Pw Target::R",
        "callers-intercept-errors",
        no_deps,
    )
}

#[test]
fn only_the_consumed_tryfunction_call_intercepts() {
    // A-4: `if T() then` (line 8) traps; `T();` (line 9) is an ordinary call.
    let c = cu(
        50110,
        "C1",
        "    local procedure P()\n    var\n        Tr: Codeunit \"Pw Try\";\n    begin\n        \
         if Tr.T() then;\n        Tr.T();\n    end;\n",
    );
    let (v, human) = intercept(&[("Try.al", TRY), ("C.al", &c)], true);
    assert_eq!(answer(&v), "yes", "{v:#}");
    let traps: Vec<u64> = evidence_lines(&v);
    assert_eq!(kinds(&v), ["catch-and-return-false"], "{v:#}");
    assert_eq!(traps, [8], "{v:#}");
    assert!(
        human.contains("not intercepted: Tr.T called as a statement"),
        "{human}"
    );
    assert!(
        human.contains("does not roll back database changes"),
        "{human}"
    );
}

#[test]
fn a_call_in_a_tryfunction_calls_arguments_is_not_trapped_by_it() {
    // A-5: `if Tr.T2(Target.RB()) then`: RB runs in C, before T2.
    let target = "codeunit 50101 \"Pw Target\"\n{\n    procedure R()\n    begin\n    end;\n\n    \
                  procedure RB(): Boolean\n    begin\n        R();\n    end;\n}\n";
    let try2 = "codeunit 50113 \"Pw Try\"\n{\n    Access = Internal;\n    [TryFunction]\n    \
                procedure T2(B: Boolean)\n    begin\n    end;\n}\n";
    let c = cu(
        50110,
        "C1",
        "    local procedure P()\n    var\n        Tr: Codeunit \"Pw Try\";\n        Target: Codeunit \
         \"Pw Target\";\n    begin\n        if Tr.T2(Target.RB()) then;\n    end;\n",
    );
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", target),
        ("Try.al", try2),
        ("C.al", &c),
    ]);
    let (v, _) = prove_both(w.path(), "Pw Target::RB", "callers-intercept-errors", true);
    assert!(
        !kinds(&v).contains(&"catch-and-return-false".to_string()),
        "{v:#}"
    );
    assert_eq!(answer(&v), "no", "{v:#}");
}

#[test]
fn an_error_behavior_collect_caller_is_collectible_not_a_catch() {
    // A-6.
    let c = cu(
        50110,
        "C1",
        "    [ErrorBehavior(ErrorBehavior::Collect)]\n    local procedure P()\n    var\n        \
         Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n",
    );
    let (v, _) = intercept(&[("C.al", &c)], true);
    assert_eq!(kinds(&v), ["collectible"], "{v:#}");
}

#[test]
fn asserterror_intercepts() {
    let c = "codeunit 50114 \"Pw Test\"\n{\n    Subtype = Test;\n    [Test]\n    procedure TestR()\n    \
             var\n        Target: Codeunit \"Pw Target\";\n    begin\n        asserterror Target.R();\n    \
             end;\n}\n";
    let (v, _) = intercept(&[("T.al", c)], true);
    assert_eq!(kinds(&v), ["asserterror"], "{v:#}");
}

#[test]
fn a_trap_above_a_background_start_does_not_intercept() {
    // A-7: C runs `Pw Starter` checked; Starter starts `Pw Bg` in a new
    // session; Bg's OnRun calls R. Since callgraph F3 the sited graph has
    // the `StartSession` site's edge to Bg (a `Background` site), so the
    // walk reaches the starter and the stop is what keeps C's trap out.
    // Discrimination proof (2026-11-05, F3): with the stop disabled this
    // test fails (a `catch-and-return-false` witness from C); restored, it
    // passes. Bg's `background-start` entry is R0's, from that site.
    let starter = "codeunit 50115 \"Pw Starter\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
                   S: Integer;\n    begin\n        StartSession(S, Codeunit::\"Pw Bg\");\n    end;\n}\n";
    let bg = "codeunit 50116 \"Pw Bg\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
              Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}\n";
    let c = cu(
        50110,
        "C1",
        "    local procedure P()\n    begin\n        if Codeunit.Run(Codeunit::\"Pw Starter\") then;\n    \
         end;\n",
    );
    let (v, _) = intercept(&[("S.al", starter), ("Bg.al", bg), ("C.al", &c)], true);
    assert!(
        !kinds(&v).contains(&"catch-and-return-false".to_string()),
        "{v:#}"
    );
    assert_eq!(
        v["payload"]["result"]["entries"]["background-start"], 1,
        "{v:#}"
    );
}

// ---------------------------------------------------------------------------
// callers-may-run-noninteractive
// ---------------------------------------------------------------------------

/// An install codeunit calling `RIn` under `if GuiAllowed`, `RElse` in the
/// else branch, `RShape` under a condition of another shape. (Not `RUn`: a
/// codeunit variable's `.RUn()` is `Codeunit.Run`.)
const INSTALL: &str = r#"codeunit 50117 "Pw Install"
{
    Subtype = Install;
    Access = Internal;

    trigger OnInstallAppPerCompany()
    var
        Target: Codeunit "Pw Gui Target";
        Flag: Boolean;
    begin
        if GuiAllowed then
            Target.RIn();
        if GuiAllowed() then
            Flag := true
        else
            Target.RElse();
        if Flag or GuiAllowed() then
            Target.RShape();
    end;
}
"#;

const GUI_TARGET: &str = r#"codeunit 50118 "Pw Gui Target"
{
    Access = Internal;
    procedure RIn()
    begin
    end;
    procedure RElse()
    begin
    end;
    procedure RShape()
    begin
    end;
}
"#;

fn noninteractive(files: &[(&str, &str)], routine: &str, config: bool) -> serde_json::Value {
    let w = ws(files);
    if config {
        std::fs::write(
            w.path().join("roots.config.json"),
            r#"{"version":1,"roots":[]}"#,
        )
        .unwrap();
    }
    prove_json(w.path(), routine, "callers-may-run-noninteractive", true)
}

#[test]
fn gui_allowed_guards_place_the_call() {
    // A-8.
    let files = [("I.al", INSTALL), ("G.al", GUI_TARGET)];
    let v = noninteractive(&files, "Pw Gui Target::RIn", true);
    assert!(kinds(&v).is_empty(), "inside GuiAllowed: {v:#}");
    assert_eq!(answer(&v), "no", "{v:#}");
    assert_eq!(v["payload"]["result"]["stopped"]["gui-allowed"], 1, "{v:#}");
    let v = noninteractive(&files, "Pw Gui Target::RElse", true);
    assert_eq!(kinds(&v), ["non-interactive-entry"], "else branch: {v:#}");
    let v = noninteractive(&files, "Pw Gui Target::RShape", true);
    assert_eq!(answer(&v), "yes", "{v:#}");
    let unrecognized = v["payload"]["result"]["unrecognizedGuards"]
        .as_array()
        .unwrap();
    assert_eq!(unrecognized.len(), 1, "{v:#}");
    // The place is the condition's line (`if Flag or GuiAllowed() then`,
    // line 17 of I.al), not the guarded call's (line 18; c02 printed the
    // call's line as the condition's).
    let place = unrecognized[0].as_str().unwrap();
    assert!(place.ends_with("I.al:17"), "{place}");
}

#[test]
fn a_literal_start_session_target_is_non_interactive_a_variable_one_blocks_no() {
    // A-9.
    let starter = "codeunit 50115 \"Pw Starter\"\n{\n    Access = Internal;\n    local procedure Go()\n    \
                   var\n        S: Integer;\n    begin\n        StartSession(S, Codeunit::\"Pw Bg\");\n    \
                   end;\n}\n";
    let bg = "codeunit 50116 \"Pw Bg\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
              Target: Codeunit \"Pw Gui Target\";\n    begin\n        Target.RIn();\n    end;\n}\n";
    let v = noninteractive(
        &[("S.al", starter), ("Bg.al", bg), ("G.al", GUI_TARGET)],
        "Pw Gui Target::RIn",
        true,
    );
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert_eq!(
        v["payload"]["result"]["evidence"][0]["entry"]["kind"], "background-start",
        "{v:#}"
    );
    // A variable target anywhere blocks a `no` for an unrelated routine.
    let var_starter = starter
        .replace("Codeunit::\"Pw Bg\"", "Id")
        .replace("S: Integer;", "S: Integer;\n        Id: Integer;");
    let v = noninteractive(
        &[("S.al", &var_starter), ("G.al", GUI_TARGET)],
        "Pw Gui Target::RElse",
        true,
    );
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert_eq!(blocked(&v), ["unresolved-background-target"], "{v:#}");
}

#[test]
fn no_roots_config_blocks_no() {
    // A-10.
    let files = [("G.al", GUI_TARGET)];
    let v = noninteractive(&files, "Pw Gui Target::RIn", false);
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert_eq!(blocked(&v), ["publication-unknown"], "{v:#}");
    let v = noninteractive(&files, "Pw Gui Target::RIn", true);
    assert_eq!(answer(&v), "no", "{v:#}");
}

/// ENG-1107: what `roots.config.json` names and the overlay leaves out may be the way in, so it keeps
/// a `no` out and says what is wrong. `Ask` is reached from `RunJob` only.
#[test]
fn a_dropped_root_of_the_config_blocks_no() {
    let jobs = r#"codeunit 50140 "Pw Core"
{
    Access = Internal;
    procedure Ask()
    begin
    end;
}
codeunit 50141 "Pw Jobs"
{
    Access = Internal;
    procedure RunJob()
    var
        C: Codeunit "Pw Core";
    begin
        C.Ask();
    end;
    procedure Other()
    begin
    end;
    procedure Two()
    begin
    end;
    procedure Two(I: Integer)
    var
        C: Codeunit "Pw Core";
    begin
        C.Ask();
    end;
}
"#;
    let install = r#"codeunit 50142 "Pw Setup"
{
    Subtype = Install;
    Access = Internal;
    trigger OnInstallAppPerCompany()
    var
        C: Codeunit "Pw Core";
    begin
        C.Ask();
    end;
}
"#;
    let on = |name: &str| {
        format!(
            r#"{{"objectId":"0a5e0000-0000-0000-0000-00000000a001/Codeunit/50141","routineName":"{name}"}}"#
        )
    };
    let entry = |id: &str, name: &str, kind: &str| {
        format!(
            r#"{{"id":"{id}","target":{},"kinds":["{kind}"]}}"#,
            on(name)
        )
    };
    let file = |entries: &[String]| format!(r#"{{"version":1,"roots":[{}]}}"#, entries.join(","));
    let job = "job-queue-entrypoint";
    let ask = |al: &[(&str, &str)], config: Option<&str>| {
        let w = ws(al);
        if let Some(text) = config {
            std::fs::write(w.path().join("roots.config.json"), text).unwrap();
        }
        let question = "callers-may-run-noninteractive";
        prove_both(w.path(), "Pw Core::Ask", question, false)
    };
    let plain = [("J.al", jobs)];
    let good = file(&[entry("a", "RunJob", job)]);
    let other = file(&[entry("a", "Other", job)]);
    for (config, want) in [(&good, "yes"), (&other, "no"), (&file(&[]), "no")] {
        let (v, _) = ask(&plain, Some(config));
        assert_eq!(answer(&v), want, "{config}: {v:#}");
        assert!(blocked(&v).is_empty(), "{config}: {v:#}");
    }

    // Two entries for one routine add up, in either order.
    let first = entry("a", "RunJob", job);
    let second = entry("b", "RunJob", "public-procedure");
    for entries in [[first.clone(), second.clone()], [second, first]] {
        let (v, _) = ask(&plain, Some(&file(&entries)));
        assert_eq!(answer(&v), "yes", "{entries:?}: {v:#}");
    }

    let right = entry("a", "Other", job);
    for (config, why) in [
        ("{ not json".to_string(), "not valid JSON"),
        (String::new(), "not valid JSON"),
        (good.replace(":1,", ":2,"), "\"version\" is not 1"),
        (r#"{"version":1}"#.to_string(), "no \"roots\" list"),
        (
            file(&[entry("b", "RunJob", "job-queue-entrypont")]),
            "entry \"b\": unknown kind \"job-queue-entrypont\"",
        ),
        (
            file(&[entry("b", "RunJbo", job)]),
            "entry \"b\": there is no routine RunJbo of",
        ),
        // One right entry beside a wrong one.
        (
            file(&[right.clone(), entry("b", "RunJbo", job)]),
            "entry \"b\": there is no routine RunJbo of",
        ),
        (
            file(&[right.clone(), entry("a", "RunJob", job)]),
            "entry 2: the id \"a\" is used twice",
        ),
        (
            file(&[right.clone(), "7".into()]),
            "entry 2: not a JSON object",
        ),
        (
            file(&[
                right.clone(),
                entry("b", "RunJob", job).replace("\"id\"", "\"Id\""),
            ]),
            "entry 2: no \"id\"",
        ),
        (
            file(&[entry("b", "RunJob", job).replace("routineName", "routine")]),
            "entry \"b\": \"target\" needs",
        ),
        (
            file(&[entry("b", "RunJob", job).replace("kinds", "kind")]),
            "entry \"b\": no \"kinds\" list",
        ),
        (
            file(&[format!(
                r#"{{"id":"b","target":{},"kinds":[]}}"#,
                on("RunJob")
            )]),
            "entry \"b\": \"kinds\" is empty",
        ),
    ] {
        let (v, human) = ask(&plain, Some(&config));
        assert_eq!(answer(&v), "unknown", "{config}: {v:#}");
        assert_eq!(blocked(&v), ["publication-unknown"], "{config}: {v:#}");
        let detail = v["payload"]["result"]["blockedBy"][0]["detail"].as_str();
        let want = format!("roots.config.json: {why}");
        assert!(
            detail.unwrap().starts_with(&want),
            "want {want}: {detail:?}"
        );
        let narrow = human.lines().find(|l| l.contains("to narrow it:"));
        assert!(narrow.unwrap().contains(&want), "want {want}: {human}");
    }

    // Two overloads: only one of them counts as a root.
    let (v, _) = ask(&plain, Some(&file(&[entry("b", "Two", job)])));
    assert_eq!(answer(&v), "unknown", "{v:#}");
    let detail = v["payload"]["result"]["blockedBy"][0]["detail"].as_str();
    let want = "roots.config.json: entry \"b\": 2 routines are Two of";
    assert!(detail.unwrap().starts_with(want), "{detail:?}");

    // A `yes` that needs no file stays.
    let with_install = [("J.al", jobs), ("I.al", install)];
    for config in [None, Some("{ not json"), Some(good.as_str())] {
        let (v, _) = ask(&with_install, config);
        assert_eq!(answer(&v), "yes", "{config:?}: {v:#}");
    }
}

/// ENG-348: an API query's trigger runs in a web service call, a plain query's in the call that
/// opens it. A sure caller beats an open one (a codeunit run by a variable id).
#[test]
fn an_api_querys_trigger_is_non_interactive_a_plain_ones_is_not() {
    let query = |props: &str| {
        format!(
            "query 50130 \"Pw Query\"\n{{\n{props}    elements\n    {{\n        dataitem(C; \"Pw T\")\n        {{\n            \
             column(No; No) {{ }}\n        }}\n    }}\n\n    trigger OnBeforeOpen()\n    var\n        \
             Target: Codeunit \"Pw Gui Target\";\n    begin\n        Target.RIn();\n    end;\n}}\n"
        )
    };
    let api = query("    QueryType = API;\n");
    let plain = query("");
    let table = "table 50131 \"Pw T\"\n{\n    fields { field(1; No; Code[20]) { } }\n}\n";
    let hub = "codeunit 50132 \"Pw Any\"\n{\n    Access = Internal;\n    local procedure Go(Id: Integer)\n    \
               begin\n        Codeunit.Run(Id);\n    end;\n}\n";
    for extra in [vec![], vec![("H.al", hub)]] {
        let mut files = vec![
            ("Q.al", api.as_str()),
            ("T.al", table),
            ("G.al", GUI_TARGET),
        ];
        files.extend(extra);
        let v = noninteractive(&files, "Pw Gui Target::RIn", true);
        assert_eq!(answer(&v), "yes", "{v:#}");
        let entry = &v["payload"]["result"]["evidence"][0]["entry"];
        assert_eq!(entry["kind"], "api-query", "{v:#}");
    }
    let opener = cu(
        50133,
        "Pw Opener",
        "    local procedure Go()\n    var\n        Q: Query \"Pw Query\";\n    begin\n        Q.Open();\n    end;\n",
    );
    let files = [
        ("Q.al", plain.as_str()),
        ("T.al", table),
        ("G.al", GUI_TARGET),
        ("O.al", &opener),
    ];
    let v = noninteractive(&files, "Pw Gui Target::RIn", true);
    assert_eq!(answer(&v), "no", "{v:#}");
}

/// ENG-348: `API` in any `#if` arm makes a query or a page an API entry: some build is one.
#[test]
fn an_api_type_in_a_later_if_arm_is_non_interactive() {
    let arms = |p: &str, a: &str, b: &str| {
        format!("#if CLEAN27\n    {p} = {a};\n#else\n    {p} = {b};\n#endif\n")
    };
    let body = "()\n    var\n        Target: Codeunit \"Pw Gui Target\";\n    begin\n        \
                Target.RIn();\n    end;\n}\n";
    let query = |t: String| {
        format!(
            "query 50130 \"Pw Query\"\n{{\n{t}    elements\n    {{\n        dataitem(C; \"Pw T\") {{ \
             column(No; No) {{ }} }}\n    }}\n\n    trigger OnBeforeOpen{body}"
        )
    };
    let page = |t: String| format!("page 50130 \"Pw Page\"\n{{\n{t}\n    trigger OnOpenPage{body}");
    let table = "table 50131 \"Pw T\"\n{\n    fields { field(1; No; Code[20]) { } }\n}\n";
    for (object, want) in [
        (query(arms("QueryType", "Normal", "API")), "yes"),
        (query(arms("QueryType", "Normal", "Normal")), "no"),
        (page(arms("PageType", "Card", "API")), "yes"),
        (page(arms("PageType", "Card", "List")), "no"),
    ] {
        let files = [
            ("O.al", object.as_str()),
            ("T.al", table),
            ("G.al", GUI_TARGET),
        ];
        let v = noninteractive(&files, "Pw Gui Target::RIn", true);
        assert_eq!(answer(&v), want, "{object}\n{v:#}");
    }
}

/// Every kind word but `procedure` ranks above it, so a routine that `roots.config.json` names too
/// is counted as what it is (ENG-348: the words of a query's and an XMLport's trigger).
#[test]
fn every_kind_word_ranks_above_procedure() {
    for k in crate::program::impact_graph::reverse::EntryKind::ALL {
        let w = crate::engine::vocab::entry_kind(k);
        assert!(
            w == "procedure" || super::entry_kind_rank(w) < super::entry_kind_rank("procedure"),
            "{w}"
        );
    }
}

/// ENG-348: an XMLport run by an id nobody knows, from an install codeunit, is no firm `no`: the
/// answer of the same run of a report.
#[test]
fn an_xmlport_run_by_an_unknown_id_is_no_firm_no() {
    let target = "    var\n        Target: Codeunit \"Pw Gui Target\";\n    begin\n        Target.RIn();\n    end;\n}\n";
    let port = format!(
        "xmlport 50134 \"Pw Port\"\n{{\n    schema {{ textelement(Root) {{ }} }}\n\n    trigger OnPreXmlPort()\n{target}"
    );
    let report = format!("report 50134 \"Pw Report\"\n{{\n    trigger OnPreReport()\n{target}");
    let install = |run: &str| {
        format!(
            "codeunit 50135 \"Pw Installer\"\n{{\n    Subtype = Install;\n    Access = Internal;\n    \
             trigger OnInstallAppPerCompany()\n    var\n        Id: Integer;\n    begin\n        {run}(Id);\n    end;\n}}\n"
        )
    };
    let ask = |object: &str, run: &str| {
        let install = install(run);
        let files = [("O.al", object), ("G.al", GUI_TARGET), ("I.al", &install)];
        noninteractive(&files, "Pw Gui Target::RIn", true)
    };
    let (x, r) = (ask(&port, "Xmlport.Run"), ask(&report, "Report.Run"));
    assert_ne!(answer(&x), "no", "{x:#}");
    assert_eq!(answer(&x), answer(&r), "{x:#} {r:#}");
    assert_eq!(blocked(&x), blocked(&r), "{x:#} {r:#}");
}

// ---------------------------------------------------------------------------
// Shared: external and hidden callers
// ---------------------------------------------------------------------------

#[test]
fn a_public_routine_is_open_world_unless_assume_no_dependents() {
    // A-11: R is public on a public codeunit.
    let w = ws(&[("Rec.al", TABLE), ("Target.al", TARGET)]);
    let v = prove_json(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        false,
    );
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert_eq!(blocked(&v), ["external-callers"], "{v:#}");
    let v = prove_json(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    assert_eq!(answer(&v), "no", "{v:#}");
    assert_eq!(
        v["payload"]["result"]["assumptions"],
        serde_json::json!(["assume-no-dependents"]),
        "{v:#}"
    );
}

#[test]
fn an_internal_routine_of_an_app_with_a_friend_is_external() {
    // A-11 (friend): internal codeunit, app names an internalsVisibleTo friend.
    let target = "codeunit 50101 \"Pw Target\"\n{\n    Access = Internal;\n    procedure R()\n    begin\n    \
                  end;\n}\n";
    let w = ws(&[("Target.al", target)]);
    let v = prove_json(w.path(), "Pw Target::R", "callers-intercept-errors", false);
    assert_eq!(answer(&v), "no", "no friend: {v:#}");
    let app = std::fs::read_to_string(w.path().join("app.json")).unwrap();
    let with_friend = app.replace(
        r#""runtime""#,
        r#""internalsVisibleTo":[{"id":"0a5e0000-0000-0000-0000-00000000f00d","name":"Friend","publisher":"probe"}],"runtime""#,
    );
    assert_ne!(app, with_friend, "precondition: the friend was added");
    std::fs::write(w.path().join("app.json"), with_friend).unwrap();
    let v = prove_json(w.path(), "Pw Target::R", "callers-intercept-errors", false);
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert_eq!(blocked(&v), ["external-callers"], "{v:#}");
}

#[test]
fn a_hidden_caller_in_the_cone_blocks_no() {
    // A-12: R's only caller subscribes to an event nobody raises.
    let p = "codeunit 50119 \"Pw Pub\"\n{\n    Access = Internal;\n    [IntegrationEvent(false, false)]\n    \
             procedure OnSomething()\n    begin\n    end;\n}\n";
    let s = "codeunit 50120 \"Pw Sub\"\n{\n    Access = Internal;\n    \
             [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pw Pub\", 'OnSomething', '', false, false)]\n    \
             local procedure Handle()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
             Target.R();\n    end;\n}\n";
    let (v, _) = intercept(&[("P.al", p), ("S.al", s)], true);
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert!(blocked(&v).contains(&"hidden-callers".to_string()), "{v:#}");
}

#[test]
fn a_page_opened_after_a_write_runs_its_action_in_a_later_user_event() {
    // C writes, then opens `Pw Page`; the page's action calls R when the
    // user clicks it, after C has finished: C's write is not pending at R.
    let page = "page 50121 \"Pw Page\"\n{\n    actions\n    {\n        area(Processing)\n        {\n            \
                action(Go)\n            {\n                trigger OnAction()\n                var\n                    \
                Target: Codeunit \"Pw Target\";\n                begin\n                    Target.R();\n                \
                end;\n            }\n        }\n    }\n}\n";
    let c = caller(
        50110,
        "C1",
        "",
        "        Rec.Modify();\n        Page.Run(Page::\"Pw Page\");",
    );
    let v = pending(&[("Page.al", page), ("C.al", &c)]);
    assert_eq!(v["payload"]["result"]["stopped"]["page-event"], 1, "{v:#}");
    assert_ne!(answer(&v), "yes", "{v:#}");
}

#[test]
fn a_witness_only_through_a_hub_is_listed_but_not_a_yes() {
    // C writes, then runs a codeunit by a variable id: the run hub stands for
    // every codeunit's OnRun, `Pw Runner`'s too, which calls R. The pending
    // write is real only if the id is that codeunit's: an open witness.
    let runner = "codeunit 50112 \"Pw Runner\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
                  Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}\n";
    let c = cu(
        50110,
        "C1",
        "    local procedure P(Id: Integer)\n    var\n        Rec: Record \"Pw Rec\";\n    begin\n        \
         Rec.Modify();\n        Codeunit.Run(Id);\n    end;\n",
    );
    let v = pending(&[("Runner.al", runner), ("C.al", &c)]);
    assert!(
        v["payload"]["result"]["evidenceThroughOpenSites"]
            .as_u64()
            .unwrap()
            >= 1,
        "precondition: the witness goes through the run hub: {v:#}"
    );
    assert_eq!(answer(&v), "unknown", "{v:#}");
}

/// Output validation V2 (§3.1, F10): a witness that passes a hub is a
/// candidate, never evidence. The human answer prints `established
/// witnesses: none` before it, labels the candidate count, starts the
/// witness line with its tier and names the hub with its site; the JSON
/// counts the two classes apart. Discrimination (2026-11-06): counting every
/// witness as established in `format_human` (`let established =
/// a.witness_count;`) fails this test; restored, it passes.
#[test]
fn a_hub_witness_is_a_candidate_never_an_established_witness() {
    let runner = "codeunit 50112 \"Pw Runner\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
                  Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}\n";
    let c = cu(
        50110,
        "C1",
        "    local procedure P(Id: Integer)\n    var\n        Rec: Record \"Pw Rec\";\n    begin\n        \
         Rec.Modify();\n        Codeunit.Run(Id);\n    end;\n",
    );
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", TARGET),
        ("Runner.al", runner),
        ("C.al", &c),
    ]);
    let (v, human) = prove_both(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    let r = &v["payload"]["result"];
    let candidates = r["candidateWitnesses"]["count"].as_u64().unwrap();
    assert!(candidates >= 1, "precondition: a hub witness: {r:#}");
    assert_eq!(r["establishedWitnesses"], 0, "{r:#}");
    assert_eq!(r["evidence"][0]["pathTier"], "via-hub", "{r:#}");
    assert!(human.contains("  established witnesses: none\n"), "{human}");
    assert!(
        human.contains(&format!("  candidates over a hub: {candidates}")),
        "{human}"
    );
    assert!(human.contains("    [via-hub] pending-write: "), "{human}");
    assert!(
        // ENG-251: the blocker (the hub) leads.
        human.contains("\nanswer: unknown — blocked by: ")
            && human
                .contains("; no pending write without a hub was established in the analyzed graph")
            && human.contains("[hub Codeunit.Run of a variable at ws:src/C.al:"),
        "{human}"
    );
    assert!(!human.contains("onlyOpen"), "{human}");
}

/// Output validation V2 (§4.4, F19): an `unknown` stays `unknown` and names
/// the input that removes a blocker kind, saying `removes every blocker of
/// this answer` only when it does; otherwise it names what stays. R is
/// public (external callers) and its one caller subscribes to an event
/// nobody raises (hidden callers): `assumeNoDependents` removes the first
/// kind only. Discrimination (2026-11-06): printing `removes every blocker`
/// whatever stays (`if true` in `reanalysis_line`) fails the second half;
/// restored, it passes.
#[test]
fn an_unknown_names_the_assumption_and_what_it_removes() {
    let w = ws(&[("Rec.al", TABLE), ("Target.al", TARGET)]);
    let (v, human) = prove_both(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        false,
    );
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert!(
        human.contains("\nanswer: unknown — blocked by: external callers 1;"),
        "{human}"
    );
    // ENG-251: the blockers lead; never a bare "no … was found".
    assert!(human.contains(
        "  plain reading: unknown because of 1 routine other apps may call, any of which could hide a pending write; \
         none was found outside them"
    ), "{human}");
    assert!(!human.contains("was found in the analyzed"), "{human}");
    assert!(human.contains("  not established: that no caller has a write pending"));
    assert!(
        human.contains(
            "re-analysis under an assumption: --no-dependents — only if no other app calls this \
             routine; removes every blocker of this answer (external callers 1)"
        ),
        "{human}"
    );
    // Two kinds: the assumption removes one, the other stays.
    let p = "codeunit 50119 \"Pw Pub\"\n{\n    Access = Internal;\n    [IntegrationEvent(false, false)]\n    \
             procedure OnSomething()\n    begin\n    end;\n}\n";
    let s = "codeunit 50120 \"Pw Sub\"\n{\n    Access = Internal;\n    \
             [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pw Pub\", 'OnSomething', '', false, false)]\n    \
             local procedure Handle()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
             Target.R();\n    end;\n}\n";
    let (v, human) = intercept(&[("P.al", p), ("S.al", s)], false);
    assert_eq!(answer(&v), "unknown", "{v:#}");
    let b = blocked(&v);
    assert!(
        b.contains(&"external-callers".to_string()) && b.contains(&"hidden-callers".to_string()),
        "precondition: two kinds: {b:?}"
    );
    assert!(
        human.contains("removes external callers 1; stay: hidden callers 1"),
        "{human}"
    );
    assert!(!human.contains("removes every blocker"), "{human}");
    assert!(
        human.contains("  not established: that no caller turns this error into false"),
        "{human}"
    );
}

#[test]
fn a_started_codeunits_commit_ui_and_error_are_not_the_starters() {
    // F3 decision: effects beyond a background start run in another session,
    // so they are never the starter's own commits, UI or errors (the start
    // itself stays a BACKGROUND_TASK effect). The model's calls do not carry
    // the start's edge. LIMIT (discrimination proof, 2026-11-05): no
    // single-line break leaks it, because three independent layers keep the
    // edge out of the model's calls: its `Background` obligation (the join
    // reads `CallSite` ones only), no site key, and the first program edge
    // per key wins (the catalog call comes first). The test pins the answer.
    let starter = "codeunit 50115 \"Pw Starter\"\n{\n    Access = Internal;\n    local procedure Go()\n    \
                   var\n        S: Integer;\n    begin\n        StartSession(S, Codeunit::\"Pw Bg\");\n    \
                   end;\n}\n";
    let bg = "codeunit 50116 \"Pw Bg\"\n{\n    Access = Internal;\n    trigger OnRun()\n    begin\n        \
              Commit();\n        Message('x');\n        Error('y');\n    end;\n}\n";
    let w = ws(&[("S.al", starter), ("Bg.al", bg)]);
    for q in ["may-commit", "reaches-ui", "throws-error"] {
        let v = prove_json(w.path(), "Pw Starter::Go", q, true);
        assert_eq!(answer(&v), "no", "{q}: {v:#}");
        let v = prove_json(w.path(), "Pw Bg::OnRun", q, true);
        assert_eq!(answer(&v), "yes", "precondition: Bg itself does it ({q})");
    }
}

/// Output validation §8.2 (F53, c29): entries by kind are DISTINCT entries,
/// each counted once in its own kind, and under "established" when any of
/// its occurrences is. Hand-stated sets (an `OnAction` recorded as a page
/// action AND a page trigger; one entry both established and over a hub),
/// so the test does not depend on the walk producing the overlap.
///
/// DISCRIMINATION (2026-11-06): counting each word's own set (the old
/// `(k, s.len())` map for every question) gives page trigger 2 and a
/// via-hub page trigger: fails at "disjoint"; restored, passes.
#[test]
fn entries_by_kind_count_each_entry_once_in_its_own_kind() {
    use std::collections::{BTreeMap, BTreeSet};
    let mut words: BTreeMap<(bool, &'static str), BTreeSet<u32>> = BTreeMap::new();
    words.insert((false, "page action"), BTreeSet::from([1]));
    words.insert((false, "page trigger"), BTreeSet::from([1, 2]));
    words.insert((true, "page trigger"), BTreeSet::from([2]));
    words.insert((true, "event subscriber"), BTreeSet::from([3]));
    let got = super::entry_word_counts(super::CallersQuestion::InterceptErrors, words.clone());
    let want: BTreeMap<(bool, &'static str), usize> = BTreeMap::from([
        ((false, "page action"), 1),
        ((false, "page trigger"), 1),
        ((true, "event subscriber"), 1),
    ]);
    assert_eq!(got, want, "disjoint");
    assert_eq!(
        got.values().sum::<usize>(),
        3,
        "adds up to the distinct entries"
    );
    // Contexts overlap by design: each word keeps its own entries.
    let ctx = super::entry_word_counts(super::CallersQuestion::NonInteractive, words);
    assert_eq!(ctx[&(false, "page trigger")], 2);
}

/// Output validation V5, the semantic gate of §12.1 for prove (§7.5, F45):
/// two witnesses that share a tail of four hops print it once, under a
/// segment id, and each witness's hops come back through its segment: the
/// expanded human path has the JSON path's hops, one by one, each led by
/// that hop's routine display. Hand-stated workspace: two callers, each
/// with a pending `Modify`, call one four-hop chain down to `R`.
/// Discrimination (2026-11-06): the segment listing printing its run
/// without the first hop (`run[1..]` in `path_segments::segment`) fails at
/// the hop count (5 against 6); restored, it passes.
#[test]
fn shared_witness_tails_print_once_and_expand_to_every_hop() {
    let mid = cu(
        50130,
        "Pw Middle Dispatcher",
        "    procedure ForwardFirstStage()\n    begin\n        ForwardSecondStage();\n    end;\n\
         \n    local procedure ForwardSecondStage()\n    begin\n        ForwardThirdStage();\n    end;\n\
         \n    local procedure ForwardThirdStage()\n    begin\n        ForwardFourthStage();\n    end;\n\
         \n    local procedure ForwardFourthStage()\n    var\n        Target: Codeunit \"Pw Target\";\n    \
         begin\n        Target.R();\n    end;\n",
    );
    let caller = |id: u32, name: &str| {
        cu(
            id,
            name,
            "    local procedure P()\n    var\n        Rec: Record \"Pw Rec\";\n        \
             Mid: Codeunit \"Pw Middle Dispatcher\";\n    begin\n        Rec.Modify();\n        \
             Mid.ForwardFirstStage();\n    end;\n",
        )
    };
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", TARGET),
        ("Mid.al", &mid),
        ("C1.al", &caller(50131, "Pw First Caller")),
        ("C2.al", &caller(50132, "Pw Second Caller")),
    ]);
    let (v, human) = prove_both(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    let evidence = v["payload"]["result"]["evidence"].as_array().unwrap();
    assert!(evidence.len() >= 2, "precondition: two witnesses: {v:#}");
    assert!(
        human.contains("[segment S1: "),
        "the tail prints once: {human}"
    );
    assert!(
        human.contains(" → [S1] → "),
        "a later witness refers to it: {human}"
    );
    let expanded = crate::engine::path_segments::expand(&human);
    let paths: Vec<Vec<&str>> = expanded
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("path: "))
        .map(|p| p.split(crate::engine::path_segments::SEP).collect())
        .collect();
    assert_eq!(paths.len(), evidence.len(), "{expanded}");
    for (hops, e) in paths.iter().zip(evidence) {
        let json: Vec<&str> = e["path"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["display"].as_str().unwrap())
            .collect();
        assert_eq!(hops.len(), json.len(), "{hops:?} vs {json:?}");
        for (h, d) in hops.iter().zip(&json) {
            assert!(h.starts_with(d), "hop {h:?} is not {d:?}");
        }
    }
}

/// Round-2 G24: explain's "none found among <k> analyzed direct callers"
/// counts the direct callers the walk analyzed, not every ancestor. Hand-
/// stated: `R`'s one direct caller `Mid.M` is called by two more routines,
/// so the walk reaches three callers and one of them is direct.
/// Discrimination: see the commit (count every reached node instead of
/// those one hop up).
#[test]
fn the_analyzed_direct_callers_are_one_hop_up() {
    let mid = cu(
        50140,
        "Pw Mid",
        "    procedure M()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
         Target.R();\n    end;\n",
    );
    let up = |id: u32, name: &str| {
        cu(
            id,
            name,
            "    local procedure P()\n    var\n        Mid: Codeunit \"Pw Mid\";\n    begin\n        \
             Mid.M();\n    end;\n",
        )
    };
    let v = pending(&[
        ("Mid.al", &mid),
        ("U1.al", &up(50141, "Pw Up One")),
        ("U2.al", &up(50142, "Pw Up Two")),
    ]);
    let r = &v["payload"]["result"];
    assert!(
        r["cone"]["nodes"].as_u64().unwrap() >= 3,
        "precondition: the walk reaches more than the direct caller: {r:#}"
    );
    assert_eq!(r["directCallersAnalyzed"], 1, "{r:#}");
}

// ── Isolated events (engine limits B3) ─────────────────────────────────────
// `tests/fixtures/isolated-events` (its README states every case): a
// workspace with an isolated and a normal event, and a symbol-only dependency
// (`dep/SymbolReference.json`, packed into `.alpackages` here) with one of
// each. Each test answers through `alsem prove`'s own job.

/// The fixture's workspace in a temporary folder, with the dependency packed
/// as a symbol-only `.app`. The folder must outlive the use.
fn isolated_ws() -> (tempfile::TempDir, std::path::PathBuf) {
    use std::io::Write;
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/isolated-events");
    let t = tempfile::tempdir().unwrap();
    // A `.git` marker stops the package discovery's ancestor walk.
    std::fs::create_dir_all(t.path().join(".git")).unwrap();
    let ws = t.path().join("ws");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    for f in ["app.json", "src/Events.al"] {
        std::fs::copy(fixture.join("ws").join(f), ws.join(f)).unwrap();
    }
    let symbols = std::fs::read_to_string(fixture.join("dep/SymbolReference.json")).unwrap();
    let guid = "15015015-0000-4000-8000-0000000d0150";
    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><Package xmlns="http://schemas.microsoft.com/navx/2015/manifest"><App Id="{guid}" Name="Iso Dep" Publisher="probe" Version="1.0.0.0" Runtime="13.0" /></Package>"#
    );
    let mut bytes = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut bytes);
        let opts =
            zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
        zip.start_file("NavxManifest.xml", opts).unwrap();
        zip.write_all(manifest.as_bytes()).unwrap();
        zip.start_file("SymbolReference.json", opts).unwrap();
        zip.write_all(symbols.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    let mut out = vec![0u8; 40];
    out.extend_from_slice(bytes.get_ref());
    std::fs::create_dir_all(ws.join(".alpackages")).unwrap();
    std::fs::write(ws.join(".alpackages/probe_Iso Dep_1.0.0.0.app"), out).unwrap();
    (t, ws)
}

/// The precondition every isolated-events test states: the subscriber is
/// bound to its publisher (the walk crosses an event dispatch), so a missing
/// witness is the rule's absence, not a lost subscription.
fn assert_bound(v: &serde_json::Value) {
    assert!(
        v["payload"]["result"]["cone"]["nodes"]
            .as_u64()
            .is_some_and(|n| n >= 2),
        "precondition: the walk reaches the publisher above the subscriber: {v:#}"
    );
}

/// B3: a subscriber of a workspace isolated event (`[IntegrationEvent(false,
/// false, true)]`) has an intercepting caller: the isolated dispatch. Before
/// the fix the answer was a definite `no (every candidate decided)`.
///
/// Discrimination (recorded in the commit): drop the `is_isolated_publisher`
/// test in `eval_intercept_dispatch` -> `no`, fails; drop the source read in
/// `node_extract` (`publisher_isolated: false`) -> `no`, fails.
#[test]
fn a_subscriber_of_an_isolated_event_is_intercepted() {
    let (_t, ws) = isolated_ws();
    let (v, human) = prove_both(
        &ws,
        "Iso Subscriber::HandleIso",
        "callers-intercept-errors",
        true,
    );
    assert_bound(&v);
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert_eq!(kinds(&v), ["isolated-event"], "{v:#}");
    assert!(
        human.contains("isolated-event: isolated event Codeunit \"Iso Publisher\"::OnIsoEvent"),
        "{human}"
    );
    assert!(human.contains("has a write pending"), "{human}");
}

/// The control: a normal event's subscriber, with no trap above, is `no`; the
/// isolated rule does not fire on it.
#[test]
fn a_subscriber_of_a_normal_event_is_not_intercepted() {
    let (_t, ws) = isolated_ws();
    let (v, _) = prove_both(
        &ws,
        "Iso Subscriber::HandlePlain",
        "callers-intercept-errors",
        true,
    );
    assert_bound(&v);
    assert_eq!(answer(&v), "no", "{v:#}");
    assert!(kinds(&v).is_empty(), "{v:#}");
}

/// B3 on a symbol-only dependency publisher (`[BusinessEvent(False, True)]`
/// in its `SymbolReference.json`, as System's `OnCompanyOpenCompleted`): the
/// isolated flag reaches the graph from the symbols, and the publisher's
/// missing body facts do not block. The normal event of the same dependency
/// gives no `isolated-event` witness.
///
/// Discrimination (recorded in the commit): drop the ABI read in
/// `abi_ingest` (`publisher_isolated: false`) -> no witness, fails; send a
/// symbol-only publisher's dispatch through the body-facts lookup again ->
/// `unknown` with `order-unknown`, fails.
#[test]
fn a_subscriber_of_a_dependency_isolated_event_is_intercepted() {
    let (_t, ws) = isolated_ws();
    let (v, _) = prove_both(
        &ws,
        "Iso Subscriber::HandleDepIso",
        "callers-intercept-errors",
        true,
    );
    assert_bound(&v);
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert_eq!(kinds(&v), ["isolated-event"], "{v:#}");
    // The symbol-only publisher has no body facts; the dispatch needs none.
    assert!(!blocked(&v).contains(&"order-unknown".to_string()), "{v:#}");
    let (plain, _) = prove_both(
        &ws,
        "Iso Subscriber::HandleDepPlain",
        "callers-intercept-errors",
        true,
    );
    assert_bound(&plain);
    assert!(
        !kinds(&plain).contains(&"isolated-event".to_string()),
        "{plain:#}"
    );
}

/// r3 §7 R5 on an isolated event: `throws-error` on the subscriber says the
/// error does not escape the publisher, with the condition and the reason;
/// a normal event's subscriber keeps `not established`. Both for a workspace
/// and for a symbol-only dependency publisher, cross-app and `--single-app`.
/// Cross-app, the dependency publisher is a model row (read from its symbol
/// attributes); with `--single-app` it is not, and the event graph takes the
/// flag from the program node.
///
/// Discrimination (recorded in the commit): read no isolation in
/// `subscribed_publishers` -> `not established` for both isolated
/// subscribers, fails; leave the dependency symbol's `isolated` `None` in
/// `model::events` -> the `--single-app` dependency case fails.
#[test]
fn throws_error_says_whether_the_error_escapes_an_isolated_event() {
    let (_t, ws) = isolated_ws();
    for single_app in [false, true] {
        for (routine, publisher) in [
            (
                "Iso Subscriber::HandleIso",
                "Codeunit \"Iso Publisher\"::OnIsoEvent",
            ),
            // The dependency publisher's display differs by mode (a raw
            // object id with `--single-app`); its routine part does not.
            ("Iso Subscriber::HandleDepIso", "::OnDepIso"),
        ] {
            let (_, human) = prove_mode(&ws, routine, "throws-error", true, single_app);
            assert!(
                human.lines().any(|l| l.starts_with("  whether it escapes ")
                    && l.contains(&format!(
                        "{publisher}: no, unless the raising transaction has a write pending"
                    ))),
                "{routine} (single app: {single_app}): {human}"
            );
            assert!(
                !human.contains("not established"),
                "{routine} (single app: {single_app}): {human}"
            );
        }
        for routine in [
            "Iso Subscriber::HandlePlain",
            "Iso Subscriber::HandleDepPlain",
        ] {
            let (_, human) = prove_mode(&ws, routine, "throws-error", true, single_app);
            assert!(
                human.contains(": not established"),
                "{routine} (single app: {single_app}): {human}"
            );
            assert!(
                !human.contains("unless the raising transaction"),
                "{routine} (single app: {single_app}): {human}"
            );
        }
    }
}

/// A publisher declared in two `#if` arms, isolated only in the second (the
/// `#else`): some build isolates it, so the dispatch is a trap (the rule of
/// `model::events::parse_isolated`: isolated in any build). The two arms have
/// one signature, so the build keeps one node and merges the arms' event
/// facts (`build::EventFacts`); the survivor is the first, non-isolated arm.
///
/// Discrimination (recorded in the commit): in `EventFacts::union` take the
/// survivor's own flag instead of any arm's -> `no`, fails.
#[test]
fn an_event_isolated_in_one_if_arm_is_isolated() {
    let publisher = "codeunit 50150 \"Arm Publisher\"\n{\n    procedure Raise()\n    begin\n        \
                     OnArm();\n    end;\n\n#if SOME_UNDEFINED_SYMBOL\n    \
                     [IntegrationEvent(false, false)]\n    local procedure OnArm()\n    begin\n    \
                     end;\n#else\n    [IntegrationEvent(false, false, true)]\n    local procedure \
                     OnArm()\n    begin\n    end;\n#endif\n}\n";
    let subscriber = "codeunit 50151 \"Arm Subscriber\"\n{\n    \
                      [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Arm Publisher\", 'OnArm', \
                      '', false, false)]\n    local procedure HandleArm()\n    begin\n        \
                      Error('arm subscriber failed');\n    end;\n}\n";
    let w = ws(&[("Pub.al", publisher), ("Sub.al", subscriber)]);
    let (v, _) = prove_both(
        w.path(),
        "Arm Subscriber::HandleArm",
        "callers-intercept-errors",
        true,
    );
    assert_bound(&v);
    assert_eq!(answer(&v), "yes", "{v:#}");
    assert_eq!(kinds(&v), ["isolated-event"], "{v:#}");
}

/// ENG-382 (design §3.2): a GuiAllowed guard whose `GuiAllowed` reading is undecided (a
/// called `GuiAllowed()` or a parens-less read) is no guard (no cut): dropped as a declared
/// one is, but (review F) its line comes back, so the walk reads it as unrecognized; a
/// declared one's does not. Hand-stated rows: one reading on the guard's line, at each binding.
#[test]
fn an_undecided_gui_allowed_reading_is_no_guard() {
    use crate::engine::l5::test_support::{call_site, dummy_anchor, routine};
    use crate::engine::resident::guards::Guard;
    use crate::program::body::features::{PConditionReference, PlatformBinding};
    let guard = || Guard {
        kind: "if",
        text: "GuiAllowed".to_string(),
        line: 3,
    };
    let mut at3 = dummy_anchor();
    at3.start_line = 3;
    let called = |p: PlatformBinding| {
        let mut r = routine("r", "procedure");
        let mut cs = call_site("r/cs0", "GuiAllowed", Vec::new());
        cs.source_anchor = at3.clone();
        cs.platform = p;
        r.call_sites.push(cs);
        let (kept, undecided) = super::platform_gui_guards(&r, vec![guard()]);
        (kept.len(), undecided)
    };
    let read = |p: PlatformBinding| {
        let mut r = routine("r", "procedure");
        r.condition_references.push(PConditionReference {
            identifier: "guiallowed".to_string(),
            condition_kind: "if".to_string(),
            statement_anchor: at3.clone(),
            reference_anchor: at3.clone(),
            platform: p,
        });
        let (kept, undecided) = super::platform_gui_guards(&r, vec![guard()]);
        (kept.len(), undecided)
    };
    for (what, f) in [
        (
            "called",
            &called as &dyn Fn(PlatformBinding) -> (usize, Option<u32>),
        ),
        ("read", &read),
    ] {
        assert_eq!(
            f(PlatformBinding::Platform),
            (1, None),
            "{what}: precondition"
        );
        assert_eq!(f(PlatformBinding::Declared), (0, None), "{what}: declared");
        assert_eq!(
            f(PlatformBinding::Undecided),
            (0, Some(3)),
            "{what}: undecided"
        );
    }
}

/// ENG-949: the routine runs inside an insert whose site is a call (an XmlPort import, an insert
/// on a call's result), and a subscriber's write that names no table (IsolatedStorage, a RecordRef
/// on a table not known) counts as one that does. The operations themselves are the command test
/// `every_operation_that_may_open_a_write_transaction_against_both_readers`.
#[test]
fn a_write_at_a_call_or_with_no_table_to_name_is_pending() {
    let files = [
        (
            "Trig.al",
            "table 50126 \"Pw Trig\"\n{\n    fields { field(1; Key; Code[20]) { } field(2; F; Code[20]) \
             { trigger OnValidate() var T: Codeunit \"Pw Target\"; begin T.R(); end; } }\n    \
             trigger OnInsert() var T: Codeunit \"Pw Target\"; begin T.R(); end;\n}\n"
                .to_string(),
        ),
        (
            "Ports.al",
            "xmlport 50131 \"Pw In\" { schema { textelement(Root) { tableelement(T; \"Pw Trig\") \
             { fieldelement(K; T.Key) { } } } } }\nxmlport 50132 \"Pw Tmp\" { schema { \
             textelement(Root) { tableelement(T; \"Pw Trig\") { UseTemporary = true; \
             fieldelement(K; T.Key) { } } } } }\nxmlport 50133 \"Pw Log In\" { schema { \
             textelement(Root) { tableelement(L; \"Pw Log\") { fieldelement(K; L.Key) { } } } } \
             }\nxmlport 50134 \"Pw Mix\" { schema { textelement(Root) { tableelement(L; \"Pw Log\") \
             { fieldelement(K; L.Key) { } } tableelement(T; \"Pw Trig\") { UseTemporary = true; \
             fieldelement(K2; T.Key) { } } } } }\ntable 50127 \"Pw Log\" { fields { field(1; Key; \
             Code[20]) { } } }\n"
                .to_string(),
        ),
    ];
    let ask = |event: &str, sub: &str, body: &str| {
        let subs = cu(
            50125,
            "Pw Subs",
            &format!(
                "    [EventSubscriber({event}, false, false)]\n    local procedure H()\n    var\n        \
                 Ref: RecordRef;\n        N: Integer;\n        B: Boolean;\n    begin\n        {sub}\n    \
                 end;\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"C1\", 'OnGo', '', \
                 false, false)]\n    local procedure RunsR()\n    var\n        T: Codeunit \"Pw \
                 Target\";\n    begin\n        T.R();\n    end;\n"
            ),
        );
        let c = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    var\n        Trig: Record \"Pw Trig\";\n        T: Codeunit \"Pw Target\";\n        N: Integer;\n        B: Boolean;\n        InS: \
                 InStream;\n    begin\n        {body}\n    end;\n\n    local procedure GetTrig() \
                 Trig: Record \"Pw Trig\"\n    begin\n    end;\n\n    local procedure GetTmp() \
                 Trig: Record \"Pw Trig\" temporary\n    begin\n    end;\n\n    \
                 [InternalEvent(false)]\n    local procedure OnGo()\n    begin\n    end;\n\n    local procedure Kept()\n    begin\n        IsolatedStorage.Set('k', 'v');\n    end;\n\n    local procedure Saved()\n    begin\n        IsolatedStorage.Set('k', 'v');\n        Commit();\n    end;\n\n    local procedure Both(N: Integer; B: Boolean)\n    begin\n        Both2(N, B);\n    end;\n\n    local procedure Both2(N: Integer; B: Boolean)\n    var\n        Ref: RecordRef;\n        Ref2: RecordRef;\n    begin\n        Ref2.Open(N, B);\n        Ref2.Modify();\n        Ref.Open(N);\n        Ref.Modify();\n    end;\n\n    local procedure Doubt(N: Integer; B: Boolean)\n    var\n        Ref: RecordRef;\n    begin\n        Ref.Open(N, B);\n        Ref.Modify();\n    end;\n\n    local procedure Raise()\n    begin\n        OnGo();\n    end;\n"
            ),
        );
        let mut all: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
        all.extend([("S.al", subs.as_str()), ("C.al", c.as_str())]);
        pending(&all)
    };
    let go = "ObjectType::Codeunit, Codeunit::\"C1\", 'OnGo', ''";
    let bv = "ObjectType::Table, Database::\"Pw Trig\", 'OnBeforeValidateEvent', 'F'";
    let store = "IsolatedStorage.Set('k', 'v');";
    let v = "Trig.Validate(F, 'X');";
    for (event, sub, body, want) in [
        (go, "", "Xmlport.Import(Xmlport::\"Pw In\", InS);", "yes"),
        (go, "", "Xmlport.Import(Xmlport::\"Pw Tmp\", InS);", "no"),
        // ENG-955: the engine does not read whether a returned record is temporary.
        (go, "", "GetTrig().Insert(true);", "unknown"),
        (go, "", "GetTmp().Insert(true);", "unknown"),
        // The import's other table may have a row by then.
        (
            go,
            "",
            "Xmlport.Import(Xmlport::\"Pw Mix\", InS);",
            "unknown",
        ),
        (
            go,
            "",
            "Xmlport.Import(Xmlport::\"Pw Log In\", InS); T.R();",
            "yes",
        ),
        (
            go,
            "",
            "T.R(); Xmlport.Import(Xmlport::\"Pw Log In\", InS);",
            "no",
        ),
        // A called routine that may have committed its own write.
        (go, "", "Kept(); T.R();", "yes"),
        (go, "", "Saved(); T.R();", "unknown"),
        // The surely physical write counts, whichever of the two comes first, two calls down.
        (go, "", "Both(N, B); T.R();", "yes"),
        (go, "", "Doubt(N, B); T.R();", "unknown"),
        // Another subscriber of the event that leads to the routine.
        (go, "", "OnGo();", "no"),
        (go, store, "OnGo();", "yes"),
        (go, "Ref.Open(N); Ref.Rename('X');", "OnGo();", "yes"),
        (go, "Ref.Open(N, B); Ref.Rename('X');", "OnGo();", "unknown"),
        // A subscriber of the operation's own "before" event.
        (bv, "", v, "no"),
        (bv, store, v, "yes"),
        (bv, "Ref.Open(N); Ref.Rename('X');", v, "yes"),
        (bv, "Ref.Open(N, B); Ref.Rename('X');", v, "unknown"),
        (bv, "IsolatedStorage.Set('k', 'v'); Commit();", v, "no"),
        (bv, "Commit(); IsolatedStorage.Set('k', 'v');", v, "unknown"),
    ] {
        let a = ask(event, sub, body);
        assert_eq!(answer(&a), want, "{event} | {sub} | {body}: {a:#}");
    }
}

/// ENG-953: a loop runs a call again, and the called routine wrote after the routine asked about
/// ran in the pass before. Only ever `unknown` (a sure write too): what may undo it is not read.
#[test]
fn a_write_after_the_call_may_be_open_in_the_next_pass_of_a_loop_above() {
    let ask = |again: &str, mid: &str, top: &str, attr: &str| {
        let c = cu(
            50110,
            "C1",
            &format!(
                "    {attr}\n    local procedure Top(N: Integer; B: Boolean)\n    var\n        Two: Record \"Pw \
                 Rec\";\n    begin\n        {top}\n    end;\n\n    local procedure Mid(N: Integer; B: \
                 Boolean): Integer\n    var\n        T: Codeunit \"Pw Target\";\n    begin\n        {mid}\n    end;\n\n    local procedure Again(N: Integer; B: \
                 Boolean)\n    var\n        Two: Record \"Pw Rec\";\n        Tmp: Record \"Pw Rec\" \
                 temporary;\n        Ref: RecordRef;\n        T: Codeunit \"Pw Target\";\n    begin\n        \
                 {again}\n    end;\n\n    local procedure Write()\n    var\n        Two: Record \"Pw \
                 Rec\";\n    begin\n        Two.Modify();\n    end;\n\n    local procedure Only()\n    var\n        T: Codeunit \"Pw Target\";\n    begin\n        T.R();\n    end;\n\n    local procedure Save()\n    begin\n        Commit();\n    end;\n\n    local procedure Buf(var Any: Record \"Pw Rec\")\n    begin\n        Any.Modify();\n    end;\n"
            ),
        ) + "codeunit 50111 \"C2\" { trigger OnRun() var Two: Record \"Pw Rec\"; begin Two.Modify(); end; }\n";
        pending(&[("C.al", &c)])
    };
    let w = "T.R(); Two.Modify();";
    let again = "Again(N, B);";
    let looped = "repeat Mid(N, B); until Two.Next() = 0;";
    for (body, mid, top, want) in [
        (w, again, looped, "unknown"),
        (w, again, "while B do Mid(N, B);", "unknown"),
        (w, "repeat Again(N, B); until B;", "Mid(N, B);", "unknown"),
        // One pass only, or the write is not after it.
        (w, again, "Mid(N, B);", "no"),
        (w, again, "Mid(N, B); Mid(N, B);", "yes"),
        (w, again, "repeat until B; Mid(N, B);", "no"),
        ("T.R();", again, looped, "no"),
        ("T.R(); Tmp.Modify();", again, looped, "no"),
        ("T.R(); Buf(Tmp);", again, looped, "unknown"),
        // One call site above is met twice: from T.R(), where the write is two calls down (may be
        // on a temporary record), and from Again, where it is one call down.
        (
            "T.R(); Write();",
            "if B then T.R() else Again(N, B);",
            looped,
            "unknown",
        ),
        // Mid leaves with Again's write open when it came through Only, and with nothing open when
        // it came through Again, which commits: Top asks about each (`unknown` is the safe answer,
        // as Only's branch doesn't read that Commit).
        (
            "T.R(); Two.Modify(); Commit();",
            "if B then Only() else Again(N, B);",
            looped,
            "unknown",
        ),
        // The write is in a call, on a table not known, or in another frame.
        ("T.R(); Write();", again, looped, "unknown"),
        (
            "T.R(); IsolatedStorage.Set('k', 'v');",
            again,
            looped,
            "unknown",
        ),
        (
            "T.R(); Ref.Open(N, B); Ref.Modify();",
            again,
            looped,
            "unknown",
        ),
        ("T.R();", "Again(N, B); Write();", looped, "unknown"),
        // A Commit surely runs between them: after the write, or in the loop.
        ("T.R(); Two.Modify(); Commit();", again, looped, "no"),
        (
            "T.R(); Two.Modify(); if B then exit; Commit();",
            again,
            looped,
            "unknown",
        ),
        // Something there may end or undo it, or may write itself.
        ("T.R(); Two.Modify(); Save();", again, looped, "unknown"),
        (
            "T.R(); if B then begin Two.Modify(); Error('x'); end;",
            again,
            looped,
            "unknown",
        ),
        (
            "T.R(); Two.Modify(); Codeunit.Run(N);",
            again,
            looped,
            "unknown",
        ),
        ("T.R(); Codeunit.Run(N);", again, looped, "unknown"),
        ("T.R();", "Again(N, B); Codeunit.Run(N);", looped, "unknown"),
        (
            w,
            again,
            "repeat Mid(N, B); Codeunit.Run(N); until B;",
            "unknown",
        ),
        (w, "Again(N, B); Commit();", looped, "no"),
        (w, "Commit(); Again(N, B);", looped, "no"),
        (w, again, "repeat Mid(N, B); Commit(); until B;", "no"),
        (w, again, "repeat Commit(); Mid(N, B); until B;", "no"),
        // ENG-1078: an inner `for` reads its bounds once, so the Commit after it ends the write
        // (also past a `break` of that loop); an inner `while` runs its condition again first.
        (
            w,
            again,
            "repeat for N := Mid(N, B) to 3 do if B then break; Commit(); until B;",
            "no",
        ),
        (
            w,
            again,
            "repeat foreach N in Mid(N, B) do; Commit(); until B;",
            "no",
        ),
        (
            w,
            again,
            "repeat for N := Mid(N, B) to 3 do; until B;",
            "unknown",
        ),
        (
            w,
            again,
            "repeat while Mid(N, B) < 3 do; Commit(); until B;",
            "unknown",
        ),
        // One before the loop ends nothing for the second pass.
        (w, again, "Commit(); repeat Mid(N, B); until B;", "unknown"),
        (
            w,
            "Commit(); Again(N, B);",
            "Commit(); repeat Mid(N, B); until B;",
            "no",
        ),
        (
            w,
            again,
            "repeat Mid(N, B); if B then continue; Commit(); until B;",
            "unknown",
        ),
        // The write is in a branch the first pass took.
        (
            "if B then T.R() else Two.Modify();",
            again,
            looped,
            "unknown",
        ),
        // A checked run has its own transaction.
        ("T.R(); if Codeunit.Run(N) then;", again, looped, "no"),
        (
            "T.R(); if Codeunit.Run(Codeunit::\"C2\") then;",
            again,
            looped,
            "no",
        ),
        (
            "T.R(); Codeunit.Run(Codeunit::\"C2\");",
            again,
            looped,
            "unknown",
        ),
        (
            w,
            again,
            "repeat Mid(N, B); if B then Commit(); until B;",
            "unknown",
        ),
    ] {
        let a = ask(body, mid, top, "");
        assert_eq!(answer(&a), want, "{body} | {mid} | {top}: {a:#}");
        let why = "a write from an earlier pass may still be open";
        if want == "unknown" {
            assert!(a.to_string().contains(why), "{body} | {mid} | {top}: {a:#}");
        }
    }
    // A Commit that a caller's behavior may stop decides nothing.
    // With one pass there is no earlier one.
    let ignore = "[CommitBehavior(CommitBehavior::Ignore)]";
    let commits = "T.R(); Two.Modify(); Commit();";
    for (body, top, want) in [
        (commits, looped, "unknown"),
        (w, "repeat Mid(N, B); Commit(); until B;", "unknown"),
        (commits, "Mid(N, B);", "no"),
    ] {
        let a = ask(body, again, top, ignore);
        assert_eq!(answer(&a), want, "{body} | {top}: {a:#}");
        let why = a
            .to_string()
            .contains("a write from an earlier pass may still be open");
        assert_eq!(why, want == "unknown", "{body} | {top}: {a:#}");
    }
}

/// ENG-958: the write is in another routine that the same statement runs. ENG-953: the platform
/// is the loop (`DeleteAll`).
#[test]
fn another_routine_at_the_same_statement_may_leave_a_write_for_the_next_pass() {
    let line = ["OnDelete", "OnModify", "OnInsert"].map(|t| {
        format!(
            "    trigger {t}() var T: Codeunit \"Pw Target\"; L: Record \"Pw Rec\"; begin T.R(); L.Insert(); end;\n"
        )
    });
    let line = format!(
        "table 50150 \"Lp Line\"\n{{\n    fields {{ field(1; K; Integer) {{ }} field(2; V; Integer) {{ }} }}\n{}}}\n\
         xmlport 50151 \"Lp In\" {{ schema {{ textelement(Root) {{ tableelement(T; \"Lp Line\") {{ \
         \n#if LP_TEMP\nUseTemporary = true;\n#endif\nfieldelement(K; T.K) {{ }} }} }} }} }}\n",
        line.concat()
    );
    let line = line.as_str();
    // The trigger commits, and P's CommitBehavior stops that.
    let commits = line.replace("L.Insert();", "L.Insert(); Commit();");
    let commits = commits.as_str();
    let posts = "interface \"Lp Post\" { procedure Post(); }\nenum 50152 \"Lp Kind\" implements \"Lp \
                 Post\"\n{\n    value(0; A) { Implementation = \"Lp Post\" = \"Lp A\"; }\n    value(1; B) \
                 { Implementation = \"Lp Post\" = \"Lp B\"; }\n}\ncodeunit 50153 \"Lp A\" implements \"Lp \
                 Post\" { procedure Post() var T: Codeunit \"Pw Target\"; begin T.R(); end; \
                 }\ncodeunit 50154 \"Lp B\" implements \"Lp Post\" { procedure Post() var L: Record \
                 \"Pw Rec\"; begin L.Insert(); end; }\n";
    for (file, stmts, want) in [
        (posts, "H := K; H.Post();", "no"),
        (posts, "repeat H := K; H.Post(); until B;", "unknown"),
        (
            posts,
            "Commit(); repeat H := K; H.Post(); until B;",
            "unknown",
        ),
        (line, "Tmp.Delete(true);", "no"),
        // `unknown` for another reason: whether a call's result is temporary is not read
        // (ENG-955). With no loop, no earlier pass is named.
        (line, "GetTmp().Delete(true);", "unknown"),
        (
            line,
            "repeat GetTmp().Delete(true); until Tmp.Next() = 0;",
            "unknown",
        ),
        (line, "Tmp.DeleteAll(true);", "unknown"),
        (line, "Commit(); Tmp.DeleteAll(true);", "unknown"),
        (line, "Tmp.ModifyAll(V, 1, true);", "unknown"),
        (commits, "Tmp.DeleteAll(true);", "unknown"),
        (commits, "Tmp.Delete(true);", "no"),
        // An import runs OnInsert only for an element that is not temporary; one build's is not.
        (line, "Xmlport.Import(Xmlport::\"Lp In\", InS);", "unknown"),
    ] {
        let get = if file != posts {
            "\n    local procedure GetTmp() Tmp: Record \"Lp Line\" temporary\n    begin\n    end;\n"
        } else {
            ""
        };
        let attr = if file == commits {
            "[CommitBehavior(CommitBehavior::Ignore)]"
        } else {
            ""
        };
        let (tmp, post) = if file != posts {
            (
                "        Tmp: Record \"Lp Line\" temporary;\n        InS: InStream;\n",
                "",
            )
        } else {
            (
                "",
                "        H: Interface \"Lp Post\";\n        K: Enum \"Lp Kind\";\n        B: Boolean;\n",
            )
        };
        let c = cu(
            50110,
            "C1",
            &format!(
                "    {attr}\n    local procedure P()\n    var\n{tmp}{post}    begin\n        {stmts}\n    end;\n{get}"
            ),
        );
        let a = pending(&[("L.al", file), ("C.al", &c)]);
        assert_eq!(answer(&a), want, "{stmts}: {a:#}");
        let why = a
            .to_string()
            .contains("a write from an earlier pass may still be open");
        let again = want == "unknown" && stmts != "GetTmp().Delete(true);";
        assert_eq!(why, again, "{stmts}: {a:#}");
    }
}

/// ENG-953: a codeunit's own `OnRun` is the routine on the path, not another one that the same
/// `Codeunit.Run` runs: what it surely commits is not left open for the next pass.
#[test]
fn a_codeunit_run_in_a_loop_is_judged_by_its_own_on_run() {
    for (body, want) in [
        ("T.R(); L.Insert(); Commit();", "no"),
        ("T.R(); L.Insert();", "unknown"),
    ] {
        let job = format!(
            "codeunit 50155 \"Lp Job\"\n{{\n    trigger OnRun()\n    var\n        T: Codeunit \"Pw \
             Target\";\n        L: Record \"Pw Rec\";\n    begin\n        {body}\n    end;\n}}\n"
        );
        let c = cu(
            50110,
            "C1",
            "    local procedure P(B: Boolean)\n    begin\n        repeat Codeunit.Run(Codeunit::\"Lp \
             Job\"); until B;\n    end;\n",
        );
        let a = pending(&[("J.al", &job), ("C.al", &c)]);
        assert_eq!(answer(&a), want, "{body}: {a:#}");
    }
}
