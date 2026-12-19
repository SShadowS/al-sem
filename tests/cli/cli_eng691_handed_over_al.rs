//! ENG-691: the AL a builtin hands over is reached by an edge. A test runs the handlers its
//! `[HandlerFunctions]` names (`EdgeKind::TestHandler`, the model's `test-handler` edges), and a
//! builtin that raises a platform event runs the event's subscribers
//! (`EdgeKind::PlatformEvent`, `platform-event`): `Round(x)` raises
//! `UI Helper Triggers.GetDefaultRoundingPrecision`, a filter's `%` token a
//! `Filter Helper Triggers.Make*Filter`. Before ENG-691 no edge reached that AL, so `query
//! touches` (down and up), the cone and the solver answered a false "no" for its writes.
//!
//! The platform codeunits live in a dependency app with source (as Microsoft System ships
//! them). ENG-679's `UiCaller` (no handler, no subscriber loaded) keeps its `no`: that test is
//! `cli_eng679_touches_up_decided`, unchanged.

use std::path::Path;
use std::process::Command;

const P_ID: &str = "69169169-0000-4000-8000-000000000001";

/// The platform codeunits, as `System Codeunits/Triggers` declares them (publishers only).
const P_SRC: &str = r#"codeunit 2000000004 "UI Helper Triggers"
{
    [BusinessEvent(false)]
    procedure GetDefaultRoundingPrecision(var AmountRoundingPrecision: Decimal)
    begin
    end;
}

codeunit 2000000007 "Filter Helper Triggers"
{
    [BusinessEvent(false)]
    procedure MakeTextFilter(var TextFilterText: Text)
    begin
    end;
}
"#;

const W_SRC: &str = r#"table 50100 "W Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

table 50101 "W Log"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; Code) { } }
}

codeunit 50120 "W Subscribers"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"UI Helper Triggers", 'GetDefaultRoundingPrecision', '', false, false)]
    local procedure OnGetPrecision(var AmountRoundingPrecision: Decimal)
    var
        T: Record "W Tab";
    begin
        T.Code := 'R';
        T.Insert();
        AmountRoundingPrecision := 0.01;
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Filter Helper Triggers", 'MakeTextFilter', '', false, false)]
    local procedure OnMakeTextFilter(var TextFilterText: Text)
    var
        T: Record "W Tab";
    begin
        T.Code := 'F';
        T.Insert();
    end;
}

codeunit 50121 "R Calls"
{
    // The card's fixture: `Round` with no precision raises the event.
    procedure Go(): Decimal
    begin
        exit(Round(1.5));
    end;

    // A precision given: no event (BC 28.4 probe P2).
    procedure GoPrecision(): Decimal
    begin
        exit(Round(1.5, 0.01));
    end;

    // A filter with no `%` token: no event (probe P3).
    procedure FilterPlain()
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, 'abc*');
    end;

    // A `%` token: `MakeTextFilter` on a text field (probe P3).
    procedure FilterToken()
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, '%MYTOKEN');
    end;

    // A filter text the call does not show: it MAY raise `MakeTextFilter` (review r2).
    procedure FilterUnseen(F: Text)
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, F);
    end;

    // The guard row: the raise sits under a parameter its root binds. Outside recursion the
    // cone's parameter guard drops it; inside a recursive group the literal pass rules it out.
    procedure GuardDead()
    begin
        Guarded(false);
    end;

    procedure GuardLive()
    begin
        Guarded(true);
    end;

    local procedure Guarded(P: Boolean)
    var
        X: Decimal;
    begin
        if P then
            X := Round(1.5);
    end;

    procedure GuardDeadRec()
    begin
        GuardedRec(false, 0);
    end;

    local procedure GuardedRec(P: Boolean; N: Integer)
    var
        X: Decimal;
    begin
        if N < 2 then
            GuardedRec(P, N + 1);
        if P then
            X := Round(1.5);
    end;
}

codeunit 50130 "H Test"
{
    Subtype = Test;

    // The card's fixture: the handler writes, and the runner runs it for the `Message`.
    [Test]
    [HandlerFunctions('MsgHandler')]
    procedure T()
    begin
        Message('hello');
    end;

    [MessageHandler]
    procedure MsgHandler(Msg: Text[1024])
    var
        W: Record "W Tab";
    begin
        W.Code := 'H';
        W.Insert();
    end;

    // Named in `HandlerFunctions`, but no handler: the runner never calls it.
    [Test]
    [HandlerFunctions('NotAHandler')]
    procedure TNoKind()
    begin
    end;

    procedure NotAHandler(Msg: Text[1024])
    var
        W: Record "W Tab";
    begin
        W.Insert();
    end;
}
"#;

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn workspace(root: &Path) -> std::path::PathBuf {
    write(
        &root.join("p/app.json"),
        &format!(
            r#"{{"id":"{P_ID}","name":"P691","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}}"#
        ),
    );
    write(&root.join("p/src/P.al"), P_SRC);
    let ws = root.join("ws");
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"69169169-0000-4000-8000-000000000002","name":"W691","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{P_ID}","name":"P691","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../p"]}"#,
    );
    write(&ws.join("src/W.al"), W_SRC);
    ws
}

fn alsem(args: &[&str]) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}; {}", String::from_utf8_lossy(&out.stderr)))
}

fn touches(ws: &str, from: &str, direction: &str) -> serde_json::Value {
    alsem(&[
        "query",
        "touches",
        ws,
        "--table",
        "W Tab",
        "--from",
        from,
        "--direction",
        direction,
        "--format",
        "json",
    ])["payload"]
        .clone()
}

/// Whether `down` says the routine's cone may touch `W Tab`: it touches, or its absence is
/// not a decided `no`.
fn down_not_no(d: &serde_json::Value) -> bool {
    d["down"]["touches"] == true || d["down"]["absence"]["answer"] != "no"
}

/// The card's two fixtures, down: the test's handler and the subscriber of the event `Round`
/// raises write `W Tab`, so neither the test nor `Go` answers `no` (touches down follows the
/// `test-handler` and `platform-event` typed edges: `AbsenceCones` and the cone).
///
/// Discrimination (2026-12-19): emitting no `TestHandler` edge in `resolve_file_obligations`
/// fails it (the `Codeunit H Test::T` row: a decided `no`); emitting no `PlatformEvent` edge
/// fails it (the `Codeunit R Calls::Go` row); restored, it passes.
#[test]
fn down_from_a_test_and_from_round_reaches_the_handed_over_write() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    for from in ["Codeunit H Test::T", "Codeunit R Calls::Go"] {
        let d = touches(ws, from, "down");
        assert!(down_not_no(&d), "{from}: {d:#}");
        assert_eq!(d["down"]["touches"], true, "{from}: {d:#}");
    }
}

/// Up: from the handler's write, the TEST `T` is among the callers (the solver's graph carries
/// the `test-handler` edge); from the subscriber's, `Go` is (the `platform-event` edge). The
/// callers are named (`--callers`), not counted: the dependency publisher is a caller of the
/// subscriber through the event graph whatever the new edge does (Opus r1 P2-1).
///
/// Discrimination (2026-12-19): skipping `DispatchKind::TestHandler` at the `edges.push` of
/// `combined_graph::assemble`'s targeted branch fails it (`Codeunit H Test::MsgHandler: T not
/// among []`); skipping `DispatchKind::PlatformEvent` there fails it (`Codeunit W
/// Subscribers::OnGetPrecision: Go not among ["GetDefaultRoundingPrecision"]`); restored, it
/// passes. Not by leaving the kind out of `is_edge_kind_enum`: that trips the `debug_assert`
/// above the push and aborts the debug `alsem`.
#[test]
fn up_from_the_handed_over_write_reaches_the_test_and_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    for (from, caller) in [
        ("Codeunit H Test::MsgHandler", "T"),
        ("Codeunit W Subscribers::OnGetPrecision", "Go"),
    ] {
        let up = alsem(&[
            "query",
            "touches",
            ws,
            "--table",
            "W Tab",
            "--from",
            from,
            "--direction",
            "up",
            "--callers",
            "--format",
            "json",
        ])["payload"]
            .clone();
        let callers: Vec<String> = up["up"]["callers"]
            .as_array()
            .unwrap_or_else(|| panic!("{from}: up.callers: {up:#}"))
            .iter()
            .filter_map(|c| {
                let r = c["routine"].as_str()?;
                up["routines"][r]["display"].as_str().map(str::to_string)
            })
            .collect();
        assert!(
            callers.iter().any(|c| c == caller),
            "{from}: {caller} not among {callers:?}: {up:#}"
        );
    }
}

/// The guard row (orchestrator): a raise under a guard stays guarded on the new edge. The
/// platform-event edge leaves from the raising call, and the literal guards are looked up by
/// that call's id; looked up by the wrong id, the edge reads as unguarded and the subscriber's
/// write is reached where it cannot run (false reach). `query effects` judges each row's route
/// after the literal pass (`literalRoute`, as `cli_prove_dead_paths` does):
/// - `GuardDead` (`Guarded(false)`, no recursion): the cone's parameter guard drops the raise:
///   `notInCone`;
/// - `GuardDeadRec` (`GuardedRec(false, 0)`, a recursive group): the literal pass rules it out:
///   `ruledOut`;
/// - `GuardLive` (`Guarded(true)`): the route runs: `coneRoute` (the control).
///
/// Discrimination (2026-12-19): making `TypedOutEdge::site` of a `platform-event` edge its
/// (absent) `callsite`, so the cone's parameter guard finds no guards, fails it (`R
/// Calls.GuardDead`: `left: "ruledOut", right: "notInCone"`); giving the edge no guarded site
/// in `literal_reach::edge_parts` (the literal pass's own guard) fails it (`R
/// Calls.GuardDeadRec`: `left: "coneRoute", right: "ruledOut"`); each restored, it passes.
/// (Keying `edge_parts` by `operation_id` instead of `callsite_id` is no break: the two carry
/// the same id on this kind.)
#[test]
fn a_raise_under_a_guard_stays_guarded() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    for (routine, status) in [
        ("R Calls.GuardDead", "notInCone"),
        ("R Calls.GuardDeadRec", "ruledOut"),
        ("R Calls.GuardLive", "coneRoute"),
    ] {
        let p = alsem(&[
            "query",
            "effects",
            ws,
            "--routine",
            routine,
            "--format",
            "json",
            "--deterministic",
        ])["payload"]
            .clone();
        let w_tab = |row: &serde_json::Value| -> bool {
            row["table"]
                .as_str()
                .and_then(|r| p["tables"][r]["name"].as_str())
                == Some("W Tab")
        };
        let rows: Vec<&serde_json::Value> = p["effects"]
            .as_array()
            .unwrap_or_else(|| panic!("{routine}: no effects: {p:#}"))
            .iter()
            .filter(|r| w_tab(r) && r["op"] == "Insert")
            .collect();
        assert_eq!(
            rows.len(),
            1,
            "precondition: {routine} has the subscriber's W Tab insert: {p:#}"
        );
        assert_eq!(
            rows[0]["literalRoute"]["status"], status,
            "{routine}: {:#}",
            rows[0]
        );
    }
}

/// What raises nothing keeps its `no`: `Round(x, 0.01)` with a subscriber loaded (probe P2), a
/// filter with no `%` token (P3), and a test naming a routine that carries no handler
/// attribute (the runner never calls it).
///
/// Discrimination (2026-12-19): dropping the `arity == 1` check in
/// `member_catalog::platform_events_raised` fails it (`Codeunit R Calls::GoPrecision`: touches
/// `true`); dropping the `is_test_handler_attribute` check in `bound_test_handlers` fails it
/// (`Codeunit H Test::TNoKind`: touches `true`); restored, it passes.
#[test]
fn what_raises_nothing_keeps_its_no() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    for from in [
        "Codeunit R Calls::GoPrecision",
        "Codeunit R Calls::FilterPlain",
        "Codeunit H Test::TNoKind",
    ] {
        let d = touches(ws, from, "down");
        assert_eq!(d["down"]["touches"], false, "{from}: {d:#}");
        assert_eq!(d["down"]["absence"]["answer"], "no", "{from}: {d:#}");
    }
}

/// A filter with a `%` token raises the text field's `MakeTextFilter`: its subscriber's write
/// is reached.
///
/// Discrimination (2026-12-19): making `member_catalog::filter_token` (the token rule
/// `platform_events_raised` reads) find no token fails it (touches `false`); restored, it
/// passes.
#[test]
fn a_filter_token_reaches_the_filter_subscriber() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let d = touches(ws, "Codeunit R Calls::FilterToken", "down");
    assert_eq!(d["down"]["touches"], true, "{d:#}");
}

/// The solver (`query effects`) and the digest tree (the capability cone's composed effects)
/// follow both edges: `Go`'s and the test's effects hold the `W Tab` insert.
///
/// Discrimination (2026-12-19): making the `platform-event` / `test-handler` arm in
/// `combined_graph::build_typed_edges` push nothing fails it (`digest R Calls::Go`); dropping
/// the arm outright instead trips the `debug_assert` (`typed_cone_carries has no arm`) and
/// aborts the debug `alsem`; skipping both kinds at the `edges.push` of
/// `combined_graph::assemble`'s targeted branch fails it (`effects R Calls::Go`); restored, it
/// passes. Not by leaving them out of `is_edge_kind_enum`: its `debug_assert` aborts the debug
/// `alsem`.
#[test]
fn the_solver_and_the_digest_tree_follow_the_new_edges() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    for routine in ["R Calls::Go", "H Test::T"] {
        let effects = alsem(&[
            "query",
            "effects",
            ws,
            "--routine",
            routine,
            "--format",
            "json",
        ]);
        let summary = effects["payload"]["summary"].to_string();
        assert!(summary.contains("W Tab"), "effects {routine}: {effects:#}");
        let digest = alsem(&[
            "digest",
            ws,
            "--routine",
            routine,
            "--detail",
            "--compact=false",
        ]);
        // An entry's effects are ids into `payload.effects` (the dictionary holds the table).
        let p = &digest["payload"];
        let reaches_w_tab = p["entries"][0]["effects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["effect"].as_str())
            .any(|id| p["effects"][id]["detail"]["resourceDisplay"] == "W Tab");
        assert!(reaches_w_tab, "digest {routine}: {digest:#}");
    }
}

/// The workspace's single-app model (the dependency's platform codeunits are outside it; the
/// subscribers and handlers are inside).
fn model(ws: &Path) -> al_sem::program::model::workspace::Model {
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(ws, &crate::fingerprint_needs());
    al_sem::program::model::program_calls::assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .expect("model")
}

/// The digest tree (`compose_snapshot`'s typed edges) holds each new edge under its own kind:
/// `Go` -> `OnGetPrecision` as `platform-event`, naming its event
/// (`getdefaultroundingprecision`), and `T` -> `MsgHandler` as `test-handler`, with no event.
/// Neither is a table event.
///
/// Discrimination (2026-12-19): mapping `"platform-event"` and `"test-handler"` to `break
/// 'build None` in `snapshot::derive_typed_edges` fails it (the `Go` row: `[]`); building the
/// test-handler edge as `SnapshotGraphEdge::TableEvent` fails it (the `T` row:
/// `[("table-event", "T", "MsgHandler", Some(""))]`); restored, it passes.
#[test]
fn the_digest_tree_holds_each_new_edge_under_its_own_kind() {
    use al_sem::engine::l5::snapshot::compose_snapshot;
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let snap = compose_snapshot(&model(&ws));
    let display: std::collections::BTreeMap<&str, &str> = snap
        .identities
        .stable_ids
        .iter()
        .map(String::as_str)
        .zip(snap.identities.display_names.iter().map(String::as_str))
        .collect();
    let short = |id: &str| {
        let d = display.get(id).copied().unwrap_or(id);
        d.rsplit(['.', ':']).next().unwrap_or(d).to_string()
    };
    let edges: Vec<(String, String, String, Option<String>)> = snap
        .typed_edges
        .iter()
        .map(|e| {
            (
                e.edge_kind().to_string(),
                short(e.edge_from()),
                short(e.edge_to().unwrap_or("")),
                e.edge_event_id().map(str::to_string),
            )
        })
        .collect();
    let of = |from: &str| -> Vec<&(String, String, String, Option<String>)> {
        edges.iter().filter(|e| e.1 == from).collect()
    };
    let go = of("Go");
    assert!(
        go.iter()
            .any(|(kind, _, to, event)| kind == "platform-event"
                && to == "OnGetPrecision"
                && event.as_deref().is_some_and(|ev| ev
                    .to_ascii_lowercase()
                    .contains("getdefaultroundingprecision"))),
        "{go:?}"
    );
    let t = of("T");
    assert!(
        t.iter().any(|(kind, _, to, event)| kind == "test-handler"
            && to == "MsgHandler"
            && event.is_none()),
        "{t:?}"
    );
    assert!(
        edges.iter().all(|e| e.0 != "table-event"),
        "no table event in this workspace: {edges:?}"
    );
}

/// The capability cone itself (`project_r3a3`, the cone's per-routine facts) of the card's
/// `R Calls::Go` inherits the subscriber's `W Tab` insert through the `platform-event` edge (via
/// `event-dispatch`, first hop the event), and the test `H Test::T` its handler's through the
/// `test-handler` edge (via `call`, first hop the synthetic handler site).
///
/// Discrimination (2026-12-19): making the `platform-event` / `test-handler` arm in
/// `combined_graph::build_typed_edges` push nothing fails it (the `Go` row: `[]`, no inherited
/// write; dropping the arm outright instead panics in its `debug_assert`); mapping
/// `platform-event` to `call` in `capability_via_for_edge_kind` fails it (the `Go` via row);
/// restored, it passes.
#[test]
fn the_cone_of_go_and_of_the_test_reaches_the_handed_over_write() {
    use al_sem::engine::l4::capability_cone::project_r3a3;
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let m = model(&ws);
    let cone = project_r3a3(&m);
    let stable = |name: &str| {
        m.workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("routine {name}"))
            .stable_routine_id
            .clone()
    };
    let inherited = |name: &str| {
        let id = stable(name);
        cone.summaries
            .iter()
            .find(|s| s.routine_id == id)
            .unwrap_or_else(|| panic!("no cone for {name} ({id})"))
            .capability_facts_inherited
            .clone()
    };
    let go = inherited("Go");
    assert!(
        go.iter().any(|f| f.resource_kind == "table"
            && f.op.eq_ignore_ascii_case("insert")
            && f.via == "event-dispatch"
            && f.witness_first_hop_event_id.as_deref().is_some_and(|ev| ev
                .to_ascii_lowercase()
                .contains("getdefaultroundingprecision"))),
        "{go:#?}"
    );
    let t = inherited("T");
    assert!(
        t.iter().any(|f| f.resource_kind == "table"
            && f.op.eq_ignore_ascii_case("insert")
            && f.via == "call"
            && f.witness_first_hop_operation_id
                .as_deref()
                .is_some_and(|op| op.to_ascii_lowercase().contains("#handler#msghandler"))),
        "{t:#?}"
    );
}

/// Review r2 (sol 3): a top-level `L.SetFilter(Name, F)` with a filter text the call does not
/// show MAY raise `MakeTextFilter` (only with a `%` token): its subscriber's `W Tab` insert is
/// no `unconditional-on-success` write. The control: the same call with a literal `%MYTOKEN`
/// raises it every time, so that write is unconditional on success.
///
/// Discrimination (2026-12-19): building the snapshot's `PlatformEvent` with `fires: Always`
/// (the typed edge's `fires` ignored) in `snapshot::derive_typed_edges` fails it (`left !=
/// right`: `FilterUnseen` reads `unconditional-on-success`); restored, it passes.
#[test]
fn a_raise_the_call_may_not_make_is_not_unconditional() {
    let dir = tempfile::tempdir().unwrap();
    let ws = workspace(dir.path());
    let ws = ws.to_str().unwrap();
    let evidence = |routine: &str| {
        let r = alsem(&["prove", ws, routine, "writes-table:W Tab"])["payload"]["result"].clone();
        assert_eq!(r["answer"], "yes", "{routine}: {r:#}");
        r["evidence"][0]["conditionality"].clone()
    };
    assert_ne!(
        evidence("R Calls::FilterUnseen"),
        "unconditional-on-success"
    );
    assert_eq!(
        evidence("R Calls::FilterToken"),
        "unconditional-on-success",
        "control: a literal token raises the event every time"
    );
}

/// The dependency for [`a_record_filter_crossing_names_its_site`]: the platform codeunits and a
/// subscriber of its own that writes its own table (so a workspace raise crosses into it).
const PD_SRC: &str = r#"table 60100 "D Tab"
{
    fields { field(1; Code; Code[20]) { } }
    keys { key(PK; Code) { } }
}

codeunit 60120 "D Subscribers"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Filter Helper Triggers", 'MakeTextFilter', '', false, false)]
    local procedure OnMakeTextFilter(var TextFilterText: Text)
    var
        T: Record "D Tab";
    begin
        T.Code := 'F';
        T.Insert();
    end;
}
"#;

const WD_SRC: &str = r#"table 50101 "W Log"
{
    fields
    {
        field(1; Code; Code[20]) { }
        field(2; Name; Text[50]) { }
    }
    keys { key(PK; Code) { } }
}

codeunit 50121 "R Calls"
{
    procedure FilterToken()
    var
        L: Record "W Log";
    begin
        L.SetFilter(Name, '%MYTOKEN');
    end;
}
"#;

/// CDO's presubmit (`cdo_entry_point_counts_agree`): a `Rec.SetFilter` raise is keyed by its
/// record operation's id, and the digest placed a crossing's site through the call-site index
/// only, so the crossing into a dependency subscriber printed `entered at` with no place (and
/// the scope's site count named a site no line showed). Its site is the `SetFilter` line.
///
/// Discrimination (2026-12-19): dropping the operation-index fallback in `digest.rs`'s
/// `boundary_terminal` (the `PlatformEvent` arm) fails it ("the crossing names the SetFilter line
/// 17": no `entered at ws:src/W.al:17`); restored, it passes.
#[test]
fn a_record_filter_crossing_names_its_site() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("p/app.json"),
        &format!(
            r#"{{"id":"{P_ID}","name":"P691","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[]}}"#
        ),
    );
    write(&root.join("p/src/P.al"), P_SRC);
    write(&root.join("p/src/D.al"), PD_SRC);
    let ws = root.join("ws");
    write(
        &ws.join("app.json"),
        &format!(
            r#"{{"id":"69169169-0000-4000-8000-000000000002","name":"W691","publisher":"t","version":"1.0.0.0","runtime":"15.0","dependencies":[{{"id":"{P_ID}","name":"P691","publisher":"t","version":"1.0.0.0"}}]}}"#
        ),
    );
    write(
        &ws.join("al-sem.dependencies.json"),
        r#"{"sources":["../p"]}"#,
    );
    write(&ws.join("src/W.al"), WD_SRC);
    let line = WD_SRC
        .lines()
        .position(|l| l.contains("SetFilter"))
        .expect("precondition: the SetFilter line")
        + 1;
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args([
            "explain",
            ws.to_str().unwrap(),
            "--routine",
            "R Calls::FilterToken",
            "--detail",
        ])
        .env("RUST_LOG", "off")
        .output()
        .unwrap();
    let card = String::from_utf8_lossy(&out.stdout);
    assert!(
        card.contains("D Subscribers"),
        "precondition: the raise crosses into the dependency subscriber:\n{card}"
    );
    assert!(
        card.contains(&format!("entered at ws:src/W.al:{line}")),
        "the crossing names the SetFilter line {line}:\n{card}"
    );
    assert!(!card.contains("entered at  "), "an empty site:\n{card}");
}
