//! #343: d39's `callerPersists` also counts a later `var` helper, or a call on
//! the record to a table procedure, that persists the record on every path to
//! an exit (`helperPersists`). Path-sensitive: an `exit` reached with the
//! callee's dirt unsaved keeps the finding, unless that path runs only when the
//! callee returned the value on which it leaves the record clean (the shape
//! `if HasColor(..) then exit;`, where only `false` means the record changed).
//!
//! Drives the REAL analyze pipeline (`run_analyze_with_exit`) over the committed
//! fixture `tests/fixtures/issue-343/ws-helper`; every precondition is written in
//! the fixture source, one routine per shape, and the test asserts the EXACT
//! d39 rows.

use std::path::{Path, PathBuf};

use al_sem::engine::gate::filter::Scope;
use al_sem::engine::gate::run::{AnalyzeArgs, OutputFormat, run_analyze_with_exit};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/issue-343/ws-helper")
}

/// `"<routine>\tL<line>"` for each d39 finding, sorted.
fn d39_rows() -> Vec<String> {
    let args = AnalyzeArgs {
        workspace: fixture().to_string_lossy().to_string(),
        min_severity: None,
        detector: Some("d39-record-left-dirty-across-chain".to_string()),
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
        match run_analyze_with_exit(&args.read_inputs(), &args.read_request(), &args, "343-test") {
            Ok((out, ..)) => out,
            Err(e) => panic!("run_analyze failed: {e}"),
        };
    let json: serde_json::Value = serde_json::from_str(&out).expect("analyze JSON must parse");
    let mut rows: Vec<String> = json["payload"]["findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .filter(|f| f["detector"] == "d39-record-left-dirty-across-chain")
        .map(|f| {
            let loc = &f["primaryLocation"];
            format!(
                "{}\tL{}",
                loc["routineName"].as_str().expect("routineName"),
                loc["line"].as_u64().expect("line")
            )
        })
        .collect();
    rows.sort();
    rows
}

/// Nine shapes are skipped: `GuardOnCleanValue` (the guard leaves only when the
/// callee left the record clean), `PlainHelper`, `ReceiverCall` (a call on the
/// record to a table procedure), `NestedHelper` (a helper persisting through its
/// own helper), `ThreeLevels` (three helper levels), `PreservingHelper` (a helper
/// between that provably leaves the record be), `GuardWithCleanHelper` (a
/// guard whose callee's helper provably makes no dirt), and `InsertingHelper`
/// and `InsertInCondition` (the save is an `Insert`). Each of the other 31
/// reports; the fixture says why. Without the `helperPersists` skip all 40 report.
#[test]
fn d39_counts_a_helper_that_persists_on_every_path() {
    let mut expected = vec![
        // A path of the caller that does not reach the save, or may not.
        "ExitBeforeHelper\tL71",
        "SaveInOtherArm\tL82",
        "ForHeader\tL99",
        "TernaryShape\tL107",
        "AssertErrorShape\tL115",
        // A guard, or an exit, on the value the dirtying call returned.
        "GuardOnDirtyValue\tL143",
        "ExitWithCall\tL153",
        "LoopGuard\tL163",
        "RepeatGuard\tL613",
        "GuardNeverClean\tL181",
        "ReceiverInClean\tL218",
        "WrappedReceiverInClean\tL242",
        "PublisherInClean\tL268",
        "AssignInHelperClean\tL296",
        "AssignDirectClean\tL316",
        // A helper that does not provably save on every path.
        "HelperOnOnePath\tL334",
        "EarlyExitHelper\tL350",
        "IsHandledHelper\tL373",
        "PublisherBeforeSave\tL389",
        "HelperReinits\tL404",
        "TryHelperShape\tL418",
        "AliasSave\tL434",
        "FourLevels\tL486",
        // Something between the call and the save may drop the write.
        "AssertInHelper\tL511",
        "CallerReloads\tL520",
        "IndirectReplace\tL534",
        "AssignFromCall\tL548",
        "ReassignInLoop\tL560",
        "ReassignInRepeat\tL626",
        "GlobalTouch\tL572",
        "OnAfterInsert\tL24", // HExt.al
    ];
    expected.sort();
    assert_eq!(d39_rows(), expected);
}
