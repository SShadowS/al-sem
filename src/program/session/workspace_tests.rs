//! T-incr (model), T-loc, T-refine, T-demand-transitive, T-methodid, T-world
//! (context-server design §11, stage 4): after every edit, the session's
//! program and model equal a cold build of the edited workspace.
//!
//! Each test writes a workspace with a source-bearing dependency (so the
//! dependency bodies are resolved), refreshes a session, then states an edit by
//! assignment, refreshes again, and compares the session's program (every edge
//! with its witnesses, the site facts, the parens-less calls, the meta) and its
//! model (rows, calls, bindings, events, diagnostics, everything a consumer
//! reads) with `ResolvedProgram::build` and `assemble_and_resolve_cross_app_program`
//! over the same inputs, as text.

use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::program::model::program_calls::assemble_and_resolve_cross_app_program;

const WS_GUID: &str = "5e550000-0000-4000-8000-000000000001";
const DEP_GUID: &str = "5e550000-0000-4000-8000-0000000000de";

/// The dependency's embedded source: a library (`A`, `B` calling `C`), an
/// event the workspace subscribes to (raised by `Raise`), an interface and a
/// dependency caller dispatching over it (the workspace implements it).
const DEP_LIB: &str = "codeunit 70000 \"Dep Lib\"\n{\n    procedure A()\n    begin\n    end;\n\n    procedure B()\n    begin\n        C();\n    end;\n\n    local procedure C()\n    begin\n    end;\n\n    procedure Raise()\n    begin\n        OnDepEvent();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnDepEvent()\n    begin\n    end;\n}\n";
const DEP_I: &str = "interface \"Dep I\"\n{\n    procedure M();\n}\n";
const DEP_CALLER: &str = "codeunit 70001 \"Dep Caller\"\n{\n    procedure CallI(X: Interface \"Dep I\")\n    begin\n        X.M();\n    end;\n}\n";
const DEP_SYMBOLS: &str = r#"{"Codeunits":[{"Id":70000,"Name":"Dep Lib","Methods":[{"Name":"A","Id":1},{"Name":"B","Id":2},{"Name":"Raise","Id":3},{"Name":"OnDepEvent","Id":4}]},{"Id":70001,"Name":"Dep Caller","Methods":[{"Name":"CallI","Id":1}]}],"Interfaces":[{"Name":"Dep I","Methods":[{"Name":"M","Id":1}]}]}"#;

const CALLEE: &str = "codeunit 50100 \"Callee\"\n{\n    procedure P(X: Integer): Integer\n    begin\n        exit(X);\n    end;\n\n    procedure Q()\n    begin\n    end;\n}\n";
const CALLER: &str = "codeunit 50101 \"Caller\"\n{\n    procedure Go()\n    var\n        C: Codeunit \"Callee\";\n        D: Codeunit \"Dep Lib\";\n        N: Integer;\n    begin\n        N := C.P(1);\n        C.Q();\n        D.A();\n    end;\n}\n";
const SUB: &str = "codeunit 50102 \"Sub\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Lib\", 'OnDepEvent', '', false, false)]\n    local procedure Handle()\n    begin\n    end;\n}\n";
const IMPL: &str =
    "codeunit 50103 \"Impl\" implements \"Dep I\"\n{\n    procedure M()\n    begin\n    end;\n}\n";

/// A workspace on disk: `root/app.json`, `root/src/*.al`, and the dependency
/// package in `root/.alpackages`.
struct Ws {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Ws {
    fn new(files: &[(&str, &str)]) -> Ws {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("ws");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("app.json"),
            format!(
                r#"{{"id":"{WS_GUID}","name":"Session Ws","publisher":"probe","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep App","publisher":"Microsoft","version":"1.0.0.0"}}]}}"#
            ),
        )
        .unwrap();
        let ws = Ws { _dir: dir, root };
        ws.write_dep(&[("src/DepLib.Codeunit.al", DEP_LIB)]);
        for (name, text) in files {
            ws.write(name, text);
        }
        ws
    }

    /// The dependency package: `extra` sources beside the interface and its
    /// caller.
    fn write_dep(&self, lib: &[(&str, &str)]) {
        use crate::engine::deps::app_package_zip::test_apps;
        let manifest = test_apps::manifest_xml(DEP_GUID, "Dep App");
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("NavxManifest.xml", manifest.as_bytes()),
            ("SymbolReference.json", DEP_SYMBOLS.as_bytes()),
            ("src/DepI.Interface.al", DEP_I.as_bytes()),
            ("src/DepCaller.Codeunit.al", DEP_CALLER.as_bytes()),
        ];
        for (name, text) in lib {
            entries.push((name, text.as_bytes()));
        }
        let pk = self.root.join(".alpackages");
        std::fs::create_dir_all(&pk).unwrap();
        std::fs::write(
            pk.join("Microsoft_Dep App_1.0.0.0.app"),
            test_apps::build_app(&entries),
        )
        .unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join("src").join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    /// Replace exactly one occurrence of `old` in `name` (asserted: an edit
    /// that matched nothing would prove nothing).
    fn edit(&self, name: &str, old: &str, new: &str) {
        let text = self.read(name);
        assert_eq!(text.matches(old).count(), 1, "edit of {name}: {old:?}");
        self.write(name, &text.replacen(old, new, 1));
    }

    fn remove(&self, name: &str) {
        std::fs::remove_file(self.path(name)).unwrap();
    }

    fn inputs(&self) -> Arc<WorkspaceInputs> {
        WorkspaceInputs::read(&self.root, &Default::default())
    }
}

fn program_text(p: &ResolvedProgram) -> String {
    let mut s = String::new();
    write_program(p, &mut s).unwrap();
    s
}

/// The needs the refresh comparisons build with: the rules and (ENG-163) the
/// declared references, so a refresh of each is compared with a cold build.
const COMPARED: AssemblyNeeds = AssemblyNeeds {
    declared_refs: true,
    ..AssemblyNeeds::RULES
};

fn model_text(x: &CrossAppProgram) -> String {
    let mut s = String::new();
    write_model(x, &mut s).unwrap();
    s
}

/// The first line where two texts differ, with context, for a readable failure.
fn first_diff(a: &str, b: &str) -> String {
    for (i, (x, y)) in a.lines().zip(b.lines()).enumerate() {
        if x != y {
            return format!("line {i}:\n  session: {x}\n  cold:    {y}");
        }
    }
    format!(
        "one text is a prefix of the other ({} vs {} lines)",
        a.lines().count(),
        b.lines().count()
    )
}

/// One refresh, compared with a cold build of the same inputs at both levels.
/// Returns what the refresh did.
fn refresh_and_compare(s: &mut WorkspaceSession, ws: &Ws, what: &str) -> RefreshReport {
    refresh_compared(s, ws, what).0
}

/// [`refresh_and_compare`], with the session's model.
fn refresh_compared(
    s: &mut WorkspaceSession,
    ws: &Ws,
    what: &str,
) -> (RefreshReport, CrossAppProgram) {
    let inputs = ws.inputs();
    let program = s.refresh_program(&inputs).expect("session program");
    let report = s.last_report().cloned().expect("a report");
    let cold = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).expect("cold program");
    let (a, b) = (program_text(&program), program_text(&cold));
    assert!(
        a == b,
        "{what}: program differs from cold: {}",
        first_diff(&a, &b)
    );
    let model = compare_model(s, &inputs, Ok(program), COMPARED, what);
    (s.last_report().cloned().unwrap_or(report), model)
}

/// The session's model over `program` (its row cache in use), compared with
/// a cold model build of the same inputs, and returned.
fn compare_model(
    s: &mut WorkspaceSession,
    inputs: &Arc<WorkspaceInputs>,
    program: Result<ResolvedProgram, crate::program::resolve::full::ProgramBuildError>,
    needs: AssemblyNeeds,
    what: &str,
) -> CrossAppProgram {
    let model = s
        .refresh_model(program, inputs, false, needs)
        .unwrap_or_else(|e| panic!("{what}: session model: {e:?}"));
    let cold = assemble_and_resolve_cross_app_program(inputs, false, needs)
        .unwrap_or_else(|e| panic!("{what}: cold model: {e:?}"));
    let (a, b) = (model_text(&model), model_text(&cold));
    assert!(
        a == b,
        "{what}: model differs from cold: {}",
        first_diff(&a, &b)
    );
    model
}

/// What the last refresh's model assembly took from the row cache.
fn rows(r: &RefreshReport) -> RowCacheStats {
    r.rows.expect("the model was assembled through the session")
}

fn base_ws() -> Ws {
    Ws::new(&[
        ("Callee.Codeunit.al", CALLEE),
        ("Caller.Codeunit.al", CALLER),
        ("Sub.Codeunit.al", SUB),
        ("Impl.Codeunit.al", IMPL),
    ])
}

/// TLS-80: `model_fingerprint` (the refresh `--verify`'s comparison, now hashed
/// in parallel parts) is equal for two cold builds of one workspace and
/// differs when one field of one routine differs (a late field of the last
/// routine, which sits in the last chunk: tests hash 2 elements per chunk, so
/// the routines span several) or when one call edge differs.
///
/// DISCRIMINATIONS (2026-11-15): `model_fingerprint` hashing only each list's
/// name and length (the chunk hashes left out) -> the routine and edge changes
/// keep the fingerprint; the last chunk left out of each list (review TLS-80,
/// Fable and sol) -> the last routine's change keeps it. Both fail the test.
#[test]
fn model_fingerprint_sees_one_field_of_one_routine() {
    let ws = base_ws();
    let inputs = ws.inputs();
    let a = assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::BASE).unwrap();
    let mut b =
        assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::BASE).unwrap();
    assert!(
        a.resolved.workspace.routines.len() > 2 * FINGERPRINT_CHUNK,
        "precondition: the routines span more than two chunks ({})",
        a.resolved.workspace.routines.len()
    );
    let fp = model_fingerprint(&a);
    assert_eq!(
        fp,
        model_fingerprint(&b),
        "two cold builds of one workspace"
    );
    let last = b
        .resolved
        .workspace
        .routines
        .last_mut()
        .expect("precondition: routines");
    last.entry_temp_guard = Some(Box::new(crate::program::body::ir_walk::EntryTempGuard {
        receiver: "tls80".to_string(),
        end: (0, 0),
    }));
    assert_ne!(fp, model_fingerprint(&b), "one field of the last routine");

    let mut c =
        assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::BASE).unwrap();
    let calls = std::sync::Arc::make_mut(&mut c.resolved.calls).edges_mut();
    let edge = calls.first_mut().expect("precondition: call edges");
    let before = format!("{edge:?}");
    let n = calls.len();
    calls.swap(0, n - 1);
    assert!(
        calls.len() > 1 && format!("{:?}", calls[0]) != before,
        "precondition: the swap changed the first edge"
    );
    assert_ne!(fp, model_fingerprint(&c), "the call edges' order");

    // ENG-835: the store's coverage counts. The same edges and side tables, only the
    // coverage cut (nothing moved out), give another fingerprint. The dependency callers'
    // edges are dropped from the complete store first, so the cut moves none.
    let mut d =
        assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::BASE).unwrap();
    let primary = d
        .resolved
        .primary_app
        .as_ref()
        .expect("precondition: a primary app")
        .app_guid
        .clone();
    let (_, dependency_half) = (*d.resolved.calls)
        .clone()
        .cut(&primary, &d.resolved.workspace.routines);
    // The role rule's effect is not hidden by the drop below: the real cut moves the
    // dependency callers' edges out.
    assert!(
        !dependency_half.is_empty(),
        "the cut moves the dependency callers' edges"
    );
    let dependency: std::collections::HashSet<String> =
        dependency_half.iter().map(|e| format!("{e:?}")).collect();
    std::sync::Arc::make_mut(&mut d.resolved.calls)
        .edges_mut()
        .retain(|e| !dependency.contains(&format!("{e:?}")));
    let complete = model_fingerprint(&d);
    let (cut, moved) = (*d.resolved.calls)
        .clone()
        .cut(&primary, &d.resolved.workspace.routines);
    assert!(moved.is_empty(), "precondition: no edge moved out");
    d.resolved.calls = std::sync::Arc::new(cut);
    assert_ne!(complete, model_fingerprint(&d), "the calls' coverage");
}

/// TLS-81: the fingerprint (and `write_model`'s text) covers `ResolvedCalls`'
/// `background_starts` and `loaded_only_tables`: one more background start, or
/// one more loaded-only routine, changes it. (A field added later to any
/// struct `model_parts` reads does not compile until it is placed there: each
/// is destructured without `..`.)
///
/// DISCRIMINATIONS (2026-11-16): the starts' part emptied -> "one more
/// background start" fails; the loaded-only part printed as a constant ->
/// "one more loaded-only routine" fails; `loaded_only_tables` left out of
/// `model_parts`' destructure -> the build fails (E0027).
#[test]
fn model_fingerprint_sees_background_starts_and_loaded_only_tables() {
    use crate::program::model::calls::{BackgroundStart, StartedCodeunit};
    let ws = base_ws();
    let inputs = ws.inputs();
    let build =
        || assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::BASE).unwrap();
    let fp = model_fingerprint(&build());

    let mut b = build();
    let calls = std::sync::Arc::make_mut(&mut b.resolved.calls);
    let starts = std::sync::Arc::make_mut(&mut calls.background_starts);
    let n = starts.len();
    starts.insert(
        "tls81-site".into(),
        BackgroundStart {
            codeunit: StartedCodeunit::Literal("Codeunit TLS81".into()),
            on_failure: None,
        },
    );
    assert_eq!(starts.len(), n + 1, "precondition: a new start");
    assert_ne!(fp, model_fingerprint(&b), "one more background start");

    let mut c = build();
    let calls = std::sync::Arc::make_mut(&mut c.resolved.calls);
    assert!(
        std::sync::Arc::make_mut(&mut calls.loaded_only_tables).insert("tls81-routine".into()),
        "precondition: a new loaded-only routine"
    );
    assert_ne!(fp, model_fingerprint(&c), "one more loaded-only routine");

    // ENG-753: the apps whose internals a friend may call.
    let mut d = build();
    assert!(
        d.resolved.friended_apps.insert("eng753-app".into()),
        "precondition: a new friended app"
    );
    assert_ne!(fp, model_fingerprint(&d), "one more friended app");
}

const DR_TABLE: &str = "table 50170 \"SR Item\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Other; Code[20]) { }\n        field(3; Rel; Code[20]) { TableRelation = \"SR Item\".Code; }\n    }\n}\n";
const DR_PAGE: &str = "page 50171 \"SR Card\"\n{\n    SourceTable = \"SR Item\";\n    layout { area(Content) { field(C1; Rec.Code) { } } }\n}\n";
const DR_DEP_TABLE: &str = "table 70171 \"SR Dep\"\n{\n    fields\n    {\n        field(1; K; Code[20]) { TableRelation = \"SR Dep\".K; }\n    }\n}\n";

/// ENG-163 (review sol r1, finding 4): the declared rows stay ONE allocation
/// across refreshes. A refresh that changes nothing of a file hands the next
/// model the same `ModelDeclRows` (the row cache's), for a workspace object
/// and a source dependency's object alike; an edit to the page replaces only
/// the page's rows. Every model is held while the next is built, so a freed
/// address cannot be reused and pass for sharing.
///
/// DISCRIMINATION (2026-11-25): `CachedFile::rows_for` deep-copying every
/// reused object's rows into a fresh `Arc`: both modes fail at "an unrelated
/// edit shares every object's rows"; reverted, passes.
fn declared_rows_stay_shared_across_refreshes(mode: MemoryMode) {
    use std::collections::BTreeMap;
    let ws = Ws::new(&[
        ("Callee.Codeunit.al", CALLEE),
        ("SrItem.Table.al", DR_TABLE),
        ("SrCard.Page.al", DR_PAGE),
    ]);
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", DEP_LIB),
        ("src/SrDep.Table.al", DR_DEP_TABLE),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    let model = |s: &mut WorkspaceSession| {
        let inputs = ws.inputs();
        let program = s.refresh_program(&inputs);
        s.refresh_model(program, &inputs, false, COMPARED)
            .expect("session model")
    };
    let ptrs = |m: &CrossAppProgram| -> BTreeMap<String, usize> {
        m.resolved
            .workspace
            .objects
            .iter()
            .filter_map(|o| {
                let d = m.resolved.declared_of(o)?;
                Some((o.name.clone(), Arc::as_ptr(&d.rows) as usize))
            })
            .collect()
    };
    let m1 = model(&mut s);
    let p1 = ptrs(&m1);
    assert_eq!(
        p1.keys().collect::<Vec<_>>(),
        ["SR Card", "SR Dep", "SR Item"],
        "precondition: workspace and dependency objects carry rows"
    );
    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        exit(X);",
    );
    let m2 = model(&mut s);
    assert_eq!(
        ptrs(&m2),
        p1,
        "an unrelated edit shares every object's rows"
    );
    ws.edit("SrCard.Page.al", "Rec.Code", "Rec.Other");
    let m3 = model(&mut s);
    let p3 = ptrs(&m3);
    assert_ne!(
        p3["SR Card"], p1["SR Card"],
        "the edited page's rows are new"
    );
    assert_eq!(p3["SR Item"], p1["SR Item"], "the table's rows stay shared");
    assert_eq!(
        p3["SR Dep"], p1["SR Dep"],
        "the dependency's rows stay shared"
    );
    drop((m1, m2, m3));
}

/// ENG-163 speed fix: a model built without `declared_refs` holds none (every
/// object's `None` means "not built", the model says so), and one built with
/// it holds the page's, the table's and the dependency's. The rows themselves
/// are the same as before the fix: `cli_declared_refs` and the goldens read
/// them through the declaring commands.
#[test]
fn declared_refs_are_built_only_when_declared() {
    let ws = Ws::new(&[("SrItem.Table.al", DR_TABLE), ("SrCard.Page.al", DR_PAGE)]);
    let plain = assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::RULES)
        .expect("model");
    assert!(!plain.resolved.declared_filled());
    assert!(
        plain
            .resolved
            .workspace
            .objects
            .iter()
            .all(|o| o.declared_refs.is_none()),
        "a model that did not declare them builds none"
    );
    let declared =
        assemble_and_resolve_cross_app_program(&ws.inputs(), false, COMPARED).expect("model");
    assert!(declared.resolved.declared_filled());
    assert!(
        declared
            .resolved
            .workspace
            .objects
            .iter()
            .all(|o| o.declared_refs.is_none()),
        "the rows moved to `Model::declared`: none left on an object"
    );
    let m = &declared.resolved;
    let holders: Vec<&str> = m
        .workspace
        .objects
        .iter()
        .filter(|o| m.declared_of(o).is_some())
        .map(|o| o.name.as_str())
        .collect();
    assert_eq!(holders, ["SR Card", "SR Item"]);
}

/// Reading the declared references of a model that did not declare them
/// panics with the declaration's name, never answers "no references".
///
/// DISCRIMINATION P72 (2026-11-30): break: `query touches --field` stops
/// declaring `ViewNeeds::declared_refs`: `cli_declared_refs::review_r16_access`
/// fails (the CLI panics, exit 101); reverted, passes.
#[test]
#[should_panic(expected = "declared references not built: declare ViewNeeds::declared_refs")]
fn reading_undeclared_declared_refs_panics() {
    let ws = Ws::new(&[("SrItem.Table.al", DR_TABLE), ("SrCard.Page.al", DR_PAGE)]);
    let plain = assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::RULES)
        .expect("model");
    let _ = crate::engine::l4::declared_refs::census(&plain.resolved);
}

/// The byte census likewise (Fable r22): on a model that did not declare the
/// declared references it panics, never reports zero bytes, which would read
/// as a measurement.
/// DISCRIMINATION P73 (2026-12-01): break: `census_model` skips
/// `assert_built`: fails (no panic: zero bytes); reverted, passes.
#[test]
#[should_panic(expected = "declared references not built: declare ViewNeeds::declared_refs")]
fn the_byte_census_of_undeclared_declared_refs_panics() {
    let ws = Ws::new(&[("SrItem.Table.al", DR_TABLE), ("SrCard.Page.al", DR_PAGE)]);
    let plain = assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::RULES)
        .expect("model");
    let mut c = crate::engine::l4::declared_census::DeclCensus::default();
    crate::engine::l4::declared_census::census_model(&plain.resolved, &mut c);
}

/// ENG-163 (c): an in-place fill reads only what the session retains; a
/// model the session did not build (here another session's) is an error,
/// never a partly filled index: the model stays unfilled. Stated
/// precondition: the two sessions hold different workspaces.
#[test]
fn a_declared_fill_of_a_model_the_session_did_not_build_fails_whole() {
    let a = Ws::new(&[("SrItem.Table.al", DR_TABLE), ("SrCard.Page.al", DR_PAGE)]);
    let b = Ws::new(&[("Callee.Codeunit.al", CALLEE)]);
    let mut sa = WorkspaceSession::with_mode(MemoryMode::Default);
    let mut sb = WorkspaceSession::with_mode(MemoryMode::Default);
    let model_of = |s: &mut WorkspaceSession, ws: &Ws| {
        let inputs = ws.inputs();
        let program = s.refresh_program(&inputs);
        let m = s
            .refresh_model(program, &inputs, false, AssemblyNeeds::RULES)
            .expect("session model");
        (inputs, m)
    };
    let (ia, ma) = model_of(&mut sa, &a);
    let (ib, _) = model_of(&mut sb, &b);
    // Other inputs than the retained state's (review r23).
    let e = sa.declared_index(&ma.resolved, &ib).unwrap_err();
    assert!(e.contains("other inputs"), "{e}");
    // The inputs check passed, the walk guard refuses: the objects are not there.
    let e = sb.declared_index(&ma.resolved, &ib).unwrap_err();
    assert!(e.contains("not the session's model"), "{e}");
    assert!(!ma.resolved.declared_filled(), "nothing set on an error");
    // Its own session fills it, with the same rows as a cold declaring build.
    let index = sa
        .declared_index(&ma.resolved, &ia)
        .expect("its own session");
    let _ = ma.resolved.declared.set(index);
    let cold = assemble_and_resolve_cross_app_program(&a.inputs(), false, COMPARED).unwrap();
    let text = |m: &crate::program::model::workspace::Model| -> Vec<String> {
        m.workspace
            .objects
            .iter()
            .filter_map(|o| m.declared_of(o).map(|d| format!("{} {d:?}", o.name)))
            .collect()
    };
    assert_eq!(text(&ma.resolved), text(&cold.resolved));
    assert!(
        !text(&cold.resolved).is_empty(),
        "precondition: rows to compare"
    );
}

/// ENG-163 (spec §7, "Incremental session"): after a column edit and a
/// `TableRelation` edit the refreshed model carries the new declared references (the model text prints each object's
/// `declared_refs`); an edit elsewhere reuses the page's rows from the row
/// cache, and they equal a cold build's. Stated precondition: the cold model
/// holds the page's and the table's rows.
///
/// DISCRIMINATION (session, proof 10, 2026-11-24): `CachedFile::rows_for`
/// dropping every reused object's `declared_refs`: both modes fail at "an
/// unrelated edit reuses the page's rows: model differs from cold"; reverted,
/// passes. Re-run on the shared-rows layout (`ModelDeclRows` behind an `Arc`):
/// the same failure, both modes; reverted, passes.
fn expression_runs_follow_a_refresh(mode: MemoryMode) {
    // ENG-312 4b: a page whose field source calls a routine, so the event graph names it.
    let page = "page 50172 \"E312 Page\"\n{\n    layout { area(Content) { field(F; C.Q()) { } } }\n    var C: Codeunit \"Callee\";\n}\n";
    let ws = Ws::new(&[("Callee.Codeunit.al", CALLEE), ("E312.Page.al", page)]);
    let cold =
        assemble_and_resolve_cross_app_program(&ws.inputs(), false, COMPARED).expect("cold model");
    assert!(
        !cold.resolved.events.graph.expression_runs.is_empty(),
        "precondition: the page is an expression run"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        exit(X);",
    );
    refresh_and_compare(&mut s, &ws, "a body edit keeps the expression runs");
    // ENG-1226: the mark of a page that divides outside its routines, on the call that runs it.
    let page = "page 50173 \"E1226 Page\"\n{\n    layout { area(Content) { field(F; 7 * Pack) { } } }\n    var Pack: Integer;\n}\n";
    let run = "codeunit 50174 \"E1226 Run\"\n{\n    procedure Go()\n    begin\n        Page.Run(Page::\"E1226 Page\");\n    end;\n}\n";
    let ws = Ws::new(&[("E1226.Page.al", page), ("E1226.Run.al", run)]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold, a page that doesn't divide");
    let marked = |ws: &Ws| {
        use crate::program::body::features::CallRaises;
        let cold = assemble_and_resolve_cross_app_program(&ws.inputs(), false, COMPARED);
        let routines = cold.expect("cold model").resolved.workspace.routines;
        let mut sites = routines.iter().flat_map(|r| r.call_sites.iter());
        sites.any(|c| {
            c.rare
                .as_ref()
                .is_some_and(|x| x.raises == Some(CallRaises::Divides))
        })
    };
    assert!(!marked(&ws));
    // The same names before and after, so that only the division tells the two apart.
    ws.edit("E1226.Page.al", "7 * Pack", "7 / Pack");
    assert!(marked(&ws), "precondition: the run is marked");
    refresh_and_compare(&mut s, &ws, "the page's expression now divides by a value");
    ws.edit("E1226.Page.al", "7 / Pack", "7 * Pack");
    refresh_and_compare(&mut s, &ws, "the page's expression no longer divides");
}

/// ENG-312 4b (review F3): a run inside dependency code of a page whose field source
/// calls code is a gap in the relation's dependency half, which the cone carries to a
/// workspace caller (`Caller.Go` calls `Dep Lib.A`). Control: the page shows a field.
#[test]
fn a_dependency_run_of_a_page_with_expressions_is_a_gap() {
    use crate::engine::l4::combined_graph::EXPRESSION_NOT_FOLLOWED;
    use crate::program::model::role::Role;
    let gaps = |source: &str| -> Vec<String> {
        let ws = base_ws();
        let lib = DEP_LIB.replace(
            "    procedure A()\n    begin\n    end;",
            "    procedure A()\n    begin\n        Page.RunModal(Page::\"Dep P\");\n    end;",
        );
        assert_ne!(lib, DEP_LIB, "precondition: A runs the page");
        let page = format!(
            "page 70002 \"Dep P\"\n{{\n    layout {{ area(Content) {{ field(F; {source}) {{ }} }} }}\n    var L: Codeunit \"Dep Lib\";\n}}\n"
        );
        ws.write_dep(&[
            ("src/DepLib.Codeunit.al", &lib),
            ("src/DepP.Page.al", &page),
        ]);
        let x = assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::BASE)
            .expect("cold model");
        let m = &x.resolved;
        let dep: std::collections::HashSet<&str> = m
            .workspace
            .routines
            .iter()
            .filter(|r| m.routine_role(r) == Role::Dependency)
            .map(|r| r.id.as_str())
            .collect();
        let (dependency, primary): (Vec<_>, Vec<_>) = m
            .calls
            .all_edges()
            .expect("an uncut cross-app model keeps every edge")
            .iter()
            .cloned()
            .partition(|e| dep.contains(e.from.as_str()));
        let rel = crate::engine::l4::exec_relation::ExecRelation::new(
            &m.workspace,
            m.primary_app.as_ref().map(|p| p.app_guid.as_str()),
            &primary,
            &dependency,
            &m.events.graph,
            Arc::clone(&m.calls.platform_sites),
            &m.calls.configured,
        );
        // The routine's object and name, for the assertion (`from` is a hashed id).
        let name = |id: &str| {
            let r = m
                .workspace
                .routines
                .iter()
                .find(|r| r.id == id)
                .expect("a row");
            let o = m.workspace.objects.iter().find(|o| o.id == r.object_id);
            format!("{}::{}", o.map_or("?", |o| o.name.as_str()), r.name)
        };
        rel.dependency_uncertainty()
            .iter()
            .filter(|u| u.uncertainty.kind == EXPRESSION_NOT_FOLLOWED)
            .map(|u| name(&u.from))
            .collect()
    };
    assert_eq!(gaps("'x'"), Vec::<String>::new(), "control");
    assert_eq!(gaps("L.B()"), ["Dep Lib::A"]);
}

fn declared_refs_follow_column_and_relation_edits(mode: MemoryMode) {
    let ws = Ws::new(&[
        ("Callee.Codeunit.al", CALLEE),
        ("SrItem.Table.al", DR_TABLE),
        ("SrCard.Page.al", DR_PAGE),
    ]);
    let refs = |ws: &Ws, object: &str| -> Vec<String> {
        let x = assemble_and_resolve_cross_app_program(&ws.inputs(), false, COMPARED)
            .expect("cold model");
        let m = &x.resolved;
        m.workspace
            .objects
            .iter()
            .filter(|o| o.name == object)
            .flat_map(|o| m.declared_of(o).into_iter().flat_map(|d| d.rows.iter()))
            .map(|r| format!("{:?}", r.row.target))
            .collect()
    };
    assert_eq!(
        refs(&ws, "SR Card").len(),
        1,
        "precondition: the column's row"
    );
    assert_eq!(
        refs(&ws, "SR Item").len(),
        1,
        "precondition: the relation's row"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        exit(X);",
    );
    refresh_and_compare(&mut s, &ws, "an unrelated edit reuses the page's rows");
    // The class is not asserted: the declaration projection hashes the
    // resolver's nodes, which hold no column, so a column edit may classify B.
    // The model is right either way: a file's rows are reused only for equal
    // text (`row_cache`).
    ws.edit("SrCard.Page.al", "Rec.Code", "Rec.Other");
    refresh_and_compare(&mut s, &ws, "a column edit");
    assert!(refs(&ws, "SR Card")[0].contains("Other"));
    ws.edit("SrItem.Table.al", "\"SR Item\".Code", "\"SR Item\".Other");
    refresh_and_compare(&mut s, &ws, "a relation edit");
    assert!(refs(&ws, "SR Item")[0].contains("Other"));
}

const TR_TABLE: &str = "table 50180 \"TR Item\"\n{\n    fields\n    {\n        field(1; Code; Code[20]) { }\n        field(2; Rel; Code[20]) { TableRelation = \"TR Item\".Code where(Kind = const(A)); }\n        field(3; Kind; Option) { OptionMembers = \" \",A,B; OptionCaption = ' ,Alpha,Beta'; }\n    }\n}\n";
const TR_EXT: &str = "tableextension 50181 \"TR Ext\" extends \"TR Item\"\n{\n    fields\n    {\n        field(50100; Link; Code[20]) { TableRelation = \"TR Item\"; }\n    }\n}\n";

/// ENG-741: a field's `TableRelation`, Option members and Option captions on
/// the model follow every edit, and each refresh equals a cold build (the
/// model text prints every `ModelField`). A relation-only edit (its class not
/// asserted: the declaration projection hashes `FieldNode`, which holds no
/// relation, so it may classify B; a file's rows are reused only for equal
/// text), a table-extension field's relation (copied onto the base table by
/// `extension_fields`), and a declaration edit (S: a field added) that also
/// changes the members and captions. Stated preconditions: each edit reaches
/// the cold model's field.
///
/// Proposed DISCRIMINATION: `row_cache::CachedFile::matches` without its
/// `self.text == *i.text` -> "a relation edit: model differs from cold".
fn table_relation_and_option_members_follow_edits(mode: MemoryMode) {
    let ws = Ws::new(&[
        ("Callee.Codeunit.al", CALLEE),
        ("TrItem.Table.al", TR_TABLE),
        ("TrExt.TableExt.al", TR_EXT),
    ]);
    type Facts = (Vec<String>, Option<Vec<String>>, Option<Vec<String>>);
    let field = |ws: &Ws, name: &str| -> Facts {
        let x = assemble_and_resolve_cross_app_program(&ws.inputs(), false, COMPARED)
            .expect("cold model");
        let f = x
            .resolved
            .workspace
            .tables
            .iter()
            .flat_map(|t| t.fields.iter())
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("field {name}"))
            .clone();
        (f.table_relation, f.option_members, f.option_captions)
    };
    let strings = |v: &[&str]| -> Vec<String> { v.iter().map(|s| s.to_string()).collect() };
    assert_eq!(
        field(&ws, "Rel").0,
        strings(&["\"TR Item\".Code where(Kind = const(A))"]),
        "precondition: the relation's text"
    );
    assert_eq!(
        field(&ws, "Kind"),
        (
            vec![],
            Some(strings(&["", "A", "B"])),
            Some(strings(&["", "Alpha", "Beta"]))
        ),
        "precondition: the members and captions"
    );
    assert_eq!(field(&ws, "Link").0, strings(&["\"TR Item\""]));
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit("TrItem.Table.al", "const(A)", "const(B)");
    refresh_and_compare(&mut s, &ws, "a relation edit");
    assert_eq!(
        field(&ws, "Rel").0,
        strings(&["\"TR Item\".Code where(Kind = const(B))"])
    );
    ws.edit(
        "TrExt.TableExt.al",
        "TableRelation = \"TR Item\";",
        "TableRelation = \"TR Item\".Rel;",
    );
    refresh_and_compare(&mut s, &ws, "an extension field's relation edit");
    assert_eq!(field(&ws, "Link").0, strings(&["\"TR Item\".Rel"]));
    ws.edit(
        "TrItem.Table.al",
        "OptionMembers = \" \",A,B; OptionCaption = ' ,Alpha,Beta'; }",
        "OptionMembers = \" \",A,B,C; OptionCaption = ' ,Alpha,Beta,Gamma'; }\n        field(4; Extra; Integer) { }",
    );
    let r = refresh_and_compare(&mut s, &ws, "a field added, the members edited");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(
        field(&ws, "Kind"),
        (
            vec![],
            Some(strings(&["", "A", "B", "C"])),
            Some(strings(&["", "Alpha", "Beta", "Gamma"]))
        )
    );
}

const BG_JOB: &str = "codeunit 50160 \"BG Job\"\n{\n    trigger OnRun()\n    begin\n    end;\n}\ncodeunit 50162 \"BG Other\"\n{\n    trigger OnRun()\n    begin\n    end;\n}\n";
const BG_USE: &str = "codeunit 50161 \"BG Use\"\n{\n    procedure Go()\n    var\n        S: Integer;\n    begin\n        StartSession(S, Codeunit::\"BG Job\");\n        StartSession(S, Codeunit::\"BG Job\");\n    end;\n\n    procedure Touch(var RR: RecordRef)\n    begin\n        RR.Modify(true);\n    end;\n}\n";

/// TLS-81 (review, Fable): a refresh keeps `background_starts` and
/// `loaded_only_tables` equal to a cold build's (the model text compares
/// both since TLS-81). The fixture holds two starts (two map entries, so the
/// sort is exercised) and a trigger-firing `RecordRef` write that no loaded
/// table answers; a body edit (B) retargets one start and a declaration edit
/// (S) adds a second `RecordRef` writer. Stated preconditions: the cold model
/// has both fields filled.
///
/// DISCRIMINATION (2026-11-16): the session's model entry
/// (`cross_app_program_from_cached`) dropping the start to "BG Other" -> both
/// modes fail at "a start retargeted: model differs from cold".
fn background_starts_and_loaded_only_tables_follow_edits(mode: MemoryMode) {
    let ws = Ws::new(&[("Job.Codeunit.al", BG_JOB), ("Use.Codeunit.al", BG_USE)]);
    let filled = |ws: &Ws| {
        let x = assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::RULES)
            .expect("cold model");
        (
            x.resolved.calls.background_starts.len(),
            x.resolved.calls.loaded_only_tables.len(),
        )
    };
    assert_eq!(filled(&ws), (2, 1), "precondition: two starts, one routine");
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Use.Codeunit.al",
        "        StartSession(S, Codeunit::\"BG Job\");\n    end;",
        "        StartSession(S, Codeunit::\"BG Other\");\n    end;",
    );
    let r = refresh_and_compare(&mut s, &ws, "a start retargeted");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    ws.edit(
        "Use.Codeunit.al",
        "    procedure Touch(",
        "    procedure Touch2(var RR: RecordRef)\n    begin\n        RR.Delete(true);\n    end;\n\n    procedure Touch(",
    );
    let r = refresh_and_compare(&mut s, &ws, "a second RecordRef writer");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(filled(&ws), (2, 2), "the second writer is loaded-only too");
}

const BB_CRATE: &str = "table 50180 \"BB Crate\"\n{\n    fields\n    {\n        field(1; Id; Integer) { }\n    }\n#if OLD\n    local procedure Count(): Text\n#else\n    procedure Count(): Text\n#endif\n    begin\n    end;\n}\n";
const BB_USE: &str = "codeunit 50181 \"BB Use\"\n{\n    procedure Show(X: Text)\n    begin\n    end;\n\n    procedure Show(X: Integer)\n    begin\n    end;\n\n    procedure Go()\n    var\n        C: Record \"BB Crate\";\n    begin\n        Show(C.Count());\n    end;\n}\n";

/// ENG-1243: the sites at which the build chooses the overload follow a body edit (one call more) and a
/// declaration edit in another file (every build sees `Count`). Proof: with the first build's
/// `PlatformSites` kept in a static, both modes fail at the count after "a second call".
fn the_sites_the_build_chooses_follow_edits(mode: MemoryMode) {
    let ws = Ws::new(&[("Crate.Table.al", BB_CRATE), ("Use.Codeunit.al", BB_USE)]);
    let sites = |ws: &Ws| {
        let x = assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::RULES)
            .expect("cold model");
        x.resolved.calls.platform_sites.sorted()[1].len()
    };
    assert_eq!(sites(&ws), 1, "precondition: one such call");
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let call = "        Show(C.Count());\n";
    ws.edit("Use.Codeunit.al", call, &call.repeat(2));
    let r = refresh_and_compare(&mut s, &ws, "a second call");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(sites(&ws), 2);
    ws.edit("Crate.Table.al", "    local procedure", "    procedure");
    let r = refresh_and_compare(&mut s, &ws, "every build sees it");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(sites(&ws), 0);
}

const CS_ROW: &str =
    "table 50170 \"CS Row\"\n{\n    fields\n    {\n        field(1; Id; Integer) { }\n    }\n}\n";
const CS_USE: &str = "codeunit 50171 \"CS Use\"\n{\n    procedure Go()\n    var\n        R: Record \"CS Row\";\n    begin\n        R.Consistent(false);\n        R.Consistent(true);\n    end;\n}\n";
const CS_OTHER: &str = "codeunit 50172 \"CS Other\"\n{\n    procedure Run()\n    begin\n        Message('a');\n    end;\n}\n";

/// ENG-480: the `Consistent` mark/clear of a call site (`PCallSiteRare::consistent`) is outside
/// `PCallSite`'s `PartialEq`, but inside the model text the session tests compare (`{:#?}` of
/// each routine). So: the text sees one flipped mark; a refresh after an unrelated body edit
/// (the marked routine's rows come from the cache) and after a body edit that turns the clear
/// into a mark equals a cold build; and the cold build holds the expected kinds each time.
fn consistent_marks_follow_edits(mode: MemoryMode) {
    use crate::record_ops::ConsistentSite::{Clear, Mark};
    let ws = Ws::new(&[
        ("Row.Table.al", CS_ROW),
        ("Use.Codeunit.al", CS_USE),
        ("Other.Codeunit.al", CS_OTHER),
    ]);
    let kinds = |x: &CrossAppProgram| -> Vec<crate::record_ops::ConsistentSite> {
        x.resolved
            .workspace
            .routines
            .iter()
            .flat_map(|r| r.call_sites.iter().filter_map(|c| c.consistent()))
            .collect()
    };
    let cold = |ws: &Ws| {
        assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::RULES)
            .expect("cold model")
    };
    let mut a = cold(&ws);
    assert_eq!(kinds(&a), [Mark, Clear], "precondition: a mark and a clear");
    let before = model_text(&a);
    for r in &mut a.resolved.workspace.routines {
        for c in &mut r.call_sites {
            if let Some(rare) = c.rare.as_deref_mut()
                && rare.consistent == Some(Clear)
            {
                rare.consistent = Some(Mark);
            }
        }
    }
    assert_ne!(
        before,
        model_text(&a),
        "the model text sees one flipped clear"
    );

    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit("Other.Codeunit.al", "Message('a')", "Message('b')");
    let r = refresh_and_compare(&mut s, &ws, "an unrelated edit reuses the marked rows");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(kinds(&cold(&ws)), [Mark, Clear]);
    ws.edit(
        "Use.Codeunit.al",
        "R.Consistent(true)",
        "R.Consistent(false)",
    );
    let r = refresh_and_compare(&mut s, &ws, "the clear became a mark");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(kinds(&cold(&ws)), [Mark, Mark]);
}

const UW_USE: &str = "codeunit 50173 \"UW Use\"\n{\n    procedure Go()\n    var\n        R: Record \"CS Row\";\n    begin\n        with R do\n            Message('a');\n    end;\n}\n";

/// ENG-508 (ENG-509): a call inside `with` carries `PCallSiteRare::under_with`, which, like `consistent`, is
/// outside `PCallSite`'s `PartialEq` but inside the model text. So: the text sees a flipped flag; a refresh after
/// an unrelated body edit (the `with` routine's rows come from the cache) and after an edit that removes the
/// `with` equals a cold build; and the cold build holds the expected count each time. Proof (2026-12-11):
/// `RowCache::rows_for` clearing `under_with` on the reused rows fails both modes at the unrelated edit; restored,
/// green.
fn under_with_follows_edits(mode: MemoryMode) {
    let ws = Ws::new(&[
        ("Row.Table.al", CS_ROW),
        ("Use.Codeunit.al", UW_USE),
        ("Other.Codeunit.al", CS_OTHER),
    ]);
    let under_with = |x: &CrossAppProgram| -> usize {
        x.resolved
            .workspace
            .routines
            .iter()
            .flat_map(|r| r.call_sites.iter())
            .filter(|c| c.under_with())
            .count()
    };
    let cold = |ws: &Ws| {
        assemble_and_resolve_cross_app_program(&ws.inputs(), false, AssemblyNeeds::RULES)
            .expect("cold model")
    };
    let mut a = cold(&ws);
    assert_eq!(under_with(&a), 1, "precondition: one call under `with`");
    let before = model_text(&a);
    for r in &mut a.resolved.workspace.routines {
        for c in &mut r.call_sites {
            if let Some(rare) = c.rare.as_deref_mut() {
                rare.under_with = !rare.under_with;
            }
        }
    }
    assert_ne!(before, model_text(&a), "the model text sees a flipped flag");

    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit("Other.Codeunit.al", "Message('a')", "Message('b')");
    let r = refresh_and_compare(&mut s, &ws, "an unrelated edit reuses the `with` rows");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert!(
        rows(&r).workspace_reused > 0,
        "precondition: rows came from the cache"
    );
    assert_eq!(under_with(&cold(&ws)), 1);
    ws.edit(
        "Use.Codeunit.al",
        "        with R do\n            Message('a');",
        "        Message('a');",
    );
    let r = refresh_and_compare(&mut s, &ws, "the `with` is gone");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(under_with(&cold(&ws)), 0);
}

/// ENG-651: a `#define` added to a table's file changes no declaration, but calls in other
/// files stop comparing their build with its procedures (`ProgramGraph::own_symbol_objects`):
/// the edit is S, and the refreshed program is the cold one.
///
/// Discrimination (2026-12-16): the projection without the file's own-symbols bit reads the
/// edit as B and reuses a stale resolution ("program differs from cold", both modes);
/// restored, passes.
fn own_symbol_directives_follow_edits(mode: MemoryMode) {
    const TABLE: &str = "table 50651 \"OS Entry\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n#if FEATURE\n    procedure Insert()\n    begin\n    end;\n#endif\n}\n";
    const USE: &str = "codeunit 50652 \"OS Use\"\n{\n    procedure Off()\n    var\n        R: Record \"OS Entry\";\n    begin\n#if not FEATURE\n        R.Insert();\n#endif\n    end;\n}\n";
    let ws = Ws::new(&[("Entry.Table.al", TABLE), ("Use.Codeunit.al", USE)]);
    let cold = |ws: &Ws| {
        program_text(
            &ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).expect("cold program"),
        )
    };
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let before = cold(&ws);
    ws.write("Entry.Table.al", &format!("#define FEATURE\n{TABLE}"));
    assert_ne!(
        before,
        cold(&ws),
        "precondition: the call keeps the procedure once the file defines its symbols"
    );
    let r = refresh_and_compare(&mut s, &ws, "the table's file defines FEATURE");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.write("Entry.Table.al", TABLE);
    let r = refresh_and_compare(&mut s, &ws, "the define removed");
    assert_eq!(r.class, ChangeClass::Declaration);
}

/// ENG-691: a builtin's platform-event edge exists only while a loaded app subscribes
/// (`ProgramGraph::platform_event_subscribed`), so a subscriber added in ANOTHER file must give
/// the unchanged caller's file its `PlatformEvent` edge (and the model its `platform-event`
/// call edge), and removing it must take them away, exactly as a cold build does. The edit is a
/// declaration change (S): the subscriber attribute is in the projection. The platform codeunit
/// is declared in the workspace here.
///
/// Discrimination (2026-12-19): leaving a routine's `event_subscribers` out of the declaration
/// projection (`classify.rs`, `RoutineNode`) fails it in both modes (`a subscriber added:
/// program differs from cold`); restored, it passes.
fn platform_event_edges_follow_a_subscriber_edit(mode: MemoryMode) {
    use crate::program::model::taxonomy::DispatchKind;
    use crate::program::resolve::edge::EdgeKind;
    const PLATFORM: &str = "codeunit 2000000004 \"UI Helper Triggers\"\n{\n    [BusinessEvent(false)]\n    procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n    end;\n}\n";
    const ROUND: &str = "codeunit 50691 \"R Calls\"\n{\n    procedure Go(): Decimal\n    begin\n        exit(Round(1.5));\n    end;\n}\n";
    const SUBS: &str = "codeunit 50692 \"R Subs\"\n{\n    local procedure OnGetPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n        AmountRoundingPrecision := 0.01;\n    end;\n}\n";
    const ATTR: &str = "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"UI Helper Triggers\", 'GetDefaultRoundingPrecision', '', false, false)]\n";
    let ws = Ws::new(&[
        ("Platform.Codeunit.al", PLATFORM),
        ("Round.Codeunit.al", ROUND),
        ("Subs.Codeunit.al", SUBS),
    ]);
    // The cold build's PlatformEvent program edges from `Go` and its model edges.
    let cold = |ws: &Ws| {
        let inputs = ws.inputs();
        let p = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).expect("cold program");
        let program = p
            .body()
            .all_edges()
            .filter(|e| e.edge.kind == EdgeKind::PlatformEvent && e.edge.from.name_lc == "go")
            .count();
        let x =
            assemble_and_resolve_cross_app_program(&inputs, false, COMPARED).expect("cold model");
        let model = x
            .resolved
            .calls
            .kept_edges()
            .iter()
            .filter(|e| e.dispatch_kind == DispatchKind::PlatformEvent)
            .count();
        (program, model)
    };
    assert_eq!(cold(&ws), (0, 0), "precondition: no subscriber, no edge");
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Subs.Codeunit.al",
        "    local procedure OnGetPrecision",
        &format!("{ATTR}    local procedure OnGetPrecision"),
    );
    assert_eq!(
        cold(&ws),
        (1, 1),
        "precondition: the subscriber gives `Go` its edge"
    );
    let r = refresh_and_compare(&mut s, &ws, "a subscriber added");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.write("Subs.Codeunit.al", SUBS);
    assert_eq!(
        cold(&ws),
        (0, 0),
        "precondition: the edge goes with the subscriber"
    );
    let r = refresh_and_compare(&mut s, &ws, "the subscriber removed");
    assert_eq!(r.class, ChangeClass::Declaration);
}

/// ENG-691 (review r1, Opus P2-4 / sol 6): the RAISING call is in a DEPENDENCY file
/// (`Dep Lib.RoundIt`, `Round(1.5)`), whose kept resolution the session replays from its
/// recorded reads (`session::dep_record`). Adding a workspace subscriber changes the answer of
/// the recorded `SubscribedPlatformPublishers` read, so that file is resolved again and gains its
/// `PlatformEvent` edge; removing it takes the edge away; each refresh equals a cold build. The
/// platform codeunit is in the workspace: the dependency does not see it, and the edge does not
/// need it to (the platform raises the event for every subscriber).
///
/// Discrimination (2026-12-19): dropping the `note` in `Recorder::subscribed_platform_publishers`
/// (`reads.rs`) fails it in both modes (`a subscriber added: program differs from cold`);
/// restored, it passes.
fn dependency_raiser_follows_a_subscriber_edit(mode: MemoryMode) {
    use crate::program::resolve::edge::EdgeKind;
    const PLATFORM: &str = "codeunit 2000000004 \"UI Helper Triggers\"\n{\n    [BusinessEvent(false)]\n    procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n    end;\n}\n";
    const SUBS: &str = "codeunit 50692 \"R Subs\"\n{\n    local procedure OnGetPrecision(var AmountRoundingPrecision: Decimal)\n    begin\n        AmountRoundingPrecision := 0.01;\n    end;\n}\n";
    const ATTR: &str = "    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"UI Helper Triggers\", 'GetDefaultRoundingPrecision', '', false, false)]\n";
    let dep_lib = DEP_LIB.replacen(
        "    procedure Raise()",
        "    procedure RoundIt(): Decimal\n    begin\n        exit(Round(1.5));\n    end;\n\n    procedure Raise()",
        1,
    );
    assert_ne!(
        dep_lib, DEP_LIB,
        "precondition: the dependency gains its raiser"
    );
    let ws = Ws::new(&[
        ("Platform.Codeunit.al", PLATFORM),
        ("Subs.Codeunit.al", SUBS),
        ("Caller.Codeunit.al", CALLER),
    ]);
    ws.write_dep(&[("src/DepLib.Codeunit.al", dep_lib.as_str())]);
    // The cold build's PlatformEvent edges from the dependency's `RoundIt`.
    let cold = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).expect("cold program");
        p.body()
            .all_edges()
            .filter(|e| e.edge.kind == EdgeKind::PlatformEvent && e.edge.from.name_lc == "roundit")
            .count()
    };
    assert_eq!(cold(&ws), 0, "precondition: no subscriber, no edge");
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Subs.Codeunit.al",
        "    local procedure OnGetPrecision",
        &format!("{ATTR}    local procedure OnGetPrecision"),
    );
    assert_eq!(
        cold(&ws),
        1,
        "precondition: the dependency's raise gains its edge"
    );
    let r = refresh_and_compare(&mut s, &ws, "a subscriber added");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.write("Subs.Codeunit.al", SUBS);
    assert_eq!(
        cold(&ws),
        0,
        "precondition: the edge goes with the subscriber"
    );
    let r = refresh_and_compare(&mut s, &ws, "the subscriber removed");
    assert_eq!(r.class, ChangeClass::Declaration);
}

/// ENG-837: the page RUN is in a DEPENDENCY file (`Dep Lib.OpenIt`), as the raise above. A
/// workspace subscriber to the page's `OnOpenPageEvent` gives that file its `PlatformEvent`
/// edge (the publisher node is minted from the subscriber), and removing it takes it away;
/// each refresh equals a cold build.
///
/// Discrimination (2026-12-22): the publisher lookup's read not noted -> the refreshed model
/// differs from the cold one, in both modes. Each restored, it passes.
fn dependency_page_run_follows_a_subscriber_edit(mode: MemoryMode) {
    use crate::program::resolve::edge::EdgeKind;
    const PAGE: &str = "page 70002 \"Dep Page\"\n{\n}\n";
    const SUBS: &str =
        "codeunit 50692 \"R Subs\"\n{\n    local procedure OnOpen()\n    begin\n    end;\n}\n";
    const ATTR: &str = "    [EventSubscriber(ObjectType::Page, Page::\"Dep Page\", 'OnOpenPageEvent', '', false, false)]\n";
    let dep_lib = DEP_LIB.replacen(
        "    procedure Raise()",
        "    procedure OpenIt()\n    begin\n        Page.Run(Page::\"Dep Page\");\n    end;\n\n    procedure Raise()",
        1,
    );
    assert_ne!(
        dep_lib, DEP_LIB,
        "precondition: the dependency opens a page"
    );
    let ws = Ws::new(&[("Subs.Codeunit.al", SUBS), ("Caller.Codeunit.al", CALLER)]);
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", dep_lib.as_str()),
        ("src/DepPage.Page.al", PAGE),
    ]);
    let cold = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).expect("cold program");
        p.body()
            .all_edges()
            .filter(|e| e.edge.kind == EdgeKind::PlatformEvent && e.edge.from.name_lc == "openit")
            .count()
    };
    assert_eq!(cold(&ws), 0, "precondition: no subscriber, no edge");
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Subs.Codeunit.al",
        "    local procedure OnOpen",
        &format!("{ATTR}    local procedure OnOpen"),
    );
    assert_eq!(
        cold(&ws),
        1,
        "precondition: the dependency's run gains its edge"
    );
    let r = refresh_and_compare(&mut s, &ws, "a subscriber added");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.write("Subs.Codeunit.al", SUBS);
    assert_eq!(
        cold(&ws),
        0,
        "precondition: the edge goes with the subscriber"
    );
    let r = refresh_and_compare(&mut s, &ws, "the subscriber removed");
    assert_eq!(r.class, ChangeClass::Declaration);
}

/// The harness itself: two cold builds of one workspace give the same text
/// (so a difference below is the session's, not the build's), and the first
/// refresh is a cold build (P).
fn first_refresh_is_cold_and_the_texts_are_deterministic(mode: MemoryMode) {
    let ws = base_ws();
    let inputs = ws.inputs();
    let a = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).unwrap();
    let b = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).unwrap();
    assert_eq!(program_text(&a), program_text(&b));
    assert!(
        !a.body().dependency_body_edges().is_empty(),
        "precondition: the dependency bodies are resolved"
    );
    let ma = assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::RULES).unwrap();
    let mb = assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::RULES).unwrap();
    assert_eq!(model_text(&ma), model_text(&mb));
    let mut s = WorkspaceSession::with_mode(mode);
    let r = refresh_and_compare(&mut s, &ws, "first refresh");
    assert_eq!(r.class, ChangeClass::Package);
    assert_eq!(r.parsed, 4);
    assert_eq!(r.resolved, 4);
    assert!(r.dependency_bodies_resolved);
    // Nothing changed: B with nothing parsed or resolved.
    let r = refresh_and_compare(&mut s, &ws, "no change");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!((r.parsed, r.resolved), (0, 0));
    assert!(!r.dependency_bodies_resolved);
    assert!(r.changed.is_empty());
}

/// T-incr B: a callee's body grows; only its file is parsed and resolved, the
/// dependency bodies are reused.
fn body_edit_reuses_every_other_resolution(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        Q();\n        exit(X * 2);",
    );
    let r = refresh_and_compare(&mut s, &ws, "body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(r.changed, vec!["src/Callee.Codeunit.al".to_string()]);
    assert_eq!((r.parsed, r.resolved), (1, 1));
    assert!(!r.dependency_bodies_resolved);
    assert!(
        !r.dependency_edges_copied,
        "no dependency witness moved: the dependency edges are shared, not copied"
    );
    assert!(r.copied_bytes > 0, "the reused resolutions were copied");
    // T-rows: only the edited file is projected again; the other workspace
    // files' and every dependency file's raw rows come from the cache.
    let rs = rows(&r);
    assert_eq!((rs.workspace_projected, rs.workspace_reused), (1, 3));
    assert_eq!(rs.dependency_projected, 0);
    assert!(
        rs.dependency_reused > 0,
        "precondition: dependency rows exist"
    );
    // A second body edit in the caller's own file.
    ws.edit(
        "Caller.Codeunit.al",
        "        C.Q();",
        "        C.Q();\n        C.Q();",
    );
    let r = refresh_and_compare(&mut s, &ws, "caller's own body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!((r.parsed, r.resolved), (1, 1));
}

/// T-loc: text inserted before a callee moves its declaration; the unchanged
/// workspace caller's witness, and the unchanged DEPENDENCY caller's witness to
/// the workspace implementer, follow it (re-materialized, never stale).
fn newline_before_a_callee_moves_every_witness(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Callee.Codeunit.al",
        "    procedure Q()",
        "\n\n\n    procedure Q()",
    );
    ws.edit(
        "Impl.Codeunit.al",
        "    procedure M()",
        "\n\n    procedure M()",
    );
    let r = refresh_and_compare(&mut s, &ws, "newlines");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert!(!r.dependency_bodies_resolved);
    assert!(
        r.dependency_edges_copied,
        "the dependency caller's witness to the moved implementer changed"
    );
    assert_eq!(r.resolved, 2);
}

/// T-incr S: a declaration reorder, a signature change and a return-type
/// change each re-resolve every workspace file. No dependency file read the
/// changed codeunit, so the finer rule re-resolves none of them (a
/// declaration change that affects no dependency file).
fn declaration_changes_reresolve_everything(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.write(
        "Callee.Codeunit.al",
        "codeunit 50100 \"Callee\"\n{\n    procedure Q()\n    begin\n    end;\n\n    procedure P(X: Integer): Integer\n    begin\n        exit(X);\n    end;\n}\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "reorder");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(r.resolved, 4);
    assert!(r.dependency_rule);
    assert_eq!((r.dependency_files, r.dependency_files_resolved), (3, 0));
    assert!(!r.dependency_bodies_resolved);
    ws.edit("Callee.Codeunit.al", "P(X: Integer)", "P(X: Decimal)");
    let r = refresh_and_compare(&mut s, &ws, "signature");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(r.dependency_files_resolved, 0);
    ws.edit("Callee.Codeunit.al", "): Integer", "): Text");
    let r = refresh_and_compare(&mut s, &ws, "return type");
    assert_eq!(r.class, ChangeClass::Declaration);
    // The caller now passes 1 to a Decimal and reads a Text: still equal.
    ws.edit(
        "Callee.Codeunit.al",
        "    procedure Q()",
        "    procedure Q(Y: Integer)",
    );
    let r = refresh_and_compare(&mut s, &ws, "arity change breaks the caller's call");
    assert_eq!(r.class, ChangeClass::Declaration);
}

/// T-incr F: a file added, removed and renamed (each S).
fn file_add_remove_rename(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.write(
        "Extra.Codeunit.al",
        "codeunit 50104 \"Extra\"\n{\n    procedure R()\n    var\n        C: Codeunit \"Callee\";\n    begin\n        C.Q();\n    end;\n}\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "add");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(r.changed, vec!["src/Extra.Codeunit.al".to_string()]);
    let text = ws.read("Extra.Codeunit.al");
    ws.remove("Extra.Codeunit.al");
    ws.write("Renamed.Codeunit.al", &text);
    let r = refresh_and_compare(&mut s, &ws, "rename");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.remove("Renamed.Codeunit.al");
    let r = refresh_and_compare(&mut s, &ws, "remove");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(r.changed, vec!["src/Renamed.Codeunit.al".to_string()]);
    // A second implementer of the DEPENDENCY's interface: the dependency
    // caller's `X.M()` dispatch changes, so that file (and only it) must be
    // resolved again: its recorded `implementers_of` answer changed.
    ws.write(
        "Impl2.Codeunit.al",
        "codeunit 50106 \"Impl2\" implements \"Dep I\"\n{\n    procedure M()\n    begin\n    end;\n}\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "second implementer");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(r.dependency_rule);
    assert_eq!(r.dependency_files_resolved, 1);
}

/// ENG-92: after a refresh that re-resolves one dependency file and keeps the others
/// (`Assembly::fresh` and `kept`), every dependency edge whose site facts a cold build finds
/// is still found, and equal: the dependency facts reach their key through the edges, and a
/// miss would read as "no facts" (never a quiet wrong answer, mantra 5).
fn dependency_site_facts_hit_after_a_partial_refresh(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.write(
        "Impl2.Codeunit.al",
        "codeunit 50106 \"Impl2\" implements \"Dep I\"\n{\n    procedure M()\n    begin\n    end;\n}\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "second implementer");
    assert_eq!(
        (r.dependency_files, r.dependency_files_resolved),
        (DEP_FILES, 1),
        "precondition: one dependency file fresh, the others kept"
    );
    let inputs = ws.inputs();
    let session = s.refresh_program(&inputs).expect("session program");
    let cold = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).expect("cold program");
    let mut with_facts = 0;
    for e in cold.body().dependency_body_edges() {
        let id = e.obligation_id();
        if let Some(want) = cold.body().site_facts.get(&id) {
            with_facts += 1;
            assert_eq!(session.body().site_facts.get(&id), Some(want), "{:?}", id);
        }
    }
    assert!(with_facts > 0, "precondition: dependency sites carry facts");
}

/// The cold build's dependency-body edges, as text: what a whole
/// re-resolution of the dependency bodies gives for the workspace on disk.
fn dep_edges(ws: &Ws) -> String {
    let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).expect("cold program");
    format!("{:?}", p.body().dependency_body_edges())
}

/// One S edit through the finer rule: the session equals cold (program and
/// model), the rule ran, and `resolved` dependency files were re-resolved.
/// With `moves`, the edit is first shown to change the dependency edges a
/// whole re-resolution gives, so keeping every file would be wrong.
fn s_edit(
    s: &mut WorkspaceSession,
    ws: &Ws,
    what: &str,
    edit: impl FnOnce(&Ws),
    moves: bool,
    resolved: usize,
) -> RefreshReport {
    let before = dep_edges(ws);
    edit(ws);
    if moves {
        assert_ne!(
            before,
            dep_edges(ws),
            "{what}: precondition, the dependency edges move"
        );
    }
    let r = refresh_and_compare(s, ws, what);
    assert_eq!(r.class, ChangeClass::Declaration, "{what}");
    assert!(r.dependency_rule, "{what}: the finer rule ran");
    assert_eq!(
        r.dependency_files_resolved, resolved,
        "{what}: files re-resolved"
    );
    r
}

/// A negative lookup turning positive: the dependency interface has no
/// workspace implementer, then one, then none again. The dependency caller's
/// dispatch recorded the empty `implementers_of` answer.
fn first_implementer_seen_by_dependency_dispatch(mode: MemoryMode) {
    let ws = Ws::new(&[
        ("Callee.Codeunit.al", CALLEE),
        ("Caller.Codeunit.al", CALLER),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold, no implementer");
    // A B edit first: the record carries over B with the reused edges.
    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        exit(X);",
    );
    let r = refresh_and_compare(&mut s, &ws, "body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    s_edit(
        &mut s,
        &ws,
        "implementer added",
        |w| w.write("Impl.Codeunit.al", IMPL),
        true,
        1,
    );
    s_edit(
        &mut s,
        &ws,
        "implementer removed",
        |w| w.remove("Impl.Codeunit.al"),
        true,
        1,
    );
}

/// A read through a returned id: the implementer's method changes (arity,
/// then access) while its `implements` list, and so `implementers_of`'s
/// answer, stays the same.
fn implementer_method_changes_under_an_unchanged_implements_list(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    // A procedure added above `M`: no answer changes (positions are not part
    // of an answer), but the dependency dispatch's source witness to `M`
    // moves, so the kept edges' witnesses are re-materialized.
    let before = dep_edges(&ws);
    s_edit(
        &mut s,
        &ws,
        "procedure added above the implementer's method",
        |w| {
            w.edit(
                "Impl.Codeunit.al",
                "    procedure M()",
                "    procedure Other()\n    begin\n    end;\n\n    procedure M()",
            );
        },
        false,
        0,
    );
    assert_ne!(before, dep_edges(&ws), "precondition: the witness moved");
    w_restore_impl(&ws);
    refresh_and_compare(&mut s, &ws, "restored");
    s_edit(
        &mut s,
        &ws,
        "implementer method arity",
        |w| {
            w.edit(
                "Impl.Codeunit.al",
                "procedure M()",
                "procedure M(Y: Integer)",
            )
        },
        true,
        1,
    );
    s_edit(
        &mut s,
        &ws,
        "implementer method back, internal",
        |w| {
            w.edit(
                "Impl.Codeunit.al",
                "procedure M(Y: Integer)",
                "internal procedure M()",
            );
        },
        true,
        1,
    );
}

fn w_restore_impl(ws: &Ws) {
    ws.write("Impl.Codeunit.al", IMPL);
}

const DEP_T: &str = "table 70010 \"Dep T\"\n{\n    fields\n    {\n        field(1; \"Code\"; Code[20]) { }\n    }\n\n    trigger OnInsert()\n    begin\n    end;\n}\n";
const DEP_T_USER: &str = "codeunit 70011 \"Dep T User\"\n{\n    procedure Ins()\n    var\n        R: Record \"Dep T\";\n    begin\n        R.Insert(true);\n    end;\n}\n";
const WS_T_EXT: &str = "tableextension 50150 \"WS T Ext\" extends \"Dep T\"\n{\n    trigger OnInsert()\n    begin\n    end;\n}\n";

/// A workspace table extension of a dependency table, added and removed:
/// the dependency's `Insert(true)` fires the extension's trigger too
/// (reverse-dependent, whole-snapshot `table_extensions_of`).
fn extension_added_and_removed(mode: MemoryMode) {
    let ws = base_ws();
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", DEP_LIB),
        ("src/DepT.Table.al", DEP_T),
        ("src/DepTUser.Codeunit.al", DEP_T_USER),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    s_edit(
        &mut s,
        &ws,
        "extension added",
        |w| w.write("TExt.TableExt.al", WS_T_EXT),
        true,
        1,
    );
    s_edit(
        &mut s,
        &ws,
        "extension removed",
        |w| w.remove("TExt.TableExt.al"),
        true,
        1,
    );
}

/// A name collision introduced and removed: a workspace interface named like
/// the dependency's. The session equals cold. ENG-152: the dependency's
/// dispatch binds its interface from the dependency's own scope, which does not
/// see the workspace (alc), so the collision changes no answer the dependency
/// read and no dependency file is re-resolved (by name, the pooled
/// `implementers_of("dep i")` read changed and one file was).
fn name_collision_introduced_and_removed(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let dup = "interface \"Dep I\"\n{\n    procedure M();\n}\n";
    let r = s_edit(
        &mut s,
        &ws,
        "collision",
        |w| w.write("DupI.Interface.al", dup),
        false,
        0,
    );
    assert!(r.dependency_files_resolved < r.dependency_files);
    s_edit(
        &mut s,
        &ws,
        "collision removed",
        |w| w.remove("DupI.Interface.al"),
        false,
        0,
    );
}

/// ENG-1201: the package gains, then loses, a second table with the name of an extension's base. The
/// extension's own file doesn't change, but which table it extends is known no more, then again.
fn a_second_object_of_a_bases_name_follows_the_package(mode: MemoryMode) {
    let table = |id: u32| {
        format!("table {id} \"Twin\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n}}\n")
    };
    let ext = "tableextension 50161 \"Twin Ext\" extends \"Twin\"\n{\n    procedure Go()\n    begin\n        if Line then;\n    end;\n}\n";
    let base = table(50160).replacen(
        "}\n}\n",
        "}\n\n    procedure Line(): Boolean\n    begin\n    end;\n}\n",
        1,
    );
    let ws = Ws::new(&[("Twin.Table.al", &base), ("TwinExt.TableExt.al", ext)]);
    let mut s = WorkspaceSession::with_mode(mode);
    let twin = table(70020);
    for (what, two) in [("one", false), ("two", true), ("one again", false)] {
        let mut lib = vec![("src/DepLib.Codeunit.al", DEP_LIB)];
        if two {
            lib.push(("src/Twin.Table.al", &twin));
        }
        ws.write_dep(&lib);
        let (_, model) = refresh_compared(&mut s, &ws, what);
        let routines = &model.resolved.workspace.routines;
        let go = routines.iter().find(|r| r.name == "Go").expect("Go");
        let why = two.then_some(crate::program::model::workspace::NamesVary::BaseName);
        assert_eq!(go.names_vary, why, "{what}");
    }
}

/// ENG-1279: an edit inside a body opens a page that its properties close, and closes it again.
///
/// DISCRIMINATION: `editable_setters` left out of the page's hash (`classify.rs`) fails.
fn a_body_edit_opens_a_read_only_page(mode: MemoryMode) {
    let page = "page 50171 \"Mill Card\"\n{\n    SourceTable = \"Mill Grain\";\n    Editable = false;\n    trigger OnOpenPage()\n    begin\n        CurrPage.Editable := false;\n    end;\n}\n";
    let table = "table 50170 \"Mill Grain\"\n{\n    fields { field(1; K; Integer) { } }\n}\n";
    let ws = Ws::new(&[("Grain.Table.al", table), ("Card.Page.al", page)]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    for (from, to) in [
        ("false;\n    end", "true;\n    end"),
        ("true;\n    end", "false;\n    end"),
    ] {
        ws.edit("Card.Page.al", from, to);
        let r = refresh_and_compare(&mut s, &ws, to);
        assert_eq!(r.class, ChangeClass::Declaration, "{to}");
    }
}

/// ENG-1344: `ObsoleteState` and `Access` alone say which of two tables of a name the other files
/// mean. Those files don't change.
///
/// DISCRIMINATION: `obsolete_gone` or `internal` left out of the object's projection fails.
fn a_hidden_table_of_a_shared_name_follows_the_property(mode: MemoryMode) {
    let table = |id: u32, property: &str| {
        format!(
            "table {id} Crate\n{{\n    {property}\n    fields {{ field(1; K; Integer) {{ }} }}\n    procedure Stamp() begin end;\n}}\n"
        )
    };
    let user = "codeunit 50171 Use\n{\n    procedure Go()\n    var\n        R: Record Crate;\n    begin\n        R.Stamp();\n    end;\n}\n";
    let ws = Ws::new(&[
        ("Crate.Table.al", &table(50170, "")),
        ("Use.Codeunit.al", user),
    ]);
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", DEP_LIB),
        ("src/Crate.Table.al", &table(70030, "")),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    for property in [
        "ObsoleteState = Removed;",
        "ObsoleteState = Pending;",
        "ObsoleteState = Moved;",
        "Access = Internal;",
        "",
    ] {
        ws.write("Crate.Table.al", &table(50170, property));
        let r = refresh_and_compare(&mut s, &ws, property);
        assert_eq!(r.class, ChangeClass::Declaration, "{property}");
    }
}

/// ENG-1302: our code names an object of an app that it reaches only through another. That is surely the
/// one meant while every dependency is loaded, so the package of one that has nothing to do with it,
/// removed and put back, changes what our unchanged file runs.
fn a_run_by_namespace_follows_a_package_that_goes_and_comes(mode: MemoryMode) {
    const FAR: (&str, &str) = ("5e550000-0000-4000-8000-0000000000b1", "Far App");
    const NEAR: (&str, &str) = ("5e550000-0000-4000-8000-0000000000b2", "Near App");
    const SIDE: (&str, &str) = ("5e550000-0000-4000-8000-0000000000b3", "Side App");
    let run = "codeunit 50170 \"Runner\"\n{\n    procedure Go()\n    begin\n        Codeunit.Run(Codeunit::Mill.Crane);\n    end;\n}\n";
    let ws = Ws::new(&[("Runner.Codeunit.al", run)]);
    let needs = [NEAR, SIDE].map(|(guid, name)| {
        format!(r#"{{"id":"{guid}","name":"{name}","publisher":"probe","version":"1.0.0.0"}}"#)
    });
    let app = format!(
        r#"{{"id":"{WS_GUID}","name":"Session Ws","publisher":"probe","version":"1.0.0.0","dependencies":[{}]}}"#,
        needs.join(",")
    );
    std::fs::write(ws.root.join("app.json"), app).unwrap();
    let empty = |id: u32| format!("codeunit {id} \"Empty {id}\"\n{{\n}}\n");
    let crane =
        "namespace Mill;\ncodeunit 70030 Crane\n{\n    trigger OnRun()\n    begin\n    end;\n}\n";
    write_app(&ws, FAR, "1.0.0.0", None, &[crane.to_string()]);
    write_app(&ws, NEAR, "1.0.0.0", Some(FAR), &[empty(70031)]);
    let mut s = WorkspaceSession::with_mode(mode);
    for (what, side) in [("all", true), ("one gone", false), ("all again", true)] {
        let package = write_app(&ws, SIDE, "1.0.0.0", None, &[empty(70032)]);
        if !side {
            std::fs::remove_file(package).unwrap();
        }
        let (_, model) = refresh_compared(&mut s, &ws, what);
        let routines = &model.resolved.workspace.routines;
        let go = routines.iter().position(|r| r.name == "Go").expect("Go");
        let edges = (model.resolved.calls.all_edges()).expect("an uncut model keeps every edge");
        let runs = (edges.iter()).any(|e| e.from_ix.get() == go && e.one().is_some());
        assert_eq!(runs, side, "{what}");
    }
}

/// ENG-1201: the workspace has a second object of the name that a dependency's extension extends, so the
/// dependency's nodes are a copy that says so. A refresh that leaves those marks as they are keeps the
/// dependency's resolutions; one that changes them doesn't.
///
/// Breaks: `EvalState::tier` by the copy's own address: "another procedure" resolves every dependency
/// file again (`dependency_rule` false). The same without the marks' hash: "one of the name" trusts a
/// record that names the extension by its place in the tier, whatever its marks are.
fn a_shared_base_name_in_a_dependency_keeps_its_record(mode: MemoryMode) {
    let table = |id: u32, more: &str| {
        format!("table {id} \"Twin\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n{more}}}\n")
    };
    let ext = "tableextension 70021 \"Twin Ext\" extends \"Twin\"\n{\n    procedure Go()\n    begin\n        Modify();\n    end;\n}\n";
    let ws = Ws::new(&[("Twin.Table.al", &table(50160, ""))]);
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", DEP_LIB),
        ("src/Twin.Table.al", &table(70020, "")),
        ("src/TwinExt.TableExt.al", ext),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let more = "\n    procedure More()\n    begin\n    end;\n";
    s_edit(
        &mut s,
        &ws,
        "another procedure",
        |w| w.write("Twin.Table.al", &table(50160, more)),
        false,
        0,
    );
    let other = table(50160, more).replacen("\"Twin\"", "\"Other\"", 1);
    ws.write("Twin.Table.al", &other);
    let r = refresh_and_compare(&mut s, &ws, "one of the name");
    assert!(!r.dependency_rule, "one of the name: resolved again");
    ws.write("Twin.Table.al", &table(50160, more));
    let r = refresh_and_compare(&mut s, &ws, "two of the name again");
    assert!(!r.dependency_rule, "two of the name again: resolved again");
}

const DEP_GHOST_USER: &str = "codeunit 70012 \"Dep Ghost User\"\n{\n    procedure CallG(X: Interface \"Ghost I\")\n    begin\n        X.M();\n    end;\n}\n";
const WS_GHOST: &str = "interface \"Ghost I\"\n{\n    procedure M();\n}\n\ncodeunit 50151 \"Ghost Impl\" implements \"Ghost I\"\n{\n    procedure M()\n    begin\n    end;\n}\n";

/// ENG-152: a dependency names an interface it cannot see, so its binding
/// falls back to every interface of that name in the program, the
/// workspace's included. A workspace `Ghost I` (and implementer) added, then
/// removed, changes that binding: the dependency file is re-resolved, and
/// the session equals cold.
///
/// Mutation (2026-11-20): `bind_interface`'s replay record dropped (the
/// facade answers without recording `BindInterface`) -> "ghost added": the
/// warm program differs from cold, both modes (red); restored, green.
fn an_unseen_interface_binding_follows_the_workspace(mode: MemoryMode) {
    let ws = base_ws();
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", DEP_LIB),
        ("src/DepGhostUser.Codeunit.al", DEP_GHOST_USER),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    s_edit(
        &mut s,
        &ws,
        "ghost added",
        |w| w.write("Ghost.Interface.al", WS_GHOST),
        true,
        1,
    );
    s_edit(
        &mut s,
        &ws,
        "ghost removed",
        |w| w.remove("Ghost.Interface.al"),
        true,
        1,
    );
}

/// A workspace closed enum implementing the dependency's interface: its
/// extensibility and its implementation map change what the dependency
/// caller's dispatch reads (`unmapped_enum_implementers`).
fn dependency_dispatch_over_a_workspace_enum(mode: MemoryMode) {
    let e = "enum 50140 \"WS Kind\" implements \"Dep I\"\n{\n    Extensible = false;\n    value(0; A) { Implementation = \"Dep I\" = \"Impl\"; }\n}\n";
    let ws = base_ws();
    ws.write("Kind.Enum.al", e);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    // A mapped enum is never "unmapped", closed or not: the dispatch's
    // answers are the same, so no dependency file is re-resolved.
    s_edit(
        &mut s,
        &ws,
        "extensible",
        |w| w.edit("Kind.Enum.al", "Extensible = false;", "Extensible = true;"),
        false,
        0,
    );
    // Closed again with a value mapped to no codeunit: the dispatch site's
    // `interface_unmapped_enums` fact now names it.
    s_edit(
        &mut s,
        &ws,
        "closed, unmapped",
        |w| {
            w.edit("Kind.Enum.al", "Extensible = true;", "Extensible = false;");
            w.edit("Kind.Enum.al", "= \"Impl\"", "= \"Nowhere\"");
        },
        false,
        1,
    );
    s_edit(
        &mut s,
        &ws,
        "mapped again",
        |w| w.edit("Kind.Enum.al", "= \"Nowhere\"", "= \"Impl\""),
        false,
        1,
    );
}

/// T-demand-transitive: a body edit moves the workspace's dependency call from
/// `A` (W) to `B` (D1, which reaches `C`: D2), then removes it (contraction).
/// The demand is computed whole every revision, from the reused dependency
/// edges.
fn demand_expansion_and_contraction(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit("Caller.Codeunit.al", "        D.A();", "        D.B();");
    let r = refresh_and_compare(&mut s, &ws, "W -> D1 -> D2");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert!(!r.dependency_bodies_resolved);
    ws.edit("Caller.Codeunit.al", "        D.B();", "");
    let r = refresh_and_compare(&mut s, &ws, "contraction");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    ws.edit(
        "Caller.Codeunit.al",
        "        C.Q();",
        "        C.Q();\n        D.Raise();",
    );
    refresh_and_compare(&mut s, &ws, "dependency raiser reached");
}

/// The dependency raises an event the workspace subscribes to: a body edit in
/// the subscriber (B), then a second subscriber (S).
fn dependency_raiser_and_subscriber_edits(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Sub.Codeunit.al",
        "    begin\n    end;",
        "    var\n        C: Codeunit \"Callee\";\n    begin\n        C.Q();\n    end;",
    );
    let r = refresh_and_compare(&mut s, &ws, "subscriber body");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    ws.edit(
        "Sub.Codeunit.al",
        "}\n",
        "\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Dep Lib\", 'OnDepEvent', '', false, false)]\n    local procedure Handle2()\n    begin\n    end;\n}\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "second subscriber");
    assert_eq!(r.class, ChangeClass::Declaration);
}

/// The event-flow edges are rerun whole every revision (§6.5). The
/// counterexample to every finer rule keyed on the PUBLISHER's file or on the
/// class: text inserted above the workspace subscriber (B, its projection
/// kept) moves its declaration, and the edge of the DEPENDENCY publisher
/// `OnDepEvent` (whose file, package and projection are unchanged) carries
/// the subscriber's span as its route witness, so the edge changes. Reusing
/// the previous revision's event-flow edges under B, or recomputing only the
/// publishers in changed files, would keep the stale span.
fn event_flow_edge_of_an_unchanged_publisher_moves_under_b(mode: MemoryMode) {
    use crate::program::resolve::edge::EdgeKind;
    let ws = base_ws();
    let edge = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        let e: Vec<String> = p
            .body()
            .all_edges()
            .filter(|e| {
                e.edge.kind == EdgeKind::EventFlow && e.edge.from.name_lc.as_str() == "ondepevent"
            })
            .map(|e| format!("{:?}", e.edge))
            .collect();
        assert_eq!(e.len(), 1, "precondition: one edge for the publisher");
        e[0].clone()
    };
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let before = edge(&ws);
    ws.edit(
        "Sub.Codeunit.al",
        "    [EventSubscriber",
        "\n\n\n    [EventSubscriber",
    );
    assert_ne!(
        edge(&ws),
        before,
        "precondition: the unchanged publisher's edge moves with its subscriber"
    );
    let r = refresh_and_compare(&mut s, &ws, "lines above the subscriber");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(r.changed, vec!["src/Sub.Codeunit.al".to_string()]);
}

/// Several routines per file and a duplicate id (`#if` arms declare one
/// procedure twice): a body edit in one arm is B, the duplicate's rows stay
/// as cold builds them.
fn duplicate_ids_across_if_arms(mode: MemoryMode) {
    let dup = "codeunit 50105 \"Dup\"\n{\n#if A\n    procedure Twice()\n    var\n        C: Codeunit \"Callee\";\n    begin\n        C.Q();\n    end;\n#else\n    procedure Twice()\n    begin\n    end;\n#endif\n\n    procedure Other()\n    begin\n        Twice();\n    end;\n}\n";
    let ws = Ws::new(&[
        ("Callee.Codeunit.al", CALLEE),
        ("Caller.Codeunit.al", CALLER),
        ("Dup.Codeunit.al", dup),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "Dup.Codeunit.al",
        "        C.Q();",
        "        C.Q();\n        C.Q();",
    );
    let r = refresh_and_compare(&mut s, &ws, "one arm's body");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    ws.edit(
        "Callee.Codeunit.al",
        "    procedure Q()",
        "\n    procedure Q()",
    );
    let r = refresh_and_compare(&mut s, &ws, "callee moves under the duplicate");
    assert_eq!(r.class, ChangeClass::BodyOnly);
}

/// ENG-1178: the widest access of a routine's `#if` copies follows an edit that adds or removes a
/// copy, stays on rows the cache gives back, and is on a dependency's rows too.
fn the_widest_access_follows_edits(mode: MemoryMode) {
    type Access = Option<&'static str>;
    let of = |m: &CrossAppProgram, name: &str| -> Vec<(Access, Access)> {
        (m.resolved.workspace.routines.iter())
            .filter(|r| r.name == name)
            .map(|r| (r.written_access(), r.widest_access()))
            .collect()
    };
    let (local, internal) = (Some("local"), Some("internal"));
    let one = "    local procedure Half()\n    begin\n    end;\n";
    let two = "#if X\n    local procedure Half()\n    begin\n    end;\n#else\n    procedure Half()\n    begin\n    end;\n#endif\n";
    let ws = base_ws();
    ws.write(
        "Acc.Codeunit.al",
        &format!("codeunit 50106 \"Acc\"\n{{\n{one}}}\n"),
    );
    let a = "    procedure A()\n    begin\n    end;\n";
    let lib = DEP_LIB.replacen(
        a,
        &format!("#if X\n{a}#else\n    internal procedure A()\n    begin\n    end;\n#endif\n"),
        1,
    );
    assert_ne!(lib, DEP_LIB);
    ws.write_dep(&[("src/DepLib.Codeunit.al", &lib)]);
    let dep = [(None, None), (internal, None)];

    let mut s = WorkspaceSession::with_mode(mode);
    let (_, m) = refresh_compared(&mut s, &ws, "cold, one copy");
    assert_eq!(of(&m, "Half"), [(local, local)]);
    assert_eq!(of(&m, "A"), dep);

    ws.edit("Acc.Codeunit.al", one, two);
    let (r, m) = refresh_compared(&mut s, &ws, "a public copy added");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(of(&m, "Half"), [(local, None), (None, None)]);
    assert_eq!(of(&m, "A"), dep);

    ws.edit(
        "Caller.Codeunit.al",
        "        C.Q();",
        "        C.Q();\n        C.Q();",
    );
    let (r, m) = refresh_compared(&mut s, &ws, "another file's body");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(of(&m, "Half"), [(local, None), (None, None)]);
    assert_eq!(of(&m, "A"), dep);

    ws.edit("Acc.Codeunit.al", two, one);
    let (_, m) = refresh_compared(&mut s, &ws, "the public copy removed");
    assert_eq!(of(&m, "Half"), [(local, local)]);
}

/// Engine limits B2 (`split_decls`): a change of one file's subscription
/// starts a split (the other file's routine moves to its own node) and ends
/// it again. An unchanged file's resolution and rows depend on the split only
/// through what its reads recorded, so each refresh must equal a cold build.
fn a_subscription_change_starts_and_ends_a_split(mode: MemoryMode) {
    let publisher = "codeunit 50120 \"Pub\"\n{\n    procedure Raise()\n    begin\n        OnX();\n        OnY();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnX()\n    begin\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnY()\n    begin\n    end;\n}\n";
    let a = "#if A\ncodeunit 50121 \"HSub\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pub\", 'OnX', '', false, false)]\n    procedure H()\n    begin\n    end;\n}\n#endif\n";
    let b = "#if not A\ncodeunit 50121 \"HSub\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Pub\", 'OnX', '', false, false)]\n    procedure H()\n    var\n        C: Codeunit \"Callee\";\n    begin\n        C.Q();\n    end;\n}\n#endif\n";
    let caller = "codeunit 50122 \"HCaller\"\n{\n    procedure Go()\n    var\n        S: Codeunit \"HSub\";\n    begin\n        S.H();\n    end;\n}\n";
    let ws = Ws::new(&[
        ("Callee.Codeunit.al", CALLEE),
        ("Pub.Codeunit.al", publisher),
        ("HA.Codeunit.al", a),
        ("HB.Codeunit.al", b),
        ("HCaller.Codeunit.al", caller),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold, one routine");
    ws.edit("HB.Codeunit.al", "'OnX'", "'OnY'");
    let r = refresh_and_compare(&mut s, &ws, "the split starts");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.edit("HB.Codeunit.al", "'OnY'", "'OnX'");
    let r = refresh_and_compare(&mut s, &ws, "the split ends");
    assert_eq!(r.class, ChangeClass::Declaration);
}

const HOLDER: &str = "interface \"H Evaluator\"\n{\n    procedure Evaluate(): Text;\n}\ncodeunit 50311 \"H Real\" implements \"H Evaluator\"\n{\n    procedure Evaluate(): Text\n    begin\n        exit('x');\n    end;\n}\ncodeunit 50312 \"H Other\" implements \"H Evaluator\"\n{\n    procedure Evaluate(): Text\n    begin\n        exit('w');\n    end;\n}\ncodeunit 50313 \"H Holder\"\n{\n    Access = Internal;\n\n    var\n        Evaluator: Interface \"H Evaluator\";\n\n    internal procedure SetEvaluator(NewEvaluator: Interface \"H Evaluator\")\n    begin\n        Evaluator := NewEvaluator;\n    end;\n\n    internal procedure Lookup(): Text\n    begin\n        exit(Evaluator.Evaluate());\n    end;\n}\n";
const HOLDER_CALLER: &str = "codeunit 50314 \"H Caller\"\n{\n    procedure Go(): Text\n    var\n        Real: Codeunit \"H Real\";\n        Other: Codeunit \"H Other\";\n        Any: Interface \"H Evaluator\";\n        Holder: Codeunit \"H Holder\";\n    begin\n        Holder.SetEvaluator(Real);\n        exit(Holder.Lookup());\n    end;\n}\n";

/// T-refine: the holder's interface site is closed by the whole-program
/// refinement over its setter's callers. The CALLER's body moves the setter's
/// argument X -> Y -> an interface value (unprovable) -> back to X; the
/// holder's file is unchanged, its pre-refinement resolution reused, and the
/// refinement rerun every revision.
fn setter_argument_holder_refinement(mode: MemoryMode) {
    let ws = Ws::new(&[
        ("Holder.Codeunit.al", HOLDER),
        ("HolderCaller.Codeunit.al", HOLDER_CALLER),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold (X)");
    let site = |s: &mut WorkspaceSession| {
        let p = s.refresh_program(&ws.inputs()).unwrap();
        p.body()
            .site_facts
            .values()
            .find_map(|f| f.rare().interface_holder.clone())
    };
    let closed_x = site(&mut s);
    assert!(
        closed_x.is_some(),
        "precondition: the holder site is closed"
    );
    for (arg, what) in [("Other", "Y"), ("Any", "unprovable"), ("Real", "back to X")] {
        let old = ws.read("HolderCaller.Codeunit.al");
        let line = old
            .lines()
            .find(|l| l.contains("Holder.SetEvaluator("))
            .unwrap()
            .to_string();
        ws.edit(
            "HolderCaller.Codeunit.al",
            &line,
            &format!("        Holder.SetEvaluator({arg});"),
        );
        let r = refresh_and_compare(&mut s, &ws, what);
        assert_eq!(r.class, ChangeClass::BodyOnly, "{what}");
        assert_eq!(r.resolved, 1, "{what}: only the caller is resolved");
    }
    assert_eq!(
        site(&mut s),
        closed_x,
        "back to X closes the site as before"
    );
}

const TEMP_PUB: &str = "table 50890 \"TP T\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n    keys { key(PK; \"No.\") { } }\n}\n\ncodeunit 50890 \"TP Pub\"\n{\n    [IntegrationEvent(false, false)]\n    local procedure OnX(var Rec: Record \"TP T\")\n    begin\n    end;\n\n    procedure Raise()\n    var\n        Rec: Record \"TP T\" temporary;\n    begin\n        OnX(Rec);\n    end;\n}\n";
const TEMP_SUB: &str = "codeunit 50892 \"TP Sub\"\n{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"TP Pub\", 'OnX', '', false, false)]\n    local procedure Handle(var Rec: Record \"TP T\")\n    begin\n        Rec.Insert();\n    end;\n}\n";

/// The temp proof of an UNCHANGED subscriber is revoked when the raiser's body
/// passes a physical record (B), and restored when it passes a temporary one
/// again: the final passes rerun over the whole model every revision.
fn temp_proof_revocation_in_an_unchanged_subscriber(mode: MemoryMode) {
    let ws = Ws::new(&[("Pub.Codeunit.al", TEMP_PUB), ("Sub.Codeunit.al", TEMP_SUB)]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold (proven)");
    let proven = |s: &mut WorkspaceSession| {
        let inputs = ws.inputs();
        let m = crate::program::model::program_calls::cross_app_program_from(
            s.refresh_program(&inputs),
            &inputs,
            false,
            AssemblyNeeds::BASE,
        )
        .unwrap();
        let h = m
            .resolved
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Handle")
            .unwrap()
            .clone();
        h.record_variables
            .iter()
            .filter(|rv| rv.is_parameter)
            .all(|rv| crate::program::body::features::temp_state_suppresses(Some(&rv.temp_state)))
    };
    assert!(proven(&mut s), "precondition: the proof holds");
    ws.edit(
        "Pub.Codeunit.al",
        "Record \"TP T\" temporary;",
        "Record \"TP T\";",
    );
    let r = refresh_and_compare(&mut s, &ws, "revoked");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert!(!proven(&mut s), "a physical raise revokes the proof");
    ws.edit(
        "Pub.Codeunit.al",
        "        Rec: Record \"TP T\";",
        "        Rec: Record \"TP T\" temporary;",
    );
    refresh_and_compare(&mut s, &ws, "restored");
    assert!(proven(&mut s));
}

/// T-methodid: a `[MethodId(n)]` change in the callee's file is S, and changes
/// the cold output of an UNCHANGED caller that calls by method id
/// (`__alsem_mid_<n>`): were it classified B, the caller's reused resolution
/// would be stale.
fn method_id_change_through_a_synthesized_dispatch(mode: MemoryMode) {
    let lib = "codeunit 50120 \"Mid Lib\"\n{\n    [MethodId(42)]\n    procedure P()\n    begin\n    end;\n}\n";
    let caller = "codeunit 50121 \"Mid Caller\"\n{\n    procedure Go()\n    var\n        L: Codeunit \"Mid Lib\";\n    begin\n        L.\"__alsem_mid_42\"();\n    end;\n}\n";
    let ws = Ws::new(&[
        ("MidLib.Codeunit.al", lib),
        ("MidCaller.Codeunit.al", caller),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let resolved_to_p = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        p.body().all_edges().any(|e| {
            e.edge.from.name_lc.as_str() == "go"
                && e.edge.routes.iter().any(|r| {
                    matches!(&r.target, crate::program::resolve::edge::RouteTarget::Routine(t) if t.name_lc.as_str() == "p")
                })
        })
    };
    assert!(
        resolved_to_p(&ws),
        "precondition: the synthesized call binds by id 42"
    );
    ws.edit("MidLib.Codeunit.al", "[MethodId(42)]", "[MethodId(43)]");
    assert!(!resolved_to_p(&ws), "precondition: the cold output changes");
    let r = refresh_and_compare(&mut s, &ws, "method id 42 -> 43");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.edit(
        "MidLib.Codeunit.al",
        "[MethodId(43)]",
        "[TryFunction]\n    [MethodId(42)]",
    );
    let r = refresh_and_compare(&mut s, &ws, "back to 42, now a TryFunction");
    assert_eq!(r.class, ChangeClass::Declaration);
}

const ENUM_I: &str = "interface \"EI Shape\"\n{\n    procedure Area(): Integer;\n}\ncodeunit 50131 \"EI Square\" implements \"EI Shape\"\n{\n    procedure Area(): Integer\n    begin\n        exit(4);\n    end;\n}\ncodeunit 50132 \"EI Circle\" implements \"EI Shape\"\n{\n    procedure Area(): Integer\n    begin\n        exit(3);\n    end;\n}\n";
const ENUM_E: &str = "enum 50130 \"EI Kind\" implements \"EI Shape\"\n{\n    Extensible = false;\n    value(0; Square) { Implementation = \"EI Shape\" = \"EI Square\"; }\n    value(1; Circle) { Implementation = \"EI Shape\" = \"EI Circle\"; }\n}\n";
const ENUM_USE: &str = "codeunit 50133 \"EI Use\"\n{\n    procedure Go(K: Enum \"EI Kind\"): Integer\n    var\n        S: Interface \"EI Shape\";\n    begin\n        S := K;\n        exit(S.Area());\n    end;\n}\n";

const DS_PORT: &str = "table 50140 \"DS T\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n}\nxmlport 50141 \"DS Port\"\n{\n    schema\n    {\n        textelement(Root)\n        {\n            tableelement(El; \"DS T\")\n            {\n                AutoSave = false;\n            }\n        }\n    }\n}\n";
const DS_USE: &str = "codeunit 50142 \"DS Use\"\n{\n    procedure Go()\n    begin\n        Xmlport.Import(Xmlport::\"DS Port\");\n    end;\n}\n";

/// B6: an XmlPort's `AutoSave` (S, its file's projection) decides whether an
/// UNCHANGED caller's import inserts: the caller's file is re-resolved, its
/// dataset operations follow. Stated precondition: the caller's file is not
/// edited, and the first revision's import writes nothing.
fn dataset_property_of_an_unchanged_caller(mode: MemoryMode) {
    let ws = Ws::new(&[("Port.al", DS_PORT), ("Use.Codeunit.al", DS_USE)]);
    let inserts = |s: &mut WorkspaceSession| -> usize {
        let inputs = ws.inputs();
        let program = s.refresh_program(&inputs).expect("session program");
        let model = s
            .refresh_model(Ok(program), &inputs, false, AssemblyNeeds::RULES)
            .expect("session model");
        model
            .resolved
            .workspace
            .routines
            .iter()
            .filter(|r| r.name == "Go")
            .flat_map(|r| &r.record_operations)
            .filter(|o| o.op == "Insert" && o.dataset_reason.is_some())
            .count()
    };
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold (no AutoSave)");
    assert_eq!(inserts(&mut s), 0, "precondition: AutoSave = false");
    ws.edit("Port.al", "AutoSave = false;", "AutoSave = true;");
    let r = refresh_and_compare(&mut s, &ws, "AutoSave on");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(inserts(&mut s), 1, "the import inserts once AutoSave is on");
}

/// An enum's extensibility and implementation map (S) close or open an
/// unchanged caller's interface dispatch.
fn enum_extensibility_and_impls(mode: MemoryMode) {
    let ws = Ws::new(&[
        ("Shapes.al", ENUM_I),
        ("Kind.Enum.al", ENUM_E),
        ("Use.Codeunit.al", ENUM_USE),
    ]);
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold (closed)");
    ws.edit("Kind.Enum.al", "Extensible = false;", "Extensible = true;");
    let r = refresh_and_compare(&mut s, &ws, "extensible");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.edit("Kind.Enum.al", "Extensible = true;", "Extensible = false;");
    ws.edit("Kind.Enum.al", "= \"EI Circle\"", "= \"EI Square\"");
    let r = refresh_and_compare(&mut s, &ws, "remapped");
    assert_eq!(r.class, ChangeClass::Declaration);
}

/// ENG-915: whether a dependency page's expression runs code does not depend on
/// the workspace: `Token.IsObject` is the platform's method, also when the
/// workspace has a routine of that name. The session keeps the answer with the
/// dependency tier, so it must equal a cold build's after the routine is added
/// and after it is gone again.
///
/// "Call Page" calls the dependency's own `M` through an interface: it runs
/// code, and does so too when the workspace has an `M`.
///
/// DISCRIMINATION: `expression_calls` counting the workspace's routines for a
/// dependency (`unseen` `None`) fails "the routine is added"; counting only
/// routines with parentheses loses "Call Page".
fn a_dependency_expression_does_not_see_a_workspace_routine(mode: MemoryMode) {
    let page = |id: u32, name: &str, source: &str, var: &str| {
        format!(
            "page {id} \"{name}\"\n{{\n    layout\n    {{\n        area(Content)\n        {{\n            field(F; {source}) {{ }}\n        }}\n    }}\n    var\n        {var};\n}}\n"
        )
    };
    let ws = base_ws();
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", DEP_LIB),
        (
            "src/TokPage.Page.al",
            &page(70020, "Tok Page", "Token.IsObject", "Token: JsonToken"),
        ),
        (
            "src/CallPage.Page.al",
            &page(70021, "Call Page", "X.M", "X: Interface \"Dep I\""),
        ),
    ]);
    let refresh_and_compare = |s: &mut WorkspaceSession, ws: &Ws, what: &str| {
        let r = refresh_and_compare(s, ws, what);
        let model = s
            .refresh(&ws.inputs(), false, COMPARED)
            .expect("the session's model");
        assert_eq!(
            model.resolved.events.graph.expression_runs,
            [("page".to_string(), "call page".to_string())].into(),
            "{what}: the objects whose run may evaluate a call"
        );
        r
    };
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    // `Impl` has an `M` as well: the same name in both apps.
    let added = "    procedure IsObject(): Boolean\n    begin\n    end;\n\n    procedure M()\n    begin\n    end;\n";
    ws.edit(
        "Callee.Codeunit.al",
        "    procedure Q()",
        &format!("{added}\n    procedure Q()"),
    );
    let r = refresh_and_compare(&mut s, &ws, "the routine is added");
    assert_eq!(r.class, ChangeClass::Declaration, "the tier is kept");
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold with the routine");
    ws.edit("Callee.Codeunit.al", &format!("{added}\n"), "");
    refresh_and_compare(&mut s, &ws, "the routine is gone");
}

/// ENG-915: only the workspace's own routines are left out. A dependency read
/// from a source folder counts for the others, and the answer follows an edit
/// in the folder (today such a tier is never kept: ENG-368).
///
/// DISCRIMINATION: `expression_calls` leaving out every app but the
/// expression's own fails "the folder gets the routine".
fn a_source_folder_routine_counts_for_a_dependency_expression(mode: MemoryMode) {
    let ws = base_ws();
    ws.write_dep(&[
        ("src/DepLib.Codeunit.al", DEP_LIB),
        (
            "src/TokPage.Page.al",
            "page 70020 \"Tok Page\"\n{\n    layout { area(Content) { field(F; Token.IsObject) { } } }\n    var\n        Token: JsonToken;\n}\n",
        ),
    ]);
    let folder = ws.root.parent().unwrap().join("srcdep");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("app.json"),
        r#"{"id":"5e550000-0000-4000-8000-0000000000aa","name":"Src Dep","publisher":"probe","version":"1.0.0.0"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.root.join(crate::program::source_deps::CONFIG_FILE),
        r#"{ "sources": ["../srcdep"] }"#,
    )
    .unwrap();
    let mut s = WorkspaceSession::with_mode(mode);
    for (what, routine, runs) in [
        ("cold", "Other", false),
        ("the folder gets the routine", "IsObject", true),
        ("the folder loses it", "Another", false),
    ] {
        std::fs::write(
            folder.join("S.Codeunit.al"),
            format!(
                "codeunit 50300 \"Src Lib\"\n{{\n    procedure {routine}(): Boolean\n    begin\n    end;\n}}\n"
            ),
        )
        .unwrap();
        refresh_and_compare(&mut s, &ws, what);
        let model = s
            .refresh(&ws.inputs(), false, COMPARED)
            .expect("the session's model");
        let want = runs.then(|| ("page".to_string(), "tok page".to_string()));
        assert_eq!(
            model.resolved.events.graph.expression_runs,
            want.into_iter().collect(),
            "{what}: the objects whose run may evaluate a call"
        );
    }
}

/// A page whose one field shows `source`.
fn expression_page(id: u32, name: &str, source: &str, var: &str) -> String {
    format!(
        "page {id} \"{name}\"\n{{\n    layout {{ area(Content) {{ field(F; {source}) {{ }} }} }}\n    var\n        {var};\n}}\n"
    )
}

/// Writes the package `app` (GUID, name) at `version` with the source `files`;
/// `needs`: the app (GUID, name) its manifest depends on. Gives its path.
fn write_app(
    ws: &Ws,
    app: (&str, &str),
    version: &str,
    needs: Option<(&str, &str)>,
    files: &[String],
) -> PathBuf {
    use crate::engine::deps::app_package_zip::test_apps;
    let needs = needs.map_or(String::new(), |(guid, name)| {
        format!(
            r#"<Dependencies><Dependency Id="{guid}" Name="{name}" Publisher="probe" MinVersion="1.0.0.0" /></Dependencies>"#
        )
    });
    let manifest = test_apps::manifest_xml(app.0, app.1)
        .replace("28.4.53241.53758", version)
        .replace("</Package>", &format!("{needs}</Package>"));
    let names: Vec<String> = (0..files.len()).map(|i| format!("src/F{i}.al")).collect();
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("NavxManifest.xml", manifest.as_bytes()),
        ("SymbolReference.json", br#"{"Pages":[]}"#),
    ];
    entries.extend((names.iter().zip(files)).map(|(n, f)| (n.as_str(), f.as_bytes())));
    let path = (ws.root).join(format!(".alpackages/Microsoft_{}_{version}.app", app.1));
    std::fs::write(&path, test_apps::build_app(&entries)).unwrap();
    path
}

/// [`refresh_and_compare`], and the pages whose run may evaluate a call are `runs`.
fn refresh_expecting_runs(
    s: &mut WorkspaceSession,
    ws: &Ws,
    what: &str,
    runs: &[&str],
) -> ChangeClass {
    let class = refresh_and_compare(s, ws, what).class;
    let model = s
        .refresh(&ws.inputs(), false, COMPARED)
        .expect("the session's model");
    assert_eq!(
        model.resolved.events.graph.expression_runs,
        runs.iter()
            .map(|n| ("page".to_string(), n.to_string()))
            .collect(),
        "{what}: the objects whose run may evaluate a call"
    );
    class
}

/// ENG-915: a loaded app the workspace does not require (a test app) may call
/// it, so its expressions are read on every build and not kept with the
/// dependency tier. "Above Page" calls a workspace procedure by its type.
/// "Above Token", in an app that depends on the first one only, calls by a
/// name on a receiver al-sem cannot type; it counts also when the app between
/// it and the workspace is not loaded.
///
/// DISCRIMINATION: keeping these apps' answer too (no "other" app) fails
/// "cold"; reading them with the workspace left out (`Some(workspace)`) fails
/// there too; keeping their answer beside reading them fails "the procedures
/// are gone"; taking only the apps whose loaded dependencies reach the
/// workspace fails "the app between is not loaded".
fn an_app_above_the_workspace_is_read_on_every_build(mode: MemoryMode) {
    let ws = base_ws();
    const ABOVE: (&str, &str) = ("5e550000-0000-4000-8000-0000000000ab", "Above App");
    const TWO_ABOVE: (&str, &str) = ("5e550000-0000-4000-8000-0000000000ad", "Two Above App");
    let typed = expression_page(70030, "Above Page", "C.Help()", "C: Codeunit \"Callee\"");
    let own = Some((WS_GUID, "Session Ws"));
    let between = write_app(&ws, ABOVE, "1.0.0.0", own, &[typed]);
    let token = expression_page(70031, "Above Token", "Token.IsObject", "Token: JsonToken");
    write_app(&ws, TWO_ABOVE, "1.0.0.0", Some(ABOVE), &[token]);
    let added = "    procedure Help(): Boolean\n    begin\n    end;\n\n    procedure IsObject(): Boolean\n    begin\n    end;\n\n";
    let with_added = format!("{added}    procedure Q()");
    ws.edit("Callee.Codeunit.al", "    procedure Q()", &with_added);
    let both = ["above page", "above token"];
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_expecting_runs(&mut s, &ws, "cold", &both);
    ws.edit("Callee.Codeunit.al", added, "");
    let class = refresh_expecting_runs(&mut s, &ws, "the procedures are gone", &[]);
    assert_eq!(class, ChangeClass::Declaration, "the tier is kept");
    ws.edit("Callee.Codeunit.al", "    procedure Q()", &with_added);
    refresh_expecting_runs(&mut s, &ws, "the procedures are back", &both);
    std::fs::remove_file(between).unwrap();
    let what = "the app between is not loaded";
    refresh_expecting_runs(&mut s, &ws, what, &["above token"]);
}

/// ENG-915: the kept answer is that of the apps the workspace requires, so it
/// does not outlive a change of them: the same packages under an `app.json`
/// that gains and loses a dependency, and a required app at another version.
/// "Side Call" calls its own app's codeunit: it always counts. "Side Token"
/// calls by a name the workspace has: it counts only while the app is not
/// required. An older package of the workspace itself is not loaded, and a
/// required app that still lists the workspace is read on every build.
///
/// DISCRIMINATION: using the kept answer whatever its `others` are fails "the
/// app is required"; keeping the answer of a required app that lists the
/// workspace fails "the listed workspace gets the routine".
fn the_kept_expression_answer_follows_the_required_apps(mode: MemoryMode) {
    const SIDE: (&str, &str) = ("5e550000-0000-4000-8000-0000000000ae", "Side App");
    const OWN: (&str, &str) = (WS_GUID, "Session Ws");
    let ws = base_ws();
    ws.edit(
        "Callee.Codeunit.al",
        "    procedure Q()",
        "    procedure IsObject(): Boolean\n    begin\n    end;\n\n    procedure Q()",
    );
    let lib =
        "codeunit 70040 \"Side Lib\"\n{\n    procedure Help(): Boolean\n    begin\n    end;\n}\n";
    let side = |call: &str| {
        [
            lib.to_string(),
            expression_page(70041, call, "C.Help()", "C: Codeunit \"Side Lib\""),
            expression_page(70042, "Side Token", "Token.IsObject", "Token: JsonToken"),
        ]
    };
    let first = write_app(&ws, SIDE, "1.0.0.0", None, &side("Side Call"));
    let old = expression_page(70043, "Old Own", "C.Help()", "C: Codeunit \"Side Lib\"");
    write_app(&ws, OWN, "0.9.0.0", None, &[old]);
    let app_json = ws.root.join("app.json");
    let without = std::fs::read_to_string(&app_json).unwrap();
    let with = without.replace(
        r#""dependencies":["#,
        &format!(
            r#""dependencies":[{{"id":"{}","name":"{}","publisher":"Microsoft","version":"1.0.0.0"}},"#,
            SIDE.0, SIDE.1
        ),
    );
    assert_ne!(without, with, "precondition: another dependency");
    let mut s = WorkspaceSession::with_mode(mode);
    // Held here, as another user of the tier would: the session drops its own.
    let tier = |s: &WorkspaceSession| Arc::clone(&s.retained.as_ref().unwrap()._tier);
    let both = ["side call", "side token"];
    refresh_expecting_runs(&mut s, &ws, "the app is not required", &both);
    let held = tier(&s);
    std::fs::write(&app_json, &with).unwrap();
    refresh_expecting_runs(&mut s, &ws, "the app is required", &["side call"]);
    assert!(Arc::ptr_eq(&held, &tier(&s)), "precondition: the same tier");
    std::fs::write(&app_json, &without).unwrap();
    refresh_expecting_runs(&mut s, &ws, "it is not required any more", &both);
    assert!(Arc::ptr_eq(&held, &tier(&s)), "precondition: the same tier");
    std::fs::write(&app_json, &with).unwrap();
    refresh_expecting_runs(&mut s, &ws, "required again", &["side call"]);
    std::fs::remove_file(first).unwrap();
    let second = write_app(&ws, SIDE, "2.0.0.0", None, &side("New Call"));
    refresh_expecting_runs(&mut s, &ws, "another version", &["new call"]);
    std::fs::remove_file(second).unwrap();
    let circle = expression_page(70044, "Circle", "C.Later()", "C: Codeunit \"Callee\"");
    write_app(&ws, SIDE, "3.0.0.0", Some(OWN), &[circle]);
    refresh_expecting_runs(&mut s, &ws, "a required app lists the workspace", &[]);
    ws.edit(
        "Callee.Codeunit.al",
        "    procedure Q()",
        "    procedure Later()\n    begin\n    end;\n\n    procedure Q()",
    );
    let what = "the listed workspace gets the routine";
    let class = refresh_expecting_runs(&mut s, &ws, what, &["circle"]);
    assert_eq!(class, ChangeClass::Declaration, "the tier is kept");
}

/// P: the dependency package changes (a new procedure); the session rebuilds.
/// A `roots.config.json` change alone is B with nothing re-resolved, and the
/// model reads the new config.
fn package_change_rebuilds_and_roots_config_is_b(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    // The stamp is taken from mtime and length: a longer package.
    let lib2 = DEP_LIB.replace(
        "    local procedure C()",
        "    procedure D()\n    begin\n    end;\n\n    local procedure C()",
    );
    ws.write_dep(&[("src/DepLib.Codeunit.al", &lib2)]);
    ws.edit("Caller.Codeunit.al", "        D.A();", "        D.D();");
    let r = refresh_and_compare(&mut s, &ws, "package change");
    assert_eq!(r.class, ChangeClass::Package);
    assert!(r.dependency_bodies_resolved);
    std::fs::write(
        ws.root.join("roots.config.json"),
        r#"{"roots":[{"routine":"Caller.Go","kind":"api"}]}"#,
    )
    .unwrap();
    let r = refresh_and_compare(&mut s, &ws, "roots config");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!((r.parsed, r.resolved), (0, 0));
}

/// ENG-566: a dependency extension's routine sees its base's `protected var`
/// (what a label's ordinal is read from) through the session's own hand-off,
/// and the package that reorders its members, the extension's text unchanged,
/// moves it. The answer this feeds is pinned cold by `cli_eng493_*`.
///
/// DISCRIMINATION: `inherited_protected` left empty in `dep_record`'s
/// bindings fails "the session's type".
fn inherited_protected_vars_of_a_dependency_follow_the_package(mode: MemoryMode) {
    let ext = "tableextension 70011 \"Pv Ext\" extends \"Pv Base\"\n{\n    procedure Other(): Integer\n    begin\n        exit(Status::Open);\n    end;\n}\n";
    let base = |members: &str| {
        format!(
            "table 70010 \"Pv Base\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    protected var\n        Status: Option {members};\n}}\n"
        )
    };
    let caller = "codeunit 50150 \"Pv Use\"\n{\n    procedure Go()\n    var\n        B: Record \"Pv Base\";\n    begin\n        B.Other();\n    end;\n}\n";
    let ws = Ws::new(&[("PvUse.Codeunit.al", caller)]);
    let mut s = WorkspaceSession::with_mode(mode);
    for members in ["A,B,Open", "Open,A,B,Closed"] {
        ws.write_dep(&[
            ("src/DepLib.Codeunit.al", DEP_LIB),
            ("src/PvBase.Table.al", &base(members)),
            ("src/PvExt.TableExt.al", ext),
        ]);
        let r = refresh_and_compare(&mut s, &ws, members);
        assert_eq!(r.class, ChangeClass::Package);
        let inputs = ws.inputs();
        let model = s
            .refresh(&inputs, false, COMPARED)
            .expect("the session's model");
        let other = model
            .resolved
            .workspace
            .routines
            .iter()
            .find(|r| r.name == "Other")
            .expect("precondition: the dependency routine is in the model");
        let status = other
            .variables
            .find(|v| v.name == "status")
            .map(|v| al_syntax::fold_identifier(&v.declared_type.replace(' ', "")));
        assert_eq!(
            status,
            Some(format!("option{}", al_syntax::fold_identifier(members))),
            "the session's type"
        );
    }
}

/// The coverage config (`al-sem.coverage.yaml`) appearing, and a nested
/// `app.json` added under the root (the manifest's `app.json-paths`), are
/// each B alone: no file is parsed or resolved again (agent-tasks design
/// §2.3: the freshness check's class for `coverage-config` and
/// `app-json-paths` is the session's, pinned here).
fn coverage_config_and_nested_app_json_are_b(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    std::fs::write(ws.root.join("al-sem.coverage.yaml"), "rules: []\n").unwrap();
    let r = refresh_and_compare(&mut s, &ws, "coverage config");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!((r.parsed, r.resolved), (0, 0));
    std::fs::create_dir_all(ws.root.join("nested")).unwrap();
    std::fs::write(
        ws.root.join("nested/app.json"),
        r#"{"id":"eeeeeeee-0000-4000-8000-000000000001","name":"N","publisher":"t","version":"1.0.0.0"}"#,
    )
    .unwrap();
    let r = refresh_and_compare(&mut s, &ws, "nested app.json");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!((r.parsed, r.resolved), (0, 0));
}

/// ENG-381: an `app.json` newline is P, but no AL file changed: the trees are
/// kept and none is reported. A file edited, and one removed, together with
/// `app.json` are.
///
/// DISCRIMINATION: `trees_before` left empty fails "no file changed" (every
/// file parsed and reported); the removed-files loop under P dropped fails
/// "only what moved".
fn app_json_change_keeps_the_workspace_trees(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let newline = |ws: &Ws| {
        let app = std::fs::read_to_string(ws.root.join("app.json")).unwrap();
        std::fs::write(ws.root.join("app.json"), app + "\n").unwrap();
    };
    newline(&ws);
    let r = refresh_and_compare(&mut s, &ws, "app.json newline");
    assert_eq!(r.class, ChangeClass::Package);
    assert_eq!((r.parsed, r.changed), (0, Vec::new()), "no file changed");
    assert_eq!(r.resolved, 4, "every file is resolved again");
    newline(&ws);
    ws.edit("Callee.Codeunit.al", "exit(X);", "exit(X + 1);");
    ws.remove("Sub.Codeunit.al");
    let r = refresh_and_compare(&mut s, &ws, "app.json and two files");
    assert_eq!(r.class, ChangeClass::Package);
    assert_eq!(
        (r.parsed, r.changed),
        (
            1,
            vec![
                "src/Callee.Codeunit.al".to_string(),
                "src/Sub.Codeunit.al".to_string()
            ]
        ),
        "only what moved"
    );
}

/// The root `app.json` is a P input: any change rebuilds (A-S is taken
/// conservatively as P in this prefix).
fn app_json_change_is_p(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let app = std::fs::read_to_string(ws.root.join("app.json")).unwrap();
    std::fs::write(
        ws.root.join("app.json"),
        app.replace(
            "\"version\":\"1.0.0.0\",\"dependencies\"",
            "\"version\":\"1.0.0.1\",\"dependencies\"",
        ),
    )
    .unwrap();
    let r = refresh_and_compare(&mut s, &ws, "app.json");
    assert_eq!(r.class, ChangeClass::Package);
}

/// An `app.json` change a per-file resolution reads (G28: an `Access =
/// Internal` interface is closed only while every `internalsVisibleTo` friend
/// is loaded): naming an unloaded friend reopens an UNCHANGED caller's
/// dispatch. Taken as P, the caller is resolved again; were it B, its reused
/// resolution would keep the closed site.
fn app_json_friend_reopens_an_internal_interface(mode: MemoryMode) {
    let i = "interface \"G28 I\"\n{\n    Access = Internal;\n    procedure M();\n}\ncodeunit 50140 \"G28 Impl\" implements \"G28 I\"\n{\n    procedure M()\n    begin\n    end;\n}\n";
    let use_ = "codeunit 50141 \"G28 Use\"\n{\n    procedure Go(X: Interface \"G28 I\")\n    begin\n        X.M();\n    end;\n}\n";
    let ws = Ws::new(&[("G28.al", i), ("Use.Codeunit.al", use_)]);
    let closed = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        p.body()
            .site_facts
            .values()
            .any(|f| !f.rare().interface_closed_over.is_empty())
    };
    assert!(
        closed(&ws),
        "precondition: the internal interface is closed"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold (closed)");
    let app = std::fs::read_to_string(ws.root.join("app.json")).unwrap();
    std::fs::write(
        ws.root.join("app.json"),
        app.replace(
            "\"dependencies\"",
            "\"internalsVisibleTo\":[{\"id\":\"5e550000-0000-4000-8000-0000000000ff\",\"name\":\"Friend\",\"publisher\":\"probe\"}],\"dependencies\"",
        ),
    )
    .unwrap();
    assert!(!closed(&ws), "precondition: an unloaded friend reopens it");
    let r = refresh_and_compare(&mut s, &ws, "friend named");
    assert_eq!(r.class, ChangeClass::Package);
}

/// T-loc's guard on the re-materialization itself (§6.5, round-6 NEW 2): it
/// rewrites ONLY a `SourceSpan` witness of a routine route, from the current
/// surface; a symbol-only callee's `AbiSymbol` and a source-tier miss's `None`
/// stay as they are; a `SourceSpan` whose routine the surface no longer has is
/// a failure, never a manufactured zero-span witness. Hand-stated edges.
#[test]
fn rematerialize_touches_only_source_witnesses() {
    use crate::program::resolve::edge::{Route, RouteTarget, Witness};
    use crate::program::resolve::full::rematerialize_witnesses;
    let ws = base_ws();
    let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
    let surface = p.body().ctx.decl_surface();
    let mut edges: Vec<_> = p.body().all_edges().cloned().collect();
    let with_source = edges
        .iter()
        .position(|e| {
            e.edge.routes.iter().any(|r| {
                matches!(
                    (&r.target, &r.witness),
                    (RouteTarget::Routine(_), Witness::SourceSpan { .. })
                )
            })
        })
        .expect("precondition: a source witness");
    // Every witness stale: span zeroed, file renamed.
    let mut stale = edges.clone();
    for e in &mut stale {
        for r in &mut e.edge.routes {
            if let Witness::SourceSpan { file, span } = &mut r.witness {
                *file = "stale.al".to_string();
                *span = (0, 0);
            }
        }
    }
    assert!(rematerialize_witnesses(&mut stale, &surface));
    let text = |v: &[crate::program::resolve::full::ClassifiedEdge]| format!("{v:?}");
    assert_eq!(text(&stale), text(&edges), "re-materialized = cold");

    // A route whose routine the surface lacks: a failure, the witness never
    // becomes a zero-span source witness of something else.
    let route: &mut Route = edges[with_source]
        .edge
        .routes
        .iter_mut()
        .find(|r| matches!(r.witness, Witness::SourceSpan { .. }))
        .unwrap();
    if let RouteTarget::Routine(rid) = &mut route.target {
        rid.name_lc = "no such routine".into();
    }
    assert!(!rematerialize_witnesses(&mut edges, &surface));

    // A symbol-only callee (`AbiSymbol`) and a source-tier miss (`None`) on a
    // routine route are untouched, even for a routine the surface HAS (a
    // re-materialization keyed on the target alone would rewrite them into
    // source evidence). Hand-stated by assignment on a real edge.
    let mut others = vec![p.body().all_edges().nth(with_source).unwrap().clone()];
    let base = others[0]
        .edge
        .routes
        .iter()
        .find(|r| matches!(r.witness, Witness::SourceSpan { .. }))
        .unwrap()
        .clone();
    let RouteTarget::Routine(rid) = &base.target else {
        unreachable!()
    };
    assert!(
        surface.get(rid).is_some(),
        "precondition: the surface knows the routine"
    );
    let abi = Route {
        witness: Witness::AbiSymbol {
            key: crate::program::resolve::edge::AbiRoutineKey {
                app: rid.object.app,
                object_type: "Codeunit".to_string(),
                object_number: 1,
                object_name_lc: "x".to_string(),
                routine_name_lc: rid.name_lc.to_string(),
                params_count: rid.params_count,
                param_type_fp: 0,
                routine_kind: crate::program::resolve::edge::AbiRoutineKind::Procedure,
                event_kind: crate::program::resolve::edge::AbiEventKind::None,
            },
        },
        ..base.clone()
    };
    let none = Route {
        witness: Witness::None,
        ..base
    };
    others[0].edge.routes = vec![abi, none];
    let before = text(&others);
    assert!(rematerialize_witnesses(&mut others, &surface));
    assert_eq!(text(&others), before);
}

const SYM_GUID: &str = "5e550000-0000-4000-8000-0000000000ab";
const SYM_SYMBOLS: &str = r#"{"Codeunits":[{"Id":71000,"Name":"Sym Lib","Methods":[{"Name":"S","Id":1},{"Name":"T","Id":2,"Parameters":[{"Name":"N","TypeDefinition":{"Name":"Integer"}}]}]}],"Tables":[{"Id":71001,"Name":"Sym T","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code","Subtype":{"Name":"20"}}}]}]}"#;
const SYM_CALLER: &str = "codeunit 50150 \"Sym Caller\"\n{\n    procedure Go()\n    var\n        L: Codeunit \"Sym Lib\";\n        R: Record \"Sym T\";\n    begin\n        L.S();\n        R.FindFirst();\n    end;\n}\n";

/// `base_ws` plus a SYMBOL-ONLY dependency (a package with a
/// `SymbolReference.json` and no source), called by a workspace file, so the
/// model holds an ABI block.
fn ws_with_symbol_only_dependency() -> Ws {
    use crate::engine::deps::app_package_zip::test_apps;
    let ws = base_ws();
    ws.write("SymCaller.Codeunit.al", SYM_CALLER);
    std::fs::write(
        ws.root.join("app.json"),
        format!(
            r#"{{"id":"{WS_GUID}","name":"Session Ws","publisher":"probe","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep App","publisher":"Microsoft","version":"1.0.0.0"}},{{"id":"{SYM_GUID}","name":"Sym App","publisher":"Microsoft","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let manifest = test_apps::manifest_xml(SYM_GUID, "Sym App");
    std::fs::write(
        ws.root
            .join(".alpackages")
            .join("Microsoft_Sym App_1.0.0.0.app"),
        test_apps::build_app(&[
            ("NavxManifest.xml", manifest.as_bytes()),
            ("SymbolReference.json", SYM_SYMBOLS.as_bytes()),
        ]),
    )
    .unwrap();
    ws
}

/// The ABI rows of the symbol-only dependency in the model (`dep:` units are
/// the source-bearing dependency's; the workspace's are `ws:`).
fn abi_routine_rows(x: &CrossAppProgram) -> usize {
    x.resolved
        .workspace
        .routines
        .iter()
        .filter(|r| r.app_guid.eq_ignore_ascii_case(SYM_GUID))
        .count()
}

const EN_GUID: &str = "5e550000-0000-4000-8000-0000000000ac";
const EN_SYMBOLS: &str = r#"{"EnumTypes":[{"Id":71010,"Name":"Sym Kind","Values":[{"Name":"Open","Properties":[{"Name":"Caption","Value":"Opened"}]},{"Name":"Closed","Ordinal":1}]}],"Tables":[{"Id":71011,"Name":"Sym Doc","Fields":[{"Id":1,"Name":"No.","TypeDefinition":{"Name":"Code","Subtype":{"Name":"20"}}},{"Id":2,"Name":"Kind","TypeDefinition":{"Name":"Enum","Subtype":{"Name":"Sym Kind","Id":71010}}}]}]}"#;
const EN_ENUM: &str = "enum 50190 \"WS Kind\"\n{\n    value(0; Draft) { Caption = 'Draft doc'; }\n    value(3; Final) { }\n}\n";
const EN_TABLE: &str = "table 50191 \"WS Doc\"\n{\n    fields\n    {\n        field(1; \"No.\"; Code[20]) { }\n        field(2; Kind; Enum \"WS Kind\") { }\n    }\n}\n";
const EN_USE: &str = "codeunit 50192 \"EN Use\"\n{\n    procedure Go()\n    var\n        S: Record \"Sym Doc\";\n        W: Record \"WS Doc\";\n    begin\n        S.FindFirst();\n        W.FindFirst();\n    end;\n}\n";

/// ENG-741: a field typed `Enum "X"` reaches X's values (names, ordinals,
/// captions) on the model (`ModelObject::enum_values`), for a source enum and
/// for an enum known only from a symbol-only dependency's
/// `SymbolReference.json`. The lookup is the one d66 will make: the field's
/// type names the enum, an `Enum` object of that name holds its values.
/// Stated preconditions: both fields are typed `Enum`.
///
/// Proposed DISCRIMINATIONS: `abi_rows::dep_object_to_l3` with
/// `enum_values: Vec::new()` -> the symbol enum's values are empty; the
/// workspace's `enum_values` mapping with `caption: None` -> "Draft doc" is
/// gone.
#[test]
fn an_enum_field_reaches_its_enum_values_from_source_and_symbols() {
    use crate::engine::deps::app_package_zip::test_apps;
    let ws = Ws::new(&[
        ("WsKind.Enum.al", EN_ENUM),
        ("WsDoc.Table.al", EN_TABLE),
        ("EnUse.Codeunit.al", EN_USE),
    ]);
    std::fs::write(
        ws.root.join("app.json"),
        format!(
            r#"{{"id":"{WS_GUID}","name":"Session Ws","publisher":"probe","version":"1.0.0.0","dependencies":[{{"id":"{DEP_GUID}","name":"Dep App","publisher":"Microsoft","version":"1.0.0.0"}},{{"id":"{EN_GUID}","name":"Enum App","publisher":"Microsoft","version":"1.0.0.0"}}]}}"#
        ),
    )
    .unwrap();
    let manifest = test_apps::manifest_xml(EN_GUID, "Enum App");
    std::fs::write(
        ws.root
            .join(".alpackages")
            .join("Microsoft_Enum App_1.0.0.0.app"),
        test_apps::build_app(&[
            ("NavxManifest.xml", manifest.as_bytes()),
            ("SymbolReference.json", EN_SYMBOLS.as_bytes()),
        ]),
    )
    .unwrap();
    let x =
        assemble_and_resolve_cross_app_program(&ws.inputs(), false, COMPARED).expect("cold model");
    let w = &x.resolved.workspace;
    let values_of = |table: &str| -> Vec<(String, Option<i64>, Option<String>)> {
        let t = w
            .tables
            .iter()
            .find(|t| t.name == table)
            .unwrap_or_else(|| panic!("table {table}"));
        let f = t.fields.iter().find(|f| f.name == "Kind").expect("Kind");
        let name = f
            .data_type
            .strip_prefix("Enum")
            .unwrap_or_else(|| panic!("precondition: an Enum field, got {}", f.data_type))
            .trim()
            .trim_matches('"');
        let e = w
            .objects
            .iter()
            .find(|o| {
                o.object_type == "Enum"
                    && al_syntax::fold_identifier(&o.name) == al_syntax::fold_identifier(name)
            })
            .unwrap_or_else(|| panic!("enum {name}"));
        e.enum_values
            .iter()
            .map(|v| (v.name.clone(), v.ordinal, v.caption.clone()))
            .collect()
    };
    let v = |n: &str, o: i64, c: Option<&str>| (n.to_string(), Some(o), c.map(str::to_string));
    assert_eq!(
        values_of("WS Doc"),
        [v("Draft", 0, Some("Draft doc")), v("Final", 3, None)]
    );
    assert_eq!(
        values_of("Sym Doc"),
        [v("Open", 0, Some("Opened")), v("Closed", 1, None)]
    );
}

/// T-rows (§6.8 L3/L4): the ABI block of a symbol-only dependency is reused
/// across B and S, and reprojected when the assembly needs change (a
/// symbol-only row's `rule_drafts` / `card_text` follow the needs). Every
/// step equals cold.
fn abi_block_is_reused_while_its_inputs_hold(mode: MemoryMode) {
    let ws = ws_with_symbol_only_dependency();
    let mut s = WorkspaceSession::with_mode(mode);
    let r = refresh_and_compare(&mut s, &ws, "cold");
    assert!(!rows(&r).abi_reused, "the first assembly builds the block");
    let inputs = ws.inputs();
    let m = assemble_and_resolve_cross_app_program(&inputs, false, AssemblyNeeds::BASE).unwrap();
    assert!(
        abi_routine_rows(&m) > 0,
        "precondition: the model holds the symbol-only dependency's rows"
    );
    ws.edit(
        "SymCaller.Codeunit.al",
        "        L.S();",
        "        L.S();\n        L.S();",
    );
    let r = refresh_and_compare(&mut s, &ws, "body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert!(rows(&r).abi_reused);
    ws.edit(
        "SymCaller.Codeunit.al",
        "    procedure Go()",
        "    procedure Go2()",
    );
    let r = refresh_and_compare(&mut s, &ws, "declaration edit");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(rows(&r).abi_reused);
    // The needs change: BASE, then EXPLAIN, then BASE again, each through the
    // session's cache and compared with cold.
    for (needs, reused) in [
        (AssemblyNeeds::BASE, false),
        (AssemblyNeeds::EXPLAIN, false),
        (AssemblyNeeds::EXPLAIN, true),
        (AssemblyNeeds::BASE, false),
    ] {
        let inputs = ws.inputs();
        let p = s.refresh_program(&inputs);
        compare_model(&mut s, &inputs, p, needs, &format!("{needs:?}"));
        let rs = rows(s.last_report().unwrap());
        assert_eq!(rs.abi_reused, reused, "{needs:?}");
        if reused {
            assert_eq!(rs.workspace_projected, 0, "{needs:?}");
        } else {
            assert_eq!(rs.workspace_reused, 0, "{needs:?}: every file reprojected");
        }
    }
}

/// T-rows: the ABI block's other input, the package's `SymbolReference`, is
/// not in its key; a changed symbol-only package is P, and the session drops
/// its kept rows with the rest of its retained state, so the block is built
/// again from the new package.
fn symbol_only_package_change_rebuilds_the_abi_block(mode: MemoryMode) {
    use crate::engine::deps::app_package_zip::test_apps;
    let ws = ws_with_symbol_only_dependency();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let more = SYM_SYMBOLS.replace(
        r#"{"Name":"S","Id":1}"#,
        r#"{"Name":"S","Id":1},{"Name":"S2","Id":3}"#,
    );
    assert_ne!(more, SYM_SYMBOLS, "precondition: the package changes");
    let manifest = test_apps::manifest_xml(SYM_GUID, "Sym App");
    std::fs::write(
        ws.root
            .join(".alpackages")
            .join("Microsoft_Sym App_1.0.0.0.app"),
        test_apps::build_app(&[
            ("NavxManifest.xml", manifest.as_bytes()),
            ("SymbolReference.json", more.as_bytes()),
        ]),
    )
    .unwrap();
    let r = refresh_and_compare(&mut s, &ws, "symbol-only package change");
    assert_eq!(r.class, ChangeClass::Package);
    assert!(!rows(&r).abi_reused);
}

/// T-rows: a file's PARENS-LESS calls are an input of its rows that its own
/// text does not decide. `L.V` (no parentheses) in an unchanged file is a call
/// while the table `Val` declares a procedure `V`; renaming it (S) leaves the file's
/// text and parse as they were but drops the read from the program's
/// parens-less calls, so the file's kept rows must not be reused. A table: a codeunit's
/// member that is not found stays a call (ENG-603).
fn parenless_calls_of_an_unchanged_file_change_under_s(mode: MemoryMode) {
    let val = "table 50109 \"Val\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n    procedure V(): Integer\n    begin\n        exit(1);\n    end;\n}\n";
    let reader = "codeunit 50107 \"Reader\"\n{\n    procedure Go()\n    var\n        L: Record \"Val\";\n        N: Integer;\n    begin\n        N := L.V;\n    end;\n}\n";
    let ws = Ws::new(&[("Val.Codeunit.al", val), ("Reader.Codeunit.al", reader)]);
    let parenless = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        p.body()
            .parenless_calls
            .iter()
            .filter(|((_, path), _)| path == "src/Reader.Codeunit.al")
            .map(|(_, ids)| ids.parenless.len())
            .sum::<usize>()
    };
    assert_eq!(
        parenless(&ws),
        1,
        "precondition: `L.V` is a parens-less call"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit("Val.Codeunit.al", "    procedure V()", "    procedure V2()");
    assert_eq!(parenless(&ws), 0, "precondition: the rename drops the call");
    let r = refresh_and_compare(&mut s, &ws, "callee renamed");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&"src/Reader.Codeunit.al".to_string()),
        "precondition: the reader's text is unchanged"
    );
    assert_eq!(rows(&r).workspace_projected, 2, "callee and reader");
    ws.edit("Val.Codeunit.al", "    procedure V2()", "    procedure V()");
    let r = refresh_and_compare(&mut s, &ws, "callee restored");
    assert_eq!(rows(&r).workspace_projected, 2);
}

/// ENG-178 (Fable r2 on ENG-173): a record operation's call a table procedure of its name takes
/// is a call site of the body walk (`FileBindings::table_procedure`), which the table's file
/// decides. Renaming the table's `Next(var R: RecordRef; B: Boolean)` (S) leaves the caller's text
/// unchanged but makes `E.Next(RR, true)` the platform's (no call site); restoring it makes it
/// the procedure's again. The caller's kept rows must not be reused either way, and each step
/// equals a cold build (`refresh_and_compare`, whose text now shows the decisions).
///
/// Discrimination (2026-11-23): `CachedFile::matches` comparing the bindings without
/// `table_procedure` reuses the caller's stale row (no record operation where a cold build has
/// one): fails in both modes; restored, passes.
fn table_procedure_of_an_unchanged_file_changes_under_s(mode: MemoryMode) {
    let table = "table 50110 \"TP T\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n    procedure Next(var R: RecordRef; B: Boolean)\n    begin\n    end;\n}\n";
    let caller = "codeunit 50111 \"TP Use\"\n{\n    procedure Go()\n    var\n        E: Record \"TP T\";\n        RR: RecordRef;\n    begin\n        E.Next(RR, true);\n    end;\n}\n";
    let ws = Ws::new(&[("T.Table.al", table), ("Use.Codeunit.al", caller)]);
    let decided = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        p.body()
            .parenless_calls
            .iter()
            .filter(|((_, path), _)| path == "src/Use.Codeunit.al")
            .map(|(_, b)| b.table_procedure.len())
            .sum::<usize>()
    };
    assert_eq!(
        decided(&ws),
        1,
        "precondition: the table's `Next` takes the call"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit("T.Table.al", "    procedure Next(", "    procedure Next2(");
    assert_eq!(
        decided(&ws),
        0,
        "precondition: the rename leaves it the platform's"
    );
    let r = refresh_and_compare(&mut s, &ws, "table procedure renamed");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&"src/Use.Codeunit.al".to_string()),
        "precondition: the caller's text is unchanged"
    );
    assert_eq!(rows(&r).workspace_projected, 2, "table and caller");
    ws.edit("T.Table.al", "    procedure Next2(", "    procedure Next(");
    let r = refresh_and_compare(&mut s, &ws, "table procedure restored");
    assert_eq!(rows(&r).workspace_projected, 2);
}

/// ENG-80 C2: a bare `Error` reads the resolver's verdict (`FileBindings::bare`), which a
/// declaration elsewhere decides. Adding a `procedure Error` to the base table (S) leaves the
/// extension's text and parse unchanged but makes its `Error('x')` a User call (`Next` live);
/// removing it restores the builtin (`Next` dead). The extension's kept rows must not be reused
/// either way, and each step equals a cold build. Break: leave the bindings out of
/// `CachedFile::matches`.
fn bare_error_verdict_of_an_unchanged_file_changes_under_s(mode: MemoryMode) {
    let table = "table 50120 \"ErrT\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n}\n";
    let ext = "tableextension 50121 \"ErrX\" extends \"ErrT\"\n{\n    procedure Go()\n    begin\n        Error('x');\n        Next();\n    end;\n\n    local procedure Next() begin end;\n}\n";
    let ws = Ws::new(&[("ErrT.Table.al", table), ("ErrX.TableExt.al", ext)]);
    let verdicts = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        p.body()
            .parenless_calls
            .iter()
            .filter(|((_, path), _)| path == "src/ErrX.TableExt.al")
            .flat_map(|(_, b)| b.bare.values().copied())
            .collect::<Vec<_>>()
    };
    use crate::program::resolve::full::PlatformVerdict;
    assert_eq!(
        verdicts(&ws),
        [PlatformVerdict::Platform],
        "precondition: the builtin"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.edit(
        "ErrT.Table.al",
        "    fields { field(1; \"No.\"; Code[20]) { } }\n",
        "    fields { field(1; \"No.\"; Code[20]) { } }\n\n    procedure Error(Msg: Text) begin end;\n",
    );
    assert_eq!(
        verdicts(&ws),
        [PlatformVerdict::Declared],
        "precondition: the table's Error"
    );
    let r = refresh_and_compare(&mut s, &ws, "table Error added");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&"src/ErrX.TableExt.al".to_string()),
        "precondition: the extension's text is unchanged"
    );
    assert_eq!(rows(&r).workspace_projected, 2, "table and extension");
    ws.edit(
        "ErrT.Table.al",
        "\n    procedure Error(Msg: Text) begin end;\n",
        "",
    );
    let r = refresh_and_compare(&mut s, &ws, "table Error removed");
    assert_eq!(rows(&r).workspace_projected, 2);
}

/// ENG-266: the verdicts of `path`'s listed calls in a cold build of `ws`: the bare ones,
/// then the member ones.
fn verdicts_of(
    ws: &Ws,
    path: &str,
) -> (
    Vec<crate::program::resolve::full::PlatformVerdict>,
    Vec<crate::program::resolve::full::PlatformVerdict>,
) {
    let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
    let mut bare = Vec::new();
    let mut member = Vec::new();
    for (_, b) in p
        .body()
        .parenless_calls
        .iter()
        .filter(|((_, f), _)| f == path)
    {
        bare.extend(b.bare.values().copied());
        member.extend(b.member.values().copied());
    }
    (bare, member)
}

/// ENG-266 S-a (P2-3): a bare `LogMessage` in a table extension reads the resolver's verdict
/// (`FileBindings::bare`), which the base table decides. Adding a `procedure LogMessage` of
/// the called arity to the base table (S) leaves the extension's text unchanged but makes the
/// call the table's (`Declared`: no telemetry); removing it restores the platform's. The
/// extension's kept rows are not reused either way, and each step equals a cold build.
///
/// Red: "workspace copy: leave the verdicts out of `CachedFile::matches`" (the extension's
/// stale row is reused: the model differs from cold).
fn bare_log_message_verdict_of_an_unchanged_file_changes_under_s(mode: MemoryMode) {
    let table = "table 50130 \"LogT\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n}\n";
    let ext = "tableextension 50131 \"LogX\" extends \"LogT\"\n{\n    procedure Go()\n    begin\n        LogMessage('k', 'm', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::All, 'a', 'b');\n    end;\n}\n";
    let decl = "\n    procedure LogMessage(EventId: Text; Msg: Text; V: Verbosity; D: DataClassification; S: TelemetryScope; N: Text; W: Text) begin end;\n";
    let ws = Ws::new(&[("LogT.Table.al", table), ("LogX.TableExt.al", ext)]);
    use crate::program::resolve::full::PlatformVerdict;
    let path = "src/LogX.TableExt.al";
    assert_eq!(
        verdicts_of(&ws, path).0,
        [PlatformVerdict::Platform],
        "precondition: the platform's"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let fields = "    fields { field(1; \"No.\"; Code[20]) { } }\n";
    ws.edit("LogT.Table.al", fields, &format!("{fields}{decl}"));
    assert_eq!(
        verdicts_of(&ws, path).0,
        [PlatformVerdict::Declared],
        "precondition: the table's LogMessage"
    );
    let r = refresh_and_compare(&mut s, &ws, "table LogMessage added");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&path.to_string()),
        "precondition: the extension's text is unchanged"
    );
    assert_eq!(rows(&r).workspace_projected, 2, "table and extension");
    ws.edit("LogT.Table.al", decl, "");
    assert_eq!(verdicts_of(&ws, path).0, [PlatformVerdict::Platform]);
    let r = refresh_and_compare(&mut s, &ws, "table LogMessage removed");
    assert_eq!(rows(&r).workspace_projected, 2);
}

/// ENG-266 S-b (P2-3): `IsolatedStorage.Contains('k')` on a page reads the member verdict
/// (`FileBindings::member`). Adding a `Text` field `IsolatedStorage` to the page's source
/// table (S) makes the receiver the field (`Declared`: no isolated-storage fact); removing
/// it restores the platform's. The page's text never changes; its kept rows are not reused,
/// and each step equals a cold build.
///
/// Red: "workspace copy `full.rs:3425`: leave `member` out" (and the same in
/// `CachedFile::matches`): the program or model differs from cold.
fn member_verdict_of_an_unchanged_page_changes_under_s(mode: MemoryMode) {
    let table = "table 50132 \"IsoT\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n}\n";
    let page = "page 50133 \"IsoP\"\n{\n    SourceTable = \"IsoT\";\n\n    procedure Has(): Boolean\n    begin\n        exit(IsolatedStorage.Contains('k'));\n    end;\n}\n";
    let ws = Ws::new(&[("IsoT.Table.al", table), ("IsoP.Page.al", page)]);
    use crate::program::resolve::full::PlatformVerdict;
    let path = "src/IsoP.Page.al";
    assert_eq!(
        verdicts_of(&ws, path).1,
        [PlatformVerdict::Platform],
        "precondition: the platform's"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let field = "field(1; \"No.\"; Code[20]) { }";
    let with_iso = "field(1; \"No.\"; Code[20]) { } field(2; IsolatedStorage; Text[30]) { }";
    ws.edit("IsoT.Table.al", field, with_iso);
    assert_eq!(
        verdicts_of(&ws, path).1,
        [PlatformVerdict::Declared],
        "precondition: the field"
    );
    let r = refresh_and_compare(&mut s, &ws, "source-table field added");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&path.to_string()),
        "precondition: the page's text is unchanged"
    );
    assert_eq!(rows(&r).workspace_projected, 2, "table and page");
    ws.edit("IsoT.Table.al", with_iso, field);
    let r = refresh_and_compare(&mut s, &ws, "source-table field removed");
    assert_eq!(rows(&r).workspace_projected, 2);
}

/// ENG-266 S-e (r2 P3-8): a parens-less `if GuiAllowed then` on a page reads the bare verdict
/// of the read (`FileBindings::bare`). Adding a `Boolean` field `GuiAllowed` to the page's
/// source table (S) makes the read the field's (`Declared`: no GUI guard); removing it
/// restores the platform's. The page's text never changes; its kept rows are not reused,
/// and each step equals a cold build.
///
/// Red: "`CachedFile::matches` (`row_cache.rs`) ignores `parenless`": the page's stale row
/// is reused, and the model differs from cold (`platform: Platform` against `Declared`).
fn parenless_gui_allowed_of_an_unchanged_page_changes_under_s(mode: MemoryMode) {
    let table = "table 50137 \"GuiT\"\n{\n    fields { field(1; \"No.\"; Code[20]) { } }\n}\n";
    let page = "page 50138 \"GuiP\"\n{\n    SourceTable = \"GuiT\";\n\n    procedure Can(): Boolean\n    begin\n        if GuiAllowed then\n            exit(true);\n    end;\n}\n";
    let ws = Ws::new(&[("GuiT.Table.al", table), ("GuiP.Page.al", page)]);
    use crate::program::resolve::full::PlatformVerdict;
    let path = "src/GuiP.Page.al";
    assert_eq!(
        verdicts_of(&ws, path).0,
        [PlatformVerdict::Platform],
        "precondition: the platform's"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let field = "field(1; \"No.\"; Code[20]) { }";
    let with_gui = "field(1; \"No.\"; Code[20]) { } field(2; GuiAllowed; Boolean) { }";
    ws.edit("GuiT.Table.al", field, with_gui);
    assert_eq!(
        verdicts_of(&ws, path).0,
        [PlatformVerdict::Declared],
        "precondition: the field"
    );
    let r = refresh_and_compare(&mut s, &ws, "source-table field added");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&path.to_string()),
        "precondition: the page's text is unchanged"
    );
    assert_eq!(rows(&r).workspace_projected, 2, "table and page");
    ws.edit("GuiT.Table.al", with_gui, field);
    let r = refresh_and_compare(&mut s, &ws, "source-table field removed");
    assert_eq!(rows(&r).workspace_projected, 2);
}

/// ENG-1046: a field named `GuiAllowed` where a record method names a field is no GuiAllowed guard.
#[test]
fn a_field_named_gui_allowed_at_a_field_position_is_declared() {
    let ws = Ws::new(&[
        (
            "GuiF.Table.al",
            "table 50139 \"GuiF\"\n{\n    fields { field(1; GuiAllowed; Code[20]) { } }\n}\n",
        ),
        (
            "GuiC.Codeunit.al",
            "codeunit 50139 \"GuiC\"\n{\n    procedure Can(R: Record \"GuiF\"): Boolean\n    begin\n        if R.GetFilter(GuiAllowed) = '' then\n            exit(true);\n    end;\n}\n",
        ),
    ]);
    assert_eq!(
        verdicts_of(&ws, "src/GuiC.Codeunit.al").0,
        [crate::program::resolve::full::PlatformVerdict::Declared]
    );
}

/// ENG-266 S-c (P2-3): a page extension's `Page.RunModal(true, true, true)` is a keyword run
/// until its base page declares `protected var Page: Codeunit "RunFake"`; then it is a call
/// of that codeunit's procedure (`Declared`). The extension's text never changes; its kept
/// rows are not reused, and each step equals a cold build.
///
/// Red: "workspace copy `full.rs:3425`: leave `member` out".
fn protected_var_of_a_base_page_changes_an_extension_under_s(mode: MemoryMode) {
    let fake = "codeunit 50134 \"RunFake\"\n{\n    procedure RunModal(a: Boolean; b: Boolean; c: Boolean)\n    begin\n    end;\n}\n";
    let base = "page 50135 \"RunBase\"\n{\n    procedure Own()\n    begin\n    end;\n}\n";
    let ext = "pageextension 50136 \"RunExt\" extends \"RunBase\"\n{\n    procedure Go()\n    begin\n        Page.RunModal(true, true, true);\n    end;\n}\n";
    let ws = Ws::new(&[
        ("RunFake.Codeunit.al", fake),
        ("RunBase.Page.al", base),
        ("RunExt.PageExt.al", ext),
    ]);
    use crate::program::resolve::full::PlatformVerdict;
    let path = "src/RunExt.PageExt.al";
    assert_eq!(
        verdicts_of(&ws, path).1,
        [PlatformVerdict::Platform],
        "precondition: the keyword run"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let var = "{\n    protected var\n        Page: Codeunit \"RunFake\";\n\n    procedure Own()";
    ws.edit("RunBase.Page.al", "{\n    procedure Own()", var);
    assert_eq!(
        verdicts_of(&ws, path).1,
        [PlatformVerdict::Declared],
        "precondition: the base's protected var"
    );
    let r = refresh_and_compare(&mut s, &ws, "protected var added");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&path.to_string()),
        "precondition: the extension's text is unchanged"
    );
    assert_eq!(rows(&r).workspace_projected, 2, "base and extension");
    ws.edit("RunBase.Page.al", var, "{\n    procedure Own()");
    let r = refresh_and_compare(&mut s, &ws, "protected var removed");
    assert_eq!(rows(&r).workspace_projected, 2);
}

/// ENG-655: a report extension's `modify(Item)` trigger types its implicit record from the base
/// report's dataitem (the resolver's `FileBindings::dataitem_rec`), and `Item.Delete()` there is
/// a record operation on it (ENG-663). Setting the base dataitem's `UseTemporary`, then moving
/// it to another table (S each), leaves the extension's text unchanged but changes its binding;
/// its kept rows are not reused, and each step equals a cold build.
///
/// Red: "`CachedFile::matches` (`row_cache.rs`) compares the bindings with `dataitem_rec`
/// cleared": the extension's stale row is reused, and "UseTemporary set" differs from cold
/// (`false` against `true`), in both modes.
fn base_dataitem_of_a_report_extension_changes_under_s(mode: MemoryMode) {
    let tables = "table 50140 \"DI T\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n}\ntable 50141 \"DI U\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n}\n";
    let base = "report 50142 \"DI Base\"\n{\n    ProcessingOnly = true;\n    dataset\n    {\n        dataitem(Item; \"DI T\")\n        {\n        }\n    }\n}\n";
    let ext = "reportextension 50143 \"DI Ext\" extends \"DI Base\"\n{\n    dataset\n    {\n        modify(Item)\n        {\n            trigger OnAfterAfterGetRecord()\n            begin\n                Delete;\n                Item.Delete();\n            end;\n        }\n    }\n}\n";
    let ws = Ws::new(&[
        ("DI.Table.al", tables),
        ("DIBase.Report.al", base),
        ("DIExt.ReportExt.al", ext),
    ]);
    let path = "src/DIExt.ReportExt.al";
    let binding = |ws: &Ws| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        p.body()
            .parenless_calls
            .iter()
            .filter(|((_, f), _)| f == path)
            .flat_map(|(_, b)| b.dataitem_rec.values().cloned())
            .map(|d| (d.table.map(|t| t.to_string()), d.temporary))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        binding(&ws),
        [(Some("DI T".to_string()), Some(false))],
        "precondition: the base's physical dataitem"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let physical = "dataitem(Item; \"DI T\")\n        {\n";
    let temporary = "dataitem(Item; \"DI T\")\n        {\n            UseTemporary = true;\n";
    ws.edit("DIBase.Report.al", physical, temporary);
    assert_eq!(
        binding(&ws),
        [(Some("DI T".to_string()), Some(true))],
        "precondition: the base's dataitem is temporary"
    );
    let r = refresh_and_compare(&mut s, &ws, "UseTemporary set");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(
        !r.changed.contains(&path.to_string()),
        "precondition: the extension's text is unchanged"
    );
    ws.edit("DIBase.Report.al", "Item; \"DI T\"", "Item; \"DI U\"");
    assert_eq!(
        binding(&ws),
        [(Some("DI U".to_string()), Some(true))],
        "precondition: the base's dataitem moved to DI U"
    );
    let r = refresh_and_compare(&mut s, &ws, "dataitem table moved");
    assert_eq!(r.class, ChangeClass::Declaration);
    ws.edit("DIBase.Report.al", "Item; \"DI U\"", "Item; \"DI T\"");
    ws.edit("DIBase.Report.al", temporary, physical);
    refresh_and_compare(&mut s, &ws, "restored");
}

/// ENG-266 S-d: a dependency file's bindings (its member verdicts too) are recorded by the
/// session (`dep_record.rs`, `fresh`) and restored for a kept file (`kept`). The dependency's
/// `A` calls `Session.LogMessage` (a member verdict); the session's program equals a cold
/// build after the first refresh (the fresh copy) and after a second interface implementer
/// is added (S, the finer rule: one dependency file re-resolved, `DepLib` kept and restored),
/// as in `dependency_site_facts_hit_after_a_partial_refresh`.
///
/// Red: "session dependency copy `dep_record.rs:415`: leave `member` out" (the program text
/// lists the member verdicts: it differs from cold).
fn dependency_member_verdicts_survive_a_session(mode: MemoryMode) {
    let lib = "codeunit 70000 \"Dep Lib\"\n{\n    procedure A()\n    begin\n        Session.LogMessage('k', 'm', Verbosity::Normal, DataClassification::SystemMetadata, TelemetryScope::All, 'a', 'b');\n    end;\n\n    procedure B()\n    begin\n        C();\n    end;\n\n    local procedure C()\n    begin\n    end;\n\n    procedure Raise()\n    begin\n        OnDepEvent();\n    end;\n\n    [IntegrationEvent(false, false)]\n    procedure OnDepEvent()\n    begin\n    end;\n}\n";
    let ws = base_ws();
    ws.write_dep(&[("src/DepLib.Codeunit.al", lib)]);
    let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
    let dep_members: usize = p
        .body()
        .parenless_calls
        .iter()
        .filter(|((_, f), _)| f.ends_with("DepLib.Codeunit.al"))
        .map(|(_, b)| b.member.len())
        .sum();
    assert!(
        dep_members > 0,
        "precondition: the dependency file records a member verdict"
    );
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.write(
        "Impl2.Codeunit.al",
        "codeunit 50106 \"Impl2\" implements \"Dep I\"\n{\n    procedure M()\n    begin\n    end;\n}\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "second implementer");
    assert_eq!(
        (r.dependency_files, r.dependency_files_resolved),
        (DEP_FILES, 1),
        "precondition: one dependency file fresh, the others kept"
    );
}

/// T-rows: a file added before the others in the file table shifts every
/// later file's `FileIx` (each routine row's `file`, half of its sites'
/// keys). Their kept rows are reused re-stamped with the current index (the
/// one thing `project_ir` writes the index into), never with the old one, and
/// the dependency files' rows (numbered after the workspace's) likewise.
/// Equal to cold at each step.
fn file_ix_shift_restamps_later_files(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    let ix = |ws: &Ws, path: &str| {
        let p = ResolvedProgram::build(&ws.inputs(), ProgramScope::CrossApp).unwrap();
        let ctx = &p.body().ctx;
        ctx.file_ix(ctx.primary_app_ref, path)
    };
    let before = ix(&ws, "src/Sub.Codeunit.al");
    ws.write(
        "AAA.Codeunit.al",
        "codeunit 50108 \"AAA\"\n{\n    procedure R()\n    begin\n    end;\n}\n",
    );
    assert_ne!(
        ix(&ws, "src/Sub.Codeunit.al"),
        before,
        "precondition: the added file shifts a later file's index"
    );
    let r = refresh_and_compare(&mut s, &ws, "file added first");
    assert_eq!(r.class, ChangeClass::Declaration);
    let rs = rows(&r);
    assert_eq!(
        (rs.workspace_projected, rs.workspace_reused),
        (1, 4),
        "only the added file is projected; the shifted ones are re-stamped"
    );
    assert_eq!(rs.dependency_projected, 0);
    ws.remove("AAA.Codeunit.al");
    let r = refresh_and_compare(&mut s, &ws, "file removed");
    assert_eq!(rows(&r).workspace_projected, 0);
}

/// The dependency files of [`base_ws`]'s package (`DepI`, `DepCaller`,
/// `DepLib`).
const DEP_FILES: usize = 3;

/// One refresh as `refresh_and_compare`, keeping the session's model alive
/// while the probe is read: how many probed dependency trees exist, and how
/// many are still alive with the revision's model held.
fn refresh_holding_the_model(
    s: &mut WorkspaceSession,
    ws: &Ws,
    what: &str,
) -> (RefreshReport, usize) {
    let r = refresh_and_compare(s, ws, what);
    let inputs = ws.inputs();
    let program = s.refresh_program(&inputs);
    // The needs `refresh_and_compare` built with, so the row cache serves it.
    let model = s
        .refresh_model(program, &inputs, false, COMPARED)
        .expect("session model");
    let (_, alive) = s.probed_dependency_trees();
    drop(model);
    (r, alive)
}

/// `--low-mem` (context-server design §7): the session holds no dependency
/// tree between revisions, not even while a revision's model is alive, and
/// still answers every case cold-equal. P parses every dependency file (the
/// tier is built from that parse), S parses every one again (every body is
/// re-resolved), B parses none, a demand expansion parses exactly the file
/// whose demanded rows changed, and evicted rows are projected again from a
/// fresh parse. The default mode, probed the same way, holds them (so the
/// probe can see a retained tree).
fn low_mem_retains_no_dependency_tree(mode: MemoryMode) {
    let low = mode == MemoryMode::LowMem;
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    s.probe_dependency_trees();
    let (r, alive) = refresh_holding_the_model(&mut s, &ws, "cold");
    assert_eq!(r.class, ChangeClass::Package);
    assert_eq!(r.dependency_files_parsed, DEP_FILES);
    let (seen, _) = s.probed_dependency_trees();
    assert!(seen >= DEP_FILES, "precondition: the probe saw the trees");
    if !low {
        assert!(alive >= DEP_FILES, "the default mode keeps the trees");
        return;
    }
    assert_eq!(alive, 0, "P: no dependency tree outlives the build");

    // B: nothing parsed, every dependency row reused.
    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        exit(X);",
    );
    let (r, alive) = refresh_holding_the_model(&mut s, &ws, "body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(r.dependency_files_parsed, 0);
    assert_eq!(rows(&r).dependency_parsed, 0);
    assert_eq!(rows(&r).dependency_projected, 0);
    assert_eq!(alive, 0);

    // B with a demand expansion (W -> D1 -> D2): only `DepLib`'s demanded
    // routines change, so only it is parsed and projected again.
    ws.edit("Caller.Codeunit.al", "        D.A();", "        D.B();");
    let (r, alive) = refresh_holding_the_model(&mut s, &ws, "demand expansion");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(r.dependency_files_parsed, 0);
    assert_eq!(
        (rows(&r).dependency_parsed, rows(&r).dependency_projected),
        (1, 1)
    );
    assert_eq!(alive, 0);

    // S that no dependency file read: no dependency body re-resolved, so no
    // file parsed (the finer rule, `session::dep_record`).
    ws.edit("Callee.Codeunit.al", "P(X: Integer)", "P(X: Decimal)");
    let (r, alive) = refresh_holding_the_model(&mut s, &ws, "signature");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert!(r.dependency_rule);
    assert_eq!(r.dependency_files_resolved, 0);
    assert_eq!(r.dependency_files_parsed, 0);
    assert_eq!(alive, 0);

    // S that the dependency caller's dispatch read (a second implementer of
    // its interface): that file re-resolved, every file parsed to do it; the
    // rows, keyed by text, are reused.
    ws.write(
        "Impl2.Codeunit.al",
        "codeunit 50106 \"Impl2\" implements \"Dep I\"\n{\n    procedure M()\n    begin\n    end;\n}\n",
    );
    let (r, alive) = refresh_holding_the_model(&mut s, &ws, "second implementer");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(r.dependency_files_resolved, 1);
    assert_eq!(r.dependency_files_parsed, DEP_FILES);
    assert_eq!(rows(&r).dependency_parsed, 0, "the build holds the trees");
    assert_eq!(alive, 0);

    // The rows evicted (§7): the next B parses and projects every file.
    assert_eq!(s.evict_dependency_rows(), DEP_FILES);
    let (r, alive) = refresh_holding_the_model(&mut s, &ws, "after eviction");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(
        (rows(&r).dependency_parsed, rows(&r).dependency_projected),
        (DEP_FILES, DEP_FILES)
    );
    assert_eq!(alive, 0);
}

/// One session refresh, then the cold comparison: the program build's
/// embedded-source extractions of the workspace's packages are counted
/// around the session's own refresh only (the cold builds extract through
/// their own caches).
fn refresh_counting_extractions(
    s: &mut WorkspaceSession,
    ws: &Ws,
    what: &str,
) -> (RefreshReport, usize) {
    use crate::snapshot::provider::extract_log::extractions_under;
    let inputs = ws.inputs();
    let before = extractions_under(&ws.root);
    let program = s.refresh_program(&inputs).expect("session program");
    let extracted = extractions_under(&ws.root) - before;
    let report = s.last_report().cloned().expect("a report");
    let cold = ResolvedProgram::build(&inputs, ProgramScope::CrossApp).expect("cold program");
    let (a, b) = (program_text(&program), program_text(&cold));
    assert!(
        a == b,
        "{what}: program differs from cold: {}",
        first_diff(&a, &b)
    );
    compare_model(s, &inputs, Ok(program), COMPARED, what);
    (s.last_report().cloned().unwrap_or(report), extracted)
}

/// The dependency source text is extracted once per package, in both modes:
/// a B or S refresh shares the kept text through the session's `DepCache` at
/// the same `.app` stamp (the default mode used to extract it again on every
/// refresh, about 0.3 s on CDO), and a changed package is P, which extracts
/// the new text. Every step equals a cold build.
fn dependency_text_is_extracted_once_per_package(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    let (r, n) = refresh_counting_extractions(&mut s, &ws, "cold");
    assert_eq!(r.class, ChangeClass::Package);
    assert_eq!(n, 1, "precondition: the cold refresh extracts the text");

    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        exit(X);",
    );
    let (r, n) = refresh_counting_extractions(&mut s, &ws, "body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(n, 0, "B: the kept text is shared");

    ws.edit("Callee.Codeunit.al", "P(X: Integer)", "P(X: Decimal)");
    let (r, n) = refresh_counting_extractions(&mut s, &ws, "signature");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(n, 0, "S: the kept text is shared");

    // A changed package (a longer image: a new stamp) is P: its new text is
    // extracted, and the next B shares that.
    let lib2 = DEP_LIB.replace(
        "    local procedure C()",
        "    procedure D()\n    begin\n    end;\n\n    local procedure C()",
    );
    ws.write_dep(&[("src/DepLib.Codeunit.al", &lib2)]);
    let (r, n) = refresh_counting_extractions(&mut s, &ws, "package change");
    assert_eq!(r.class, ChangeClass::Package);
    assert_eq!(n, 1, "P: the new package's text is extracted");
    ws.edit("Caller.Codeunit.al", "        D.A();", "        D.D();");
    let (r, n) = refresh_counting_extractions(&mut s, &ws, "body edit after P");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(n, 0, "B after P: the new text is shared");
}

/// Every session test above, in both memory modes: each step's program and
/// model equal a cold build of the same inputs whichever mode the session
/// keeps (`--low-mem` re-parses what the default keeps).
/// ENG-165 (design §7): `prove … commit-between` walks dependency routines'
/// control-flow trees (A's tail in a dependency). Every source-bearing
/// dependency row of the model keeps its `statement_tree` in both memory
/// modes, cold and after a body edit that reuses the kept rows (`--low-mem`
/// keeps no syntax tree, but the control-flow tree is a projected fact).
fn dependency_rows_keep_their_control_flow_trees(mode: MemoryMode) {
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    let check = |s: &mut WorkspaceSession, what: &str| {
        let inputs = ws.inputs();
        let program = s.refresh_program(&inputs);
        let model = s
            .refresh_model(program, &inputs, false, AssemblyNeeds::RULES)
            .expect("session model");
        let primary = crate::engine::l5::digest_cli::primary_guid_of(&model.resolved)
            .expect("a primary app")
            .to_string();
        let dep: Vec<_> = model
            .resolved
            .workspace
            .routines
            .iter()
            .filter(|r| r.app_guid != primary && r.body_available)
            .collect();
        assert!(!dep.is_empty(), "{what}: precondition, dependency rows");
        for r in dep {
            assert!(
                r.statement_tree.is_some(),
                "{what}: {} has no control-flow tree",
                r.name
            );
        }
    };
    refresh_and_compare(&mut s, &ws, "cold");
    check(&mut s, "cold");
    ws.edit(
        "Callee.Codeunit.al",
        "        exit(X);",
        "        X += 1;\n        exit(X);",
    );
    refresh_and_compare(&mut s, &ws, "body edit");
    check(&mut s, "body edit");
}

/// ENG-268 T8: the session refuses a definite duplicate object as a cold
/// build does, and builds again once it is gone, from the same session. The
/// duplicate is stated by assignment: a second file declaring `Callee`'s
/// number. Proved by G1's break (the core `if`, `cli_duplicate_objects`).
fn a_duplicate_object_is_refused_then_built_again(mode: MemoryMode) {
    use crate::program::resolve::full::{ProgramBuildError, Refusal};
    let ws = base_ws();
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold");
    ws.write(
        "Twin.Codeunit.al",
        "codeunit 50100 \"Twin\"\n{\n    procedure R()\n    begin\n    end;\n}\n",
    );
    let inputs = ws.inputs();
    match s.refresh_program(&inputs) {
        Err(ProgramBuildError::Refused(Refusal::DuplicateObjects(d))) => {
            let files: Vec<Vec<&str>> = d.iter().map(|o| o.files()).collect();
            assert_eq!(
                files,
                [["src/Callee.Codeunit.al", "src/Twin.Codeunit.al"]],
                "{d:?}"
            );
        }
        Err(e) => panic!("refused, not failed: {e}"),
        Ok(_) => panic!("a duplicate object must be refused"),
    }
    assert!(
        matches!(
            crate::program::resolved::ResolvedProgram::build(
                &inputs,
                crate::program::resolved::ProgramScope::CrossApp
            ),
            Err(ProgramBuildError::Refused(_))
        ),
        "precondition: a cold build refuses it too"
    );
    ws.remove("Twin.Codeunit.al");
    refresh_and_compare(&mut s, &ws, "the duplicate removed");
}

/// A workspace fixture's copy; the workspace is its `ws` folder.
fn fixture_ws(name: &str) -> Ws {
    let dir = tempfile::tempdir().expect("tempdir");
    crate::program::model::program_calls::configured_sites_tests::copy_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
        dir.path(),
    );
    let root = dir.path().join("ws");
    Ws { _dir: dir, root }
}

/// The `PostCode()` arm's body in both fixtures' `Workflow.al`, and the same with one more call.
const ARM: &str = "                PostIt(Variant);\n";
const ARM_AND_MORE: &str = "                begin\n                    PostIt(Variant);\n                    PostIt(Variant);\n                end;\n";

/// The configured sites of a model, counted; its dispatcher matched the catalog.
fn configured_sites(x: &CrossAppProgram, what: &str) -> usize {
    use crate::program::impact_graph::configured_dispatch::Status;
    let c = &x.resolved.calls.configured;
    assert!(
        matches!(&c.catalog.entries[..], [Status::Matched { .. }]),
        "{what}: {:?}",
        c.catalog
    );
    c.sites.values().map(|sites| sites.len()).sum()
}

/// ENG-762 stage 7: the arms of a dispatcher in a dependency are kept with the revision, so a
/// refresh that parses no dependency tree (`--low-mem`) still holds them, and a package change
/// reads them again. The model text compared holds the whole set; the counts are the control
/// that it is not empty on both sides.
fn configured_arms_of_a_dependency_survive_a_refresh(mode: MemoryMode) {
    use crate::program::model::program_calls::configured_sites_tests::package_dependency;
    let ws = fixture_ws("dependency-callers");
    package_dependency(ws._dir.path());
    let mut s = WorkspaceSession::with_mode(mode);
    let (r, model) = refresh_compared(&mut s, &ws, "cold");
    assert_eq!(r.class, ChangeClass::Package);
    let cold = configured_sites(&model, "cold");
    assert!(cold > 0, "precondition: the fixture has configured sites");
    drop(model);

    ws.edit(
        "Callers.al",
        "        Log.Insert();\n",
        "        Log.Insert();\n        Commit();\n",
    );
    let (r, model) = refresh_compared(&mut s, &ws, "body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert_eq!(
        r.dependency_files_parsed, 0,
        "precondition: nothing but the kept set could give the arms under --low-mem"
    );
    assert_eq!(configured_sites(&model, "body edit"), cold);
    drop(model);

    ws.edit(
        "Callers.al",
        "procedure CallTarget()",
        "procedure CallTarget(X: Integer)",
    );
    let (r, model) = refresh_compared(&mut s, &ws, "signature edit");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(configured_sites(&model, "signature edit"), cold);
    drop(model);

    let workflow = ws.root.join("../dep/src/Workflow.al");
    let text = std::fs::read_to_string(&workflow).unwrap();
    assert_eq!(text.matches(ARM).count(), 1);
    std::fs::write(&workflow, text.replacen(ARM, ARM_AND_MORE, 1)).unwrap();
    package_dependency(ws._dir.path());
    let (r, model) = refresh_compared(&mut s, &ws, "package change");
    assert_eq!(r.class, ChangeClass::Package);
    assert!(configured_sites(&model, "package change") > cold);
}

/// ENG-762 stage 7: the dispatcher in the workspace itself. An edit of its arms (a body edit)
/// and of its signature both move the set: every build reads the workspace's arms again.
fn configured_arms_of_the_workspace_follow_edits(mode: MemoryMode) {
    use crate::program::impact_graph::configured_dispatch::Status;
    let ws = fixture_ws("configured-detectors");
    let mut s = WorkspaceSession::with_mode(mode);
    let (_, model) = refresh_compared(&mut s, &ws, "cold");
    let cold = configured_sites(&model, "cold");
    assert!(cold > 0, "precondition: the fixture has configured sites");
    drop(model);

    ws.edit("Workflow.al", ARM, ARM_AND_MORE);
    let (r, model) = refresh_compared(&mut s, &ws, "body edit");
    assert_eq!(r.class, ChangeClass::BodyOnly);
    assert!(configured_sites(&model, "body edit") > cold);
    drop(model);

    ws.edit("Workflow.al", "xVariant: Variant)", "xVariant: Integer)");
    let (r, model) = refresh_compared(&mut s, &ws, "signature edit");
    assert_eq!(r.class, ChangeClass::Declaration);
    let c = &model.resolved.calls.configured;
    assert!(
        matches!(&c.catalog.entries[..], [Status::Mismatch { .. }]),
        "{:?}",
        c.catalog
    );
    assert!(c.sites.is_empty(), "{:?}", c.sites);
}

const PT_HOST: &str = "page 50290 \"PT Host\"\n{\n    layout\n    {\n        area(Content)\n        {\n        }\n    }\n}\n";
const PT_PART: &str =
    "page 50291 \"PT Part\"\n{\n    trigger OnOpenPage()\n    begin\n    end;\n}\n";
const PT_USE: &str = "codeunit 50292 \"PT Use\"\n{\n    procedure Go()\n    begin\n        Page.Run(Page::\"PT Host\");\n    end;\n}\n";
const PT_EXT: &str = "pageextension 50293 \"PT HostExt\" extends \"PT Host\"\n{\n    layout\n    {\n        addlast(Content)\n        {\n            part(More; \"PT Part\")\n            {\n            }\n        }\n    }\n}\n";

const PT_SHOW: &str = "pageextension 50294 \"PT HostShow\" extends \"PT Host\"\n{\n    layout\n    {\n        modify(Lines)\n        {\n            Visible = true;\n        }\n    }\n}\n";

/// ENG-828: a part added to or removed from a page (its own layout, S, or a
/// page extension's, F) moves an UNCHANGED caller's run: the caller's file is
/// re-resolved and the model's edge to the part's trigger follows. Stated
/// precondition: the caller's file is never edited.
fn a_page_part_added_and_removed_moves_an_unchanged_runner(mode: MemoryMode) {
    let ws = Ws::new(&[
        ("Host.Page.al", PT_HOST),
        ("Part.Page.al", PT_PART),
        ("Use.Codeunit.al", PT_USE),
    ]);
    let to_part = |s: &mut WorkspaceSession| -> usize {
        let inputs = ws.inputs();
        let program = s.refresh_program(&inputs).expect("session program");
        let model = s
            .refresh_model(Ok(program), &inputs, false, AssemblyNeeds::RULES)
            .expect("session model");
        let routines = &model.resolved.workspace.routines;
        let go = routines.iter().position(|r| r.name == "Go").expect("Go");
        let open = &routines
            .iter()
            .find(|r| r.object_number == 50291 && r.name == "OnOpenPage")
            .expect("PT Part OnOpenPage")
            .id;
        model
            .resolved
            .calls
            .all_edges()
            .expect("an uncut model keeps every edge: a count of 0 means no edge")
            .iter()
            .filter(|e| e.from_ix.get() == go && e.one() == Some(open.as_str()))
            .count()
    };
    let mut s = WorkspaceSession::with_mode(mode);
    refresh_and_compare(&mut s, &ws, "cold (no part)");
    assert_eq!(to_part(&mut s), 0, "precondition: the host shows no part");
    ws.edit(
        "Host.Page.al",
        "        area(Content)\n        {\n",
        "        area(Content)\n        {\n            part(Lines; \"PT Part\")\n            {\n            }\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "own part added");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(to_part(&mut s), 1, "the run reaches the part's trigger");
    // A hidden part runs nothing (BC skips `Visible = false`).
    ws.edit(
        "Host.Page.al",
        "part(Lines; \"PT Part\")\n            {\n",
        "part(Lines; \"PT Part\")\n            {\n                Visible = false;\n",
    );
    let r = refresh_and_compare(&mut s, &ws, "part hidden");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(to_part(&mut s), 0, "a hidden part runs nothing");
    // An extension that writes its `Visible` may show it again (F, another file).
    ws.write("HostExt.PageExt.al", PT_SHOW);
    refresh_and_compare(&mut s, &ws, "extension shows the hidden part");
    assert_eq!(to_part(&mut s), 1, "an extension's modify() may show it");
    ws.remove("HostExt.PageExt.al");
    refresh_and_compare(&mut s, &ws, "showing extension removed");
    assert_eq!(to_part(&mut s), 0, "hidden again");
    ws.edit("Host.Page.al", "                Visible = false;\n", "");
    refresh_and_compare(&mut s, &ws, "part shown again");
    assert_eq!(to_part(&mut s), 1, "shown again");
    // ENG-1302: only the written namespace changes, and with it the page.
    ws.edit("Host.Page.al", "Lines; \"PT", "Lines; Mill.\"PT");
    let r = refresh_and_compare(&mut s, &ws, "part of another namespace");
    assert_eq!(r.class, ChangeClass::Declaration);
    assert_eq!(to_part(&mut s), 0, "another page of that name");
    ws.write("Host.Page.al", PT_HOST);
    refresh_and_compare(&mut s, &ws, "own part removed");
    assert_eq!(to_part(&mut s), 0, "the part is gone");
    ws.write("HostExt.PageExt.al", PT_EXT);
    refresh_and_compare(&mut s, &ws, "extension's part added");
    assert_eq!(to_part(&mut s), 1, "an extension's part runs too");
    ws.remove("HostExt.PageExt.al");
    refresh_and_compare(&mut s, &ws, "extension removed");
    assert_eq!(to_part(&mut s), 0, "the extension's part is gone");
}

macro_rules! in_both_modes {
    ($($name:ident),* $(,)?) => {
        mod default_mode {
            $(#[test]
            fn $name() {
                super::$name(super::MemoryMode::Default);
            })*
        }
        mod low_mem {
            $(#[test]
            fn $name() {
                super::$name(super::MemoryMode::LowMem);
            })*
        }
    };
}

in_both_modes!(
    own_symbol_directives_follow_edits,
    platform_event_edges_follow_a_subscriber_edit,
    dependency_raiser_follows_a_subscriber_edit,
    dependency_page_run_follows_a_subscriber_edit,
    first_refresh_is_cold_and_the_texts_are_deterministic,
    body_edit_reuses_every_other_resolution,
    newline_before_a_callee_moves_every_witness,
    declaration_changes_reresolve_everything,
    file_add_remove_rename,
    dependency_site_facts_hit_after_a_partial_refresh,
    first_implementer_seen_by_dependency_dispatch,
    implementer_method_changes_under_an_unchanged_implements_list,
    extension_added_and_removed,
    name_collision_introduced_and_removed,
    a_second_object_of_a_bases_name_follows_the_package,
    a_body_edit_opens_a_read_only_page,
    a_hidden_table_of_a_shared_name_follows_the_property,
    a_run_by_namespace_follows_a_package_that_goes_and_comes,
    a_shared_base_name_in_a_dependency_keeps_its_record,
    dependency_dispatch_over_a_workspace_enum,
    an_unseen_interface_binding_follows_the_workspace,
    demand_expansion_and_contraction,
    dependency_raiser_and_subscriber_edits,
    event_flow_edge_of_an_unchanged_publisher_moves_under_b,
    duplicate_ids_across_if_arms,
    the_widest_access_follows_edits,
    a_subscription_change_starts_and_ends_a_split,
    setter_argument_holder_refinement,
    temp_proof_revocation_in_an_unchanged_subscriber,
    method_id_change_through_a_synthesized_dispatch,
    enum_extensibility_and_impls,
    dataset_property_of_an_unchanged_caller,
    package_change_rebuilds_and_roots_config_is_b,
    a_dependency_expression_does_not_see_a_workspace_routine,
    a_source_folder_routine_counts_for_a_dependency_expression,
    an_app_above_the_workspace_is_read_on_every_build,
    the_kept_expression_answer_follows_the_required_apps,
    inherited_protected_vars_of_a_dependency_follow_the_package,
    coverage_config_and_nested_app_json_are_b,
    app_json_change_is_p,
    app_json_change_keeps_the_workspace_trees,
    app_json_friend_reopens_an_internal_interface,
    abi_block_is_reused_while_its_inputs_hold,
    symbol_only_package_change_rebuilds_the_abi_block,
    parenless_calls_of_an_unchanged_file_change_under_s,
    table_procedure_of_an_unchanged_file_changes_under_s,
    bare_error_verdict_of_an_unchanged_file_changes_under_s,
    bare_log_message_verdict_of_an_unchanged_file_changes_under_s,
    member_verdict_of_an_unchanged_page_changes_under_s,
    parenless_gui_allowed_of_an_unchanged_page_changes_under_s,
    protected_var_of_a_base_page_changes_an_extension_under_s,
    base_dataitem_of_a_report_extension_changes_under_s,
    dependency_member_verdicts_survive_a_session,
    file_ix_shift_restamps_later_files,
    low_mem_retains_no_dependency_tree,
    dependency_rows_keep_their_control_flow_trees,
    dependency_text_is_extracted_once_per_package,
    background_starts_and_loaded_only_tables_follow_edits,
    the_sites_the_build_chooses_follow_edits,
    consistent_marks_follow_edits,
    under_with_follows_edits,
    declared_refs_follow_column_and_relation_edits,
    expression_runs_follow_a_refresh,
    table_relation_and_option_members_follow_edits,
    declared_rows_stay_shared_across_refreshes,
    a_duplicate_object_is_refused_then_built_again,
    configured_arms_of_a_dependency_survive_a_refresh,
    configured_arms_of_the_workspace_follow_edits,
    a_page_part_added_and_removed_moves_an_unchanged_runner,
);
