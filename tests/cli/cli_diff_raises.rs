//! ENG-253: the raise view on `alsem diff` (`--entry`, `--entry-kind`,
//! `--raises`): which events an entry point can raise, old against new.
//!
//! Every case is a fixture pair under `tests/fixtures/raise-diff/<case>/{old,new}`
//! run through the real `run_diff` (the batch driver, both models built), with
//! human and JSON goldens under `tests/cli-b-goldens/diff-raises/` and the exit
//! code under `--fail-on medium` asserted. Each state has a fixture golden, so
//! the call site is pinned, not only the classifier (`raises.rs`'s unit tests).
//! Regenerate with `REGEN_TEMP_GOLDENS=1 cargo test --test cli cli_diff_raises::`.
//!
//! Discrimination proofs (break with Edit, run `cargo test --test cli
//! cli_diff_raises::<test>`, revert), one per correctness guard:
//! 1. three-state: in `raises::row_state` map `CapabilityLostUnderCoverage` to
//!    `Dropped` -> `holes_each_kind_reads_became_unknown` fails (all seven).
//! 2. old-side coverage on gains: drop `row_state`'s `old_coverage ==
//!    "complete"` guard -> `unknown_old_side_reads_became_known` fails.
//! 3. entry filter (`--entry Send`): in `Cx::entries` also push every subject
//!    of `result.findings` -> `moved_lists_only_the_entry` fails.
//! 4. publish filter: make `raises::is_raise` return true ->
//!    `dropped_names_the_event_and_skips_the_table_write` fails.
//! 5. entry presence: make `status_of` in `Cx::entries` always `Present` ->
//!    `moved_entry_unpaired_and_paired` (unpaired half) and
//!    `renamed_action_by_kind_and_by_pair` fail.
//! 6. union of roots: in `Cx::entries` iterate `[1usize]` only ->
//!    `root_kinds_keep_an_old_only_root` fails (GoesInternal vanishes).
//! 7. old-id normalization of roots: in `Cx::entries` use `id.to_string()`
//!    for side 0 -> `root_kinds_keep_an_old_only_root` fails (SendSig twice).
//! 8. severity: give `RowState::BecameUnknown` `Severity::Medium` ->
//!    `holes_each_kind_reads_became_unknown`'s exit code fails.
//! 9. one-side miss: in `Cx::entries` drop the `missing` branch (read it as an
//!    id) -> `selector_miss_is_never_added_or_removed` fails.
//! 10. `old=new` pairing: in `cli::finish_raises` skip `merge_pairs` ->
//!     `moved_entry_unpaired_and_paired` (paired half) fails.
//!
//! Added for Fable r1 (each run red, reverted, green):
//! 11. mixed mode reads the file side (P2-1): in `cli::finish_raises` put back
//!     `spec.paired || files[1 - s]` -> `mixed_mode_reads_the_file_side` fails.
//! 12. a carried member form absent on the file side (P2-1): in `Cx::entries`
//!     skip the `carried` branch -> `mixed_mode_reads_the_file_side` fails
//!     (the member entry reads added).
//! 13. one incomplete side (P2-2): set `unchanged_unknown` only when both sides
//!     are incomplete -> `unknown_old_side_reads_became_known` fails.
//! 14. the dependency filter (P2-4): keep every row in `Cx::entry`'s retain ->
//!     the lib test `dependency_events_are_counted_unless_all_events` fails.
//! 15. the bin's wiring (P2-3): pass `raise: None` in `plan_diff` ->
//!     `binary_runs_the_raise_view` fails.

use std::path::PathBuf;

use al_sem::engine::gate::diff::cli::{DiffCliOptions, DiffRunOutcome, run_diff};
use al_sem::engine::gate::diff::raises::RaiseArgs;
use al_sem::engine::gate::diff::{CoveragePolicy, Severity};
use serde_json::Value;

use crate::regen;

const VERSION: &str = "raise-v1";

fn fixture(case: &str, side: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/raise-diff")
        .join(case)
        .join(side)
        .to_string_lossy()
        .to_string()
}

fn goldens_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/cli-b-goldens/diff-raises")
}

fn check_or_regen(name: &str, actual: &str) {
    let path = goldens_dir().join(name);
    if regen::regen_mode() {
        std::fs::create_dir_all(goldens_dir()).expect("mkdir diff-raises goldens");
        regen::write_golden(&path, actual)
            .unwrap_or_else(|e| panic!("regen write {}: {e}", path.display()));
        return;
    }
    let golden = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read golden {}: {e}", path.display()));
    assert_eq!(golden, actual, "golden {name} differs");
}

fn entries(list: &[&str]) -> RaiseArgs {
    RaiseArgs {
        entries: list.iter().map(|s| s.to_string()).collect(),
        ..RaiseArgs::default()
    }
}

fn kinds(list: &[&str]) -> RaiseArgs {
    RaiseArgs {
        entry_kinds: list.iter().map(|s| s.to_string()).collect(),
        ..RaiseArgs::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn run_with(
    old: &str,
    new: &str,
    raise: &RaiseArgs,
    format: &str,
    policy: CoveragePolicy,
    renames: Option<&str>,
    fail_on: Option<Severity>,
) -> DiffRunOutcome {
    run_diff(&DiffCliOptions {
        old_arg: old,
        new_arg: new,
        format,
        out: None,
        coverage_policy: policy,
        renames_path: renames,
        fail_on,
        strict: false,
        deterministic: true,
        driver_version: VERSION,
        raise: Some(raise),
    })
}

fn run(old: &str, new: &str, raise: &RaiseArgs, format: &str) -> DiffRunOutcome {
    run_with(
        old,
        new,
        raise,
        format,
        CoveragePolicy::Loose,
        None,
        Some(Severity::Medium),
    )
}

/// Run the view in both formats, check both goldens (`<name>.human.txt`,
/// `<name>.json`), and return the JSON payload and the exit code under
/// `--fail-on medium` (the same in both formats).
fn view(name: &str, old: &str, new: &str, raise: &RaiseArgs) -> (Value, u8) {
    let human = run(old, new, raise, "human");
    let json = run(old, new, raise, "json");
    for o in [&human, &json] {
        assert!(o.error_message.is_none(), "{name}: {:?}", o.error_message);
    }
    assert_eq!(
        human.exit_code, json.exit_code,
        "{name}: one exit per format"
    );
    let human_text = human.output.expect("human output");
    let json_text = json.output.expect("json output");
    check_or_regen(&format!("{name}.human.txt"), &human_text);
    check_or_regen(&format!("{name}.json"), &json_text);
    let doc: Value = serde_json::from_str(&json_text).expect("view JSON");
    assert_eq!(doc["kind"], "diff-raises");
    (doc["payload"].clone(), json.exit_code)
}

/// The entries whose display contains `needle`.
fn entries_named<'a>(payload: &'a Value, needle: &str) -> Vec<&'a Value> {
    payload["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter(|e| {
            e["entry"]["display"]
                .as_str()
                .is_some_and(|d| d.contains(needle))
        })
        .collect()
}

/// An entry's rows as (state, eventName).
fn rows(entry: &Value) -> Vec<(String, String)> {
    entry["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|r| {
            (
                r["state"].as_str().unwrap_or("").to_string(),
                r["eventName"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn pair(s: &str, e: &str) -> (String, String) {
    (s.to_string(), e.to_string())
}

/// Cases 1 and 10: `Send` drops `OnBeforeSend` (publisher still declared) and
/// `OnLegacySend` (publisher removed), each with its finding id; the table
/// write `Send` gains is not a row; `Print` raises the same event; the page
/// action that calls `Send` drops both too. `--fail-on medium` fails.
#[test]
fn dropped_names_the_event_and_skips_the_table_write() {
    let raise = entries(&[
        "Send",
        "Print",
        r#"Page "RD Doc Card".action(SendDoc)::OnAction"#,
    ]);
    let (p, exit) = view(
        "dropped",
        &fixture("dropped", "old"),
        &fixture("dropped", "new"),
        &raise,
    );
    assert_eq!(exit, 1, "a dropped event fails --fail-on medium");
    let send = entries_named(&p, "::Send");
    assert_eq!(send.len(), 1, "one Send entry: {send:?}");
    assert_eq!(
        rows(send[0]),
        vec![
            pair("dropped", "OnBeforeSend"),
            pair("dropped", "OnLegacySend")
        ]
    );
    for r in send[0]["rows"].as_array().expect("rows") {
        assert!(
            r["findingId"].is_string(),
            "a dropped row carries its finding: {r}"
        );
        assert!(
            r["eventId"].as_str().is_some_and(|e| e.contains("/event/")),
            "only raises are rows: {r}"
        );
    }
    let legacy = &send[0]["rows"][1];
    assert_eq!(legacy["publisherRemoved"], true, "{legacy}");
    let print = entries_named(&p, "Print");
    assert_eq!(rows(print[0]), Vec::<(String, String)>::new());
    assert_eq!(print[0]["unchanged"], 1);
    let action = entries_named(&p, "SendDoc");
    assert_eq!(
        action.len(),
        1,
        "the member selector resolves on both sides"
    );
    assert_eq!(rows(action[0]).len(), 2, "{:?}", rows(action[0]));
}

/// Case 2: the raise of `OnX` moved between two helpers that `Send` calls on
/// both sides. Under `--entry Send` only `Send` is listed, raising the same
/// event; the helpers' own drop and gain are not rows.
#[test]
fn moved_lists_only_the_entry() {
    let (p, exit) = view(
        "moved",
        &fixture("moved", "old"),
        &fixture("moved", "new"),
        &entries(&["Send"]),
    );
    assert_eq!(exit, 0);
    let all = p["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "only the entry asked for: {all:?}");
    assert_eq!(rows(&all[0]), Vec::<(String, String)>::new());
    assert_eq!(all[0]["unchanged"], 1);
}

/// Case 3: each new `SendX` lost its raise and has one hole of a different
/// kind, so each reads `became-unknown` (info), never `dropped`, with its hole
/// named on the new side; `--fail-on medium` passes. SendB's builtin
/// `Message` is not named as a hole.
#[test]
fn holes_each_kind_reads_became_unknown() {
    const HOLED: [&str; 7] = [
        "SendB", "SendF", "SendD", "SendE", "SendC", "SendG", "SendH",
    ];
    let (p, exit) = view(
        "holes",
        &fixture("holes", "old"),
        &fixture("holes", "new"),
        &entries(&HOLED),
    );
    let mut failures = Vec::new();
    for n in HOLED {
        let e = entries_named(&p, &format!("::{n}"));
        let Some(e) = e.first() else {
            failures.push(format!("{n}: no entry"));
            continue;
        };
        // The new side is incomplete, so the entry also carries the note.
        let want = vec![
            pair("became-unknown", "OnBeforeSend"),
            pair("unchanged-unknown", ""),
        ];
        if rows(e) != want {
            failures.push(format!("{n}: rows {:?}", rows(e)));
        }
        let holes = &e["coverage"]["new"]["holes"];
        if holes.as_array().is_none_or(Vec::is_empty) {
            failures.push(format!("{n}: no hole named: {}", e["coverage"]));
        }
    }
    let send_b = entries_named(&p, "::SendB");
    let holes_b = send_b[0]["coverage"]["new"]["holes"].to_string();
    // A builtin call is no hole.
    if !holes_b.contains("NoSuchProc") || holes_b.contains("Message") {
        failures.push(format!("SendB holes: {holes_b}"));
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    assert_eq!(exit, 0, "an unknown never fails --fail-on medium");
}

/// Cases 4 and 5: `SendK` was unknown and now raises `OnY` with no hole
/// (became-known, not gained); `SendU` has a hole on both sides and the same
/// raise (unchanged-unknown). Neither fails `--fail-on medium`.
///
/// Fable r1 P2-2: `SendN` raises the same event and gains a hole, `SendR` the
/// same and loses one. Coverage incomplete on EITHER side is unchanged-unknown
/// (naming the side), and such an entry never prints "no change". Break: in
/// `Cx::entry` set the note only when both sides are incomplete -> SendN and
/// SendR read "no change" and this fails.
#[test]
fn unknown_old_side_reads_became_known() {
    let old = fixture("unknown", "old");
    let new = fixture("unknown", "new");
    let (p, exit) = view(
        "unknown",
        &old,
        &new,
        &entries(&["SendK", "SendU", "SendN", "SendR"]),
    );
    let k = entries_named(&p, "::SendK");
    assert_eq!(
        rows(k[0]),
        vec![pair("became-known", "OnY"), pair("unchanged-unknown", "")]
    );
    assert_eq!(k[0]["rows"][1]["sides"], "old");
    for (name, sides) in [("::SendU", "both"), ("::SendN", "new"), ("::SendR", "old")] {
        let e = entries_named(&p, name);
        assert_eq!(rows(e[0]), vec![pair("unchanged-unknown", "")], "{name}");
        assert_eq!(e[0]["rows"][0]["sides"], sides, "{name}");
        assert_eq!(e[0]["unchanged"], 1, "{name}");
    }
    assert_eq!(exit, 0);
    let human = run(&old, &new, &entries(&["SendN", "SendR"]), "human")
        .output
        .expect("human output");
    assert!(!human.contains("no change"), "{human}");
}

/// Case 6a: a new parameter pairs the entry point automatically (#156).
#[test]
fn signature_change_pairs_automatically() {
    let (p, exit) = view(
        "pairing.signature",
        &fixture("pairing", "old"),
        &fixture("pairing", "new"),
        &entries(&["SendSig"]),
    );
    let all = p["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["status"], "present");
    assert_eq!(all[0]["unchanged"], 1);
    assert_eq!(exit, 0);
}

/// Case 6b: `Send` moved to another codeunit. A bare `--entry Send` names a
/// different routine on each side: `entry-removed` + `entry-added`, its
/// events listed as raised before / now, never dropped; `--fail-on medium`
/// fails. Paired with `--entry 'old=new'`, the two compare as one.
#[test]
fn moved_entry_unpaired_and_paired() {
    let (old, new) = (fixture("pairing", "old"), fixture("pairing", "new"));
    let (p, exit) = view("pairing.moved", &old, &new, &entries(&["Send"]));
    let statuses: Vec<&str> = p["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["status"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(statuses, vec!["removed", "added"]);
    let states: Vec<String> = p["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .flat_map(|e| rows(e).into_iter().map(|(s, _)| s))
        .collect();
    assert_eq!(states, vec!["raised-before", "raised-now"]);
    assert_eq!(exit, 1, "an unpaired removal fails --fail-on medium");

    let paired = entries(&[r#"Codeunit "RD Old Home"::Send=Codeunit "RD New Home"::Send"#]);
    let (p, exit) = view("pairing.moved-paired", &old, &new, &paired);
    let all = p["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["status"], "present");
    assert_eq!(all[0]["unchanged"], 1);
    assert_eq!(exit, 0);
}

/// Case 6c: the page action renamed `SetToHandled` -> `SetHandled`. By kind
/// it is a removed and an added entry; paired, one entry with no change.
#[test]
fn renamed_action_by_kind_and_by_pair() {
    let (old, new) = (fixture("pairing", "old"), fixture("pairing", "new"));
    let (p, exit) = view("pairing.action-kind", &old, &new, &kinds(&["page-action"]));
    let statuses: Vec<&str> = p["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["status"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(statuses.len(), 2, "{statuses:?}");
    assert!(statuses.contains(&"removed") && statuses.contains(&"added"));
    assert_eq!(exit, 1);

    let paired = entries(&[concat!(
        r#"Page "RD Doc Card".action(SetToHandled)::OnAction"#,
        "=",
        r#"Page "RD Doc Card".action(SetHandled)::OnAction"#
    )]);
    let (p, exit) = view("pairing.action-paired", &old, &new, &paired);
    let all = p["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["status"], "present");
    assert_eq!(exit, 0);
}

/// Case 7: the root set is the union of both sides, old ids normalized. A
/// public procedure made internal (a root on the old side only) keeps its
/// rows, and the signature-paired `SendSig` is one entry, not removed+added.
#[test]
fn root_kinds_keep_an_old_only_root() {
    let (p, _) = view(
        "pairing.public",
        &fixture("pairing", "old"),
        &fixture("pairing", "new"),
        &kinds(&["public-procedure"]),
    );
    let internal = entries_named(&p, "GoesInternal");
    assert_eq!(internal.len(), 1, "an old-only root keeps its entry");
    assert!(
        rows(internal[0]).iter().any(|(_, e)| e == "OnInternal"),
        "{:?}",
        rows(internal[0])
    );
    let sig = entries_named(&p, "SendSig");
    assert_eq!(sig.len(), 1, "a paired root is one entry: {sig:?}");
    assert_eq!(sig[0]["status"], "present");
}

/// Case 8: a selector that names a routine on the old side only is
/// `entry-missing-new` with the new side's near names, never "removed";
/// `--fail-on medium` fails.
#[test]
fn selector_miss_is_never_added_or_removed() {
    let (p, exit) = view(
        "pairing.miss",
        &fixture("pairing", "old"),
        &fixture("pairing", "new"),
        &entries(&[r#"Codeunit "RD Old Home"::Send"#]),
    );
    let all = p["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["status"], "missing-new");
    assert!(
        all[0]["selectorHints"]["nearest"]
            .as_array()
            .is_some_and(|n| !n.is_empty()),
        "{}",
        all[0]
    );
    assert_eq!(exit, 1);
}

/// A selector that names no routine on either side is a typo: exit 2, before
/// any output.
#[test]
fn selector_on_neither_side_is_an_error() {
    let o = run(
        &fixture("pairing", "old"),
        &fixture("pairing", "new"),
        &entries(&["NoSuchEntry"]),
        "human",
    );
    assert_eq!(o.exit_code, 2);
    assert!(o.output.is_none());
    let msg = o.error_message.expect("an error");
    assert!(msg.contains("either side"), "{msg}");
}

/// Compose a workspace's single-app snapshot and write it as a JSON file.
fn snapshot_file(ws: &str, dir: &std::path::Path, name: &str) -> String {
    use al_sem::engine::l5::snapshot_full::{
        FullSnapshotOptions, SnapshotUniverse, compose_full_snapshot, to_sorted_json,
    };
    use al_sem::program::model::program_calls::assemble_and_resolve_workspace_program;
    let inputs = al_sem::program::inputs::WorkspaceInputs::read(
        std::path::Path::new(ws),
        &al_sem::program::inputs::WorkspaceNeeds {
            fingerprint_rows: true,
            ..Default::default()
        },
    );
    let resolved = assemble_and_resolve_workspace_program(
        &inputs,
        false,
        al_sem::program::model::workspace::AssemblyNeeds::BASE,
    )
    .expect("resolve");
    let snap = compose_full_snapshot(
        &resolved,
        &FullSnapshotOptions {
            inputs: &inputs,
            driver_version: VERSION,
            deterministic: true,
            roots_config_ignored: false,
            universe: SnapshotUniverse::SingleApp,
        },
    );
    let path = dir.join(name);
    std::fs::write(&path, to_sorted_json(&snap)).expect("write snapshot");
    path.to_string_lossy().to_string()
}

/// Case 9: the old side a snapshot file, the new side a workspace. The member
/// selector is resolved once, on the workspace side, and its id carried to the
/// file. Then two files with a plain selector (the identity cascade on both).
#[test]
fn mixed_and_file_sides() {
    let dir = tempfile::tempdir().expect("tempdir");
    let old_file = snapshot_file(&fixture("dropped", "old"), dir.path(), "old.json");
    let new_file = snapshot_file(&fixture("dropped", "new"), dir.path(), "new.json");
    let member = entries(&[r#"Page "RD Doc Card".action(SendDoc)::OnAction"#]);
    let (p, exit) = view(
        "dropped.mixed",
        &old_file,
        &fixture("dropped", "new"),
        &member,
    );
    let all = p["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["status"], "present");
    assert_eq!(rows(&all[0]).len(), 2);
    assert_eq!(exit, 1);

    let (p, exit) = view("dropped.files", &old_file, &new_file, &entries(&["Send"]));
    let all = p["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(
        rows(&all[0]),
        vec![
            pair("dropped", "OnBeforeSend"),
            pair("dropped", "OnLegacySend")
        ]
    );
    assert_eq!(exit, 1);
}

/// ENG-348: a snapshot from before the query and XMLport kinds has no root row for such a trigger.
/// It is read, and against the same code nothing is new, neither in the raise view nor in the diff.
/// Break: in `Cx::entries` make `status_of` ask whether the side lists the routine as a root.
#[test]
fn a_snapshot_without_the_query_kinds_shows_no_change() {
    let ws = tempfile::tempdir().expect("tempdir");
    let write = |name: &str, text: &str| std::fs::write(ws.path().join(name), text).expect("write");
    write(
        "app.json",
        r#"{"id":"0a5e0000-0000-0000-0000-00000000b348","name":"OldKinds","publisher":"probe","version":"1.0.0.0","runtime":"13.0","idRanges":[{"from":50100,"to":50199}]}"#,
    );
    write(
        "T.al",
        "table 50100 \"O T\"\n{\n    fields { field(1; No; Code[20]) { } }\n}\n",
    );
    write(
        "Q.al",
        "query 50101 \"O Query\"\n{\n    QueryType = API;\n    elements { dataitem(T; \"O T\") { column(No; No) { } } }\n    \
         trigger OnBeforeOpen()\n    begin\n        OnOpenIt();\n    end;\n\n    [IntegrationEvent(false, false)]\n    \
         local procedure OnOpenIt()\n    begin\n    end;\n}\n",
    );
    let ws_arg = ws.path().to_string_lossy().to_string();
    let dir = tempfile::tempdir().expect("tempdir");
    let old = snapshot_file(&ws_arg, dir.path(), "old.json");
    let mut snap: Value =
        serde_json::from_str(&std::fs::read_to_string(&old).expect("read")).expect("JSON");
    let roots = snap["rootClassifications"].as_array_mut().expect("roots");
    let before = roots.len();
    roots.retain(|r| {
        !r["kinds"]
            .as_array()
            .is_some_and(|k| k.contains(&"query-trigger".into()))
    });
    assert_eq!(before - roots.len(), 1, "precondition: one query trigger");
    std::fs::write(&old, snap.to_string()).expect("write");

    let o = run(&old, &ws_arg, &kinds(&["query-trigger"]), "json");
    assert!(o.error_message.is_none(), "{:?}", o.error_message);
    let doc: Value = serde_json::from_str(&o.output.expect("output")).expect("JSON");
    let all = doc["payload"]["entries"].as_array().expect("entries");
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["status"], "present");
    assert!(rows(&all[0]).is_empty(), "{all:?}");
    assert_eq!(o.exit_code, 0);

    let plain = run_diff(&DiffCliOptions {
        old_arg: &old,
        new_arg: &ws_arg,
        format: "json",
        out: None,
        coverage_policy: CoveragePolicy::Loose,
        renames_path: None,
        fail_on: Some(Severity::Info),
        strict: false,
        deterministic: true,
        driver_version: VERSION,
        raise: None,
    });
    assert!(plain.error_message.is_none(), "{:?}", plain.error_message);
    assert_eq!(plain.exit_code, 0, "{:?}", plain.output);
}

/// Fable r1 P2-1: mixed mode (old side a snapshot file) reads a plain selector
/// on the file side too, so it gives what two workspaces give. A: `Send`
/// moved: removed + added, `--fail-on medium` fails. B: the old-only
/// `Old Home::Send`: missing-new with its events, not an error. C: a member
/// form is read on the workspace side only; its routine absent on the file
/// side is missing-old (medium), never added. Breaks: in `cli::finish_raises`
/// put back `spec.paired || files[1 - s]` (A reads added only, exit 0; B exits
/// 2); in `Cx::entries` drop the `carried` branch (C reads added, low).
#[test]
fn mixed_mode_reads_the_file_side() {
    let dir = tempfile::tempdir().expect("tempdir");
    let old_file = snapshot_file(&fixture("pairing", "old"), dir.path(), "old.json");
    let new = fixture("pairing", "new");
    let statuses = |p: &Value| -> Vec<String> {
        p["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .map(|e| e["status"].as_str().unwrap_or("").to_string())
            .collect()
    };

    let (p, exit) = view("pairing.mixed-moved", &old_file, &new, &entries(&["Send"]));
    assert_eq!(statuses(&p), vec!["removed", "added"]);
    assert_eq!(exit, 1);

    let gone = entries(&[r#"Codeunit "RD Old Home"::Send"#]);
    let (p, exit) = view("pairing.mixed-gone", &old_file, &new, &gone);
    assert_eq!(statuses(&p), vec!["missing-new"]);
    assert_eq!(
        rows(&p["entries"][0]),
        vec![pair("raised-before", "OnSend")]
    );
    assert_eq!(exit, 1);

    let member = entries(&[r#"Page "RD Doc Card".action(SetHandled)::OnAction"#]);
    let (p, exit) = view("pairing.mixed-member", &old_file, &new, &member);
    assert_eq!(statuses(&p), vec!["missing-old"]);
    assert_eq!(exit, 1);
}

/// Fable r1 P2-3: the flags through the real `alsem` binary (clap, `plan_diff`,
/// `job_kind`). Break: in `plan_diff` pass `raise: None` -> the plain diff
/// prints a `diff-report`, and this fails.
#[test]
fn binary_runs_the_raise_view() {
    let alsem = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_alsem"))
            .args(args)
            .output()
            .expect("spawn alsem")
    };
    let (old, new) = (fixture("dropped", "old"), fixture("dropped", "new"));
    let out = alsem(&[
        "diff",
        &old,
        &new,
        "--entry",
        "Send",
        "--format",
        "json",
        "--fail-on",
        "medium",
        "--deterministic",
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(doc["kind"], "diff-raises");
    let cross = alsem(&[
        "diff",
        &old,
        &new,
        "--entry",
        "Send",
        "--cross-app",
        "--format",
        "json",
    ]);
    assert_eq!(
        cross.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&cross.stderr)
    );
    let doc: Value = serde_json::from_slice(&cross.stdout).expect("JSON");
    assert_eq!(doc["payload"]["analysisUniverse"], "cross-app");
    let alone = alsem(&["diff", &old, &new, "--cross-app"]);
    assert_eq!(alone.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&alone.stderr).contains("goes with the raise view"));
}

/// `--cross-app`: both workspace sides built cross-app; the payload says so.
#[test]
fn cross_app_view() {
    let raise = RaiseArgs {
        cross_app: true,
        ..entries(&["Send"])
    };
    let (p, exit) = view(
        "dropped.cross-app",
        &fixture("dropped", "old"),
        &fixture("dropped", "new"),
        &raise,
    );
    assert_eq!(p["analysisUniverse"], "cross-app");
    assert_eq!(p["dependencyEventsCountedByFailOn"], false);
    let send = entries_named(&p, "::Send");
    assert_eq!(rows(send[0]).len(), 2, "{:?}", rows(send[0]));
    assert_eq!(exit, 1);
}

/// A fatal preflight (two different apps) prints its diagnostic and exits 1,
/// never "no change".
#[test]
fn fatal_preflight_exits_1() {
    let o = run(
        &fixture("dropped", "old"),
        &fixture("holes", "new"),
        &entries(&["Send"]),
        "human",
    );
    assert_eq!(o.exit_code, 1);
    let text = o.output.expect("the diagnostics");
    assert!(text.contains("fatal preflight"), "{text}");
    assert!(!text.contains("no change"), "{text}");
}

/// The plain diff can report `critical` (a public procedure is gone), so it takes the two levels
/// that the raise view refuses.
#[test]
fn the_plain_diff_takes_every_fail_on_level() {
    let dir = tempfile::tempdir().expect("tempdir");
    let side = |name: &str, gone: &str| {
        let ws = dir.path().join(name);
        std::fs::create_dir(&ws).expect("create a side");
        std::fs::write(
            ws.join("app.json"),
            r#"{"id":"11111111-0000-0000-0000-000000001164","name":"P","publisher":"p","version":"1.0.0.0"}"#,
        )
        .expect("write app.json");
        let code = format!("codeunit 50100 A {{ procedure Stays() begin end; {gone} }}");
        std::fs::write(ws.join("a.al"), code).expect("write a.al");
        ws.to_string_lossy().to_string()
    };
    let old = side("old", "procedure Gone() begin end;");
    let new = side("new", "");
    for level in [Severity::High, Severity::Critical] {
        let plain = RaiseArgs::default();
        let policy = CoveragePolicy::Loose;
        let o = run_with(&old, &new, &plain, "json", policy, None, Some(level));
        assert_eq!((o.error_message, o.exit_code), (None, 1), "{level:?}");
        let same = run_with(&old, &old, &plain, "json", policy, None, Some(level));
        assert_eq!((same.error_message, same.exit_code), (None, 0), "{level:?}");
    }
}

/// The refusals (exit 2, before any build): a `--fail-on` above `medium`, strict coverage, sarif, a member
/// form on two files, `--cross-app` with a file side or without the view, an
/// unknown root kind, an ambiguous selector, and an `old=new` pair that
/// `--renames` states otherwise.
#[test]
fn refusals() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (old, new) = (fixture("dropped", "old"), fixture("dropped", "new"));
    let old_file = snapshot_file(&old, dir.path(), "old.json");
    let new_file = snapshot_file(&new, dir.path(), "new.json");
    let send = entries(&["Send"]);
    let member = entries(&[r#"Page "RD Doc Card".action(SendDoc)::OnAction"#]);
    let cross = RaiseArgs {
        cross_app: true,
        ..entries(&["Send"])
    };
    let cross_alone = RaiseArgs {
        cross_app: true,
        ..RaiseArgs::default()
    };
    let refuse = |o: DiffRunOutcome, want: &str| {
        assert_eq!(o.exit_code, 2, "{want}: {:?}", o.error_message);
        let msg = o.error_message.expect("a refusal");
        assert!(msg.contains(want), "want {want:?} in {msg}");
    };
    let loose = CoveragePolicy::Loose;
    refuse(
        run_with(
            &old,
            &new,
            &send,
            "human",
            CoveragePolicy::Strict,
            None,
            None,
        ),
        "strict drops it",
    );
    // ENG-1164: levels the view never reports, for each flag that asks for it.
    let all = RaiseArgs {
        raises: true,
        ..RaiseArgs::default()
    };
    for (level, name) in [(Severity::High, "high"), (Severity::Critical, "critical")] {
        for raise in [&send, &kinds(&["trigger-page"]), &all] {
            refuse(
                run_with(&old, &new, raise, "human", loose, None, Some(level)),
                &format!("--fail-on {name} would always pass; use --fail-on medium"),
            );
        }
    }
    refuse(run(&old, &new, &send, "sarif"), "no sarif form");
    refuse(run(&old_file, &new_file, &member, "human"), "member form");
    refuse(run(&old_file, &new, &cross, "human"), "two workspace sides");
    refuse(
        run(&old, &new, &cross_alone, "human"),
        "goes with the raise view",
    );
    refuse(
        run(&old, &new, &kinds(&["no-such-kind"]), "human"),
        "unknown --entry-kind",
    );
    refuse(
        run(
            &fixture("moved", "old"),
            &fixture("moved", "new"),
            &entries(&["Go"]),
            "human",
        ),
        "matches 2 routines",
    );
    // A --renames entry that puts another old id on the new `Send`.
    let new_send = {
        let text = std::fs::read_to_string(&new_file).expect("read new snapshot");
        let doc: Value = serde_json::from_str(&text).expect("snapshot JSON");
        let ids = doc["identities"]["stableIds"].as_array().expect("ids");
        let names = doc["identities"]["displayNames"].as_array().expect("names");
        ids.iter()
            .zip(names)
            .find(|(id, n)| {
                *n == "Send" && id.as_str().is_some_and(|i| i.contains(":Codeunit:50202#"))
            })
            .map(|(id, _)| id.as_str().expect("id").to_string())
            .expect("the new Send")
    };
    let renames = dir.path().join("renames.json");
    std::fs::write(
        &renames,
        serde_json::json!({ "some-other-old-id": new_send }).to_string(),
    )
    .expect("write renames");
    let renames = renames.to_string_lossy().to_string();
    let paired = entries(&[r#"Codeunit "RD Send"::Send=Codeunit "RD Send"::Send"#]);
    refuse(
        run_with(&old, &new, &paired, "human", loose, Some(&renames), None),
        "--renames pairs",
    );
}
