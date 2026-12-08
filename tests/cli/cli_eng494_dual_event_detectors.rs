//! ENG-494: the detectors on procedures that are both an event subscriber and an event
//! (`tests/r0-corpus/ws-event-dual-role`). BC 28 raises such a procedure's event when it is called
//! directly and when it runs as a subscriber, passing the arguments through, and alc refuses a body
//! in it (`tests/bc-probes/eng494-subscriber-event`). The test drives the real analyze pipeline.
//!
//! What each row pins (and the break that removes or adds it):
//! - `d55`/`d2` on `Loop` and `d54` on `TryIt`: a call of the dual event `OnL` raises it (break: the
//!   reader back on `kind == "event-publisher"`, `d55.rs`/`d2.rs`/`d54.rs`);
//! - `d59` on `OnGate` only, not on `OnGateRelay`, whose signature `OnGate` fixes (break: `d59.rs`
//!   on `declares_event()`);
//! - `d7` on the real cycle `OnX` <-> `OnY`, and `d12` on `OnGateRelay` (no subscriber): the event
//!   inventory (`program::model::events`).

use std::path::Path;

use al_sem::engine::gate::filter::Scope;
use al_sem::engine::gate::run::{AnalyzeArgs, OutputFormat, run_analyze_with_exit};

/// `"dNN | <object> | <routine>"` for every finding, default (cross-app) mode, primary scope, sorted.
fn rows() -> Vec<String> {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r0-corpus/ws-event-dual-role");
    let args = AnalyzeArgs {
        workspace: ws.to_string_lossy().to_string(),
        min_severity: None,
        detector: None,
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
    let out =
        match run_analyze_with_exit(&args.read_inputs(), &args.read_request(), &args, "494-test") {
            Ok((out, ..)) => out,
            Err(e) => panic!("run_analyze failed: {e}"),
        };
    let json: serde_json::Value = serde_json::from_str(&out).expect("analyze JSON must parse");
    let mut rows: Vec<String> = json["payload"]["findings"]
        .as_array()
        .expect("findings array")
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
            "d12 | Dual GateRelay | OnGateRelay",
            "d2 | Dual Loop | Loop",
            "d54 | Dual Loop | TryIt",
            "d55 | Dual Loop | Loop",
            "d59 | Dual Gate | OnGate",
            "d7 | Dual CycX | OnX",
        ]
    );
}
