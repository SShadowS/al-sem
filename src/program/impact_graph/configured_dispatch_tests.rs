//! The configured-dispatch catalog: the matcher's shapes, and its use by the
//! projection on `tests/fixtures/dependency-callers` (its README states the
//! fixture's hub).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::program::impact_graph::{SitedGraph, sited_from_program};
use crate::program::inputs::WorkspaceInputs;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dependency-callers")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &p);
        } else {
            std::fs::copy(e.path(), p).unwrap();
        }
    }
}

/// The fixture in a temp folder, its hub's text passed through `edit`.
fn fixture_with(edit: impl Fn(&str) -> String) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    copy_dir(&fixture(), t.path());
    let wf = t.path().join("dep/src/Workflow.al");
    let text = std::fs::read_to_string(&wf).unwrap();
    let edited = edit(&text);
    assert_ne!(edited, text, "the fixture edit applied");
    std::fs::write(&wf, edited).unwrap();
    t
}

fn program(ws: &Path) -> crate::program::resolved::ResolvedProgram {
    let inputs = Arc::new(WorkspaceInputs::read(ws, &Default::default()));
    crate::program::resolved::ResolvedProgram::build(
        &inputs,
        crate::program::resolved::ProgramScope::CrossApp,
    )
    .expect("program")
}

fn sited(ws: &Path) -> SitedGraph {
    sited_from_program(&program(ws), &|| false).expect("not cancelled")
}

/// [`extract`]'s regions over the program's source units (the units
/// [`probe`] reads).
fn regions(program: &crate::program::resolved::ResolvedProgram) -> HashMap<RoutineNodeId, Region> {
    use crate::program::profile::DependencyBodies;
    let ctx = &program.body().ctx;
    let units: Vec<&ParsedUnit> = match ctx.profile().dependency_bodies {
        DependencyBodies::Summary => ctx.parsed().iter().collect(),
        DependencyBodies::OnDemand | DependencyBodies::Keep => ctx.all_units(),
    };
    extract(CATALOG, ctx.graph(), &units).0
}

/// `(target routine name, arm label)` of every site out of `ExecuteResponse`,
/// sorted; the label is `-` on a site without the condition.
fn execute_response_sites(g: &SitedGraph) -> Vec<(String, String)> {
    let er = g.routines_named("executeresponse");
    assert_eq!(er.len(), 1, "one ExecuteResponse node");
    let mut out: Vec<(String, String)> = (0..g.site_count() as u32)
        .filter(|&s| g.sites()[s as usize].from == er[0])
        .map(|s| {
            let to = g.display(g.sites()[s as usize].to);
            let name = to.rsplit("::").next().unwrap_or("").to_string();
            let label = match (g.has_condition(s, CONDITION), g.configured_arm(s)) {
                (true, Some(a)) => {
                    assert_eq!(a.entry_name(), CATALOG[0].name);
                    a.label.to_string()
                }
                (false, None) => "-".to_string(),
                other => panic!("condition and arm table disagree on site {s}: {other:?}"),
            };
            (name, label)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[test]
fn the_catalog_labels_the_hubs_arm_sites_and_nothing_else() {
    let g = sited(&fixture().join("ws"));
    assert_eq!(
        g.catalog().entries,
        vec![Status::Matched {
            app_name: "Base Application".into(),
            app_version: "1.0.0.0".into(),
        }]
    );
    assert_eq!(
        execute_response_sites(&g),
        vec![
            // An arm body's call: configured.
            ("donothing".into(), "DoNothingCode()".into()),
            // ENG-762 F6: a case label runs to choose the arm: code.
            ("donothingcode".into(), "-".into()),
            // Before the case: code.
            ("onbeforeexecuteresponse".into(), "-".into()),
            // The else body: configured.
            ("onexecuteworkflowresponse".into(), "else".into()),
            ("postcode".into(), "-".into()),
            ("postit".into(), "PostCode()".into()),
        ],
        "the arm bodies and the else body are labelled; the labels and the header's call are not"
    );
    // Only ExecuteResponse's sites carry it.
    let er = g.routines_named("executeresponse")[0];
    for s in 0..g.site_count() as u32 {
        if g.has_condition(s, CONDITION) {
            assert_eq!(g.sites()[s as usize].from, er, "site {s}");
        }
    }
}

#[test]
fn a_signature_mismatch_labels_nothing_and_says_why() {
    let t = fixture_with(|s| s.replacen("xVariant: Variant)", "xVariant: Integer)", 1));
    let p = program(&t.path().join("ws"));
    let g = sited_from_program(&p, &|| false).expect("not cancelled");
    match &g.catalog().entries[..] {
        [Status::Mismatch { reason }] => {
            assert!(reason.contains("the signature differs"), "{reason}")
        }
        other => panic!("expected a mismatch, got {other:?}"),
    }
    assert!(
        (0..g.site_count() as u32).all(|s| !g.has_condition(s, CONDITION)),
        "no whole-body fallback"
    );
    assert!(regions(&p).is_empty(), "a mismatch yields no region");
}

/// The same callee called before the case and in an arm body: one code site
/// and one configured site (a per-site rule, never per callee).
#[test]
fn the_same_callee_inside_and_outside_the_case_gives_one_site_of_each() {
    let t = fixture_with(|s| {
        s.replacen(
            "        OnBeforeExecuteResponse(Variant);\n",
            "        OnBeforeExecuteResponse(Variant);\n        DoNothing();\n",
            1,
        )
    });
    let g = sited(&t.path().join("ws"));
    let sites = execute_response_sites(&g);
    assert!(
        sites.contains(&("donothing".into(), "-".into())),
        "the call before the case is code: {sites:?}"
    );
    assert!(
        sites.contains(&("donothing".into(), "DoNothingCode()".into())),
        "the call in the arm body is configured: {sites:?}"
    );
}

/// A body on its label's row: the label is code, the body is configured. The
/// comment holds more two-byte letters than the body has bytes, so the row
/// also fails when a site and an arm count columns differently (bytes against
/// characters), whichever side does.
#[test]
fn a_body_on_its_labels_row_is_configured_and_the_label_is_not() {
    let t = fixture_with(|s| {
        s.replacen(
            "            DoNothingCode():\n                DoNothing();\n",
            "            DoNothingCode(): /* æøåæøåæøåæøåæøå */ DoNothing();\n",
            1,
        )
    });
    let g = sited(&t.path().join("ws"));
    assert!(
        matches!(&g.catalog().entries[..], [Status::Matched { .. }]),
        "{:?}",
        g.catalog()
    );
    let sites = execute_response_sites(&g);
    assert!(
        sites.contains(&("donothing".into(), "DoNothingCode()".into()))
            && sites.contains(&("donothingcode".into(), "-".into())),
        "the body is configured, its label is code: {sites:?}"
    );
    assert!(
        sites.contains(&("postit".into(), "PostCode()".into())),
        "the other arm still labels: {sites:?}"
    );
    // The probe judges by the same position: the label's call is no arm call.
    let p = program(&t.path().join("ws"));
    let units = p.body().ctx.all_units();
    let callees = |min| {
        candidates(&g, p.body().ctx.graph(), &units, min)
            .into_iter()
            .find(|c| c.routine.ends_with("::ExecuteResponse"))
            .map(|c| (c.call_arms, c.callees))
    };
    assert_eq!(callees(3), Some((3, 3)));
}

/// An arm with no statement on its label's row: the label's call is in no
/// arm, for the graph and for the probe.
#[test]
fn an_empty_arm_holds_nothing() {
    let t = fixture_with(|s| {
        s.replacen(
            "            DoNothingCode():\n                DoNothing();\n",
            "            DoNothingCode(): ;\n",
            1,
        )
    });
    let p = program(&t.path().join("ws"));
    let g = sited_from_program(&p, &|| false).expect("not cancelled");
    let sites = execute_response_sites(&g);
    assert!(
        sites.contains(&("donothingcode".into(), "-".into())),
        "{sites:?}"
    );
    let found = candidates(&g, p.body().ctx.graph(), &p.body().ctx.all_units(), 2);
    let c = found
        .iter()
        .find(|c| c.routine.ends_with("::ExecuteResponse"))
        .expect("two arms call");
    assert_eq!((c.arms, c.call_arms), (3, 2), "{c:?}");
}

/// [`configured_sites`] (the cone's keyed set) over the graph's own sites of
/// `ExecuteResponse`, each fed as a `Call` key, is exactly the set the graph
/// labels: one decider, two keyings. `Operation` keys are not fed here:
/// `configured_sites_tests::a_direct_fact_in_an_arm_is_a_cone_only_key` pins those.
#[test]
fn configured_sites_keys_exactly_the_sites_the_graph_labels() {
    let p = program(&fixture().join("ws"));
    let g = sited_from_program(&p, &|| false).expect("not cancelled");
    let regions = regions(&p);
    assert_eq!(regions.len(), 1, "one region: {regions:?}");
    let er_id = regions.keys().next().expect("one region");
    let er = g
        .routine_node(er_id)
        .expect("ExecuteResponse is a graph node");
    let er_sites: Vec<u32> = (0..g.site_count() as u32)
        .filter(|&s| g.sites()[s as usize].from == er)
        .collect();
    let keyed = configured_sites(
        &regions,
        er_sites.iter().filter_map(|&s| {
            let a = g.sites()[s as usize].anchor?;
            Some((er_id.clone(), SiteKey::Call(s.to_string()), a.start()))
        }),
    );
    let from_cone: BTreeSet<String> = keyed
        .keys()
        .map(|(r, k)| {
            assert_eq!(r, er_id);
            match k {
                SiteKey::Call(s) => s.clone(),
                other => panic!("{other:?}"),
            }
        })
        .collect();
    let from_graph: BTreeSet<String> = er_sites
        .iter()
        .filter(|&&s| g.has_condition(s, CONDITION))
        .map(|s| s.to_string())
        .collect();
    assert!(
        !from_graph.is_empty(),
        "precondition: the graph labels sites"
    );
    assert_eq!(from_cone, from_graph);
}

#[test]
fn a_missing_routine_object_or_app_is_reported() {
    let t = fixture_with(|s| s.replacen("ExecuteResponse(", "ExecuteResponse2(", 1));
    let g = sited(&t.path().join("ws"));
    assert!(
        matches!(&g.catalog().entries[..], [Status::Mismatch { reason }] if reason.contains("no routine")),
        "{:?}",
        g.catalog()
    );
    let t = fixture_with(|s| {
        s.replacen(
            "\"Workflow Response Handling\"\n{",
            "\"Workflow Response Handler\"\n{",
            1,
        )
    });
    let g = sited(&t.path().join("ws"));
    assert!(
        matches!(&g.catalog().entries[..], [Status::Absent { reason }] if reason.contains("no Codeunit")),
        "{:?}",
        g.catalog()
    );
    assert_eq!(
        g.catalog().json()["entries"][0]["status"],
        "mismatch",
        "the report's word for it"
    );
    // A workspace with no such app: not loaded, not a mismatch.
    let g =
        sited(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/caller-relations/ws"));
    assert_eq!(g.catalog().entries, vec![Status::NotLoaded]);
}

/// `region_in` over one parsed routine (the identity and signature checks
/// are `extract`'s, above).
fn region_of(body: &str) -> Result<Region, String> {
    let text = routine_text(body);
    let file = al_syntax::parse(&text);
    let r = &file.objects[0].routines[0];
    region_in(0, &CATALOG[0], &file, &text, r.body)
}

fn routine_text(body: &str) -> String {
    format!(
        "codeunit 1 \"Workflow Response Handling\"\n{{\n    procedure ExecuteResponse()\n    var\n        WorkflowResponse: Record \"Workflow Response\";\n    begin\n{body}\n    end;\n}}\n"
    )
}

/// The arm holding each call of `calls` (each written once in `body`), `-`
/// for code.
fn arms_at(body: &str, calls: &[&str]) -> Vec<String> {
    let region = region_of(body).expect("a region");
    let text = routine_text(body);
    calls
        .iter()
        .map(|c| {
            assert_eq!(text.matches(c).count(), 1, "{c} is written once");
            let before = &text[..text.find(c).unwrap()];
            let at = SourcePos {
                line: before.matches('\n').count() as u32,
                col: (before.len() - before.rfind('\n').map_or(0, |i| i + 1)) as u32,
            };
            let arm = region.arms.iter().find(|a| a.holds(at));
            arm.map_or("-".to_string(), |a| a.label.clone())
        })
        .collect()
}

/// Labels on their own rows, over several rows, and beside their body; a body
/// over several rows with a `case` of its own (its labels included, all one
/// arm); code after the `case`.
#[test]
fn an_arm_is_its_body_and_nothing_else() {
    let body = "        case WorkflowResponse.\"Function Name\" of
            LabelA(),
            LabelB(),
              LabelC(): BodyA();
            LabelD():
                begin
                    BodyD();
                    case Inner() of
                        InnerLabel(): InnerBody();
                        else InnerElse();
                    end;
                    LastD();
                end;
            else BodyE();
        end;
        After();";
    assert_eq!(
        arms_at(
            body,
            &["LabelA(", "LabelB(", "LabelC(", "BodyA(", "LabelD("]
        ),
        ["-", "-", "-", "LabelA(), LabelB(), LabelC()", "-"]
    );
    assert_eq!(
        arms_at(
            body,
            &[
                "BodyD(",
                "Inner(",
                "InnerLabel(",
                "InnerBody(",
                "InnerElse(",
                "LastD("
            ]
        ),
        ["LabelD()"; 6],
        "the inner case belongs to its arm as a whole"
    );
    assert_eq!(arms_at(body, &["BodyE(", "After("]), ["else", "-"]);
}

/// Code that shares a row with an arm's body keeps its own class: the next
/// arm, the loop's `until`, the statement after the `case`.
#[test]
fn a_row_shared_with_an_arm_is_split_by_column() {
    assert_eq!(
        arms_at(
            "        repeat\n            case WorkflowResponse.\"Function Name\" of\n                A(): B(); C(): D(); else E(); end; until Finished(); After();",
            &["A(", "B(", "C(", "D(", "E(", "Finished(", "After("]
        ),
        ["-", "A()", "-", "C()", "else", "-", "-"]
    );
    // The end is exclusive.
    let r = region_of(
        "        case WorkflowResponse.\"Function Name\" of\n            A(): B();\n        end;",
    )
    .expect("a region");
    assert!(r.arms[0].holds(r.arms[0].start) && !r.arms[0].holds(r.arms[0].end));
}

/// `#if` inside the case: each real arm keeps its own label, and the
/// lowerer's label-less branch over the group takes neither labels nor bodies.
#[test]
fn a_preprocessor_group_in_the_case_hides_no_arm() {
    let body = "        case WorkflowResponse.\"Function Name\" of
            A():
                B();
#if EXTRA
            C():
                D();
#else
            E():
                F();
#endif
            else
                G();
        end;";
    assert_eq!(
        arms_at(body, &["A(", "B(", "C(", "D(", "E(", "F(", "G("]),
        ["-", "A()", "-", "C()", "-", "E()", "else"]
    );
    assert!(
        region_of(body)
            .unwrap()
            .arms
            .iter()
            .all(|a| !a.label.is_empty()),
        "no arm without a label"
    );
}

/// An arm the lowerer gives no label is still an arm: its labels all sit in a
/// `#if` group, or it is the `else` of another `#if` arm.
#[test]
fn an_arm_without_a_lowered_label_is_still_an_arm() {
    let body = "        case WorkflowResponse.\"Function Name\" of
#if EXTRA
            'POST'
#else
            'ALT'
#endif
            : // both codes post
                B();
            C():
                D();
        end;";
    assert_eq!(
        arms_at(body, &["B(", "C(", "D("]),
        ["#if EXTRA 'POST' #else 'ALT' #endif", "-", "C()"]
    );
    let body = "        case WorkflowResponse.\"Function Name\" of
            A():
                B();
#if EXTRA
            else
                C();
#else
            else
                D();
#endif
        end;";
    assert_eq!(
        arms_at(body, &["A(", "B(", "C(", "D("]),
        ["-", "A()", "else", "else"]
    );
}

/// A scrutinee that differs by build is no match: the label rule would hold
/// for one build only. A `#if` around an arm is no reason to refuse.
#[test]
fn a_scrutinee_under_a_preprocessor_condition_is_a_mismatch() {
    for header in [
        "#if EXTRA\nWorkflowResponse.\"Function Name\"\n#else\nOtherCode\n#endif\n",
        "WorkflowResponse.\"Function Name\"\n#if EXTRA\n+ 'X'\n#endif\n",
        "\n#if EXTRA\n'X' +\n#endif\nWorkflowResponse.\"Function Name\"\n",
    ] {
        let r = region_of(&format!(
            "        case\n{header}        of\n            'POST':\n                B();\n        end;"
        ));
        assert!(
            r.as_ref().is_err_and(|e| e.contains("depends on `#if`")),
            "{header}: {r:?}"
        );
    }
}

/// The probe: a `case` inside an arm holds marked calls, but the catalog
/// names the outer one only (both have an `else` arm here).
#[test]
fn the_probe_does_not_call_a_nested_case_catalogued() {
    let t = fixture_with(|s| {
        s.replacen(
            "                OnExecuteWorkflowResponse(Variant);\n",
            "                case Mode of\n                    1:\n                        DoNothing();\n                    else\n                        OnExecuteWorkflowResponse(Variant);\n                end;\n",
            1,
        )
    });
    let p = program(&t.path().join("ws"));
    let g = sited_from_program(&p, &|| false).expect("not cancelled");
    let found: Vec<(String, bool)> =
        candidates(&g, p.body().ctx.graph(), &p.body().ctx.all_units(), 1)
            .into_iter()
            .filter(|c| c.routine.ends_with("::ExecuteResponse"))
            .map(|c| (c.scrutinee, c.catalogued))
            .collect();
    assert_eq!(
        found,
        [
            ("WorkflowResponse.\"Function Name\"".to_string(), true),
            ("Mode".to_string(), false)
        ]
    );
}

#[test]
fn the_case_shape_must_be_exactly_one_case() {
    let ok = region_of(
        "        case WorkflowResponse.\"Function Name\" of\n            A():\n                B();\n            else\n                C();\n        end;",
    )
    .expect("one case");
    assert_eq!(
        ok.arms.iter().map(|a| a.label.as_str()).collect::<Vec<_>>(),
        vec!["A()", "else"]
    );
    // Case-insensitive, quotes folded: `workflowresponse."FUNCTION NAME"`.
    assert!(
        region_of(
            "        case workflowresponse.\"FUNCTION NAME\" of\n            A():\n                B();\n        end;"
        )
        .is_ok()
    );
    let none = region_of(
        "        case WorkflowResponse.Other of\n            A():\n                B();\n        end;",
    );
    assert!(
        none.unwrap_err().contains("no `case"),
        "a case on another scrutinee"
    );
    let two = region_of(
        "        case WorkflowResponse.\"Function Name\" of\n            A():\n                B();\n        end;\n        case WorkflowResponse.\"Function Name\" of\n            C():\n                D();\n        end;",
    );
    assert!(two.unwrap_err().contains("2 `case"), "two cases");
}
