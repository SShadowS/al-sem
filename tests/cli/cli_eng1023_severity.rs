//! ENG-1023: a detector reports at most `medium` until half of its judged findings are useful, and a
//! run that asks for more than `medium` says which of its detectors can reach that level.

use std::process::Command;

const D1: &str = "d1-db-op-in-loop";
const D2: &str = "d2-event-fanout-in-loop";
const D33: &str = "d33-unfiltered-bulk-write";

/// Stdout, stderr and exit code of `alsem analyze` on a corpus workspace.
fn analyze(ws: &str, detectors: &str, extra: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze", "--detector", detectors])
        .args(extra)
        .arg(format!(
            "{}/tests/r0-corpus/{ws}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .env("RUST_LOG", "off")
        .output()
        .expect("spawn alsem");
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
        out.status.code().unwrap(),
    )
}

fn severities(ws: &str, detector: &str) -> Vec<String> {
    let (out, err, _) = analyze(ws, detector, &["--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {err}"));
    v["payload"]["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["severity"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn only_a_detector_with_enough_useful_findings_reports_above_medium() {
    // d33 gives `critical` and `high` here, d1 `high`.
    for (ws, detector) in [("ws-d33", D33), ("ws-d1", D1)] {
        let got = severities(ws, detector);
        assert!(got.iter().any(|s| s == "medium"), "{detector}: {got:?}");
        assert!(
            !got.iter().any(|s| s == "high" || s == "critical"),
            "{detector}: {got:?}"
        );
    }
    let got = severities("ws-d2", D2);
    assert!(got.iter().any(|s| s == "high"), "{D2}: {got:?}");
}

/// ENG-963: a baseline holds the detector's own severity, so one that leaves the cap later brings none
/// of its accepted findings back.
#[test]
fn a_baseline_holds_the_detectors_own_severity() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("baseline.json");
    let baseline = ["--baseline", file.to_str().unwrap(), "--format", "json"];
    analyze(
        "ws-d33",
        D33,
        &[&baseline[..], &["--update-baseline"]].concat(),
    );
    let accepted = std::fs::read_to_string(&file).unwrap();
    assert!(
        accepted.contains("\"severity\": \"critical\""),
        "{accepted}"
    );
    let (out, ..) = analyze("ws-d33", D33, &baseline);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["payload"]["findings"], serde_json::json!([]));
}

#[test]
fn fail_on_follows_the_reported_severity() {
    let exit = |ws, detector, level| analyze(ws, detector, &["--fail-on", level]).2;
    assert_eq!(exit("ws-d33", D33, "high"), 0);
    assert_eq!(exit("ws-d33", D33, "medium"), 1);
    assert_eq!(exit("ws-d2", D2, "high"), 1);
}

#[test]
fn a_level_above_medium_says_which_detectors_can_reach_it() {
    let both = format!("{D1},{D2}");
    let only_d2 =
        format!("high: in this run only {D2} can report high; every other detector reports");
    for (detectors, flag, level, want) in [
        (both.as_str(), "--fail-on", "high", only_d2.as_str()),
        (both.as_str(), "--min-severity", "high", only_d2.as_str()),
        // d2 does not run.
        (
            D1,
            "--fail-on",
            "high",
            "high: no detector in this run reports high",
        ),
        // d2 runs, and never reports `critical`.
        (
            both.as_str(),
            "--fail-on",
            "critical",
            "critical: no detector in this run reports critical",
        ),
    ] {
        let want = format!("{flag} {want}");
        for format in ["terminal", "json", "sarif", "html", "pr-summary"] {
            let (out, err, _) = analyze("ws-d2", detectors, &[flag, level, "--format", format]);
            assert_eq!(err.matches(&want).count(), 1, "{format} stderr: {err}");
            let in_document = usize::from(format != "terminal");
            assert_eq!(out.matches(&want).count(), in_document, "{format}: {out}");
        }
    }
    let (out, err, _) = analyze("ws-d2", &both, &["--fail-on", "medium"]);
    assert!(!format!("{out}{err}").contains("in this run"), "{out}{err}");
}
