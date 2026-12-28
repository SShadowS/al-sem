//! Engine-switch S7: the cross-app world built from the program engine.
//!
//! S7.1 — owning-app body resolution: a dependency's call sites are resolved from
//! the dependency's own view (its closure, its own-app shadowing), never the
//! workspace's.

use std::path::Path;

use crate::symbol_app::write_source_app;

use al_sem::program::model::calls::CallTarget;
use al_sem::program::node::ObjKey;
use al_sem::program::resolve::edge::{Evidence, RouteTarget};
use al_sem::program::resolve::full::build_context;

/// What a default `analyze` assembles: no rules.
const BASE: al_sem::program::model::workspace::AssemblyNeeds =
    al_sem::program::model::workspace::AssemblyNeeds::BASE;

const WS_GUID: &str = "aaaa1111-0000-0000-0000-0000000000a7";
const DEP_GUID: &str = "bbbb2222-0000-0000-0000-0000000000a7";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The command's one read of `ws` (#160).
fn read(ws: &Path) -> std::sync::Arc<al_sem::program::inputs::WorkspaceInputs> {
    al_sem::program::inputs::WorkspaceInputs::read(ws, &Default::default())
}

/// Workspace and dependency both declare a codeunit named "Shared Name" with a
/// procedure `Foo`. The dependency's `Work` calls its own internal `Helper` and
/// `Shared Name`.Foo through a variable.
fn shared_name_workspace(dir: &Path) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Shared.al"),
        "codeunit 50200 \"Shared Name\"\n{\n    procedure Foo()\n    begin\n    end;\n}\n",
    );
    write(
        &dir.join("src/Main.al"),
        "codeunit 50201 \"Ws Main\"\n{\n    procedure Go()\n    var\n        W: Codeunit \"Dep Worker\";\n        E: Codeunit \"Dep Events\";\n    begin\n        W.Work();\n        E.OnFoo();\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":50100,"Name":"Dep Worker","Methods":[{{"Name":"Work","Parameters":[]}}]}},{{"Id":50101,"Name":"Shared Name","Methods":[{{"Name":"Foo","Parameters":[]}}]}}],"AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/Worker.al",
                "codeunit 50100 \"Dep Worker\"\n{\n    procedure Work()\n    var\n        S: Codeunit \"Shared Name\";\n    begin\n        Helper();\n        S.Foo();\n    end;\n\n    internal procedure Helper()\n    begin\n    end;\n}\n",
            ),
            (
                "src/Shared.al",
                "codeunit 50101 \"Shared Name\"\n{\n    procedure Foo()\n    begin\n    end;\n}\n",
            ),
            (
                "src/Events.al",
                "codeunit 50102 \"Dep Events\"
{
    [IntegrationEvent(false, false)]
    procedure OnFoo()
    begin
    end;
}

codeunit 50103 \"Dep Listener\"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Events\", 'OnFoo', '', false, false)]
    local procedure HandleFoo()
    begin
    end;
}
",
            ),
        ],
        "",
    );
}

/// The target object number of every resolved route from the dependency's `run`.
fn targets_of_dep_run(dir: &Path) -> Vec<(String, i64)> {
    let ctx = build_context(dir).expect("context");
    let resolution = ctx.resolve_dependency_bodies();
    let graph = ctx.graph();
    let mut out = Vec::new();
    for ce in resolution.edges.iter() {
        let from = &ce.edge.from;
        if graph.apps.resolve(from.object.app).guid != DEP_GUID || from.name_lc != "work" {
            continue;
        }
        for r in &ce.edge.routes {
            assert!(
                !matches!(r.evidence, Evidence::Unknown(_)),
                "unresolved route from the dependency: {:?}",
                r.evidence
            );
            if let RouteTarget::Routine(id) = &r.target {
                let app = graph.apps.resolve(id.object.app).guid.clone();
                let ObjKey::Id(n) = id.object.key else {
                    panic!("numberless target {id:?}")
                };
                out.push((app, n));
            }
        }
    }
    out.sort();
    out
}

/// Both calls resolve INSIDE the dependency: `Helper` to its own codeunit, and
/// `"Shared Name".Foo` to the dependency's own "Shared Name", not the workspace's
/// (the workspace is not in the dependency's closure).
///
/// Discrimination (2026-10-06): passing the primary app as the caller app in
/// `resolve_dependency_bodies` makes every dependency caller id carry the
/// workspace's app (and miss the object map), so no edge from the dependency's
/// `Work` is found and the test fails (`left: []`); restored, it passes.
#[test]
fn a_dependency_body_resolves_from_its_own_app() {
    let dir = tempfile::tempdir().unwrap();
    shared_name_workspace(dir.path());
    assert_eq!(
        targets_of_dep_run(dir.path()),
        vec![(DEP_GUID.to_string(), 50100), (DEP_GUID.to_string(), 50101)]
    );
}

const TEST_GUID: &str = "cccc3333-0000-0000-0000-0000000000a7";

/// A test app that depends on the workspace (as a test app does) calls the
/// workspace's `internal` procedure. `friend` decides whether the workspace's
/// app.json lists the test app in `internalsVisibleTo` (with its GUID upper-cased:
/// GUIDs compare case-insensitively; and a stale name, which alc does not read:
/// the GUID and the publisher must match, ENG-163 r17 alc probe).
fn friend_workspace(dir: &Path, friend: bool) {
    let friends = if friend {
        format!(
            r#","internalsVisibleTo":[{{"id":"{}","name":"XTest Old Name","publisher":"probe"}}]"#,
            TEST_GUID.to_uppercase()
        )
    } else {
        String::new()
    };
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}]{friends}}}"#
        ),
    );
    write(
        &dir.join("src/Secret.al"),
        "codeunit 50202 \"Ws Secret\"
{
    internal procedure Hidden()
    begin
    end;
}
",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":50300,"Name":"Test Caller","Methods":[{{"Name":"Run","Parameters":[]}}]}}],"AppId":"{TEST_GUID}","Name":"XTest","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XTest_1.0.0.0.app"),
        TEST_GUID,
        "XTest",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Caller.al",
            "codeunit 50300 \"Test Caller\"
{
    procedure Work()
    var
        S: Codeunit \"Ws Secret\";
    begin
        S.Hidden();
    end;
}
",
        )],
        &format!(
            r#"<Dependencies><Dependency Id="{WS_GUID}" Name="XWs" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        ),
    );
}

/// The test app's call to the workspace's `Hidden`: the evidence of its one route.
fn hidden_call_evidence(dir: &Path) -> String {
    let ctx = build_context(dir).expect("context");
    let resolution = ctx.resolve_dependency_bodies();
    let graph = ctx.graph();
    let edges: Vec<_> = resolution
        .edges
        .iter()
        .filter(|ce| graph.apps.resolve(ce.edge.from.object.app).guid == TEST_GUID)
        .collect();
    assert_eq!(edges.len(), 1, "one call site in the test app");
    assert_eq!(edges[0].edge.routes.len(), 1);
    let r = &edges[0].edge.routes[0];
    match &r.target {
        RouteTarget::Routine(id) => {
            format!("{}:{}", graph.apps.resolve(id.object.app).guid, id.name_lc)
        }
        _ => format!("{:?}", r.evidence),
    }
}

/// The workspace's own app.json `internalsVisibleTo` is read: its friend resolves
/// the call, a non-friend is refused. Before S7.1 the workspace unit's friend list
/// was always empty, so DO's test app had many `InternalNotVisible` call sites.
///
/// Discrimination (2026-10-06): restoring `internals_visible_to: Vec::new()` for
/// the workspace unit in `SnapshotBuilder` makes the friend case come back
/// `Unknown(InternalNotVisible)`; so does comparing the friend GUID with `==` in
/// `wire_friend_authorizations`. Restored, it passes.
#[test]
fn a_friend_dependency_sees_the_workspaces_internal_members() {
    let friend = tempfile::tempdir().unwrap();
    friend_workspace(friend.path(), true);
    assert_eq!(
        hidden_call_evidence(friend.path()),
        format!("{WS_GUID}:hidden")
    );

    let stranger = tempfile::tempdir().unwrap();
    friend_workspace(stranger.path(), false);
    assert_eq!(
        hidden_call_evidence(stranger.path()),
        "Unknown(InternalNotVisible)"
    );
}

/// The cross-app fixtures: each has dependency code in the model.
fn cross_app_fixtures() -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    [
        "r3a5-fixtures/ws",
        "r3a4-fixtures/ws",
        "r2-5b-fixtures/cross-app-resolution",
        "r0-corpus/ws-d13-internal-call",
        "r0-corpus/ws-d13-member-call",
        "r0-corpus/ws-d16-obsolete",
        "r0-corpus/ws-d17-drift",
    ]
    .iter()
    .map(|f| root.join(f))
    .collect()
}

/// The cross-app model's row ORDER is a contract: the symbol table is last-wins and
/// the extension-field merge first-wins, so a dependency's parsed source must come
/// after the symbol-only (ABI) rows it may shadow. Every routine row is, in order:
/// the workspace's (`ws:` units), then every symbol-only dependency's ABI rows
/// (no source unit), then every source-bearing dependency's parsed rows (`dep:`
/// units). Until engine-switch S9.6 this was pinned by comparing with the legacy
/// merged model (`cross_app_l3`), deleted with L3; the order is now stated directly.
///
/// Discrimination (2026-10-08): appending the ABI rows AFTER the parsed dependency
/// rows in `append_dependency_rows` fails this test on `r3a5-fixtures/ws` (ranks
/// `[0, 0, 2, 2, 1]`); restored, it passes.
#[test]
fn the_cross_app_model_rows_are_workspace_then_abi_then_parsed_dependencies() {
    use al_sem::program::model::workspace::assemble_and_resolve_cross_app_from_program;
    for ws in cross_app_fixtures() {
        let ctx = build_context(&ws).expect("context");
        let (model, _) = assemble_and_resolve_cross_app_from_program(
            &al_sem::program::inputs::WorkspaceInputs::read(&ws, &Default::default()),
            false,
            &ctx,
            None,
            &Default::default(),
            BASE,
        )
        .expect("program model");
        // Rank of each routine's block: 0 workspace, 1 ABI, 2 parsed dependency.
        let ranks: Vec<u8> = model
            .workspace
            .routines
            .iter()
            .map(|r| {
                let unit = r.source_anchor.source_unit_id.as_str();
                if unit.starts_with("ws:") {
                    0
                } else if unit.is_empty() {
                    1
                } else {
                    assert!(unit.starts_with("dep:"), "{}: unit {unit:?}", ws.display());
                    2
                }
            })
            .collect();
        assert!(
            ranks.contains(&0) && ranks.iter().any(|&k| k > 0),
            "{}: workspace and dependency rows must both be present",
            ws.display()
        );
        if ws.ends_with("r3a5-fixtures/ws") {
            assert!(
                ranks.contains(&1) && ranks.contains(&2),
                "r3a5-fixtures/ws has both ABI and parsed dependency rows"
            );
        }
        assert!(
            ranks.windows(2).all(|w| w[0] <= w[1]),
            "{}: rows must be workspace, then ABI, then parsed dependencies: {ranks:?}",
            ws.display()
        );
    }
}

/// `"<object number>.<routine name>"` of a model routine id.
fn routine_label(m: &al_sem::program::model::workspace::Model, id: &str) -> String {
    let r = m
        .workspace
        .routines
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("no model routine {id}"));
    format!("{}.{}", r.object_id.rsplit('/').next().unwrap(), r.name)
}

/// S7.3: in the cross-app model every body's calls come from the program engine —
/// the workspace's call into the dependency now lands on the dependency's model
/// routine, and the dependency's own calls resolve from its own view — and the
/// event graph binds a subscriber that lives in the dependency. (Since S8.2 the
/// workspace raises the dependency event: a subscriber of an event no demanded
/// routine raises is not in the model.)
///
/// Discrimination (2026-10-06): limiting `Converter::model_apps` to the primary app
/// turns the three calls into the dependency into to-less `ExternalTarget` edges
/// (and the dependency's own call sites get no program edge); limiting the event
/// graph's `in_model` to the primary app leaves `HandleFoo` unmapped. Each fails
/// the test; restored, it passes.
#[test]
fn the_cross_app_model_resolves_dependency_bodies_and_events() {
    use al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program;
    let dir = tempfile::tempdir().unwrap();
    shared_name_workspace(dir.path());
    let m = assemble_and_resolve_cross_app_program(&read(dir.path()), false, BASE)
        .expect("model")
        .resolved;
    let calls = m.calls.clone();
    let mut resolved: Vec<String> = calls
        .kept_edges()
        .iter()
        .filter_map(|e| {
            let CallTarget::One(to) = &e.target else {
                return None;
            };
            Some(format!(
                "{} -> {} {:?}",
                routine_label(&m, &e.from),
                routine_label(&m, to),
                e.resolution
            ))
        })
        .collect();
    resolved.sort();
    assert_eq!(
        resolved,
        vec![
            "50100.Work -> 50100.Helper Resolved",
            "50100.Work -> 50101.Foo Resolved",
            "50201.Go -> 50100.Work Resolved",
            "50201.Go -> 50102.OnFoo Resolved",
        ]
    );

    let events = m.events.clone();
    let handle = events
        .graph
        .edges
        .iter()
        .find(|e| routine_label(&m, &e.subscriber_routine_id) == "50103.HandleFoo")
        .expect("the dependency subscriber is in the event graph");
    assert_eq!(handle.resolution, "resolved");
    let event = events
        .graph
        .events
        .iter()
        .find(|ev| ev.id == handle.event_id)
        .unwrap();
    assert_eq!(
        routine_label(&m, event.publisher_routine_id.as_ref().unwrap()),
        "50102.OnFoo"
    );
}

/// S7.3: a call into a SYMBOL-ONLY dependency lands on that routine's model row
/// (the bodyless ABI row), joined through the program id `AbiRowIds` maps, not
/// left as a to-less dependency target. On `r3a5-fixtures/ws`, whose
/// `55555555-…` dependency ships no source.
///
/// Discrimination (2026-10-06): passing `None` for the ABI rows in
/// `assemble_and_resolve_cross_app_program` leaves those calls to-less and the
/// test fails; restored, it passes.
#[test]
fn a_call_into_a_symbol_only_dependency_lands_on_its_model_row() {
    use al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program;
    let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r3a5-fixtures/ws");
    let m = assemble_and_resolve_cross_app_program(&read(&ws), false, BASE)
        .expect("model")
        .resolved;
    let calls = m.calls.clone();
    let bodyless: Vec<&str> = m
        .workspace
        .routines
        .iter()
        .filter(|r| r.app_guid.starts_with("55555555") && !r.body_available)
        .map(|r| r.id.as_str())
        .collect();
    assert!(!bodyless.is_empty(), "fixture has symbol-only rows");
    let landed = calls
        .kept_edges()
        .iter()
        .filter(|e| matches!(&e.target, CallTarget::One(t) if bodyless.contains(&t.as_str())))
        .count();
    assert!(landed > 0, "no call landed on a symbol-only model row");
}

/// A workspace calling a dependency's `internal` procedure; `friend` decides whether
/// the dependency's manifest lists the workspace in `<InternalsVisibleTo>`.
fn internal_call_workspace(dir: &Path, friend: bool) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Main.al"),
        "codeunit 50201 \"Ws Main\"\n{\n    procedure Go()\n    var\n        D: Codeunit \"Dep Secret\";\n    begin\n        D.Hidden();\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Codeunits":[{{"Id":50110,"Name":"Dep Secret","Methods":[{{"Name":"Hidden","Parameters":[]}}]}}],"AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let friends = if friend {
        format!(
            r#"<InternalsVisibleTo><Module Id="{WS_GUID}" Name="XWs" Publisher="probe" /></InternalsVisibleTo>"#
        )
    } else {
        String::new()
    };
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Secret.al",
            "codeunit 50110 \"Dep Secret\"\n{\n    internal procedure Hidden()\n    begin\n    end;\n}\n",
        )],
        &friends,
    );
}

fn d13_count(dir: &Path) -> usize {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let names = vec!["d13-cross-app-internal-call".to_string()];
    project_r4_findings_cross_app(dir, &registered_detectors(), "x", &names).finding_count
}

/// d13 and calls into a dependency's `internal` procedure, end to end through the
/// cross-app base. A FRIEND (named in the dependency's `<InternalsVisibleTo>`) was
/// let in on purpose: no finding (engine-switch S8.5; all such cross-app
/// findings on CDO/DO were friend calls). A stranger's call cannot compile: the
/// program resolver refuses it (`InternalNotVisible`), so there is no edge to flag.
/// d13's remaining positive is the `[InternalProc]` shape (`ws-d13-internal-call`'s
/// golden).
///
/// Discrimination (2026-10-06): removing the friend skip in `detect_d13` reports
/// the friend case (`left: 1`); making `resolver::internal_visible_across` always
/// true (the legacy resolver's blindness to visibility) reports the stranger case.
/// Each fails the test; restored, it passes.
#[test]
fn d13_does_not_flag_a_call_the_dependency_allows() {
    let friend = tempfile::tempdir().unwrap();
    internal_call_workspace(friend.path(), true);
    assert_eq!(d13_count(friend.path()), 0);
    let stranger = tempfile::tempdir().unwrap();
    internal_call_workspace(stranger.path(), false);
    assert_eq!(d13_count(stranger.path()), 0);
}

/// ENG-1085: an insert into a dependency's table runs the dependency's `internal` subscriber.
/// Nobody calls it, and both apps compile (alc 18.0.41), so d13 is silent.
///
/// Discrimination (2026-12-24): without the subscriber skip in `detect_d13` this fails (`left: 1`).
#[test]
fn d13_does_not_flag_a_dependencys_internal_subscriber() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &ws.join("src/Main.al"),
        "codeunit 50201 \"Ws Main\"\n{\n    procedure Go()\n    var\n        R: Record \"Dep Row\";\n    begin\n        R.Insert(true);\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &ws.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Row.al", &table(50110, "Dep Row")),
            (
                "src/Subs.al",
                "codeunit 50111 \"Dep Subs\"\n{\n    [EventSubscriber(ObjectType::Table, Database::\"Dep Row\", 'OnAfterInsertEvent', '', false, false)]\n    internal procedure OnRowInsert(var Rec: Record \"Dep Row\"; RunTrigger: Boolean)\n    begin\n    end;\n}\n",
            ),
        ],
        "",
    );
    assert_eq!(d13_count(ws), 0);
}

/// An API page with no write-surface property: d64's shape B.
fn api_page(number: u32, name: &str, table: &str) -> String {
    format!(
        "page {number} \"{name}\"\n{{\n    PageType = API;\n    APIPublisher = 'probe';\n    APIGroup = 'probe';\n    APIVersion = 'v1.0';\n    EntityName = 'thing{number}';\n    EntitySetName = 'things{number}';\n    SourceTable = \"{table}\";\n\n    layout\n    {{\n        area(Content)\n        {{\n            field(Code; Rec.Code) {{ }}\n        }}\n    }}\n}}\n"
    )
}

fn table(number: u32, name: &str) -> String {
    format!(
        "table {number} \"{name}\"\n{{\n    fields\n    {{\n        field(1; Code; Code[20]) {{ }}\n    }}\n}}\n"
    )
}

/// S7.4: the cross-app model holds dependency OBJECTS, and an object-anchored
/// finding (d64 names its page) is scoped by the object's app: a dependency's API
/// page is not reported, the workspace's is. On DO, three Microsoft "System
/// Application Test Library" mock API pages were reported before this.
///
/// Discrimination (2026-10-06): dropping the object entries from
/// `run_detectors_cross_app`'s role map reports the dependency page too
/// (`left: 2`); restored, it passes.
#[test]
fn an_object_finding_in_a_dependency_is_out_of_scope() {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(&ws.join("src/Table.al"), &table(50210, "Ws Thing"));
    write(
        &ws.join("src/Api.al"),
        &api_page(50211, "Ws Api", "Ws Thing"),
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let (dep_table, dep_page) = (
        table(50120, "Dep Thing"),
        api_page(50121, "Dep Api", "Dep Thing"),
    );
    write_source_app(
        &ws.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[("src/Table.al", &dep_table), ("src/Api.al", &dep_page)],
        "",
    );
    let names = vec!["d64-api-page-write-surface".to_string()];
    let p = project_r4_findings_cross_app(ws, &registered_detectors(), "x", &names);
    assert_eq!(p.finding_count, 1, "{:#?}", p.findings);
    assert!(
        p.findings[0]
            .primary_location
            .source_unit_id
            .starts_with("ws:"),
        "{:#?}",
        p.findings[0]
    );
}

/// A dependency's `Send` skips its table write when a subscriber sets IsHandled; the
/// workspace subscriber sets it, after an early `exit` when `early_exit`.
fn ishandled_workspace(dir: &Path, early_exit: bool) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    let guard = if early_exit {
        "        if Skip() then\n            exit;\n"
    } else {
        ""
    };
    write(
        &dir.join("src/Subs.al"),
        &format!(
            "codeunit 50230 \"Ws Subs\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Sender\", 'OnBeforeSend', '', false, false)]\n    local procedure HandleSend(var IsHandled: Boolean)\n    begin\n{guard}        IsHandled := true;\n    end;\n\n    local procedure Skip(): Boolean\n    begin\n        exit(false);\n    end;\n}}\n"
        ),
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Log.al", &table(50130, "Dep Log")),
            (
                "src/Sender.al",
                "codeunit 50131 \"Dep Sender\"\n{\n    procedure Send()\n    var\n        IsHandled: Boolean;\n        Log: Record \"Dep Log\";\n    begin\n        IsHandled := false;\n        OnBeforeSend(IsHandled);\n        if IsHandled then\n            exit;\n        Log.Insert();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnBeforeSend(var IsHandled: Boolean)\n    begin\n    end;\n}\n",
            ),
        ],
        "",
    );
}

fn d43_confidence(dir: &Path) -> Vec<String> {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let names = vec!["d43-event-ishandled-skip".to_string()];
    project_r4_findings_cross_app(dir, &registered_detectors(), "x", &names)
        .findings
        .iter()
        .map(|f| f.confidence.level.clone())
        .collect()
}

/// S7.4 triage fix: d43 reaches a dependency caller that skips its write on
/// IsHandled. A subscriber that sets IsHandled unconditionally is "confirmed"; one
/// that can `exit` before the setter sets it on some paths only, so "likely" —
/// `classify_subscriber` called every top-level setter "always sets" (CDO's eDocs
/// Sending Profile subscriber, several findings on CDO and DO).
///
/// Discrimination (2026-10-06): removing the `exit_before` condition in
/// `classify_subscriber` makes the early-exit case "confirmed"; restored, it passes.
#[test]
fn d43_does_not_call_a_setter_after_an_early_exit_certain() {
    let plain = tempfile::tempdir().unwrap();
    ishandled_workspace(plain.path(), false);
    assert_eq!(d43_confidence(plain.path()), vec!["confirmed"]);
    let early = tempfile::tempdir().unwrap();
    ishandled_workspace(early.path(), true);
    assert_eq!(d43_confidence(early.path()), vec!["likely"]);
}

/// #271: the dependency publishes `OnBeforeSend` on `Dep Sender` and has NO guarded
/// dispatch of its own; the only one is the workspace `Ws Caller.Send`, which calls
/// `Sender.OnBeforeSend(IsHandled)` through a codeunit variable.
fn ishandled_var_workspace(dir: &Path) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Code.al"),
        "codeunit 50230 \"Ws Caller\"\n{\n    procedure Send()\n    var\n        Sender: Codeunit \"Dep Sender\";\n        Log: Record \"Dep Log\";\n        IsHandled: Boolean;\n    begin\n        IsHandled := false;\n        Sender.OnBeforeSend(IsHandled);\n        if not IsHandled then\n            Log.Insert();\n    end;\n}\ncodeunit 50231 \"Ws Subs\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Sender\", 'OnBeforeSend', '', false, false)]\n    local procedure HandleSend(var IsHandled: Boolean)\n    begin\n        IsHandled := true;\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Log.al", &table(50130, "Dep Log")),
            (
                "src/Sender.al",
                "codeunit 50131 \"Dep Sender\"\n{\n    [IntegrationEvent(false, false)]\n    procedure OnBeforeSend(var IsHandled: Boolean)\n    begin\n    end;\n}\n",
            ),
        ],
        "",
    );
}

/// #271 item 3: d43 reaches a dependency publisher called through a codeunit
/// variable (a `variable-typed-call` edge). The dependency has no guarded dispatch,
/// so the finding can only come from the workspace caller.
#[test]
fn d43_follows_a_codeunit_variable_call_to_a_dependency_publisher() {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let dir = tempfile::tempdir().unwrap();
    ishandled_var_workspace(dir.path());
    let names = vec!["d43-event-ishandled-skip".to_string()];
    let p = project_r4_findings_cross_app(dir.path(), &registered_detectors(), "x", &names);
    let levels: Vec<&str> = p
        .findings
        .iter()
        .map(|f| f.confidence.level.as_str())
        .collect();
    assert_eq!(levels, vec!["confirmed"]);
    let step0 = &p.findings[0].evidence_path[0];
    assert!(
        step0
            .routine_id
            .starts_with(&format!("{WS_GUID}:Codeunit:50230#")),
        "evidence starts at Ws Caller: {step0:#?}"
    );
}

/// S7.4: the cross-app world is the workspace and the dependencies it requires. An
/// app that depends ON the workspace — a test app — is loaded by the snapshot (DO's
/// ancestor `.alpackages` holds one) but is not one of them; its subscribers made
/// two d45 false positives and hid four dead-event d12 findings on DO.
///
/// Discrimination (2026-10-06): making `ProgramContext::is_required_dependency`
/// accept every app but the workspace puts the test app's routine in the model and
/// fails the test; restored, it passes.
#[test]
fn an_app_that_depends_on_the_workspace_is_not_in_the_cross_app_model() {
    use al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program;
    let dir = tempfile::tempdir().unwrap();
    friend_workspace(dir.path(), true);
    let x = assemble_and_resolve_cross_app_program(&read(dir.path()), false, BASE).expect("model");
    let apps: std::collections::BTreeSet<&str> = x
        .resolved
        .workspace
        .routines
        .iter()
        .map(|r| r.app_guid.as_str())
        .collect();
    assert_eq!(apps.into_iter().collect::<Vec<_>>(), vec![WS_GUID]);
    assert!(x.dependency_apps.is_empty(), "{:?}", x.dependency_apps);
}

/// Several dependency subscribers and one workspace subscriber of a dependency
/// event all write one table.
fn shared_subscribers_workspace(dir: &Path) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    let sub = |n: u32, name: &str| {
        format!(
            "codeunit {n} \"{name}\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Hub\", 'OnRegister', '', false, false)]\n    local procedure Handle{n}()\n    var\n        Log: Record \"Dep Log\";\n    begin\n        Log.Insert();\n    end;\n}}\n"
        )
    };
    write(&dir.join("src/Sub.al"), &sub(50240, "Ws Sub"));
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    let dep_subs: Vec<(String, String)> = (0..20)
        .map(|i| {
            (
                format!("src/Sub{i}.al"),
                sub(50140 + i, &format!("Dep Sub {i}")),
            )
        })
        .collect();
    let mut sources: Vec<(&str, &str)> = dep_subs
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let log = table(50130, "Dep Log");
    sources.push(("src/Log.al", &log));
    sources.push((
        "src/Hub.al",
        "codeunit 50139 \"Dep Hub\"\n{\n    [IntegrationEvent(false, false)]\n    procedure OnRegister()\n    begin\n    end;\n}\n",
    ));
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &sources,
        "",
    );
}

/// S7.4 triage fix: d44 anchors a finding on a WORKSPACE subscriber when the event
/// has one. It took the first subscriber in id order, which in cross-app mode can
/// be a dependency's; the scope filter then dropped the finding (some were lost on CDO and
/// DO for OnRegisterManualSetup).
///
/// Since ENG-757 each workspace subscriber has its own finding; here there is one.
#[test]
fn d44_anchors_on_the_workspace_subscriber() {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let dir = tempfile::tempdir().unwrap();
    shared_subscribers_workspace(dir.path());
    let names = vec!["d44-event-multi-subscriber-overlap".to_string()];
    let p = project_r4_findings_cross_app(dir.path(), &registered_detectors(), "x", &names);
    assert_eq!(p.finding_count, 1, "{:#?}", p.findings);
    assert_eq!(
        p.findings[0].primary_location.source_unit_id,
        "ws:src/Sub.al"
    );
}

/// S7.6 contract: with no dependency, cross-app mode IS single-app mode. On every
/// r0 corpus fixture without a `.alpackages` folder, every registered detector
/// reports the same findings through `project_r4_findings_cross_app` as through the
/// single-app `project_r4_findings` over the program-backed model. Before S7.6 the
/// cross-app context had no call-site index, root classifications or ordering
/// facts, so the detectors reading them (d40/d41/d42/d47/d49/d50/d51/d55/d61)
/// were blind there.
///
/// Discrimination (2026-10-06): restoring the EMPTY call-site index in
/// `build_detector_context_cross_app` makes fixtures differ; restored, it passes.
#[test]
fn without_dependencies_cross_app_mode_reports_what_single_app_mode_does() {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::{project_r4_findings, project_r4_findings_cross_app};
    let detectors = registered_detectors();
    let names: Vec<String> = detectors.iter().map(|d| d.name.clone()).collect();
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus");
    let mut dirs: Vec<_> = std::fs::read_dir(&corpus)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir() && !p.join(".alpackages").exists())
        .collect();
    dirs.sort();
    let (mut compared, mut differ) = (0, Vec::new());
    for ws in &dirs {
        // Built with what every registered detector reads (d65: the rules),
        // as the cross-app projection builds its base.
        let Some(single) =
            al_sem::program::model::program_calls::assemble_and_resolve_workspace_program(
                &al_sem::program::inputs::WorkspaceInputs::read(ws, &Default::default()),
                false,
                al_sem::engine::l5::registry::assembly_needs(&detectors),
            )
        else {
            continue;
        };
        let ids = |p: al_sem::engine::l5::finding::R4FindingsProjection| {
            p.findings.into_iter().map(|f| f.id).collect::<Vec<_>>()
        };
        let a = ids(project_r4_findings(&single, &detectors, "x", &names));
        let b = ids(project_r4_findings_cross_app(ws, &detectors, "x", &names));
        compared += 1;
        if a != b {
            differ.push(ws.file_name().unwrap().to_string_lossy().to_string());
        }
    }
    assert!(compared > 150, "compared only {compared} fixtures");
    assert!(differ.is_empty(), "cross-app != single-app on {differ:?}");
}

/// Through the cross-app base: a `Temp Blob` stream is in memory, so neither the
/// workspace's `TempBlob.CreateOutStream` nor the dependency's own
/// `TempBlobImpl.CreateOutStream` (on a `Codeunit "Temp Blob Impl."`) gets a
/// FILE fact. S7.6 first stopped the substring match that took `Temp Blob Impl.`
/// for `Temp Blob` (CDO's d47 reported one stream twice); the r2 fact check
/// (n10, c25) then found the workspace's own `Temp Blob` call reported as file
/// access, and `capability::io::is_file_write_call` dropped the `Temp Blob` arm.
/// A `File` write is still one (the positive control).
///
/// Discrimination (2026-11-06): giving `is_file_write_call` back a
/// `Temp Blob` + `createoutstream` arm puts a FILE fact on `Go` and fails the
/// first assertion; restored, it passes.
#[test]
fn temp_blob_is_not_file_io() {
    use al_sem::engine::l4::capability_cone::project_r3a5_cross_app;
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &ws.join("src/Main.al"),
        "codeunit 50201 \"Ws Main\"\n{\n    procedure Go()\n    var\n        B: Codeunit \"Temp Blob\";\n        S: OutStream;\n    begin\n        B.CreateOutStream(S);\n    end;\n\n    procedure WriteFile()\n    var\n        F: File;\n    begin\n        F.Create('out.txt');\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &ws.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/TempBlob.al",
                "codeunit 50150 \"Temp Blob\"\n{\n    procedure CreateOutStream(var OutStream: OutStream)\n    var\n        TempBlobImpl: Codeunit \"Temp Blob Impl.\";\n    begin\n        TempBlobImpl.CreateOutStream(OutStream);\n    end;\n}\n",
            ),
            (
                "src/TempBlobImpl.al",
                "codeunit 50151 \"Temp Blob Impl.\"\n{\n    procedure CreateOutStream(var OutStream: OutStream)\n    begin\n    end;\n}\n",
            ),
        ],
        "",
    );
    let p = project_r3a5_cross_app(ws, "x");
    let file_facts: Vec<(String, bool)> = p
        .summaries
        .iter()
        .flat_map(|s| {
            s.capability_facts_direct
                .iter()
                .filter(|f| f.resource_kind == "file")
                .map(move |_| (s.routine_id.clone(), s.is_dep_routine))
        })
        .collect();
    // One FILE fact, in the workspace: `WriteFile`'s `File.Create`. No Temp Blob
    // routine on either side has one (`Go`, `Temp Blob`, `Temp Blob Impl.`).
    assert_eq!(file_facts.len(), 1, "{file_facts:?}");
    assert!(!file_facts[0].1, "{file_facts:?}");
}

/// A routine raises an IsHandled event and writes inside `guard`; a subscriber
/// sets the flag.
fn d61_workspace(dir: &Path, guard: &str) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}]}}"#
        ),
    );
    write(&dir.join("src/Log.al"), &table(50250, "Ws Log"));
    write(
        &dir.join("src/Mgr.al"),
        &format!(
            "codeunit 50251 \"Ws Mgr\"\n{{\n    procedure Go(var Log: Record \"Ws Log\")\n    var\n        IsHandled: Boolean;\n    begin\n        IsHandled := false;\n        OnBeforeGo(Log, IsHandled);\n        {guard}\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnBeforeGo(var Log: Record \"Ws Log\"; var IsHandled: Boolean)\n    begin\n    end;\n}}\n\ncodeunit 50252 \"Ws Handler\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Ws Mgr\", 'OnBeforeGo', '', false, false)]\n    local procedure H(var Log: Record \"Ws Log\"; var IsHandled: Boolean)\n    begin\n        IsHandled := true;\n    end;\n}}\n"
        ),
    );
}

fn d61_count(dir: &Path) -> usize {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let names = vec!["d61-ishandled-bypasses-critical-write".to_string()];
    project_r4_findings_cross_app(dir, &registered_detectors(), "x", &names).finding_count
}

/// S7.6 triage fix: d61 flags a write the flag can SKIP, never one that runs
/// because the subscriber set it. `if IsHandled then Log.Modify()` is the
/// "a result was produced" shape (CDO/DO `OnSelectReportLayout`, 5 false
/// positives once the Base Application subscriber was in view); `if not IsHandled
/// then` and `if IsHandled then exit else` are the bypass. A compound guard
/// (`ws-event-ishandled-nested-guard`) stays flagged.
///
/// Discrimination (2026-10-06): making `write_skipped_when_flag_set` always true
/// flags the first case (`left: 1`); restored, it passes.
#[test]
fn d61_does_not_flag_a_write_that_runs_when_handled() {
    for (guard, expected) in [
        ("if IsHandled then Log.Modify();", 0),
        ("if not IsHandled then Log.Modify();", 1),
        ("if IsHandled then exit else Log.Modify();", 1),
    ] {
        let dir = tempfile::tempdir().unwrap();
        d61_workspace(dir.path(), guard);
        assert_eq!(d61_count(dir.path()), expected, "{guard}");
    }
}

/// S8.2 demand: which dependency routines the cross-app model holds.
fn demand_workspace(dir: &Path) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Main.al"),
        "codeunit 50270 \"Ws Main\"\n{\n    procedure Go()\n    var\n        A: Codeunit \"Dep A\";\n    begin\n        A.Reached();\n    end;\n\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnThing', '', false, false)]\n    local procedure OnThing()\n    begin\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            (
                "src/A.al",
                "codeunit 50170 \"Dep A\"\n{\n    procedure Reached()\n    begin\n        Transitive();\n    end;\n\n    procedure Transitive()\n    begin\n    end;\n\n    procedure Unreached()\n    begin\n    end;\n}\n",
            ),
            (
                "src/Pub.al",
                "codeunit 50171 \"Dep Pub\"\n{\n    procedure Raise()\n    begin\n        Prepare();\n        OnThing();\n    end;\n\n    procedure Prepare()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnThing()\n    begin\n    end;\n}\n",
            ),
        ],
        "",
    );
}

/// S8.2: forward from the workspace (`Reached` and what it calls, `Transitive`),
/// reverse from a dependency event the workspace subscribes to (the publisher
/// `OnThing`, its raiser `Raise`, and what the raiser calls, `Prepare`). A
/// dependency routine nothing reaches (`Unreached`) is not in the model; its object
/// is.
///
/// Discrimination (2026-10-06): dropping the reverse rule in `cross_app_demand`
/// loses `OnThing`, `Raise` and `Prepare`; seeding no forward walk from the
/// workspace loses `Reached` and `Transitive`. Each fails the test; restored, it
/// passes.
#[test]
fn the_cross_app_model_holds_the_demanded_dependency_routines() {
    use al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program;
    let dir = tempfile::tempdir().unwrap();
    demand_workspace(dir.path());
    let x = assemble_and_resolve_cross_app_program(&read(dir.path()), false, BASE).expect("model");
    let ws = &x.resolved.workspace;
    let mut dep: Vec<&str> = ws
        .routines
        .iter()
        .filter(|r| r.app_guid == DEP_GUID)
        .map(|r| r.name.as_str())
        .collect();
    dep.sort_unstable();
    assert_eq!(
        dep,
        vec!["OnThing", "Prepare", "Raise", "Reached", "Transitive"]
    );
    assert!(
        ws.objects.iter().any(|o| o.name == "Dep A"),
        "objects stay whole"
    );
}

/// Two workspace subscribers of a workspace event each call dependency `A.Run`,
/// which calls `B.Write`, which writes `Dep Log`: the write is two dependency hops
/// away, behind a dependency-internal edge.
fn transitive_dep_write_workspace(dir: &Path) {
    transitive_dep_write_workspace_with(
        dir,
        "codeunit 50181 \"Dep A\"\n{\n    procedure Run2()\n    var\n        B: Codeunit \"Dep B\";\n    begin\n        B.Write();\n    end;\n}\n",
        "codeunit 50182 \"Dep B\"\n{\n    procedure Write()\n    var\n        Log: Record \"Dep Log\";\n    begin\n        Log.Insert();\n    end;\n}\n",
    );
}

/// How many overlaps d44 reports on `dir`, whose events each have two workspace subscribers: one
/// finding at each (ENG-757), showing the calls to the table for both.
fn d44_overlaps(dir: &Path) -> usize {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let names = vec!["d44-event-multi-subscriber-overlap".to_string()];
    let p = project_r4_findings_cross_app(dir, &registered_detectors(), "x", &names);
    for s in p.findings.iter().flat_map(|f| &f.evidence_path) {
        assert!(!s.note.contains("not found"), "{:#?}", p.findings);
    }
    assert_eq!(p.finding_count % 2, 0, "{:#?}", p.findings);
    p.finding_count / 2
}

/// [`transitive_dep_write_workspace`] with the dependency's `Dep A` / `Dep B`
/// codeunit sources given.
fn transitive_dep_write_workspace_with(dir: &Path, dep_a: &str, dep_b: &str) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    let sub = |n: u32| {
        format!(
            "codeunit {n} \"Ws Sub {n}\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Ws Hub\", 'OnGo', '', false, false)]\n    local procedure Handle()\n    var\n        A: Codeunit \"Dep A\";\n    begin\n        A.Run2();\n    end;\n}}\n"
        )
    };
    write(&dir.join("src/Sub1.al"), &sub(50281));
    write(&dir.join("src/Sub2.al"), &sub(50282));
    write(
        &dir.join("src/Hub.al"),
        "codeunit 50280 \"Ws Hub\"\n{\n    procedure Go()\n    begin\n        OnGo();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnGo()\n    begin\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Log.al", &table(50180, "Dep Log")),
            ("src/A.al", dep_a),
            ("src/B.al", dep_b),
        ],
        "",
    );
}

/// S8.1: the one detector-context builder folds the dependency-internal edges (the
/// R3a-4 intra-app edges) into the cone in cross-app mode, so a write two
/// dependency hops away reaches the workspace subscribers and d44 pairs them.
///
/// Discrimination (2026-10-06): not extending `graph.typed_edges` with
/// `injected_typed_edges` in `build_detector_context_with` loses the finding
/// (`left: 0`); restored, it passes.
///
/// Discrimination (2026-10-19): since #160 Task 27 the context takes the base's
/// graph, so the extend lives only in `build_cross_app_base`. Not extending
/// `graph.typed_edges` there fails this test (`left: 0`); restored, it passes.
#[test]
fn a_dependency_internal_edge_reaches_the_cone() {
    let dir = tempfile::tempdir().unwrap();
    transitive_dep_write_workspace(dir.path());
    assert_eq!(d44_overlaps(dir.path()), 1);
}

/// A workspace subscriber of a dependency event writes `Ws Log`.
fn dep_publisher_workspace(dir: &Path) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(&dir.join("src/Log.al"), &table(50290, "Ws Log"));
    write(
        &dir.join("src/Sub.al"),
        "codeunit 50291 \"Ws Sub\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnThing', '', false, false)]\n    local procedure OnThing()\n    var\n        Log: Record \"Ws Log\";\n    begin\n        Log.Insert();\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Pub.al",
            "codeunit 50171 \"Dep Pub\"\n{\n    procedure Raise()\n    begin\n        OnThing();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnThing()\n    begin\n    end;\n}\n",
        )],
        "",
    );
}

/// S8.4 (owner decision): a DEPENDENCY publisher is a d45 root when a primary
/// routine is in its subscriber chain, and the finding anchors on that workspace
/// subscriber (the publisher's own location is dependency source).
///
/// Discrimination (2026-10-06): restoring the primary-publisher-only gate in
/// `detect_d45` loses the finding (`left: 0`); restored, it passes.
#[test]
fn d45_reports_a_dependency_publisher_the_workspace_subscribes_to() {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let dir = tempfile::tempdir().unwrap();
    dep_publisher_workspace(dir.path());
    let names = vec!["d45-event-transitive-table-exposure".to_string()];
    let p = project_r4_findings_cross_app(dir.path(), &registered_detectors(), "x", &names);
    assert_eq!(p.finding_count, 1, "{:#?}", p.findings);
    assert_eq!(
        p.findings[0].primary_location.source_unit_id,
        "ws:src/Sub.al"
    );
}

/// [`dep_publisher_workspace`] plus a second workspace codeunit `Ws Sub Two` whose
/// subscriber `sub` (to the same dependency event) also writes `Ws Log`.
fn dep_publisher_two_subs_workspace(dir: &Path, sub: &str) {
    dep_publisher_workspace(dir);
    write(
        &dir.join("src/Sub2.al"),
        &format!(
            "codeunit 50292 \"Ws Sub Two\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnThing', '', false, false)]\n    local procedure {sub}()\n    var\n        Log: Record \"Ws Log\";\n    begin\n        Log.Insert();\n    end;\n}}\n"
        ),
    );
}

/// The d45 findings of `alsem analyze --format json` (cross-app by default).
fn d45_json_findings(dir: &Path) -> Vec<serde_json::Value> {
    use al_sem::engine::gate::filter::Scope;
    use al_sem::engine::gate::run::{AnalyzeArgs, OutputFormat, run_analyze_with_exit};
    let d45 = "d45-event-transitive-table-exposure";
    let args = AnalyzeArgs {
        workspace: dir.to_string_lossy().to_string(),
        min_severity: None,
        detector: Some(d45.to_string()),
        preset: None,
        scope: Scope::Primary,
        limit: None,
        format: OutputFormat::Json,
        sarif_version_override: None,
        fail_on: None,
        require_dependencies: false,
        baseline: None,
        update_baseline: false,
        disable_inline_suppression: false,
        group_by: None,
        deterministic: true,
        single_app: false,
        focus: None,
        with_evidence: false,
    };
    let (out, ..) =
        run_analyze_with_exit(&args.read_inputs(), &args.read_request(), &args, "252-test")
            .unwrap_or_else(|e| panic!("run_analyze failed: {e}"));
    let json: serde_json::Value = serde_json::from_str(&out).expect("analyze JSON");
    json["payload"]["findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .filter(|f| f["detector"] == d45)
        .cloned()
        .collect()
}

/// #252 `d45_dep_anchor_switch`: a dependency publisher's d45 finding anchors on the
/// first primary subscriber by internal routine id. Renaming `Ws Sub Two`'s
/// subscriber from `OnThing` to `H6` moves that anchor from `Ws Sub Two` (50292) to
/// `Ws Sub` (50291) (probed over 20 names, 2026-10-24). The loose key uses the
/// publisher's object, so it does not follow the anchor.
#[test]
fn d45_dep_anchor_switch() {
    let run = |sub: &str| {
        let dir = tempfile::tempdir().unwrap();
        dep_publisher_two_subs_workspace(dir.path(), sub);
        let fs = d45_json_findings(dir.path());
        assert_eq!(fs.len(), 1, "{fs:#?}");
        fs.into_iter().next().unwrap()
    };
    let (a, b) = (run("OnThing"), run("H6"));
    assert_ne!(
        a["primaryLocation"]["objectId"], b["primaryLocation"]["objectId"],
        "precondition: the anchor moves to the other codeunit"
    );
    assert_eq!(a["affectedTables"], b["affectedTables"]);
    assert_eq!(a["looseFingerprint"], b["looseFingerprint"]);
}

/// One workspace: tables `Wide` (key + 3 fields), `Narrow` (key + 1 field) and the
/// platform `Field` (2000000041, declared so it RESOLVES, as the cross-app model
/// resolves it), and one codeunit whose `body` is the procedure under test.
fn d3_workspace(dir: &Path, body: &str) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}]}}"#
        ),
    );
    write(
        &dir.join("src/Tables.al"),
        "table 50300 Wide\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; A; Text[50]) { }\n        field(3; B; Text[50]) { }\n        field(4; C; Text[50]) { }\n    }\n    keys { key(PK; Code) { Clustered = true; } }\n}\n\ntable 50301 Narrow\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; A; Text[50]) { }\n    }\n    keys { key(PK; Code) { Clustered = true; } }\n}\n\ntable 2000000041 Field\n{\n    fields\n    {\n        field(1; TableNo; Integer) { }\n        field(2; \"No.\"; Integer) { }\n        field(3; FieldName; Text[30]) { }\n        field(4; Type; Integer) { }\n    }\n    keys { key(PK; TableNo, \"No.\") { Clustered = true; } }\n}\n",
    );
    write(
        &dir.join("src/Main.al"),
        &format!("codeunit 50302 \"D3 Probe\"\n{{\n{body}\n}}\n"),
    );
}

fn d3_count(dir: &Path) -> usize {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let names = vec!["d3-missing-setloadfields".to_string()];
    project_r4_findings_cross_app(dir, &registered_detectors(), "x", &names).finding_count
}

/// S8.5 triage fixes to d3 (61.5% false positives on the cross-app sample). Each
/// procedure is a shape that must NOT be reported; the last one must be:
/// - A: a virtual system table (`Field`) that RESOLVES — SetLoadFields saves
///   nothing on metadata; the exemption assumed it never resolves.
/// - B: every loadable field is read anyway — nothing to trim.
/// - C: `Rec.Count` without parentheses is a method, not a field.
/// - D: the record escapes to an event publisher, or into a RecordRef
///   (`GetTable`) — the consumer may read any field.
/// - real: `Wide.Get` then reading one of three fields.
///
/// Discrimination (2026-10-06), one break each, each fails the test: the gate
/// treating any resolved table as physical (A); removing the nothing-to-trim skip
/// (B); removing the table-field check (C); treating the publisher / platform
/// callee as an analysable callee (D). Restored, it passes.
#[test]
fn d3_skips_what_setloadfields_cannot_help() {
    let cases = [
        (
            "A",
            "    procedure P()\n    var\n        F: Record Field;\n    begin\n        F.Get(18, 1);\n        Message(F.FieldName);\n    end;",
            0,
        ),
        (
            "B",
            "    procedure P()\n    var\n        N: Record Narrow;\n    begin\n        N.Get('X');\n        Message(N.A);\n    end;",
            0,
        ),
        (
            "C",
            "    procedure P()\n    var\n        W: Record Wide;\n    begin\n        W.Get('X');\n        Message(Format(W.Count));\n    end;",
            0,
        ),
        (
            "D-publisher",
            "    procedure P()\n    var\n        W: Record Wide;\n    begin\n        W.Get('X');\n        Message(W.A);\n        OnAfterGet(W);\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnAfterGet(W: Record Wide)\n    begin\n    end;",
            0,
        ),
        (
            "D-recordref",
            "    procedure P()\n    var\n        W: Record Wide;\n        R: RecordRef;\n    begin\n        W.Get('X');\n        Message(W.A);\n        R.GetTable(W);\n    end;",
            0,
        ),
        (
            "real",
            "    procedure P()\n    var\n        W: Record Wide;\n    begin\n        W.Get('X');\n        Message(W.A);\n    end;",
            1,
        ),
    ];
    for (name, body, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        d3_workspace(dir.path(), body);
        assert_eq!(d3_count(dir.path()), expected, "case {name}");
    }
}

/// S8 engine gap 1 (triage D, d44 Group B): a dependency writes a record its
/// own caller made `temporary`. No physical row is written, so the two workspace
/// subscribers do not overlap. The Core shapes from the triage, each a case:
/// - `var-param`: the helper writes its `var` parameter;
/// - `forwarded`: the `var` parameter is forwarded once more before the write;
/// - `table-method`: a table procedure writes `Rec` (`Buf.ClearBuffer()`);
/// - `physical`: the control — a non-temporary local, so d44 reports;
/// - `event-raise`: the record goes through a PUBLIC event (no closed world) to
///   a subscriber that writes it; the event edge carries the subscriber's
///   parameter into the publisher's frame by name, and the raiser's temporary
///   argument decides (`event-raise-physical` is its control).
///
/// Discrimination for `event-raise` (2026-10-07): no `event-dispatch` arm in
/// `substitute_entry` fails it (`left: 1`); restored, it passes.
///
/// `var-param` and `forwarded` already held; `table-method` was the gap: a table
/// method's `Rec` was `Known(false)`. Discrimination (2026-10-06): seeding `Rec`
/// `Known(false)` again in `ir_record_variables`, or reading only the argument
/// bindings in `pd_temp_state_at_callsite` (ignoring the receiver), fails case
/// `table-method` (`left: 1`); restored, it passes.
#[test]
fn a_dependency_write_to_a_temporary_argument_is_not_physical() {
    let run2 = |decl: &str, call: &str| {
        format!(
            "codeunit 50181 \"Dep A\"\n{{\n    procedure Run2()\n    var\n        B: Codeunit \"Dep B\";\n        Buf: Record {decl};\n    begin\n        {call};\n    end;\n}}\n"
        )
    };
    let b = "codeunit 50182 \"Dep B\"\n{\n    procedure Write(var Log: Record \"Dep Log\")\n    begin\n        Log.Insert();\n    end;\n\n    procedure Mid(var Log: Record \"Dep Log\")\n    begin\n        Write(Log);\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnFill(var Log: Record \"Dep Log\")\n    begin\n    end;\n}\n\ncodeunit 50184 \"Dep Sub\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep B\", 'OnFill', '', false, false)]\n    local procedure Fill(var Log: Record \"Dep Log\")\n    begin\n        Log.Insert();\n    end;\n}\n\ntable 50183 \"Dep Buf\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n    keys { key(PK; Code) { Clustered = true; } }\n\n    procedure ClearBuffer()\n    begin\n        DeleteAll();\n    end;\n}\n";
    let cases = [
        (
            "var-param",
            run2("\"Dep Log\" temporary", "B.Write(Buf)"),
            0,
        ),
        ("forwarded", run2("\"Dep Log\" temporary", "B.Mid(Buf)"), 0),
        (
            "table-method",
            run2("\"Dep Buf\" temporary", "Buf.ClearBuffer()"),
            0,
        ),
        ("physical", run2("\"Dep Log\"", "B.Mid(Buf)"), 1),
        (
            "event-raise",
            run2("\"Dep Log\" temporary", "B.OnFill(Buf)"),
            0,
        ),
        (
            "event-raise-physical",
            run2("\"Dep Log\"", "B.OnFill(Buf)"),
            1,
        ),
    ];
    for (name, a, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        transitive_dep_write_workspace_with(dir.path(), &a, b);
        assert_eq!(d44_overlaps(dir.path()), expected, "case {name}");
    }
}

/// S8 engine gap 2 (triage D, d44 Group C): a dependency writes only under
/// `if Overnight then`, and the dependency caller the workspace reaches passes
/// a literal `false`. The write cannot run on that path, so the two workspace
/// subscribers do not overlap. Each case is a `Dep A.Run2` body over the same
/// `Dep B`:
/// - `literal-false`: `B.SoakBeans(false)` -> `if Overnight then NoteSoak()`;
/// - `forwarded`: `B.Outer(false)` forwards its parameter to `SoakBeans`;
/// - `early-exit`: `if not Overnight then exit;` before the write;
/// - `literal-true`, `assigned` and `cleared` (the callee overwrites the
///   parameter) and `variable` (a local, not a literal): the controls, so d44
///   reports.
///
/// Discrimination (2026-10-07), each break fails the named case (`left: 1`) and
/// passes restored: a contradicting literal not dropping the fact
/// (`literal-false`); a forwarded parameter dropping its requirement
/// (`forwarded`); no early-exit guard (`early-exit`); the member's guarded call
/// edge adding no requirement in `fact_cone_for_scc` (`literal-false`); `Clear`
/// not counted as writing its argument in `guard_frames` (`cleared`).
#[test]
fn a_dependency_write_behind_a_false_literal_is_not_reached() {
    let run2 = |call: &str| {
        format!(
            "codeunit 50181 \"Dep A\"\n{{\n    procedure Run2()\n    var\n        B: Codeunit \"Dep B\";\n        Flag: Boolean;\n    begin\n        Flag := false;\n        {call};\n    end;\n}}\n"
        )
    };
    let b = "codeunit 50182 \"Dep B\"\n{\n    procedure SoakBeans(Overnight: Boolean)\n    begin\n        if Overnight then\n            NoteSoak();\n    end;\n\n    procedure Outer(Long: Boolean)\n    begin\n        SoakBeans(Long);\n    end;\n\n    procedure Guarded(Overnight: Boolean)\n    var\n        Log: Record \"Dep Log\";\n    begin\n        if not Overnight then\n            exit;\n        Log.Insert();\n    end;\n\n    procedure Assigned(Overnight: Boolean)\n    begin\n        Overnight := true;\n        if Overnight then\n            NoteSoak();\n    end;\n\n    procedure IsAny(): Boolean\n    var\n        Buf: Record \"Dep Log\" temporary;\n    begin\n        GetAll(false, Buf);\n        exit(not Buf.IsEmpty());\n    end;\n\n    procedure GetAll(LoadLogos: Boolean; var Buf: Record \"Dep Log\" temporary)\n    var\n        Src: Record \"Dep Log\";\n        I: Integer;\n        L: List of [Integer];\n    begin\n        foreach I in L do begin\n            if Src.FindSet() then\n                repeat\n                    Buf := Src;\n                    if LoadLogos then begin\n                        NoteSoak();\n                    end;\n                    if not Buf.Insert() then;\n                until Src.Next() = 0;\n        end;\n    end;\n\n    procedure Cleared(Overnight: Boolean)\n    begin\n        Clear(Overnight);\n        if not Overnight then\n            NoteSoak();\n    end;\n\n    local procedure NoteSoak()\n    var\n        Log: Record \"Dep Log\";\n    begin\n        Log.Insert();\n    end;\n}\n";
    let cases = [
        ("literal-false", "B.SoakBeans(false)", 0),
        ("forwarded", "B.Outer(false)", 0),
        ("early-exit", "B.Guarded(false)", 0),
        ("literal-true", "B.SoakBeans(true)", 1),
        ("assigned", "B.Assigned(false)", 1),
        ("cleared", "B.Cleared(true)", 1),
        ("nested-loop-guard", "B.IsAny()", 0),
        ("variable", "B.SoakBeans(Flag)", 1),
    ];
    for (name, call, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        transitive_dep_write_workspace_with(dir.path(), &run2(call), b);
        assert_eq!(d44_overlaps(dir.path()), expected, "case {name}");
    }
}

/// One workspace: three physical tables, a `D8 Probe` codeunit whose `Caller`
/// body is the case under test, `Committer` (commits; `own` decides whether it
/// first writes all three tables), `W3` (writes all three), and `W3 CU`, whose
/// `OnRun` writes all three.
fn d8_workspace(dir: &Path, caller: &str, own: bool) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50499}}]}}"#
        ),
    );
    let tables: String = (1..=3)
        .map(|i| table(50400 + i, &format!("T{i}")))
        .collect::<Vec<_>>()
        .join("\n");
    write(&dir.join("src/Tables.al"), &tables);
    let writes = "        A.Insert();\n        B.Insert();\n        C.Insert();\n";
    let vars = "    var\n        A: Record T1;\n        B: Record T2;\n        C: Record T3;\n";
    let own_writes = if own { writes } else { "" };
    write(
        &dir.join("src/Probe.al"),
        &format!(
            "codeunit 50410 \"D8 Probe\"\n{{\n    procedure Caller(X: Boolean)\n    var\n        CU: Codeunit \"W3 CU\";\n    begin\n{caller}\n    end;\n\n    procedure Committer()\n{vars}    begin\n{own_writes}        Commit();\n    end;\n\n    procedure CommitIf(DoIt: Boolean)\n    begin\n        if not DoIt then\n            exit;\n        Commit();\n    end;\n\n    procedure W3()\n{vars}    begin\n{writes}    end;\n}}\n\ncodeunit 50411 \"W3 CU\"\n{{\n    trigger OnRun()\n{vars}    begin\n{writes}    end;\n}}\n"
        ),
    );
}

/// S8 engine gap 3 (triage C, d8 100% false positives cross-app): a routine is a
/// transaction "manager" only by the physical tables it writes BEFORE its call
/// toward the Commit, not by its whole cone. Each case is `Caller`'s body:
/// - `commit-own-writes`: the Commit routine's own writes are not its caller's;
/// - `after-commit`: writes after the call that commits;
/// - `sibling-branch`: writes in the branch that does not commit;
/// - `checked-run`: a checked `Codeunit.Run` writes in its own transaction;
/// - `case-branch`: a `case` runs one branch, not the earlier ones too;
/// - `earlier-commit`: a `Commit()` before the call commits what came before;
/// - `exit-arm`: writes in an `if` arm that always exits never reach the call;
/// - `checked-var-run`: `if CU.Run()` on a codeunit variable is a checked run;
/// - `guarded-commit`: the Commit runs only when `DoIt`, and the caller passes
///   `false`, so the caller is not in its transaction at all;
/// - `before`, `loop` (an earlier iteration's writes) and `guarded-commit-true`:
///   d8 reports.
///
/// Discrimination (2026-10-07), each break fails the named cases and passes
/// restored, in `pending_writes.rs`: counting the call toward the Commit itself
/// (`commit-own-writes`); collecting the statements after the target
/// (`after-commit`, `sibling-branch`); collecting both branches of the `if`
/// (`sibling-branch`, and with it `commit-own-writes`, `after-commit`); no
/// checked-run skip (`checked-run`); no loop rule (`loop`). Then, also 2026-10-07:
/// no `case` arm in `walk_node` (`case-branch`); no `out.clear()` at an earlier
/// `Commit()` (`earlier-commit`); every `if` arm counted as reaching
/// (`exit-arm`); no codeunit-variable `Run` in `is_checked_run`
/// (`checked-var-run`); the span walk ignoring the caller's arguments
/// (`guarded-commit`).
#[test]
fn d8_counts_only_the_writes_pending_at_the_commit() {
    use al_sem::engine::l5::detectors::registered_detectors;
    use al_sem::engine::l5::finding::project_r4_findings_cross_app;
    let cases = [
        ("commit-own-writes", "        Committer();", true, 0),
        (
            "after-commit",
            "        Committer();\n        W3();",
            false,
            0,
        ),
        (
            "sibling-branch",
            "        if X then\n            W3()\n        else\n            Committer();",
            false,
            0,
        ),
        (
            "checked-run",
            "        if Codeunit.Run(Codeunit::\"W3 CU\") then;\n        Committer();",
            false,
            0,
        ),
        (
            "case-branch",
            "        case X of\n            true:\n                W3();\n            false:\n                Committer();\n        end;",
            false,
            0,
        ),
        (
            "earlier-commit",
            "        W3();\n        Commit();\n        Committer();",
            false,
            0,
        ),
        (
            "exit-arm",
            "        if X then begin\n            W3();\n            exit;\n        end;\n        Committer();",
            false,
            0,
        ),
        (
            "checked-var-run",
            "        if CU.Run() then;\n        Committer();",
            false,
            0,
        ),
        (
            "guarded-commit",
            "        W3();\n        CommitIf(false);",
            false,
            0,
        ),
        (
            "guarded-commit-true",
            "        W3();\n        CommitIf(true);",
            false,
            1,
        ),
        ("before", "        W3();\n        Committer();", false, 1),
        (
            "loop",
            "        while X do begin\n            Committer();\n            W3();\n        end;",
            false,
            1,
        ),
    ];
    let names = vec!["d8-commit-in-transaction".to_string()];
    let mut wrong: Vec<String> = Vec::new();
    for (name, caller, own, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        d8_workspace(dir.path(), caller, own);
        let p = project_r4_findings_cross_app(dir.path(), &registered_detectors(), "x", &names);
        if p.finding_count != expected {
            wrong.push(format!("{name}: {} (want {expected})", p.finding_count));
        }
    }
    assert!(wrong.is_empty(), "cases {wrong:?}");
}

const DEP2_GUID: &str = "dddd4444-0000-0000-0000-0000000000a7";

/// S8.6: the cone follows EVERY resolved call dependency code makes, not only
/// direct calls inside one dependency app. Each case is a `Dep A.Run2` whose write
/// reaches the two workspace subscribers only through such a call, so d44 pairs
/// them:
/// - `codeunit-run`: `Codeunit.Run(Codeunit::"Dep B")`, whose `OnRun` writes;
/// - `cross-dependency`: a call from `XDep` into a second app `XDep2`, which
///   writes its own table.
///
/// Discrimination (2026-10-07): injecting only the S7 admitted own-app edges
/// (direct, resolved method, interface `Maybe`, same app) fails both cases
/// (`left: 0`); injecting none also fails both; restored, both pass.
#[test]
fn the_cone_follows_every_dependency_call() {
    let dir = tempfile::tempdir().unwrap();
    transitive_dep_write_workspace_with(
        dir.path(),
        "codeunit 50181 \"Dep A\"\n{\n    procedure Run2()\n    begin\n        Codeunit.Run(Codeunit::\"Dep B\");\n    end;\n}\n",
        "codeunit 50182 \"Dep B\"\n{\n    trigger OnRun()\n    var\n        Log: Record \"Dep Log\";\n    begin\n        Log.Insert();\n    end;\n}\n",
    );
    let mut wrong: Vec<String> = Vec::new();
    let n = d44_overlaps(dir.path());
    if n != 1 {
        wrong.push(format!("codeunit-run: {n}"));
    }

    let dir = tempfile::tempdir().unwrap();
    transitive_dep_write_workspace_with(
        dir.path(),
        "codeunit 50181 \"Dep A\"\n{\n    procedure Run2()\n    var\n        W: Codeunit \"Dep2 W\";\n    begin\n        W.Write();\n    end;\n}\n",
        "codeunit 50182 \"Dep B\"\n{\n}\n",
    );
    // XDep now depends on XDep2, which writes its own table.
    let dep_symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.path().join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &dep_symbols,
        &[
            ("src/Log.al", &table(50180, "Dep Log")),
            (
                "src/A.al",
                "codeunit 50181 \"Dep A\"\n{\n    procedure Run2()\n    var\n        W: Codeunit \"Dep2 W\";\n    begin\n        W.Write();\n    end;\n}\n",
            ),
        ],
        &format!(
            r#"<Dependencies><Dependency Id="{DEP2_GUID}" Name="XDep2" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        ),
    );
    let dep2_symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP2_GUID}","Name":"XDep2","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.path().join(".alpackages/probe_XDep2_1.0.0.0.app"),
        DEP2_GUID,
        "XDep2",
        "1.0.0.0",
        &dep2_symbols,
        &[
            ("src/Log2.al", &table(50190, "Dep2 Log")),
            (
                "src/W.al",
                "codeunit 50191 \"Dep2 W\"\n{\n    procedure Write()\n    var\n        Log: Record \"Dep2 Log\";\n    begin\n        Log.Insert();\n    end;\n}\n",
            ),
        ],
        "",
    );
    let n = d44_overlaps(dir.path());
    if n != 1 {
        wrong.push(format!("cross-dependency: {n}"));
    }
    assert!(wrong.is_empty(), "cases {wrong:?}");
}

/// One workspace whose two subscribers write the `var Buf` of the dependency
/// event `Dep Feat.OnRequest`, raised by `Dep Feat.Collect` with `buf` (a
/// `Dep Log` declaration, `temporary` or not); `access` is the publisher's.
/// `sub_body` is each subscriber's body.
fn event_temp_workspace(dir: &Path, buf: &str, access: &str, sub_body: &str) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    let sub = |n: u32| {
        format!(
            "codeunit {n} \"Ws Sub {n}\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Feat\", 'OnRequest', '', false, false)]\n    local procedure Handle(var Buf: Record \"Dep Log\")\n    begin\n{sub_body}\n    end;\n\n    local procedure Helper(var B: Record \"Dep Log\")\n    begin\n        B.Insert();\n    end;\n}}\n"
        )
    };
    write(&dir.join("src/Sub1.al"), &sub(50281));
    write(&dir.join("src/Sub2.al"), &sub(50282));
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[
            ("src/Log.al", &table(50180, "Dep Log")),
            (
                "src/Feat.al",
                &format!(
                    "codeunit 50183 \"Dep Feat\"\n{{\n    procedure Collect()\n    var\n        Tmp: Record {buf};\n    begin\n        OnRequest(Tmp);\n    end;\n\n    [IntegrationEvent(false, false)]\n    {access}procedure OnRequest(var Buf: Record \"Dep Log\")\n    begin\n    end;\n}}\n"
                ),
            ),
        ],
        "",
    );
}

/// S8 (S8.6 triage cause 5): a `local` event raised only with a `temporary`
/// record makes each subscriber's same-named `var` parameter temporary
/// (`event_param_temp`), so two subscribers writing it do not overlap (d44):
/// - `local-temp`: the subscribers write `Buf` directly;
/// - `forwarded`: they pass it to a helper that writes it;
/// - `physical-raise` and `public-publisher` (anyone may raise it): d44 reports.
///
/// Discrimination (2026-10-07): not calling `prove_event_param_temps` fails
/// `local-temp` and `forwarded`; dropping the `local` access rule fails
/// `public-publisher`; restored, all pass.
#[test]
fn a_local_event_raised_with_temporary_records_has_temporary_subscribers() {
    let cases = [
        (
            "local-temp",
            "\"Dep Log\" temporary",
            "local ",
            "        Buf.Insert();",
            0,
        ),
        (
            "forwarded",
            "\"Dep Log\" temporary",
            "local ",
            "        Helper(Buf);",
            0,
        ),
        (
            "physical-raise",
            "\"Dep Log\"",
            "local ",
            "        Buf.Insert();",
            1,
        ),
        (
            "public-publisher",
            "\"Dep Log\" temporary",
            "",
            "        Buf.Insert();",
            1,
        ),
    ];
    let mut wrong: Vec<String> = Vec::new();
    for (name, buf, access, body, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        event_temp_workspace(dir.path(), buf, access, body);
        let n = d44_overlaps(dir.path());
        if n != expected {
            wrong.push(format!("{name}: {n} (want {expected})"));
        }
    }
    assert!(wrong.is_empty(), "cases {wrong:?}");
}

/// S9.0d: a run of a DEPENDENCY page whose source declares no trigger a run
/// reaches (`resolver::run_triggers`) reaches no routine (the resolver invents
/// no Opaque trigger), and the model still names the page it runs: `PageRun`
/// for `Page.Run(..)` and a method call for `PageVar.RunModal()`, each with the
/// page as its external type. Its source is loaded, so the run is known to run
/// no AL code: `Builtin`, no unknown (it was `ExternalTarget`/`Opaque`, which
/// `prove` blocked on). Without the run target the adapter would turn both
/// into the workspace shape (`PageRun`).
#[test]
fn a_run_of_a_dependency_page_without_entry_trigger_names_the_page() {
    use al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program;
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.path().join("src/Main.al"),
        "codeunit 50201 \"Ws Main\"\n{\n    procedure Go()\n    var\n        P: Page \"Dep Page\";\n    begin\n        Page.Run(Page::\"Dep Page\");\n        P.RunModal();\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","Pages":[{{"Id":50110,"Name":"Dep Page"}}],"AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.path().join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/DepPage.al",
            "page 50110 \"Dep Page\"\n{\n    PageType = ConfirmationDialog;\n}\n",
        )],
        "",
    );
    let m = assemble_and_resolve_cross_app_program(&read(dir.path()), false, BASE)
        .expect("model")
        .resolved;
    let calls = m.calls.clone();
    let mut got: Vec<String> = calls
        .kept_edges()
        .iter()
        .filter(|e| routine_label(&m, &e.from) == "50201.Go")
        .map(|e| {
            format!(
                "{:?} {:?} to={} ext={:?}",
                e.dispatch_kind,
                e.resolution,
                matches!(e.target, CallTarget::One(_)),
                e.external_type_ref
                    .as_ref()
                    .map(|t| (t.kind.as_str(), t.name.as_str()))
            )
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            r#"Method Builtin to=false ext=Some(("Page", "Dep Page"))"#.to_string(),
            r#"PageRun Builtin to=false ext=Some(("Page", "Dep Page"))"#.to_string(),
        ]
    );
}

/// #103: a source-bearing dependency whose subscriber `H` is declared in two
/// `#if` arms with one signature, subscribing `OnA` in one and `OnB` in the
/// other. The workspace raises both events through the dependency's `RaiseA`
/// and `RaiseB`.
fn if_dup_dependency_workspace(dir: &Path) {
    if_dup_dependency_workspace_with(dir, false);
}

/// [`if_dup_dependency_workspace`], or (`alike`) with BOTH arms subscribing
/// `OnA` and `OnB`: declarations that subscribe alike keep one routine id
/// (engine limits B2, wave 2 final review: declarations that subscribe
/// differently are split into one routine each).
fn if_dup_dependency_workspace_with(dir: &Path, alike: bool) {
    let (first, second) = if alike {
        (
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnA', '', false, false)]\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnB', '', false, false)]\n",
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnA', '', false, false)]\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnB', '', false, false)]\n",
        )
    } else {
        (
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnA', '', false, false)]\n",
            "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Pub\", 'OnB', '', false, false)]\n",
        )
    };
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Go.al"),
        "codeunit 50201 \"Ws Go\"\n{\n    procedure Go()\n    var\n        P: Codeunit \"Dep Pub\";\n    begin\n        P.RaiseA();\n        P.RaiseB();\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Pub.al",
            format!(
                r#"codeunit 50171 "Dep Pub"
{{
    procedure RaiseA()
    begin
        OnA();
    end;

    procedure RaiseB()
    begin
        OnB();
    end;

    [IntegrationEvent(false, false)]
    procedure OnA()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnB()
    begin
    end;

#if XSYM
{first}    local procedure H()
    begin
        Commit();
    end;
#else
{second}    local procedure H()
    begin
        Commit();
    end;
#endif
}}
"#
            )
            .as_str(),
        )],
        "",
    );
}

/// A8 (#103): the dependency's `#if`-duplicated subscriber gets each of its
/// edges exactly once. Its first row does not map to a program node (a
/// dependency's declaration surface keeps the LAST same-id declaration's span),
/// so the edges come from the second row: a row only counts as processed once it
/// maps. The unmapped first row loses nothing, so it is not counted in
/// `unmapped_subscribers` (CR5): that counter is for lost subscriptions.
///
/// Asserted precondition, restated by #160 step 11b (spec §5.5, 11B-7): the event
/// graph reads each row's true node (`row_nodes.node_of`), and both H rows map
/// to ONE node, both `Some`. Break 8 ("mark an id processed before it maps") is
/// vacuous on this case once both rows map, so the second case
/// ([`a_dependencys_subscriber_with_an_unmapped_first_row_gets_each_edge_once`])
/// keeps discriminating it with a hand-stated `None`.
#[test]
fn a_dependencys_if_duplicated_subscriber_gets_each_edge_once() {
    use al_sem::program::model::program_calls::{
        assemble_and_resolve_cross_app_program, cross_app_rows_before_attach,
    };
    let dir = tempfile::tempdir().unwrap();
    if_dup_dependency_workspace(dir.path());
    let rows = cross_app_rows_before_attach(&read(dir.path())).expect("rows");
    let h: Vec<usize> = rows
        .workspace
        .routines
        .iter()
        .enumerate()
        .filter(|(_, r)| r.name == "H" && r.kind == "event-subscriber")
        .map(|(ri, _)| ri)
        .collect();
    assert_eq!(h.len(), 2, "precondition: two rows for H");
    let node = |ri: usize| rows.row_nodes.node_of[ri].clone();
    // Engine limits B2: arms that subscribe differently are one node each
    // (`split_decls`).
    assert!(
        node(h[0]).is_some() && node(h[1]).is_some() && node(h[0]) != node(h[1]),
        "precondition: each H row maps to its own node"
    );
    let m = assemble_and_resolve_cross_app_program(&read(dir.path()), false, BASE)
        .expect("model")
        .resolved;
    let h_rows = m
        .workspace
        .routines
        .iter()
        .filter(|r| r.name == "H" && r.kind == "event-subscriber")
        .count();
    assert_eq!(h_rows, 2, "precondition: two model rows for H");
    assert_eq!(
        m.events.census.unmapped_subscribers, 0,
        "the unmapped H row's id is covered by its mapped row: {:?}",
        m.events.census
    );
    let mut edges: Vec<(String, String, String)> = m
        .events
        .graph
        .edges
        .iter()
        .map(|e| {
            (
                e.event_id.rsplit('/').next().unwrap().to_string(),
                routine_label(&m, &e.subscriber_routine_id),
                e.resolution.clone(),
            )
        })
        .collect();
    edges.sort();
    let resolved = |event: &str| {
        (
            event.to_string(),
            "50171.H".to_string(),
            "resolved".to_string(),
        )
    };
    assert_eq!(edges, [resolved("ona"), resolved("onb")]);
}

/// A8's second case (#160 step 11b, spec §5.5, D7, 11B-7): the event graph's
/// `None` arm is a fail-closed guard. Hand-stated: H's FIRST row is given no
/// node (`node_of = None`, the shape of a dependency row of an app the graph
/// does not know) before the production `program_event_graph` runs
/// (`cross_app_event_graph_after`). H still gets each of its edges exactly
/// once, from its second row. Break 8 (mark an id processed before its row
/// maps) loses both edges. Both arms subscribe `OnA` and `OnB` here, so they
/// keep one routine id (engine limits B2, wave 2 final review: arms that
/// subscribe differently are split into one routine each, and no longer share
/// the id this guard is about).
#[test]
fn a_dependencys_subscriber_with_an_unmapped_first_row_gets_each_edge_once() {
    use al_sem::program::model::program_calls::cross_app_event_graph_after;
    let dir = tempfile::tempdir().unwrap();
    if_dup_dependency_workspace_with(dir.path(), true);
    let mut h_ids: Vec<String> = Vec::new();
    let graph = cross_app_event_graph_after(&read(dir.path()), |rows| {
        let h: Vec<usize> = rows
            .workspace
            .routines
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == "H" && r.kind == "event-subscriber")
            .map(|(ri, _)| ri)
            .collect();
        assert_eq!(h.len(), 2, "precondition: two rows for H");
        assert!(
            rows.row_nodes.node_of[h[0]].is_some() && rows.row_nodes.node_of[h[1]].is_some(),
            "precondition: both H rows had a node"
        );
        rows.row_nodes.node_of[h[0]] = None;
        h_ids = h
            .iter()
            .map(|&ri| rows.workspace.routines[ri].id.clone())
            .collect();
    })
    .expect("event graph");
    assert_eq!(h_ids[0], h_ids[1], "precondition: H's rows share one id");
    let mut edges: Vec<(String, String)> = graph
        .edges
        .iter()
        .filter(|e| e.subscriber_routine_id == h_ids[0])
        .map(|e| {
            (
                e.event_id.rsplit('/').next().unwrap().to_string(),
                e.resolution.clone(),
            )
        })
        .collect();
    edges.sort();
    assert_eq!(
        edges,
        [
            ("ona".to_string(), "resolved".to_string()),
            ("onb".to_string(), "resolved".to_string())
        ],
        "H gets each edge once, from its mapped second row"
    );
}

/// T8a (#160 §5.10): J5's two shapes in a source-bearing dependency, as event
/// subscribers. `Ha` is T7a's shape (two `#if` arms at two lines, one node);
/// `Hb` is T7b's (a split header whose arms differ in a parameter type: two
/// nodes, two rows at one anchor). Changed by 11b T5 (spec §5.5, R1-07): `Hb`'s
/// arms subscribe to DIFFERENT events (`OnA(X: Integer)` in the first arm, the
/// new `OnB(X: Text)` in the second), so a row mapped to the other arm's node
/// emits the other arm's event.
fn j5_shapes_dependency_workspace(dir: &Path) {
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Go.al"),
        "codeunit 50201 \"Ws Go\"\n{\n    procedure Go()\n    var\n        P: Codeunit \"Dep Pub\";\n    begin\n        P.RaiseA();\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Pub.al",
            r#"codeunit 50171 "Dep Pub"
{
    procedure RaiseA()
    begin
        OnA(1);
        OnB('x');
        P();
    end;

    [IntegrationEvent(false, false)]
    procedure OnA(X: Integer)
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnB(X: Text)
    begin
    end;

#if XSYM
    local procedure P()
    begin
        Commit();
    end;
#else
    local procedure P()
    begin
        Commit();
    end;
#endif

#if XSYM
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Pub", 'OnA', '', false, false)]
    local procedure Ha()
    begin
        Commit();
    end;
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Pub", 'OnA', '', false, false)]
    local procedure Ha()
    begin
        Commit();
    end;
#endif

#if XSYM
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Pub", 'OnA', '', false, false)]
    local procedure Hb(X: Integer)
#else
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Dep Pub", 'OnB', '', false, false)]
    local procedure Hb(X: Text)
#endif
    begin
        Commit();
    end;
}
"#,
        )],
        "",
    );
}

/// 11b T5 (#160 11b spec §4.2, §5.5, R1-07; replaces 11a's
/// `j5_node_keeps_the_dependency_span_map_answers`): the event graph reads each
/// subscriber row's true node (`row_nodes.node_of`). `Hb`'s two rows are two
/// nodes whose subscriptions differ (`OnA` / `OnB`): each row emits its OWN
/// node's event. `Ha`'s first arm, which J5 left unmapped, now maps, and `Ha`'s
/// one id still gets its edge once. The event graph's edges per subscriber are
/// hand-stated. Break: map a row to the first node at its span (J5's rule) ->
/// `Hb`'s second row emits `OnA`.
#[test]
fn event_graph_reads_node_of() {
    use al_sem::program::model::program_calls::{
        assemble_and_resolve_cross_app_program, cross_app_rows_before_attach,
    };
    let dir = tempfile::tempdir().unwrap();
    j5_shapes_dependency_workspace(dir.path());
    let rows = cross_app_rows_before_attach(&read(dir.path())).expect("rows");
    let named = |name: &str| -> Vec<usize> {
        rows.workspace
            .routines
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == name && r.kind == "event-subscriber")
            .map(|(ri, _)| ri)
            .collect()
    };
    let (ha, hb) = (named("Ha"), named("Hb"));
    assert_eq!((ha.len(), hb.len()), (2, 2), "precondition: two rows each");
    let anchor = |ri: usize| {
        let a = &rows.workspace.routines[ri].source_anchor;
        (a.start_line, a.start_column)
    };
    assert_ne!(
        anchor(ha[0]),
        anchor(ha[1]),
        "precondition: Ha has two anchors"
    );
    assert_eq!(
        anchor(hb[0]),
        anchor(hb[1]),
        "precondition: Hb has one anchor"
    );
    let ctx = build_context(dir.path()).expect("context");
    let graph = ctx.graph();
    let nodes = |name_lc: &str| -> Vec<al_sem::program::node::RoutineNodeId> {
        let mut out = Vec::new();
        for n in &graph.routines {
            if graph.apps.resolve(n.id.object.app).guid == DEP_GUID
                && &*n.id.name_lc == name_lc
                && !out.contains(&n.id)
            {
                out.push(n.id.clone());
            }
        }
        out
    };
    let (ha_nodes, hb_nodes) = (nodes("ha"), nodes("hb"));
    assert_eq!(ha_nodes.len(), 1, "precondition: Ha is one node");
    assert_eq!(hb_nodes.len(), 2, "precondition: Hb is two nodes");

    let node = |ri: usize| rows.row_nodes.node_of[ri].clone();
    assert!(
        node(ha[0]).is_some() && node(ha[0]) == node(ha[1]),
        "precondition: Ha's rows are its one node: {:?}",
        (node(ha[0]), node(ha[1]), &ha_nodes)
    );
    assert!(
        hb.iter()
            .all(|&ri| node(ri).is_some_and(|n| hb_nodes.contains(&n)))
            && node(hb[0]) != node(hb[1]),
        "precondition: Hb's rows are its two nodes"
    );
    let subscribes = |ri: usize| -> Vec<String> {
        // The node's own subscription(s), read from the program's subscriber
        // index (the event graph's source), by event name.
        let n = node(ri).unwrap();
        al_sem::program::resolve::index::SubscriberIndex::build(graph)
            .subscriptions()
            .iter()
            .filter(|s| s.subscriber == n)
            .map(|s| s.event_name_lc.clone())
            .collect()
    };
    assert_eq!(
        (subscribes(hb[0]), subscribes(hb[1])),
        (vec!["ona".to_string()], vec!["onb".to_string()]),
        "precondition: Hb's two nodes subscribe to different events"
    );

    let m = assemble_and_resolve_cross_app_program(&read(dir.path()), false, BASE)
        .expect("model")
        .resolved;
    let mut edges: Vec<(String, String, String)> = m
        .events
        .graph
        .edges
        .iter()
        .map(|e| {
            (
                e.event_id.rsplit('/').next().unwrap().to_string(),
                e.subscriber_routine_id.clone(),
                e.resolution.clone(),
            )
        })
        .collect();
    edges.sort();
    // One edge for Ha's one id; one per Hb row, each its own id and its own
    // node's event.
    let id = |ri: usize| rows.workspace.routines[ri].id.clone();
    let edge = |ev: &str, ri: usize| (ev.to_string(), id(ri), "resolved".to_string());
    assert_eq!(id(ha[0]), id(ha[1]), "precondition: Ha's rows share one id");
    assert_ne!(id(hb[0]), id(hb[1]), "precondition: Hb's rows are two ids");
    let mut want = vec![edge("ona", ha[0]), edge("ona", hb[0]), edge("onb", hb[1])];
    want.sort();
    assert_eq!(
        edges, want,
        "each subscriber row emits its own node's events"
    );
    assert_eq!(
        m.events.census.unmapped_subscribers, 0,
        "every subscriber row maps: {:?}",
        m.events.census
    );
}

/// 11b T1g (#160 11b spec §5.3, class P `scope_frames_by_routine` +
/// `collect_dep_order_index`): a source-bearing dependency whose `Work` is
/// declared in two arms that differ in their ops. Arm A (the first row) does
/// its two record ops inside `if Flag then begin ... end` (a nested frame);
/// arm B (the last row) does one record op at the top level. Today a row's ops
/// are paired with ANOTHER row's frames (frames last-wins per id, ops from the
/// first collected entry), so arm A's ops name a frame the entry does not hold.
/// At B each `{id}/opN` and its scope frame come from that op's last owning
/// row: `op0` is arm B's (its top-level frame), `op1` arm A's (the only owner),
/// and every op's frame is in the entry. Break: today's pairing (frames LAST,
/// ops FIRST). Stage B.
///
/// Engine limits B2 (per-arm ids): production numbers arm B's op after arm
/// A's, so the arms no longer share `op0`. The shared ids this test is about are
/// stated BY ASSIGNMENT on the model's rows
/// (`workspace::share_collided_site_ids`) before the artifacts are built; `Work`
/// has no call site, so no call edge carries an id the assignment changes.
#[test]
fn dep_order_index_pairs_frames_and_ops_of_one_row() {
    use al_sem::engine::deps::dep_artifact_l4::{
        ConsumerModel, collect_dep_order_index, dep_artifacts_from_model,
    };
    use al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Go.al"),
        "codeunit 50201 \"Ws Go\"\n{\n    procedure Go()\n    var\n        D: Codeunit \"Dep Ord\";\n    begin\n        D.Work(true);\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Ord.al",
            r#"table 50172 "Dep T"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50172 "Dep Ord"
{
#if XSYM
    procedure Work(Flag: Boolean)
    var
        T: Record "Dep T";
    begin
        if Flag then begin
            T.Insert();
            T.Modify();
        end;
    end;
#else
    procedure Work(Flag: Boolean)
    var
        T: Record "Dep T";
    begin
        T.Insert();
    end;
#endif
}
"#,
        )],
        "",
    );
    let mut x = assemble_and_resolve_cross_app_program(&read(dir), false, BASE).expect("model");
    let rows: Vec<usize> = x
        .resolved
        .workspace
        .routines
        .iter()
        .enumerate()
        .filter(|(_, r)| r.name == "Work")
        .map(|(ri, _)| ri)
        .collect();
    assert_eq!(rows.len(), 2, "precondition: Work is two rows");
    assert!(
        rows.iter()
            .all(|&ri| x.resolved.workspace.routines[ri].call_sites.is_empty()),
        "precondition: Work makes no call (no call edge holds its site ids)"
    );
    al_sem::program::model::workspace::share_collided_site_ids(&mut x.resolved.workspace.routines);
    let row = |ri: usize| &x.resolved.workspace.routines[ri];
    let id = row(rows[0]).id.clone();
    assert_eq!(row(rows[1]).id, id, "precondition: one id");
    assert_eq!(
        (
            row(rows[0]).record_operations.len(),
            row(rows[1]).record_operations.len()
        ),
        (2, 1),
        "precondition: arm A has two record ops, arm B (the last row) one"
    );
    assert_eq!(
        row(rows[0]).record_operations[0].id,
        row(rows[1]).record_operations[0].id,
        "precondition (by assignment): both arms own op0"
    );
    let arts = dep_artifacts_from_model(&x);
    let mut consumer = ConsumerModel::with_routine_ids(
        x.resolved
            .workspace
            .routines
            .iter()
            .map(|r| r.id.clone())
            .collect(),
    );
    collect_dep_order_index(&mut consumer, &arts);
    let entry = consumer
        .dep_routine_order_entries
        .get(&id)
        .unwrap_or_else(|| panic!("precondition: Work has an order entry: {consumer:?}"));
    let frames: Vec<i64> = entry.scope_frames.iter().map(|f| f.frame_id).collect();
    let ops: Vec<(String, i64)> = entry
        .operation_orders
        .iter()
        .map(|o| (o.operation_id.clone(), o.frame_id))
        .collect();
    for suffix in ["op0", "op1"] {
        assert!(
            ops.iter().any(|(op, _)| op == &format!("{id}/{suffix}")),
            "{suffix} is in the entry (the union of the rows' keys): {ops:?}"
        );
    }
    for (op, frame) in &ops {
        assert!(
            frames.contains(frame),
            "{op}'s frame {frame} is one of the entry's frames {frames:?}: frames and ops of one row"
        );
    }
    let root = entry
        .scope_frames
        .iter()
        .find(|f| f.parent_frame_id < 0 || f.kind == "root")
        .map(|f| f.frame_id);
    assert_eq!(
        ops.iter()
            .find(|(op, _)| op == &format!("{id}/op0"))
            .map(|(_, f)| *f),
        root,
        "op0 is arm B's (the last owning row): its top-level frame: {ops:?} {:?}",
        entry.scope_frames
    );
}

/// 11b R4 (#160 11b spec §4.6): a subscriber id whose rows are DIFFERENT nodes
/// emits the union of its distinct nodes' subscriptions. T5's `Hb` is two rows
/// and two nodes subscribing to `OnA` / `OnB`; its second row is given the
/// first row's id by assignment (the hand-stated precondition), before the
/// production `program_event_graph` runs. The one id gets both edges, each
/// once. Break: only the first row of an id with a node emits (the old
/// `processed` rule) -> `OnB` is missing.
#[test]
fn a_subscriber_id_over_two_nodes_emits_both_nodes_subscriptions() {
    use al_sem::program::model::program_calls::cross_app_event_graph_after;
    let dir = tempfile::tempdir().unwrap();
    j5_shapes_dependency_workspace(dir.path());
    let mut id = String::new();
    let graph = cross_app_event_graph_after(&read(dir.path()), |rows| {
        let hb: Vec<usize> = rows
            .workspace
            .routines
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == "Hb" && r.kind == "event-subscriber")
            .map(|(ri, _)| ri)
            .collect();
        assert_eq!(hb.len(), 2, "precondition: two rows for Hb");
        let node = |ri: usize| rows.row_nodes.node_of[ri].clone();
        assert!(
            node(hb[0]).is_some() && node(hb[1]).is_some() && node(hb[0]) != node(hb[1]),
            "precondition: Hb's rows are two nodes"
        );
        id = rows.workspace.routines[hb[0]].id.clone();
        let stable = rows.workspace.routines[hb[0]].stable_routine_id.clone();
        rows.workspace.routines[hb[1]].id = id.clone();
        rows.workspace.routines[hb[1]].stable_routine_id = stable;
    })
    .expect("event graph");
    let mut edges: Vec<(String, String)> = graph
        .edges
        .iter()
        .filter(|e| e.subscriber_routine_id == id)
        .map(|e| {
            (
                e.event_id.rsplit('/').next().unwrap().to_string(),
                e.resolution.clone(),
            )
        })
        .collect();
    edges.sort();
    assert_eq!(
        edges,
        [
            ("ona".to_string(), "resolved".to_string()),
            ("onb".to_string(), "resolved".to_string())
        ],
        "the id emits both of its nodes' subscriptions, each once"
    );
}

/// 11b R4's union is order-free (#160 11b spec §4.6, final panel FP-08): the
/// same two-node `Hb` id as above, built once in row order and once with its
/// two rows (and their nodes) swapped by assignment. The whole event graph's
/// edge list is equal in both orders: the id's edges are sorted by full value
/// at the place of its first edge, not appended in row order. Break: append
/// the second node's edges in row order (no union pass) -> the two lists differ.
#[test]
fn a_two_node_subscriber_ids_edges_do_not_depend_on_row_order() {
    use al_sem::program::model::program_calls::cross_app_event_graph_after;
    let dir = tempfile::tempdir().unwrap();
    j5_shapes_dependency_workspace(dir.path());
    let run = |swap: bool| {
        let graph = cross_app_event_graph_after(&read(dir.path()), |rows| {
            let hb: Vec<usize> = rows
                .workspace
                .routines
                .iter()
                .enumerate()
                .filter(|(_, r)| r.name == "Hb" && r.kind == "event-subscriber")
                .map(|(ri, _)| ri)
                .collect();
            assert_eq!(hb.len(), 2, "precondition: two rows for Hb");
            let id = rows.workspace.routines[hb[0]].id.clone();
            let stable = rows.workspace.routines[hb[0]].stable_routine_id.clone();
            rows.workspace.routines[hb[1]].id = id;
            rows.workspace.routines[hb[1]].stable_routine_id = stable;
            if swap {
                rows.workspace.routines.swap(hb[0], hb[1]);
                rows.row_nodes.node_of.swap(hb[0], hb[1]);
            }
        })
        .expect("event graph");
        graph
            .edges
            .iter()
            .map(|e| format!("{e:?}"))
            .collect::<Vec<String>>()
    };
    let (straight, swapped) = (run(false), run(true));
    let to = |edges: &[String], ev: &str| {
        edges
            .iter()
            .filter(|e| e.contains(&format!("/{ev}\"")))
            .count()
    };
    assert!(
        to(&straight, "ona") > 0 && to(&straight, "onb") > 0,
        "precondition: the graph holds OnA and OnB edges: {straight:#?}"
    );
    assert_eq!(
        straight, swapped,
        "the edge list does not depend on the row order of a two-node id"
    );
}

/// 11b class P, `collect_dep_order_index`'s return summaries (#160 11b spec
/// §4.6, final panel FP-11): a source-bearing dependency whose `Work` is
/// declared in two arms with different return shapes. Arm A (the first row)
/// returns normally; arm B (the last row) always raises an error. The consumer
/// reads ONE return summary for the id, the LAST row's: every path errors.
/// Break: keep a summary per row (the consumer takes the first) -> arm A's.
#[test]
fn dep_return_summary_is_the_last_rows() {
    use al_sem::engine::deps::dep_artifact_l4::{
        ConsumerModel, TriBool, collect_dep_order_index, compute_dep_return_summary,
        dep_artifacts_from_model,
    };
    use al_sem::program::model::program_calls::assemble_and_resolve_cross_app_program;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(
        &dir.join("app.json"),
        &format!(
            r#"{{"id":"{WS_GUID}","name":"XWs","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{{"from":50200,"to":50299}}],"dependencies":[{{"id":"{DEP_GUID}","name":"XDep","publisher":"probe","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &dir.join("src/Go.al"),
        "codeunit 50201 \"Ws Go\"\n{\n    procedure Go()\n    var\n        D: Codeunit \"Dep Ret\";\n    begin\n        D.Work(true);\n    end;\n}\n",
    );
    let symbols = format!(
        r#"{{"RuntimeVersion":"13.0","AppId":"{DEP_GUID}","Name":"XDep","Publisher":"probe","Version":"1.0.0.0"}}"#
    );
    write_source_app(
        &dir.join(".alpackages/probe_XDep_1.0.0.0.app"),
        DEP_GUID,
        "XDep",
        "1.0.0.0",
        &symbols,
        &[(
            "src/Ret.al",
            r#"table 50173 "Dep R"
{
    fields { field(1; "No."; Code[20]) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50173 "Dep Ret"
{
#if XSYM
    procedure Work(Flag: Boolean)
    var
        T: Record "Dep R";
    begin
        T.Insert();
    end;
#else
    procedure Work(Flag: Boolean)
    var
        T: Record "Dep R";
    begin
        T.Modify();
        Error('boom');
    end;
#endif
}
"#,
        )],
        "",
    );
    let x = assemble_and_resolve_cross_app_program(&read(dir), false, BASE).expect("model");
    let rows: Vec<usize> = x
        .resolved
        .workspace
        .routines
        .iter()
        .enumerate()
        .filter(|(_, r)| r.name == "Work")
        .map(|(ri, _)| ri)
        .collect();
    assert_eq!(rows.len(), 2, "precondition: Work is two rows");
    let row = |ri: usize| &x.resolved.workspace.routines[ri];
    let id = row(rows[0]).id.clone();
    assert_eq!(row(rows[1]).id, id, "precondition: one id");
    assert!(
        row(rows[0]).source_anchor.start_line < row(rows[1]).source_anchor.start_line,
        "precondition: arm A is the first row"
    );
    assert_eq!(
        (
            compute_dep_return_summary(row(rows[0])).all_paths_error,
            compute_dep_return_summary(row(rows[1])).all_paths_error
        ),
        (TriBool::False, TriBool::True),
        "precondition: arm A returns normally, arm B always errors"
    );
    let arts = dep_artifacts_from_model(&x);
    let mut consumer = ConsumerModel::with_routine_ids(
        x.resolved
            .workspace
            .routines
            .iter()
            .map(|r| r.id.clone())
            .collect(),
    );
    collect_dep_order_index(&mut consumer, &arts);
    let per_row: Vec<TriBool> = arts
        .iter()
        .filter_map(|a| a.abi.dep_order_index.as_ref())
        .flat_map(|idx| &idx.return_summaries)
        .filter(|rs| rs.routine_id == id)
        .map(|rs| rs.all_paths_error)
        .collect();
    assert_eq!(
        per_row,
        [TriBool::True],
        "the artifact holds ONE return summary for the id, the LAST row's"
    );
    assert_eq!(
        consumer
            .dep_return_summaries
            .get(&id)
            .map(|rs| rs.all_paths_error),
        Some(TriBool::True),
        "the consumer reads the LAST row's return summary (arm B always errors)"
    );
}
