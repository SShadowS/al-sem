//! Tests of `program::model::program_calls`'s adapter. Until engine-switch S9.6
//! many of them also compared the adapter with L3's own `resolve_calls`; L3 is
//! deleted, and the expected edges are stated directly.

use super::*;
use crate::engine::deps::app_package_zip::test_apps;
use crate::engine::l4::combined_graph::TriggerFires;

const DEP_GUID: &str = "dddddddd-b3b3-0000-0000-000000000003";

/// The adapter's output over one workspace.
struct Adapted {
    calls: ResolvedCalls,
    census: SiteCensus,
    ws: ModelEntities,
}

impl Adapted {
    fn routine(&self, name: &str) -> &ModelRoutine {
        let mut it = self.ws.routines.iter().filter(|r| r.name == name);
        let r = it.next().unwrap_or_else(|| panic!("no routine {name}"));
        assert!(it.next().is_none(), "routine name {name} not unique");
        r
    }
    /// The routines named `name` in the object named `object_name`.
    fn routines_in(&self, object_name: &str, name: &str) -> Vec<&ModelRoutine> {
        let ids: Vec<&str> = self
            .ws
            .objects
            .iter()
            .filter(|o| o.name == object_name)
            .map(|o| o.id.as_str())
            .collect();
        self.ws
            .routines
            .iter()
            .filter(|r| r.name == name && ids.contains(&r.object_id.as_str()))
            .collect()
    }
    fn site(&self, caller: &str, callee_text: &str) -> &PCallSite {
        self.routine(caller)
            .call_sites
            .iter()
            .find(|cs| cs.callee_text == callee_text)
            .unwrap_or_else(|| panic!("no site {callee_text} in {caller}"))
    }
    /// The edges at `callsite_id`, each checked to name its emitting row
    /// (`from_ix`'s row has id `from`, #160 11b §4.3) and then normalized to
    /// `RoutineIx(0)`, the value the expected-edge helpers state.
    fn edges(&self, callsite_id: &str) -> Vec<CallEdge> {
        let mut out = at(&self.calls, callsite_id);
        for e in &mut out {
            assert_eq!(
                self.ws.routines[e.from_ix.get()].id,
                e.from,
                "from_ix names the emitting row: {e:?}"
            );
            e.from_ix = RoutineIx(0);
        }
        out
    }
    fn bindings(&self, callsite_id: &str) -> Vec<UpgradedBinding> {
        self.calls.upgraded_bindings[callsite_id].clone()
    }
}

fn at(calls: &ResolvedCalls, callsite_id: &str) -> Vec<CallEdge> {
    calls
        .kept_edges()
        .iter()
        .filter(|e| e.callsite_id == callsite_id)
        .cloned()
        .collect()
}

fn b(i: u32, is_var: bool, res: &str) -> UpgradedBinding {
    UpgradedBinding {
        parameter_index: i,
        callee_parameter_is_var: is_var,
        binding_resolution: res.to_string(),
    }
}

/// An expected edge: `CallEdge::base` with the given fields.
fn edge(
    from: &ModelRoutine,
    cs: &PCallSite,
    to: Option<&ModelRoutine>,
    kind: DispatchKind,
    res: Resolution,
) -> CallEdge {
    let mut e = CallEdge::base(RoutineIx(0), &from.id, &cs.id, &cs.operation_id);
    to.into_iter().for_each(|t| e.set_one(&t.id));
    e.dispatch_kind = kind;
    e.resolution = res;
    e
}

/// Write `files` under a fresh workspace (with a dependency app built from
/// `dep_symbols` when given), build the program context and the model rows,
/// apply `mutate` to the rows, then run the adapter.
fn adapt_with(
    files: &[(&str, &str)],
    dep_symbols: Option<&str>,
    mutate: impl FnOnce(&mut ModelEntities),
) -> Adapted {
    adapt_full(
        files,
        dep_symbols.map(|s| (s, &[][..])),
        true,
        |_| {},
        mutate,
    )
}

/// [`adapt_with`], with the dependency app's embedded `.al` source
/// (a source dependency) next to its symbols, the stage-2 switch given,
/// and `mutate_graph` applied to the program context after resolution
/// (before the adapter).
fn adapt_full(
    files: &[(&str, &str)],
    dep: Option<(&str, &[(&str, &str)])>,
    upgrade_dependency_bindings: bool,
    mutate_graph: impl FnOnce(&mut ProgramContext),
    mutate: impl FnOnce(&mut ModelEntities),
) -> Adapted {
    adapt_rows(
        files,
        dep,
        upgrade_dependency_bindings,
        mutate_graph,
        |rows, _| mutate(&mut rows.workspace),
    )
}

/// [`adapt_with`] whose `mutate` reaches the whole rows, `RowNodes` included
/// (#160 §5.3: a test states a `RowNodes` precondition by assignment).
fn adapt_rows_with(
    files: &[(&str, &str)],
    dep_symbols: Option<&str>,
    mutate: impl FnOnce(&mut crate::program::model::workspace::ModelRows, &ProgramContext),
) -> Adapted {
    adapt_rows(
        files,
        dep_symbols.map(|s| (s, &[][..])),
        true,
        |_| {},
        mutate,
    )
}

/// [`adapt_full`] over the rows: the adapter reads them with their `RowNodes`
/// (`resolved_calls_from_rows`). `mutate` sees the built context (read-only).
fn adapt_rows(
    files: &[(&str, &str)],
    dep: Option<(&str, &[(&str, &str)])>,
    upgrade_dependency_bindings: bool,
    mutate_graph: impl FnOnce(&mut ProgramContext),
    mutate: impl FnOnce(&mut crate::program::model::workspace::ModelRows, &ProgramContext),
) -> Adapted {
    let dir = tempfile::tempdir().unwrap();
    write_workspace(dir.path(), files, dep);
    let (mut ctx, report, mut l3) = build_models(dir.path()).unwrap();
    mutate_graph(&mut ctx);
    mutate(&mut l3, &ctx);
    let (calls, census) = resolved_calls_from_rows(
        report.edge_view(),
        &ctx,
        &l3,
        upgrade_dependency_bindings,
        None,
    );
    Adapted {
        calls,
        census,
        ws: l3.workspace,
    }
}

/// Write `files` and an `app.json` under `root`, with the dependency app
/// (`DEP_GUID`, symbols plus embedded `.al` sources) in `.alpackages` when given.
pub(super) fn write_workspace(
    root: &std::path::Path,
    files: &[(&str, &str)],
    dep: Option<(&str, &[(&str, &str)])>,
) {
    let deps = if dep.is_some() {
        format!(
            r#","dependencies":[{{"id":"{DEP_GUID}","name":"B3 Dep","publisher":"Microsoft","version":"28.0.0.0"}}]"#
        )
    } else {
        String::new()
    };
    std::fs::write(
        root.join("app.json"),
        format!(
            r#"{{"id":"b3b3b3b3-0000-0000-0000-000000000003","name":"B3 Adapter","publisher":"T","version":"1.0.0.0"{deps}}}"#
        ),
    )
    .unwrap();
    if let Some((symbols, sources)) = dep {
        let manifest = test_apps::manifest_xml(DEP_GUID, "B3 Dep");
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("NavxManifest.xml", manifest.as_bytes()),
            ("SymbolReference.json", symbols.as_bytes()),
        ];
        entries.extend(sources.iter().map(|(p, t)| (*p, t.as_bytes())));
        let app = test_apps::build_app(&entries);
        let pk = root.join(".alpackages");
        std::fs::create_dir_all(&pk).unwrap();
        std::fs::write(pk.join("Microsoft_B3 Dep_28.4.app"), app).unwrap();
    }
    for (rel, text) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// [`adapt_with`], no mutation. Every site must come from the program
/// engine: a row test that L3's fallback answered would prove nothing.
fn adapt(files: &[(&str, &str)], dep_symbols: Option<&str>) -> Adapted {
    let a = adapt_with(files, dep_symbols, |_| {});
    assert_eq!(a.census.adapter_l3_fallback_sites, 0, "{:#?}", a.census);
    a
}

const TABLE: &str = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; A; Code[20])\n        {\n            trigger OnValidate()\n            begin\n            end;\n        }\n        field(2; B; Code[20])\n        {\n            trigger OnValidate()\n            begin\n            end;\n        }\n    }\n\n    trigger OnInsert()\n    begin\n    end;\n\n    trigger OnModify()\n    begin\n    end;\n}\n";

/// Engine-switch S6.0: a resolved member call's `receiver_type` is the
/// program resolver's receiver text: a declared variable's canonical type,
/// else the resolved object rendered (implicit `Rec` -> the page's source
/// table, which L3 rendered as `Record rec`).
#[test]
fn receiver_type_comes_from_the_program_resolver() {
    let helper = "codeunit 50110 \"My Helper\"\n{\n    procedure Ping()\n    begin\n    end;\n}\n";
    let table = "table 50111 \"Rt Cust\"\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n\n    procedure Touch()\n    begin\n    end;\n}\n";
    let page = "page 50112 \"Rt Page\"\n{\n    SourceTable = \"Rt Cust\";\n\n    trigger OnOpenPage()\n    var\n        H: Codeunit \"My Helper\";\n        Tmp: Record \"Rt Cust\" temporary;\n    begin\n        H.Ping();\n        Rec.Touch();\n        Tmp.Touch();\n    end;\n}\n";
    let a = adapt(
        &[
            ("src/h.al", helper),
            ("src/t.al", table),
            ("src/p.al", page),
        ],
        None,
    );
    let recv = |text: &str| {
        let cs = a.site("OnOpenPage", text);
        a.edges(&cs.id)
            .into_iter()
            .map(|e| e.receiver_type)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        recv("H.Ping"),
        vec![Some("Codeunit \"My Helper\"".to_string())]
    );
    assert_eq!(
        recv("Rec.Touch"),
        vec![Some("Record \"Rt Cust\"".to_string())]
    );
    // A declaration's own text wins over the rendered object.
    assert_eq!(
        recv("Tmp.Touch"),
        vec![Some("Record \"Rt Cust\" temporary".to_string())]
    );
}

/// Row "Call, Exact, Routine route in workspace": a bare call is
/// `Direct`, a member call `Method` (with the receiver's declared type);
/// both `Resolved` to the L3 routine, and the record argument's binding
/// is upgraded with the callee's `var`-ness.
#[test]
fn exact_workspace_call() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Foo(var R: Record \"T\"; I: Integer)\n    begin\n    end;\n\n    procedure Caller()\n    var\n        R: Record \"T\";\n        Other: Codeunit \"W\";\n    begin\n        Foo(R, 1);\n        Other.Foo(R, 2);\n    end;\n}\n";
    let a = adapt(&[("src/t.al", TABLE), ("src/w.al", cu)], None);
    let (caller, foo) = (a.routine("Caller"), a.routine("Foo"));
    let bare = a.site("Caller", "Foo");
    assert_eq!(
        a.edges(&bare.id),
        vec![edge(
            caller,
            bare,
            Some(foo),
            DispatchKind::Direct,
            Resolution::Resolved
        )]
    );
    assert_eq!(
        a.bindings(&bare.id),
        vec![b(0, true, "resolved"), b(1, false, "non-record-arg")]
    );
    let member = a.site("Caller", "Other.Foo");
    let mut want = edge(
        caller,
        member,
        Some(foo),
        DispatchKind::Method,
        Resolution::Resolved,
    );
    want.receiver_type = Some("Codeunit \"W\"".to_string());
    assert_eq!(a.edges(&member.id), vec![want]);
    assert_eq!(
        a.bindings(&member.id),
        vec![b(0, true, "resolved"), b(1, false, "non-record-arg")]
    );
    assert_eq!(a.census.adapter_program_sites, 2, "{:#?}", a.census);
}

/// Row "Run, Routine route in workspace": `Codeunit.Run` lands on the
/// target's `OnRun` as `CodeunitRun`, `Resolved`.
#[test]
fn run_into_workspace() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    begin\n        Codeunit.Run(Codeunit::\"Target\");\n    end;\n}\n";
    let target = "codeunit 50102 \"Target\"\n{\n    trigger OnRun()\n    begin\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu), ("src/r.al", target)], None);
    let cs = a.site("Caller", "Codeunit.Run");
    let mut want = edge(
        a.routine("Caller"),
        cs,
        Some(a.routine("OnRun")),
        DispatchKind::CodeunitRun,
        Resolution::Resolved,
    );
    // B4: a run starts its object (`SiteFacts::starts_object`).
    want.starts_object = crate::program::resolve::dataset::ObjectStart::Yes;
    assert_eq!(a.edges(&cs.id), vec![want]);
    assert_eq!(a.bindings(&cs.id), vec![b(0, false, "non-record-arg")]);
}

/// Row "Run", member spelling: L2 reads `Page.RunModal(Page::"P")` as a
/// member call, the program engine as a run. The run kind comes from the
/// receiver keyword: `PageRun` to the page's `OnOpenPage`.
#[test]
fn member_spelled_page_run_into_workspace() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    begin\n        Page.RunModal(Page::\"P\");\n    end;\n}\n";
    let page = "page 50102 \"P\"\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu), ("src/p.al", page)], None);
    let cs = a.site("Caller", "Page.RunModal");
    assert!(
        matches!(cs.callee, PCallee::Member { .. }),
        "{:?}",
        cs.callee
    );
    let mut want = edge(
        a.routine("Caller"),
        cs,
        Some(a.routine("OnOpenPage")),
        DispatchKind::PageRun,
        Resolution::Resolved,
    );
    // B4: a run starts its object (`SiteFacts::starts_object`).
    want.starts_object = crate::program::resolve::dataset::ObjectStart::Yes;
    assert_eq!(a.edges(&cs.id), vec![want]);
}

/// Row "any other Unknown": a bare call to no routine at all → to-less
/// `Unknown(_)`; L3 spells an unresolved bare call's kind `Unresolved`.
#[test]
fn other_unknown_bare_call() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        R: Record \"T\";\n    begin\n        Nothing(R);\n    end;\n}\n";
    let a = adapt(&[("src/t.al", TABLE), ("src/w.al", cu)], None);
    let cs = a.site("Caller", "Nothing");
    assert_eq!(
        a.edges(&cs.id),
        vec![edge(
            a.routine("Caller"),
            cs,
            None,
            DispatchKind::Unresolved,
            Resolution::Unknown(ModelReason::BareUnresolved)
        )]
    );
    assert_eq!(a.bindings(&cs.id), vec![b(0, false, "unresolved-callee")]);
}

/// The dependency app for the interface and dependency-callee rows:
/// interface `IDep` (`Go(var C: Record Customer)`), its dependency
/// implementer `DepImpl`, codeunit 80 `Sales-Post` (`Post(var C)`), and
/// table 18 `Customer` with a table procedure `DepProc()` and an
/// `OnInsert` trigger symbol.
const DEP_SYMBOLS: &str = r#"{"Tables":[{"Id":18,"Name":"Customer","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code"}}],"Methods":[{"Name":"DepProc","Parameters":[]},{"Name":"OnInsert","Parameters":[]}]}],"Interfaces":[{"Name":"IDep","Methods":[{"Name":"Go","Parameters":[{"Name":"C","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}]}]}],"Codeunits":[{"Id":80,"Name":"Sales-Post","Methods":[{"Name":"Post","Parameters":[{"Name":"C","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}]}]},{"Id":81,"Name":"DepImpl","ImplementedInterfaces":["IDep"],"Methods":[{"Name":"Go","Parameters":[{"Name":"C","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}]}]}]}"#;

/// ENG-142 (review, Fable): a call through `IBar` whose only implementer
/// implements `IBaz extends IBar`: the model's dispatch meta counts it, as the
/// edge's route does. Mutation (2026-11-19): the derived-interface family
/// dropped from the meta's implementer match -> `total_impls` 0 (red);
/// restored, green.
#[test]
fn interface_meta_counts_a_derived_interfaces_implementer() {
    let ifaces = "interface IBar\n{\n    procedure Bar();\n}\ninterface IBaz extends IBar\n{\n    procedure Baz();\n}\n";
    let imp = "codeunit 50103 \"WsImpl\" implements IBaz\n{\n    procedure Bar()\n    begin\n    end;\n\n    procedure Baz()\n    begin\n    end;\n}\n";
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        X: Interface IBar;\n    begin\n        X.Bar();\n    end;\n}\n";
    let a = adapt(
        &[("src/f.al", ifaces), ("src/i.al", imp), ("src/w.al", cu)],
        None,
    );
    let cs = a.site("Caller", "X.Bar");
    let metas: Vec<_> = a
        .edges(&cs.id)
        .into_iter()
        .filter_map(|e| e.dispatch_meta)
        .collect();
    assert_eq!(metas.len(), 1, "{metas:?}");
    assert_eq!(metas[0].total_impls, 1, "{metas:?}");
    assert!(metas[0].unresolved_impls.is_empty(), "{metas:?}");
}

/// ENG-152 (review, sol): an interface no loaded app declares. The dependency's
/// enum implements `#<absent app>#IGone`, the workspace site is typed with a
/// bare `IGone`: neither binds, so the meta's enum list matches them by name,
/// as dispatch's unbound bucket does. Mutation (2026-11-20): the unbound match
/// requiring equal apps again -> no enum (red); restored, green.
#[test]
fn interface_meta_lists_an_unbound_enum_by_name() {
    let symbols = r##"{"EnumTypes":[{"Id":80,"Name":"Gone Kind","ImplementedInterfaces":["#0badf00d0badf00d0badf00d0badf00d#IGone"],"Values":[{"Name":"A","Ordinal":0}]}]}"##;
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        X: Interface IGone;\n    begin\n        X.Go();\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu)], Some(symbols));
    let cs = a.site("Caller", "X.Go");
    let metas: Vec<_> = a
        .edges(&cs.id)
        .into_iter()
        .filter_map(|e| e.dispatch_meta)
        .collect();
    assert_eq!(metas.len(), 1, "{metas:?}");
    assert_eq!(metas[0].enum_implementers.len(), 1, "{metas:?}");
}

/// ENG-152 (review, sol r2): G29 needs the receiver to name the cataloged
/// interface. Here the workspace depends on nothing, and System Application
/// (its guid; loaded, not a dependency) declares `Telemetry Logger`: the
/// workspace's `Telemetry Logger` sees none, so it may name an unloaded app's
/// interface of that name, and the site is not publisher-scoped.
/// Mutation (2026-11-20): the `Unseen` exclusion dropped -> publisher-scoped
/// (red); restored, green.
#[test]
fn an_unseen_telemetry_logger_is_not_publisher_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        X: Interface \"Telemetry Logger\";\n    begin\n        X.LogMessage();\n    end;\n}\n";
    write_workspace(dir.path(), &[("src/w.al", cu)], None);
    let sys = "63ca2fa4-4f03-4f2b-a480-172fef340d3f";
    let manifest = test_apps::manifest_xml(sys, "System Application");
    let symbols = r#"{"Interfaces":[{"Name":"Telemetry Logger","Methods":[{"Name":"LogMessage","Parameters":[]}]}]}"#;
    let app = test_apps::build_app(&[
        ("NavxManifest.xml", manifest.as_bytes()),
        ("SymbolReference.json", symbols.as_bytes()),
    ]);
    let pk = dir.path().join(".alpackages");
    std::fs::create_dir_all(&pk).unwrap();
    std::fs::write(pk.join("Microsoft_System Application_28.4.app"), app).unwrap();
    let (ctx, report, l3) = build_models(dir.path()).unwrap();
    let (calls, census) = resolved_calls_from_rows(report.edge_view(), &ctx, &l3, true, None);
    let a = Adapted {
        calls,
        census,
        ws: l3.workspace,
    };
    let cs = a.site("Caller", "X.LogMessage");
    let metas: Vec<_> = a
        .edges(&cs.id)
        .into_iter()
        .filter_map(|e| e.dispatch_meta)
        .collect();
    assert_eq!(metas.len(), 1, "{metas:?}");
    assert!(!metas[0].publisher_scoped, "{metas:?}");
}

/// Row "Polymorphic (interface)", engine-switch S3.2: one `Interface`+`Maybe`
/// edge to the workspace implementer, `dispatch_meta` on it, and one to-less
/// `Interface`+`ExternalTarget` edge naming the dependency implementer
/// `DepImpl` (its route used to be dropped). `total_impls` counts both.
/// Bindings: ambiguous.
#[test]
fn interface_with_workspace_and_dependency_implementers() {
    let ws_impl = "codeunit 50103 \"WsImpl\" implements IDep\n{\n    procedure Go(var C: Record Customer)\n    begin\n    end;\n}\n";
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        X: Interface IDep;\n        C: Record Customer;\n    begin\n        X.Go(C);\n    end;\n}\n";
    let a = adapt(
        &[("src/i.al", ws_impl), ("src/w.al", cu)],
        Some(DEP_SYMBOLS),
    );
    let cs = a.site("Caller", "X.Go");
    let mut want = edge(
        a.routine("Caller"),
        cs,
        Some(a.routine("Go")),
        DispatchKind::Interface,
        Resolution::Maybe,
    );
    want.dispatch_meta = Some(DispatchMeta {
        interface_name: "IDep".to_string(),
        total_impls: 2,
        unresolved_impls: Vec::new(),
        enum_implementers: Vec::new(),
        closed_over: Vec::new(),
        publisher_scoped: false,
    });
    let mut dep = edge(
        a.routine("Caller"),
        cs,
        None,
        DispatchKind::Interface,
        Resolution::ExternalTarget,
    );
    dep.external_type_ref = Some(ExternalTypeRef {
        kind: "Codeunit".to_string(),
        name: "DepImpl".to_string(),
    });
    assert_eq!(a.edges(&cs.id), vec![want, dep]);
    assert_eq!(a.bindings(&cs.id), vec![b(0, false, "ambiguous")]);
    assert_eq!(a.census.adapter_routes_dropped, 0, "{:#?}", a.census);
    assert_eq!(
        a.census.adapter_interface_dependency_impls, 1,
        "{:#?}",
        a.census
    );
    // S3.3: the symbol-only implementer's routine is named, bodyless.
    let targets: Vec<_> = a
        .calls
        .external_targets
        .iter()
        .filter(|t| t.callsite_id == cs.id)
        .collect();
    assert_eq!(targets.len(), 1, "{targets:?}");
    assert!(
        targets[0].target.ends_with("/Codeunit/81::go/1"),
        "{}",
        targets[0].target
    );
    assert_eq!(
        targets[0].body,
        Some(crate::program::registry::BodyState::Bodyless)
    );
}

/// Minor 5, precondition by assignment: the workspace implementer `Go`'s node
/// has no J2 row (#160 §5.3: removed from `row_nodes.j2_row`; it used to move
/// `Go`'s anchor, which no longer changes J2 once J2 is recorded at assembly),
/// so its program route joins no model routine. Since engine-switch S3.1 the
/// site is one honest `Unknown(NoProgramSite)` edge (it used to fall back to
/// L3) and is counted.
#[test]
fn interface_implementer_outside_l3_is_unknown() {
    let ws_impl = "codeunit 50103 \"WsImpl\" implements IDep\n{\n    procedure Go(var C: Record Customer)\n    begin\n    end;\n}\n";
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        X: Interface IDep;\n        C: Record Customer;\n    begin\n        X.Go(C);\n    end;\n}\n";
    let a = adapt_rows_with(
        &[("src/i.al", ws_impl), ("src/w.al", cu)],
        Some(DEP_SYMBOLS),
        |rows, ctx| {
            let go: Vec<RoutineNodeId> = ctx
                .graph()
                .routines
                .iter()
                .filter(|r| r.id.object.app == ctx.primary_app_ref && &*r.id.name_lc == "go")
                .map(|r| r.id.clone())
                .collect();
            assert_eq!(go.len(), 1, "precondition: one workspace node `go`");
            rows.row_nodes.j2_row.remove(&go[0]);
        },
    );
    let cs = a.site("Caller", "X.Go");
    let got = a.edges(&cs.id);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        got[0].resolution,
        Resolution::Unknown(ModelReason::NoProgramSite)
    );
    let c = &a.census;
    assert_eq!(
        (
            c.adapter_callee_outside_l3,
            c.adapter_l3_fallback_sites,
            c.adapter_program_sites
        ),
        (1, 1, 0),
        "{c:#?}"
    );
}

/// The one edge of a run at `cs` into a source object that declares no
/// trigger the run reaches: `kind`, `Builtin` (it runs no AL code), no `to`,
/// and the object it runs named as its external type (`name`).
fn assert_builtin_run(a: &Adapted, cs: &PCallSite, kind: DispatchKind, name: &str) {
    let got = a.edges(&cs.id);
    assert_eq!(got.len(), 1, "{got:?}");
    let ext = got[0].external_type_ref.as_ref().expect("names the object");
    assert_eq!(ext.name, name, "{got:?}");
    let mut want = edge(a.routine("Caller"), cs, None, kind, Resolution::Builtin);
    want.external_type_ref = got[0].external_type_ref.clone();
    // B4: every run starts its object (`SiteFacts::starts_object`).
    want.starts_object = crate::program::resolve::dataset::ObjectStart::Yes;
    assert_eq!(got, vec![want]);
}

/// Minor 4: a run into a WORKSPACE object with no entry trigger runs no AL
/// code: `Builtin`, naming the object (it was `Opaque`, an unresolved run).
#[test]
fn run_into_workspace_object_without_entry_trigger() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    begin\n        Codeunit.Run(Codeunit::\"Empty\");\n    end;\n}\n";
    let empty = "codeunit 50102 \"Empty\"\n{\n}\n";
    let a = adapt(&[("src/w.al", cu), ("src/e.al", empty)], None);
    let cs = a.site("Caller", "Codeunit.Run");
    assert_builtin_run(&a, cs, DispatchKind::CodeunitRun, "Empty");
}

/// S9.0d: a page run reaches the page's `OnOpenPage` AND each page
/// extension's; each is its own resolved edge (never an ambiguous
/// candidate set: the run calls them all).
#[test]
fn page_run_reaches_the_base_and_extension_entry_triggers() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    begin\n        Page.Run(Page::\"P\");\n    end;\n}\n";
    let page = "page 50102 \"P\"\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\n";
    let ext = "pageextension 50103 \"PExt\" extends \"P\"\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\n";
    let a = adapt(
        &[("src/w.al", cu), ("src/p.al", page), ("src/e.al", ext)],
        None,
    );
    let cs = a.site("Caller", "Page.Run");
    let edges = a.edges(&cs.id);
    assert!(
        edges.iter().all(|e| e.resolution == Resolution::Resolved),
        "{edges:?}"
    );
    let mut to: Vec<_> = edges.iter().filter_map(CallEdge::one).collect();
    to.sort();
    to.dedup();
    assert_eq!(to.len(), 2, "both triggers, each its own edge: {to:?}");
    assert_eq!(a.census.adapter_multi_route_sites, 0);
}

/// A run through a page VARIABLE on a workspace page with no entry
/// trigger is the same shape as `Page.Run(Page::X)` on it: `PageRun`,
/// `Builtin`, naming the page.
#[test]
fn page_variable_run_into_workspace_object_without_entry_trigger() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        P: Page \"Empty\";\n    begin\n        P.RunModal();\n    end;\n}\n";
    let empty = "page 50102 \"Empty\"\n{\n}\n";
    let a = adapt(&[("src/w.al", cu), ("src/e.al", empty)], None);
    let cs = a.site("Caller", "P.RunModal");
    assert_builtin_run(&a, cs, DispatchKind::PageRun, "Empty");
    assert_eq!(
        a.census.adapter_external_object_receiver, 0,
        "{:#?}",
        a.census
    );
    assert_eq!(
        a.census.adapter_workspace_run_no_entry, 1,
        "{:#?}",
        a.census
    );
}

/// The same arm for a codeunit VARIABLE and a report VARIABLE (review
/// Minor 7): `CuVar.Run()` on a codeunit with no `OnRun` and `RepVar.Run()`
/// on a report with no trigger are `Builtin` runs of their own kind, naming
/// the object, and both are counted.
#[test]
fn codeunit_and_report_variable_run_into_workspace_object_without_entry_trigger() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        C: Codeunit \"EmptyCu\";\n        R: Report \"EmptyRep\";\n    begin\n        C.Run();\n        R.Run();\n    end;\n}\n";
    let empty_cu = "codeunit 50102 \"EmptyCu\"\n{\n}\n";
    let empty_rep = "report 50103 \"EmptyRep\"\n{\n}\n";
    let a = adapt(
        &[
            ("src/w.al", cu),
            ("src/c.al", empty_cu),
            ("src/r.al", empty_rep),
        ],
        None,
    );
    for (callee, kind, name) in [
        ("C.Run", DispatchKind::CodeunitRun, "EmptyCu"),
        ("R.Run", DispatchKind::ReportRun, "EmptyRep"),
    ] {
        let cs = a.site("Caller", callee);
        assert_builtin_run(&a, cs, kind, name);
    }
    assert_eq!(
        (
            a.census.adapter_workspace_run_no_entry,
            a.census.adapter_external_object_receiver
        ),
        (2, 0),
        "{:#?}",
        a.census
    );
}

/// Row "AmbiguousOverload" into a dependency (S3.6): both overloads are
/// in a dependency, so the edge is an external call, and both candidates
/// keep their identity in `external_targets`. They used to be dropped.
#[test]
fn ambiguous_overload_in_a_dependency_keeps_its_candidates() {
    let symbols = r#"{"Codeunits":[{"Id":90,"Name":"Over","Methods":[{"Name":"F","Parameters":[{"Name":"A","TypeDefinition":{"Name":"Integer"}}]},{"Name":"F","Parameters":[{"Name":"A","TypeDefinition":{"Name":"Decimal"}}]}]}]}"#;
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        O: Codeunit Over;\n        V: Variant;\n    begin\n        O.F(V);\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu)], Some(symbols));
    let cs = a.site("Caller", "O.F");
    let got = a.edges(&cs.id);
    assert_eq!(got.len(), 1, "{got:#?}");
    assert_eq!(got[0].one(), None);
    assert_eq!(got[0].resolution, Resolution::ExternalTarget);
    let mut targets: Vec<&str> = a
        .calls
        .external_targets
        .iter()
        .filter(|t| t.callsite_id == cs.id)
        .map(|t| t.target.as_str())
        .collect();
    targets.sort();
    assert_eq!(targets.len(), 2, "{targets:?}");
    assert!(
        targets.iter().all(|t| t.ends_with("/Codeunit/90::f/1")),
        "{targets:?}"
    );
    assert_eq!(
        a.census.adapter_ambiguous_dependency_candidates, 2,
        "{:#?}",
        a.census
    );
    assert_eq!(a.census.adapter_routes_dropped, 0, "{:#?}", a.census);
}

/// Row "AmbiguousOverload": two same-arity overloads a `Variant`
/// argument cannot pick between → to-less `Ambiguous` with both L3 ids
/// as candidates; the record binding becomes `"ambiguous"`.
#[test]
fn ambiguous_overload() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure F(var R: Record \"T\"; A: Integer)\n    begin\n    end;\n\n    procedure F(var R: Record \"T\"; A: Decimal)\n    begin\n    end;\n\n    procedure Caller()\n    var\n        R: Record \"T\";\n        V: Variant;\n    begin\n        F(R, V);\n    end;\n}\n";
    let a = adapt(&[("src/t.al", TABLE), ("src/w.al", cu)], None);
    let cs = a.site("Caller", "F");
    let mut ids: Vec<String> = a
        .routines_in("W", "F")
        .iter()
        .map(|r| r.id.clone())
        .collect();
    ids.sort();
    assert_eq!(ids.len(), 2);
    let mut want = edge(
        a.routine("Caller"),
        cs,
        None,
        DispatchKind::Direct,
        Resolution::Ambiguous,
    );
    want.target = CallTarget::OneOf {
        ids,
        why: OpenChoice::Other,
    };
    assert_eq!(a.edges(&cs.id), vec![want]);
    assert_eq!(
        a.bindings(&cs.id),
        vec![b(0, false, "ambiguous"), b(1, false, "non-record-arg")]
    );
}

/// Row "DynamicOpen": a run on a runtime target → to-less `Dynamic`.
#[test]
fn dynamic_run_target() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        Id: Integer;\n    begin\n        Codeunit.Run(Id);\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu)], None);
    let cs = a.site("Caller", "Codeunit.Run");
    let mut want = edge(
        a.routine("Caller"),
        cs,
        None,
        DispatchKind::Dynamic,
        Resolution::Unknown(ModelReason::DynamicObjectRunTarget),
    );
    // B4: a dynamic run still starts an object (`SiteFacts::starts_object`).
    want.starts_object = crate::program::resolve::dataset::ObjectStart::Yes;
    assert_eq!(a.edges(&cs.id), vec![want]);
    assert_eq!(a.bindings(&cs.id), vec![b(0, false, "non-record-arg")]);
}

/// #155: every spelling of a commit is an operation site of kind `commit`,
/// never a call site, and the key join pairs each with the program site the
/// resolver marks as a commit (`ProgramSite::commit`). `Database.Commit()`
/// used to be a call site to the `Database::commit` builtin: no commit fact.
/// A declared `Database` (here a codeunit variable with a `Commit` procedure)
/// shadows the platform's, so its `Database.Commit()` is an ordinary call.
#[test]
fn every_commit_spelling_is_an_operation_site_and_a_shadowed_database_is_not() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Spellings()\n    begin\n        Commit();\n        Commit;\n        Database.Commit();\n        Database.Commit;\n        DATABASE.COMMIT();\n    end;\n\n    procedure Shadowed()\n    var\n        Database: Codeunit \"Fake Db\";\n    begin\n        Database.Commit();\n    end;\n}\n";
    let fake = "codeunit 50102 \"Fake Db\"\n{\n    procedure Commit()\n    begin\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu), ("src/f.al", fake)], None);
    assert_eq!(a.census.losses(), vec![], "{:#?}", a.census);
    let spellings = a.routine("Spellings");
    let kinds: Vec<&str> = spellings
        .operation_sites
        .iter()
        .map(|o| o.kind.as_str())
        .collect();
    assert_eq!(kinds, vec!["commit"; 5]);
    assert!(
        spellings.call_sites.is_empty(),
        "{:?}",
        spellings.call_sites
    );
    let shadowed = a.routine("Shadowed");
    assert!(
        shadowed.operation_sites.is_empty(),
        "{:?}",
        shadowed.operation_sites
    );
    let cs = a.site("Shadowed", "Database.Commit");
    let mut want = edge(
        shadowed,
        cs,
        Some(a.routine("Commit")),
        DispatchKind::Method,
        Resolution::Resolved,
    );
    want.receiver_type = Some("Codeunit \"Fake Db\"".to_string());
    assert_eq!(a.edges(&cs.id), vec![want]);
}

/// Row "Catalog route (builtin)": to-less `Builtin`.
#[test]
fn builtin() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    begin\n        Message('x');\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu)], None);
    let cs = a.site("Caller", "Message");
    assert_eq!(
        a.edges(&cs.id),
        vec![edge(
            a.routine("Caller"),
            cs,
            None,
            DispatchKind::Builtin,
            Resolution::Builtin
        )]
    );
    assert_eq!(a.bindings(&cs.id), vec![b(0, false, "non-record-arg")]);
}

/// Row "Routine route in a dependency": a call into a dependency
/// codeunit and a dependency table procedure → to-less `ExternalTarget`
/// carrying the program object's kind and name. Bindings stay
/// `"unresolved-callee"` (stage 1).
#[test]
fn dependency_callee_is_external_target() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        SP: Codeunit \"Sales-Post\";\n        C: Record Customer;\n    begin\n        SP.Post(C);\n        C.DepProc();\n        SP.Missing();\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu)], Some(DEP_SYMBOLS));
    let caller = a.routine("Caller");
    let post = a.site("Caller", "SP.Post");
    let mut want = edge(
        caller,
        post,
        None,
        DispatchKind::Method,
        Resolution::ExternalTarget,
    );
    want.external_type_ref = Some(ExternalTypeRef {
        kind: "Codeunit".to_string(),
        name: "Sales-Post".to_string(),
    });
    assert_eq!(a.edges(&post.id), vec![want]);
    // Stage 2: `Post(var C)` is `AbiParams::Complete` (see
    // `symbol_only_dependency_bindings_by_abi_params`).
    assert_eq!(a.bindings(&post.id), vec![b(0, true, "resolved")]);
    let proc_ = a.site("Caller", "C.DepProc");
    let mut want = edge(
        caller,
        proc_,
        None,
        DispatchKind::Method,
        Resolution::ExternalTarget,
    );
    want.external_type_ref = Some(ExternalTypeRef {
        kind: "Table".to_string(),
        name: "Customer".to_string(),
    });
    assert_eq!(a.edges(&proc_.id), vec![want]);
    // A member the dependency's ABI lacks: a member decline on a
    // dependency receiver, also a dependency callee.
    let missing = a.site("Caller", "SP.Missing");
    let mut want = edge(
        caller,
        missing,
        None,
        DispatchKind::Method,
        Resolution::ExternalTarget,
    );
    want.external_type_ref = Some(ExternalTypeRef {
        kind: "Codeunit".to_string(),
        name: "Sales-Post".to_string(),
    });
    assert_eq!(a.edges(&missing.id), vec![want]);
    // S3.3: the two exact dependency callees are named (bodyless, symbol-only);
    // the member decline (`SP.Missing`) has no routine to name.
    let named: Vec<(&str, &str, Option<crate::program::registry::BodyState>)> = a
        .calls
        .external_targets
        .iter()
        .map(|t| {
            let site = if t.callsite_id == post.id {
                "post"
            } else if t.callsite_id == proc_.id {
                "proc"
            } else {
                "other"
            };
            (site, t.target.rsplit("::").next().unwrap(), t.body)
        })
        .collect();
    let bodyless = Some(crate::program::registry::BodyState::Bodyless);
    assert_eq!(
        named,
        vec![
            ("post", "post/1", bodyless),
            ("proc", "depproc/0", bodyless)
        ]
    );
    let c = &a.census;
    assert_eq!(c.adapter_program_sites, 3, "{c:#?}");
    assert_eq!(
        (
            c.adapter_external_record_receiver,
            c.adapter_external_object_receiver,
            c.adapter_external_other,
            c.adapter_external_member_decline
        ),
        (1, 2, 0, 1),
        "{c:#?}"
    );
}

/// Stage 2 fixture: dependency table 18 `Customer` and codeunit 82
/// `DepMix` with `Mix(var A: Record Customer; B: Record Customer)` and
/// two same-arity `Ov` overloads a `Variant` cannot pick between.
const DEP_MIX: &str = r#"{"Tables":[{"Id":18,"Name":"Customer","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code"}}]}],"Codeunits":[{"Id":82,"Name":"DepMix","Methods":[{"Name":"Mix","Parameters":[{"Name":"A","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}},{"Name":"B","IsVar":false,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}]},{"Name":"Ov","Parameters":[{"Name":"A","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}},{"Name":"X","IsVar":false,"TypeDefinition":{"Name":"Integer"}}]},{"Name":"Ov","Parameters":[{"Name":"A","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}},{"Name":"X","IsVar":false,"TypeDefinition":{"Name":"Decimal"}}]},{"Name":"Dup","Parameters":[{"Name":"A","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}]},{"Name":"Dup","Parameters":[{"Name":"A","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}]}]}]}"#;

const MIX_CALLER: &str = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        M: Codeunit \"DepMix\";\n        A: Record Customer;\n        B: Record Customer;\n        V: Variant;\n    begin\n        M.Mix(A, B);\n        M.Ov(A, V);\n        M.Dup(A);\n    end;\n}\n";

/// The `M.Mix` site of [`MIX_CALLER`] over [`DEP_MIX`], with the stage-2
/// switch given and `abi_params` of `Mix`'s graph node replaced by
/// `params` when given (precondition by assignment).
fn mix(upgrade: bool, params: Option<AbiParams>) -> (Adapted, Vec<CallEdge>, Vec<UpgradedBinding>) {
    let a = adapt_full(
        &[("src/w.al", MIX_CALLER)],
        Some((DEP_MIX, &[][..])),
        upgrade,
        |ctx| {
            if let Some(p) = params {
                let mut hit = 0;
                for n in ctx.graph.routines.iter_mut() {
                    if n.id.name_lc == "mix" {
                        n.abi_params = p.clone();
                        hit += 1;
                    }
                }
                assert_eq!(hit, 1, "the assignment applied");
            }
        },
        |_| {},
    );
    let cs = a.site("Caller", "M.Mix").clone();
    let (edges, bindings) = (a.edges(&cs.id), a.bindings(&cs.id));
    (a, edges, bindings)
}

/// Stage 2, symbol-only dependency with `AbiParams::Complete`: the
/// bindings are upgraded exactly as for a workspace callee (`"resolved"`,
/// `var`-ness per parameter); the edge is unchanged and to-less.
/// Without the switch they stay `"unresolved-callee"`.
#[test]
fn symbol_only_dependency_bindings_by_abi_params() {
    let (a, edges, bindings) = mix(true, None);
    assert_eq!(
        bindings,
        vec![b(0, true, "resolved"), b(1, false, "resolved")]
    );
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].one(), None);
    assert_eq!(edges[0].resolution, Resolution::ExternalTarget);
    assert_eq!(
        (
            a.census.adapter_dep_bindings_source,
            a.census.adapter_dep_bindings_symbol
        ),
        (0, 1),
        "{:#?}",
        a.census
    );
    let (a0, edges0, bindings0) = mix(false, None);
    assert_eq!(
        bindings0,
        vec![
            b(0, false, "unresolved-callee"),
            b(1, false, "unresolved-callee")
        ]
    );
    assert_eq!(edges0, edges, "the switch moves bindings only");
    assert_eq!(a0.census.adapter_dep_bindings_symbol, 0);
}

/// Stage 2: `AbiParams::Missing` and `CollapsedUntrusted` are not
/// trusted — the bindings stay `"unresolved-callee"`, counted apart.
#[test]
fn untrusted_abi_params_leave_bindings_unresolved() {
    let unresolved = vec![
        b(0, false, "unresolved-callee"),
        b(1, false, "unresolved-callee"),
    ];
    let (a, edges, bindings) = mix(true, Some(AbiParams::Missing));
    assert_eq!(bindings, unresolved);
    assert_eq!(edges[0].one(), None);
    let c = &a.census;
    assert_eq!(
        (
            c.adapter_dep_bindings_symbol,
            c.adapter_dep_bindings_missing,
            c.adapter_dep_bindings_collapsed
        ),
        (0, 1, 0),
        "{c:#?}"
    );
    let (a, edges, bindings) = mix(true, Some(AbiParams::CollapsedUntrusted));
    assert_eq!(bindings, unresolved);
    assert_eq!(edges[0].one(), None);
    let c = &a.census;
    assert_eq!(
        (
            c.adapter_dep_bindings_symbol,
            c.adapter_dep_bindings_missing,
            c.adapter_dep_bindings_collapsed
        ),
        (0, 0, 1),
        "{c:#?}"
    );
}

/// Stage 2 leaves a dependency overload set alone: an ambiguous pick
/// (`Ov` with a `Variant`) and an ABI-collapsed overload (`Dup`, two
/// identical raw entries) have no single callee, so their bindings
/// stay what stage 1 gives, and no dependency callee gets a `to`.
#[test]
fn dependency_overload_sets_keep_stage_one_bindings() {
    let with = adapt_full(
        &[("src/w.al", MIX_CALLER)],
        Some((DEP_MIX, &[][..])),
        true,
        |_| {},
        |_| {},
    );
    let without = adapt_full(
        &[("src/w.al", MIX_CALLER)],
        Some((DEP_MIX, &[][..])),
        false,
        |_| {},
        |_| {},
    );
    for callee in ["M.Ov", "M.Dup"] {
        let cs = with.site("Caller", callee);
        assert_eq!(with.bindings(&cs.id), without.bindings(&cs.id), "{callee}");
        assert_eq!(with.edges(&cs.id), without.edges(&cs.id), "{callee}");
        assert!(
            with.edges(&cs.id).iter().all(|e| e.one().is_none()),
            "{callee}"
        );
        assert!(
            with.bindings(&cs.id)
                .iter()
                .all(|x| x.binding_resolution != "resolved"),
            "{callee}: {:?}",
            with.bindings(&cs.id)
        );
    }
    // Only `M.Mix` reached stage 2: neither overload set is an exact
    // route into one dependency routine.
    let c = &with.census;
    assert_eq!(
        (
            c.adapter_dep_bindings_source,
            c.adapter_dep_bindings_symbol,
            c.adapter_dep_bindings_missing,
            c.adapter_dep_bindings_collapsed
        ),
        (0, 1, 0, 0),
        "{c:#?}"
    );
}

/// Stage 2, source dependency: the callee's `var`-ness comes from its
/// declaration (`DeclSurface`), giving the same binding strings L3 gives
/// a workspace callee. The dependency `.app` embeds its source (L3 does
/// not read dependencies); its callee stays to-less.
#[test]
fn source_dependency_bindings_by_declaration() {
    // The ABI deliberately says `R` is by value; the source says `var R`.
    // The upgrade must follow the declaration.
    let symbols = r#"{"Tables":[{"Id":70001,"Name":"DT","Fields":[{"Id":1,"Name":"A","TypeDefinition":{"Name":"Code"}}]}],"Pages":[{"Id":70002,"Name":"DP"}],"Codeunits":[{"Id":70000,"Name":"SrcDep","Methods":[{"Name":"Go","Parameters":[{"Name":"R","IsVar":false,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"DT","Id":70001}}},{"Name":"S","IsVar":false,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"DT","Id":70001}}}]}]}]}"#;
    let dep = "codeunit 70000 \"SrcDep\"\n{\n    procedure Go(var R: Record \"DT\"; S: Record \"DT\")\n    begin\n    end;\n}\n";
    let table =
        "table 70001 \"DT\"\n{\n    fields\n    {\n        field(1; A; Code[20]) { }\n    }\n}\n";
    let page = "page 70002 \"DP\"\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\n";
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        D: Codeunit \"SrcDep\";\n        R: Record \"DT\";\n        S: Record \"DT\";\n    begin\n        D.Go(R, S);\n        Page.Run(Page::\"DP\", R);\n    end;\n}\n";
    let sources = [("src/d.al", dep), ("src/t.al", table), ("src/p.al", page)];
    let run = |upgrade: bool| {
        let a = adapt_full(
            &[("src/w.al", cu)],
            Some((symbols, &sources[..])),
            upgrade,
            |_| {},
            |_| {},
        );
        let cs = a.site("Caller", "D.Go").clone();
        let (e, bs) = (a.edges(&cs.id), a.bindings(&cs.id));
        (a, e, bs)
    };
    let (a, edges, bindings) = run(true);
    // A run into the dependency page's `OnOpenPage()`: the record
    // argument sits past its (zero) parameters, so nothing changes and
    // the site is not counted as an upgrade.
    let run_site = a.site("Caller", "Page.Run");
    assert_eq!(
        a.edges(&run_site.id)[0].resolution,
        Resolution::Opaque,
        "{:?}",
        a.edges(&run_site.id)
    );
    assert_eq!(
        a.bindings(&run_site.id),
        vec![
            b(0, false, "non-record-arg"),
            b(1, false, "unresolved-callee")
        ]
    );
    assert_eq!(
        bindings,
        vec![b(0, true, "resolved"), b(1, false, "resolved")],
        "{edges:?} {:#?}",
        a.census
    );
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert_eq!(edges[0].one(), None);
    assert_eq!(edges[0].resolution, Resolution::ExternalTarget);
    assert_eq!(
        (
            a.census.adapter_dep_bindings_source,
            a.census.adapter_dep_bindings_symbol
        ),
        (1, 0),
        "{:#?}",
        a.census
    );
    let (_, edges0, bindings0) = run(false);
    assert_eq!(
        bindings0,
        vec![
            b(0, false, "unresolved-callee"),
            b(1, false, "unresolved-callee")
        ]
    );
    assert_eq!(edges0, edges);
}

/// Stage 2, two symbol-only shapes: a codeunit with no object number
/// (keyed by NAME, so the ABI key maps back through `ObjKey::Name`) is
/// upgraded from `AbiParams::Complete`; a run into a dependency page
/// with no entry trigger names no routine (a placeholder key), so its
/// record argument stays `"unresolved-callee"`, counted apart.
#[test]
fn name_keyed_symbol_callee_and_no_routine_run() {
    let symbols = r#"{"Tables":[{"Id":18,"Name":"Customer","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code"}}]}],"Pages":[{"Id":83,"Name":"NoTrig"}],"Codeunits":[{"Name":"NamedDep","Methods":[{"Name":"Nm","Parameters":[{"Name":"A","IsVar":true,"TypeDefinition":{"Name":"Record","Subtype":{"Name":"Customer","Id":18}}}]}]}]}"#;
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        N: Codeunit \"NamedDep\";\n        A: Record Customer;\n    begin\n        N.Nm(A);\n        Page.Run(Page::\"NoTrig\", A);\n    end;\n}\n";
    let a = adapt_full(
        &[("src/w.al", cu)],
        Some((symbols, &[][..])),
        true,
        |ctx| {
            let named = ctx.graph.routines.iter().any(|n| {
                n.id.name_lc == "nm" && n.id.object.key == ObjKey::Name("nameddep".into())
            });
            assert!(named, "precondition: the codeunit is keyed by name");
        },
        |_| {},
    );
    let nm = a.site("Caller", "N.Nm");
    assert_eq!(a.bindings(&nm.id), vec![b(0, true, "resolved")]);
    assert!(a.edges(&nm.id).iter().all(|e| e.one().is_none()));
    let run = a.site("Caller", "Page.Run");
    assert_eq!(
        a.bindings(&run.id),
        vec![
            b(0, false, "non-record-arg"),
            b(1, false, "unresolved-callee")
        ]
    );
    let c = &a.census;
    assert_eq!(
        (
            c.adapter_dep_bindings_symbol,
            c.adapter_dep_bindings_missing,
            c.adapter_dep_bindings_no_routine
        ),
        (1, 0, 1),
        "{c:#?}"
    );
}

/// Row "ObjectNotInGraph": an object named but absent everywhere → a
/// to-less `ExternalTarget` (a run: `Opaque`), the type ref from the L2
/// receiver type / run target.
#[test]
fn object_not_in_graph_is_external_target() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        N: Codeunit \"Nowhere\";\n    begin\n        N.Go();\n        Codeunit.Run(Codeunit::\"Nowhere\");\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu)], None);
    let caller = a.routine("Caller");
    let nowhere = || {
        Some(ExternalTypeRef {
            kind: "Codeunit".to_string(),
            name: "Nowhere".to_string(),
        })
    };
    let go = a.site("Caller", "N.Go");
    let mut want = edge(
        caller,
        go,
        None,
        DispatchKind::Method,
        Resolution::ExternalTarget,
    );
    want.external_type_ref = nowhere();
    assert_eq!(a.edges(&go.id), vec![want]);
    let run = a.site("Caller", "Codeunit.Run");
    let mut want = edge(
        caller,
        run,
        None,
        DispatchKind::CodeunitRun,
        Resolution::Opaque,
    );
    want.external_type_ref = nowhere();
    // B4: a keyword run starts its object even when the object is unknown.
    want.starts_object = crate::program::resolve::dataset::ObjectStart::Yes;
    assert_eq!(a.edges(&run.id), vec![want]);
}

/// Row "ImplicitTrigger, workspace trigger route": `Insert` →
/// `OnInsert` (`Maybe`); `Validate(A)` → field A's `OnValidate` only
/// (`Resolved`); `Modify(false)` → nothing. Keyed by the record op id.
#[test]
fn implicit_trigger_to_workspace() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        R: Record \"T\";\n    begin\n        R.Insert(true);\n        R.Validate(A, 'x');\n        R.Modify(false);\n    end;\n}\n";
    let a = adapt(&[("src/t.al", TABLE), ("src/w.al", cu)], None);
    let caller = a.routine("Caller");
    let op = |name: &str| {
        caller
            .record_operations
            .iter()
            .find(|o| o.op == name)
            .unwrap()
    };
    let on_validate_a = a
        .routines_in("T", "OnValidate")
        .into_iter()
        .find(|r| r.enclosing_member.as_deref() == Some("A"))
        .unwrap();
    let trig = |o: &ModelRecordOperation, to: &ModelRoutine, res: Resolution| {
        let mut e = CallEdge::base(RoutineIx(0), &caller.id, &o.id, &o.id);
        e.set_one(&to.id);
        e.dispatch_kind = DispatchKind::ImplicitTrigger;
        e.resolution = res;
        // `Insert(true)` and `Validate` both fire every time (#96 D1).
        e.fires = Some(TriggerFires::Always);
        e
    };
    assert_eq!(
        a.edges(&op("Insert").id),
        vec![trig(op("Insert"), a.routine("OnInsert"), Resolution::Maybe)]
    );
    assert_eq!(
        a.edges(&op("Validate").id),
        vec![trig(op("Validate"), on_validate_a, Resolution::Resolved)]
    );
    assert_eq!(a.edges(&op("Modify").id), vec![]);
    assert!(!a.calls.upgraded_bindings.contains_key(&op("Insert").id));
    assert_eq!(a.census.adapter_program_trigger_ops, 3, "{:#?}", a.census);
    // Engine-switch S3.4: the program resolver already dropped the two
    // routes (field B's `OnValidate`, `Modify(false)`'s `OnModify`) that the
    // adapter used to filter; its agreement check finds none left.
    assert_eq!(
        a.census.adapter_trigger_routes_filtered, 0,
        "{:#?}",
        a.census
    );
}

/// A trigger edge for the op `op` of routine `caller`. Every op these tests
/// build it for (`Rename`, `Insert(true)`, `Modify(true)`) fires its trigger
/// every time (#96 D1).
fn trigger_edge(caller: &ModelRoutine, op: &ModelRecordOperation, to: &ModelRoutine) -> CallEdge {
    let mut e = CallEdge::base(RoutineIx(0), &caller.id, &op.id, &op.id);
    e.set_one(&to.id);
    e.dispatch_kind = DispatchKind::ImplicitTrigger;
    e.resolution = Resolution::Maybe;
    e.fires = Some(TriggerFires::Always);
    e
}

/// `Rename` (#9): BOTH engines treat `R.Rename(..)` as a record op -- L2
/// emits an `ModelRecordOperation`, and the program extractor (which reads
/// the same `record_op_type` table) classifies a `RecordOp` that
/// `resolve_implicit_trigger` routes to `OnRename`. The two pair up as a
/// matched implicit trigger and the edge is `Resolved` (Rename takes no
/// RunTrigger and always fires OnRename, measured on BC 28). Before #9 neither
/// engine did this, and the site was an ordinary built-in call.
#[test]
fn rename_fires_on_rename_on_both_sides() {
    let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n\n    trigger OnRename()\n    begin\n    end;\n}\n";
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        R: Record \"T\";\n    begin\n        R.Rename('NEW');\n    end;\n}\n";
    let a = adapt(&[("src/t.al", table), ("src/w.al", cu)], None);
    let caller = a.routine("Caller");
    let op = caller
        .record_operations
        .iter()
        .find(|o| o.op == "Rename")
        .expect("L2: Rename is a record op");
    let mut want = trigger_edge(caller, op, a.routine("OnRename"));
    want.resolution = Resolution::Resolved;
    assert_eq!(a.edges(&op.id), vec![want]);
    let c = &a.census;
    assert_eq!(
        (c.implicit_trigger_matched, c.implicit_trigger_unmatched),
        (1, 0),
        "{c:#?}"
    );
}

/// An `Insert` also fires a TableExtension's `OnInsert` (L3 gave the base
/// table's only). Both edges are emitted, sorted by `to`.
#[test]
fn table_extension_trigger_is_emitted_beyond_l3() {
    let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n\n    trigger OnInsert()\n    begin\n    end;\n}\n";
    let ext = "tableextension 50110 \"TExt\" extends \"T\"\n{\n    trigger OnInsert()\n    begin\n    end;\n}\n";
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        R: Record \"T\";\n    begin\n        R.Insert(true);\n    end;\n}\n";
    let a = adapt(
        &[("src/t.al", table), ("src/e.al", ext), ("src/w.al", cu)],
        None,
    );
    let caller = a.routine("Caller");
    let op = &caller.record_operations[0];
    let base = a.routines_in("T", "OnInsert");
    let extension = a.routines_in("TExt", "OnInsert");
    assert_eq!((base.len(), extension.len()), (1, 1));
    let mut want = vec![
        trigger_edge(caller, op, base[0]),
        trigger_edge(caller, op, extension[0]),
    ];
    want.sort_by(|x, y| x.one().cmp(&y.one()));
    assert_eq!(a.edges(&op.id), want);
}

/// Row "ImplicitTrigger to dependency": a record op on a dependency
/// table → no trigger edge, but (S3.6) the trigger it reaches keeps its
/// identity and body state in `external_targets`, under the operation's id.
/// ENG-16: the table is loaded from symbols only, whose listing is not
/// exhaustive (an extension's trigger, one the symbols leave out), so the op
/// also has the open record edge (`open_record_edge`): unknown, never `no`.
#[test]
fn implicit_trigger_to_dependency_has_no_edge() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        C: Record Customer;\n    begin\n        C.Insert(true);\n    end;\n}\n";
    let a = adapt(&[("src/w.al", cu)], Some(DEP_SYMBOLS));
    let caller = a.routine("Caller");
    let op = &caller.record_operations[0];
    assert_eq!(op.op, "Insert");
    assert_eq!(
        a.edges(&op.id),
        vec![open_record_edge(RoutineIx::of(0), caller, op, &op.id)]
    );
    assert_eq!(a.census.adapter_program_trigger_ops, 1, "{:#?}", a.census);
    assert_eq!(a.census.adapter_routes_dropped, 0, "{:#?}", a.census);
    assert_eq!(
        a.census.adapter_trigger_dependency_routes, 1,
        "{:#?}",
        a.census
    );
    let targets: Vec<_> = a
        .calls
        .external_targets
        .iter()
        .filter(|t| t.callsite_id == op.id)
        .collect();
    assert_eq!(targets.len(), 1, "{targets:?}");
    assert!(
        targets[0].target.ends_with("::oninsert/0"),
        "{}",
        targets[0].target
    );
    assert_eq!(
        targets[0].body,
        Some(crate::program::registry::BodyState::Bodyless)
    );
}

/// S9.0c: a zero-argument call may drop its `()` inside an expression too
/// (`if IsOn then`). The resolver keeps it as a call; the body walk takes the
/// same read as a call site, so the adapter joins it rather than losing it as
/// a `program_only_site`. The variable read `B` stays a read.
#[test]
fn parenless_call_in_an_expression_reaches_the_model() {
    let cu = "codeunit 50120 \"P\"
{
    procedure IsOn(): Boolean
    begin
        exit(true);
    end;

    procedure Caller()
    var
        B: Boolean;
    begin
        if IsOn then;
        B := IsOn;
        if B then;
    end;
}
";
    let a = adapt(&[("src/p.al", cu)], None);
    let sites: Vec<&str> = a
        .routine("Caller")
        .call_sites
        .iter()
        .map(|cs| cs.callee_text.as_str())
        .collect();
    assert_eq!(sites, vec!["IsOn", "IsOn"], "two parens-less calls, no `B`");
    let is_on = a.routine("IsOn").id.clone();
    for cs in &a.routine("Caller").call_sites {
        let edges = a.edges(&cs.id);
        let to: Vec<Option<&str>> = edges.iter().map(CallEdge::one).collect();
        assert_eq!(to, vec![Some(is_on.as_str())], "{}", cs.id);
    }
    assert_eq!(a.census.program_only_site, 0, "{:#?}", a.census);
}

/// S9.0c: a call inside a ternary or an `in` list is a body call site as well
/// as a program edge, so the adapter joins it.
#[test]
fn calls_inside_a_ternary_reach_the_model() {
    let cu = "codeunit 50121 \"Q\"
{
    procedure F(): Boolean
    begin
    end;

    procedure A(): Integer
    begin
    end;

    procedure Caller()
    var
        X: Integer;
    begin
        X := F() ? A() : 0;
        if X in [A()] then;
    end;
}
";
    let a = adapt(&[("src/q.al", cu)], None);
    let mut sites: Vec<&str> = a
        .routine("Caller")
        .call_sites
        .iter()
        .map(|cs| cs.callee_text.as_str())
        .collect();
    sites.sort_unstable();
    assert_eq!(sites, vec!["A", "A", "F"]);
    assert_eq!(a.census.program_only_site, 0, "{:#?}", a.census);
}

/// S3.5 (was ruling 1): a bare implicit-`Rec` record op is a record op to
/// the program engine too, and takes its trigger edge from it. It passes
/// `true`: an argless write fires no trigger (measured on BC 28).
#[test]
fn bare_record_op_takes_the_program_trigger_edge() {
    let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n    trigger OnModify()\n    begin\n    end;\n\n    procedure P()\n    begin\n        Modify(true);\n    end;\n}\n";
    let a = adapt(&[("src/t.al", table)], None);
    let p = a.routine("P");
    let op = &p.record_operations[0];
    let want = vec![trigger_edge(p, op, a.routine("OnModify"))];
    assert_eq!(a.edges(&op.id), want);
    assert_eq!(a.census.adapter_program_trigger_ops, 1, "{:#?}", a.census);
    assert_eq!(a.census.adapter_l3_trigger_ops, 0, "{:#?}", a.census);
}

/// S3.6, precondition by assignment: the resolver makes no call edge with
/// two routes outside an interface or overload set, so one is built by
/// giving `Foo()`'s exact edge a second route to `Bar`. The adapter keeps
/// both as an ambiguous candidate set; it used to keep the first only.
#[test]
fn multi_route_call_keeps_every_route() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Foo()\n    begin\n    end;\n\n    procedure Bar()\n    begin\n    end;\n\n    procedure Caller()\n    begin\n        Foo();\n    end;\n}\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"b3b3b3b3-0000-0000-0000-000000000003","name":"B3 Adapter","publisher":"T","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/w.al"), cu).unwrap();
    let (ctx, mut report, l3) = build_models(dir.path()).unwrap();
    let bar = ctx
        .graph
        .routines
        .iter()
        .find(|n| n.id.name_lc == "bar")
        .unwrap()
        .id
        .clone();
    let ce = report
        .edges
        .iter_mut()
        .find(|ce| ce.edge.from.name_lc == "caller" && ce.edge.kind == EdgeKind::Call)
        .unwrap();
    assert_eq!(ce.edge.shape, DispatchShape::Exact, "precondition");
    let mut second = ce.edge.routes[0].clone();
    second.target = RouteTarget::Routine(bar);
    ce.edge.routes.push(second);

    let (calls, census) = resolved_calls_from_program(report.edge_view(), &ctx, &l3, true);
    let ws = &l3.workspace;
    let caller = ws.routines.iter().find(|r| r.name == "Caller").unwrap();
    let id_of = |n: &str| ws.routines.iter().find(|r| r.name == n).unwrap().id.clone();
    let got = at(&calls, &caller.call_sites[0].id);
    assert_eq!(got.len(), 1, "{got:#?}");
    assert_eq!(got[0].resolution, Resolution::Ambiguous);
    let mut ids = vec![id_of("Foo"), id_of("Bar")];
    ids.sort();
    let why = OpenChoice::Other;
    assert_eq!(got[0].target, CallTarget::OneOf { ids, why });
    assert_eq!(census.adapter_multi_route_sites, 1, "{census:#?}");
}

/// ENG-708's census of `Caller`'s `Foo()` call, its exact edge given, by assignment, a route to
/// `Bar`, then `platforms` platform-method routes (`Text::strlen`, `Text::strpos`, ...), then
/// `cond` on every route: (two-reading sites, platform routes, multi-route sites, routes dropped,
/// the call's resolution).
fn two_reading_census(
    platforms: usize,
    cond: crate::program::resolve::edge::Condition,
) -> (usize, usize, usize, usize, Resolution) {
    use crate::program::resolve::edge::{BuiltinId, Evidence, Witness};
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Foo()\n    begin\n    end;\n\n    procedure Bar()\n    begin\n    end;\n\n    procedure Caller()\n    begin\n        Foo();\n    end;\n}\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id":"b3b3b3b3-0000-0000-0000-000000000708","name":"B3 Adapter 708","publisher":"T","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/w.al"), cu).unwrap();
    let (ctx, mut report, l3) = build_models(dir.path()).unwrap();
    let bar = ctx
        .graph
        .routines
        .iter()
        .find(|n| n.id.name_lc == "bar")
        .unwrap()
        .id
        .clone();
    let ce = report
        .edges
        .iter_mut()
        .find(|ce| ce.edge.from.name_lc == "caller" && ce.edge.kind == EdgeKind::Call)
        .unwrap();
    assert_eq!(ce.edge.shape, DispatchShape::Exact, "precondition");
    let mut second = ce.edge.routes[0].clone();
    second.target = RouteTarget::Routine(bar);
    ce.edge.routes.push(second);
    for name in ["Text::strlen", "Text::strpos"].into_iter().take(platforms) {
        let id = BuiltinId(name.into());
        ce.edge.routes.push(crate::program::resolve::edge::Route {
            target: RouteTarget::Builtin(id.clone()),
            evidence: Evidence::Catalog,
            conditions: vec![],
            witness: Witness::CatalogEntry {
                id,
                catalog_version: "test".into(),
            },
            receiver_tier: None,
        });
    }
    for r in &mut ce.edge.routes {
        r.conditions.push(cond);
    }

    let (calls, c) = resolved_calls_from_program(report.edge_view(), &ctx, &l3, true);
    let ws = &l3.workspace;
    let caller = ws.routines.iter().find(|r| r.name == "Caller").unwrap();
    let got = at(&calls, &caller.call_sites[0].id);
    assert_eq!(got.len(), 1, "{got:#?}");
    (
        c.adapter_two_reading_sites,
        c.adapter_two_reading_platform_routes,
        c.adapter_multi_route_sites,
        c.adapter_routes_dropped,
        got[0].resolution,
    )
}

/// ENG-708: a two-reading edge (ENG-707's `mark_two_readings`) converts as the ambiguous candidate
/// set of its routines, as by design: the census counts the site and its platform route apart,
/// outside `losses()`. Only the shapes `mark_two_readings` makes count so; any other conditional
/// multi-route edge stays a loss (orchestrator; review r1, Opus P2, sol P3):
/// - `SomeBuilds`, two routines + the platform method (ENG-651/659's pair): two-reading;
/// - `SomeBuilds`, two routines only (ENG-659's own extension beside its base): two-reading;
/// - `AmbiguousDispatch`, two routines + the platform method (ENG-173/707, the argument types
///   decide): two-reading;
/// - `AmbiguousDispatch`, two routines only (a table's own overload set made Exact by the record
///   rule, no platform route): a loss (`adapter_multi_route_sites`);
/// - `ManualBinding`, two routines + the platform method (not the mark, though no route fires by
///   default): a loss, and its platform route `adapter_routes_dropped`;
/// - `SomeBuilds`, two routines + two platform methods (no producer makes it): a loss, both
///   platform routes dropped (review r2, Opus P3-1).
///
/// No row for a dependency procedure (`AbiSymbol`) beside the platform method: `record_target`
/// keeps it (`adapter_ambiguous_dependency_candidates`) before either new counter is read. None
/// for a non-`Exact` or one-route edge: the branch is entered only for an `Exact` edge with more
/// than one route, so `two_reading`'s own shape and count tests cannot change a census.
///
/// Discrimination (2026-12-18): keying the test on "no route fires by default" fails the
/// `ManualBinding` row; accepting `AmbiguousDispatch` with no platform route fails the overload
/// row; counting the platform route as dropped fails the first and third rows; dropping the
/// `SomeBuilds` arm's limit of one platform route fails the last row.
#[test]
fn only_a_two_reading_call_is_no_adapter_loss() {
    use crate::program::resolve::edge::Condition::{AmbiguousDispatch, ManualBinding, SomeBuilds};
    let rows = [
        (1, SomeBuilds),
        (0, SomeBuilds),
        (1, AmbiguousDispatch),
        (0, AmbiguousDispatch),
        (1, ManualBinding),
        (2, SomeBuilds),
    ];
    let got: Vec<_> = rows
        .iter()
        .map(|&(p, c)| two_reading_census(p, c))
        .collect();
    let amb = Resolution::Ambiguous;
    assert_eq!(
        got,
        vec![
            (1, 1, 0, 0, amb),
            (1, 0, 0, 0, amb),
            (1, 1, 0, 0, amb),
            (0, 0, 1, 0, amb),
            (0, 0, 1, 1, amb),
            (0, 0, 1, 2, amb),
        ],
        "(two_reading_sites, platform_routes, multi_route_sites, routes_dropped, resolution)"
    );
}

/// S3.5, precondition by assignment: the op is given a key no expression has
/// (#160 §5.3: `u32::MAX - e` for the record op AND its own operation site, one
/// key kept shared; it used to move the op's anchor, which no longer unpairs
/// it), so it pairs with no program edge. It used to keep L3's own trigger
/// edge; it now gets none.
#[test]
fn unmatched_record_op_gets_no_l3_trigger_edge() {
    let table = "table 50100 \"T\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n    }\n    trigger OnModify()\n    begin\n    end;\n\n    procedure P()\n    begin\n        Modify();\n    end;\n}\n";
    let a = adapt_with(&[("src/t.al", table)], None, |ws| {
        let r = ws.routines.iter_mut().find(|r| r.name == "P").unwrap();
        unkey(&mut r.site_exprs.record_ops);
        unkey(&mut r.site_exprs.op_sites);
    });
    let op = &a.routine("P").record_operations[0];
    assert_eq!(a.edges(&op.id), vec![]);
    assert_eq!(a.census.adapter_l3_trigger_ops, 1, "{:#?}", a.census);
    assert_eq!(a.census.adapter_program_trigger_ops, 0, "{:#?}", a.census);
}

/// Ruling 2 as replaced by engine-switch S3.1, precondition by assignment:
/// the model site is given a key no expression has (#160 §5.3: `u32::MAX - e`;
/// it used to move the site's anchor), so it pairs with no program edge. It
/// used to keep L3's own (resolved) edge; it is now one honest
/// `Unknown(NoProgramSite)` edge.
#[test]
fn unmatched_site_is_unknown_not_l3() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Foo()\n    begin\n    end;\n\n    procedure Caller()\n    begin\n        Foo();\n    end;\n}\n";
    let a = adapt_with(&[("src/w.al", cu)], None, |ws| {
        let r = ws.routines.iter_mut().find(|r| r.name == "Caller").unwrap();
        unkey(&mut r.site_exprs.calls);
    });
    let cs = a.site("Caller", "Foo");
    let got = a.edges(&cs.id);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].one(), None);
    assert_eq!(
        got[0].resolution,
        Resolution::Unknown(ModelReason::NoProgramSite)
    );
    assert_eq!(a.census.adapter_l3_fallback_sites, 1, "{:#?}", a.census);
    assert_eq!(a.census.adapter_program_sites, 0, "{:#?}", a.census);
}

/// Ruling 5: the adapter emits edges in the legacy resolver's order: call
/// sites in routine order (each routine's in source order), then the trigger
/// edges in routine/op order. Stated directly since engine-switch S9.6 (it was
/// a comparison with L3's `resolve_calls`).
#[test]
fn edge_order_is_call_sites_then_triggers() {
    let cu = "codeunit 50101 \"W\"\n{\n    procedure Foo(var R: Record \"T\"; I: Integer)\n    begin\n        R.Insert(true);\n    end;\n\n    procedure Caller()\n    var\n        R: Record \"T\";\n    begin\n        R.Modify(true);\n        Foo(R, 1);\n        Message('x');\n        Foo(R, 2);\n    end;\n}\n";
    let a = adapt(&[("src/t.al", TABLE), ("src/w.al", cu)], None);
    let name = |id: &str| {
        a.ws.routines
            .iter()
            .find(|r| r.id == id)
            .map_or("?", |r| r.name.as_str())
    };
    let got: Vec<(&str, Option<&str>)> = a
        .calls
        .kept_edges()
        .iter()
        .map(|e| (name(&e.from), e.one().map(name)))
        .collect();
    assert_eq!(
        got,
        vec![
            ("Caller", Some("Foo")),
            ("Caller", None),
            ("Caller", Some("Foo")),
            ("Foo", Some("OnInsert")),
            ("Caller", Some("OnModify")),
        ]
    );
    let sites: Vec<&str> = a
        .routine("Caller")
        .call_sites
        .iter()
        .map(|cs| cs.id.as_str())
        .collect();
    let edge_sites: Vec<&str> = a.calls.kept_edges()[..3]
        .iter()
        .map(|e| e.callsite_id.as_str())
        .collect();
    assert_eq!(edge_sites, sites, "call-site edges in source order");
}

/// T2 (#160 §5.2, 10A-2): a cross-app model with a source-bearing dependency
/// loses nothing. Hand-stated: the workspace calls `DepA`, which calls `DepB`
/// (both demanded); `DepUnused` also calls `DepB` but nothing reaches it, so the
/// model holds no row for it while the program resolved its body. Its edge is
/// not a lost site.
#[test]
fn cross_app_census_has_no_losses_with_a_dependency_body() {
    let dep_src = "codeunit 60010 \"Dep Cu\"\n{\n    procedure DepA()\n    begin\n        DepB();\n    end;\n\n    procedure DepB()\n    begin\n    end;\n\n    procedure DepUnused()\n    begin\n        DepB();\n    end;\n}\n";
    let symbols = r#"{"Codeunits":[{"Id":60010,"Name":"Dep Cu","Methods":[{"Name":"DepA","Parameters":[]},{"Name":"DepB","Parameters":[]},{"Name":"DepUnused","Parameters":[]}]}]}"#;
    let ws_src = "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        D: Codeunit \"Dep Cu\";\n    begin\n        D.DepA();\n    end;\n}\n";
    let dir = tempfile::tempdir().unwrap();
    write_workspace(
        dir.path(),
        &[("src/w.al", ws_src)],
        Some((symbols, &[("src/DepCu.Codeunit.al", dep_src)])),
    );
    let a = cross_app_assemble(
        &crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default()),
        false,
    )
    .expect("cross-app build");
    let dep_rows: Vec<&str> = a
        .rows
        .workspace
        .routines
        .iter()
        .filter(|r| r.app_guid.eq_ignore_ascii_case(DEP_GUID))
        .map(|r| r.name.as_str())
        .collect();
    assert!(
        dep_rows.contains(&"DepA") && dep_rows.contains(&"DepB"),
        "precondition (a): DepA and DepB are demanded rows: {dep_rows:?}"
    );
    assert!(
        !dep_rows.contains(&"DepUnused"),
        "precondition (b): DepUnused is not demanded: {dep_rows:?}"
    );
    let unused: Vec<&ClassifiedEdge> = a
        .program
        .body()
        .all_edges()
        .filter(|ce| {
            ce.obligation_kind() == crate::program::resolve::full::ObligationKind::CallSite
                && &*ce.edge.from.name_lc == "depunused"
        })
        .collect();
    assert_eq!(
        unused.len(),
        1,
        "precondition (b): DepUnused's DepB() is a program edge"
    );
    assert_eq!(
        unused[0].edge.kind,
        EdgeKind::Call,
        "precondition (b): an ordinary call"
    );
    drop(a);

    let census = adapter_census_for_workspace_cross_app(dir.path()).unwrap();
    // The loss gate first, so a mis-paired site is reported by name.
    assert_eq!(census.losses(), vec![], "{census:#?}");
    assert_eq!(
        census.matched, 2,
        "Caller's D.DepA() and DepA's DepB() are matched: {census:#?}"
    );
}

/// ENG-691: a workspace `Round(x)` whose only `GetDefaultRoundingPrecision` subscriber is in a
/// source dependency. The single-app model holds no dependency body, so the subscriber is outside
/// it: no edge and no loss, counted in `adapter_platform_event_dependency_routes` (CDO's 318 such
/// routes, all System Application subscribers, failed the CDO loss gate). The cross-app model
/// holds the subscriber, so its route converts and nothing is counted.
///
/// Discrimination (2026-12-19): counting the outside subscriber as `adapter_routes_dropped`
/// again fails it (`losses`: `[("adapter_routes_dropped", 1)]`); restored, it passes.
#[test]
fn a_dependency_platform_event_subscriber_is_no_adapter_loss() {
    let dep_src = "codeunit 2000000004 \"UI Helper Triggers\"\n{\n    [BusinessEvent(false)]\n    procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n    end;\n}\n";
    let dep_subs = "codeunit 60020 \"Dep Subs\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"UI Helper Triggers\", 'GetDefaultRoundingPrecision', '', false, false)]\n    local procedure OnGetPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n        AmountRoundingPrecision := 0.01;\n    end;\n}\n";
    let symbols = r#"{"Codeunits":[{"Id":2000000004,"Name":"UI Helper Triggers","Methods":[{"Name":"GetDefaultRoundingPrecision","Parameters":[{"Name":"AmountRoundingPrecision","IsVar":true,"TypeDefinition":{"Name":"Decimal"}}]}]},{"Id":60020,"Name":"Dep Subs","Methods":[]}]}"#;
    let ws_src = "codeunit 50101 \"W\"\n{\n    procedure Caller(): Decimal\n    begin\n        exit(Round(1.5));\n    end;\n}\n";
    let dir = tempfile::tempdir().unwrap();
    write_workspace(
        dir.path(),
        &[("src/w.al", ws_src)],
        Some((
            symbols,
            &[
                ("src/UiHelper.Codeunit.al", dep_src),
                ("src/DepSubs.Codeunit.al", dep_subs),
            ],
        )),
    );
    let census = adapter_census_for_workspace(dir.path()).unwrap();
    assert_eq!(census.losses(), vec![], "{census:#?}");
    assert_eq!(
        census.adapter_platform_event_dependency_routes, 1,
        "precondition: the Round site's route reaches the dependency subscriber: {census:#?}"
    );
    let cross = adapter_census_for_workspace_cross_app(dir.path()).unwrap();
    assert_eq!(cross.losses(), vec![], "{cross:#?}");
}

/// ENG-691, the other side of [`a_dependency_platform_event_subscriber_is_no_adapter_loss`]: a
/// WORKSPACE subscriber the model lacks (precondition by assignment: its `j2_row` entry removed)
/// is a loss, one `adapter_routes_dropped`, never the dependency counter.
///
/// Discrimination (2026-12-19): counting `MissingFromModel` as a dependency route fails it
/// (`adapter_routes_dropped`: `left: 0, right: 1`); restored, it passes.
#[test]
fn a_workspace_platform_event_subscriber_missing_from_the_model_is_a_loss() {
    let platform = "codeunit 2000000004 \"UI Helper Triggers\"\n{\n    [BusinessEvent(false)]\n    procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n    end;\n}\n";
    let subs = "codeunit 50692 \"R Subs\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"UI Helper Triggers\", 'GetDefaultRoundingPrecision', '', false, false)]\n    local procedure OnGetPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n        AmountRoundingPrecision := 0.01;\n    end;\n}\n";
    let caller = "codeunit 50101 \"W\"\n{\n    procedure Caller(): Decimal\n    begin\n        exit(Round(1.5));\n    end;\n}\n";
    let a = adapt_rows_with(
        &[
            ("src/p.al", platform),
            ("src/s.al", subs),
            ("src/w.al", caller),
        ],
        None,
        |rows, ctx| {
            let sub: Vec<RoutineNodeId> = ctx
                .graph()
                .routines
                .iter()
                .filter(|r| {
                    r.id.object.app == ctx.primary_app_ref && &*r.id.name_lc == "ongetprecision"
                })
                .map(|r| r.id.clone())
                .collect();
            assert_eq!(sub.len(), 1, "precondition: one workspace subscriber");
            assert!(
                rows.row_nodes.j2_row.remove(&sub[0]).is_some(),
                "precondition: the subscriber had a model row"
            );
        },
    );
    let c = &a.census;
    assert_eq!(c.adapter_routes_dropped, 1, "{c:#?}");
    assert_eq!(c.adapter_platform_event_dependency_routes, 0, "{c:#?}");
}

/// A one-shot build frees each dependency tree once the rows are made, while the program
/// lives on, and gives the model of a build that keeps them (a session's): what is read of
/// the trees after the rows was read before them.
///
/// DISCRIMINATION (2026-12-26): `cross_app_assemble_from` not taking the trees
/// (`trees = None`) fails the count of live trees; `TreeReads::of` without the inventory
/// panics in `dep_bodies`; `set_model_ids` not sorting the subscribers fails `is_sorted`.
#[test]
fn a_build_that_frees_its_trees_gives_the_model_of_one_that_keeps_them() {
    use crate::program::model::table_events::Presence;
    let ws =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/table-events/ws");
    let inputs = crate::program::inputs::WorkspaceInputs::read(&ws, &Default::default());
    let needs = AssemblyNeeds {
        table_events: true,
        ..AssemblyNeeds::BASE
    };
    let build = |keep_trees: bool| {
        let program = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).expect("program");
        let units = program.body().ctx.dep_bodies().expect("a FULL build");
        let trees: Vec<_> = (units.iter().flat_map(|u| &u.files))
            .map(|f| std::sync::Arc::downgrade(&f.file))
            .collect();
        assert!(!trees.is_empty(), "precondition: a dependency with source");
        let a = cross_app_assemble_from(Ok(program), &inputs, false, needs, None, keep_trees)
            .expect("rows");
        let alive = trees.iter().filter(|t| t.strong_count() > 0).count();
        assert_eq!(alive, if keep_trees { trees.len() } else { 0 });
        let (abi, demand) = (Some(&a.abi_rows), Some(&a.demand));
        attach_program_calls_with(a.rows, a.program, abi, demand, None, a.read).0
    };
    let (kept, freed) = (build(true), build(false));
    let subs = &kept.events.tables().subscribers;
    assert!(
        subs.iter()
            .any(|s| !s.subscriber.workspace && s.presence == Presence::Yes),
        "precondition: a dependency's subscriber, judged from its tree: {subs:?}"
    );
    assert_eq!(kept.events.tables(), freed.events.tables());
    let text = |m: &crate::program::model::workspace::Model| {
        let (rows, edges) = (&m.workspace, m.calls.kept_edges());
        format!("{:?}{edges:?}{rows:?}", m.events)
    };
    assert_eq!(text(&kept), text(&freed));
    // Read before the rows, each routine still got its own row's id, and the lists their order.
    assert!(subs.is_sorted(), "{subs:?}");
    let with_row: Vec<_> = (subs.iter())
        .filter_map(|s| Some((&s.subscriber, s.subscriber.model_id.as_ref()?)))
        .collect();
    assert!(with_row.len() > 1, "precondition: {subs:?}");
    for (at, id) in with_row {
        let row = kept.workspace.routines.iter().find(|r| r.id == *id);
        let name = &row.unwrap_or_else(|| panic!("no row {id}")).name;
        assert!(at.routine.ends_with(&format!("::{name}")), "{at:?}: {name}");
    }
}

/// T4b (#160 §5.4): two source-bearing dependencies each hold `src/Main.al`
/// with IDENTICAL text (so identical `ExprId`s), each calling its own
/// `Helper()`. The two files get two `FileIx`, and each app's site pairs with
/// its own app's edge, by its own app's key.
#[test]
fn two_apps_same_path_same_expr_pair_within_their_app() {
    let main = "codeunit 60020 \"Main X\"\n{\n    procedure Work()\n    begin\n        Helper();\n    end;\n\n    procedure Helper()\n    begin\n    end;\n}\n";
    let apps = [
        (
            "dddddddd-b3b3-0000-0000-0000000004b1",
            "T4b One",
            60021,
            "Entry One",
        ),
        (
            "dddddddd-b3b3-0000-0000-0000000004b2",
            "T4b Two",
            60031,
            "Entry Two",
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let deps: Vec<String> = apps
        .iter()
        .map(|(g, n, ..)| {
            format!(r#"{{"id":"{g}","name":"{n}","publisher":"Microsoft","version":"28.0.0.0"}}"#)
        })
        .collect();
    std::fs::write(
        dir.path().join("app.json"),
        format!(
            r#"{{"id":"b3b3b3b3-0000-0000-0000-0000000004b0","name":"T4b Ws","publisher":"T","version":"1.0.0.0","dependencies":[{}]}}"#,
            deps.join(",")
        ),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/W.al"),
        "codeunit 50101 \"W\"\n{\n    procedure Caller()\n    var\n        A: Codeunit \"Entry One\";\n        B: Codeunit \"Entry Two\";\n    begin\n        A.Go();\n        B.Go();\n    end;\n}\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join(".alpackages")).unwrap();
    for (guid, name, entry_id, entry) in apps {
        let symbols = format!(
            r#"{{"Codeunits":[{{"Id":60020,"Name":"Main X","Methods":[{{"Name":"Work","Parameters":[]}},{{"Name":"Helper","Parameters":[]}}]}},{{"Id":{entry_id},"Name":"{entry}","Methods":[{{"Name":"Go","Parameters":[]}}]}}]}}"#
        );
        let entry_src = format!(
            "codeunit {entry_id} \"{entry}\"\n{{\n    procedure Go()\n    var\n        M: Codeunit \"Main X\";\n    begin\n        M.Work();\n    end;\n}}\n"
        );
        let manifest = test_apps::manifest_xml(guid, name);
        let app = test_apps::build_app(&[
            ("NavxManifest.xml", manifest.as_bytes()),
            ("SymbolReference.json", symbols.as_bytes()),
            ("src/Main.al", main.as_bytes()),
            ("src/Entry.al", entry_src.as_bytes()),
        ]);
        std::fs::write(
            dir.path()
                .join(format!(".alpackages/Microsoft_{name}_28.4.app")),
            app,
        )
        .unwrap();
    }
    let a = cross_app_assemble(
        &crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default()),
        false,
    )
    .expect("cross-app build");
    let body = a.program.body();
    let ctx = &body.ctx;
    let mut sides = Vec::new();
    for (guid, ..) in apps {
        let unit = ctx
            .dep_bodies()
            .unwrap_or_default()
            .iter()
            .find(|u| u.app.guid.eq_ignore_ascii_case(guid))
            .unwrap_or_else(|| panic!("precondition: {guid} is a source-bearing dependency"));
        let app = ctx.graph().apps.find(&unit.app).unwrap();
        let main_file = unit
            .files
            .iter()
            .find(|f| f.virtual_path.ends_with("Main.al"))
            .expect("precondition: the app holds Main.al");
        let file = ctx
            .file_ix(app, &main_file.virtual_path)
            .expect("precondition: Main.al has a FileIx");
        let runs: Vec<usize> = a
            .rows
            .workspace
            .routines
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name == "Work" && r.app_guid.eq_ignore_ascii_case(guid))
            .map(|(ri, _)| ri)
            .collect();
        assert_eq!(
            runs.len(),
            1,
            "precondition: one Work row in {guid}; rows: {:?}",
            a.rows
                .workspace
                .routines
                .iter()
                .map(|r| (&r.app_guid, &r.name))
                .collect::<Vec<_>>()
        );
        sides.push((app, file, main_file.virtual_path.clone(), runs[0]));
    }
    assert_eq!(sides[0].2, sides[1].2, "precondition: one virtual path");
    assert_ne!(sides[0].1, sides[1].1, "precondition: two FileIx");
    let (r0, r1) = (
        &a.rows.workspace.routines[sides[0].3],
        &a.rows.workspace.routines[sides[1].3],
    );
    assert_eq!(
        r0.site_exprs.calls, r1.site_exprs.calls,
        "precondition: identical text gives identical ExprIds"
    );
    let pairs = accepted_call_pairs(body.edge_view(), ctx, &a.rows, Some(&a.demand.routines));
    for (app, file, _, ri) in &sides {
        let ce = pairs
            .get(&(*ri, 0))
            .unwrap_or_else(|| panic!("{app:?}: Work's Helper() pairs"));
        assert_eq!(
            ce.edge.from.object.app, *app,
            "pairs with its own app's edge"
        );
        assert_eq!(
            ce.site.map(|s| s.at.file),
            Some(*file),
            "{app:?}: the pair's program key names this app's Main.al"
        );
    }
}

/// ENG-706: the write-transaction query fact (`PCallSite::write_txn_query`, read by
/// `pending_writes` as a commit guard) only for a call whose platform route fires by default. A
/// bare `IsInWriteTransaction()` beside a maybe-absent own procedure of the name (two readings)
/// gets none; the same call with no own procedure does. `pending_writes` declines the
/// two-reading guard on its own today too (its condition call converts as ambiguous), so the
/// CLI row cannot fail on this guard: this pins the fact itself.
///
/// Discrimination (2026-12-18): the fact read from every route (no `fires_by_default`) fails the
/// first row (`true`); restored, passes.
#[test]
fn a_two_reading_is_in_write_transaction_is_no_write_txn_query() {
    let flag = |own: &str| -> bool {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            r#"{"id":"b3b3b3b3-0000-0000-0000-000000000706","name":"B3 Adapter 706","publisher":"T","version":"1.0.0.0"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let cu = format!(
            "#define OTHER\ncodeunit 50106 \"W\"\n{{\n{own}\n    procedure Caller()\n    begin\n#if not FEATURE\n        if IsInWriteTransaction() then\n            Commit();\n#endif\n    end;\n}}\n"
        );
        std::fs::write(dir.path().join("src/w.al"), cu).unwrap();
        let inputs = crate::program::inputs::WorkspaceInputs::read(dir.path(), &Default::default());
        let m = assemble_and_resolve_workspace_program(
            &inputs,
            false,
            crate::program::model::workspace::AssemblyNeeds::BASE,
        )
        .expect("a model");
        let caller = m
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Caller")
            .expect("precondition: Caller");
        // Review r2 (Opus P3-2): the `IsInWriteTransaction` site itself, not the `Commit` beside it.
        let site = caller
            .call_sites
            .iter()
            .find(|c| al_syntax::eq_fold_identifier(&c.callee_text, "IsInWriteTransaction"))
            .unwrap_or_else(|| panic!("precondition: the call site: {:?}", caller.call_sites));
        site.write_txn_query
    };
    let maybe_absent =
        "#if FEATURE\n    procedure IsInWriteTransaction(): Boolean\n    begin\n    end;\n#endif";
    assert_eq!(
        (flag(maybe_absent), flag("")),
        (false, true),
        "(own procedure maybe absent, none)"
    );
}
