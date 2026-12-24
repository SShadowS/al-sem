//! ENG-842: a d1 finding's confidence is capped only by gaps that may run inside its loop.
//! Built from AL source: a gap is an unresolved call (`DoesNotExist()`), an unresolved object
//! run (`Codeunit.Run(Id)`), or a call into a routine that holds one; a finding is a `Get` on
//! another table in a `FindSet` loop.

use std::collections::{BTreeMap, HashMap};

use crate::engine::l4::combined_graph::TypedEdge;
use crate::engine::l5::confidence::loop_coverage_lites;
use crate::engine::l5::detector_context::build_detector_context;
use crate::engine::l5::detectors::d1::detect_d1;
use crate::engine::l5::registry::substrate;
use crate::program::model::program_calls::assemble_and_resolve_inline_program_default;
use crate::program::model::workspace::Model;

const APP: &str = "55555555-0000-0000-0000-0000000d1842";

/// The confidence level of the d1 finding on each of `LC B` and `LC C` in `body` (a codeunit
/// procedure's statements, with `R: Record "LC A"`, `S: Record "LC B"`, `T: Record "LC C"` and
/// `Id: Integer`).
fn levels_of(body: &str) -> BTreeMap<&'static str, String> {
    let m = model_of(body, &[]);
    let owned = build_detector_context(&m, substrate::ALL);
    let ctx = owned.ctx();
    let out = detect_d1(&m, &ctx).expect("d1 runs");
    let mut levels = BTreeMap::new();
    for table in ["LC B", "LC C"] {
        let on: Vec<_> = out
            .findings
            .iter()
            .filter(|f| f.root_cause.contains(table))
            .collect();
        assert!(
            on.len() <= 1,
            "precondition: at most one d1 finding on {table}"
        );
        if let Some(f) = on.first() {
            levels.insert(table, f.confidence.level.clone());
        }
    }
    levels
}

/// The model of `body` (see [`levels_of`]), with the routines named in `incomplete` marked
/// `parse_incomplete` (hand-stated: no simple AL shape makes it).
fn model_of(body: &str, incomplete: &[&str]) -> Model {
    let src = format!(
        r#"table 50100 "LC A"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ Clustered = true; }} }}
}}
table 50101 "LC B"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ Clustered = true; }} }}
}}
table 50102 "LC C"
{{
    fields {{ field(1; "No."; Code[20]) {{ }} }}
    keys {{ key(PK; "No.") {{ Clustered = true; }} }}
}}
codeunit 50100 "LC Work"
{{
    procedure Work()
    var
        R: Record "LC A";
        S: Record "LC B";
        T: Record "LC C";
        Id: Integer;
    begin
        {body}
    end;

    local procedure Helper()
    begin
        DoesNotExist();
    end;

    local procedure TouchC(No: Code[20])
    var
        T: Record "LC C";
    begin
        T.Get(No);
    end;

    local procedure RunHelper()
    var
        Id: Integer;
    begin
        Codeunit.Run(Id);
    end;
}}
"#
    );
    let mut m = assemble_and_resolve_inline_program_default(&[("src/LC.al".to_string(), src)], APP);
    for name in incomplete {
        let rows: Vec<_> = m
            .workspace
            .routines
            .iter_mut()
            .filter(|r| r.name == *name)
            .collect();
        assert_eq!(rows.len(), 1, "precondition: one routine named {name}");
        for r in rows {
            r.parse_incomplete = true;
        }
    }
    m
}

const LOOP: &str = "if R.FindSet() then repeat S.Get(R.\"No.\"); until R.Next() = 0;";

fn b(level: &str) -> BTreeMap<&'static str, String> {
    [("LC B", level.to_string())].into_iter().collect()
}

/// Discrimination (2026-12-21): `loop_coverage_lites` returning today's read
/// (`coverage_lites`) fails every `likely` row but "no gap"; returning nothing fails "inside
/// the loop" and "an unresolved run inside the loop"; a call's operation id not mapped to its
/// call-site id fails "an unresolved run after the loop" (its `dynamic-dispatch` gap reads as
/// a site the tree does not hold); `object-run-unresolved` edges skipped fail it too (the
/// cross-check falls back); the cache keyed by routine alone fails both "two loops" rows and the
/// nested row (its `R.FindSet`/`R.Next` in the outer loop is, by inference, a second d1 finding
/// whose loop holds the gap and is cached first); `sites_in_loop` leaving out the loop's
/// condition leaves fails "in the loop's condition"; restored, it passes.
#[test]
fn a_gap_caps_a_loop_finding_only_when_it_may_run_inside_the_loop() {
    let cases: [(&str, String, BTreeMap<&str, String>); 18] = [
        // ENG-1078: a `for` or `foreach` header runs once, before the loop.
        (
            "in the `foreach`'s own list",
            "foreach Id in DoesNotExist() do S.Get(R.\"No.\");".to_string(),
            b("likely"),
        ),
        (
            "in the `for`'s own bound",
            "for Id := 1 to DoesNotExist() do S.Get(R.\"No.\");".to_string(),
            b("likely"),
        ),
        (
            "in the bound of a `for` inside the loop",
            "if R.FindSet() then repeat S.Get(R.\"No.\"); for Id := 1 to DoesNotExist() do; \
             until R.Next() = 0;"
                .to_string(),
            b("possible"),
        ),
        (
            "the operation only in the `for`'s own bound",
            "for Id := 1 to S.Count() do;".to_string(),
            BTreeMap::new(),
        ),
        (
            "the operation in a `while` condition",
            "while Id < S.Count() do Id += 1;".to_string(),
            b("likely"),
        ),
        (
            "two loops, the second reaching its operation through a callee",
            "if R.FindSet() then repeat S.Get(R.\"No.\"); DoesNotExist(); until R.Next() = 0; \
             if R.FindSet() then repeat TouchC(R.\"No.\"); until R.Next() = 0;"
                .to_string(),
            [
                ("LC B", "possible".to_string()),
                ("LC C", "likely".to_string()),
            ]
            .into_iter()
            .collect(),
        ),
        ("no gap", LOOP.to_string(), b("likely")),
        (
            "after the loop",
            format!("{LOOP} DoesNotExist();"),
            b("likely"),
        ),
        (
            "a callee after the loop",
            format!("{LOOP} Helper();"),
            b("likely"),
        ),
        (
            "before the loop",
            format!("DoesNotExist(); {LOOP}"),
            b("likely"),
        ),
        (
            "a callee before the loop",
            format!("Helper(); {LOOP}"),
            b("likely"),
        ),
        (
            "an unresolved run after the loop",
            format!("{LOOP} Codeunit.Run(Id);"),
            b("likely"),
        ),
        (
            "after the inner loop, inside an outer one",
            format!("while true do begin {LOOP} DoesNotExist(); end;"),
            b("likely"),
        ),
        (
            "inside the loop",
            "if R.FindSet() then repeat S.Get(R.\"No.\"); DoesNotExist(); until R.Next() = 0;"
                .to_string(),
            b("possible"),
        ),
        (
            "in the loop's condition",
            "if R.FindSet() then repeat S.Get(R.\"No.\"); until DoesNotExist();".to_string(),
            b("possible"),
        ),
        (
            "an unresolved run inside the loop",
            "if R.FindSet() then repeat S.Get(R.\"No.\"); Codeunit.Run(Id); until R.Next() = 0;"
                .to_string(),
            b("possible"),
        ),
        (
            "masked by the same reason after",
            "if R.FindSet() then repeat S.Get(R.\"No.\"); Codeunit.Run(Id); until R.Next() = 0; \
             RunHelper();"
                .to_string(),
            b("possible"),
        ),
        (
            "two loops",
            "if R.FindSet() then repeat S.Get(R.\"No.\"); DoesNotExist(); until R.Next() = 0; \
             if R.FindSet() then repeat T.Get(R.\"No.\"); until R.Next() = 0;"
                .to_string(),
            [
                ("LC B", "possible".to_string()),
                ("LC C", "likely".to_string()),
            ]
            .into_iter()
            .collect(),
        ),
    ];
    let wrong: Vec<String> = cases
        .into_iter()
        .filter_map(|(what, body, want)| {
            let got = levels_of(&body);
            (got != want).then(|| format!("{what}: {got:?}, want {want:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "wrong: {wrong:#?}");
}

/// `loop_coverage_lites` on `Work`'s one loop, over the model of `body`.
fn loop_lites_of(body: &str, incomplete: &[&str]) -> Vec<String> {
    loop_lites_with(body, incomplete, &|_| {}, (0, 0))
}

/// [`loop_lites_of`], with `edit` applied to the model first and `shift` added to the loop's
/// start (line, column) when asking.
fn loop_lites_with(
    body: &str,
    incomplete: &[&str],
    edit: &dyn Fn(&mut Model),
    shift: (u32, u32),
) -> Vec<String> {
    loop_lites_hand(body, incomplete, edit, shift, &|_, _| {}, &|cone, _| {
        cone.to_vec()
    })
}

/// The hand-built form: `edit_art` changes the detector artifacts (with `Work`'s id) before the
/// ask, and `edges` gives the typed edges the caller indexes (from the cone and `Work`'s id).
fn loop_lites_hand(
    body: &str,
    incomplete: &[&str],
    edit: &dyn Fn(&mut Model),
    shift: (u32, u32),
    edit_art: &dyn Fn(&mut crate::engine::l5::detector_context::DetectorArtifacts, &str),
    edges: &dyn Fn(&[TypedEdge], &str) -> Vec<TypedEdge>,
) -> Vec<String> {
    let mut m = model_of(body, incomplete);
    edit(&mut m);
    let work = m
        .workspace
        .routines
        .iter()
        .find(|r| r.name == "Work")
        .expect("Work");
    let mut owned = build_detector_context(&m, substrate::ALL);
    edit_art(owned.art_mut(), &work.id);
    let ctx = owned.ctx();
    let [lp] = work.loops.as_slice() else {
        panic!("precondition: one loop in Work: {:?}", work.loops);
    };
    let a = &lp.source_anchor;
    let indexed = edges(&ctx.cone, &work.id);
    let mut by_from: HashMap<&str, Vec<_>> = HashMap::new();
    for e in &indexed {
        by_from.entry(e.from.as_str()).or_default().push(e);
    }
    let range = (
        a.start_line + shift.0,
        a.start_column + shift.1,
        a.end_line,
        a.end_column,
    );
    loop_coverage_lites(&ctx, work, range, &by_from)
        .iter()
        .map(|l| l.kind().to_string())
        .collect()
}

/// An unresolved object run inside the loop keeps its own label, even when a callee after the
/// loop gives the same reason text (the per-site fold then passes the cross-check, so a run
/// edge left unattributed would lose it). Its level is pinned above; the run's
/// `dynamic-dispatch` gap caps it too. Discrimination (2026-12-21): `object-run-unresolved`
/// edges skipped -> the label goes; restored, it stays.
#[test]
fn an_unresolved_run_in_the_loop_keeps_its_label_when_masked() {
    let body = "if R.FindSet() then repeat S.Get(R.\"No.\"); Codeunit.Run(Id); until R.Next() = 0; \
                RunHelper();";
    let lites = loop_lites_of(body, &[]);
    assert!(
        lites.iter().any(|k| k == "object-run-unresolved"),
        "the run in the loop caps with its label: {lites:?}"
    );
}

/// When the loop cannot be placed, today's read: no loop node at the asked range, or two rows
/// under the routine's id (an `#if` split; hand-stated as a second copy of the row), where a
/// site may sit in either arm's loop. The gap is after the loop, so the narrowed read gives no
/// lite. Discrimination (2026-12-21): the missing-node fallback returning nothing fails the
/// first; the collided-rows fallback dropped fails the second; restored, it passes.
#[test]
fn a_loop_it_cannot_place_keeps_todays_read() {
    let body = format!("{LOOP} DoesNotExist();");
    assert!(
        loop_lites_of(&body, &[]).is_empty(),
        "precondition: a gap after the loop gives no lite"
    );
    let unplaced = loop_lites_with(&body, &[], &|_| {}, (0, 1));
    assert!(
        unplaced.iter().any(|k| k == "unresolved-call"),
        "no loop node at the range: {unplaced:?}"
    );
    let collided = loop_lites_with(
        &body,
        &[],
        &|m| {
            let row = m
                .workspace
                .routines
                .iter()
                .find(|r| r.name == "Work")
                .expect("Work")
                .clone();
            m.workspace.routines.push(row);
        },
        (0, 0),
    );
    assert!(
        collided.iter().any(|k| k == "unresolved-call"),
        "two rows under one id: {collided:?}"
    );
}

/// What the helper cannot attribute to a site keeps today's read. Hand-built, as no AL shape
/// makes them: a typed edge of the routine with no site, an own gap with no site (each a copy
/// of a real one with its site cleared, beside the original, so the cross-check alone cannot
/// catch it), and a reason of the routine's record that no indexed edge gives (the edge to the
/// callee left out of the caller's index). The real gap or callee is after the loop, so the
/// narrowed read gives no lite. Discrimination (2026-12-21): a site-less typed edge skipped
/// fails the first; a site-less own gap skipped fails the second; the cross-check dropped fails
/// the third; restored, it passes.
#[test]
fn what_it_cannot_attribute_keeps_todays_read() {
    let after_call = format!("{LOOP} Helper();");
    let after_gap = format!("{LOOP} DoesNotExist();");
    assert!(
        loop_lites_of(&after_call, &[]).is_empty() && loop_lites_of(&after_gap, &[]).is_empty(),
        "precondition: a gap after the loop gives no lite"
    );
    let siteless_edge = loop_lites_hand(
        &after_call,
        &[],
        &|_| {},
        (0, 0),
        &|_, _| {},
        &|cone, rid| {
            let mut v = cone.to_vec();
            let own: Vec<_> = cone.iter().filter(|e| e.from == rid).cloned().collect();
            assert!(!own.is_empty(), "precondition: Work has a typed edge");
            for mut e in own {
                e.callsite_id = None;
                e.operation_id = None;
                v.push(e);
            }
            v
        },
    );
    assert!(
        siteless_edge.iter().any(|k| k == "unresolved-call"),
        "a typed edge with no site: {siteless_edge:?}"
    );
    let siteless_gap = loop_lites_hand(
        &after_gap,
        &[],
        &|_| {},
        (0, 0),
        &|ctx, rid| {
            let gaps = ctx
                .uncertainty_edges_by_from
                .get_mut(rid)
                .expect("precondition: Work has an own gap");
            let mut copy = gaps[0].clone();
            copy.callsite_id = None;
            copy.operation_id = None;
            gaps.push(copy);
        },
        &|cone, _| cone.to_vec(),
    );
    assert!(
        siteless_gap.iter().any(|k| k == "unresolved-call"),
        "an own gap with no site: {siteless_gap:?}"
    );
    let unattributed = loop_lites_hand(
        &after_call,
        &[],
        &|_| {},
        (0, 0),
        &|_, _| {},
        &|cone, rid| cone.iter().filter(|e| e.from != rid).cloned().collect(),
    );
    assert!(
        unattributed.iter().any(|k| k == "unresolved-call"),
        "a reason no indexed edge gives: {unattributed:?}"
    );
}

/// A loop routine with a body hole of its own (`parse-incomplete`: a gap with no site, so it may
/// sit in the loop) keeps today's read. Hand-stated on the helper: d1 itself never asks, as it
/// skips a parse-incomplete loop routine (`d1_graph`). Masked: the callee after the loop is
/// parse-incomplete too, so the per-site fold gives back every reason text and the cross-check
/// alone would pass. Discrimination (2026-12-21): the `direct_coverage_gap` fallback dropped ->
/// no lite; restored, `parse-incomplete` caps.
#[test]
fn a_loop_routine_with_a_body_hole_keeps_todays_read() {
    let body = format!("{LOOP} Helper();");
    assert!(
        loop_lites_of(&body, &[]).is_empty(),
        "precondition: a gap after the loop gives no lite"
    );
    let lites = loop_lites_of(&body, &["Work", "Helper"]);
    assert!(
        lites.iter().any(|k| k == "parse-incomplete"),
        "the body hole caps: {lites:?}"
    );
}
