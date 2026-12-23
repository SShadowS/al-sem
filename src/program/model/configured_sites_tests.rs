//! ENG-762 stage (b): the cone's configured sites (`ResolvedCalls::configured`, built in
//! `attach_program_calls`) against the impact graph's `configuredDispatch` labels, and the
//! `configured` mark they put on the cone's typed edges, on `tests/fixtures/dependency-callers`
//! (its README states the fixture's hub, `ExecuteResponse`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use al_syntax::IdentifierFoldExt;

use crate::program::impact_graph::configured_dispatch::{CONDITION, SiteKey, Status};
use crate::program::inputs::WorkspaceInputs;

pub(crate) fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dependency-callers")
}

pub(crate) fn copy_dir(from: &Path, to: &Path) {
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

/// Ships `root/dep` (a copy of [`fixture`]) to `root/ws` as an app package with its source, in
/// place of the source folder. Only a package's parse is kept between a session's revisions: a
/// source folder has no stamp, so every refresh parses it again and always holds its trees.
pub(crate) fn package_dependency(root: &Path) {
    use crate::engine::deps::app_package_zip::test_apps;
    let manifest =
        test_apps::manifest_xml("437dbf0e-84ff-417a-965d-ed2bb9650972", "Base Application");
    let source = |name: &str| std::fs::read(root.join("dep/src").join(name)).unwrap();
    let (engine, workflow) = (source("Engine.al"), source("Workflow.al"));
    let app = test_apps::build_app(&[
        ("NavxManifest.xml", manifest.as_bytes()),
        ("SymbolReference.json", br#"{"Codeunits":[]}"#),
        ("src/Engine.al", engine.as_slice()),
        ("src/Workflow.al", workflow.as_slice()),
    ]);
    let packages = root.join("ws/.alpackages");
    std::fs::create_dir_all(&packages).unwrap();
    std::fs::write(packages.join("Microsoft_Base Application.app"), app).unwrap();
    let folders = root.join("ws/al-sem.dependencies.json");
    if folders.exists() {
        std::fs::remove_file(folders).unwrap();
    }
}

/// The fixture in a temp folder, its hub's text passed through `edit` (asserted to apply).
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

/// A position: 0-based row and start column, in bytes on both sides.
type Pos = (u32, u32);

/// One comparison of the two sides over `ExecuteResponse`.
#[derive(Debug, PartialEq, Eq)]
struct Agreement {
    /// The configured call sites both sides hold, by position, with the arm label each gives
    /// (`(cone's, graph's)`).
    common: BTreeMap<Pos, (String, String)>,
    /// Graph sites labelled at a position where the routine has no call site in the model
    /// (a publisher obligation, a handler edge): listed, not compared.
    graph_only: Vec<Pos>,
    /// The cone's configured call sites at a position where the graph has no site.
    cone_only_calls: Vec<Pos>,
    /// The cone's keys that are no call site and no call's own operation (record operations,
    /// direct facts): the graph has no site for them.
    cone_only_keys: Vec<SiteKey>,
}

/// Both sides over the workspace `ws` (`ws/` of a dependency-callers copy): the cone's set from
/// the production cross-app base (`attach_program_calls`, then the split), the graph's labels
/// from the sited graph of the same inputs. Both uncollapsed: per site, before any dead-site,
/// collided-id or `(from, to, kind)` reduction.
fn agreement(ws: &Path) -> Agreement {
    let inputs = Arc::new(WorkspaceInputs::read(ws, &Default::default()));
    let base = crate::engine::l4::capability_cone::build_cross_app_base(&inputs)
        .unwrap_or_else(|_| panic!("cross-app base"));
    let configured = &base.resolved.calls.configured;
    assert!(
        matches!(&configured.catalog.entries[..], [Status::Matched { .. }]),
        "{:?}",
        configured.catalog
    );
    let ers: Vec<_> = base
        .resolved
        .workspace
        .routines
        .iter()
        .filter(|r| r.name.eq_fold_identifier("ExecuteResponse"))
        .collect();
    assert_eq!(ers.len(), 1, "one ExecuteResponse row");
    let er = ers[0];
    let keys = configured.sites.get(&er.id).cloned().unwrap_or_default();
    assert!(
        configured.sites.keys().all(|r| r == &er.id),
        "only ExecuteResponse has configured sites: {:?}",
        configured.sites.keys()
    );
    let call_pos: BTreeMap<&str, Pos> = er
        .call_sites
        .iter()
        .map(|cs| {
            let a = &cs.source_anchor;
            (cs.id.as_str(), (a.start_line, a.start_column))
        })
        .collect();
    let mut cone: BTreeMap<Pos, String> = BTreeMap::new();
    let mut cone_only_keys = Vec::new();
    for (k, (_, label)) in &keys {
        match k {
            SiteKey::Call(id) => {
                let pos = *call_pos
                    .get(id.as_str())
                    .expect("a call key is a call site");
                assert!(cone.insert(pos, label.to_string()).is_none(), "{pos:?}");
            }
            // A call's own operation is keyed exactly when the call is.
            SiteKey::Operation(op) => match er.call_sites.iter().find(|c| c.operation_id == *op) {
                Some(cs) => assert!(keys.contains_key(&SiteKey::Call(cs.id.clone())), "{op}"),
                None => cone_only_keys.push(k.clone()),
            },
        }
    }

    let program = crate::program::resolved::ResolvedProgram::build(
        &inputs,
        crate::program::resolved::ProgramScope::CrossApp,
    )
    .expect("program");
    let g = crate::program::impact_graph::sited_from_program(&program, &|| false)
        .expect("not cancelled");
    let er_g = g.routines_named("executeresponse");
    assert_eq!(er_g.len(), 1, "one ExecuteResponse node");
    let mut graph_sites: BTreeMap<Pos, Option<String>> = BTreeMap::new();
    for s in 0..g.site_count() as u32 {
        let site = &g.sites()[s as usize];
        if site.from != er_g[0] {
            continue;
        }
        let Some(a) = site.anchor else { continue };
        let label = g
            .has_condition(s, CONDITION)
            .then(|| g.configured_arm(s).expect("arm").label.to_string());
        // Several sites at one position (a call and the edges it makes) carry one label.
        let prev = graph_sites.insert((a.start_line, a.start_col), label.clone());
        assert!(prev.is_none_or(|p| p == label), "{a:?}");
    }

    let mut common = BTreeMap::new();
    let mut graph_only = Vec::new();
    for (pos, label) in &graph_sites {
        let Some(label) = label else { continue };
        if !call_pos.values().any(|p| p == pos) {
            graph_only.push(*pos);
            continue;
        }
        let cone_label = cone.get(pos).cloned().unwrap_or_else(|| "-".into());
        common.insert(*pos, (cone_label, label.clone()));
    }
    // A cone call the graph holds unlabelled: in `common` with the graph's `-`.
    let mut cone_only_calls = Vec::new();
    for (pos, label) in &cone {
        match graph_sites.get(pos) {
            None => cone_only_calls.push(*pos),
            Some(None) => {
                common.insert(*pos, (label.clone(), "-".into()));
            }
            Some(Some(_)) => {}
        }
    }
    cone_only_keys.sort();
    Agreement {
        common,
        graph_only,
        cone_only_calls,
        cone_only_keys,
    }
}

/// The two sides agree site for site on their common domain: each common position carries
/// the same label on both, nothing is on one side alone unless listed (`want_cone_only`: the
/// cone's configured call sites the graph has no site for, and its other keys).
fn assert_agree(a: &Agreement, want_labels: &[&str], want_cone_only: (usize, usize)) {
    for (pos, (cone, graph)) in &a.common {
        assert_eq!(
            cone, graph,
            "the two sides label {pos:?} differently: {a:#?}"
        );
    }
    let mut labels: Vec<&str> = a.common.values().map(|(c, _)| c.as_str()).collect();
    labels.sort_unstable();
    assert_eq!(labels, want_labels, "{a:#?}");
    assert!(a.graph_only.is_empty(), "graph-only sites: {a:#?}");
    assert_eq!(
        (a.cone_only_calls.len(), a.cone_only_keys.len()),
        want_cone_only,
        "cone-only calls and keys: {a:#?}"
    );
}

#[test]
fn the_cone_and_the_graph_configure_the_same_sites() {
    // The fixture as it is: two arm bodies and the else body; the labels and the call before
    // the case are code on both sides.
    let a = agreement(&fixture().join("ws"));
    assert_agree(&a, &["DoNothingCode()", "PostCode()", "else"], (0, 0));
}

#[test]
fn the_same_callee_inside_and_outside_the_case_agrees_per_site() {
    let t = fixture_with(|s| {
        s.replacen(
            "        OnBeforeExecuteResponse(Variant);\n",
            "        OnBeforeExecuteResponse(Variant);\n        DoNothing();\n",
            1,
        )
    });
    let a = agreement(&t.path().join("ws"));
    // The `DoNothing` before the case is code on both sides, so in neither's labelled set.
    assert_agree(&a, &["DoNothingCode()", "PostCode()", "else"], (0, 0));
}

/// The label is code and its body configured, on both sides. The comment holds more two-byte
/// letters than the body has bytes, so counting characters on one side breaks the agreement.
#[test]
fn a_body_on_its_labels_row_is_configured_on_both_sides() {
    let t = fixture_with(|s| {
        s.replacen(
            "            DoNothingCode():\n                DoNothing();\n",
            "            DoNothingCode(): /* æøåæøåæøåæøåæøå */ DoNothing();\n",
            1,
        )
    });
    let a = agreement(&t.path().join("ws"));
    assert_agree(&a, &["DoNothingCode()", "PostCode()", "else"], (0, 0));
}

/// Code after the `case` on the last arm's last row is code: of the two `Commit()`s there,
/// only the one in the arm's body is keyed.
#[test]
fn code_after_the_case_on_an_arms_row_is_code() {
    let t = fixture_with(|s| {
        s.replacen(
            "                OnExecuteWorkflowResponse(Variant);\n        end;\n",
            "                begin OnExecuteWorkflowResponse(Variant); Commit(); end; end; Commit();\n",
            1,
        )
    });
    let a = agreement(&t.path().join("ws"));
    assert_agree(&a, &["DoNothingCode()", "PostCode()", "else"], (0, 1));
}

/// A direct fact in an arm body (`Commit`): the cone keys it by its operation id (F6: the arm
/// body's own facts are configured); a commit is an operation site, no call site, and the graph
/// has no site for it (no routine runs), so it is listed as a cone-only key.
#[test]
fn a_direct_fact_in_an_arm_is_a_cone_only_key() {
    let t = fixture_with(|s| {
        s.replacen(
            "                PostIt(Variant);\n",
            "                begin\n                    PostIt(Variant);\n                    Commit();\n                end;\n",
            1,
        )
    });
    let a = agreement(&t.path().join("ws"));
    assert_agree(&a, &["DoNothingCode()", "PostCode()", "else"], (0, 1));
    assert!(
        matches!(a.cone_only_keys[..], [SiteKey::Operation(_)]),
        "{:?}",
        a.cone_only_keys
    );
}

/// Each kind of call and operation, in an arm on its label's row and after the `case` on an
/// arm's row: a call through a codeunit variable, an insert that runs its trigger and a
/// subscriber, a `FieldRef` operation. Every edge out of `ExecuteResponse` carries the mark
/// exactly when its site starts in an arm; none is marked outside one.
#[test]
fn every_kind_of_edge_is_marked_by_where_its_site_starts() {
    let t = fixture_with(|s| {
        let s = s.replacen(
            "        WorkflowResponse: Record \"Workflow Response\";\n",
            "        WorkflowResponse: Record \"Workflow Response\";\n        Engine: Codeunit \"CF Engine\";\n        Entry: Record \"CF Dep Entry\";\n        RR: RecordRef;\n        FR: FieldRef;\n",
            1,
        );
        let s = s.replacen(
            "            DoNothingCode():\n                DoNothing();\n",
            "            DoNothingCode(): begin Engine.Process(); Entry.Insert(true); FR := RR.Field(1); FR.CalcField(); end;\n",
            1,
        );
        let s = s.replacen(
            "                OnExecuteWorkflowResponse(Variant);\n        end;\n",
            "                OnExecuteWorkflowResponse(Variant); end; Engine.Process(); Entry.Insert(true); FR.CalcField();\n",
            1,
        );
        format!(
            "{s}\ncodeunit 52911 \"WF Entry Sub\"\n{{\n    [EventSubscriber(ObjectType::Table, Database::\"CF Dep Entry\", 'OnAfterInsertEvent', '', false, false)]\n    local procedure OnEntryInserted(var Rec: Record \"CF Dep Entry\"; RunTrigger: Boolean)\n    begin\n    end;\n}}\n"
        )
    });
    let inputs = Arc::new(WorkspaceInputs::read(
        &t.path().join("ws"),
        &Default::default(),
    ));
    let base = crate::engine::l4::capability_cone::build_cross_app_base(&inputs)
        .unwrap_or_else(|_| panic!("cross-app base"));
    let routines = &base.resolved.workspace.routines;
    let er = routines
        .iter()
        .find(|r| r.name.eq_fold_identifier("ExecuteResponse"))
        .expect("ExecuteResponse row");
    let configured = &base.resolved.calls.configured;
    let mut at = BTreeMap::new();
    for cs in &er.call_sites {
        at.insert(cs.id.as_str(), cs.source_anchor.start());
    }
    for op in er.effect_operations() {
        at.insert(op.id.as_str(), op.source_anchor.start());
    }
    let field_refs: Vec<bool> = er
        .field_ref_operations
        .iter()
        .map(|op| configured.contains(&er.id, || SiteKey::Operation(op.id.clone())))
        .collect();
    assert_eq!(field_refs, [true, false], "the arm's, then the one after");
    let mut marks: BTreeMap<String, Vec<bool>> = BTreeMap::new();
    for e in base.rel().cone().iter().filter(|e| e.from == er.id) {
        let site = e.callsite_id.as_deref().or(e.operation_id.as_deref());
        let start = at[site.expect("every edge here has a site")];
        assert_eq!(
            e.configured,
            configured.in_arm(&er.id, start),
            "{e:?} starts at {start:?}"
        );
        let Some(name) = routines
            .iter()
            .find(|r| e.to.as_ref() == Some(&r.id))
            .map(|r| &r.name)
        else {
            continue;
        };
        marks
            .entry(name.fold_identifier())
            .or_default()
            .push(e.configured);
    }
    for name in ["process", "oninsert", "onentryinserted"] {
        let m = marks.get_mut(name).unwrap_or_else(|| panic!("{name}"));
        m.sort_unstable();
        assert_eq!(*m, [false, true], "{name}: one in the arm, one after it");
    }
}

/// The production cone (the cross-app base's relation) marks an edge out of an arm body
/// `configured` and an edge out of a label or from before the case not.
#[test]
fn the_cones_typed_edges_carry_the_configured_mark() {
    let inputs = Arc::new(WorkspaceInputs::read(
        &fixture().join("ws"),
        &Default::default(),
    ));
    let base = crate::engine::l4::capability_cone::build_cross_app_base(&inputs)
        .unwrap_or_else(|_| panic!("cross-app base"));
    let name_of: BTreeMap<&str, &str> = base
        .resolved
        .workspace
        .routines
        .iter()
        .map(|r| (r.id.as_str(), r.name.as_str()))
        .collect();
    let er = base
        .resolved
        .workspace
        .routines
        .iter()
        .find(|r| r.name.eq_fold_identifier("ExecuteResponse"))
        .expect("ExecuteResponse row");
    let mut got: Vec<(String, String, bool)> = base
        .rel()
        .cone()
        .iter()
        .filter(|e| e.from == er.id)
        .map(|e| {
            let to =
                e.to.as_deref()
                    .map_or("", |t| name_of.get(t).copied().unwrap_or(t));
            (to.fold_identifier(), e.kind.clone(), e.configured)
        })
        .collect();
    got.sort();
    got.dedup();
    let want: Vec<(String, String, bool)> = [
        ("donothing", true),
        ("donothingcode", false),
        ("onbeforeexecuteresponse", false),
        ("onexecuteworkflowresponse", true),
        ("postcode", false),
        ("postit", true),
    ]
    .into_iter()
    .map(|(n, c)| (n.to_string(), "direct-call".to_string(), c))
    .collect();
    assert_eq!(got, want);
    // Nothing else in the cone is marked: the catalog has one routine.
    assert!(
        base.rel()
            .cone()
            .iter()
            .all(|e| !e.configured || e.from == er.id)
    );
}
