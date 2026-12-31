//! Output invariants on the CDO baseline (MCP output plan
//! `docs/superpowers/plans/2026-11-04-mcp-output-fixes.md`, item T): the checks of
//! `output_invariants` on three real routines, the first CDO-gated member of the `cli`
//! umbrella. Skipped unless `CDO_WS` names the workspace (`crate::cdo`); run by
//! `scripts/cdo-gate`, never by the debug suites.
//!
//! The routine set ([`ROUTINES`], owner decision 4): the routine of the review, a hub
//! (the stage-5 and W measurements' routine) and a small, plain routine with complete
//! coverage (chosen in wave 0).
//!
//! Every answer comes from ONE `alsem mcp` server (one resident build of the workspace), so the
//! checks also read what an agent reads: the envelope, and the stdout byte for byte
//! (inline or the spilled file). The answers are collected once per test process.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::mcp_server::{Server, cli_bytes, envelope};
use crate::output_invariants::{Anchor, check_anchors, dump_dependency_source, human_anchors};

/// `(label, explain/prove/digest selector, query selector, touches table, writes table)`.
pub(crate) const ROUTINES: &[(&str, &str, &str, &str, &str)] = &[
    (
        "IssueReminder",
        "CDO Issue Document::IssueReminder",
        "CDO Issue Document.IssueReminder",
        "CDO File",
        "Issued Reminder Header",
    ),
    (
        "RunReportID",
        "CDO E-Mail Handler::RunReportID",
        "CDO E-Mail Handler.RunReportID",
        "CDO File",
        "CDO E-Mail Log",
    ),
    (
        "UpdateLastUpload",
        "CDO Telemetry::UpdateLastUpload",
        "CDO Telemetry.UpdateLastUpload",
        "CDO Setup",
        "CDO Setup",
    ),
];

/// One tool call's answer: the serialized `tools/call` result (as the client
/// receives it), its envelope and the CLI stdout it carries.
pub(crate) struct Answer {
    pub result_text: String,
    pub envelope: Value,
    pub stdout: String,
}

pub(crate) struct CdoAnswers {
    pub ws: PathBuf,
    /// The dependency source dump (`crate::process_scratch`): lives for the whole process.
    pub dump: PathBuf,
    /// `"<routine> <call>"` -> answer, in call order.
    pub answers: BTreeMap<String, Answer>,
}

/// The calls made for each routine: `(call label, tool, arguments)`.
fn calls(
    sel: &str,
    qsel: &str,
    table: &str,
    wtable: &str,
) -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("explain human", "alsem_explain", json!({"routines": [sel]})),
        (
            "explain json",
            "alsem_explain",
            json!({"routines": [sel], "format": "json"}),
        ),
        (
            "prove may-commit human",
            "alsem_prove",
            json!({"routine": sel, "question": "may-commit", "format": "human", "deterministic": true}),
        ),
        (
            "prove may-commit json",
            "alsem_prove",
            json!({"routine": sel, "question": "may-commit", "format": "json", "deterministic": true}),
        ),
        (
            "prove writes-table json",
            "alsem_prove",
            json!({"routine": sel, "question": format!("writes-table:{wtable}"), "format": "json", "deterministic": true}),
        ),
        // Item T: the CDO rendering goldens read the human writes-table answer.
        (
            "prove writes-table human",
            "alsem_prove",
            json!({"routine": sel, "question": format!("writes-table:{wtable}"), "format": "human", "deterministic": true}),
        ),
        (
            "digest json",
            "alsem_digest",
            json!({"routines": [sel], "deterministic": true}),
        ),
        (
            "digest human",
            "alsem_digest",
            json!({"routines": [sel], "format": "human", "deterministic": true}),
        ),
        (
            "query effects human",
            "alsem_query_effects",
            json!({"routine": qsel, "deterministic": true}),
        ),
        (
            "query effects json",
            "alsem_query_effects",
            json!({"routine": qsel, "format": "json", "deterministic": true}),
        ),
        (
            "query touches human",
            "alsem_query_touches",
            json!({"table": table, "from": qsel, "deterministic": true}),
        ),
        // Wave 3a: the write-agreement case (design §1 item 9, §12).
        (
            "prove writes-table log-attachment json",
            "alsem_prove",
            json!({"routine": sel, "question": format!("writes-table:{LOG_ATTACHMENT}"), "format": "json", "deterministic": true}),
        ),
        // Final CDO review, item 1: an `unknown` with hundreds of blockers.
        (
            "prove writes-table data-exch human",
            "alsem_prove",
            json!({"routine": sel, "question": format!("writes-table:{DATA_EXCH}"), "format": "human", "deterministic": true}),
        ),
        // Final CDO review, item 3: every entry point's line and sites.
        (
            "explain detail",
            "alsem_explain",
            json!({"routines": [sel], "detail": true}),
        ),
    ]
}

const DATA_EXCH: &str = "Data Exch.";

/// The table the `write-agreement` cases ask about.
const LOG_ATTACHMENT: &str = "CDO Log Attachment";

/// MCP output wave 3a, the cross-tool agreement's query leg on CDO (design
/// §7 as decided in §12): for each routine, every table the cone's physical
/// class names (explain's own rows and its rows beyond an entry point) is in
/// query effects' writes (its per-operation rows or the cone's entry
/// points); query's writes beyond entry points are explain's, table for
/// table; and today no table query's per-operation rows write may persist
/// is outside the cone. A future extra must name its substrate difference
/// here. The leg is per table; per operation kind query may list more: its
/// per-operation rows have no literal pass, the cone drops what a literal
/// argument rules out.
///
/// The private case file `write-agreement` pins the stated differences by exact
/// operation id, one `<kind> <value>` row each: `modify` (query's `Modify` rows on
/// [`LOG_ATTACHMENT`], none of them in explain), `row` (the kinds explain and prove
/// do name on it), `answer` (prove's), and `conditional` (ENG-762: operations on a
/// table the cone names for the root only as a conditional row).
#[test]
fn cdo_query_effects_writes_agree_with_the_cone() {
    let Some(a) = cdo_answers() else {
        return;
    };
    let Some(cases) = crate::cdo_goldens::cases(&a.ws, "write-agreement") else {
        return;
    };
    let case = |kind: &str| -> Vec<&str> {
        let values: Vec<&str> = cases
            .iter()
            .filter(|r| r[0].expose() == kind)
            .map(|r| r[1].expose())
            .collect();
        assert!(!values.is_empty(), "write-agreement: no `{kind}` row");
        values
    };
    let conditional_ops = case("conditional");
    let doc = |label: &str, call: &str| -> Value {
        crate::as_v3(
            serde_json::from_str(&a.answers[&format!("{label} {call}")].stdout).expect("JSON"),
        )
    };
    let mut stated_ops: Vec<String> = Vec::new();
    for (label, ..) in ROUTINES {
        let explain = doc(label, "explain json");
        let query = doc(label, "query effects json");
        // TLS-49: the token states the scope line's fact: one for a routine that
        // enters no dependency code (its reads/locks lines say "the whole cone").
        let want = if *label == "UpdateLastUpload" {
            "whole-cone"
        } else {
            "operations-one-routine-deep; writes-beyond-entry-points-full-cone"
        };
        assert_eq!(
            query["payload"]["summary"]["scope"], want,
            "{label}: the cone was read"
        );
        let (e_own, e_beyond) =
            crate::output_invariants::explain_physical_tables(&explain["cards"][0]);
        let (q_own, q_beyond) = crate::output_invariants::query_write_tables(&query);
        assert!(
            q_beyond == e_beyond,
            "{label}: query's beyond is not explain's"
        );
        let missing: Vec<&String> = e_own
            .iter()
            .chain(&e_beyond)
            .filter(|t| !q_own.contains(*t) && !q_beyond.contains(*t))
            .collect();
        assert!(
            missing.is_empty(),
            "{label}: cone tables query does not name: {missing:?}"
        );
        // ENG-762: the stated difference, by operation id: its table is one the code writes
        // elsewhere, or one explain names as a conditional row.
        let mut stated: std::collections::BTreeSet<String> = Default::default();
        for e in query["payload"]["effects"].as_array().unwrap() {
            if let Some(op) = e["operationId"].as_str()
                && conditional_ops.contains(&op)
            {
                stated_ops.push(op.to_string());
                stated.extend(e["tableId"].as_str().map(String::from));
            }
        }
        let conditional: std::collections::BTreeSet<&str> =
            explain["cards"][0]["effects"]["conditional"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|r| {
                    let listed = r["resources"].as_array().into_iter().flatten();
                    listed
                        .filter_map(|t| t["id"].as_str())
                        .chain(r["resourceId"].as_str())
                        .collect::<Vec<_>>()
                })
                .collect();
        for t in stated
            .iter()
            .filter(|t| !e_own.contains(*t) && !e_beyond.contains(*t))
        {
            assert!(
                conditional.contains(t.as_str()),
                "{label}: {t} is a conditional row of explain"
            );
        }
        let extra: Vec<&String> = q_own
            .iter()
            .filter(|t| !e_own.contains(*t) && !e_beyond.contains(*t) && !stated.contains(*t))
            .collect();
        assert!(
            extra.is_empty(),
            "{label}: query tables the cone does not name: {extra:?}"
        );
        // The human section is explain's own lines.
        let block = crate::output_invariants::beyond_block(
            &a.answers[&format!("{label} query effects human")].stdout,
        );
        let e_block = crate::output_invariants::beyond_block(
            &a.answers[&format!("{label} explain human")].stdout,
        );
        // Not the texts: explain's is part of a private golden.
        assert!(block == e_block, "{label}: the beyond section");
    }
    stated_ops.sort_unstable();
    stated_ops.dedup();
    // `assert!`, not `assert_eq!`: no message prints a row of the private case file.
    assert!(
        stated_ops == conditional_ops,
        "write-agreement: the stated operations are not the `conditional` rows"
    );
    // The [`LOG_ATTACHMENT`] cases.
    let query = doc("IssueReminder", "query effects json");
    let explain = doc("IssueReminder", "explain json");
    let mut modifies: Vec<&str> = query["payload"]["effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["tableName"] == LOG_ATTACHMENT && e["op"] == "Modify")
        .filter_map(|e| e["operationId"].as_str())
        .collect();
    modifies.sort_unstable();
    assert!(
        modifies == case("modify"),
        "write-agreement: query's Modify rows are not the `modify` rows"
    );
    let mut explain_types: Vec<&str> = Vec::new();
    for w in explain["cards"][0]["effects"]["writes"].as_array().unwrap() {
        let names_it = w["table"] == LOG_ATTACHMENT
            || w["resources"]
                .as_array()
                .is_some_and(|rs| rs.iter().any(|r| r["display"] == LOG_ATTACHMENT));
        if names_it && w["class"] != "temporary" && w["literalUnreachable"] != true {
            explain_types.push(w["op"].as_str().unwrap());
        }
    }
    explain_types.sort_unstable();
    assert!(
        explain_types == case("row"),
        "write-agreement: explain's rows on the table are not the `row` rows"
    );
    let prove = doc("IssueReminder", "prove writes-table log-attachment json");
    let r = &prove["payload"]["result"];
    assert!(
        r["answer"] == case("answer")[0],
        "write-agreement: prove's answer is not the `answer` row"
    );
    let mut types: Vec<&str> = r["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["type"].as_str())
        .collect();
    types.sort_unstable();
    assert!(
        types == case("row"),
        "write-agreement: prove's evidence is not the `row` rows"
    );
}

/// TLS-75: the tests that ask the CDO model, one server for all of them. Each
/// `alsem mcp` server builds its own engine child, with a whole model in memory:
/// `output_cdo` held three servers' models plus one-shot `alsem tests` calls at
/// once (census 2026-11-15), the phase's memory peak. Every user is
/// in [`CDO_SERVER_USERS`] and calls [`release_cdo_server`] once when done; the
/// last release closes the server and checks it exits cleanly. Under a filter that
/// runs fewer users the server closes at process exit, unchecked.
const CDO_SERVER_USERS: &[&str] = &[
    "cdo_answers",
    "cdo_explain_digest_and_prove_give_one_table_answer",
    "cdo_round2_size_ratchets",
    "cdo_test_selection_ratchets",
    "cdo_far_commit_sites_are_listed",
];

static CDO_SERVER: OnceLock<std::sync::Mutex<(Option<Server>, usize)>> = OnceLock::new();

/// Run `f` (one tool call) on the shared CDO server (started on first use),
/// holding it for the call only; calls from parallel tests take turns. The
/// engine must print nothing of its own during the call (TLS-78: the envelope's
/// `engineStderr`, a logger line or an `eprintln!`, or `{unknown}` when that
/// cannot be told; the one-shot CLI calls these tests replaced checked the
/// whole process's stderr). A refusal names the calling test's line.
#[track_caller]
pub(crate) fn with_cdo_server(
    ws: &std::path::Path,
    f: impl FnOnce(&mut Server) -> serde_json::Value,
) -> serde_json::Value {
    let cell = CDO_SERVER.get_or_init(|| {
        std::sync::Mutex::new((Some(Server::ready(ws, None)), CDO_SERVER_USERS.len()))
    });
    let mut guard = cell
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let result = f(guard
        .0
        .as_mut()
        .expect("the shared CDO server is not closed yet"));
    drop(guard);
    let env = envelope(&result);
    assert!(
        env.get("engineStderr").is_none(),
        "the engine printed during a CDO call (revision {}, {} ms): {}",
        env["revision"],
        env["timing"]["computeMs"],
        env["engineStderr"]
    );
    result
}

/// The workspace-relative path of the `.al` file declaring `object` (as `table "X"`; a file
/// starts with its object). The repo is public, so the baseline's paths never stand in it.
#[track_caller]
pub(crate) fn cdo_file(ws: &std::path::Path, object: &str) -> String {
    let (kind, name) = object.split_once(' ').expect("kind and name");
    let mut found = Vec::new();
    let mut dirs = vec![ws.join("src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("a source folder") {
            let path = entry.expect("a folder entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "al") {
                let text = std::fs::read_to_string(&path).expect("AL source");
                let declares = text.lines().any(|l| {
                    l.trim_start_matches('\u{feff}')
                        .strip_prefix(kind)
                        .is_some_and(|rest| rest.trim_end().ends_with(&format!(" {name}")))
                });
                if declares {
                    let rel = path.strip_prefix(ws).expect("below the workspace");
                    found.push(rel.to_str().expect("UTF-8").replace('\\', "/"));
                }
            }
        }
    }
    // Not its name: it may come from a private case file.
    assert_eq!(found.len(), 1, "one file declares the object asked for");
    found.remove(0)
}

/// `<file>:<line>` of the first `Commit();` below the header of `procedure` in the file
/// declaring `object`, read from the source text and never from an answer.
pub(crate) fn cdo_first_commit(ws: &std::path::Path, object: &str, procedure: &str) -> String {
    let file = cdo_file(ws, object);
    let text = std::fs::read_to_string(ws.join(&file)).expect("AL source");
    let header = format!("procedure {procedure}(");
    let line = text
        .lines()
        .enumerate()
        .skip_while(|(_, l)| !l.contains(&header))
        .find(|(_, l)| l.trim() == "Commit();")
        .expect("a Commit below the procedure asked for")
        .0;
    format!("{file}:{}", line + 1)
}

/// One user (`who`, from [`CDO_SERVER_USERS`]) is done with the shared server.
/// Read every answer's bytes first (`cli_bytes`): the last release deletes the
/// server's output folder, where a long answer is spilled.
pub(crate) fn release_cdo_server(who: &str) {
    assert!(
        CDO_SERVER_USERS.contains(&who),
        "{who} is not a CDO server user"
    );
    let Some(cell) = CDO_SERVER.get() else {
        return;
    };
    let mut guard = cell
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.1 -= 1;
    if guard.1 == 0 {
        let server = guard.0.take().expect("closed once");
        assert!(
            server.finish().success(),
            "the shared CDO server exits cleanly"
        );
    }
}

/// Every routine's answers off the shared server, once per process; `None` without CDO.
pub(crate) fn cdo_answers() -> Option<&'static CdoAnswers> {
    static ANSWERS: OnceLock<Option<CdoAnswers>> = OnceLock::new();
    ANSWERS
        .get_or_init(|| {
            let ws = crate::cdo::cdo_ws_or_enforce()?;
            // A `static` keeps the dump for the anchor check: never a `TempDir` here
            // (see `process_scratch`; ~12,000 files leaked per run before).
            let dump = crate::process_scratch("output-cdo-dependency-source");
            dump_dependency_source(&ws, &dump);
            let mut answers = BTreeMap::new();
            let mut id = 1000;
            for (label, sel, qsel, table, wtable) in ROUTINES {
                for (call, tool, args) in calls(sel, qsel, table, wtable) {
                    id += 1;
                    let result = with_cdo_server(&ws, |s| s.call(id, tool, args.clone()));
                    let env = envelope(&result);
                    let (stdout, stderr, exit) = cli_bytes(&env);
                    assert_eq!(
                        exit,
                        0,
                        "{label} {call}: {}",
                        String::from_utf8_lossy(&stderr)
                    );
                    answers.insert(
                        format!("{label} {call}"),
                        Answer {
                            result_text: result.to_string(),
                            envelope: env,
                            stdout: String::from_utf8(stdout).expect("UTF-8 stdout"),
                        },
                    );
                }
            }
            release_cdo_server("cdo_answers");
            Some(CdoAnswers { ws, dump, answers })
        })
        .as_ref()
}

/// Item T, anchor source-check on CDO (catches B8): a deterministic sample of 50
/// verifiable anchors from the three routines' human outputs (explain, prove,
/// digest, query effects, query touches) opens to the line each describes; `dep:`
/// anchors resolve against `aldump --dump-dependency-source`. An anchor whose file
/// is not in the dump is skipped and counted; more than 10% skipped fails.
///
/// Discrimination (2026-11-04, cdo profile): printing the 0-based row again in
/// explain's `anchor_human`, digest's `ev_line` and query's `origin_human` fails this
/// test with nearly every sampled anchor one line early; restored, it passes.
#[test]
fn cdo_anchor_source_check() {
    let Some(a) = cdo_answers() else { return };
    let mut anchors: Vec<Anchor> = a
        .answers
        .iter()
        .filter(|(k, _)| k.ends_with(" human"))
        .flat_map(|(_, ans)| human_anchors(&ans.stdout))
        .filter(|x| !x.tokens.is_empty())
        .collect();
    anchors.sort_by(|x, y| (&x.file, x.line, &x.printed).cmp(&(&y.file, y.line, &y.printed)));
    anchors.dedup_by(|x, y| x.file == y.file && x.line == y.line && x.printed == y.printed);
    assert!(
        anchors.len() >= 50,
        "precondition: at least 50 verifiable anchors, got {}",
        anchors.len()
    );
    let step = anchors.len() / 50;
    let sample: Vec<Anchor> = anchors.into_iter().step_by(step).take(50).collect();
    let deps = sample.iter().filter(|x| x.file.starts_with("dep:")).count();
    let c = check_anchors(&sample, &a.ws, &a.dump);
    assert!(
        c.failures.is_empty(),
        "anchors that do not open to what they print:\n{}",
        c.failures.join("\n")
    );
    assert!(
        c.missing_file * 10 <= sample.len(),
        "{} of {} sampled anchors name a file the dump does not have",
        c.missing_file,
        sample.len()
    );
    assert!(
        deps >= 1 && c.matched >= 45,
        "precondition: the sample checks dependency code too ({deps} dep anchors, {} matched)",
        c.matched
    );
}

/// Item T, `lineBase` on CDO (catches E5): every JSON document the three routines'
/// answers carry, and every envelope, says `lineBase: 1`.
#[test]
fn cdo_documents_and_envelopes_state_line_base_1() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    for (key, ans) in &a.answers {
        if ans.envelope["lineBase"] != 1 {
            failures.push(format!(
                "{key}: envelope lineBase {}",
                ans.envelope["lineBase"]
            ));
        }
        if key.ends_with(" json") {
            let doc: Value = serde_json::from_str(&ans.stdout).unwrap();
            let base = if doc.get("schema").is_some() {
                &doc["lineBase"]
            } else {
                &doc["payload"]["lineBase"]
            };
            if base != 1 {
                failures.push(format!("{key}: document lineBase {base}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Item T, size budgets for the digest summary on CDO (catches D1, D3, E3; plan
/// 1b): each routine's digest answer (JSON and human) carries the renderer's
/// summary, at most 8 KiB, listing its one routine in full (not degraded to
/// counts), and the whole serialized `tools/call` result stays under 40,000
/// characters, however large the digest file is.
///
/// Discrimination: re-embedding the unresolved call sites in the entry summary
/// (the D1 defect) makes a large routine's summary exceed the cap, which drops
/// its routine (`routinesListed` 0): see `digest_cli`'s
/// `digest_summary_counts_and_names_without_the_unresolved_items` for the unit
/// proof of the same break.
#[test]
fn cdo_digest_summary_is_small_and_lists_the_routine() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    for (label, ..) in ROUTINES {
        for format in ["json", "human"] {
            let key = format!("{label} digest {format}");
            let ans = &a.answers[&key];
            let s = &ans.envelope["summary"];
            // No message prints the summary: it is a private golden.
            let bytes = s.to_string().len();
            if s.is_null() || bytes > al_sem::engine::batch::output::SUMMARY_CAP_BYTES {
                failures.push(format!("{key}: no summary, or one over the cap"));
            }
            if s["routinesListed"] != 1 || s["rootsResolved"] != 1 || s.get("countsOnly").is_some()
            {
                failures.push(format!("{key}: the one routine is not listed in full"));
            }
            if ans.result_text.len() > 40_000 {
                failures.push(format!(
                    "{key}: tools/call result of {} characters",
                    ans.result_text.len()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Item T, "MCP result against the client's real limit" and "one copy" on CDO
/// (plan 1c; E4, P3): Claude Code files a result whose `structuredContent` is
/// over 50,000 characters (measured 2026-11-04: it reads that field alone), so
/// with the default inline cap every answer keeps `structuredContent` under it
/// and the whole result under the wire budget (T-W2-23's two budgets), and
/// holds the stdout at most once (`output` XOR `stdoutText`).
///
/// Discrimination (2026-11-04): restoring the triple copy (pre-1c) is what
/// this catches: a hub's writes-table JSON answer was then far over the limit
/// (hands-on run). A STATED LIMIT:
/// raising the default cap back to 64 KiB does NOT fail it (cdo profile run:
/// pass), because none of the answers then had a stdout between 40 and 64
/// KiB (a JSON one is re-serialized compactly as `output`, smaller than its
/// text). Since item T the pool bounds the escaped answer itself
/// (`tools::MCP_CLIENT_BUDGET_CHARS`), proven on the fixture by
/// `output_invariants_w3::every_answer_fits_the_client_and_the_wire`.
#[test]
fn cdo_every_answer_fits_the_client_limit() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    for (key, ans) in &a.answers {
        let result: Value = serde_json::from_str(&ans.result_text).unwrap();
        let sc = &result["structuredContent"];
        // T-W2-23's two budgets: what the client reads, and the whole wire.
        failures.extend(crate::output_invariants_w3::budget_failures(key, &result));
        if sc.get("output").is_some() && sc.get("stdoutText").is_some() {
            failures.push(format!("{key}: two copies"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Item T, boundary groups on CDO (plan 1d; catches B2, D4, P2): in every
/// routine's digest JSON and prove JSON, each group names its boundary
/// owner-qualified, `resourceCount` equals `resources[]`'s length, and no
/// resource-less group (a COMMIT, an error) claims resources or an unresolved
/// one. The same checks as `output_invariants::group_failures`, whose
/// fixture test carries the discrimination proofs.
#[test]
fn cdo_boundary_groups_name_their_owner_and_every_resource() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    let mut groups = 0;
    for (key, ans) in &a.answers {
        let doc: Value = match key.as_str() {
            k if k.ends_with("digest json") || k.contains("prove") && k.ends_with(" json") => {
                crate::as_v3(serde_json::from_str(&ans.stdout).unwrap())
            }
            _ => continue,
        };
        let effects: Vec<Value> = match doc["payload"]["entries"].as_array() {
            Some(entries) => entries
                .iter()
                .flat_map(|e| e["effects"].as_array().cloned().unwrap_or_default())
                .collect(),
            None => doc["payload"]["result"]["evidence"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        };
        groups += effects
            .iter()
            .filter(|e| e["detail"]["boundary"].is_string())
            .count();
        failures.extend(crate::output_invariants::group_failures(key, &effects));
    }
    assert!(
        groups >= 50,
        "precondition: CDO's boundary groups ({groups})"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Item T, "a summary on every spill" on CDO (plan 1e, E2): every answer that
/// went to a file (a large explain card, a query
/// answer, ...) carries the renderer's summary, at
/// most 8 KiB, in a `tools/call` result under 40,000 characters. The fixture
/// test `output_invariants::every_spilled_answer_carries_a_summary` carries the
/// discrimination proof.
#[test]
fn cdo_every_spilled_answer_carries_a_small_summary() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    let mut spilled = 0;
    for (key, ans) in &a.answers {
        if !ans.envelope["stdoutFile"].is_object() {
            continue;
        }
        spilled += 1;
        let s = &ans.envelope["summary"];
        let bytes = s.to_string().len();
        if !s.is_object() || bytes > al_sem::engine::batch::output::SUMMARY_CAP_BYTES {
            failures.push(format!("{key}: no summary, or one over the cap"));
        }
        if ans.result_text.len() > 40_000 {
            failures.push(format!("{key}: result of {} chars", ans.result_text.len()));
        }
    }
    assert!(
        spilled >= 10,
        "precondition: CDO's large answers spill ({spilled})"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// T-W2-15, the digest size ratchet (owner decision 2026-11-04, spec §9 q1):
/// the default digest JSON (pretty) of each routine, whole and as its core (the
/// document without `eventsByPublisher`, every event name kept by O2), stays
/// within its size of the last re-mint plus [`SIZE_ROOM`]. A change that grows
/// either further fails here and needs the orchestrator's yes: see
/// [`size_name`].
#[test]
fn cdo_digest_json_fits_its_size_budgets() {
    let Some(a) = cdo_answers() else { return };
    let mut sizes = Vec::new();
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.remove("eventsByPublisher");
                m.values_mut().for_each(strip);
            }
            Value::Array(xs) => xs.iter_mut().for_each(strip),
            _ => {}
        }
    }
    for label in ["IssueReminder", "RunReportID"] {
        let doc = &a.answers[&format!("{label} digest json")].stdout;
        let mut v: Value = serde_json::from_str(doc).expect("digest JSON");
        assert_eq!(v["schemaVersion"], "5.5.0", "{label}");
        strip(&mut v);
        let core = serde_json::to_string_pretty(&v).unwrap().len() + 1;
        sizes.push((size_name(&format!("{label} digest json: bytes")), doc.len()));
        sizes.push((size_name(&format!("{label} digest json: core bytes")), core));
    }
    check_sizes(&a.ws, &sizes);
}

/// The room of a pinned size, in percent: our own wording moves it.
const SIZE_ROOM: usize = 2;

/// Sizes that had to rise past their room: `(size, the card with the reason)`. A ceiling in
/// the private store never rises under its old name ([`crate::cdo_goldens::check_ceilings`]),
/// so the card becomes part of the name and the rise shows in the public diff.
const RISEN: &[(&str, &str)] = &[];

pub(crate) fn size_name(size: &str) -> String {
    match RISEN.iter().find(|(s, _)| *s == size) {
        Some((_, card)) => format!("{size} ({card})"),
        None => size.to_string(),
    }
}

pub(crate) fn check_sizes(ws: &std::path::Path, sizes: &[(String, usize)]) {
    let sizes: Vec<_> = sizes
        .iter()
        .map(|(n, c)| (n.as_str(), *c, SIZE_ROOM))
        .collect();
    crate::cdo_goldens::check_ceilings(ws, &sizes);
}

/// W2-2 gap (a), T-W2-16 leg 2 on CDO: explain's and digest's
/// `--writes-table` give prove's own answer (`answer`, `blockedBy`,
/// `assumptions`) for IssueReminder and RunReportID, over the first 12
/// tables explain's card lists and 12 tables of the program no output of the
/// routine names (a fixed list of Base Application master tables, kept only
/// where neither the explain nor the digest document mentions them).
#[test]
fn cdo_explain_digest_and_prove_give_one_table_answer() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    const ABSENT: &[&str] = &[
        "Country/Region",
        "Currency",
        "Payment Terms",
        "Salesperson/Purchaser",
        "Unit of Measure",
        "Shipment Method",
        "Language",
        "Post Code",
        "Bank Account",
        "Location",
        "Vendor",
        "Item",
        "Fixed Asset",
        "Employee",
        "Resource",
        "Territory",
    ];
    let mut id = 5000;
    let mut ask = |tool: &str, args: Value| -> Value {
        id += 1;
        let result = with_cdo_server(&ws, |s| s.call(id, tool, args));
        let (stdout, stderr, exit) = cli_bytes(&envelope(&result));
        assert_eq!(exit, 0, "{tool}: {}", String::from_utf8_lossy(&stderr));
        serde_json::from_slice(&stdout).expect("JSON")
    };
    // The location `role` (output validation F78) labels the document it is
    // printed in (prove and explain, not digest); the answer is the rest.
    fn without_roles(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.remove("role");
                m.values_mut().for_each(without_roles);
            }
            Value::Array(a) => a.iter_mut().for_each(without_roles),
            _ => {}
        }
    }
    let key = |v: &Value| {
        let mut blocked = v.get("blockedBy").cloned().unwrap_or(json!([]));
        without_roles(&mut blocked);
        (
            v["answer"].clone(),
            blocked,
            v.get("assumptions").cloned().unwrap_or(Value::Null),
        )
    };
    for (label, sel, ..) in &ROUTINES[..2] {
        let e = ask(
            "alsem_explain",
            json!({"routines": [sel], "format": "json"}),
        );
        let card = &e["cards"][0];
        let mut named: Vec<String> = Vec::new();
        for w in card["effects"]["writes"].as_array().unwrap() {
            let names: Vec<String> = match w["resources"].as_array() {
                Some(rs) => rs
                    .iter()
                    .filter_map(|r| r["display"].as_str().map(String::from))
                    .collect(),
                None => w["table"].as_str().map(String::from).into_iter().collect(),
            };
            for n in names {
                if !n.is_empty() && !named.contains(&n) && named.len() < 12 {
                    named.push(n);
                }
            }
        }
        let d = ask(
            "alsem_digest",
            json!({"routines": [sel], "deterministic": true}),
        );
        let (et, dt) = (card.to_string(), d.to_string());
        let absent: Vec<String> = ABSENT
            .iter()
            .filter(|t| !et.contains(&format!("\"{t}\"")) && !dt.contains(&format!("\"{t}\"")))
            .take(12)
            .map(|t| (*t).to_string())
            .collect();
        assert_eq!(named.len(), 12, "{label}: {named:?}");
        assert!(absent.len() >= 8, "{label}: {absent:?}");
        let tables: Vec<String> = named.into_iter().chain(absent).collect();
        let ea = ask(
            "alsem_explain",
            json!({"routines": [sel], "format": "json", "writesTables": tables}),
        );
        let da = ask(
            "alsem_digest",
            json!({"routines": [sel], "deterministic": true, "writesTables": tables}),
        );
        let ea = ea["cards"][0]["tableAnswers"].as_array().unwrap().clone();
        let da = da["payload"]["entries"][0]["tableAnswers"]
            .as_array()
            .unwrap()
            .clone();
        for (i, t) in tables.iter().enumerate() {
            let p = ask(
                "alsem_prove",
                json!({"routine": sel, "question": format!("writes-table:{t}"), "format": "json", "deterministic": true}),
            );
            let pr = &p["payload"]["result"];
            assert_eq!(key(&ea[i]), key(pr), "{label} explain vs prove: {t}");
            assert_eq!(key(&da[i]), key(pr), "{label} digest vs prove: {t}");
        }
    }
    release_cdo_server("cdo_explain_digest_and_prove_give_one_table_answer");
}

// ---------------------------------------------------------------------------
// Item T on CDO (spec §8.3): the rows wave 3 adds, and the rendering goldens.
// ---------------------------------------------------------------------------

/// The CDO answers the rendering goldens and the size ratchets read: `(call
/// label, golden file suffix)`. The digest's is its envelope summary.
const RENDERED: &[(&str, &str)] = &[
    ("explain human", "explain.human.txt"),
    ("query effects human", "query-effects.human.txt"),
    ("query touches human", "query-touches.human.txt"),
    ("prove may-commit human", "prove-may-commit.human.txt"),
    ("prove writes-table human", "prove-writes-table.human.txt"),
    (
        "prove writes-table data-exch human",
        "prove-writes-table-data-exch.human.txt",
    ),
    ("digest human", "digest.human.txt"),
];

/// The size budget of a routine with a short answer (T-W2-15): lines and bytes
/// of the whole human output. `None` for the two hubs: their sizes are pinned in
/// the private store ([`check_sizes`]).
fn budget(label: &str, call: &str) -> Option<Budget> {
    if matches!(label, "IssueReminder" | "RunReportID") {
        return None;
    }
    let (lines, bytes) = match call {
        "explain human" | "digest human" => (30, 2_500),
        "query effects human" => (20, 2_000),
        "query touches human" => (20, 3_300),
        "prove may-commit human" => (20, 2_400),
        "prove writes-table human" => (20, 2_500),
        // It names what only a configured workflow writes.
        "prove writes-table data-exch human" => (30, 3_000),
        _ => (150, 40 * 1024),
    };
    Some(Budget { lines, bytes })
}

use crate::output_invariants_w3::{
    Budget, crossing_failures, evidence_failures, hygiene_failures, kind_failures, size_failures,
};

/// The CDO inputs a rendering golden was minted from: `(git sha, dirty,
/// dependency closure)`, the stamps every CDO golden carries (CLAUDE.md).
fn cdo_stamp(ws: &std::path::Path) -> Value {
    let git = |args: &[&str]| -> Option<String> {
        let o = crate::git::reader(ws).args(args).output().ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    json!({
        "workspace_git_sha": git(&["rev-parse", "HEAD"]),
        "workspace_dirty": git(&["status", "--porcelain"]).map(|s| !s.is_empty()),
        "dependency_closure_sha256":
            al_sem::program::resolve::semantic_golden::dependency_closure_digest(ws).ok(),
    })
}

/// Whether the CDO workspace is the one the goldens and ratchets were
/// minted from. Under `REGEN_TEMP_GOLDENS=1` the stamp is (re)written; on
/// drift `ENFORCE_CDO_WS=1` fails and an ungated run warns and skips.
/// ⟨TLS-449⟩ The stamp and the goldens live in the private store
/// ([`crate::cdo_goldens`]), named by the committed manifest; a missing
/// store skips an ungated run and fails a gated one.
pub(crate) fn stamp_matches(ws: &std::path::Path) -> bool {
    let regen = crate::regen::regen_mode();
    let Some(mut store) = crate::cdo_goldens::Store::open(ws, regen) else {
        return false;
    };
    let now = cdo_stamp(ws);
    if regen {
        store.write(
            "STAMP.json",
            &(serde_json::to_string_pretty(&now).unwrap() + "\n"),
        );
        return true;
    }
    // A stamp that cannot be read is no drift: say what is wrong with it.
    let minted = store.read("STAMP.json").unwrap_or_else(|e| panic!("{e}"));
    let minted: Value = serde_json::from_str(&minted).unwrap_or(Value::Null);
    if minted == now {
        return true;
    }
    // Which fields differ, not their values.
    let mut moved: Vec<&String> = now.as_object().unwrap().keys().collect();
    moved.retain(|k| minted[*k] != now[*k]);
    let why = format!("the CDO workspace drifted from the rendering goldens' stamp: {moved:?}");
    assert!(
        std::env::var("ENFORCE_CDO_WS").as_deref() != Ok("1"),
        "{why}"
    );
    eprintln!("warning: {why}; skipping");
    false
}

/// Item T rows 1, 2 and 6 and T-W2-15 on CDO: each routine's human answers
/// (explain, query effects, touches, prove may-commit and writes-table,
/// digest human) print no blank name, `(no anchor)` row, escaped space or
/// two identical lines, and each stays within its size ([`budget`],
/// [`check_sizes`]: lines AND bytes of the whole output; every line ≤ 2,000 characters),
/// pinned to the CDO input stamps. Formatting checks: no discrimination
/// proof (the fixture twin is `output_invariants_w3::
/// human_outputs_are_clean_and_within_budget`).
#[test]
fn cdo_human_outputs_are_clean_and_within_their_ratchets() {
    let Some(a) = cdo_answers() else { return };
    if !stamp_matches(&a.ws) {
        return;
    }
    let (mut failures, mut sizes) = (Vec::new(), Vec::new());
    for (label, ..) in ROUTINES {
        for (call, _) in RENDERED {
            let key = format!("{label} {call}");
            let text = &a.answers[&key].stdout;
            failures.extend(hygiene_failures(&key, text));
            let budget = budget(label, call);
            if budget.is_none() {
                sizes.push((size_name(&format!("{key}: lines")), text.lines().count()));
                sizes.push((size_name(&format!("{key}: bytes")), text.len()));
            }
            failures.extend(size_failures(&key, text, budget));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    check_sizes(&a.ws, &sizes);
}

/// Output validation V3 (§2.1, §12.1): every CDO workspace routine's
/// `selector` and display resolve to their own stable id (`cli_selector_round_trip`).
#[test]
fn cdo_selectors_round_trip() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    crate::cli_selector_round_trip::cdo_round_trip(&ws);
}

/// The inline cap's margin (MCP output plan item T): IssueReminder's and
/// RunReportID's default explain card must arrive inline, under
/// `MCP_DEFAULT_INLINE_BYTES` with at least 1 KiB to spare, and the
/// structuredContent Claude Code checks (the result also carries the card as
/// a text block) under its 50,000 characters. A card that grows into the
/// margin fails here: shorten the card, do not raise the cap without the
/// owner. The cap's history is on the constant.
///
/// Discrimination (ENG-762): with the cap set back to 40 KiB the largest
/// card goes to a file, so this fails at "the card went to a file" (it needs a
/// CDO run).
#[test]
fn cdo_explain_cards_stay_inline_with_a_margin() {
    let Some(a) = cdo_answers() else { return };
    const MARGIN: usize = 1024;
    let cap = al_sem::mcp::tools::MCP_DEFAULT_INLINE_BYTES as usize;
    let mut failures = Vec::new();
    for label in ["IssueReminder", "RunReportID"] {
        let ans = &a.answers[&format!("{label} explain human")];
        // No message prints it: it is pinned in the private store.
        let bytes = ans.stdout.len();
        if !ans.envelope["stdoutText"].is_string() {
            failures.push(format!("{label}: the card went to a file"));
        }
        // The structuredContent Claude Code checks; the result also carries
        // the card as a text block.
        let result: Value = serde_json::from_str(&ans.result_text).unwrap();
        let chars = result["structuredContent"]
            .to_string()
            .encode_utf16()
            .count();
        if chars >= al_sem::mcp::tools::MCP_CLIENT_BUDGET_CHARS {
            failures.push(format!(
                "{label}: structuredContent over the client's budget"
            ));
        }
        if bytes + MARGIN > cap {
            failures.push(format!(
                "{label}: the card leaves less than {MARGIN} bytes of the {cap}-byte cap"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Item T row 8 on CDO (M2): every live effect type each routine's digest
/// reports is on its line of explain's card. The fixture test
/// `output_invariants_w3::every_effect_kind_digest_reports_is_in_the_card`
/// carries the discrimination proof.
#[test]
fn cdo_every_effect_kind_is_in_the_card() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    for (label, ..) in ROUTINES {
        let d: Value = crate::as_v3(
            serde_json::from_str(&a.answers[&format!("{label} digest json")].stdout).unwrap(),
        );
        let effects = d["payload"]["entries"][0]["effects"].as_array().unwrap();
        let card = &a.answers[&format!("{label} explain human")].stdout;
        failures.extend(kind_failures(label, effects, card));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// T-W2-17 and T-W2-18 on CDO: every prove evidence row names its place or
/// says `unavailable`; every digest crossing prints its target's qualified
/// display or names every target, and every row's crossing is listed. The
/// fixture tests carry the proofs. Red before item T's fix (2026-11-05, cdo
/// profile): a crossing that entered an overload (such as Microsoft's `Email
/// Message::AddAttachment` and `Regex::Match`) printed the bare name while the routine table printed the
/// parameters, so two entry points read alike; the crossing's name now reads
/// its targets' qualified displays (`RoutineRollup::build`).
#[test]
fn cdo_evidence_and_crossings_name_their_places_and_targets() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    let mut crossings = 0;
    for (key, ans) in &a.answers {
        if key.contains("prove") && key.ends_with(" json") {
            failures.extend(evidence_failures(
                key,
                &serde_json::from_str(&ans.stdout).unwrap(),
            ));
        }
        if key.ends_with("digest json") {
            let d: Value = crate::as_v3(serde_json::from_str(&ans.stdout).unwrap());
            crossings += d["payload"]["entries"][0]["crossings"]
                .as_object()
                .map_or(0, |m| m.len());
            failures.extend(crossing_failures(key, &d));
        }
    }
    assert!(
        crossings >= 20,
        "precondition: CDO's crossings ({crossings})"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// T-W2-3 on CDO: every folded list (`… +N <unit>`) in a human answer also
/// states its full count with the same unit on that line (`(M <unit>)` or
/// `M <unit>` with M > N). Before wave 3 three lines did not: the fields an
/// owner assigns, events by publisher, top dependency callees.
///
/// Discrimination (2026-11-05, cdo profile): `Folded::count_note` returning
/// "" fails on a publishers line "with no full count" (and on the callees
/// lines); restored, passes. Before the fix this test also failed on the
/// fields lines, which now state `(not operation-specific; M fields)`.
#[test]
fn cdo_folded_lines_state_their_full_count() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    let mut folds = 0;
    for (key, ans) in a.answers.iter().filter(|(k, _)| k.ends_with("human")) {
        for line in ans.stdout.lines() {
            let mut rest = line;
            while let Some(i) = rest.find("… +") {
                let after = &rest[i + "… +".len()..];
                let n: String = after.chars().take_while(char::is_ascii_digit).collect();
                let unit: String = after[n.len()..]
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_alphabetic())
                    .collect();
                let n: usize = n.parse().unwrap_or(0);
                folds += 1;
                let total = line.match_indices(&format!(" {unit}")).any(|(j, _)| {
                    let digits: String = line[..j]
                        .chars()
                        .rev()
                        .take_while(|c| c.is_ascii_digit() || *c == ',')
                        .collect::<String>()
                        .chars()
                        .rev()
                        .filter(char::is_ascii_digit)
                        .collect();
                    digits.parse::<usize>().is_ok_and(|m| m > n)
                });
                if !total {
                    failures.push(format!(
                        "{key}: … +{n} {unit} with no full count: {}",
                        line.trim()
                    ));
                }
                rest = after;
            }
        }
    }
    assert!(folds >= 10, "precondition: CDO's folded lines ({folds})");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// T-W2-14 on CDO: a hub is reached from many page actions;
/// its card gives them at most 3 lines (the count on the `callers:` line,
/// `by caption`, `most actions`), and the grouped counts add up to the
/// actions the JSON lists. The fixture test
/// `output_invariants_w3::page_actions_fold_to_three_lines` carries the proof.
#[test]
fn cdo_page_actions_take_three_lines() {
    let Some(a) = cdo_answers() else { return };
    let card = &a.answers["RunReportID explain human"].stdout;
    let lines: Vec<&str> = card
        .lines()
        .map(str::trim)
        .filter(|l| {
            l.starts_with("reached from page action")
                || l.starts_with("by caption")
                || l.starts_with("most actions")
        })
        .collect();
    assert!(lines.len() < 3, "{lines:?}");
    let j: Value = serde_json::from_str(&a.answers["RunReportID explain json"].stdout).unwrap();
    let s = &j["cards"][0]["reachedFromSummary"];
    let actions = s["actions"].as_u64().unwrap();
    assert!(actions > 100, "precondition: a hub ({actions})");
    let sum = |k: &str| -> u64 {
        s[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x["count"].as_u64())
            .sum()
    };
    assert_eq!(
        (sum("byCaption"), sum("byObject")),
        (actions, actions),
        "{s}"
    );
    assert_eq!(
        j["cards"][0]["reachedFrom"].as_array().map_or(0, Vec::len) as u64,
        actions
    );
    assert!(
        // Round-2 r2 §2.3 (G3): the callers line counts the direct set,
        // then every action that reaches it.
        card.contains(&format!(
            "{} page actions reach it in all",
            al_sem::engine::l5::routine_rollup::thousands(actions as usize)
        )),
        "the count on the callers line"
    );
}

/// Item T, the CDO rendering goldens (plan item T; spec §8.2): for each
/// routine, the explain card, query effects, query touches, prove may-commit
/// and writes-table (human) and the digest's summary are byte-compared with
/// the goldens `<routine>.<call>` of the private store (⟨TLS-449⟩, never in
/// the repo: [`crate::cdo_goldens`]), pinned to the CDO input stamps
/// (`STAMP.json`). `REGEN_TEMP_GOLDENS=1` (with `CDO_WS`) writes new blobs
/// and their manifest lines: the next blank name, duplicate line or lost
/// section shows up as a manifest diff whose blobs someone must read.
#[test]
fn cdo_rendering_goldens() {
    let Some(a) = cdo_answers() else { return };
    if !stamp_matches(&a.ws) {
        return;
    }
    let regen = crate::regen::regen_mode();
    let mut store = crate::cdo_goldens::Store::open(&a.ws, regen)
        .expect("stamp_matches opened this store a moment ago");
    let mut failures = Vec::new();
    // Every golden this test renders, plus the stamp and the pinned counts: a manifest line for
    // any other name is stale (a renamed or removed golden).
    let mut rendered = std::collections::BTreeSet::from([
        "STAMP.json".to_string(),
        crate::cdo_goldens::COUNTS.to_string(),
    ]);
    // The case files are written by hand: kept, never rendered.
    let known = |n: &str, rendered: &std::collections::BTreeSet<String>| {
        rendered.contains(n) || n.ends_with(crate::cdo_goldens::CASES)
    };
    for (label, ..) in ROUTINES {
        let mut files: Vec<(String, String)> = RENDERED
            .iter()
            .filter(|(call, _)| *call != "digest human")
            .map(|(call, suffix)| {
                (
                    format!("{label}.{suffix}"),
                    a.answers[&format!("{label} {call}")].stdout.clone(),
                )
            })
            .collect();
        let mut summary = a.answers[&format!("{label} digest json")].envelope["summary"].clone();
        // The result index (V4 §5.2) lives in the server's output folder,
        // a new one per run, and names the answer file there: the golden
        // keeps its row count.
        if summary["index"]["path"].is_string() {
            summary["index"]["path"] = json!("<the server's output folder>");
            summary["index"]["sha256"] = json!("<per run>");
        }
        files.push((
            format!("{label}.digest-summary.json"),
            serde_json::to_string_pretty(&summary).unwrap() + "\n",
        ));
        for (name, text) in files {
            rendered.insert(name.clone());
            if regen {
                store.write(&name, &text);
                continue;
            }
            match store.read(&name) {
                Ok(g) if g == text => {}
                Ok(_) => failures.push(format!(
                    "{name}: differs (REGEN_TEMP_GOLDENS=1 with CDO_WS writes a new blob and its manifest line; diff the two blobs, their `salt=` lines apart)"
                )),
                Err(e) => failures.push(e),
            }
        }
    }
    if regen {
        store.retain(|n| known(n, &rendered));
    } else {
        failures.extend(store.names().filter(|n| !known(n, &rendered)).map(|n| {
            format!(
                "{n}: in the manifest but no longer rendered (REGEN_TEMP_GOLDENS=1 drops its line)"
            )
        }));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Final CDO review, item 2 on CDO: every table record under `writes in
/// workspace code` in each routine's explain card and digest (human) has a
/// `path:` line or `no path kept: <reason>`. And each row of the private case
/// file `conditional-rows`, `<routine label> <table> <operation>`, is a
/// conditional row with its path and no code write (ENG-762: it runs only when
/// a configured workflow does). The text of a searched witness is pinned by
/// `an_own_row_whose_listed_paths_cannot_run_gets_a_searched_witness`.
#[test]
fn cdo_write_lines_have_a_path_or_a_reason() {
    let Some(a) = cdo_answers() else { return };
    let Some(cases) = crate::cdo_goldens::cases(&a.ws, "conditional-rows") else {
        return;
    };
    let mut failures = Vec::new();
    let mut checked = 0;
    for (label, ..) in ROUTINES {
        for call in ["explain human", "digest human"] {
            let key = format!("{label} {call}");
            let (f, n) =
                crate::output_invariants_w3::write_path_failures(&key, &a.answers[&key].stdout);
            failures.extend(f);
            checked += n;
        }
    }
    assert!(
        checked >= 40,
        "precondition: write records checked ({checked})"
    );
    for (i, case) in cases.iter().enumerate() {
        let at = format!("conditional-rows, row {}", i + 1);
        let [label, table, op] = case.iter().map(|f| f.expose()).collect::<Vec<_>>()[..] else {
            panic!("{at}: not three fields");
        };
        let write = format!("{table}: {op}");
        let named = format!("{table} (ws:");
        let row = format!("DB_{} {table} at ", op.to_uppercase());
        let path = format!(" path: {label} → ");
        let card = &a.answers[&format!("{label} explain human")].stdout;
        if card.lines().any(|l| l.trim_start().starts_with(&write)) {
            failures.push(format!("{at}: a code write again"));
        }
        // The card folds the conditional rows of workspace code into one line; `--detail`
        // prints each with its path.
        if !card
            .lines()
            .any(|l| l.trim_start().starts_with("in workspace code: ") && l.contains(&named))
        {
            failures.push(format!(
                "{at}: the card's conditional block does not name it"
            ));
        }
        let detail = &a.answers[&format!("{label} explain detail")].stdout;
        if !detail
            .lines()
            .any(|l| l.trim_start().starts_with(&row) && l.contains(&path))
        {
            failures.push(format!("{at}: no conditional row with a path"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Final CDO review, item 3 on CDO: for each routine, the scope line's
/// entry points are the `writes beyond` section's plus the temporary-only
/// ones, its sites the union of both sets' sites (read off the `--detail`
/// card), in explain and digest (human); query effects states the same
/// section counts. Before, the scope line counted the writing crossings
/// alone, as many entry points as sites (their sites summed).
///
/// Discrimination (2026-11-05, cdo profile): restoring the old totals
/// (`entry_points` = the writing crossings, `crossing_sites` their summed
/// sites) fails at "scope says <n> entry points, the sections
/// <n> + <n>"; restored, passes.
///
/// Round-2 c11 (2026-11-07): the lines say "dependency routines entered",
/// so the counts are distinct routines (a multi-target entry point enters
/// several). Discrimination (cdo profile): counting entry points again
/// (`EntryCount::routines` = the points, `routines_entered` = the entry
/// points) fails here at "scope says <n> routines entered at
/// <n> sites; the --detail lines enter <n> distinct routines at <n> distinct
/// sites" (and `cdo_rendering_goldens` at the query answer's "through <n>
/// dependency routines entered", one more now); restored, passes.
#[test]
fn cdo_entry_point_counts_agree() {
    let Some(a) = cdo_answers() else { return };
    let mut failures = Vec::new();
    for (label, ..) in ROUTINES {
        let get = |call: &str| a.answers[&format!("{label} {call}")].stdout.as_str();
        let detail = get("explain detail");
        failures.extend(crate::output_invariants_w3::entry_point_failures(
            label,
            get("explain human"),
            detail,
            Some(get("query effects human")),
        ));
        failures.extend(crate::output_invariants_w3::entry_point_failures(
            &format!("{label} digest"),
            get("digest human"),
            detail,
            None,
        ));
    }
    let ir = crate::output_invariants_w3::entry_point_lines(
        &a.answers["IssueReminder explain human"].stdout,
    );
    assert!(
        ir.other.is_some_and(|o| o.0 > 0),
        "precondition: IssueReminder has temporary-only entry points: {ir:?}"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Agent-tasks C-9: `alsem tests` on the pinned baseline
/// (`cli_tests_selection::cdo_selection_ratchets`), here so `cdo-gate` runs
/// it.
#[test]
fn cdo_test_selection_ratchets() {
    crate::cli_tests_selection::cdo_selection_ratchets();
}

/// Agent-tasks B1's CDO acceptance (`cli_impact::cdo_impact_ratchets`),
/// here so `cdo-gate` runs it.
#[test]
fn cdo_impact_ratchets() {
    crate::cli_impact::cdo_impact_ratchets();
}

/// Agent-tasks B2's CDO acceptance (`cli_impact_base::cdo_impact_base_ratchets`).
#[test]
fn cdo_impact_base_ratchets() {
    crate::cli_impact_base::cdo_impact_base_ratchets();
}

/// The commit-sites CDO case
/// (`cli_commit_sites_up_chain::cdo_far_commit_sites_are_listed`),
/// here so `cdo-gate` runs it: it said so in its doc but sat outside the filter.
#[test]
fn cdo_far_commit_sites_are_listed() {
    crate::cli_commit_sites_up_chain::cdo_far_commit_sites_are_listed();
}

/// Round-2 W5's size ratchets (`output_invariants_w3::cdo_round2_size_ratchets`),
/// here so `cdo-gate` runs them.
#[test]
fn cdo_round2_size_ratchets() {
    crate::output_invariants_w3::cdo_round2_size_ratchets();
}

/// ENG-28 (design invariant 4(b), Fable code review r1 P2-3): on CDO every site id in every finding's key has a
/// stable site key, so `analyze --scope all` reports no `fingerprint` warning (a site id hashed as written would move
/// with an unrelated edit). The debug assertion is off in the `cdo` profile, so this is the hard `== 0`.
///
/// ENG-154 (design r3, test 2c): the same run, with every registered detector (the opt-in ones too), holds no two
/// findings of one detector with one `fingerprint` and different `affectedTables`: the fingerprint no longer hashes
/// the tables, so such a pair would share one baseline entry. (Findings sharing a fingerprint WITH equal tables
/// are one problem reported twice and allowed.)
#[test]
fn cdo_every_finding_site_id_has_a_stable_key() {
    let Some(ws) = crate::cdo::cdo_ws_or_enforce() else {
        return;
    };
    let every_detector = al_sem::engine::l5::detectors::registered_detectors()
        .iter()
        .map(|d| d.name.clone())
        .collect::<Vec<_>>()
        .join(",");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_alsem"))
        .args(["analyze"])
        .arg(&ws)
        .args(["--scope", "all", "--format", "json", "--detector"])
        .arg(&every_detector)
        .env("RUST_LOG", "off")
        .output()
        .expect("alsem runs");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "analyze json: {e}; stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let findings = v["payload"]["findings"].as_array().map_or(0, Vec::len);
    // A floor against an empty run, well below the real number: a detector fix must not trip it.
    // Lowered when ENG-753 stopped d14 from judging dependency routines, and when
    // ENG-746 made d43 report once per call site and subscriber, not once per table.
    assert!(
        findings > 5_000,
        "precondition: CDO's findings at all scopes ({findings})"
    );
    let warnings: Vec<&Value> = v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["stage"] == "fingerprint")
        .collect();
    assert!(
        warnings.is_empty(),
        "site ids hashed as written: {warnings:?}"
    );
    // ENG-154: one fingerprint, one table set.
    let mut tables_of: BTreeMap<(String, String), std::collections::BTreeSet<String>> =
        BTreeMap::new();
    for f in v["payload"]["findings"].as_array().unwrap() {
        tables_of
            .entry((
                f["detector"].as_str().unwrap_or_default().to_string(),
                f["fingerprint"].as_str().unwrap_or_default().to_string(),
            ))
            .or_default()
            .insert(f["affectedTables"].to_string());
    }
    let split: Vec<_> = tables_of.iter().filter(|(_, t)| t.len() > 1).collect();
    assert!(
        split.is_empty(),
        "{} fingerprint(s) shared by findings with different tables (first: {:?})",
        split.len(),
        split.first()
    );
}
