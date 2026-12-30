//! Fixtures for the callers' context questions (agent-tasks design §6.8).
//! Each workspace is written as AL source and answered through `alsem
//! prove`'s own job (the driver builds the cross-app program, its sited graph
//! and the model), so a test pins the USE, not a helper.

#[path = "committing_calls_tests.rs"]
mod committing_calls;

/// ENG-1235: a server that runs for days must not grow with every question. Break: no limit in `keep`.
#[test]
fn the_store_of_sure_writes_stays_small() {
    let (store, most) = (super::SureWrites::default(), super::SureWrites::MOST);
    let key = |i: usize| (i.to_string(), "table".to_string());
    for i in 0..most {
        store.keep(key(i), i % 2 == 0);
    }
    assert_eq!(
        store.get(&key(0)),
        Some(true),
        "nothing goes before it is full"
    );
    store.keep(key(most), false);
    assert_eq!(store.map().len(), 1, "it starts anew");
    assert_eq!(store.get(&key(most)), Some(false), "with the newest entry");
}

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
    prove_sliced(ws, routine, question, no_deps, single_app, None)
}

fn prove_sliced(
    ws: &std::path::Path,
    routine: &str,
    question: &str,
    no_deps: bool,
    single_app: bool,
    slice: Option<crate::engine::l5::prove_slice::SliceRequest>,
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
        slice,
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

/// ENG-1090: `Fill` exits for the stored record it is handed, so its own write is not pending in R. The
/// caller goes on after that `exit`, so what the caller wrote before the call still is.
#[test]
fn a_callee_that_exits_for_a_stored_record_leaves_the_callers_write_pending() {
    let exits = "        if not X.IsTemporary() then\n            exit;\n";
    for (own, guard, want) in [
        ("        Rec.Modify();\n", exits, "yes"),
        ("", exits, "no"),
        ("", "", "yes"),
    ] {
        let c = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    var\n        Rec: Record \"Pw Rec\";\n        Target: \
                 Codeunit \"Pw Target\";\n    begin\n{own}        Fill(Rec);\n        \
                 Target.R();\n    end;\n\n    local procedure Fill(var X: Record \"Pw Rec\")\n    \
                 begin\n{guard}        X.Insert();\n    end;\n"
            ),
        );
        let v = pending(&[("C.al", &c)]);
        assert_eq!(answer(&v), want, "{own:?} {guard:?}: {v:#}");
    }
}

/// ENG-1090: behind such a guard the write is on a temporary record, so it leaves no doubt either, in the
/// routine itself (`Merge` is called from inside it) or in a caller that goes on after it (`After`).
#[test]
fn a_guarded_write_leaves_no_doubt_about_the_record_handed_over() {
    for (guard, doubts) in [
        ("exit", 0),
        ("Error('stored')", 0),
        ("Message('stored')", 1),
    ] {
        let line = cu(
            50110,
            "Pw Line",
            &format!(
                "    internal procedure Take(var X: Record \"Pw Rec\")\n    begin\n        Drop(X);\n    \
                 end;\n\n    internal procedure Drop(var X: Record \"Pw Rec\")\n    begin\n        \
                 if not X.IsTemporary() then\n            {guard};\n        X.Delete();\n        \
                 Merge();\n    end;\n\n    procedure Merge()\n    begin\n    end;\n\n    \
                 procedure After()\n    begin\n    end;\n"
            ),
        );
        let mail = cu(
            50111,
            "Pw Mail",
            "    procedure Body()\n    var\n        Buffer: Record \"Pw Rec\" temporary;\n        \
             Line: Codeunit \"Pw Line\";\n    begin\n        Line.Take(Buffer);\n        \
             Line.After();\n    end;\n",
        );
        let w = ws(&[("Rec.al", TABLE), ("Line.al", &line), ("Mail.al", &mail)]);
        for routine in ["Pw Line::Merge", "Pw Line::After"] {
            let v = prove_json(w.path(), routine, "callers-have-pending-writes", false);
            let n = v["payload"]["result"]["blockedByCounts"]["effects-incomplete"].as_u64();
            assert_eq!(n.unwrap_or(0), doubts, "{guard} {routine}: {v:#}");
        }
    }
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

/// Base App's workflow dispatcher with one branch, which writes.
const WORKFLOW: &str = r#"table 50127 "Workflow Step Instance"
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

/// ENG-942, ENG-762: a table event's subscriber writes only through a branch of the workflow
/// dispatcher. That rules out `no`, on a variable, on a call's result (whose operation id is not
/// its statement site's) and in the operation's own trigger alike, and it is no witness.
#[test]
fn a_table_events_subscriber_that_writes_through_the_workflow_dispatcher() {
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
    let stored = WORKFLOW.replace("Other.Modify();", "IsolatedStorage.Set('k', 'v');");
    assert_ne!(stored, WORKFLOW);
    for handling in [WORKFLOW, stored.as_str()] {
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

/// ENG-762: a codeunit run before the call writes only through the workflow dispatcher. An
/// unchecked run leaves that write open; a checked one commits it or rolls it back.
#[test]
fn a_checked_run_leaves_no_write_of_the_workflow_dispatcher_open() {
    let runs = "codeunit 50125 \"Pw Runs\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
                Handling: Codeunit \"Workflow Response Handling\";\n        StepInstance: Record \
                \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        \
                Handling.ExecuteResponse(V, StepInstance, V);\n    end;\n}\n";
    for (run, open) in [
        ("Codeunit.Run(Codeunit::\"Pw Runs\");", true),
        ("if Codeunit.Run(Codeunit::\"Pw Runs\") then;", false),
    ] {
        let c = caller(
            50110,
            "C1",
            "",
            &format!("        {run}\n        Target.R();"),
        );
        let w = ws(&[
            ("Rec.al", TABLE),
            ("Target.al", TARGET),
            ("Runs.al", runs),
            ("H.al", WORKFLOW),
            ("C.al", &c),
        ]);
        as_base_app(w.path());
        let v = prove_json(
            w.path(),
            "Pw Target::R",
            "callers-have-pending-writes",
            true,
        );
        let by_arm = blocked(&v).iter().any(|k| k == "configured-dispatch");
        assert_eq!(by_arm, open, "{run}: {v:#}");
        assert_eq!(
            answer(&v),
            if open { "unknown" } else { "no" },
            "{run}: {v:#}"
        );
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
        // ENG-78: in another build it writes again after its Commit.
        (
            bv,
            "Other.Modify(); Commit(); if (Rec.Key = 'Z'\n#if X\nor Other.Modify()\n#endif\n) then exit;",
            validate,
            false,
            "unknown",
        ),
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
    // One caller hands over a temporary record, the other a stored one.
    let mixed = "Take(Two);\n    end;\n\n    local procedure P3()\n    var\n        \
                 Kept: Record \"Pw Two\";\n    begin\n        Take(Kept);\n    end;\n\n    \
                 local procedure Take(var Row: Record \"Pw Two\")\n    begin\n        \
                 Row.Validate(\"Long/event/Field\", 'X')";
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
        // ENG-1074: leaves at once if the record is temporary, which the operation does not say.
        (
            "",
            "if Rec.IsTemporary() then exit; Other.Modify();",
            mixed,
            "may not run",
        ),
        (ignore, commits, validate, "may commit"),
        ("", commits, &under, "under the CommitBehavior::Ignore of"),
        ("", checked, &under, "under the CommitBehavior::Ignore of"),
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

/// ENG-322: R runs in a page's code, and `C1::P` opens the page with `open`, inside a TryFunction
/// whose result is used (`trapped`) or not. The answer for R with `--no-dependents`.
fn opened(page: &str, open: &str, trapped: bool) -> (String, Vec<String>, serde_json::Value) {
    let attr = if trapped { "    [TryFunction]\n" } else { "" };
    let call = if trapped {
        "if Show() then;"
    } else {
        "Show();"
    };
    let c = cu(
        50110,
        "C1",
        &format!(
            "    local procedure P()\n    begin\n        {call}\n    end;\n\n{attr}    local procedure Show()\n    \
             var\n        Pg: Page \"Pw Page\";\n        PageId: Integer;\n    begin\n        {open}\n    end;\n"
        ),
    );
    let (v, _) = intercept(&[("Page.al", page), ("C.al", &c)], true);
    (answer(&v).to_string(), blocked(&v), v)
}

/// `Pw Page` whose trigger `head` calls R.
fn page_with(head: &str) -> String {
    format!(
        "page 50121 \"Pw Page\"\n{{\n    SourceTable = \"Pw Rec\";\n    trigger {head}\n    var\n        \
         Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}}\n"
    )
}

/// What the tests say of a `no` past a page: it is about a user in the client.
fn for_the_client(v: &serde_json::Value) -> bool {
    v["payload"]["result"]["clientUserOnly"] == true
}

/// ENG-322: which page errors the code that opens the page gets, as measured in the web client:
/// `(page, open, the answer with a trap around the call, without one)`.
#[test]
fn an_error_of_a_page_goes_where_it_goes_in_the_client() {
    let own = page_with("OnOpenPage()");
    let base = "page 50121 \"Pw Page\"\n{\n}\n";
    let extension = |page: &str| {
        let text = page.replace(
            "page 50121 \"Pw Page\"\n{\n    SourceTable = \"Pw Rec\";",
            "pageextension 50123 \"Pw Ext\" extends \"Pw Page\"\n{",
        );
        assert!(
            text.starts_with("pageextension"),
            "precondition: the page became an extension"
        );
        text + base
    };
    let member = |area: &str, head: &str| {
        format!(
            "page 50121 \"Pw Page\"\n{{\n    {area}\n            {{\n                trigger {head}\n                \
             var\n                    Target: Codeunit \"Pw Target\";\n                begin\n                    \
             Target.R();\n                end;\n            }}\n        }}\n    }}\n}}\n"
        )
    };
    let action = member(
        "actions\n    {\n        area(Processing)\n        {\n            action(Go)",
        "OnAction()",
    );
    let field = member(
        "layout\n    {\n        area(Content)\n        {\n            field(F; 1)",
        "OnDrillDown()",
    );
    let part = |head: &str| {
        page_with(head).replace("50121 \"Pw Page\"", "50122 \"Pw Part\"")
            + "page 50121 \"Pw Page\"\n{\n    layout\n    {\n        area(Content)\n        {\n            \
               part(P; \"Pw Part\") { }\n        }\n    }\n}\n"
    };
    let run_object = "page 50121 \"Pw Page\"\n{\n    actions\n    {\n        area(Processing)\n        {\n            \
                      action(Go) { RunObject = codeunit \"Pw Run\"; }\n        }\n    }\n}\n\
                      codeunit 50124 \"Pw Run\"\n{\n    Access = Internal;\n    trigger OnRun()\n    var\n        \
                      Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}\n"
        .to_string();
    let close = "OnQueryClosePage(CloseAction: Action): Boolean";
    let (modal, run) = ("Pg.RunModal();", "Pg.Run();");
    for (page, open, trapped, free) in [
        (own.clone(), modal, "yes", "no"),
        (
            own.clone(),
            "Page.RunModal(Page::\"Pw Page\");",
            "yes",
            "no",
        ),
        (own.clone(), run, "no", "no"),
        (own.clone(), "Page.Run(Page::\"Pw Page\");", "no", "no"),
        (extension(&own), modal, "yes", "no"),
        (extension(&own), run, "no", "no"),
        (page_with("OnInit()"), modal, "yes", "no"),
        (page_with("OnInit()"), run, "yes", "no"),
        (page_with("OnAfterGetRecord()"), modal, "no", "no"),
        (page_with("OnClosePage()"), modal, "no", "no"),
        (page_with(close), modal, "no", "no"),
        (action, modal, "no", "no"),
        (run_object, modal, "no", "no"),
        (part("OnOpenPage()"), modal, "no", "no"),
        // ENG-1097: steps of the user.
        (page_with("OnAfterGetCurrRecord()"), modal, "no", "no"),
        (field, modal, "no", "no"),
        (
            extension(&page_with("OnAfterGetRecord()")),
            modal,
            "no",
            "no",
        ),
        // Not judged yet.
        (
            page_with("OnInsertRecord(BelowxRec: Boolean): Boolean"),
            modal,
            "unknown",
            "unknown",
        ),
        (part("OnInit()"), modal, "unknown", "unknown"),
    ] {
        for (trap, want) in [(true, trapped), (false, free)] {
            let (a, why, v) = opened(&page, open, trap);
            assert_eq!(a, want, "trap {trap}: {open} {page}: {v:#}");
            assert_eq!(for_the_client(&v), want == "no", "{open} {page}: {v:#}");
            if want == "yes" {
                assert_eq!(kinds(&v), ["catch-and-return-false"], "{open}: {v:#}");
            } else {
                assert!(kinds(&v).is_empty(), "{open} {page}: {v:#}");
            }
            if want == "unknown" {
                assert_eq!(why, ["client-not-judged"], "{open} {page}: {v:#}");
            }
        }
    }
    for (open, want) in [
        ("asserterror Pg.RunModal();", "yes"),
        // Measured in a test session, where alone there is an `asserterror`.
        ("asserterror Pg.Run();", "yes"),
    ] {
        let (a, _, v) = opened(&own, open, false);
        assert_eq!(a, want, "{open}: {v:#}");
    }
}

/// ENG-1092 with ENG-322: R runs in a subscriber that exits first thing for a temporary record, and a
/// page inserts the record while it opens. The code around `RunModal` gets R's error only where the
/// record is stored. Break: without `exits_for_its_record` the second answer is `yes`.
#[test]
fn an_opening_page_that_inserts_a_temporary_record_runs_no_guarded_subscriber() {
    let sub = "codeunit 50125 \"Pw Sub\"\n{\n    [EventSubscriber(ObjectType::Table, Database::\"Pw Rec\", \
               'OnAfterInsertEvent', '', false, false)]\n    local procedure AfterInsert(var Rec: Record \
               \"Pw Rec\"; RunTrigger: Boolean)\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
               if Rec.IsTemporary() then\n            exit;\n        Target.R();\n    end;\n}\n";
    let answers = ["Row", "TempRow"].map(|record| {
        let page = format!(
            "page 50121 \"Pw Page\"\n{{\n    trigger OnOpenPage()\n    var\n        Row: Record \"Pw \
             Rec\";\n        TempRow: Record \"Pw Rec\" temporary;\n    begin\n        Fill({record});\n    \
             end;\n\n    local procedure Fill(var Line: Record \"Pw Rec\" temporary)\n    begin\n        \
             Line.Insert();\n    end;\n}}\n{sub}"
        );
        opened(&page, "Pg.RunModal();", true).0
    });
    assert_eq!(answers, ["yes", "no"]);
}

/// ENG-322: page code never takes a `yes` away that a trap outside the page gives, and with no trap
/// anywhere it never makes one, judged or not. A former `no` may become `yes` only
/// with a trap around the page: that is the fix (`an_error_of_a_page_goes_where_it_goes_in_the_client`).
#[test]
fn page_code_neither_takes_a_yes_nor_makes_one() {
    for head in [
        "OnOpenPage()",
        "OnInit()",
        "OnAfterGetRecord()",
        "OnAfterGetCurrRecord()",
        "OnNewRecord(BelowxRec: Boolean)",
    ] {
        for open in ["Pg.RunModal();", "Pg.Run();"] {
            for trap in [true, false] {
                let call = if trap { "if Try() then;" } else { "Try();" };
                let attr = if trap { "    [TryFunction]\n" } else { "" };
                let c = cu(
                    50110,
                    "C1",
                    &format!(
                        "    local procedure P()\n    var\n        Pg: Page \"Pw Page\";\n    begin\n        \
                         {open}\n        {call}\n    end;\n\n{attr}    local procedure Try()\n    var\n        \
                         Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n"
                    ),
                );
                for no_deps in [true, false] {
                    let (v, _) = intercept(&[("Page.al", &page_with(head)), ("C.al", &c)], no_deps);
                    assert_eq!(
                        answer(&v) == "yes",
                        trap,
                        "{head} {open} trap {trap} {no_deps}: {v:#}"
                    );
                }
            }
        }
    }
}

/// Page code `alsem` does not judge and a page chosen at run time are counted as two kinds of reason,
/// each in its own words also where the default text lists no details.
#[test]
fn an_unjudged_trigger_is_counted_apart_from_an_unresolved_order() {
    let page = page_with("OnOpenPage()").replace(
        "    trigger OnOpenPage()",
        "    trigger OnModifyRecord(): Boolean\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
         Target.R();\n    end;\n\n    trigger OnOpenPage()",
    );
    assert_eq!(
        page.matches("Target.R();").count(),
        2,
        "precondition: {page}"
    );
    let c = "codeunit 50110 \"C1\"\n{\n    local procedure P()\n    begin\n        if Show() then;\n    end;\n\n    \
             [TryFunction]\n    local procedure Show()\n    var\n        PageId: Integer;\n    begin\n        \
             Page.RunModal(PageId);\n    end;\n}\n";
    let (v, human) = intercept(&[("Page.al", &page), ("C.al", c)], true);
    assert_eq!(answer(&v), "unknown", "{v:#}");
    assert_eq!(
        v["payload"]["result"]["blockedByCounts"],
        serde_json::json!({"client-not-judged": 1, "order-unknown": 1}),
        "{v:#}"
    );
    let line = human.lines().find(|l| l.contains("answer:")).unwrap();
    for part in ["not judged by alsem yet 1", "order not resolved 1"] {
        assert!(line.contains(part), "{part}: {human}");
    }
}

/// `Pw Page` whose trigger `head` calls R, with `code` beside it.
fn page_plus(head: &str, code: &str) -> String {
    let page = page_with(head);
    format!("{}{code}}}\n", page.strip_suffix("}\n").unwrap())
}

/// A page's `OnOpenPage` that calls `call`, in a trap or not, and `call` as a TryFunction or not.
fn trapped_call(call: &str, trap: bool) -> String {
    let attr = if trap { "    [TryFunction]\n" } else { "" };
    let run = if trap { "if Again() then;" } else { "Again();" };
    format!(
        "    trigger OnOpenPage()\n    begin\n        {run}\n    end;\n\n{attr}    local procedure Again()\n    \
         begin\n        {call}\n    end;\n"
    )
}

/// ENG-1097: the client runs a page's reading and closing triggers only after the code that called
/// `Update` or `Close` has ended (web client, 2026-12-25), so no trap around the call gets their errors.
#[test]
fn a_trap_around_a_refresh_or_a_close_gets_no_error_of_a_page_trigger() {
    // `T`, which runs `call`, called by `P` in the trap `trap`; a checked run goes by a codeunit.
    let trapped = |trap: &str, vars: &str, call: &str| {
        let (attr, run) = match trap {
            "TryFunction" => ("    [TryFunction]\n", "if T() then;"),
            "Collect" => ("    [ErrorBehavior(ErrorBehavior::Collect)]\n", "T();"),
            "asserterror" => ("", "asserterror T();"),
            _ => ("", "T();"),
        };
        format!(
            "    procedure P()\n    begin\n        {run}\n    end;\n\n{attr}    procedure T()\n    {vars}begin\n        {call}\n    \
             end;\n"
        )
    };
    let pg = "var\n        Pg: Page \"Pw Page\";\n    ";
    let checked = cu(
        50111,
        "Runner",
        &format!("    trigger OnRun()\n    {pg}begin\n        Pg.T();\n    end;\n"),
    ) + &cu(
        50112,
        "Starter",
        "    local procedure S()\n    begin\n        if Codeunit.Run(Codeunit::Runner) then;\n    end;\n",
    );
    let mut wrong = Vec::new();
    for (head, call) in [
        ("OnAfterGetRecord()", "Update(false);"),
        ("OnAfterGetCurrRecord()", "Update(true);"),
        ("OnClosePage()", "Close();"),
        ("OnQueryClosePage(How: Action) Ok: Boolean", "Close();"),
    ] {
        let here = format!("CurrPage.{call}");
        for trap in ["TryFunction", "Collect", "asserterror", "Codeunit.Run"] {
            let runner = if trap == "Codeunit.Run" {
                &*checked
            } else {
                ""
            };
            let forms = [
                (
                    "the page itself",
                    page_plus(head, &trapped(trap, "", &here)) + runner,
                ),
                (
                    "a part of the page",
                    format!("page 50122 \"Pw Part\"\n{{\n{}}}\n", trapped(trap, "", &here))
                        + &page_with(head).replacen(
                            "    trigger",
                            "    layout\n    {\n        area(Content)\n        {\n            part(P; \"Pw Part\") { }\n        \
                             }\n    }\n    trigger",
                            1,
                        ),
                ),
                (
                    "a page variable",
                    page_with(head) + &cu(50110, "C1", &trapped(trap, pg, &format!("Pg.{call}"))),
                ),
            ];
            for (form, files) in forms {
                let (v, _) = intercept(&[("Page.al", &files)], true);
                if answer(&v) != "no" || !kinds(&v).is_empty() {
                    wrong.push(format!("{head} | {form} | {trap}: {}", answer(&v)));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Such a `no` assumes nothing: a public procedure that refreshes is no way in either.
    let target = TARGET.replace("    procedure R()", "    internal procedure R()");
    let public = "    procedure Refresh()\n    begin\n        CurrPage.Update(false);\n    end;\n";
    let page = page_plus("OnAfterGetRecord()", public);
    let w = ws(&[("Target.al", &target), ("Page.al", &page)]);
    let (v, human) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", false);
    assert_eq!(answer(&v), "no", "{v:#}");
    assert!(
        human.contains("answer: no (every candidate decided) — "),
        "{human}"
    );
}

/// Opens `Pw Page` and collects errors.
const COLLECTING_OPENER: &str = "codeunit 50144 \"Pw Opener\"\n{\n    [ErrorBehavior(ErrorBehavior::Collect)]\n    procedure Open()\n    begin\n        Page.RunModal(Page::\"Pw Page\");\n    end;\n}\n";

/// ENG-1122: who opened the page decides about an error that can be collected, and only about that one.
/// Measured in the web client (BC 28.0, 2026-12-25): a collecting opener gets it from any trigger of
/// the page, also past a trap; a plain error goes to the user.
#[test]
fn a_collecting_opener_gets_an_error_of_page_code_that_can_be_collected() {
    let target = |body: &str| {
        cu(
            50101,
            "Pw Target",
            &format!(
                "    procedure R()\n    var\n        Info: ErrorInfo;\n    begin\n        {body}\n    end;\n"
            ),
        )
    };
    let own = page_with("OnAfterGetRecord()");
    let opener = |attribute: &str, body: &str, more: &str| {
        format!(
            "codeunit 50144 \"Pw Opener\"\n{{\n    {attribute}\n    procedure Open()\n    var\n        Nr: Integer;\n    begin\n        {body}\n    end;\n{more}}}\n"
        )
    };
    let collect = "[ErrorBehavior(ErrorBehavior::Collect)]";
    let run = "Page.RunModal(Page::\"Pw Page\");";
    let deeper = |body: &str| {
        format!(
            "\n    [TryFunction]\n    procedure Deeper()\n    begin\n        {body}\n    end;\n"
        )
    };
    let host = |body: &str| format!("page 50141 \"Pw Host\"\n{{\n    {body}\n}}\n");
    let open_host = opener(collect, "Page.RunModal(Page::\"Pw Host\");", "");
    let action = |what: &str| {
        host(&format!(
            "actions {{ area(Processing) {{ action(Go) {{ {what} }} }} }}"
        ))
    };
    let in_action = action("trigger OnAction() begin Page.Run(Page::\"Pw Page\"); end;");
    // The lookup page declares no run trigger.
    let by_table = opener(collect, "Page.RunModal(0, Look);", "")
        .replace("Nr: Integer;", "Look: Record \"Pw Look\";")
        + "table 50123 \"Pw Look\"\n{\n    LookupPageId = \"Pw Page\";\n    fields\n    {\n        field(1; K; Code[10]) { }\n    }\n}\n";
    let on_run = "codeunit 50145 \"Pw Runs\"\n{\n    trigger OnRun()\n    begin\n        Page.RunModal(Page::\"Pw Page\");\n    end;\n}\n";
    let mut wrong = Vec::new();
    for (what, more, want) in [
        ("nobody", String::new(), "no"),
        ("a plain procedure", opener("", run, ""), "no"),
        ("a collecting one", opener(collect, run, ""), "Open"),
        (
            "below a TryFunction",
            opener(collect, "if Deeper() then;", &deeper(run)),
            "Open",
        ),
        // Not measured: the page may open while the procedure still runs, behind a dialog say.
        (
            "Page.Run",
            opener(collect, "Page.Run(Page::\"Pw Page\");", ""),
            "Open",
        ),
        (
            "Page.Run deeper",
            opener(
                collect,
                "if Deeper() then;",
                &deeper("Page.Run(Page::\"Pw Page\");"),
            ),
            "Open",
        ),
        (
            "as a part",
            open_host.clone() + &host("layout { area(Content) { part(P; \"Pw Page\") { } } }"),
            "Open",
        ),
        (
            "in the background",
            opener(collect, "StartSession(Nr, Codeunit::\"Pw Runs\");", "") + on_run,
            "no",
        ),
        (
            "in the background, by a number",
            opener(collect, "StartSession(Nr, Nr);", "") + on_run,
            "no",
        ),
    ] {
        for (error, can) in [("Error(Info);", true), ("Error('Stop');", false)] {
            let w = ws(&[
                ("Rec.al", TABLE),
                ("Target.al", &target(error)),
                ("Page.al", &own),
                ("More.al", &more),
            ]);
            let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
            let first = &v["payload"]["result"]["blockedBy"][0];
            let detail = first["detail"].as_str().unwrap_or("");
            let right = if can && want != "no" {
                answer(&v) == "unknown"
                    && first["kind"] == "error-may-be-collected"
                    && detail.contains(want)
            } else {
                // Nobody who collects leads to the page: no condition either.
                let kinds = &v["payload"]["result"]["assumedUnseenCode"]["kinds"];
                answer(&v) == "no" && kinds["collects-errors-further-up"].is_null()
            };
            if !right {
                wrong.push(format!(
                    "{what}, {error}: {}, not {want}: {detail}",
                    answer(&v)
                ));
            }
        }
    }
    // A lookup page whose own code runs only when the user does something.
    let act = "page 50121 \"Pw Page\"\n{\n    SourceTable = \"Pw Rec\";\n    actions\n    {\n        area(Processing)\n        {\n            action(Go)\n            {\n                trigger OnAction()\n                var\n                    Target: Codeunit \"Pw Target\";\n                begin\n                    Target.R();\n                end;\n            }\n        }\n    }\n}\n";
    for (error, want) in [("Error(Info);", "unknown"), ("Error('Stop');", "no")] {
        let w = ws(&[
            ("Rec.al", TABLE),
            ("Target.al", &target(error)),
            ("Page.al", act),
            ("More.al", &by_table),
        ]);
        let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
        if answer(&v) != want {
            wrong.push(format!(
                "a lookup page, {error}: {}, not {want}",
                answer(&v)
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    // `Page.Run` hands on no error of `OnOpenPage`, but it may still be collected.
    for (more, want) in [
        // Past the user's step in another page: `no`, and the condition names the procedure.
        (open_host + &in_action, "no"),
        (
            opener(collect, "Page.Run(Page::\"Pw Page\");", ""),
            "unknown",
        ),
        (opener("", "Page.Run(Page::\"Pw Page\");", ""), "no"),
    ] {
        let w = ws(&[
            ("Rec.al", TABLE),
            ("Target.al", &target("Error(Info);")),
            ("Page.al", &page_with("OnOpenPage()")),
            ("More.al", &more),
        ]);
        let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
        assert_eq!(answer(&v), want, "OnOpenPage, {more}: {v}");
    }
}

/// What a row of [`who_opened_the_page_decides_only_where_no_user_step_lies_between`] expects.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Opens {
    /// The collecting procedure opens the page itself: `unknown`, named.
    Itself,
    /// Only past a user's step or a call that is not known: `no`, and this many procedures in the condition.
    Further(u64),
    /// As [`Self::Further`], for a trigger judged since ENG-1097: `unknown`, nobody named.
    NotJudged,
}

/// ENG-1122: an error that can be collected goes to a collecting procedure that opened the page. Where
/// the user went on from a page in between, the answer keeps its `no` and names that procedure.
#[test]
fn who_opened_the_page_decides_only_where_no_user_step_lies_between() {
    use Opens::{Further, Itself, NotJudged};
    const COLLECT: &str = "[ErrorBehavior(ErrorBehavior::Collect)]";
    let target = |error: &str| {
        cu(
            50101,
            "Pw Target",
            &format!(
                "    procedure R()\n    var\n        Info: ErrorInfo;\n    begin\n        {error}\n    end;\n"
            ),
        )
    };
    let proc = |attribute: &str, name: &str, body: &str| {
        format!(
            "    {attribute}\n    procedure {name}()\n    var\n        Nr: Integer;\n        Has: Record \"Pw Has\";\n    begin\n        {body}\n    end;\n\n"
        )
    };
    let opener = |body: &str| {
        format!(
            "codeunit 50144 \"Pw Opener\"\n{{\n{}}}\n",
            proc(COLLECT, "Open", body)
        )
    };
    let run = "Page.RunModal(Page::\"Pw Page\");";
    let run_host = "Page.RunModal(Page::\"Pw Host\");";
    let host = |body: &str| {
        format!("page 50141 \"Pw Host\"\n{{\n    SourceTable = \"Pw Has\";\n    {body}\n}}\n")
    };
    // A trigger of the page in between that opens the page.
    let host_trigger = |head: &str, code: &str| {
        let gives = if head.contains("Boolean") {
            " exit(true);"
        } else {
            ""
        };
        host(&format!(
            "trigger {head}\n    var\n        Has: Record \"Pw Has\";\n    begin\n        {code}{gives}\n    end;"
        ))
    };
    let host_action = |what: &str| {
        host(&format!(
            "actions {{ area(Processing) {{ action(Go) {{ {what} }} }} }}"
        ))
    };
    let button = host_action("RunObject = page \"Pw Page\";");
    // `on_insert`: what the table's own trigger does.
    let has = |on_insert: &str| {
        format!(
            "table 50125 \"Pw Has\"\n{{\n    fields\n    {{\n        field(1; K; Code[10]) {{ }}\n    }}\n    trigger OnInsert()\n    begin\n        {on_insert}\n    end;\n}}\n"
        )
    };
    let report = |request: &str, code: &str| {
        format!(
            "report 50146 \"Pw Asks\"\n{{\n    requestpage\n    {{\n        {request}\n    }}\n{code}}}\n"
        )
    };
    let asks = opener("Report.RunModal(Report::\"Pw Asks\");");
    let on_run = |body: &str| {
        format!(
            "codeunit 50145 \"Pw Runs\"\n{{\n    trigger OnRun()\n    begin\n        {body}\n    end;\n}}\n"
        )
    };
    let subscriber = |object: &str, event: &str, element: &str, takes: &str, body: &str| {
        format!(
            "codeunit 50147 \"Pw Subs\"\n{{\n    [EventSubscriber({object}, '{event}', '{element}', false, false)]\n    local procedure Done({takes})\n    begin\n        {body}\n    end;\n}}\n"
        )
    };
    let event = format!(
        "codeunit 50144 \"Pw Opener\"\n{{\n{}    [IntegrationEvent(false, false)]\n    local procedure OnAsk()\n    begin\n    end;\n}}\n",
        proc(COLLECT, "Open", "OnAsk();")
    );
    // The way without a user's step is the longer one; the other order is its mirror.
    let longer_direct = format!(
        "codeunit 50144 \"Pw Opener\"\n{{\n{}{}{}{}}}\n",
        proc(COLLECT, "Open", &format!("{run_host} Second();")),
        proc("", "Second", "Third();"),
        proc("", "Third", "Fourth();"),
        proc("", "Fourth", run)
    );
    let shorter_direct = format!(
        "codeunit 50144 \"Pw Opener\"\n{{\n{}{}{}{}}}\n",
        proc(COLLECT, "Open", &format!("{run} Second();")),
        proc("", "Second", "Third();"),
        proc("", "Third", "Fourth();"),
        proc("", "Fourth", run_host)
    );
    let two = format!(
        "codeunit 50144 \"Pw Opener\"\n{{\n{}{}}}\n",
        proc(COLLECT, "Open", run_host),
        proc(COLLECT, "OpenToo", run_host)
    );
    // The way over a page number is the shorter one, for the same procedure and for another.
    let known_later = format!(
        "codeunit 50144 \"Pw Opener\"\n{{\n{}{}}}\n",
        proc(COLLECT, "Open", "Page.RunModal(Nr); Second();"),
        proc("", "Second", run_host)
    );
    let known_deeper = format!(
        "codeunit 50144 \"Pw Opener\"\n{{\n{}{}{}}}\n",
        proc(COLLECT, "OpenToo", "Page.RunModal(Nr);"),
        proc(COLLECT, "Open", "Second();"),
        proc("", "Second", run_host)
    );
    let own = page_with("OnAfterGetRecord()");
    let newer = page_with("OnAfterGetCurrRecord()");
    let opening = page_with("OnOpenPage()");
    let own_action = "page 50121 \"Pw Page\"\n{\n    SourceTable = \"Pw Rec\";\n    actions\n    {\n        area(Processing)\n        {\n            action(Go)\n            {\n                trigger OnAction()\n                var\n                    Target: Codeunit \"Pw Target\";\n                begin\n                    Target.R();\n                end;\n            }\n        }\n    }\n}\n".to_string();
    let modal = host_trigger("OnOpenPage()", run);
    let (asks2, asks3, asks4) = (asks.clone(), asks.clone(), asks.clone());
    let table = has("");
    let rows: Vec<(&str, &String, Vec<String>, Opens)> = vec![
        // --- opens it itself
        ("RunModal", &own, vec![opener(run)], Itself),
        // The step in the page itself is no step in between.
        ("its own action", &own_action, vec![opener(run)], Itself),
        ("a newer trigger", &newer, vec![opener(run)], Itself),
        (
            "an event",
            &own,
            vec![
                event,
                subscriber(
                    "ObjectType::Codeunit, Codeunit::\"Pw Opener\"",
                    "OnAsk",
                    "",
                    "",
                    run,
                ),
            ],
            Itself,
        ),
        (
            "a page in between opens it",
            &own,
            vec![opener(run_host), modal],
            Itself,
        ),
        (
            "OnOpenPage of a page that one in between opens as it reads",
            &opening,
            vec![opener(run_host), host_trigger("OnAfterGetRecord()", run)],
            Itself,
        ),
        (
            "a field trigger of an XMLport's table",
            &own,
            vec![
                opener("Xmlport.Run(Xmlport::\"Pw Port\");"),
                format!(
                    "xmlport 50149 \"Pw Port\"\n{{\n    schema\n    {{\n        textelement(Root)\n        {{\n            tableelement(Items; \"Pw Taken\")\n            {{\n                fieldelement(K; Items.K) {{ }}\n            }}\n        }}\n    }}\n}}\ntable 50126 \"Pw Taken\"\n{{\n    fields\n    {{\n        field(1; K; Code[10])\n        {{\n            trigger OnValidate() begin {run} end;\n        }}\n    }}\n}}\n"
                ),
            ],
            Itself,
        ),
        (
            "a subscriber to an event that only the page in between raises",
            &own,
            vec![
                opener(run_host),
                host(""),
                subscriber(
                    "ObjectType::Page, Page::\"Pw Host\"",
                    "OnAfterGetRecordEvent",
                    "",
                    "",
                    run,
                ),
            ],
            Itself,
        ),
        (
            "an extension of a page in between opens it",
            &own,
            vec![
                opener(run_host),
                host(""),
                format!(
                    "pageextension 50151 \"Pw Host Ext\" extends \"Pw Host\"\n{{\n    trigger OnOpenPage()\n    begin\n        {run}\n    end;\n}}\n"
                ),
            ],
            Itself,
        ),
        (
            "a page in between opens it as it closes",
            &own,
            vec![
                opener(run_host),
                host_trigger("OnQueryClosePage(CloseAction: Action): Boolean", run),
            ],
            Itself,
        ),
        (
            "a table trigger of code that runs by itself",
            &own,
            vec![
                opener(run_host),
                host_trigger("OnOpenPage()", "Has.Insert(true);"),
            ],
            Itself,
        ),
        (
            "a request page as it opens",
            &own,
            vec![
                asks.clone(),
                report(&format!("trigger OnOpenPage() begin {run} end;"), ""),
            ],
            Itself,
        ),
        (
            "a report's own trigger",
            &own,
            vec![
                asks.clone(),
                report(
                    "",
                    &format!("    trigger OnPreReport()\n    begin\n        {run}\n    end;\n"),
                ),
            ],
            Itself,
        ),
        (
            "both ways, the direct one shorter",
            &own,
            vec![shorter_direct, button.clone()],
            Itself,
        ),
        (
            "both ways, the direct one longer",
            &own,
            vec![longer_direct, button.clone()],
            Itself,
        ),
        // --- only further up
        (
            "RunObject",
            &own,
            vec![opener(run_host), button.clone()],
            Further(1),
        ),
        (
            "an action's code",
            &own,
            vec![
                opener(run_host),
                host_action(&format!("trigger OnAction() begin {run} end;")),
            ],
            Further(1),
        ),
        (
            "its own action behind RunObject",
            &own_action,
            vec![opener(run_host), button.clone()],
            Further(1),
        ),
        (
            "OnOpenPage behind RunObject",
            &opening,
            vec![opener(run_host), button.clone()],
            Further(1),
        ),
        (
            "OnOpenPage of a page an action's code opens",
            &opening,
            vec![
                opener(run_host),
                host_action(&format!("trigger OnAction() begin {run} end;")),
            ],
            Further(1),
        ),
        (
            "OnOpenPage of a page that a codeunit an action runs opens",
            &opening,
            vec![
                opener(run_host),
                host_action("RunObject = codeunit \"Pw Runs\";"),
                on_run(run),
            ],
            Further(1),
        ),
        (
            "a newer trigger behind RunObject",
            &newer,
            vec![opener(run_host), button.clone()],
            NotJudged,
        ),
        ("two of them", &own, vec![two, button.clone()], Further(2)),
        (
            "one of them two ways",
            &own,
            vec![known_later, button.clone()],
            Further(1),
        ),
        (
            "two of them, each its way",
            &own,
            vec![known_deeper, button.clone()],
            Further(2),
        ),
        (
            "the page's own insert",
            &own,
            vec![
                opener(run_host),
                host("layout { area(Content) { field(K; Rec.K) { } } }"),
            ],
            Further(1),
        ),
        (
            "a subscriber to an action",
            &own,
            vec![
                opener(run_host),
                host_action("trigger OnAction() begin end;"),
                subscriber(
                    "ObjectType::Page, Page::\"Pw Host\"",
                    "OnAfterActionEvent",
                    "Go",
                    "var Rec: Record \"Pw Has\"",
                    run,
                ),
            ],
            Further(1),
        ),
        (
            "an action of a request page",
            &own,
            vec![
                asks,
                report(
                    &format!(
                        "actions {{ area(Processing) {{ action(Go) {{ trigger OnAction() begin {run} end; }} }} }}"
                    ),
                    "",
                ),
            ],
            Further(1),
        ),
        (
            "a field of a request page",
            &own,
            vec![
                asks3,
                report(
                    &format!(
                        "layout {{ area(Content) {{ field(F; F) {{ trigger OnValidate() begin {run} end; }} }} }}"
                    ),
                    "    var\n        F: Integer;\n",
                ),
            ],
            Further(1),
        ),
        (
            "a field a report extension changes",
            &own,
            vec![
                asks4,
                report(
                    "layout { area(Content) { field(F; F) { } } }",
                    "    var\n        F: Integer;\n",
                ),
                format!(
                    "reportextension 50150 \"Pw More\" extends \"Pw Asks\"\n{{\n    requestpage\n    {{\n        layout {{ modify(F) {{ trigger OnAfterValidate() begin {run} end; }} }}\n    }}\n}}\n"
                ),
            ],
            Further(1),
        ),
        (
            "RunObject in a request page",
            &own,
            vec![
                asks2,
                report(
                    "actions { area(Processing) { action(Go) { RunObject = page \"Pw Page\"; } } }",
                    "",
                ),
            ],
            Further(1),
        ),
        (
            "a page by its number",
            &own,
            vec![opener("Page.RunModal(Nr);")],
            Further(1),
        ),
        (
            "a page opened directly that runs one by its number",
            &own,
            vec![
                opener(run_host),
                host_action("trigger OnAction() var Nr: Integer; begin Page.RunModal(Nr); end;"),
            ],
            Further(1),
        ),
        // The walk goes on above the unknown number here, up to the page in between.
        (
            "OnOpenPage of a page by its number",
            &opening,
            vec![
                opener(run_host),
                host_action("trigger OnAction() var Nr: Integer; begin Page.RunModal(Nr); end;"),
            ],
            Further(1),
        ),
        (
            "a codeunit by its number",
            &own,
            vec![opener("Codeunit.Run(Nr);"), on_run(run)],
            Further(1),
        ),
        (
            "a codeunit by its number and a user's step",
            &own,
            vec![opener("Codeunit.Run(Nr);"), on_run(run_host), button],
            Further(1),
        ),
    ];
    let mut wrong = Vec::new();
    for (what, page, more, want) in &rows {
        // The one row whose table opens the page in its own trigger, and the one that calls it.
        let table = if what.contains("insert") || what.contains("table trigger") {
            has(run)
        } else {
            table.clone()
        };
        for (error, can) in [("Error(Info);", true), ("Error('Stop');", false)] {
            let w = ws(&[
                ("Rec.al", TABLE),
                ("Target.al", &target(error)),
                ("Page.al", page.as_str()),
                ("Has.al", &table),
                ("More.al", &more.concat()),
            ]);
            let (v, human) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
            let r = &v["payload"]["result"];
            let first = &r["blockedBy"][0];
            let named = r["assumedUnseenCode"]["kinds"]["collects-errors-further-up"].as_u64();
            let right = match (can, want) {
                // A plain error goes to the user, whoever opened the page.
                (false, _) => answer(&v) == "no" && named.is_none(),
                (true, Itself) => {
                    answer(&v) == "unknown"
                        && first["kind"] == "error-may-be-collected"
                        && first["detail"]
                            .as_str()
                            .unwrap_or("")
                            .contains("::Open has")
                }
                (true, Further(n)) => {
                    let more = format!(", +{} more to check", n - 1);
                    let when = if what.contains("number") {
                        "if a page number or a call that is not known leads here"
                    } else {
                        "if the user came here from a page it opens"
                    };
                    answer(&v) == "no"
                        && named == Some(*n)
                        && human.contains("no procedure that collects errors opened the page: ")
                        && human.contains(&format!("::Open could have, {when}"))
                        && human.contains(&more) == (*n > 1)
                }
                (true, NotJudged) => {
                    answer(&v) == "unknown"
                        && first["kind"] == "client-not-judged"
                        && named.is_none()
                }
            };
            if !right {
                wrong.push(format!("{what}, {error}: not {want:?}: {} {r}", answer(&v)));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// ENG-1122: the shape of a print dialog: a collecting procedure, some calls, `RunModal` of a page variable, a
/// control add-in in the page and in a part of it. Its events and its button are steps in the page
/// itself, so the procedure may get the error.
#[test]
fn a_dialog_that_a_collecting_procedure_opens_deep_down_may_hand_it_an_error() {
    let target = cu(
        50101,
        "Pw Target",
        "    procedure R()\n    var\n        Info: ErrorInfo;\n    begin\n        Info.Collectible(true);\n        Error(Info);\n    end;\n",
    );
    let calls = "    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n";
    let opener = "codeunit 50144 \"Pw Opener\"\n{\n    [ErrorBehavior(ErrorBehavior::Collect)]\n    procedure Open()\n    begin\n        Send();\n    end;\n\n    \
                  local procedure Send()\n    begin\n        if Print() then;\n    end;\n\n    \
                  [TryFunction]\n    local procedure Print()\n    var\n        Dialog: Page \"Pw Page\";\n    begin\n        Commit();\n        Dialog.RunModal();\n    end;\n}\n";
    let addin = "controladdin \"Pw AddIn\"\n{\n    event Done()\n}\n";
    let control = |name: &str, code: &str| {
        format!(
            "            usercontrol({name}; \"Pw AddIn\")\n            {{\n                trigger Done()\n{code}            }}\n"
        )
    };
    let page = |id: u32, name: &str, content: &str, more: &str| {
        format!(
            "page {id} \"{name}\"\n{{\n    layout\n    {{\n        area(Content)\n        {{\n{content}        }}\n    }}\n{more}}}\n"
        )
    };
    let part = "            part(P; \"Pw Part\") { }\n";
    let button = format!(
        "    actions\n    {{\n        area(Processing)\n        {{\n            action(Go)\n            {{\n                trigger OnAction()\n{calls}            }}\n        }}\n    }}\n"
    );
    let empty = page(50122, "Pw Part", "", "");
    let mut wrong = Vec::new();
    for (what, files) in [
        (
            "an event in the page",
            page(
                50121,
                "Pw Page",
                &(part.to_string() + &control("U", calls)),
                "",
            ) + &empty,
        ),
        (
            "an event in its part",
            page(50121, "Pw Page", part, "") + &page(50122, "Pw Part", &control("U", calls), ""),
        ),
        ("its button", page(50121, "Pw Page", part, &button) + &empty),
        (
            "as it closes",
            page(
                50121,
                "Pw Page",
                part,
                &format!("    trigger OnClosePage()\n{calls}"),
            ) + &empty,
        ),
    ] {
        let w = ws(&[
            ("Target.al", &target),
            ("Page.al", &files),
            ("AddIn.al", addin),
            ("Opener.al", opener),
        ]);
        let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
        let first = &v["payload"]["result"]["blockedBy"][0];
        // An add-in's event in a part is not judged at all yet, as before.
        let kind = if what.contains("part") {
            "client-not-judged"
        } else {
            "error-may-be-collected"
        };
        if answer(&v) != "unknown" || first["kind"] != kind {
            wrong.push(format!("{what}: {}", v["payload"]["result"]));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// ENG-1122: a `TestPage` that is only declared opens nothing, so its collecting test is not named as an opener.
#[test]
fn a_declared_test_page_makes_no_collecting_opener() {
    let test = "codeunit 50148 \"Pw Test\"\n{\n    Subtype = Test;\n\n    [Test]\n    [ErrorBehavior(ErrorBehavior::Collect)]\n    procedure Open()\n    var\n        P: TestPage \"Pw Host\";\n    begin\n    end;\n}\n";
    // A test of the page itself is no `no` anyway.
    let host = "page 50141 \"Pw Host\"\n{\n    trigger OnOpenPage()\n    begin\n        Page.RunModal(Page::\"Pw Page\");\n    end;\n}\n";
    let target = cu(
        50101,
        "Pw Target",
        "    procedure R()\n    var\n        Info: ErrorInfo;\n    begin\n        Error(Info);\n    end;\n",
    );
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", &target),
        ("Page.al", &page_with("OnAfterGetRecord()")),
        ("Host.al", host),
        ("Test.al", test),
    ]);
    let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
    let r = &v["payload"]["result"];
    assert_eq!(answer(&v), "no", "{r}");
    assert!(
        r["assumedUnseenCode"]["kinds"]["collects-errors-further-up"].is_null(),
        "{r}"
    );
}

/// ENG-1122: the condition about a procedure further up stands beside the one about apps that are not loaded.
#[test]
fn both_conditions_about_who_opened_the_page_are_named() {
    let target = cu(
        50101,
        "Pw Target",
        "    procedure R()\n    var\n        Info: ErrorInfo;\n    begin\n        Error(Info);\n    end;\n",
    );
    let more = COLLECTING_OPENER.replace("Pw Page", "Pw Host")
        + "page 50141 \"Pw Host\"\n{\n    actions { area(Processing) { action(Go) { RunObject = page \"Pw Page\"; } } }\n}\n";
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", &target),
        ("Page.al", &page_with("OnAfterGetRecord()")),
        ("More.al", &more),
    ]);
    let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", false);
    assert_eq!(answer(&v), "no", "{v}");
    let kinds = &v["payload"]["result"]["assumedUnseenCode"]["kinds"];
    assert_eq!(kinds["collects-errors-further-up"], 1, "{kinds}");
    assert!(
        kinds["unloaded-app-opens-page"].as_u64() > Some(0),
        "{kinds}"
    );
}

/// ENG-1122: ways a collecting procedure opens the page that [`Visitor::collecting_openers`] does not see.
/// For a trigger judged since ENG-1097 the answer stays `unknown` without it.
#[test]
fn a_collecting_opener_that_is_not_found_makes_no_new_no() {
    let target = cu(
        50101,
        "Pw Target",
        "    procedure R()\n    var\n        Info: ErrorInfo;\n    begin\n        Error(Info);\n    end;\n",
    );
    let page = page_with("OnAfterGetCurrRecord()");
    let collects = "    [ErrorBehavior(ErrorBehavior::Collect)]\n    procedure Open(Nr: Integer)\n    begin\n        ";
    // Nothing of ours calls it, so the model does not hold its body.
    let in_dependency =
        format!("codeunit 50210 \"Dep Opener\"\n{{\n{collects}Page.RunModal(Nr);\n    end;\n}}\n");
    // The client opens the lookup page of the field's table.
    let lookup = format!(
        "table 50123 \"Pw Look\"\n{{\n    LookupPageId = \"Pw Page\";\n    fields\n    {{\n        field(1; K; Code[10]) {{ }}\n    }}\n}}\n\
         table 50124 \"Pw Has\"\n{{\n    fields\n    {{\n        field(1; K; Code[10]) {{ TableRelation = \"Pw Look\"; }}\n    }}\n}}\n\
         page 50141 \"Pw Host\"\n{{\n    SourceTable = \"Pw Has\";\n    layout {{ area(Content) {{ field(K; Rec.K) {{ }} }} }}\n}}\n\
         codeunit 50144 \"Pw Opener\"\n{{\n{collects}Page.RunModal(Page::\"Pw Host\");\n    end;\n}}\n"
    );
    let manual = format!(
        "codeunit 50145 \"Pw Manual\"\n{{\n    EventSubscriberInstance = Manual;\n    \
         [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pw Opener\", 'OnAsk', '', false, false)]\n    \
         local procedure Asked()\n    begin\n        Page.RunModal(Page::\"Pw Page\");\n    end;\n}}\n\
         codeunit 50144 \"Pw Opener\"\n{{\n{collects}OnAsk();\n    end;\n\n    \
         [IntegrationEvent(false, false)]\n    local procedure OnAsk()\n    begin\n    end;\n}}\n"
    );
    let mut wrong = Vec::new();
    for (what, dep, more) in [
        ("in a dependency", &[in_dependency.as_str()][..], ""),
        ("over a table relation", &[], lookup.as_str()),
        ("over a manual subscriber", &[], manual.as_str()),
    ] {
        let t = tempfile::tempdir().unwrap();
        let files = [
            ("Target.al", target.as_str()),
            ("Page.al", page.as_str()),
            ("More.al", more),
        ];
        let w = with_dependency(t.path(), dep, &files);
        let (v, _) = prove_both(&w, "Pw Target::R", "callers-intercept-errors", true);
        if answer(&v) != "unknown" {
            wrong.push(format!("{what}: {}", v["payload"]["result"]));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// ENG-1122: without a loaded opener that collects, a `no` says that an app that is not loaded may open
/// the page; not for a plain error, nor where the question leaves such apps out.
#[test]
fn a_no_names_an_app_that_is_not_loaded_only_where_it_could_collect_the_error() {
    for (error, without, named) in [
        ("Error(Info);", false, true),
        ("Error('Stop');", false, false),
        ("Error(Info);", true, false),
    ] {
        let page = format!(
            "page 50121 \"Pw Page\"\n{{\n    SourceTable = \"Pw Rec\";\n    trigger OnAfterGetRecord()\n    begin\n        R();\n    end;\n\n    local procedure R()\n    var\n        Info: ErrorInfo;\n    begin\n        {error}\n    end;\n}}\n"
        );
        let w = ws(&[("Rec.al", TABLE), ("Page.al", &page)]);
        let (v, _) = prove_both(w.path(), "Pw Page::R", "callers-intercept-errors", without);
        assert_eq!(answer(&v), "no", "{error} {without}: {v}");
        let kinds = &v["payload"]["result"]["assumedUnseenCode"]["kinds"];
        assert_eq!(
            kinds["unloaded-app-opens-page"] == 1,
            named,
            "{error} {without}: {kinds}"
        );
    }
}

/// ENG-1097: code that opened the page under `ErrorBehavior::Collect` gets a collectible error of a
/// step of the user: no `no` where one can be raised, or where not all code below was read.
#[test]
fn an_error_that_may_be_collected_keeps_a_step_of_the_user_undecided() {
    let target = |body: &str, more: &str| {
        cu(
            50101,
            "Pw Target",
            &format!(
                "    procedure R()\n    var\n        Rec: Record \"Pw Rec\";\n        \
                 Info: ErrorInfo;\n        Nr: Integer;\n        Txt: Text;\n        Ref: RecordRef;\n        Fld: FieldRef;\n        Tmp: Record \"Pw Rec\" temporary;\n        P: Page \"Pw Page\";\n        Pages: array[2] of Page \"Pw Page\";\n        Rep: Report \"Pw Asks\";\n        Window: Dialog;\n    begin\n        {body}\n    end;\n{more}"
            ),
        )
    };
    let step = page_with("OnAfterGetCurrRecord()");
    let ask = |target: &str, page: &str| {
        let w = ws(&[
            ("Rec.al", TABLE),
            ("Target.al", target),
            ("Page.al", page),
            ("Opener.al", COLLECTING_OPENER),
        ]);
        let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
        let first = &v["payload"]["result"]["blockedBy"][0];
        (
            answer(&v).to_string(),
            first["detail"].as_str().unwrap_or("").to_string(),
            first["anchor"]["line"].as_u64(),
        )
    };
    let below = "\n    local procedure Deeper()\n    var\n        Info: ErrorInfo;\n    begin\n        \
                 if Try(Info) then;\n    end;\n\n    [TryFunction]\n    local procedure Try(Info: ErrorInfo)\n    \
                 begin\n        Info.Collectible(true);\n        Error(Info);\n    end;\n";
    let gives = "\n    local procedure Give(): ErrorInfo\n    begin\n    end;\n";
    let (collected, not_read) = ("::R may raise one", "not all code below");
    for (body, more, why) in [
        ("Error(Info);", "", collected),
        ("Deeper();", below, "::Try may raise one"),
        ("Dialog.Error(Info);", "", collected),
        ("Rec.TestField(\"No.\", Info);", "", collected),
        ("Rec.TestField(\"No.\", ErrorInfo.Create());", "", collected),
        ("Rec.TestField(\"No.\", Give());", gives, collected),
        ("Rec.FieldError(\"No.\", Info);", "", collected),
        ("Codeunit.Run(Nr);", "", not_read),
        ("Ref.Insert(true);", "", not_read),
        ("NoSuchProcedure();", "", not_read),
        // A plain error goes to the user, whoever opened the page.
        ("Error('Stop');", "", ""),
        ("Error('Stop %1', Nr);", "", ""),
        ("Dialog.Error('Stop');", "", ""),
        ("Rec.TestField(\"No.\");", "", ""),
        ("Rec.TestField(\"No.\", 'A');", "", ""),
        ("Rec.FieldError(\"No.\", 'Stop');", "", ""),
        // The type of a variable may differ between the arms of an `#if`.
        ("Dialog.Error(Txt);", "", collected),
        ("Rec.TestField(\"No.\", Txt);", "", collected),
    ] {
        let target = target(body, more);
        let (got, detail, line) = ask(&target, &step);
        let want = if why.is_empty() { "no" } else { "unknown" };
        assert_eq!(got, want, "{body}: {detail}");
        assert!(detail.contains(why), "{body}: {detail}");
        let at = if more == below { "Error(Info)" } else { body };
        let at = target.lines().position(|l| l.contains(at)).unwrap() as u64 + 1;
        assert_eq!(line, (want == "unknown").then_some(at), "{body}: {detail}");
        for head in ["OnAfterGetRecord()", "OnClosePage()"] {
            assert_eq!(ask(&target, &page_with(head)).0, want, "{head} {body}");
        }
    }
    // What is not proven plain, and what the model does not hold whole. The order: the body, code
    // beside it, the reason.
    let split = "\n#if not CLEAN\n        if Nr > 1 then\n#endif\n            Error(Info);";
    let split_below = format!(
        "\n    procedure Split()\n    var\n        Info: ErrorInfo;\n        Nr: Integer;\n    begin{split}\n    end;\n"
    );
    let other = |object: &str| format!("}}\n\n{object}\n{{\n");
    let report = other("report 50140 \"Pw Rep\"");
    let asks =
        other("report 50143 \"Pw Asks\"") + "    trigger OnPreReport()\n    begin\n    end;\n";
    let port = other("xmlport 50142 \"Pw Port\"");
    let shown = other("page 50141 \"Pw Shown\"");
    let mut wrong = Vec::new();
    for (body, more, why) in [
        (split, "", not_read),
        ("Split();", split_below.as_str(), not_read),
        ("Fld.TestField(Info);", "", collected),
        ("Fld.TestField(1, Info);", "", collected),
        ("Fld.FieldError(Info);", "", collected),
        (
            "GetRec().TestField(\"No.\", Info);",
            "\n    local procedure GetRec() Out: Record \"Pw Rec\"\n    begin\n    end;\n",
            collected,
        ),
        (
            "Named();",
            "\n    procedure Named() Out: ErrorInfo\n    var\n        Rec: Record \"Pw Rec\";\n    begin\n        Rec.TestField(\"No.\", Out);\n    end;\n",
            "::Named may raise one",
        ),
        // A name that is no variable of the routine, such as a base page's `protected var`.
        ("Rec.TestField(\"No.\", Elsewhere);", "", collected),
        ("Dialog.Error((Info));", "", collected),
        (
            "Rec.TestField(\"No.\", GetCollectedErrors().Get(1));",
            "",
            collected,
        ),
        (
            "Rec.Insert();",
            "",
            "a possible subscriber to the global database triggers",
        ),
        ("Ref.Insert();", "", not_read),
        ("P.Update();", "", not_read),
        ("P.SaveRecord();", "", not_read),
        ("Pages[1].SaveRecord();", "", not_read),
        ("GetPage().Update(true);", "", not_read),
        ("with P do SaveRecord();", "", not_read),
        ("with Fld do TestField(Info);", "", collected),
        ("Rep.RunRequestPage();", asks.as_str(), not_read),
        ("Xmlport.Run(50142);", port.as_str(), not_read),
        ("Report.Run(Report::\"Pw Rep\");", report.as_str(), not_read),
        ("Page.Run(Page::\"Pw Shown\");", shown.as_str(), not_read),
        ("Fld.TestField(1);", "", ""),
        ("Fld.FieldError(Txt);", "", collected),
        ("Fld.FieldError('Stop');", "", ""),
        ("Tmp.Insert();", "", ""),
        ("P.Update(false);", "", ""),
        ("Window.Update(1, Nr);", "", ""),
        // A call that does not resolve.
        ("Elsewhere.Act();", "", not_read),
        (
            "Refer();",
            "\n    procedure Refer() Rec: FieldRef\n    var\n        Info: ErrorInfo;\n    begin\n        Rec.TestField(Info);\n    end;\n",
            "::Refer may raise one",
        ),
    ] {
        let (got, detail, _) = ask(&target(body, more), &step);
        let want = if why.is_empty() { "no" } else { "unknown" };
        if got != want || !detail.contains(why) {
            wrong.push(format!("{body}: {got}, not {want} ({why}): {detail}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The page's own saving call.
    let own = page_with("OnAfterGetCurrRecord()").replace(
        "        Target.R();\n    end;\n",
        "        Go();\n    end;\n\n    procedure Go()\n    begin\n        CurrPage.SaveRecord();\n    end;\n",
    );
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Page.al", &own),
        ("Opener.al", COLLECTING_OPENER),
    ]);
    let (v, _) = prove_both(w.path(), "Pw Page::Go", "callers-intercept-errors", true);
    let first = &v["payload"]["result"]["blockedBy"][0];
    assert_eq!(answer(&v), "unknown", "{v}");
    assert!(
        first["detail"].as_str().unwrap().contains("SaveRecord"),
        "{first}"
    );
    // The code asked about was not read whole itself.
    let (got, detail, _) = ask(&target("if then else;", ""), &step);
    assert_eq!(got, "unknown", "{detail}");
    // Code of an app that is loaded without source.
    let (_t, w) = isolated_ws();
    let unseen = cu(
        50101,
        "Pw Target",
        "    procedure R()\n    var\n        Dep: Codeunit \"Iso Dep Publisher\";\n    begin\n        \
         Dep.OnDepPlain();\n    end;\n",
    );
    for (name, text) in [
        ("Rec.al", TABLE),
        ("Target.al", &unseen),
        ("Page.al", &step),
        ("Opener.al", COLLECTING_OPENER),
    ] {
        std::fs::write(w.join("src").join(name), text).unwrap();
    }
    let (v, _) = prove_both(&w, "Pw Target::R", "callers-intercept-errors", true);
    assert_eq!(answer(&v), "unknown", "{v:#}");
    let below = v["payload"]["result"]["blockedBy"].to_string();
    assert!(
        below.contains(not_read) && below.contains("OnDepPlain"),
        "{below}"
    );
    // The step of the user is in the page that opens this one by a number.
    let opener = "page 50125 \"Pw Second\"\n{\n    trigger OnAfterGetCurrRecord()\n    var\n        \
                  Nr: Integer;\n    begin\n        Page.RunModal(Nr);\n    end;\n}\n";
    for (body, want) in [("Error(Info);", "unknown"), ("Error('Stop');", "no")] {
        let page = page_with("OnOpenPage()") + opener;
        let opener = COLLECTING_OPENER.replace("Pw Page", "Pw Second");
        let w = ws(&[
            ("Rec.al", TABLE),
            ("Target.al", &target(body, "")),
            ("Page.al", &page),
            ("Opener.al", &opener),
        ]);
        let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
        assert_eq!(answer(&v), want, "by a number, {body}: {v}");
        // The same without a collecting opener: it may be one the search does not see.
        std::fs::remove_file(w.path().join("src/Opener.al")).unwrap();
        let (v, _) = prove_both(w.path(), "Pw Target::R", "callers-intercept-errors", true);
        assert_eq!(answer(&v), want, "by a number, no collector, {body}: {v}");
    }
}

/// ENG-1125: a write of `OnQueryClosePage` is open in `OnClosePage` of the same close (measured in
/// the web client, BC 28.0, with `exit(true)`), whether code or the user closes the page.
#[test]
fn a_write_of_on_query_close_page_is_open_in_on_close_page() {
    let query = |body: &str| {
        format!(
            "    trigger OnQueryClosePage(How: Action) Ok: Boolean\n    var\n        W: Record \"Pw Rec\";\n    begin\n        {body}\n    \
             end;\n"
        )
    };
    let code = "    procedure Go()\n    begin\n        CurrPage.Close();\n    end;\n";
    let page = |more: &str| page_plus("OnClosePage()", more);
    let ext = format!(
        "pageextension 50123 X extends \"Pw Page\"\n{{\n{}}}\n",
        query("W.Insert(); exit(true);")
    );
    let sub = cu(
        50110,
        "C1",
        "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", 'OnQueryClosePageEvent', '', false, false)]\n    local procedure S()\n    \
         var\n        W: Record \"Pw Rec\";\n    begin\n        W.Insert();\n    end;\n",
    );
    let mut wrong = Vec::new();
    for (row, body, want) in [
        ("exit(true)", "W.Insert(); exit(true);", "yes"),
        (
            "exit(true) on one path",
            "W.Insert(); if How = Action::OK then exit(true); exit(false);",
            "yes",
        ),
        ("only exit(false)", "W.Insert(); exit(false);", "unknown"),
        (
            "the write leaves with exit(false)",
            "if How = Action::OK then begin W.Insert(); exit(false); end; exit(true);",
            "unknown",
        ),
        (
            "a Commit after it",
            "W.Insert(); Commit(); exit(true);",
            "no",
        ),
        ("no write", "exit(true);", "no"),
        (
            "unknown code",
            "Codeunit.Run(Random(9)); exit(true);",
            "unknown",
        ),
        (
            "unknown code after the Commit",
            "W.Insert(); Commit(); Codeunit.Run(Random(9)); exit(true);",
            "unknown",
        ),
        (
            "a write, then unknown code, which may commit",
            "W.Insert(); Codeunit.Run(Random(9)); exit(true);",
            "unknown",
        ),
    ] {
        for (who, more) in [("code", code), ("the user", "")] {
            let v = pending(&[("Page.al", &page(&(query(body) + more)))]);
            if answer(&v) != want {
                wrong.push(format!("{row} | {who}: {}, not {want}", answer(&v)));
            }
        }
    }
    for (row, more) in [("an extension's", &ext), ("a subscriber's", &sub)] {
        for (who, own) in [("code", code), ("the user", "")] {
            let v = pending(&[("Page.al", &(page(own) + more))]);
            if answer(&v) != "unknown" {
                wrong.push(format!("{row} | {who}: {}, not unknown", answer(&v)));
            }
        }
    }
    let write = query("W.Insert(); exit(true);");
    // A subscriber that neither writes nor commits changes nothing: the event itself runs no code.
    let quiet = sub.replace("W.Insert();", "");
    assert_ne!(quiet, sub);
    for (own, want) in [(query("exit(true);"), "no"), (write.clone(), "yes")] {
        let v = pending(&[("Page.al", &(page(&own) + &quiet))]);
        if answer(&v) != want {
            wrong.push(format!(
                "beside a quiet subscriber: {}, not {want}",
                answer(&v)
            ));
        }
    }
    // Another trigger of the same close may commit; a part's `OnQueryClosePage` was not measured.
    let commits = page(&(write.clone() + code)) + &sub.replace("W.Insert();", "Commit();");
    let of_part = page(code).replacen(
        "    trigger",
        "    layout\n    {\n        area(Content)\n        {\n            part(P; \"Pw Part\") { }\n        }\n    }\n    trigger",
        1,
    ) + &format!("page 50122 \"Pw Part\"\n{{\n{write}}}\n");
    for (row, files) in [
        ("a subscriber commits", commits),
        ("a part writes", of_part),
    ] {
        let v = pending(&[("Page.al", &files)]);
        if answer(&v) != "unknown" {
            wrong.push(format!("{row}: {}, not unknown", answer(&v)));
        }
    }
    // Two arms of an `#if`: which one a build has is not known.
    let arms = format!(
        "#if CLEAN27\n{write}#else\n{}#endif\n",
        query("exit(true);")
    );
    let v = pending(&[("Page.al", &page(&arms))]);
    if answer(&v) != "unknown" {
        wrong.push(format!("in an #if arm: {}, not unknown", answer(&v)));
    }
    // A write only through a branch of the workflow dispatcher.
    let arm = "    trigger OnQueryClosePage(How: Action) Ok: Boolean\n    var\n        Handling: Codeunit \"Workflow Response Handling\";\n        \
               Step: Record \"Workflow Step Instance\";\n        V: Variant;\n    begin\n        \
               Handling.ExecuteResponse(V, Step, V);\n        exit(true);\n    end;\n";
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", TARGET),
        ("H.al", WORKFLOW),
        ("Page.al", &page(arm)),
    ]);
    as_base_app(w.path());
    let v = prove_json(
        w.path(),
        "Pw Target::R",
        "callers-have-pending-writes",
        true,
    );
    if answer(&v) != "unknown" || blocked(&v) != ["configured-dispatch"] {
        wrong.push(format!(
            "through the dispatcher: {} {:?}",
            answer(&v),
            blocked(&v)
        ));
    }
    // The page's write is open in its part's `OnClosePage` too.
    let host = "page 50122 Host\n{\n    layout\n    {\n        area(Content)\n        {\n            part(P; \"Pw Page\") { }\n        }\n    }\n"
        .to_string();
    let v = pending(&[("Page.al", &(page("") + &host + &write + "}\n"))]);
    if answer(&v) != "yes" {
        wrong.push(format!("in a part of it: {}, not yes", answer(&v)));
    }
    // The part's own `OnQueryClosePage` may commit that write, where its code is not known.
    let runs = "    trigger OnQueryClosePage(How: Action) Ok: Boolean\n    var\n        Nr: Integer;\n    begin\n        \
                Codeunit.Run(Nr);\n        exit(true);\n    end;\n";
    let v = pending(&[("Page.al", &(page(runs) + &host + &write + "}\n"))]);
    if answer(&v) != "unknown" {
        wrong.push(format!("beside unknown code: {}, not unknown", answer(&v)));
    }
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", TARGET),
        ("H.al", WORKFLOW),
        ("Page.al", &(page(arm) + &host + &write + "}\n")),
    ]);
    as_base_app(w.path());
    let question = "callers-have-pending-writes";
    let v = prove_json(w.path(), "Pw Target::R", question, true);
    if answer(&v) != "unknown" {
        wrong.push(format!(
            "beside the dispatcher: {}, not unknown",
            answer(&v)
        ));
    }
    // Which `OnQueryClosePage` of the two runs first was not measured.
    let of_part = page_plus("OnQueryClosePage(How: Action) Ok: Boolean", "");
    let v = pending(&[("Page.al", &(of_part + &host + &write + "}\n"))]);
    if answer(&v) != "unknown" {
        wrong.push(format!("two of one name: {}, not unknown", answer(&v)));
    }
    // A write before `Close` is not open in either trigger: the client ends the transaction first.
    let go = "    procedure Go()\n    var\n        W: Record \"Pw Rec\";\n    begin\n        W.Insert();\n        CurrPage.Close();\n    \
              end;\n";
    for head in ["OnClosePage()", "OnQueryClosePage(How: Action) Ok: Boolean"] {
        let v = pending(&[("Page.al", &page_plus(head, go))]);
        if answer(&v) != "no" {
            wrong.push(format!(
                "a write before Close, {head}: {}, not no",
                answer(&v)
            ));
        }
    }
    // The other way round `OnClosePage` runs last: nothing of it is open in `OnQueryClosePage`.
    let last = "    trigger OnClosePage()\n    var\n        W: Record \"Pw Rec\";\n    begin\n        W.Insert();\n    end;\n";
    let v = pending(&[(
        "Page.al",
        &page_plus(
            "OnQueryClosePage(How: Action) Ok: Boolean",
            &format!("{last}{code}"),
        ),
    )]);
    if answer(&v) != "no" {
        wrong.push(format!("OnClosePage writes: {}, not no", answer(&v)));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// ENG-1097: in a page that another one shows as a part only what was measured there is judged.
#[test]
fn a_step_of_the_user_in_a_part_is_judged_only_where_it_was_measured() {
    let host = "page 50122 \"Pw Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n            \
                part(P; \"Pw Page\") { }\n        }\n    }\n}\n";
    let field = |head: &str| {
        format!(
            "page 50121 \"Pw Page\"\n{{\n    layout\n    {{\n        area(Content)\n        {{\n            field(F; 1)\n            \
             {{\n                trigger {head}\n                var\n                    Target: Codeunit \"Pw Target\";\n                \
             begin\n                    Target.R();\n                end;\n            }}\n        }}\n    }}\n}}\n"
        )
    };
    // An add-in's event that has a field trigger's name.
    let addin = field("OnLookup()").replacen("field(F; 1)", "usercontrol(U; \"Pw AddIn\")", 1)
        + "controladdin \"Pw AddIn\"\n{\n    event OnLookup()\n}\n";
    for (page, in_part) in [
        (addin, "unknown"),
        (page_with("OnAfterGetCurrRecord()"), "no"),
        (page_with("OnNewRecord(BelowxRec: Boolean)"), "no"),
        (field("OnValidate()"), "no"),
        (field("OnDrillDown()"), "no"),
        (field("OnLookup(var Text: Text): Boolean"), "no"),
        (field("OnAssistEdit()"), "unknown"),
        (field("OnAfterLookup(Selected: RecordRef)"), "unknown"),
        (page_with("OnFindRecord(Which: Text): Boolean"), "unknown"),
        (
            page_with("OnNextRecord(Steps: Integer): Integer"),
            "unknown",
        ),
    ] {
        for (shown, want) in [(false, "no"), (true, in_part)] {
            let host = if shown { host } else { "" };
            let (v, _) = intercept(&[("Page.al", &page), ("Host.al", host)], true);
            assert_eq!(answer(&v), want, "part {shown}: {page} {v:#}");
        }
    }
}

/// ENG-1097: one row per other kind of code measured in the client: a `no`, also when the page calls
/// `CurrPage.Update` in a trap.
#[test]
fn each_measured_kind_is_a_no() {
    let r = "    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n";
    // `Pw Page` with a table field and the control `control`, and `code` after it.
    let page = |control: &str, code: &str, trap: bool| {
        format!(
            "page 50121 \"Pw Page\"\n{{\n    SourceTable = \"Pw Row\";\n    layout\n    {{\n        area(Content)\n        {{\n            \
             field(F; Rec.F)\n            {{\n{control}            }}\n        }}\n    }}\n{}}}\n{code}",
            trapped_call("CurrPage.Update(false);", trap)
        )
    };
    let table = |trigger: &str| {
        let code = if trigger.is_empty() {
            String::new()
        } else {
            format!("    trigger {trigger}\n{r}")
        };
        format!(
            "table 50128 \"Pw Row\"\n{{\n    fields\n    {{\n        field(1; F; Code[10])\n        {{\n{code}        }}\n    }}\n}}\n"
        )
    };
    let on_field = |head: &str| format!("    trigger {head}\n{r}");
    let event = |name: &str, element: &str| {
        cu(
            50125,
            "Pw Sub",
            &format!(
                "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", '{name}', '{element}', false, false)]\n    \
                 local procedure S()\n{r}"
            ),
        )
    };
    let extension = |head: &str| {
        format!(
            "pageextension 50123 \"Pw Ext\" extends \"Pw Page\"\n{{\n    layout\n    {{\n        modify(F)\n        {{\n    \
             trigger {head}\n{r}        }}\n    }}\n}}\n"
        )
    };
    let rows: Vec<(&str, String, String, String)> = vec![
        (
            "F OnValidate",
            on_field("OnValidate()"),
            String::new(),
            table(""),
        ),
        (
            "F OnLookup",
            on_field("OnLookup(var Text: Text): Boolean"),
            String::new(),
            table(""),
        ),
        (
            "F OnDrillDown",
            on_field("OnDrillDown()"),
            String::new(),
            table(""),
        ),
        (
            "F OnAssistEdit",
            on_field("OnAssistEdit()"),
            String::new(),
            table(""),
        ),
        (
            "F OnAfterLookup",
            on_field("OnAfterLookup(Selected: RecordRef)"),
            String::new(),
            table(""),
        ),
        (
            "event of the row",
            String::new(),
            event("OnAfterGetCurrRecordEvent", ""),
            table(""),
        ),
        (
            "event of the field",
            String::new(),
            event("OnAfterValidateEvent", "F"),
            table(""),
        ),
        (
            "extension OnDrillDown",
            String::new(),
            extension("OnDrillDown()"),
            table(""),
        ),
        (
            "extension OnAssistEdit",
            String::new(),
            extension("OnAssistEdit()"),
            table(""),
        ),
        (
            "table OnValidate",
            String::new(),
            String::new(),
            table("OnValidate()"),
        ),
        (
            "table OnLookup",
            String::new(),
            String::new(),
            table("OnLookup()"),
        ),
    ];
    for (what, control, code, table) in &rows {
        for trap in [false, true] {
            let page = page(control, code, trap);
            let (v, _) = intercept(&[("Tab.al", table), ("Page.al", &page)], true);
            assert_eq!(
                answer(&v),
                "no",
                "{what}, trap {trap}: {v:#}\n{table}{page}"
            );
        }
    }
    // A control add-in's event.
    for trap in [false, true] {
        let addin = format!(
            "controladdin \"Pw AddIn\"\n{{\n    event Ready()\n}}\npage 50121 \"Pw Page\"\n{{\n    layout\n    {{\n        \
             area(Content)\n        {{\n            usercontrol(U; \"Pw AddIn\")\n            {{\n    trigger Ready()\n{r}            \
             }}\n        }}\n    }}\n{}}}\n",
            trapped_call("CurrPage.Update(false);", trap)
        );
        let (v, _) = intercept(&[("Page.al", &addin)], true);
        assert_eq!(answer(&v), "no", "add-in, trap {trap}: {v:#}");
    }
}

/// ENG-1097: a control add-in's event, a refresh in a trap beside it: a `no`, also when a trap reaches
/// the procedure that closes the page. A trap around the asked code itself still counts.
#[test]
fn only_a_trap_around_the_code_itself_counts_beside_a_control_add_ins_event() {
    let part = "page 50122 \"Pw Part\"\n{\n    trigger OnOpenPage()\n    begin\n        if Again() then;\n    end;\n\n    [TryFunction]\n    \
                local procedure Again()\n    begin\n        CurrPage.Update(false);\n    end;\n}\n";
    let page = |asked: &str, event: &str, more: &str| {
        format!(
            "controladdin \"Pw AddIn\"\n{{\n    event Ready()\n}}\npage 50121 \"Pw Page\"\n{{\n    layout\n    {{\n        \
             area(Content)\n        {{\n            part(P; \"Pw Part\") {{ }}\n            usercontrol(U; \"Pw AddIn\")\n            \
             {{\n                trigger Ready()\n                begin\n                    {event}\n                \
             end;\n            }}\n        }}\n    }}\n{asked}{more}}}\n{part}"
        )
    };
    let closing = "    trigger OnClosePage()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n\n    \
                   local procedure Done()\n    begin\n        CurrPage.Close();\n    end;\n\n";
    let own = "    local procedure Done()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n\n";
    let trapped = trapped_call("Done();", true);
    let plain = trapped_call("Done();", false);
    for (row, asked, event, more, want) in [
        ("the event closes", closing, "CurrPage.Close();", "", "no"),
        (
            "the event closes in a procedure",
            closing,
            "Done();",
            "",
            "no",
        ),
        (
            "a trap reaches that procedure too",
            closing,
            "Done();",
            &*trapped,
            "no",
        ),
        (
            "a call without a trap reaches it too",
            closing,
            "Done();",
            &*plain,
            "no",
        ),
        ("the event runs the code itself", own, "Done();", "", "no"),
        (
            "a trap reaches the code too",
            own,
            "Done();",
            &*trapped,
            "yes",
        ),
    ] {
        let (v, _) = intercept(&[("Page.al", &page(asked, event, more))], true);
        assert_eq!(answer(&v), want, "{row}: {v:#}");
    }
}

/// ENG-1097: closing triggers, a page's own and an extension's, were not measured in a part.
#[test]
fn a_closing_trigger_of_a_part_is_not_judged() {
    let base = "page 50121 \"Pw Page\"\n{\n}\n";
    let host = "page 50122 \"Pw Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n            \
                part(P; \"Pw Page\") { }\n        }\n    }\n}\n";
    for head in ["OnClosePage()", "OnQueryClosePage(): Boolean"] {
        let ext = format!(
            "pageextension 50123 \"Pw Ext\" extends \"Pw Page\"\n{{\n    trigger {head}\n    var\n        \
             Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}}\n"
        );
        for (host, want) in [("", "no"), (host, "unknown")] {
            let files = [
                ("Page.al", base),
                ("Ext.al", ext.as_str()),
                ("Host.al", host),
            ];
            let (v, _) = intercept(&files, true);
            assert_eq!(answer(&v), want, "{head}: {v:#}");
            let own = page_with(head);
            let (v, _) = intercept(&[("Page.al", &own), ("Host.al", host)], true);
            assert_eq!(answer(&v), want, "own {head}: {v:#}");
        }
    }
    // An extension's action too.
    let ext = "pageextension 50123 \"Pw Ext\" extends \"Pw Page\"\n{\n    actions\n    {\n        addlast(Processing)\n        \
               {\n            action(A)\n            {\n                trigger OnAction()\n                var\n                    \
               Target: Codeunit \"Pw Target\";\n                begin\n                    Target.R();\n                end;\n            \
               }\n        }\n    }\n}\n";
    for (host, want) in [("", "no"), (host, "unknown")] {
        let files = [("Page.al", base), ("Ext.al", ext), ("Host.al", host)];
        let (v, _) = intercept(&files, true);
        assert_eq!(answer(&v), want, "OnAction: {v:#}");
    }
}

/// ENG-1097: a table field's `OnValidate` run by the page's field reaches the user; the same trigger
/// run by code in a trap is caught there, whatever the page does.
#[test]
fn a_table_trigger_that_code_calls_in_a_trap_is_never_a_no() {
    let table = "table 50128 \"Pw Field\"\n{\n    fields\n    {\n        field(1; Code; Code[10])\n        {\n            \
                 trigger OnValidate()\n            var\n                Target: Codeunit \"Pw Target\";\n            begin\n                \
                 Target.R();\n            end;\n        }\n    }\n}\n";
    let page = "page 50121 \"Pw Page\"\n{\n    SourceTable = \"Pw Field\";\n    layout\n    {\n        area(Content)\n        {\n            \
                field(Code; Rec.Code) { }\n        }\n    }\n}\n";
    let code = cu(
        50110,
        "C1",
        "    local procedure P()\n    begin\n        if T() then;\n    end;\n\n    [TryFunction]\n    local procedure \
         T()\n    var\n        F: Record \"Pw Field\";\n    begin\n        F.Validate(Code, 'A');\n    end;\n",
    );
    let (v, _) = intercept(&[("Tab.al", table), ("Page.al", page)], true);
    assert_eq!(answer(&v), "no", "{v:#}");
    let (v, _) = intercept(
        &[("Tab.al", table), ("Page.al", page), ("C.al", &code)],
        true,
    );
    assert_eq!(answer(&v), "yes", "{v:#}");
}

/// Each reason for page code that is not judged names the code and says so.
#[test]
fn an_unjudged_page_trigger_names_itself_as_the_reason() {
    for head in [
        "OnInsertRecord(BelowxRec: Boolean): Boolean",
        "OnModifyRecord(): Boolean",
    ] {
        let (a, _, v) = opened(&page_with(head), "Pg.RunModal();", true);
        assert_eq!(a, "unknown", "{v:#}");
        let why = v["payload"]["result"]["blockedBy"][0]["detail"].to_string();
        let name = head.split('(').next().unwrap();
        for part in [name, "alsem does not judge this trigger yet"] {
            assert!(why.contains(part), "{part}: {why}");
        }
    }
}

/// A `no` past a page says in its line whom it is about; one that met no page says nothing.
#[test]
fn a_no_past_a_page_is_about_a_user_in_the_client() {
    let words = "for a user in the client (not for a test that takes the page with a handler)";
    let page = page_with("OnClosePage()");
    let (v, human) = intercept(&[("Page.al", &page)], true);
    assert_eq!(answer(&v), "no", "{v:#}");
    let line = human.lines().find(|l| l.contains("answer:")).unwrap();
    assert!(line.contains(words), "{human}");
    let plain = caller(50110, "C1", "", "Target.R();");
    let (v, human) = intercept(&[("C.al", &plain)], true);
    assert_eq!(answer(&v), "no", "{v:#}");
    assert!(v["payload"]["result"]["clientUserOnly"].is_null(), "{v:#}");
    assert!(!human.contains("in the client"), "{human}");
}

/// Only a `no` that assumes nothing about code the analysis cannot see is called decided. With the
/// switch and ENG-322's own assumption: `unloaded_code_that_may_open_any_page_is_the_named_assumption`.
#[test]
fn a_no_under_an_assumption_is_not_called_decided() {
    let target = TARGET.replace("    procedure R()", "    internal procedure R()");
    let call = caller(50110, "C1", "", "Target.R();");
    let w = ws(&[("Rec.al", TABLE), ("Target.al", &target), ("C.al", &call)]);
    let last = "assumptions: assumeNoDependents (no app outside the program calls it)";
    for (no_deps, words) in [
        (false, "answer: no (every candidate decided) — "),
        (true, "answer: no, under an assumption — "),
    ] {
        let question = "callers-intercept-errors";
        let (v, human) = prove_both(w.path(), "Pw Target::R", question, no_deps);
        assert_eq!(answer(&v), "no", "{v:#}");
        assert!(human.contains(words), "{no_deps}: {human}");
        assert_eq!(human.contains(last), no_deps, "{human}");
    }
}

/// A page chosen at run time may be `Pw Page`: a trap around a call that would hand the error on
/// makes the answer `unknown`, and without a trap it stays `no`.
#[test]
fn a_page_chosen_at_run_time_is_unknown_only_with_a_trap_around_it() {
    for (head, open, want) in [
        ("OnOpenPage()", "Page.RunModal(PageId);", "unknown"),
        ("OnOpenPage()", "Page.Run(PageId);", "no"),
        ("OnInit()", "Page.RunModal(PageId);", "unknown"),
        ("OnInit()", "Page.Run(PageId);", "unknown"),
        ("OnClosePage()", "Page.RunModal(PageId);", "no"),
    ] {
        let page = page_with(head);
        let (a, why, v) = opened(&page, open, true);
        assert_eq!(a, want, "{head} {open}: {v:#}");
        if want == "unknown" {
            assert_eq!(why, ["order-unknown"], "{head} {open}: {v:#}");
        }
        let (a, _, v) = opened(&page, open, false);
        assert_eq!(a, "no", "no trap: {head} {open}: {v:#}");
    }
}

/// The page is opened as another page's `OnInit` runs, both by a page number: the trap around
/// `Page.Run` of the other page gets the error, though only `RunModal` hands on the first one's.
#[test]
fn a_trap_two_pages_up_counts_by_the_page_it_is_around() {
    let own = page_with("OnOpenPage()");
    for (head, want) in [("OnInit()", "unknown"), ("OnOpenPage()", "no")] {
        let outer = format!(
            "page 50124 \"Pw Outer\"\n{{\n    trigger {head}\n    var\n        Id: Integer;\n    begin\n        \
             Page.RunModal(Id);\n    end;\n}}\n"
        );
        let (a, _, v) = opened(&format!("{own}{outer}"), "Page.Run(PageId);", true);
        assert_eq!(a, want, "{head}: {v:#}");
    }
}

/// A checked `Codeunit.Run` around the page is not judged: no `yes` and no `no`
/// rests on it. For a subscriber to the page's event it was a `yes` before, and stays one.
#[test]
fn a_checked_run_around_a_page_is_not_judged() {
    let sub = "page 50121 \"Pw Page\"\n{\n}\n".to_string()
        + &cu(
            50125,
            "Pw Sub",
            "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", 'OnOpenPageEvent', '', false, false)]\n    \
             local procedure S()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
             Target.R();\n    end;\n",
        );
    let runner = cu(
        50124,
        "Pw Runner",
        "    trigger OnRun()\n    begin\n        Page.RunModal(Page::\"Pw Page\");\n    end;\n",
    );
    for (page, want) in [(page_with("OnOpenPage()"), "unknown"), (sub, "yes")] {
        for (stmt, want) in [
            ("if Codeunit.Run(Codeunit::\"Pw Runner\") then;", want),
            ("Codeunit.Run(Codeunit::\"Pw Runner\");", "no"),
        ] {
            let c = caller(50110, "C1", "", stmt);
            let (a, why, v) = page_and(&page, &format!("{runner}{c}"));
            assert_eq!(a, want, "{stmt} {page}: {v:#}");
            if want == "unknown" {
                assert_eq!(why, ["client-not-judged"], "{stmt}: {v:#}");
            }
        }
    }
}

/// Nor were an isolated event and `ErrorBehavior::Collect` around a page; and a page passed by its
/// own trigger stays so when the next one is passed by its event.
#[test]
fn a_trap_alsem_does_not_judge_around_a_page_is_unknown() {
    let sub = |id: u32, name: &str, page: &str, call: &str| {
        cu(
            id,
            name,
            &format!(
                "    [EventSubscriber(ObjectType::Page, Page::\"{page}\", 'OnOpenPageEvent', '', false, false)]\n    \
                 local procedure S()\n    var\n        Target: Codeunit \"Pw Target\";\n        Pg: Page \"Pw Page\";\n    \
                 begin\n        {call}\n    end;\n"
            ),
        )
    };
    let own = page_with("OnOpenPage()");
    let by_event = "page 50121 \"Pw Page\"\n{\n}\n".to_string()
        + &sub(50125, "Pw Sub", "Pw Page", "Target.R();");
    let isolated = "codeunit 50126 \"Pw Pub\"\n{\n    [IntegrationEvent(false, false, true)]\n    \
                    procedure OnIso()\n    begin\n    end;\n\n    local procedure P()\n    begin\n        \
                    OnIso();\n    end;\n}\n"
        .to_string()
        + &cu(
            50127,
            "Pw Iso Sub",
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pw Pub\", 'OnIso', '', false, false)]\n    \
             local procedure S()\n    begin\n        Page.RunModal(Page::\"Pw Page\");\n    end;\n",
        );
    let collect = cu(
        50110,
        "C1",
        "    [ErrorBehavior(ErrorBehavior::Collect)]\n    local procedure P()\n    begin\n        \
         Page.RunModal(Page::\"Pw Page\");\n    end;\n",
    );
    for around in [isolated, collect] {
        for (page, want) in [(&own, "unknown"), (&by_event, "yes")] {
            let (a, why, v) = page_and(page, &around);
            assert_eq!(a, want, "{around} {page}: {v:#}");
            if want == "unknown" {
                assert_eq!(why, ["client-not-judged"], "{around}: {v:#}");
                assert!(kinds(&v).is_empty(), "{around}: {v:#}");
            }
        }
    }
    let two = format!(
        "{own}page 50124 \"Pw Outer\"\n{{\n}}\n{}",
        sub(50125, "Pw Sub", "Pw Outer", "Pg.RunModal();")
    );
    let runner = cu(
        50128,
        "Pw Runner",
        "    trigger OnRun()\n    begin\n        Page.RunModal(Page::\"Pw Outer\");\n    end;\n",
    );
    let c = caller(
        50110,
        "C1",
        "",
        "if Codeunit.Run(Codeunit::\"Pw Runner\") then;",
    );
    let (a, _, v) = page_and(&two, &format!("{runner}{c}"));
    assert_eq!(a, "unknown", "{v:#}");
    // The outer page is a part, and its event is not judged, whatever the inner one was.
    let host = "page 50122 \"Pw Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n            \
                part(P; \"Pw Outer\") { }\n        }\n    }\n}\n";
    let c = caller(50110, "C1", "", "Page.RunModal(Page::\"Pw Host\");");
    let (a, why, v) = page_and(&format!("{two}{host}"), &c);
    assert_eq!(a, "unknown", "{v:#}");
    assert_eq!(why, ["order-unknown"], "{v:#}");
}

/// A trap around a page that the code opens through a name the engine does not resolve, or in a
/// dependency by a number: never a `no`, and a `no` without the trap.
#[test]
fn a_trap_around_a_page_opened_in_a_way_hard_to_follow_is_never_a_no() {
    let own = page_with("OnOpenPage()");
    let attr = |trap: bool| if trap { "    [TryFunction]\n" } else { "" };
    for (trap, want) in [(true, "unknown"), (false, "no")] {
        let call = |call: &str| {
            if trap {
                format!("if {call} then;")
            } else {
                format!("{call};")
            }
        };
        let this = cu(
            50110,
            "C1",
            &format!(
                "    var\n        Pg: Page \"Pw Page\";\n\n    local procedure P()\n    begin\n        {}\n    end;\n\n{}    \
                 local procedure Show()\n    var\n        Pg: Integer;\n    begin\n        this.Pg.RunModal();\n    end;\n",
                call("Show()"),
                attr(trap)
            ),
        );
        let (a, _, v) = page_and(&own, &this);
        assert_eq!(a, want, "this, {trap}: {v:#}");
        let with = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    begin\n        {}\n    end;\n\n{}    local procedure Show()\n    var\n        \
                 Pg: Page \"Pw Page\";\n    begin\n        with Pg do\n            RunModal();\n    end;\n",
                call("Show()"),
                attr(trap)
            ),
        );
        let (a, _, v) = page_and(&own, &with);
        assert_eq!(a, want, "with, {trap}: {v:#}");
        let dep = format!(
            "codeunit 50200 \"Dep Opener\"\n{{\n{}    procedure TryOpen(PageId: Integer)\n    begin\n        \
             Page.RunModal(PageId);\n    end;\n}}\n",
            attr(trap)
        );
        let c = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    var\n        D: Codeunit \"Dep Opener\";\n    begin\n        {}\n    end;\n",
                call("D.TryOpen(Page::\"Pw Page\")")
            ),
        );
        let t = tempfile::tempdir().unwrap();
        let files = [("Target.al", TARGET), ("Page.al", &own), ("C.al", &c)];
        let w = with_dependency(t.path(), &[&dep], &files);
        let (v, _) = prove_mode(&w, "Pw Target::R", "callers-intercept-errors", true, false);
        assert_eq!(answer(&v), want, "dependency, {trap}: {v:#}");
    }
}

/// `Page.RunModal(0, Rec)` opens the table's lookup page, also one that declares no trigger. A
/// part's event is not judged.
#[test]
fn the_event_of_a_lookup_page_without_triggers_leads_to_its_opener() {
    let sub = cu(
        50125,
        "Pw Sub",
        "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", 'OnOpenPageEvent', '', false, false)]\n    \
         local procedure S()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
         Target.R();\n    end;\n",
    );
    let look = |page: &str| {
        format!(
            "table 50123 \"Pw Look\"\n{{\n    LookupPageId = \"{page}\";\n    fields\n    {{\n        \
             field(1; K; Code[10]) {{ }}\n    }}\n}}\npage 50121 \"Pw Page\"\n{{\n}}\n{sub}"
        )
    };
    let host = "page 50122 \"Pw Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n            \
                part(P; \"Pw Page\") { }\n        }\n    }\n}\n";
    let hosted = look("Pw Host") + host;
    let call = |open: &str, trap: bool| {
        let (attr, call) = if trap {
            ("    [TryFunction]\n", "if Show() then;")
        } else {
            ("", "Show();")
        };
        cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    begin\n        {call}\n    end;\n\n{attr}    local procedure Show()\n    \
                 var\n        Look: Record \"Pw Look\";\n    begin\n        {open}\n    end;\n"
            ),
        )
    };
    let (modal, run) = ("Page.RunModal(0, Look);", "Page.Run(0, Look);");
    for (page, open, trap, want) in [
        (look("Pw Page"), modal, true, "yes"),
        (look("Pw Page"), modal, false, "no"),
        (look("Pw Page"), run, true, "no"),
        (hosted.clone(), modal, true, "unknown"),
        (hosted, "Page.RunModal(Page::\"Pw Host\");", true, "unknown"),
    ] {
        let c = call(open, trap);
        let (a, _, v) = page_and(&page, &c);
        assert_eq!(a, want, "{open} {trap} {page}: {v:#}");
        if want == "unknown" {
            let why = v["payload"]["result"]["blockedBy"].to_string();
            assert!(why.contains("can't tell which page opened it"), "{v:#}");
        }
        // It is a page an unloaded app may open, like any other.
        if want == "no" {
            assert!(for_the_client(&v), "{open} {trap}: {v:#}");
            let (v, _) = intercept(&[("Page.al", &page), ("C.al", &c)], false);
            // R is public here, so the page is not the only one named.
            let why = v["payload"]["result"]["blockedBy"].as_array().unwrap();
            let page = "Page \"Pw Page\": an app that is not loaded";
            let names = |b: &serde_json::Value| b["detail"].as_str().unwrap().starts_with(page);
            assert!(why.iter().any(names), "{open} {trap}: {v:#}");
        }
    }
    // A trap on the call itself: the path shown goes down to R.
    let (a, _, v) = page_and(
        &look("Pw Page"),
        &call("asserterror Page.RunModal(0, Look);", false),
    );
    assert_eq!(a, "yes", "{v:#}");
    let path = v["payload"]["result"]["evidence"][0]["path"]
        .as_array()
        .unwrap();
    let shown: Vec<&str> = path.iter().filter_map(|h| h["display"].as_str()).collect();
    assert!(shown.iter().any(|d| d.contains("Pw Sub")), "{v:#}");
    assert!(shown.last().unwrap().contains("Pw Target"), "{v:#}");
}

/// A `TestPage` whose name fits the pages of two apps may be this page.
#[test]
fn a_test_page_whose_name_fits_several_pages_blocks_a_no() {
    let page = page_with("OnClosePage()");
    let test = "codeunit 50126 \"Pw Test\"\n{\n    Subtype = Test;\n    Access = Internal;\n    [Test]\n    \
                procedure T()\n    var\n        TP: TestPage \"Pw Twin\";\n    begin\n        TP.OpenEdit();\n    \
                end;\n}\n";
    let files = [
        ("Target.al", TARGET),
        ("Page.al", page.as_str()),
        ("T.al", test),
    ];
    let (one, two) = (
        "page 50201 \"Pw Twin\"\n{\n}\n",
        "page 50202 \"Pw Twin\"\n{\n}\n",
    );
    for (deps, want) in [(&[one][..], "no"), (&[one, two][..], "unknown")] {
        let t = tempfile::tempdir().unwrap();
        let w = with_dependency(t.path(), deps, &files);
        let (v, _) = prove_mode(&w, "Pw Target::R", "callers-intercept-errors", true, false);
        assert_eq!(answer(&v), want, "{}: {v:#}", deps.len());
    }
}

/// A user opens the page from a report's request page: the code that runs the report is not around it.
#[test]
fn a_page_opened_from_a_request_page_has_no_code_around_it() {
    let report = "report 50112 \"Pw Report\"\n{\n    ProcessingOnly = true;\n    requestpage\n    {\n        \
                  actions\n        {\n            area(Processing)\n            {\n                \
                  action(Go) { RunObject = page \"Pw Page\"; }\n            }\n        }\n    }\n}\n";
    let page = format!("{}{report}", page_with("OnInit()"));
    let (a, _, v) = opened(&page, "Report.Run(Report::\"Pw Report\");", true);
    assert_eq!(a, "no", "{v:#}");
}

/// `opened`'s answer and blockers for `page` and the text of one more file, trapped or not.
fn page_and(page: &str, file: &str) -> (String, Vec<String>, serde_json::Value) {
    let (v, _) = intercept(&[("Page.al", page), ("C.al", file)], true);
    (answer(&v).to_string(), blocked(&v), v)
}

/// The trap is two calls above the one that opens the page, or above a second page.
#[test]
fn a_trap_farther_from_the_page_is_judged_the_same() {
    let own = page_with("OnOpenPage()");
    for (open, want) in [("Pg.RunModal();", "yes"), ("Pg.Run();", "no")] {
        let two_up = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    begin\n        if Outer() then;\n    end;\n\n    [TryFunction]\n    \
                 local procedure Outer()\n    begin\n        Show();\n    end;\n\n    local procedure Show()\n    \
                 var\n        Pg: Page \"Pw Page\";\n    begin\n        {open}\n    end;\n"
            ),
        );
        let (a, _, v) = page_and(&own, &two_up);
        assert_eq!(a, want, "{open}: {v:#}");
        // The page is opened by another page as that one opens, modally.
        let first = "page 50124 \"Pw First\"\n{\n    trigger OnOpenPage()\n    var\n        Pg: Page \"Pw Page\";\n    \
                     begin\n        Pg.RunModal();\n    end;\n}\n";
        let c = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    begin\n        if Show() then;\n    end;\n\n    [TryFunction]\n    \
                 local procedure Show()\n    var\n        Pg: Page \"Pw First\";\n    begin\n        {open}\n    end;\n"
            ),
        );
        let (a, _, v) = page_and(&format!("{own}{first}"), &c);
        assert_eq!(a, want, "over a second page: {open}: {v:#}");
    }
}

/// A subscriber to the page's `OnOpenPageEvent` is judged as `OnOpenPage`; the page's other events
/// are not judged.
#[test]
fn a_trap_around_a_page_whose_event_raises_the_error() {
    let page = "page 50121 \"Pw Page\"\n{\n}\n";
    for (event, opens) in [
        ("OnOpenPageEvent", true),
        ("OnAfterGetRecordEvent", false),
        ("OnClosePageEvent", false),
    ] {
        let sub = cu(
            50125,
            "Pw Sub",
            &format!(
                "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", '{event}', '', false, false)]\n    \
                 local procedure S()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
                 Target.R();\n    end;\n"
            ),
        );
        for open in [
            "Pg.RunModal();",
            "Pg.Run();",
            "Page.Run(Page::\"Pw Page\");",
        ] {
            for trapped in [true, false] {
                let want = match (opens, trapped && open == "Pg.RunModal();") {
                    (false, _) => "unknown",
                    (true, true) => "yes",
                    (true, false) => "no",
                };
                let (a, why, v) = opened(&format!("{page}{sub}"), open, trapped);
                assert_eq!(a, want, "{event} {open} {trapped}: {v:#}");
                if want == "unknown" {
                    assert_eq!(why, ["client-not-judged"], "{event} {open}: {v:#}");
                    assert!(kinds(&v).is_empty(), "{event} {open}: {v:#}");
                }
            }
        }
    }
}

/// In a test session more of a page's errors are caught, so a loaded test that names the page, or
/// one that shows it as a part, as a `TestPage` blocks the `no`. A test of another page does not.
#[test]
fn a_loaded_test_that_may_take_the_page_blocks_a_no() {
    let host = "page 50122 \"Pw Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n            \
                part(P; \"Pw Page\") { }\n        }\n    }\n}\npage 50127 \"Pw Other\"\n{\n}\n";
    for head in ["OnOpenPage()", "OnClosePage()"] {
        // A part's closing trigger is `unknown` without a test.
        let shown = head == "OnOpenPage()";
        let part = if shown {
            "part(P; \"Pw Page\") { }"
        } else {
            ""
        };
        let host = host.replace("part(P; \"Pw Page\") { }", part);
        let pages = format!("{}{host}", page_with(head));
        for (named, want) in [
            ("Pw Page", "unknown"),
            ("Pw Host", if shown { "unknown" } else { "no" }),
            ("Pw Other", "no"),
        ] {
            let test = format!(
                "codeunit 50126 \"Pw Test\"\n{{\n    Subtype = Test;\n    Access = Internal;\n    [Test]\n    \
                 procedure T()\n    var\n        TP: TestPage \"{named}\";\n    begin\n        TP.OpenEdit();\n    \
                 end;\n}}\n"
            );
            let (a, why, v) = page_and(&pages, &test);
            assert_eq!(a, want, "{head} {named}: {v:#}");
            if want == "unknown" {
                assert_eq!(why, ["order-unknown"], "{head} {named}: {v:#}");
                assert!(kinds(&v).is_empty(), "{head} {named}: {v:#}");
            }
        }
    }
}

/// An app that is not loaded may open any page, and trap what it hands on, as it may trap a public
/// procedure that opens this page; past a page chosen at run time the procedure blocks nothing.
/// `--no-dependents` leaves out both, and the answer lists that assumption.
#[test]
fn an_app_that_is_not_loaded_may_open_the_page() {
    let target = TARGET.replace(
        "{\n    procedure",
        "{\n    Access = Internal;\n    procedure",
    );
    assert_ne!(target, TARGET, "precondition: R is internal");
    for (head, handed_on, procedure) in [
        ("OnOpenPage()", true, [true, false, false]),
        ("OnInit()", true, [true, true, false]),
        ("OnClosePage()", false, [false, false, false]),
    ] {
        let opens = ["Pg.RunModal();", "Pg.Run();", "Page.RunModal(PageId);"];
        for (open, procedure) in opens.into_iter().zip(procedure) {
            let c = format!(
                "codeunit 50110 \"C1\"\n{{\n    procedure OpenIt(PageId: Integer)\n    var\n        \
                 Pg: Page \"Pw Page\";\n    begin\n        {open}\n    end;\n}}\n"
            );
            let page = page_with(head);
            let w = ws(&[
                ("Rec.al", TABLE),
                ("Target.al", &target),
                ("Page.al", &page),
                ("C.al", &c),
            ]);
            let ask = |no_deps| {
                prove_both(
                    w.path(),
                    "Pw Target::R",
                    "callers-intercept-errors",
                    no_deps,
                )
                .0
            };
            let v = ask(false);
            let want = if handed_on { "unknown" } else { "no" };
            assert_eq!(answer(&v), want, "{head} {open}: {v:#}");
            let why = v["payload"]["result"]["blockedBy"].as_array();
            let names = |what: &str| {
                why.into_iter().flatten().any(|b| {
                    b["kind"] == "external-callers" && b["detail"].as_str().unwrap().contains(what)
                })
            };
            let page = names("an app that is not loaded may open this page");
            assert_eq!(page, handed_on, "{head} {open}: {v:#}");
            assert_eq!(names("::OpenIt"), procedure, "{head} {open}: {v:#}");
            let v = ask(true);
            assert_eq!(answer(&v), "no", "{head} {open}: {v:#}");
            let assumed = &v["payload"]["result"]["assumptions"];
            assert_eq!(
                assumed,
                &serde_json::json!(["assume-no-dependents"]),
                "{v:#}"
            );
        }
    }
}

/// `t`'s folder with an app that has the source of `dep` as its dependency, and `files`.
fn with_dependency(
    t: &std::path::Path,
    dep: &[&str],
    files: &[(&str, &str)],
) -> std::path::PathBuf {
    std::fs::create_dir_all(t.join(".git")).unwrap();
    let write = |name: &str, text: &str| {
        let p = t.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    let (mut deps, mut sources) = (Vec::new(), Vec::new());
    for (i, text) in dep.iter().enumerate() {
        let app = format!(
            r#""id":"0a5e0000-0000-0000-0000-00000000a0d{i}","name":"Opener Dep {i}","publisher":"probe","version":"1.0.0.0""#
        );
        write(
            &format!("d{i}/app.json"),
            &format!(r#"{{{app},"runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}]}}"#),
        );
        write(&format!("d{i}/src/O.al"), text);
        deps.push(format!("{{{app}}}"));
        sources.push(format!("\"../d{i}\""));
    }
    write(
        "ws/app.json",
        &format!(
            r#"{{"id":"0a5e0000-0000-0000-0000-00000000a001","name":"CallersWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50100,"to":50199}}],"dependencies":[{}]}}"#,
            deps.join(",")
        ),
    );
    write(
        "ws/al-sem.dependencies.json",
        &format!(r#"{{"sources":[{}]}}"#, sources.join(",")),
    );
    write("ws/src/Rec.al", TABLE);
    for (name, text) in files {
        write(&format!("ws/src/{name}"), text);
    }
    t.join("ws")
}

/// An `.app` package of these files.
fn package(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write as _;
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut bytes);
    let opts =
        zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    for (name, text) in files {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let mut package = vec![0u8; 40];
    package.extend_from_slice(bytes.get_ref());
    package
}

/// ENG-1099: a loaded app without source may open a page in a trap by the number our code hands on. It
/// does not know our page, so no symbol shows it: never a `no` then. A number that stays in code alsem
/// reads keeps the `no`, which names the app: the number may come from data. An app without any code
/// (Microsoft's `Application` has no object at all) opens nothing and is not named. One that depends on
/// ours can open the page by name, so it is named with nothing public too.
#[test]
fn a_page_number_handed_on_beside_an_app_without_source_blocks() {
    const CODEUNIT: &str = r#","Codeunits":[{"Id":50250,"Name":"P Open","Methods":[{"Id":1,"Name":"TryOpen","Attributes":[{"Name":"TryFunction"}],"ReturnTypeDefinition":{"Name":"Boolean"},"Parameters":[{"Name":"PageId","TypeDefinition":{"Name":"Integer"}}]},{"Id":2,"Name":"Open","Parameters":[{"Name":"PageId","TypeDefinition":{"Name":"Integer"}}]},{"Id":3,"Name":"Show","Parameters":[{"Name":"T","TypeDefinition":{"Name":"Text"}}]},{"Id":4,"Name":"OnAsk","Attributes":[{"Name":"IntegrationEvent","Arguments":[{"Value":"False"},{"Value":"False"}]}],"Parameters":[{"Name":"PageId","IsVar":true,"TypeDefinition":{"Name":"Integer"}}]}]},{"Id":50121,"Name":"P Same"}],"Reports":[{"Id":50254,"Name":"P Rep"}],"Tables":[{"Id":50253,"Name":"P Setup","Fields":[{"Id":1,"Name":"Number","TypeDefinition":{"Name":"Integer"}}],"Methods":[{"Id":5,"Name":"OpenPage","Parameters":[{"Name":"PageId","TypeDefinition":{"Name":"Integer"}}]},{"Id":6,"Name":"Get","Parameters":[{"Name":"PageId","TypeDefinition":{"Name":"Integer"}},{"Name":"Modal","TypeDefinition":{"Name":"Boolean"}}]}]}]"#;
    // Symbols list a codeunit without a public method, and an internal one, as well.
    const QUIET: &str = r#","Codeunits":[{"Id":50252,"Name":"P Quiet"}]"#;
    const CARD: &str = r#","Pages":[{"Id":50260,"Name":"P Card"}]"#;
    const ENUM: &str =
        r#","EnumTypes":[{"Id":50251,"Name":"P Kind","Values":[{"Name":"A","Ordinal":0}]}]"#;
    let page = page_with("OnOpenPage()");
    let target = TARGET.replace("\n{\n", "\n{\n    Access = Internal;\n");
    let code = |stmts: &str| {
        cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    var\n        D: Codeunit \"P Open\";\n        Id: Integer;\n        T: Text;\n        \
                 Pg: Page \"Pw Page\";\n        Pages: array[2] of Page \"Pw Page\";\n        R: Record \"Pw Rec\";\n        \
                 Own: Codeunit \"Pw Target\";\n        \"D Q\": Codeunit \"P Open\";\n        Ds: array[2] of Codeunit \"P Open\";\n        \
                 S: Record \"P Setup\";\n        \"Pg Q\": Page \"Pw Page\";\n        Rp: Report \"P Rep\";\n        OBJECTID: Integer;\n    \
                 begin\n        {stmts}\n    end;\n\n    local procedure GetD() D: Codeunit \"P Open\"\n    begin\n    end;\n\n    \
                 local procedure Keep(N: Integer)\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    \
                 local procedure OnOpen(N: Integer)\n    begin\n    end;"
            ),
        )
    };
    // The app's own procedure, called by its bare name.
    let inherited = "tableextension 50131 \"Pw Setup\" extends \"P Setup\"\n{\n    procedure Go()\n    begin\n        \
                     OpenPage(50121);\n    end;\n}\n"
        .to_string();
    let table = |property: &str| {
        format!(
            "table 50129 \"Pw Look\"\n{{\n    {property} = \"Pw Page\";\n    fields\n    {{\n        field(1; K; Integer) {{ }}\n    \
             }}\n}}\n"
        )
    };
    let subscriber = cu(
        50110,
        "C1",
        "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"P Open\", 'OnAsk', '', false, false)]\n    local procedure \
         Asked(var PageId: Integer)\n    begin\n        PageId := Page::\"Pw Page\";\n    end;",
    );
    let returned = cu(
        50110,
        "C1",
        "    procedure Number(): Integer\n    begin\n        exit(Page::\"Pw Page\");\n    end;",
    );
    let number_returned = returned.replace("Page::\"Pw Page\"", "50121");
    let attribute = cu(
        50110,
        "C1",
        "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", 'OnClosePageEvent', '', false, false)]\n    local \
         procedure Closed()\n    begin\n    end;",
    );
    let tells = "    procedure Tell()\n    var\n        D: Codeunit \"P Open\";\n    begin\n        \
                 D.Show(CurrPage.ObjectId(false));\n    end;\n}\n";
    let from_extension = format!("pageextension 50124 \"Pw Ext\" extends \"Pw Page\"\n{{\n{tells}");
    let from_other_page = format!("page 50125 \"Pw Other\"\n{{\n{tells}");
    let from_report =
        format!("report 50126 \"Pw Rep\"\n{{\n{tells}").replace("CurrPage", "CurrReport");
    let handed = "Id := Page::\"Pw Page\";";
    // A page field's source: outside any routine.
    let field = |source: &str| {
        format!(
            "page 50127 \"Pw Field\"\n{{\n    layout\n    {{\n        area(Content)\n        {{\n            field(F; {source}) {{ }}\n        \
             }}\n    }}\n    var\n        D: Codeunit \"P Open\";\n        Own: Codeunit \"Pw Target\";\n\n    \
             local procedure Flag(T: Text; N: Integer): Boolean\n    begin\n    end;\n}}\n"
        )
    };
    // The page of the app without source, opened by it; and our page, by the same extension.
    let extends = |base: &str| {
        page_with("OnOpenPage()")
            .replace(
                "page 50121 \"Pw Page\"",
                &format!("pageextension 50128 \"Pw More\" extends \"{base}\""),
            )
            .replace("    SourceTable = \"Pw Rec\";\n", "")
    };
    // Two pages of this name, ours and a dependency's: neither is the page asked about.
    let twin = format!(
        "page 50130 \"Twin\"\n{{\n}}\n{}",
        code("Id := Page::\"Twin\";")
    );
    // ENG-1186: the names in the body of an extension that some builds have are no arguments
    // outside a routine: its call has an edge, and hands on `Twin`.
    let in_an_arm = format!(
        "page 50130 \"Twin\"\n{{\n}}\n#if X\n{}#endif\n",
        from_extension.replace("CurrPage.ObjectId(false)", "Page::\"Twin\"")
    );
    // The table's event, on the table of that app, has a subscriber.
    let validated = code("S.Validate(Number, 50121); // subscribed")
        + &cu(
            50111,
            "C2",
            "    [EventSubscriber(ObjectType::Table, Database::\"P Setup\", 'OnAfterValidateEvent', 'Number', false, false)]\n    \
             local procedure Validated(var Rec: Record \"P Setup\")\n    begin\n    end;",
        );
    // The page's event has a subscriber too.
    let opened = |stmts: &str| {
        code(stmts)
            + &cu(
                50111,
                "C2",
                "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", 'OnOpenPageEvent', '', false, false)]\n    \
                 local procedure Opened(var Rec: Record \"Pw Rec\")\n    begin\n    end;",
            )
    };
    const NO: &str = "";
    const ITS: &str = " may hand on its number, and an app without source (Pack Dep) may open it";
    const ANY: &str =
        " may hand on any page's number, and an app without source (Pack Dep) may open it";
    const OWNER: &str = "it belongs to Pack Dep, an app without source, which may open it";
    let mut wrong: Vec<String> = Vec::new();
    // (code beside the page, the objects of the app without source, why that blocks)
    for (what, objects, why) in [
        (code("if D.TryOpen(Page::\"Pw Page\") then;"), CODEUNIT, ITS),
        (
            code("Id := Page::\"Pw Page\";\n        D.Open(Id);"),
            CODEUNIT,
            ITS,
        ),
        (code("D.Open(Page::\"Pw Page\" + 0);"), CODEUNIT, ITS),
        (from_extension, CODEUNIT, ITS),
        (subscriber, CODEUNIT, ITS),
        (returned, CODEUNIT, ITS),
        (table("LookupPageId"), CODEUNIT, ITS),
        (table("DrillDownPageId"), CODEUNIT, ITS),
        (
            table("LookupPageId").replace("= \"", "= Pw.Pages.\""),
            CODEUNIT,
            ITS,
        ),
        (code("Page.Run(Page::\"Pw Page\");"), CODEUNIT, NO),
        (code("Page.RunModal((Page::\"Pw Page\"));"), CODEUNIT, NO),
        (code("if Id = Page::\"Pw Page\" then;"), CODEUNIT, NO),
        (code("if Id in [Page::\"Pw Page\", 5] then;"), CODEUNIT, NO),
        (
            code("case Id of\n            Page::\"Pw Page\":\n                ;\n        end;"),
            CODEUNIT,
            NO,
        ),
        (attribute, CODEUNIT, NO),
        (from_other_page, CODEUNIT, NO),
        (from_report, CODEUNIT, NO),
        (twin, CODEUNIT, NO),
        (in_an_arm, CODEUNIT, NO),
        // A plain number is a page's only where the app without source gets it.
        (code("D.Open((50121));"), CODEUNIT, ITS),
        (code("\"D Q\".Open(50121);"), CODEUNIT, ITS),
        (code("Ds[1].Open(50121);"), CODEUNIT, ITS),
        (code("GetD().Open(50121);"), CODEUNIT, ITS),
        (code("with D do\n            Open(50121);"), CODEUNIT, ITS),
        (code("S.OpenPage(50121);"), CODEUNIT, ITS),
        (inherited, CODEUNIT, ITS),
        // The table's own `Get` may take it, and such an app may subscribe to the event.
        (code("S.Get(50121, true);"), CODEUNIT, ITS),
        (code("OnOpen(50121);"), CODEUNIT, ITS),
        // Not known where it lands.
        (code("Own.Missing(50121);"), CODEUNIT, ITS),
        (code("D.Open(50122);"), CODEUNIT, NO),
        (code("Id := 50121;"), CODEUNIT, NO),
        (code("T := CopyStr(T, 1, 50121);"), CODEUNIT, NO),
        (code("Codeunit.Run(50121);"), CODEUNIT, NO),
        (code("StartSession(Id, 50121);"), CODEUNIT, NO),
        (code("Keep(50121);"), CODEUNIT, NO),
        (code("S.Validate(Number, 50121);"), CODEUNIT, NO),
        (validated, CODEUNIT, NO),
        (opened("Page.RunModal(50121);"), CODEUNIT, NO),
        (
            opened("Page.RunModal(50121);\n        D.Open(50121);"),
            CODEUNIT,
            ITS,
        ),
        (number_returned, CODEUNIT, NO),
        // `ObjectId()` is what its variable is.
        (code("T := Pg.ObjectId(false);"), CODEUNIT, ITS),
        (code("T := Pg.\"ObjectId\"(false);"), CODEUNIT, ITS),
        (code("T := \"Pg Q\".ObjectId(false);"), CODEUNIT, ITS),
        (code("T := R.ObjectId;"), CODEUNIT, NO),
        (code("T := Rp.ObjectId(false);"), CODEUNIT, NO),
        (code("T := Rec.ObjectId;"), CODEUNIT, NO),
        (code("OBJECTID := 1;"), CODEUNIT, NO),
        (code("T := Pages[1].ObjectId(false);"), CODEUNIT, ANY),
        (
            code("T := Pages[1].ObjectId(false);\n        Id := Page::\"Pw Page\";"),
            CODEUNIT,
            ITS,
        ),
        (
            code("with Pg do\n            T := ObjectId(false);"),
            CODEUNIT,
            ANY,
        ),
        (
            code("with Pg do\n            T := ObjectId;"),
            CODEUNIT,
            ANY,
        ),
        // Outside a routine only the text of the arguments is known.
        (field("Flag(Pg.\"ObjectId\"(false), 1)"), CODEUNIT, ANY),
        (field("D.TryOpen(Page::\"Pw Page\")"), CODEUNIT, ANY),
        (field("D.TryOpen(Rec.K)"), CODEUNIT, ANY),
        (field("Flag(')', Page :: \"Pw Page\")"), CODEUNIT, ANY),
        (field("Flag('Page::', 1)"), CODEUNIT, NO),
        (field("D.TryOpen()"), CODEUNIT, NO),
        (field("Own.Total(1)"), CODEUNIT, NO),
        (extends("P Card"), CARD, OWNER),
        (extends("Pw Page"), CARD, NO),
        (code("Id := 1;"), QUIET, NO),
        (code(handed), ENUM, NO),
        (code(handed), "", NO),
    ] {
        let blocks = why != NO;
        let t = tempfile::tempdir().unwrap();
        let files = [
            ("Target.al", target.as_str()),
            ("Page.al", page.as_str()),
            ("C.al", what.as_str()),
        ];
        let w = with_dependency(t.path(), &["page 50290 \"Twin\"\n{\n}\n"], &files);
        let guid = "0a5e0000-0000-0000-0000-00000000a0e0";
        let symbols = format!(
            r#"{{"RuntimeVersion":"13.0","AppId":"{guid}","Name":"Pack Dep","Publisher":"probe","Version":"1.0.0.0"{objects}}}"#
        );
        // Our app depends on the package, or the package on ours.
        let dependent = objects == QUIET;
        let needs = if dependent {
            r#"<Dependencies><Dependency Id="0a5e0000-0000-0000-0000-00000000a001" Name="CallersWs" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        } else {
            ""
        };
        let manifest = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><Package xmlns="http://schemas.microsoft.com/navx/2015/manifest"><App Id="{guid}" Name="Pack Dep" Publisher="probe" Version="1.0.0.0" Runtime="13.0" />{needs}</Package>"#
        );
        std::fs::create_dir_all(w.join(".alpackages")).unwrap();
        std::fs::write(
            w.join(".alpackages/probe_Pack Dep_1.0.0.0.app"),
            package(&[
                ("NavxManifest.xml", &manifest),
                ("SymbolReference.json", &symbols),
            ]),
        )
        .unwrap();
        let app = std::fs::read_to_string(w.join("app.json")).unwrap();
        let both = app.replace(
            "\"dependencies\":[",
            &format!(
                r#""dependencies":[{{"id":"{guid}","name":"Pack Dep","publisher":"probe","version":"1.0.0.0"}},"#
            ),
        );
        assert_ne!(app, both);
        if !dependent {
            std::fs::write(w.join("app.json"), both).unwrap();
        }
        for switch in [false, true] {
            let at = format!("{switch} {objects:.12} {what}");
            let (v, human) = prove_mode(
                &w,
                "Pw Target::R",
                "callers-intercept-errors",
                switch,
                false,
            );
            let r = &v["payload"]["result"];
            let opened: Vec<&str> = (r["blockedBy"].as_array().unwrap().iter())
                .filter(|b| b["kind"] == "order-unknown")
                .map(|b| b["detail"].as_str().unwrap())
                .collect();
            // All such rows at once, each with its own code only.
            if opened.len() != usize::from(blocks) || !opened.iter().all(|d| d.contains(why)) {
                let field = what.lines().find(|l| l.contains("field(F;"));
                let body = what.split_once("begin\n").map(|(_, c)| c);
                let body = body.and_then(|c| c.split("end;").next());
                let body = body.filter(|c| !c.trim().is_empty());
                let code = field.or(body).unwrap_or(&what);
                let code = code.split_whitespace().collect::<Vec<_>>().join(" ");
                wrong.push(format!(
                    "{switch} {objects:.12} {code} => {opened:?}, not {why}"
                ));
                continue;
            }
            if let [detail] = opened[..] {
                // The place it names is the line that hands the number on.
                if why != OWNER {
                    let (_, line) = detail.split_once("C.al:").unwrap();
                    let line: usize = line[..line.find(' ').unwrap()].parse().unwrap();
                    let text = what.lines().nth(line - 1).unwrap();
                    assert!(
                        ["Page::", "50121", "ObjectId", "PageId", "field(F"]
                            .iter()
                            .any(|n| text.contains(n)),
                        "{at}: {detail}"
                    );
                }
            }
            let want = if blocks || !switch { "unknown" } else { "no" };
            assert_eq!(answer(&v), want, "{at}: {v:#}");
            // Only a `no` rests on it, and only where the app has code.
            let named = serde_json::json!({
                "count": 1, "examples": ["Pack Dep"], "kinds": {"unread-app-opens-page": 1},
            });
            let assumed = want == "no" && [CODEUNIT, QUIET, CARD].contains(&objects);
            assert_eq!(r["assumedUnseenCode"] == named, assumed, "{at}: {v:#}");
            assert_eq!(r["assumedUnseenCode"].is_null(), !assumed, "{at}: {v:#}");
            let words = "assuming that no code the analysis cannot see catches it: an app without \
                         source that may open the page (Pack Dep)";
            assert_eq!(human.contains(words), assumed, "{at}: {human}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A dependency's codeunit that opens a page chosen at run time, and what calls it.
const DEP_OPENER: &str = "codeunit 50200 \"Dep Opener\"\n{\n    Access = Internal;\n\n    procedure OpenAny(PageId: Integer)\n    \
         begin\n        Page.RunModal(PageId);\n    end;\n\n    procedure Above()\n    begin\n        \
         OpenAny(1);\n    end;\n}\n";

/// ENG-322: a dependency's code that may open any page, and what calls it, is not loaded for this
/// question. That is the named assumption, not one blocker for each such routine.
#[test]
fn unloaded_code_that_may_open_any_page_is_the_named_assumption() {
    let t = tempfile::tempdir().unwrap();
    let page = page_with("OnOpenPage()");
    let files = [("Target.al", TARGET), ("Page.al", page.as_str())];
    let w = with_dependency(t.path(), &[DEP_OPENER], &files);
    // Without the switch the page itself has unseen callers, so there is no `no` to qualify.
    let (v, _) = prove_mode(&w, "Pw Target::R", "callers-intercept-errors", false, false);
    assert_eq!(answer(&v), "unknown", "{v:#}");
    let openers = &v["payload"]["result"]["assumedUnseenCode"];
    assert!(openers.is_null(), "{v:#}");
    let (v, human) = prove_mode(&w, "Pw Target::R", "callers-intercept-errors", true, false);
    assert_eq!(answer(&v), "no", "{v:#}");
    assert_eq!(
        v["payload"]["result"]["assumptions"],
        serde_json::json!(["assume-no-dependents"]),
        "{v:#}"
    );
    // The opener first, then what calls it.
    let openers = &v["payload"]["result"]["assumedUnseenCode"];
    assert_eq!(openers["count"], 2, "{v:#}");
    let kinds = serde_json::json!({"opens-any-page": 2});
    assert_eq!(openers["kinds"], kinds, "{v:#}");
    // ENG-1099: the key's old name is gone, not kept beside the new one.
    assert!(!v.to_string().contains("assumedPageOpeners"), "{v:#}");
    let name = |i: usize| openers["examples"][i].as_str().unwrap().to_string();
    assert!(name(0).contains("::OpenAny"), "{v:#}");
    assert!(name(1).contains("::Above"), "{v:#}");
    let line = human.lines().find(|l| l.contains("answer:")).unwrap();
    assert!(
        line.contains("answer: no, under an assumption — ")
            && line.contains("for a user in the client")
            && line.contains(&format!(
                "assuming that no code the analysis cannot see catches it: code that may open any \
                 page ({} and 1 more)",
                name(0)
            ))
            && human.contains("assumptions: assumeNoDependents ("),
        "{human}"
    );
}

/// The kept walk above the openers is kept per what `Page.Run` hands on: on one model each question
/// gets its own, whichever comes first.
#[test]
fn each_way_to_open_a_page_has_its_own_kept_openers() {
    use crate::engine::l5::prove::{ProveJob, ProveRunResult};
    let target = TARGET.replace(
        "{\n    procedure",
        "{\n    procedure R2()\n    begin\n    end;\n\n    procedure",
    );
    let page = page_with("OnOpenPage()").replace(
        "    trigger",
        "    trigger OnInit()\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        \
         Target.R2();\n    end;\n\n    trigger",
    );
    let open = cu(
        50110,
        "C1",
        "    local procedure P()\n    begin\n        if OpenIt(1) then;\n    end;\n\n    [TryFunction]\n    \
         local procedure OpenIt(PageId: Integer)\n    begin\n        Page.Run(PageId);\n    end;\n",
    );
    let w = ws(&[
        ("Rec.al", TABLE),
        ("Target.al", &target),
        ("Page.al", &page),
        ("C.al", &open),
    ]);
    let needs = crate::program::inputs::WorkspaceNeeds {
        build_only: false,
        fingerprint_rows: true,
    };
    let inputs = crate::program::inputs::WorkspaceInputs::read(w.path(), &needs);
    // (the routine, the answer: only an `OnInit`'s error comes out of `Page.Run`)
    let rows = [("Pw Target::R2", "unknown"), ("Pw Target::R", "no")];
    for order in [[0, 1], [1, 0]] {
        let [a, b] = order.map(|i: usize| ProveJob {
            detectors: crate::engine::l5::detectors::default_detectors(),
            inputs: &inputs,
            routine_selector: rows[i].0,
            question_text: "callers-intercept-errors",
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
        });
        let mut got = Vec::new();
        crate::engine::batch::drive(&[&a, &b], &mut |_, doc, _| {
            let r = doc
                .one::<Result<ProveRunResult, String>>()
                .unwrap()
                .unwrap();
            let v: serde_json::Value = serde_json::from_str(&r.json_text).unwrap();
            got.push(answer(&v).to_string());
            0
        });
        let want = order.map(|i| rows[i].1);
        assert_eq!(got, want, "{order:?}");
    }
}

/// Above a page a call whose target is not known blocks nothing, unless its result is tested: it
/// may be a try call.
#[test]
fn a_tested_call_of_an_unknown_target_above_a_page_blocks_a_no() {
    let own = page_with("OnOpenPage()");
    let show = cu(
        50111,
        "Shower",
        "    [TryFunction]\n    procedure Show()\n    var\n        Pg: Page \"Pw Page\";\n    begin\n        \
         Pg.RunModal();\n    end;\n",
    );
    for (stmt, want) in [
        ("if Thing.Show() then;", "unknown"),
        ("Thing.Show();", "no"),
    ] {
        let c = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P()\n    var\n        Thing: Codeunit \"Not Loaded\";\n    begin\n        \
                 {stmt}\n    end;\n"
            ),
        );
        let (a, why, v) = page_and(&own, &format!("{show}{c}"));
        assert_eq!(a, want, "{stmt}: {v:#}");
        if want == "unknown" {
            assert_eq!(why, ["order-unknown"], "{stmt}: {v:#}");
        }
    }
}

/// `Report.RunRequestPage` gives its parameters back as text and catches nothing;
/// `Report.SaveAs` gives a Boolean, so it may.
#[test]
fn a_request_page_whose_result_is_kept_traps_nothing() {
    let own = page_with("OnOpenPage()");
    let report = "report 50112 \"Opens Page\"\n{\n    ProcessingOnly = true;\n\n    \
                  trigger OnPreReport()\n    var\n        Pg: Page \"Pw Page\";\n    begin\n        \
                  Pg.RunModal();\n    end;\n}\n";
    for (stmt, want) in [
        ("Params := Report.RunRequestPage(Id);", "no"),
        (
            "Ok := Report.SaveAs(Id, '', ReportFormat::Pdf, 'x.pdf');",
            "unknown",
        ),
    ] {
        let c = cu(
            50110,
            "C1",
            &format!(
                "    local procedure P(Id: Integer)\n    var\n        Params: Text;\n        \
                 Ok: Boolean;\n    begin\n        {stmt}\n    end;\n"
            ),
        );
        let (a, why, v) = page_and(&own, &format!("{report}{c}"));
        assert_eq!(a, want, "{stmt}: {v:#}");
        if want == "unknown" {
            assert_eq!(why, ["order-unknown"], "{stmt}: {v:#}");
        }
    }
}

/// A caller nobody can see (here of an event nobody raises) blocks a `no` when its code opens this
/// page; when that code can open any page, the `no` names what it assumes.
#[test]
fn a_hidden_caller_blocks_only_above_code_that_opens_this_page() {
    let own = page_with("OnOpenPage()");
    let publisher = cu(
        50111,
        "Raiser",
        "    [IntegrationEvent(false, false)]\n    \
         local procedure OnRaise()\n    begin\n    end;\n",
    );
    for (open, want) in [
        ("Pg.RunModal();", "unknown"),
        ("Pg.Run();", "no"),
        ("Page.RunModal(Id);", "no"),
    ] {
        let c = format!(
            "codeunit 50110 \"C1\"\n{{\n    Access = Internal;\n    EventSubscriberInstance = Manual;\n\n    \
             [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Raiser\", 'OnRaise', '', false, false)]\n    \
             local procedure S()\n    var\n        Id: Integer;\n        Pg: Page \"Pw Page\";\n    begin\n        {open}\n    end;\n}}\n"
        );
        let (a, why, v) = page_and(&own, &format!("{publisher}{c}"));
        assert_eq!(a, want, "{open}: {v:#}");
        if want == "unknown" {
            assert_eq!(why, ["hidden-callers"], "{open}: {v:#}");
        } else {
            // The opener of this page is known, and `Page.Run` does not hand the error on.
            let assumed = !v["payload"]["result"]["assumedUnseenCode"].is_null();
            assert_eq!(assumed, open == "Page.RunModal(Id);", "{open}: {v:#}");
        }
    }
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
    let out = package(&[
        ("NavxManifest.xml", &manifest),
        ("SymbolReference.json", &symbols),
    ]);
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

/// ENG-1116: an entry of roots.config.json names one trigger, but the job queue runs a whole report.
/// Each row: the named trigger, the trigger that calls R, the answer.
///
/// DISCRIMINATION: recorded in the commit.
#[test]
fn a_named_trigger_stands_for_what_the_platform_runs_with_it() {
    let files = [("Core.al", TRIGGERS_CORE), ("Objects.al", TRIGGERS_OBJECTS)];
    let w = ws(&files);
    let report = "Report/50121";
    let (port, page, codeunit) = ("XMLport/50122", "Page/50123", "Codeunit/50124");
    let (job, web) = ("job-queue-entrypoint", "web-service-exposed");
    let mut wrong = Vec::new();
    for (object, named, kind, r, want) in [
        (report, "OnPreReport", job, "Pre", "yes"),
        (report, "OnPreReport", job, "Item", "yes"),
        (report, "OnPreReport", job, "Second", "yes"),
        (report, "OnPreReport", job, "Extension", "yes"),
        (report, "OnPreReport", job, "RequestInit", "yes"),
        (report, "OnPreReport", job, "RequestOpen", "unknown"),
        (report, "OnPreReport", job, "RequestClose", "unknown"),
        (report, "OnPreReport", job, "RequestRow", "unknown"),
        (report, "OnPreReport", job, "RequestField", "unknown"),
        (report, "OnPreReport", job, "RequestLookup", "no"),
        (report, "OnPreReport", job, "RequestAfterLookup", "no"),
        (report, "OnPreReport", job, "ExtensionItem", "yes"),
        (report, "OnPreReport", job, "ExtensionField", "unknown"),
        (report, "OnPreReport", job, "ReportHelper", "no"),
        (report, "OnPreReport", job, "MadeUp", "unknown"),
        // Two data items' triggers have this name; which one was meant does not matter.
        (report, "OnPreDataItem", job, "Pre", "yes"),
        (report, "OnPreDataItem", job, "OtherReport", "no"),
        // Three have this name, one of them the request page's.
        (report, "OnAfterGetRecord", job, "Item", "yes"),
        (report, "OnAfterGetRecord", job, "Second", "yes"),
        (report, "OnAfterGetRecord", job, "RequestRow", "unknown"),
        (report, "OnAfterGetRecord", job, "OtherReport", "no"),
        // The request page's own trigger, named exactly: the report runs, this one may.
        (report, "OnClosePage", job, "RequestClose", "unknown"),
        (report, "OnClosePage", job, "Item", "yes"),
        // Its report is not loaded.
        (
            "ReportExtension/50128",
            "OnPreReport",
            job,
            "OtherReport",
            "unknown",
        ),
        ("ReportExtension/50128", "Helper", job, "OtherReport", "no"),
        // Two fields' lookups: only one of them counts.
        (report, "OnLookup", job, "OtherReport", "unknown"),
        (report, "OnPreReport", job, "OtherReport", "no"),
        // From another trigger, and a claim that is no way to start it.
        (report, "OnInit", job, "Pre", "yes"),
        (report, "OnPreReport", "install-codeunit", "Item", "no"),
        // A procedure stands alone, also a report's.
        (report, "Helper", job, "ReportHelper", "yes"),
        (report, "Helper", job, "Pre", "no"),
        (port, "OnPreXmlPort", web, "Element", "yes"),
        (port, "OnPreXmlPort", web, "PortRequestInit", "unknown"),
        (port, "OnPreXmlPort", web, "TableInsert", "unknown"),
        (page, "OnOpenPage", web, "PageOpen", "yes"),
        (page, "OnOpenPage", web, "PageRow", "unknown"),
        (page, "OnOpenPage", web, "PageField", "unknown"),
        (page, "OnOpenPage", web, "PageExtension", "unknown"),
        (page, "OnOpenPage", web, "PartRow", "unknown"),
        (page, "OnOpenPage", web, "TableInsert", "unknown"),
        (page, "OnOpenPage", web, "PageAction", "no"),
        (page, "OnOpenPage", web, "PageLookup", "no"),
        (codeunit, "Named", web, "Named", "yes"),
        (codeunit, "Named", web, "Other", "no"),
        (codeunit, "Named", web, "FromRun", "no"),
        (codeunit, "OnRun", job, "FromRun", "yes"),
        (codeunit, "OnRun", job, "Named", "no"),
    ] {
        let config = format!(
            r#"{{"version":1,"roots":[{{"id":"my entry","target":{{"objectId":"0a5e0000-0000-0000-0000-00000000a001/{object}","routineName":"{named}"}},"kinds":["{kind}"]}}]}}"#
        );
        let empty = r#"{"version":1,"roots":[]}"#;
        for (config, want) in [(config.as_str(), want), (empty, "no")] {
            std::fs::write(w.path().join("roots.config.json"), config).unwrap();
            let question = "callers-may-run-noninteractive";
            let v = prove_json(w.path(), &format!("Pw Core::{r}"), question, true);
            let at = format!("{named} {r} {config}: {v:#}");
            // What the message says of a name that fits several routines.
            let several = match (config, named) {
                (c, _) if c == empty => "",
                (_, "OnPreDataItem" | "OnAfterGetRecord") => "read it as a run of the whole object",
                (_, "OnLookup") => "takes the others for entry points",
                _ => "",
            };
            let said = v["diagnostics"].to_string();
            if !said.contains(several) || said.contains("not-used") == several.is_empty() {
                wrong.push(format!("{named} {r}: the message is {said}"));
            }
            if answer(&v) != want {
                wrong.push(format!("{object} {named} {r}: {}, not {want}", answer(&v)));
                continue;
            }
            let result = &v["payload"]["result"];
            let (said, by_another) = match want {
                "yes" => (
                    &result["evidence"][0]["detail"],
                    r != "Pre" || named != "OnPreReport",
                ),
                "unknown" => {
                    assert_eq!(blocked(&v), ["publication-unknown"], "{at}");
                    (&result["blockedBy"][0]["detail"], true)
                }
                _ => continue,
            };
            // The entry and the trigger it names, where that is not the way in itself.
            let own = named == "OnLookup"
                || matches!(r, "PageOpen" | "Named" | "FromRun" | "ReportHelper");
            let said = said.as_str().unwrap();
            if named == "OnAfterGetRecord" {
                // An internal id decides which of the three the text names.
                continue;
            }
            let names = said.contains("entry \"my entry\" of roots.config.json names")
                && said.contains(&format!("::{named}"));
            assert_eq!(names, by_another && !own, "{at}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const TRIGGERS_CORE: &str = r#"codeunit 50120 "Pw Core"
{
    Access = Internal;
    procedure Pre() begin end;
    procedure Item() begin end;
    procedure Second() begin end;
    procedure Extension() begin end;
    procedure RequestInit() begin end;
    procedure RequestOpen() begin end;
    procedure RequestClose() begin end;
    procedure RequestRow() begin end;
    procedure RequestField() begin end;
    procedure RequestLookup() begin end;
    procedure RequestAfterLookup() begin end;
    procedure ExtensionItem() begin end;
    procedure ExtensionField() begin end;
    procedure MadeUp() begin end;
    procedure ReportHelper() begin end;
    procedure OtherReport() begin end;
    procedure Element() begin end;
    procedure PortRequestInit() begin end;
    procedure PageOpen() begin end;
    procedure PageRow() begin end;
    procedure PageField() begin end;
    procedure PageExtension() begin end;
    procedure PartRow() begin end;
    procedure TableInsert() begin end;
    procedure PageAction() begin end;
    procedure PageLookup() begin end;
    procedure Named() begin end;
    procedure Other() begin end;
    procedure FromRun() begin end;
}
"#;

const TRIGGERS_OBJECTS: &str = r#"table 50120 "Pw Row"
{
    fields { field(1; K; Integer) { } }
    trigger OnInsert() var C: Codeunit "Pw Core"; begin C.TableInsert(); end;
}
report 50121 "Pw Report"
{
    dataset
    {
        dataitem(First; "Pw Row") { trigger OnPreDataItem() begin end; trigger OnAfterGetRecord() var C: Codeunit "Pw Core"; begin C.Item(); end; }
        dataitem(Next; "Pw Row") { trigger OnPreDataItem() begin end; trigger OnAfterGetRecord() var C: Codeunit "Pw Core"; begin C.Second(); end; }
    }
    requestpage
    {
        layout { area(Content) { field(G; F) { trigger OnLookup(var PwFound: Text): Boolean begin end; } field(F; F) {
            trigger OnValidate() var C: Codeunit "Pw Core"; begin C.RequestField(); end;
            trigger OnLookup(var PwFound: Text): Boolean var C: Codeunit "Pw Core"; begin C.RequestLookup(); end;
            trigger OnAfterLookup(PwChosen: RecordRef) var C: Codeunit "Pw Core"; begin C.RequestAfterLookup(); end;
        } } }
        trigger OnInit() var C: Codeunit "Pw Core"; begin C.RequestInit(); end;
        trigger OnOpenPage() var C: Codeunit "Pw Core"; begin C.RequestOpen(); end;
        trigger OnClosePage() var C: Codeunit "Pw Core"; begin C.RequestClose(); end;
        trigger OnAfterGetRecord() var C: Codeunit "Pw Core"; begin C.RequestRow(); end;
    }
    trigger OnPreReport() var C: Codeunit "Pw Core"; begin C.Pre(); end;
    trigger OnPwMadeUp() var C: Codeunit "Pw Core"; begin C.MadeUp(); end;
    internal procedure Helper() var C: Codeunit "Pw Core"; begin C.ReportHelper(); end;
    var F: Integer;
}
reportextension 50121 "Pw Report Ext" extends "Pw Report"
{
    dataset { modify(First) { trigger OnAfterAfterGetRecord() var C: Codeunit "Pw Core"; begin C.ExtensionItem(); end; } }
    requestpage { layout { modify(F) { trigger OnAfterValidate() var C: Codeunit "Pw Core"; begin C.ExtensionField(); end; } } }
    trigger OnPostReport() var C: Codeunit "Pw Core"; begin C.Extension(); end;
}
reportextension 50128 "Pw Lost Ext" extends "Pw Not Loaded"
{
    trigger OnPreReport() begin end;
    internal procedure Helper() begin end;
}
report 50125 "Pw Other Report"
{
    ProcessingOnly = true;
    trigger OnPreReport() var C: Codeunit "Pw Core"; begin C.OtherReport(); end;
}
xmlport 50122 "Pw Port"
{
    schema { textelement(Root) { trigger OnBeforePassVariable() var C: Codeunit "Pw Core"; begin C.Element(); end; }
        tableelement(Row; "Pw Row") { } }
    requestpage { trigger OnInit() var C: Codeunit "Pw Core"; begin C.PortRequestInit(); end; }
    trigger OnPreXmlPort() begin end;
}
page 50123 "Pw Page"
{
    SourceTable = "Pw Row";
    layout { area(Content)
    {
        field(K; Rec.K)
        {
            trigger OnValidate() var C: Codeunit "Pw Core"; begin C.PageField(); end;
            trigger OnLookup(var PwFound: Text): Boolean var C: Codeunit "Pw Core"; begin C.PageLookup(); end;
        }
        part(Lines; "Pw Part") { }
    } }
    actions { area(Processing) { action(Go) { trigger OnAction() var C: Codeunit "Pw Core"; begin C.PageAction(); end; } } }
    trigger OnOpenPage() var C: Codeunit "Pw Core"; begin C.PageOpen(); end;
    trigger OnAfterGetRecord() var C: Codeunit "Pw Core"; begin C.PageRow(); end;
}
pageextension 50123 "Pw Page Ext" extends "Pw Page"
{
    trigger OnAfterGetCurrRecord() var C: Codeunit "Pw Core"; begin C.PageExtension(); end;
}
page 50126 "Pw Part"
{
    PageType = ListPart;
    trigger OnAfterGetRecord() var C: Codeunit "Pw Core"; begin C.PartRow(); end;
}
codeunit 50124 "Pw Service"
{
    Access = Internal;
    trigger OnRun() var C: Codeunit "Pw Core"; begin C.FromRun(); end;
    procedure Named() var C: Codeunit "Pw Core"; begin C.Named(); end;
    procedure Other() var C: Codeunit "Pw Core"; begin C.Other(); end;
}
"#;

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
        end_line: 3,
        gui: Some(true),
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
             Code[20]) { } } }\ncodeunit 50135 \"Pw Keeps\" { trigger OnRun() begin \
             IsolatedStorage.Set('k', 'v'); end; }\n"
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
        // One that runs only after the call wrote nothing before it.
        (go, "", "T.R(); Kept();", "no"),
        // A checked run commits what it wrote or rolls it back.
        (
            go,
            "",
            "Codeunit.Run(Codeunit::\"Pw Keeps\"); T.R();",
            "yes",
        ),
        (
            go,
            "",
            "if Codeunit.Run(Codeunit::\"Pw Keeps\") then; T.R();",
            "no",
        ),
        // A checked run of a codeunit not known counts as code that may have ended the write. Exact
        // would be `no`: BC stops with an error at a checked run while a write is open.
        (go, "", "Kept(); if Codeunit.Run(N) then; T.R();", "unknown"),
        // Unknown code is kept per caller, its place is not: it stands after both calls, or
        // between them.
        (go, "", "T.R(); T.R(); Codeunit.Run(N);", "no"),
        (go, "", "T.R(); Codeunit.Run(N); T.R();", "unknown"),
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

/// ENG-1262: an import of a temporary and a stored table: only the call edge says which one's insert
/// runs R. The two `#if` copies of `P` are two rows with one id, and the edge of either must be found
/// whichever comes first; the other copy's import has a trigger too, so its edge can come last.
#[test]
fn an_imports_own_trigger_is_found_in_either_of_two_rows_with_one_id() {
    let port = |id: u32, name: &str, tables: &str| {
        format!("xmlport {id} \"{name}\" {{ schema {{ textelement(Root) {{ {tables} }} }} }}\n")
    };
    let trig = "tableelement(T; \"Pw Trig\") { fieldelement(K; T.Key) { } }";
    let log = "tableelement(L; \"Pw Log\") { fieldelement(K2; L.Key) { } }";
    let temporary = |element: &str| element.replacen("{ ", "{ UseTemporary = true; ", 1);
    let ports = format!(
        "table 50126 \"Pw Trig\" {{ fields {{ field(1; Key; Code[20]) {{ }} }} trigger OnInsert() \
         var T: Codeunit \"Pw Target\"; begin T.R(); end; }}\n\
         table 50127 \"Pw Log\" {{ fields {{ field(1; Key; Code[20]) {{ }} }} trigger OnInsert() \
         begin end; }}\n{}{}{}",
        port(50136, "Pw Two", &format!("{} {trig}", temporary(log))),
        port(50137, "Pw Other", log),
        port(50138, "Pw Swapped", &format!("{log} {}", temporary(trig))),
    );
    let ports = ports.as_str();
    let import = "Xmlport.Import(Xmlport::\"Pw Two\", InS);";
    let other = "Xmlport.Import(Xmlport::\"Pw Other\", InS);";
    let p = |body: &str| {
        format!(
            "    local procedure P()\n    var\n        InS: InStream;\n    begin\n        {body}\n    end;\n"
        )
    };
    // R hangs on the temporary table's trigger here; the stored one's is not the way to R. A stored row
    // may be in by then, but the order of an import's inserts is not measured.
    let swapped = cu(
        50110,
        "C1",
        &p("Xmlport.Import(Xmlport::\"Pw Swapped\", InS);"),
    );
    let a = pending(&[("Ports.al", ports), ("C.al", &swapped)]);
    assert_eq!(answer(&a), "unknown", "swapped: {a:#}");
    for (first, second) in [(import, other), (other, import)] {
        let source = cu(
            50110,
            "C1",
            &format!("#if X\n{}#else\n{}#endif\n", p(first), p(second)),
        );
        let model =
            crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
                &[("src/C.al".to_string(), source.clone())],
                "eng1262",
            );
        let rows = model.workspace.routines.iter().filter(|r| r.name == "P");
        let ids: Vec<&str> = rows.map(|r| r.id.as_str()).collect();
        assert!(ids.len() == 2 && ids[0] == ids[1], "precondition: {ids:?}");
        let a = pending(&[("Ports.al", ports), ("C.al", &source)]);
        assert_eq!(answer(&a), "yes", "{first} | {second}: {a:#}");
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

/// ENG-1134: the errors of a call into another app are one row, held by no trap as long as one of
/// them leaves. A filter on the held place alone still says that a collectible error may be
/// collected above.
#[test]
fn a_filter_on_a_held_error_of_another_app_names_the_collector_assumption() {
    let dep = r#"codeunit 50200 "Dep Raise"
{
    procedure Both(Info: ErrorInfo; I: Integer)
    begin
        if TryIt(Info) then;
        if I = 3 then
            Error('leaves');
    end;

    [TryFunction]
    local procedure TryIt(Info: ErrorInfo)
    begin
        Error(Info);
    end;
}
"#;
    let own = cu(
        50110,
        "C1",
        "    procedure P(Info: ErrorInfo; I: Integer)\n    var\n        D: Codeunit \"Dep Raise\";\n    begin\n        \
         D.Both(Info, I);\n    end;\n",
    );
    let t = tempfile::tempdir().unwrap();
    let w = with_dependency(t.path(), &[dep], &[("C.al", &own)]);
    let ask = |line: u32| {
        let slice = crate::engine::l5::prove_slice::SliceRequest::of(
            "throws-error",
            None,
            Some(&format!("O.al:{line}")),
            None,
            None,
            None,
        )
        .unwrap();
        prove_sliced(&w, "C1::P", "throws-error", false, false, slice)
    };
    assert_eq!(answer(&ask(7).0), "yes");
    let (v, human) = ask(13);
    assert_eq!(answer(&v), "no", "{human}");
    let o = &v["payload"]["result"]["obligations"];
    assert_eq!(o["assumesNoCollectorAbove"], true, "{o:#}");
    assert!(
        human.contains("  held on every route by a trap: 1 "),
        "{human}"
    );
}

/// ENG-344: whatever a user's save on a page runs may have a write open that anything the same save runs
/// made: the page's own trigger, a subscriber of its event or of the before event, a trigger of a table
/// extension. The order doesn't matter. On normal rows a user may delete several at once, and the delete
/// of one is open for the next; pasted rows close one by one. What a key field's `OnValidate` wrote is open
/// in the rename.
/// In an extension's `OnAfter...` the row itself is open. `unknown` there, never a firm `no`.
/// Internal objects are asked without `--no-dependents` too: another app may subscribe to the page's own
/// event all the same, so only a forbidden operation keeps its `no`.
#[test]
fn a_page_save_runs_the_tables_triggers_with_the_pages_write_open() {
    /// What each place does besides the call that is asked about, and whether the save may leave a write
    /// of that code open.
    #[derive(Default, Clone, Copy, Debug)]
    struct Row {
        page: &'static str,
        page_event: &'static str,
        before_event: &'static str,
        ext_before: &'static str,
        ext_after: &'static str,
        page_ext: &'static str,
        /// In the page's delete trigger, or, where the user deletes, in its modify trigger.
        other: &'static str,
        /// In the page's modify trigger where the user inserts, else in its insert trigger.
        other_save: &'static str,
        /// In `OnAfterGetRecord` of the page, of a subscriber to its event, of a page extension; in the
        /// page's `OnFindRecord` and `OnNextRecord`.
        read: [&'static str; 5],
        /// In the page's `OnAfterGetCurrRecord`.
        current: &'static str,
        /// In the key field's `OnValidate`, a subscriber to its validate event, another field's `OnValidate`,
        /// a control's `OnAssistEdit`, a subscriber to its validate event, an action.
        entry: [&'static str; 6],
        forbidden: bool,
        writes: bool,
    }
    const WRITE: &str = "M.Insert();";
    const COMMITTED: &str = "M.Insert(); Commit();";
    const MAYBE_COMMITTED: &str = "M.Insert(); if M.IsEmpty() then Commit();";
    let row = Row::default();
    let writes = Row {
        writes: true,
        ..row
    };
    let rows = [
        // Nothing written, or committed.
        row,
        Row {
            page: COMMITTED,
            ..row
        },
        Row {
            page_event: COMMITTED,
            ..row
        },
        Row {
            page: WRITE,
            ..writes
        },
        Row {
            page_event: WRITE,
            ..writes
        },
        // The subscriber may have run before the page's trigger.
        Row {
            page: WRITE,
            page_event: COMMITTED,
            ..writes
        },
        Row {
            before_event: WRITE,
            ..writes
        },
        Row {
            ext_before: WRITE,
            ..writes
        },
        Row {
            ext_after: WRITE,
            ..writes
        },
        Row {
            page_ext: WRITE,
            ..writes
        },
        // An insert and a modify count together.
        Row {
            other_save: WRITE,
            ..writes
        },
        // This save doesn't run it.
        Row {
            other: WRITE,
            ..row
        },
        // Read before the save.
        Row {
            read: [WRITE, "", "", "", ""],
            ..row
        },
        Row {
            read: ["", WRITE, "", "", ""],
            ..row
        },
        Row {
            read: ["", "", WRITE, "", ""],
            ..row
        },
        Row {
            read: ["", "", "", WRITE, ""],
            ..row
        },
        Row {
            read: ["", "", "", "", WRITE],
            ..row
        },
        Row {
            read: [COMMITTED; 5],
            ..row
        },
        Row {
            read: [MAYBE_COMMITTED, "", "", "", ""],
            ..row
        },
        // Closed when the trigger ends; whether it runs again right before a delete isn't known.
        Row {
            current: WRITE,
            ..row
        },
        // Closed before the save, but not before the rename that a changed key runs: measured with the write
        // in the key field's `OnValidate` and in the event before it. An action's is closed.
        Row {
            entry: [WRITE, "", "", "", "", ""],
            ..row
        },
        Row {
            entry: ["", WRITE, "", "", "", ""],
            ..row
        },
        Row {
            entry: ["", "", WRITE, "", "", ""],
            ..row
        },
        Row {
            entry: ["", "", "", WRITE, "", ""],
            ..row
        },
        Row {
            entry: ["", "", "", "", WRITE, ""],
            ..row
        },
        Row {
            entry: ["", "", "", "", "", WRITE],
            ..row
        },
        // The page forbids the operation: no user's save runs any of it.
        Row {
            page: WRITE,
            forbidden: true,
            ..row
        },
    ];
    let mut wrong = Vec::new();
    for internal in [false, true] {
        let access = if internal { "Access = Internal;" } else { "" };
        let closed = if internal { "Extensible = false;" } else { "" };
        for op in ["Insert", "Modify", "Delete", "Rename"] {
            // A key that code changed may be renamed in a save that runs the page's modify trigger too.
            let save = if op == "Rename" { "Modify" } else { op };
            for (r, temporary) in rows.iter().flat_map(|r| [(r, false), (r, true)]) {
                let trigger = |when: &str, place: &str, first: &str| {
                    format!(
                        "    trigger On{when}{op}()\n    var\n        T: Codeunit \"Pw Places\";\n        M: Record \"Pw Mark\";\n    \
                         begin\n        T.{place}();\n        {first}\n    end;\n"
                    )
                };
                let validate = |code: &str| {
                    format!("trigger OnValidate() var M: Record \"Pw Mark\"; begin {code} end;")
                };
                let table = format!(
                    "table 50100 \"Pw Rec\"\n{{\n    {access}\n    fields\n    {{\n        field(1; \"No.\"; Code[20]) {{ {} }}\n        \
                     field(2; V; Integer) {{ {} }}\n    }}\n    keys {{ key(PK; \"No.\") {{ }} key(Second; V) {{ }} }}\n{}}}\n",
                    validate(r.entry[0]),
                    validate(r.entry[2]),
                    trigger("", "InTable", "")
                );
                let extension = format!(
                    "tableextension 50174 \"Pw RecX\" extends \"Pw Rec\"\n{{\n{}{}{}}}\n",
                    trigger("Before", "ExtBefore", r.ext_before),
                    trigger("", "ExtOn", ""),
                    trigger("After", "ExtAfter", r.ext_after)
                );
                // An extension needs a page that can be extended.
                let extended = !(r.page_ext.is_empty() && r.read[2].is_empty());
                let closed = if extended { "" } else { closed };
                let forbidden = if r.forbidden {
                    format!("{save}Allowed = false;")
                } else {
                    String::new()
                };
                let page_trigger = |of: &str, code: &str| {
                    let new_row = if of == "Insert" {
                        "IsBelow: Boolean"
                    } else {
                        ""
                    };
                    format!(
                        "    trigger On{of}Record({new_row}): Boolean\n    var\n        M: Record \"Pw Mark\";\n    begin\n        {code}\n    end;\n"
                    )
                };
                let read = |trigger: &str, code: &str| {
                    format!(
                        "    trigger {trigger}\n    var\n        M: Record \"Pw Mark\";\n    begin\n        {code}\n    end;\n"
                    )
                };
                let other = if op == "Delete" { "Modify" } else { "Delete" };
                let other_save = if op == "Insert" { "Modify" } else { "Insert" };
                let page = format!(
                    "page 50121 \"Pw Page\"\n{{\n    {closed}\n    {forbidden}\n    SourceTable = \"Pw Rec\";\n    SourceTableTemporary = {};\n    layout {{ area(Content) {{ field(E; Rec.V) {{ {} }} }} }}\n    \
                     actions {{ area(Processing) {{ action(A) {{ {} }} }} }}\n{}{}{}{}{}{}{}}}\n",
                    temporary,
                    read("OnAssistEdit()", r.entry[3]),
                    read("OnAction()", r.entry[5]),
                    page_trigger(save, r.page),
                    page_trigger(other, r.other),
                    page_trigger(other_save, r.other_save),
                    read("OnAfterGetRecord()", r.read[0]),
                    read("OnFindRecord(Which: Text): Boolean", r.read[3]),
                    read("OnNextRecord(Steps: Integer): Integer", r.read[4]),
                    read("OnAfterGetCurrRecord()", r.current)
                );
                let page_extension = if !extended {
                    String::new()
                } else {
                    format!(
                        "pageextension 50175 \"Pw PageX\" extends \"Pw Page\"\n{{\n{}{}}}\n",
                        page_trigger(save, r.page_ext),
                        read("OnAfterGetRecord()", r.read[2])
                    )
                };
                let places = format!(
                    "codeunit 50171 \"Pw Places\"\n{{\n    {access}\n    procedure ExtBefore()\n    begin\n    end;\n\n    \
                     procedure InTable()\n    begin\n    end;\n\n    procedure ExtOn()\n    begin\n    end;\n\n    \
                     procedure ExtAfter()\n    begin\n    end;\n}}\n"
                );
                let subscriber = |name: &str, publisher: &str, event: &str, code: &str| {
                    format!(
                        "    [EventSubscriber({publisher}, '{event}', '', false, false)]\n    local procedure {name}()\n    var\n        \
                         M: Record \"Pw Mark\";\n    begin\n        {code}\n    end;\n"
                    )
                };
                let subscribers = cu(
                    50172,
                    "Pw Subs",
                    &format!(
                        "{}\n{}\n{}\n{}\n{}",
                        subscriber(
                            "OfKey",
                            "ObjectType::Table, Database::\"Pw Rec\"",
                            "OnBeforeValidateEvent', 'No.",
                            r.entry[1]
                        )
                        .replace("'No.', ''", "'No.'"),
                        subscriber(
                            "OfControl",
                            "ObjectType::Page, Page::\"Pw Page\"",
                            "OnBeforeValidateEvent', 'E",
                            r.entry[4]
                        )
                        .replace("'E', ''", "'E'"),
                        subscriber(
                            "OfRead",
                            "ObjectType::Page, Page::\"Pw Page\"",
                            "OnAfterGetRecordEvent",
                            r.read[1]
                        ),
                        subscriber(
                            "OfPage",
                            "ObjectType::Page, Page::\"Pw Page\"",
                            &format!("On{save}RecordEvent"),
                            r.page_event
                        ),
                        subscriber(
                            "OfTable",
                            "ObjectType::Table, Database::\"Pw Rec\"",
                            &format!("OnBefore{op}Event"),
                            r.before_event
                        )
                    ),
                );
                let mark = format!(
                    "table 50170 \"Pw Mark\"\n{{\n    {access}\n    fields {{ field(1; E; Integer) {{ AutoIncrement = true; }} }}\n}}\n"
                );
                let w = ws(&[
                    ("Rec.al", table.as_str()),
                    ("RecX.al", extension.as_str()),
                    ("Mark.al", mark.as_str()),
                    ("Places.al", places.as_str()),
                    ("Page.al", page.as_str()),
                    ("PageX.al", page_extension.as_str()),
                    ("Subs.al", subscribers.as_str()),
                ]);
                let places = ["ExtBefore", "InTable", "ExtOn", "ExtAfter"];
                for place in places {
                    for no_dependents in [true, false] {
                        if !no_dependents && !internal {
                            continue;
                        }
                        let v = prove_json(
                            w.path(),
                            &format!("Pw Places::{place}"),
                            "callers-have-pending-writes",
                            no_dependents,
                        );
                        let why = v["payload"]["result"]["blockedBy"].to_string();
                        // A delete runs neither of the other two.
                        let key = op == "Rename" && r.entry[..5].contains(&WRITE);
                        // A trigger's own write comes after its call here, and an insert or a modify runs it once.
                        let own = ["Insert", "Modify"].contains(&op)
                            && (place == "ExtBefore" && r.ext_before == WRITE
                                || place == "ExtAfter" && r.ext_after == WRITE);
                        let writes =
                            r.writes && !own && (op != "Delete" || r.other_save.is_empty()) || key;
                        let read = (r.read.iter()).any(|c| [WRITE, MAYBE_COMMITTED].contains(c))
                            || op == "Delete" && r.current == WRITE;
                        let left = !temporary && (op == "Delete" || place == "ExtAfter");
                        let no = r.forbidden || !left && !writes && !read && no_dependents;
                        // (a reason, whether it must be there)
                        let reasons = [
                            (
                                if op == "Delete" {
                                    "runs in the same delete by a user"
                                } else {
                                    "runs in the same save by a user"
                                },
                                writes,
                            ),
                            (
                                "delete several rows",
                                op == "Delete" && !temporary && !r.forbidden,
                            ),
                            ("reads a row", read),
                            (
                                "leaves it open",
                                place == "ExtAfter" && !temporary && !r.forbidden,
                            ),
                        ];
                        if answer(&v) != if no { "no" } else { "unknown" }
                            || reasons
                                .iter()
                                .any(|(text, want)| why.contains(text) != *want)
                        {
                            wrong.push(format!(
                                "{op} {place} internal={internal} temporary={temporary} no_dependents={no_dependents}: {} {:?} for {r:?}",
                                answer(&v),
                                blocked(&v)
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// ENG-344: what a trigger writes itself is not open when a user's next insert or modify runs it. It may be
/// when the next row of a delete does, or a rename; and one subscriber's write when the next one runs.
#[test]
fn a_page_save_starts_closed_for_the_trigger_that_writes() {
    let mut wrong = Vec::new();
    for (op, want) in [
        ("Insert", "no"),
        ("Modify", "no"),
        ("Delete", "unknown"),
        ("Rename", "unknown"),
    ] {
        let write = |place: &str| {
            format!(
                "()\n    var\n        P: Codeunit \"Pw Places\";\n        M: Record \"Pw Mark\";\n    begin\n        \
                 P.{place}();\n        M.Insert();\n    end;\n"
            )
        };
        let table = format!(
            "table 50100 \"Pw Rec\"\n{{\n    fields {{ field(1; E; Integer) {{ }} }}\n    trigger On{op}{}}}\n",
            write("InTable")
        );
        let page = "page 50121 \"Pw Page\"\n{\n    SourceTable = \"Pw Rec\";\n}\ntable 50170 \"Pw Mark\"\n{\n    \
                    fields { field(1; E; Integer) { } }\n}\n";
        let places = "codeunit 50171 \"Pw Places\"\n{\n    procedure InTable()\n    begin\n    end;\n\n    procedure \
                      InPage()\n    begin\n    end;\n\n    procedure InEvent()\n    begin\n    end;\n}\n";
        let ask = |page: &str, subscribers: &str, place: &str, want: &str| {
            let w = ws(&[
                (
                    "Rec.al",
                    if place == "InTable" {
                        table.as_str()
                    } else {
                        PLAIN
                    },
                ),
                ("Page.al", page),
                ("Places.al", places),
                ("Subs.al", subscribers),
            ]);
            let v = prove_json(
                w.path(),
                &format!("Pw Places::{place}"),
                "callers-have-pending-writes",
                true,
            );
            // The older rule on an event's subscribers says `unknown` too, in other words.
            let why = v["payload"]["result"]["blockedBy"].to_string();
            let named = place != "InEvent" || why.contains(" by a user as ");
            (answer(&v) != want || !named)
                .then(|| format!("{op} {place}: {} {:?}", answer(&v), blocked(&v)))
        };
        const PLAIN: &str =
            "table 50100 \"Pw Rec\"\n{\n    fields { field(1; E; Integer) { } }\n}\n";
        wrong.extend(ask(page, "", "InTable", want));
        // A page has no rename trigger.
        if op == "Rename" {
            continue;
        }
        let writing = page.replacen(
            ";\n}",
            &format!(
                ";\n    trigger On{op}Record{}}}",
                write("InPage").replacen("()", "(): Boolean", 1)
            ),
            1,
        );
        wrong.extend(ask(&writing, "", "InPage", want));
        // One request to an API page may save several rows.
        let api = writing.replacen("SourceTable =", "PageType = API;\n    SourceTable =", 1);
        assert_ne!(api, writing);
        wrong.extend(ask(&api, "", "InPage", "unknown"));
        let subscriber = |name: &str| {
            format!(
                "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", 'On{op}RecordEvent', '', false, false)]\n    \
                 local procedure {name}{}",
                write("InEvent")
            )
        };
        let two = cu(
            50172,
            "Pw Subs",
            &format!("{}\n{}", subscriber("One"), subscriber("Two")),
        );
        wrong.extend(ask(page, &two, "InEvent", "unknown"));
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// ENG-344: a page that keeps the user from a save has no such save, so its own trigger is `no`. An extension
/// may allow it again. A page that forbids only the modify still inserts, and then runs the modify trigger.
#[test]
fn a_page_that_forbids_the_save_has_no_save_by_a_user() {
    let mut wrong = Vec::new();
    for (op, property, extension, want) in [
        ("Delete", "", "", "unknown"),
        ("Delete", "DeleteAllowed = false;", "", "no"),
        ("Delete", "DeleteAllowed = true;", "", "unknown"),
        // A page that can't be edited still deletes.
        ("Delete", "Editable = false;", "", "unknown"),
        (
            "Delete",
            "DeleteAllowed = false;",
            "DeleteAllowed = true;",
            "unknown",
        ),
        ("Modify", "", "", "unknown"),
        ("Modify", "ModifyAllowed = false;", "", "unknown"),
        (
            "Modify",
            "InsertAllowed = false; ModifyAllowed = false;",
            "",
            "no",
        ),
        ("Modify", "Editable = false;", "", "no"),
    ] {
        let page = format!(
            "page 50121 \"Pw Page\"\n{{\n    {property}\n    SourceTable = \"Pw Rec\";\n    trigger On{op}Record(): \
             Boolean\n    var\n        P: Codeunit \"Pw Places\";\n    begin\n        P.InPage();\n    end;\n}}\n"
        );
        // The save's write, in other code than the trigger asked about.
        let writer = cu(
            50172,
            "Pw Subs",
            &format!(
                "    [EventSubscriber(ObjectType::Page, Page::\"Pw Page\", 'On{op}RecordEvent', '', false, false)]\n    \
                 local procedure Writes()\n    var\n        M: Record \"Pw Rec\";\n    begin\n        M.Insert();\n    end;\n"
            ),
        );
        let more = if extension.is_empty() {
            String::new()
        } else {
            format!(
                "pageextension 50175 \"Pw PageX\" extends \"Pw Page\"\n{{\n    {extension}\n}}\n"
            )
        };
        let w = ws(&[
            (
                "Rec.al",
                "table 50100 \"Pw Rec\"\n{\n    fields { field(1; E; Integer) { } }\n}\n",
            ),
            (
                "Places.al",
                "codeunit 50171 \"Pw Places\"\n{\n    procedure InPage()\n    begin\n    end;\n}\n",
            ),
            ("Page.al", page.as_str()),
            ("PageX.al", more.as_str()),
            ("Subs.al", writer.as_str()),
        ]);
        let v = prove_json(
            w.path(),
            "Pw Places::InPage",
            "callers-have-pending-writes",
            true,
        );
        if answer(&v) != want {
            wrong.push(format!(
                "{op} {property} {extension}: {} {:?}",
                answer(&v),
                blocked(&v)
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// An app loaded without source, "Pack Dep", that depends on [`with_dependency`]'s app `depends_on` alone.
fn app_without_source(w: &std::path::Path, depends_on: &str) {
    let guid = "0a5e0000-0000-0000-0000-00000000a0e0";
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{guid}","Name":"Pack Dep","Publisher":"probe","Version":"1.0.0.0","Codeunits":[{{"Id":50252,"Name":"P Quiet"}}]}}"#
    );
    let name = if depends_on.ends_with('0') {
        "Opener Dep 0"
    } else {
        "Opener Dep 1"
    };
    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><Package xmlns="http://schemas.microsoft.com/navx/2015/manifest"><App Id="{guid}" Name="Pack Dep" Publisher="probe" Version="1.0.0.0" Runtime="13.0" /><Dependencies><Dependency Id="{depends_on}" Name="{name}" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies></Package>"#
    );
    std::fs::create_dir_all(w.join(".alpackages")).unwrap();
    std::fs::write(
        w.join(".alpackages/probe_Pack Dep_1.0.0.0.app"),
        package(&[
            ("NavxManifest.xml", &manifest),
            ("SymbolReference.json", &symbols),
        ]),
    )
    .unwrap();
}

/// ENG-344: whether an app loaded without source may react to a user's save hangs on the app of the page's
/// table: also where our own table has the same name, where `app.json` spells our id in capitals, where the
/// table is not loaded, and in the page's own trigger. On temporary rows, as the test above.
#[test]
fn a_page_save_asks_for_the_app_of_the_pages_table() {
    const CALLS: &str = "\n    var\n        Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}\n";
    let on_table = |table: &str| {
        format!(
            "tableextension 50162 \"Pw DepX\" extends {table}\n{{\n    trigger OnModify(){CALLS}"
        )
    };
    let page = |table: &str, more: &str| {
        format!(
            "page 50121 \"Pw Page\"\n{{\n    SourceTable = {table};\n    SourceTableTemporary = true;\n{more}"
        )
    };
    let deletes = format!("    trigger OnDeleteRecord(): Boolean{CALLS}");
    let plain = "table 50280 \"Dep Rec\"\n{\n    fields { field(1; A; Integer) { } }\n}\n";
    let (named, qualified) = (
        format!("namespace Dep.Sales;\n{plain}"),
        "Dep.Sales.\"Dep Rec\"",
    );
    let ours =
        "namespace Our;\ntable 50164 \"Dep Rec\"\n{\n    fields { field(1; A; Integer) { } }\n}\n";
    let (its, other) = (
        "0a5e0000-0000-0000-0000-00000000a0d0",
        "0a5e0000-0000-0000-0000-00000000a0d1",
    );
    let mut wrong = Vec::new();
    // (row, that app's code, our table extension, our page, our id in capitals, the app without source
    // depends on, the answer)
    for (row, dep, ext, page, capitals, depends_on, want) in [
        (
            "plain",
            plain,
            on_table("\"Dep Rec\""),
            page("\"Dep Rec\"", "}\n"),
            false,
            its,
            "unknown",
        ),
        (
            "plain",
            plain,
            on_table("\"Dep Rec\""),
            page("\"Dep Rec\"", "}\n"),
            false,
            other,
            "no",
        ),
        // ENG-1201: which of the two tables the extension extends isn't known, whatever the app without
        // source sees; the reason names both.
        (
            "an extension of two",
            &named,
            on_table(qualified),
            page(qualified, "}\n"),
            false,
            its,
            "unknown",
        ),
        (
            "an extension of two",
            &named,
            on_table(qualified),
            page(qualified, "}\n"),
            false,
            other,
            "unknown",
        ),
        (
            "two of a name",
            &named,
            String::new(),
            page(qualified, &deletes),
            false,
            its,
            "unknown",
        ),
        (
            "two of a name",
            &named,
            String::new(),
            page(qualified, &deletes),
            false,
            other,
            "no",
        ),
        (
            "a number",
            plain,
            on_table("\"Dep Rec\""),
            page("50280", "}\n"),
            false,
            its,
            "unknown",
        ),
        (
            "a number",
            plain,
            on_table("\"Dep Rec\""),
            page("50280", "}\n"),
            false,
            other,
            "no",
        ),
        (
            "capitals",
            plain,
            on_table("\"Dep Rec\""),
            page("\"Dep Rec\"", "}\n"),
            true,
            its,
            "unknown",
        ),
        (
            "capitals",
            plain,
            on_table("\"Dep Rec\""),
            page("\"Dep Rec\"", "}\n"),
            true,
            other,
            "no",
        ),
        (
            "own trigger",
            plain,
            String::new(),
            page("\"Dep Rec\"", &deletes),
            false,
            its,
            "unknown",
        ),
        (
            "own trigger",
            plain,
            String::new(),
            page("\"Dep Rec\"", &deletes),
            false,
            other,
            "no",
        ),
        (
            "not loaded",
            plain,
            String::new(),
            page("\"Gone Rec\"", &deletes),
            false,
            other,
            "unknown",
        ),
    ] {
        let t = tempfile::tempdir().unwrap();
        let mut files = vec![("Target.al", TARGET), ("DepX.al", &ext), ("Page.al", &page)];
        let either = row == "an extension of two";
        if either || row == "two of a name" {
            files.push(("Ours.al", ours));
        }
        let w = with_dependency(
            t.path(),
            &[dep, "codeunit 50284 \"Dep Other\"\n{\n}\n"],
            &files,
        );
        if capitals {
            let own = "0a5e0000-0000-0000-0000-00000000a001";
            let text = std::fs::read_to_string(w.join("app.json")).unwrap();
            assert!(text.contains(own));
            std::fs::write(w.join("app.json"), text.replace(own, &own.to_uppercase())).unwrap();
        }
        app_without_source(&w, depends_on);
        let v = prove_json(&w, "Pw Target::R", "callers-have-pending-writes", true);
        let why = (v["payload"]["result"]["blockedBy"].to_string()).replace("\\\"", "\"");
        let said = if either {
            why.contains("table 50280 \"Dep Rec\" (Opener Dep 0)")
                && why.contains("table 50164 \"Dep Rec\" (CallersWs)")
        } else {
            (want == "unknown") == why.contains("loaded without source")
        };
        if answer(&v) != want || !said {
            wrong.push(format!(
                "{row}, {depends_on}: {} {why}, not {want}",
                answer(&v)
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// ENG-1097: an app without source may extend the table a `Validate` is on, or subscribe to it, and
/// raise an error that can be collected; also when nothing else of the table's app is in the graph.
#[test]
fn a_validate_an_app_without_source_may_react_to_keeps_the_collected_error_undecided() {
    let target = cu(
        50101,
        "Pw Target",
        "    procedure R()\n    var\n        Dep: Record \"Dep Rec\";\n    begin\n        Dep.Validate(A);\n    end;\n",
    );
    for (depends_on, want) in [
        ("", "no"),
        ("0a5e0000-0000-0000-0000-00000000a0d0", "unknown"),
        ("0a5e0000-0000-0000-0000-00000000a0d1", "no"),
    ] {
        let t = tempfile::tempdir().unwrap();
        let dep = "table 50280 \"Dep Rec\"\n{\n    fields { field(1; A; Integer) { } }\n}\n";
        let w = with_dependency(
            t.path(),
            &[dep, "codeunit 50284 \"Dep Other\"\n{\n}\n"],
            &[
                ("Target.al", &target),
                ("Page.al", &page_with("OnAfterGetCurrRecord()")),
                ("Opener.al", COLLECTING_OPENER),
            ],
        );
        if !depends_on.is_empty() {
            app_without_source(&w, depends_on);
        }
        let (v, _) = prove_both(&w, "Pw Target::R", "callers-intercept-errors", true);
        assert_eq!(answer(&v), want, "{depends_on}: {v}");
    }
}

/// ENG-344: code of another app that a page's save runs, or may run, and that the model holds no body
/// of, may leave a write open for the table's triggers: a trigger or subscriber that nothing followed, and
/// an app loaded without source that depends on the table's app only. On temporary rows, where the row
/// itself opens nothing.
#[test]
fn a_page_save_with_code_that_is_not_read_is_unknown() {
    let extension = "tableextension 50162 \"Pw DepX\" extends \"Dep Rec\"\n{\n    trigger OnModify()\n    var\n        \
                     Target: Codeunit \"Pw Target\";\n    begin\n        Target.R();\n    end;\n}\n";
    let trigger = |op: &str| {
        format!(
            "    trigger On{op}Record(): Boolean\n    var\n        M: Record \"Dep Mark\";\n    begin\n        M.Insert();\n    end;\n"
        )
    };
    let subscriber = |publisher: &str, event: &str| {
        format!(
            "codeunit 50282 \"Dep Subs\"\n{{\n    [EventSubscriber({publisher}, '{event}', '', false, false)]\n    \
             local procedure S()\n    var\n        M: Record \"Dep Mark\";\n    begin\n        M.Insert();\n    end;\n}}\n"
        )
    };
    let (page, table) = (
        "ObjectType::Page, Page::\"Dep Page\"",
        "ObjectType::Table, Database::\"Dep Rec\"",
    );
    let mut wrong = Vec::new();
    for (code, more, package_on, want) in [
        (trigger("Modify"), String::new(), "", "Dep Page"),
        // The save of another operation, and no code at all.
        (trigger("Delete"), String::new(), "", ""),
        (String::new(), String::new(), "", ""),
        (
            String::new(),
            subscriber(page, "OnModifyRecordEvent"),
            "",
            "Dep Subs",
        ),
        (
            String::new(),
            subscriber(table, "OnBeforeModifyEvent"),
            "",
            "Dep Subs",
        ),
        (
            String::new(),
            subscriber(page, "OnDeleteRecordEvent"),
            "",
            "",
        ),
        // What runs as the page reads a row.
        (
            trigger("AfterGet").replace(": Boolean", ""),
            String::new(),
            "",
            "reads a row",
        ),
        (
            String::new(),
            subscriber(page, "OnAfterGetRecordEvent"),
            "",
            "reads a row",
        ),
        // The table's app, and an app that has nothing to do with the page or its table.
        (
            String::new(),
            String::new(),
            "0a5e0000-0000-0000-0000-00000000a0d0",
            "loaded without source",
        ),
        (
            String::new(),
            String::new(),
            "0a5e0000-0000-0000-0000-00000000a0d1",
            "",
        ),
    ] {
        let dep = format!(
            "table 50280 \"Dep Rec\"\n{{\n    fields {{ field(1; A; Integer) {{ }} }}\n}}\n\
             table 50283 \"Dep Mark\"\n{{\n    fields {{ field(1; A; Integer) {{ }} }}\n}}\n\
             page 50281 \"Dep Page\"\n{{\n    SourceTable = \"Dep Rec\";\n    SourceTableTemporary = true;\n{code}}}\n{more}"
        );
        // The page may be ours, on that app's table.
        for own_page in [false, true] {
            if own_page && package_on.is_empty() {
                continue;
            }
            let (dep, ours) = if own_page {
                (
                    dep.replace(
                        "page 50281 \"Dep Page\"\n{\n    SourceTable = \"Dep Rec\";\n    SourceTableTemporary = true;\n}\n",
                        "",
                    ),
                    "page 50121 \"Pw Page\"\n{\n    SourceTable = \"Dep Rec\";\n    SourceTableTemporary = true;\n}\n",
                )
            } else {
                (dep.clone(), "")
            };
            let t = tempfile::tempdir().unwrap();
            let files = [
                ("Target.al", TARGET),
                ("DepX.al", extension),
                ("Page.al", ours),
            ];
            let w = with_dependency(
                t.path(),
                &[&dep, "codeunit 50284 \"Dep Other\"\n{\n}\n"],
                &files,
            );
            if !package_on.is_empty() {
                app_without_source(&w, package_on);
            }
            let v = prove_json(&w, "Pw Target::R", "callers-have-pending-writes", true);
            let why = v["payload"]["result"]["blockedBy"].to_string();
            let right = if want.is_empty() {
                answer(&v) == "no"
            } else {
                answer(&v) == "unknown" && why.contains(want)
            };
            if !right {
                wrong.push(format!(
                    "own_page={own_page} {package_on} {code}{more}: {} {why}, not {want:?}",
                    answer(&v)
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
