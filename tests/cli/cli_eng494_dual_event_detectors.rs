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
fn findings(scope: Scope, detector: Option<&str>) -> Vec<serde_json::Value> {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus/ws-event-dual-role");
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
        with_evidence: false,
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

/// `"dNN | <object> | <routine>"` for every finding, primary scope, sorted.
fn rows() -> Vec<String> {
    let mut rows: Vec<String> = findings(Scope::Primary, None)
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
            "d12 | Dual ArmsEventLast | OnArm",
            "d12 | Dual GateRelay | OnGateRelay",
            "d2 | Dual Loop | Loop",
            "d2 | Dual RelayLoop | LoopA",
            "d54 | Dual ArmsEventFirst | ArmTry",
            "d54 | Dual ArmsEventLast | ArmTry",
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
    let mut got: Vec<(String, String)> =
        findings(Scope::All, Some("d45-event-transitive-table-exposure"))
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
