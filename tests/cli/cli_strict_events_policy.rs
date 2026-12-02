//! `--strict` on `events fanout`, `events chains` and `policy check` (#160 Task 26
//! review, minor 7), and their refused workspace (ENG-268).
//!
//! Until ENG-268 the error workspace (`cli_diff_strict`'s: a clean app plus a
//! second `table 50100` in `sub/`) built a model with a duplicate-object error
//! diagnostic, which `--strict` stopped on. alc refuses that workspace
//! (AL0264), and so does every command now, with or without `--strict`. No
//! workspace can carry an error-severity workspace diagnostic beside a model
//! any more, so the strict test itself is pinned over a hand-written list
//! (`run::tests::strict_stops_on_an_error_line_only`); here: the refused
//! workspace exits 1 with the refusal alone, and a clean one exits 0 under
//! `--strict`.

use std::sync::Arc;

use al_sem::engine::gate::events::{
    EventsChainsOptions, EventsFanoutOptions, EventsRunResult, run_events_chains, run_events_fanout,
};
use al_sem::engine::gate::policy::pipeline::{
    PolicyCheckOptions, PolicyCheckOutcome, policy_request, run_policy_check,
};
use al_sem::engine::l5::event_flow::Scope;
use al_sem::program::inputs::{RequestInputs, WorkspaceInputs};

use crate::cli_diff_strict::{REFUSAL, clean_ws, refused_ws};

fn fanout(inputs: &Arc<WorkspaceInputs>, strict: bool) -> EventsRunResult {
    run_events_fanout(&EventsFanoutOptions {
        inputs,
        format: "json",
        scope: Scope::Primary,
        coverage_policy: "warn",
        driver_version: "strict-v1",
        deterministic: true,
        strict,
        single_app: false,
    })
}

fn chains(inputs: &Arc<WorkspaceInputs>, strict: bool) -> EventsRunResult {
    run_events_chains(&EventsChainsOptions {
        inputs,
        format: "json",
        scope: Scope::Primary,
        coverage_policy: "warn",
        max_depth: None,
        max_nodes: None,
        driver_version: "strict-v1",
        deterministic: true,
        strict,
        single_app: false,
    })
}

fn policy(ws: &std::path::Path, strict: bool) -> PolicyCheckOutcome {
    let inputs = WorkspaceInputs::read(ws, &Default::default());
    let request = RequestInputs::read(ws, policy_request(None, false), None);
    run_policy_check(&PolicyCheckOptions {
        inputs: &inputs,
        request: &request,
        format: "json",
        out: None,
        deterministic: true,
        strict,
        driver_version: "strict-v1",
        single_app: false,
    })
}

/// One `events` subcommand runner: workspace inputs and `--strict` in.
type EventsRun = fn(&Arc<WorkspaceInputs>, bool) -> EventsRunResult;

const EVENTS: [(&str, EventsRun); 2] = [("fanout", fanout), ("chains", chains)];

#[test]
fn events_refuse_a_duplicate_object_with_or_without_strict() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = refused_ws(tmp.path(), "ws");
    let inputs = WorkspaceInputs::read(&ws, &Default::default());
    for (cmd, run) in EVENTS {
        for strict in [false, true] {
            let r = run(&inputs, strict);
            assert_eq!(r.exit_code, 1, "{cmd} strict={strict}");
            assert!(r.text.is_empty(), "{cmd} strict={strict}: {:?}", r.text);
            assert!(
                matches!(r.stderr_lines.as_slice(), [l] if l.contains(REFUSAL)),
                "{cmd} strict={strict}: {:?}",
                r.stderr_lines
            );
        }
    }
}

#[test]
fn events_strict_passes_a_clean_workspace() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = clean_ws(tmp.path(), "ws");
    let inputs = WorkspaceInputs::read(&ws, &Default::default());
    for (cmd, run) in EVENTS {
        let r = run(&inputs, true);
        assert_eq!(r.exit_code, 0, "{cmd}: {:?}", r.stderr_lines);
        assert!(!r.text.is_empty(), "{cmd}: the report is printed");
    }
}

#[test]
fn policy_check_refuses_a_duplicate_object_with_or_without_strict() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = refused_ws(tmp.path(), "ws");
    for strict in [false, true] {
        let r = policy(&ws, strict);
        assert_eq!(r.exit_code, 1, "strict={strict}");
        assert_eq!(r.text, None, "strict={strict}");
        assert!(
            matches!(r.stderr_lines.as_slice(), [l] if l.contains(REFUSAL)),
            "strict={strict}: {:?}",
            r.stderr_lines
        );
    }
}

#[test]
fn policy_check_strict_passes_a_clean_workspace() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = clean_ws(tmp.path(), "ws");
    let r = policy(&ws, true);
    assert_eq!(r.exit_code, 0, "{:?}", r.stderr_lines);
    assert!(r.text.is_some(), "the report is printed");
}
