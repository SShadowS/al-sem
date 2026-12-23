//! ENG-494: the detectors on procedures that are both an event subscriber and an event
//! (`tests/r0-corpus/ws-event-dual-role`). BC 28 raises such a procedure's event when it is called
//! directly and when it runs as a subscriber, passing the arguments through, and alc refuses a body
//! in it (`tests/bc-probes/eng494-subscriber-event`). The test drives the real analyze pipeline.
//!
//! What each row pins (and the break that removes or adds it):
//! - `d55`/`d2` on `Loop` and `d54` on `TryIt`: a call of the dual event `OnL` raises it (break: the
//!   reader back on `kind == "event-publisher"`, `d55.rs`/`d2.rs`/`d54.rs`);
//! - `d2` on `LoopA`: `OnA`'s subscriber `OnL` is an event, raised each time `OnA` is, and its subscriber
//!   `HL` writes (break: no relay expansion of `sub_edges` in `d2.rs`);
//! - `d54`/`d55` on both `Dual Arms*`: two `#if` arms that subscribe alike share one id and only one is
//!   an event, either way round (break: `DetectorContext::id_declares_event` reads the last row only);
//! - `d59` on `OnGate` only, not on `OnGateRelay`, whose signature `OnGate` fixes (break: `d59.rs`
//!   on `declares_event()`);
//! - `d7` on the real cycle `OnX` <-> `OnY`, and `d12` on `OnGateRelay` and the `OnArm`s (no
//!   subscriber): the event inventory (`program::model::events`).
//!
//! `d45` (scope all): `OnA`'s writers are `OnL` (depth 1) and `OnL`'s own subscriber `HL` (depth 2), the
//! routine that writes (break: no own-event hop in `event_flow::collect_relay_subscribers` counts 1).

use std::path::Path;

use al_sem::engine::gate::filter::Scope;
use al_sem::engine::gate::run::{AnalyzeArgs, OutputFormat, run_analyze_with_exit};

/// The analyze findings, default (cross-app) mode, sorted by `rows`' key.
fn findings(scope: Scope, detector: Option<&str>, with_evidence: bool) -> Vec<serde_json::Value> {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus/ws-event-dual-role");
    findings_in(&ws, scope, detector, with_evidence)
}

/// [`findings`] on workspace `ws`.
fn findings_in(
    ws: &Path,
    scope: Scope,
    detector: Option<&str>,
    with_evidence: bool,
) -> Vec<serde_json::Value> {
    let args = AnalyzeArgs {
        workspace: ws.to_string_lossy().to_string(),
        min_severity: None,
        detector: detector.map(str::to_string),
        preset: None,
        scope,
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
        with_evidence,
    };
    let out =
        match run_analyze_with_exit(&args.read_inputs(), &args.read_request(), &args, "494-test") {
            Ok((out, ..)) => out,
            Err(e) => panic!("run_analyze failed: {e}"),
        };
    let json: serde_json::Value = serde_json::from_str(&out).expect("analyze JSON must parse");
    json["payload"]["findings"]
        .as_array()
        .expect("findings array")
        .clone()
}

/// `"dNN | <object> | <routine>"` for every finding of the default set and the opt-in d7, d12, d54,
/// d55 and d59, primary scope, sorted.
fn rows() -> Vec<String> {
    let mut ids: Vec<String> = al_sem::engine::l5::detectors::default_detectors()
        .into_iter()
        .map(|d| d.name)
        .collect();
    // One of them may be in the default set again: name each detector once.
    for id in [
        "d7-recursive-event-expansion",
        "d12-dead-integration-event",
        "d54-publish-in-tryfunction-cone",
        "d55-event-publish-in-loop",
        "d59-integrationevent-var-boolean-guard",
    ] {
        if !ids.iter().any(|i| i == id) {
            ids.push(id.to_string());
        }
    }
    let mut rows: Vec<String> = findings(Scope::Primary, Some(&ids.join(",")), false)
        .iter()
        .map(|f| {
            let loc = &f["primaryLocation"];
            format!(
                "{} | {} | {}",
                f["detector"].as_str().unwrap().split('-').next().unwrap(),
                loc["objectName"].as_str().unwrap(),
                loc["routineName"].as_str().unwrap(),
            )
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn dual_role_event_findings() {
    assert_eq!(
        rows(),
        vec![
            "d12 | Dual ArmsEventFirst | OnArm",
            "d12 | Dual ArmsEventFirst | OnArmInner",
            "d12 | Dual ArmsEventLast | OnArm",
            "d12 | Dual CondAttr | CondPub",
            "d12 | Dual CondAttr | OnCondInner",
            "d12 | Dual GateRelay | OnGateRelay",
            "d2 | Dual Loop | Loop",
            "d2 | Dual RelayLoop | LoopA",
            "d54 | Dual ArmsEventFirst | ArmTry",
            "d54 | Dual ArmsEventFirst | ArmTry",
            "d54 | Dual ArmsEventLast | ArmTry",
            "d54 | Dual CondAttr | CondTry",
            "d54 | Dual Loop | TryIt",
            "d55 | Dual ArmsEventFirst | ArmLoop",
            "d55 | Dual ArmsEventLast | ArmLoop",
            "d55 | Dual Loop | Loop",
            "d55 | Dual RelayLoop | LoopA",
            "d59 | Dual Gate | OnGate",
            "d7 | Dual CycX | OnX",
        ]
    );
}

#[test]
fn d45_counts_the_writer_behind_a_relay() {
    let mut got: Vec<(String, String)> = findings(
        Scope::All,
        Some("d45-event-transitive-table-exposure"),
        false,
    )
    .iter()
    .map(|f| {
        let rc = f["rootCause"].as_str().unwrap();
        let count = rc
            .split(" dispatches to ")
            .nth(1)
            .and_then(|s| s.split(" that write").next())
            .unwrap_or(rc);
        (
            f["primaryLocation"]["routineName"]
                .as_str()
                .unwrap()
                .to_string(),
            count.to_string(),
        )
    })
    .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("OnA".to_string(), "2 subscriber(s)".to_string()),
            ("OnL".to_string(), "1 subscriber(s)".to_string()),
        ],
        "OnA reaches OnL and, through OnL's own event, HL"
    );
}

/// Each finding's evidence as `"note @startLine"` steps, for `detector` on `routine` in `object`, sorted.
fn evidence(detector: &str, object: &str, routine: &str) -> Vec<Vec<String>> {
    let mut paths: Vec<Vec<String>> = findings(Scope::Primary, Some(detector), true)
        .iter()
        .filter(|f| {
            f["primaryLocation"]["objectName"] == object
                && f["primaryLocation"]["routineName"] == routine
        })
        .map(|f| {
            f["evidencePath"]
                .as_array()
                .expect("evidencePath")
                .iter()
                .map(|s| {
                    let note = s["note"].as_str().unwrap();
                    // The subscriber note names the app; keep the routine part.
                    let note = note.split(" (app ").next().unwrap();
                    format!("{note} @{}", s["sourceAnchor"]["range"]["startLine"])
                })
                .collect()
        })
        .collect();
    paths.sort();
    paths
}

/// d54 walks on through the `#if` arm that is a plain subscriber (its body calls `OnArmInner`) and
/// cites the event arm (line 167) for `OnArm` itself, and the arm that makes the call (173) for the
/// hop, not the last plain arm (180).
#[test]
fn d54_walks_through_a_plain_arm_and_cites_the_event_arm() {
    assert_eq!(
        evidence(
            "d54-publish-in-tryfunction-cone",
            "Dual ArmsEventFirst",
            "ArmTry"
        ),
        [
            vec![
                "[TryFunction] ArmTry @159",
                "OnArm @173",
                "event publisher OnArmInner @186"
            ],
            vec!["[TryFunction] ArmTry @159", "event publisher OnArm @167"],
        ]
    );
}

/// d12 cites the `#if` arm that declares the event (line 167), not the id's last row, a plain arm (180)
/// (Fable r4).
#[test]
fn d12_cites_the_event_arm() {
    assert_eq!(
        evidence("d12-dead-integration-event", "Dual ArmsEventFirst", "OnArm"),
        [vec!["publishes OnArm @167"]]
    );
}

/// d54 reaches an event whose attribute is under `#if` and stops there, as master does: walking on
/// through it (in the other build a plain procedure calling `OnCondInner`) joined hops from builds
/// that exclude each other (sol r4 #2; the `#if`-aware walk is ENG-525). Break: walk on through every
/// reached event in `d54.rs` and `CondPub @235 -> OnCondInner @243` comes back.
#[test]
fn d54_stops_at_a_conditional_event() {
    assert_eq!(
        evidence(
            "d54-publish-in-tryfunction-cone",
            "Dual CondAttr",
            "CondTry"
        ),
        [vec![
            "[TryFunction] CondTry @227",
            "event publisher CondPub @235"
        ]]
    );
}

/// Sol r4 #4 / Fable fix-r4 #1: d45's per-publisher cap (16) ranks a table only an ENG-494 relay
/// reaches after the rest. `OnE`'s direct subscriber writes 16 tables; its subscriber `RelayE` is
/// also an event (no body), and so is `RelayE`'s subscriber `RelayF`, whose subscriber writes
/// `A Relay`, whose id sorts first. Master saw no such relay and reported the 16 direct tables; they
/// are kept. Breaks: rank by id alone in `d45.rs`, or read `RelayE`'s dispatch edges as calls in
/// master's walk (`event_flow.rs`, Fable fix-r4b: two relays in a row), and `A Relay` displaces
/// `Z Direct 16`.
#[test]
fn d45_cap_keeps_what_master_reported() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id": "49449449-4494-4494-4494-494494494497", "name": "WSRelayCap", "publisher": "Test",
            "version": "1.0.0.0", "platform": "26.0.0.0", "runtime": "13.0", "dependencies": []}"#,
    )
    .unwrap();
    let mut al = String::from(
        "table 50100 \"A Relay\"\n{\n    fields { field(1; K; Integer) { } }\n    keys { key(PK; K) { } }\n}\n",
    );
    let mut writes = String::new();
    let mut vars = String::new();
    for n in 1..=16 {
        al += &format!(
            "table {} \"Z Direct {n:02}\"\n{{\n    fields {{ field(1; K; Integer) {{ }} }}\n    keys {{ key(PK; K) {{ }} }}\n}}\n",
            50100 + n
        );
        vars += &format!("        T{n}: Record \"Z Direct {n:02}\";\n");
        writes += &format!("        T{n}.K := 1;\n        T{n}.Insert();\n");
    }
    al += r#"codeunit 50120 "Cap Pub"
{
    procedure Fire()
    begin
        OnE();
    end;

    [IntegrationEvent(false, false)]
    procedure OnE()
    begin
    end;
}

codeunit 50121 "Cap Relay"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Cap Pub", 'OnE', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure RelayE()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Cap Relay", 'RelayE', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure RelayF()
    begin
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Cap Relay", 'RelayF', '', false, false)]
    local procedure WriteRelay()
    var
        A: Record "A Relay";
    begin
        A.K := 1;
        A.Insert();
    end;
}
"#;
    al += &format!(
        "codeunit 50122 \"Cap Direct\"\n{{\n    [EventSubscriber(ObjectType::Codeunit, Codeunit::\"Cap Pub\", 'OnE', '', false, false)]\n    local procedure WriteDirect()\n    var\n{vars}    begin\n{writes}    end;\n}}\n"
    );
    std::fs::write(dir.path().join("Cap.al"), al).unwrap();
    let tables: Vec<String> = findings_in(
        dir.path(),
        Scope::All,
        Some("d45-event-transitive-table-exposure"),
        false,
    )
    .iter()
    .filter(|f| f["primaryLocation"]["routineName"] == "OnE")
    .map(|f| f["affectedTables"][0].as_str().unwrap_or("?").to_string())
    .collect();
    assert_eq!(tables.len(), 16, "{tables:?}");
    assert!(
        !tables.iter().any(|t| t.ends_with("/table/50100")),
        "OnE keeps the 16 tables master reported: {tables:?}"
    );
}

/// Sol r4 #5: an event whose `#if` arms are an IntegrationEvent (line 5) and a BusinessEvent (line 10)
/// is a dead integration event; d12 cites the IntegrationEvent arm, not the last event arm.
/// Break: cite `ctx.event_row` in `d12.rs` and the anchor moves to line 10.
#[test]
fn d12_cites_the_integration_arm() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id": "49449449-4494-4494-4494-494494494496", "name": "WSMixedArms", "publisher": "Test",
            "version": "1.0.0.0", "platform": "26.0.0.0", "runtime": "13.0", "dependencies": []}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("Mix.al"),
        r#"codeunit 50100 "Mix Pub"
{
#if ENG494MIX
    [IntegrationEvent(false, false)]
    procedure OnMix()
    begin
    end;
#else
    [BusinessEvent(false)]
    procedure OnMix()
    begin
    end;
#endif

    procedure Fire()
    begin
        OnMix();
    end;
}
"#,
    )
    .unwrap();
    let lines: Vec<u64> = findings_in(
        dir.path(),
        Scope::Primary,
        Some("d12-dead-integration-event"),
        false,
    )
    .iter()
    .map(|f| f["primaryLocation"]["line"].as_u64().unwrap())
    .collect();
    assert_eq!(lines, [5]);
}

/// Sol r3 #3 / r4 #1: a relay reached by a subscription that may be skipped (an unbound manual
/// subscriber) may never run, so d2 does not follow it to its subscribers: `LoopManual` is silent,
/// as on master. `LoopAuto`, the same shape with an automatic relay, is reported (control).
/// Fable fix-r4 #2: `LoopLeaf`'s relay is automatic, but the relay's only writing subscriber is an
/// unbound manual one: not counted, so `LoopLeaf` is silent, as on master.
/// Breaks: drop `skippable` from d2's relay loop and `LoopManual` is reported; drop the
/// `conditional` filter on the relay's own dispatch edges and `LoopLeaf` is reported.
#[test]
fn d2_does_not_follow_a_skippable_relay() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        r#"{"id": "49449449-4494-4494-4494-494494494495", "name": "WSRelaySkip", "publisher": "Test",
            "version": "1.0.0.0", "platform": "26.0.0.0", "runtime": "13.0", "dependencies": []}"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("Relay.al"),
        r#"table 50090 "Skip Log"
{
    fields { field(1; "No."; Integer) { } }
    keys { key(PK; "No.") { } }
}

codeunit 50091 "Skip Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnAuto()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnManual()
    begin
    end;

    [IntegrationEvent(false, false)]
    procedure OnLeaf()
    begin
    end;
}

codeunit 50092 "Skip Loops"
{
    procedure LoopAuto()
    var
        Pub: Codeunit "Skip Pub";
        i: Integer;
    begin
        for i := 1 to 3 do
            Pub.OnAuto();
    end;

    procedure LoopManual()
    var
        Pub: Codeunit "Skip Pub";
        i: Integer;
    begin
        for i := 1 to 3 do
            Pub.OnManual();
    end;

    procedure LoopLeaf()
    var
        Pub: Codeunit "Skip Pub";
        i: Integer;
    begin
        for i := 1 to 3 do
            Pub.OnLeaf();
    end;
}

codeunit 50096 "Skip RelayLeaf"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Skip Pub", 'OnLeaf', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure RelayLeaf()
    begin
    end;
}

codeunit 50097 "Skip ManualLeaf"
{
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Skip RelayLeaf", 'RelayLeaf', '', false, false)]
    local procedure WriteLeaf()
    var
        Log: Record "Skip Log";
    begin
        Log."No." := 3;
        Log.Insert();
    end;
}

codeunit 50093 "Skip RelayAuto"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Skip Pub", 'OnAuto', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure RelayAuto()
    begin
    end;
}

codeunit 50094 "Skip RelayManual"
{
    EventSubscriberInstance = Manual;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Skip Pub", 'OnManual', '', false, false)]
    [IntegrationEvent(false, false)]
    local procedure RelayManual()
    begin
    end;
}

codeunit 50095 "Skip Writers"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Skip RelayAuto", 'RelayAuto', '', false, false)]
    local procedure WriteAuto()
    var
        Log: Record "Skip Log";
    begin
        Log."No." := 1;
        Log.Insert();
    end;

    [EventSubscriber(ObjectType::Codeunit, Codeunit::"Skip RelayManual", 'RelayManual', '', false, false)]
    local procedure WriteManual()
    var
        Log: Record "Skip Log";
    begin
        Log."No." := 2;
        Log.Insert();
    end;
}
"#,
    )
    .unwrap();
    let loops: Vec<String> = findings_in(
        dir.path(),
        Scope::All,
        Some("d2-event-fanout-in-loop"),
        false,
    )
    .iter()
    .map(|f| {
        f["primaryLocation"]["routineName"]
            .as_str()
            .unwrap()
            .to_string()
    })
    .collect();
    assert_eq!(loops, ["LoopAuto"]);
}

/// d2's evidence names the relay between the raised event and the writing subscriber.
#[test]
fn d2_evidence_names_the_relay() {
    assert_eq!(
        evidence("d2-event-fanout-in-loop", "Dual RelayLoop", "LoopA"),
        [vec![
            "loop raises event OnA @142",
            "subscriber OnL raises its own event OnL @116",
            "subscriber HL in Dual LoopSub @124",
            "Insert on Dual Log @129",
        ]]
    );
}
