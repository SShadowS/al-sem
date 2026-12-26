//! ENG-1023: a detector reports at most `medium` until half of its judged findings are useful, and a
//! run that asks for more than `medium` says which of its detectors can reach that level.

use std::process::Command;

const D1: &str = "d1-db-op-in-loop";
const D2: &str = "d2-event-fanout-in-loop";
const D33: &str = "d33-unfiltered-bulk-write";

fn corpus(ws: &str) -> String {
    format!("{}/tests/r0-corpus/{ws}", env!("CARGO_MANIFEST_DIR"))
}

/// Stdout, stderr and exit code of `alsem analyze` on a corpus workspace.
fn analyze(ws: &str, detectors: &str, extra: &[&str]) -> (String, String, i32) {
    let named = ["analyze", &corpus(ws), "--detector", detectors];
    alsem(&[&named[..], extra].concat())
}

fn alsem(args: &[&str]) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(args)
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
    assert_eq!(exit("ws-d33", D33, "medium"), 1);
    assert_eq!(exit("ws-d2", D2, "high"), 1);
    assert_eq!(exit("ws-d1", D2, "high"), 0);
    // d1 reports a finding here too, at `medium`.
    assert_eq!(exit("ws-d1", &format!("{D1},{D2}"), "high"), 0);
}

/// ENG-1154: a build that asks for a level nothing in its run can reach would always pass, so it stops
/// with exit code 3, a wrong setting, and says what to run instead.
#[test]
fn a_fail_on_that_nothing_can_reach_is_refused() {
    let ws = corpus("ws-d2");
    let dir = tempfile::tempdir().unwrap();
    let mine = dir.path().join("mine.json");
    let mine = mine.to_str().unwrap();
    let plain = "this run names no checks";
    let named = "none of the checks this run names can report";
    // Those of a plain run of alsem 3.1.0 that could report `high` or `critical` then.
    let old = "--detector d1-db-op-in-loop,d2-event-fanout-in-loop,d7-recursive-event-expansion,\
               d10-self-modifying-loop,d16-obsolete-routine-call,d33-unfiltered-bulk-write,\
               d34-commit-in-loop,d35-commit-in-event-subscriber,d38-subscriber-to-obsolete-event,\
               d41-transitive-filter-loss,d43-event-ishandled-skip,d52-bulk-write-param-no-temp-guard,\
               d55-event-publish-in-loop ";
    for (args, level, why, checks) in [
        // d2 runs and could report `high`, but the run doesn't name it.
        (&[][..], "high", plain, old),
        (&[], "critical", plain, old),
        (
            &["--detector", D1],
            "high",
            named,
            "--detector d1-db-op-in-loop ",
        ),
        // d2 never reports `critical`.
        (
            &["--detector", D2],
            "critical",
            named,
            "--detector d2-event-fanout-in-loop ",
        ),
        (
            &["--preset", "transaction-integrity"],
            "high",
            named,
            "--preset transaction-integrity ",
        ),
        // Nothing is written either.
        (
            &["--baseline", mine, "--update-baseline"],
            "high",
            plain,
            old,
        ),
    ] {
        let run = [&["analyze", &ws, "--fail-on", level][..], args].concat();
        let (out, err, code) = alsem(&run);
        assert_eq!((out.as_str(), code), ("", 3), "{run:?}: {err}");
        assert!(err.contains(&format!("--fail-on {level}: {why}")), "{err}");
        assert!(
            err.contains(&format!("alsem analyze {ws} {checks}")),
            "{err}"
        );
    }
    assert!(!std::path::Path::new(mine).exists());

    // At `medium` and below a plain run is as before.
    for level in ["medium", "low", "info"] {
        let (out, err, code) = alsem(&["analyze", &ws, "--fail-on", level, "--format", "json"]);
        assert!(code <= 1 && !out.is_empty(), "{level}: {code} {err}");
    }
    // So is one that only filters.
    let (out, err, code) = alsem(&[
        "analyze",
        &ws,
        "--min-severity",
        "critical",
        "--format",
        "json",
    ]);
    assert!(code == 0 && !out.is_empty(), "{code} {err}");
}

/// The commands a refused run prints work as they stand, in a shell.
#[cfg(unix)]
#[test]
fn the_commands_a_refused_fail_on_prints_can_be_run() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a baseline.json");
    let ws = dir.path().join(r#"it's R&D "$HOME""#);
    std::fs::create_dir_all(ws.join("src")).unwrap();
    for part in ["app.json", "src/Codeunit.al", "src/Tables.al"] {
        std::fs::copy(format!("{}/{part}", corpus("ws-d33")), ws.join(part)).unwrap();
    }
    let given = [
        "analyze",
        ws.to_str().unwrap(),
        "--fail-on",
        "high",
        "--baseline",
        file.to_str().unwrap(),
    ];
    let two_lines = format!("{D1},\n  {D33}");
    for checks in [&[][..], &["--detector", &two_lines]] {
        let (_, err, code) = alsem(&[&given[..], checks].concat());
        assert_eq!(code, 3, "{err}");
        let commands: Vec<&str> = (err.lines())
            .map(str::trim)
            .filter(|l| l.starts_with("alsem "))
            .collect();
        assert_eq!(commands.len(), 2, "{err}");
        let run = |command: &str| {
            let script = format!("alsem() {{ \"$ALSEM\" \"$@\"; }}\n{command}");
            (crate::clean_env::command("sh").args(["-c", &script]))
                .env("ALSEM", env!("CARGO_BIN_EXE_alsem"))
                .output()
                .expect("run sh")
                .status
                .code()
        };
        // Without the file every finding is new.
        assert_eq!(run(commands[1]), Some(1), "{err}");
        assert_eq!(run(commands[0]), Some(0), "{err}");
        assert_eq!(run(commands[1]), Some(0), "{err}");
        std::fs::remove_file(&file).unwrap();
    }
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
            "--min-severity",
            "high",
            "high: no detector in this run reports high",
        ),
        // d2 runs, and never reports `critical`.
        (
            both.as_str(),
            "--min-severity",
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
