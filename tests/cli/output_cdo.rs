//! Output invariants on the CDO baseline (MCP output plan
//! `docs/superpowers/plans/2026-11-04-mcp-output-fixes.md`, item T): the checks of
//! `output_invariants` on three real routines, the first CDO-gated member of the `cli`
//! umbrella. Skipped unless `CDO_WS` names the workspace (`crate::cdo`); run by
//! `scripts/cdo-gate`, never by the debug suites.
//!
//! The routine set (owner decision 4): `CDO Issue Document::IssueReminder` (the routine
//! of the review), `CDO E-Mail Handler::RunReportID` (a hub, the stage-5 and W
//! measurements' routine) and `CDO Telemetry::UpdateLastUpload` (small and plain: one
//! `DOSetup.Modify`, no dependency call, coverage complete; chosen in wave 0).
//!
//! Every answer comes from ONE `alsem mcp` server (one resident build of CDO), so the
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
        // Wave 3a: the `CDO Log Attachment` case (design §1 item 9, §12).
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

/// Final CDO review, item 1: IssueReminder's `writes-table:Data Exch.` is
/// `unknown` with many blockers (2026-11-05, `bc3ccb18`); one line each was
/// 47,875 bytes, over the 40 KiB inline cap.
const DATA_EXCH: &str = "Data Exch.";

/// The table of design §1 item 9: query lists `Modify` operations on it the
/// capability cone rules out under literal arguments.
const LOG_ATTACHMENT: &str = "CDO Log Attachment";

/// IssueReminder's `Modify` operations on [`LOG_ATTACHMENT`] (design §1
/// item 9): in `CDO E-Mail Log::DeleteLogAndAttachmentData`,
/// `CDO Log Attachment::MoveToFilesystem`
/// and `::MoveToAzureBlob`. Every route from IssueReminder passes
/// `OnInsert = true` into `MoveEMailToFile`, which exits before them; the
/// cone drops them, query's per-operation rows (L4, no literal pass) list
/// them.
const LOG_ATTACHMENT_MODIFIES: &[&str] = &[
    "98e44272062b13c6/a3c756ee42ea8c1596505540f26e96e75c254da4a710a10e874e7d8436202861/op2",
    "98e44272062b13c6/ad4dd41f5631121196e1bf00583864d95520cfdfc2b166858cba1c696af4369b/op1",
    "98e44272062b13c6/fe793a463cda533b7d5b791521249214b63f6696b25b1b5dd00cdf0b4519c6f3/op1",
];

/// ENG-762 (presentation note §7 (c)): the operations query's per-operation rows list (no
/// literal pass there) on a table the cone names for the root only as a conditional row
/// (`effects.conditional`): the one stated difference beside [`LOG_ATTACHMENT_MODIFIES`],
/// pinned by operation id: the `CDO Queue Entry` Insert in `QueueMailCombined`.
const CONDITIONAL_LITERAL_DEAD_OPS: &[&str] =
    &["98e44272062b13c6/c5906af863434b1023a709cfc48078c7ce74a9a254836f050849b5b609ef2042/op1"];

/// MCP output wave 3a, the cross-tool agreement's query leg on CDO (design
/// §7 as decided in §12): for each routine, every table the cone's physical
/// class names (explain's own rows and its rows beyond an entry point) is in
/// query effects' writes (its per-operation rows or the cone's entry
/// points); query's writes beyond entry points are explain's, table for
/// table; and today no table query's per-operation rows write may persist
/// is outside the cone (measured 2026-11-04 on `bc3ccb18`: IR 15 own, 131
/// beyond; RR 13 own, 396 beyond). A future extra must name its substrate
/// difference here. The leg is per table; per operation kind query may
/// list more, and the `CDO Log Attachment` case pins the one stated
/// difference (literal-dead in the cone) by its exact operation ids:
/// query's IR rows hold exactly [`LOG_ATTACHMENT_MODIFIES`] as its `Modify`
/// rows on the table, explain names no `DB_MODIFY` on it (own or beyond),
/// the table is still a physical write of both (its `DeleteAll` and
/// `Insert`), and prove answers `yes` with no `DB_MODIFY` evidence.
#[test]
fn cdo_query_effects_writes_agree_with_the_cone() {
    let Some(a) = cdo_answers() else {
        return;
    };
    let doc = |label: &str, call: &str| -> Value {
        crate::as_v3(
            serde_json::from_str(&a.answers[&format!("{label} {call}")].stdout).expect("JSON"),
        )
    };
    let mut stated_ops: Vec<String> = Vec::new();
    for (label, ..) in ROUTINES {
        let explain = doc(label, "explain json");
        let query = doc(label, "query effects json");
        // TLS-49: the token states the scope line's fact; UpdateLastUpload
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
        assert_eq!(q_beyond, e_beyond, "{label}: query's beyond is explain's");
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
                && CONDITIONAL_LITERAL_DEAD_OPS.contains(&op)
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
        assert_eq!(block, e_block, "{label}: the beyond section");
    }
    stated_ops.sort_unstable();
    stated_ops.dedup();
    assert_eq!(
        stated_ops, CONDITIONAL_LITERAL_DEAD_OPS,
        "the stated conditional operations, each found"
    );
    // The CDO Log Attachment case (IssueReminder).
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
    assert_eq!(modifies, LOG_ATTACHMENT_MODIFIES, "query's Modify rows");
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
    assert_eq!(
        explain_types,
        ["DB_DELETE", "DB_INSERT"],
        "explain's rows on the table"
    );
    let prove = doc("IssueReminder", "prove writes-table log-attachment json");
    let r = &prove["payload"]["result"];
    assert_eq!(r["answer"], "yes", "{r}");
    let mut types: Vec<&str> = r["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["type"].as_str())
        .collect();
    types.sort_unstable();
    assert_eq!(types, ["DB_DELETE", "DB_INSERT"], "prove's evidence");
}

/// TLS-75: the tests that ask the CDO model, one server for all of them. Each
/// `alsem mcp` server builds its own engine child (~5.9 GB on CDO): `output_cdo`
/// held three servers' models plus one-shot `alsem tests` calls at once (census
/// 2026-11-15: 21.3 GB in `alsem` processes at the phase's peak). Every user is
/// in [`CDO_SERVER_USERS`] and calls [`release_cdo_server`] once when done; the
/// last release closes the server and checks it exits cleanly. Under a filter that
/// runs fewer users the server closes at process exit, unchecked.
const CDO_SERVER_USERS: &[&str] = &[
    "cdo_answers",
    "cdo_explain_digest_and_prove_give_one_table_answer",
    "cdo_round2_size_ratchets",
    "cdo_test_selection_ratchets",
    "cdo_run_report_id_lists_calc_sales_disc_commits",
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
    assert_eq!(found.len(), 1, "one file declares {object}");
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
        .unwrap_or_else(|| panic!("a Commit below {procedure}"))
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
/// test with 49 of the 50 sampled anchors one line early; restored, it passes.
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
/// characters, however large the digest file is (5.6 MB for `IssueReminder`).
///
/// Discrimination: re-embedding the unresolved call sites in the entry summary
/// (the D1 defect) makes `IssueReminder`'s summary exceed the cap, which drops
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
            let bytes = s.to_string().len();
            if s.is_null() || bytes > al_sem::engine::batch::output::SUMMARY_CAP_BYTES {
                failures.push(format!("{key}: summary of {bytes} bytes: {s}"));
            }
            if s["routinesListed"] != 1 || s["rootsResolved"] != 1 || s.get("countsOnly").is_some()
            {
                failures.push(format!("{key}: the one routine is not listed in full: {s}"));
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
/// this catches: `RunReportID`'s writes-table JSON answer measured 103,764
/// characters of `structuredContent` then (hands-on run). A STATED LIMIT:
/// raising the default cap back to 64 KiB does NOT fail it (cdo profile run:
/// pass), because none of the then 30 answers has a stdout between 40 and 64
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
/// went to a file (IssueReminder's 80 KB explain card, its query
/// answers, RunReportID's 194 KB card, ...) carries the renderer's summary, at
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
            failures.push(format!("{key}: summary of {bytes} bytes: {s}"));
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
/// the default 3.x digest JSON (pretty) of IssueReminder and RunReportID is at
/// most 1,310,000 bytes whole and at most 760,000 bytes as its core (the
/// document without `eventsByPublisher`, every event name kept by O2),
/// pinned to the CDO baseline `bc3ccb18`. A change that grows either past its
/// budget fails here; one that shrinks it far may lower the budget.
///
/// Raised 2026-11-06 (F1, record operations raise their table's platform
/// events) from 1,250,000 / 720,000: IssueReminder's cone now holds the
/// subscribers of the table events it raises, its digest measured 1,293,230
/// bytes whole and 744,546 core (+3.5%). The owner's ratchet: confirmed by
/// the owner on 2026-11-06.
///
/// Raised again 2026-11-06 (output validation V3, digest 3.1.0: routine rows
/// gain `signature`, `member`, `selector`, `handle`, and every display is the
/// one routine display) from 1,310,000 / 760,000: IssueReminder measured
/// 1,347,484 bytes whole and 798,800 core (+4.2% / +7.3%). The owner's
/// ratchet: accepted by the owner on 2026-11-06 as the new budget.
///
/// Core raised 2026-12-19 (ENG-691, the AL a builtin hands over) from 820,000:
/// new conditional platform-event crossings into the System App's `Filter
/// Tokens Impl.` (`DoMake*Filter`, from workspace `SetFilter` calls whose text
/// is unseen) and into CTS-CDN code (its `Round` and `SetFilter` calls) add
/// entries; IssueReminder's core measured 817,815 -> 831,513 (+1.67 %), whole
/// 886,319. Approved by the orchestrator (2026-12-19), ~1 % margin.
///
/// Core raised 2026-12-25 (ENG-345, platform calls that can fail) from 840,000: IssueReminder's
/// core measured 816,111 -> 840,133 (+2.9 %), whole 892,941. New are the places of errors that
/// depend on a value (`moreSitesForSomeValues`), and the calls into dependencies and the routines
/// that reach them. Approved by the orchestrator (2026-12-25), 2 % margin.
#[test]
fn cdo_digest_json_fits_its_size_budgets() {
    let Some(a) = cdo_answers() else { return };
    const WHOLE: usize = 1_380_000;
    const CORE: usize = 857_000;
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
        assert_eq!(v["schemaVersion"], "5.2.0", "{label}");
        strip(&mut v);
        let core = serde_json::to_string_pretty(&v).unwrap().len() + 1;
        eprintln!(
            "{label}: digest JSON {} bytes (budget {WHOLE}), core {core} bytes (budget {CORE})",
            doc.len()
        );
        assert!(doc.len() <= WHOLE, "{label}: {} > {WHOLE}", doc.len());
        assert!(core <= CORE, "{label}: core {core} > {CORE}");
    }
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

/// Per routine and call, the size ratchet (T-W2-15): lines and bytes of the
/// whole human output, measured 2026-11-05 on `bc3ccb18` with about 10%
/// headroom (explain IR 127 lines / 32,433 B, RR 139 / 37,671; query
/// effects IR 62 / 20,901, RR 70 / 24,677; touches 11 / 2.2 KB; digest
/// human IR 113 / 30,687, RR 123 / 35,392). A number may go down freely; up
/// only by editing it here with the reason. The plan's targets hold under
/// every one: explain ≤ 150 lines, query effects ≤ 100, touches ≤ 20.
///
/// Raised 2026-11-06 by output validation V3 (spec 2026-11-06 §2.1: every
/// occurrence of an overloaded name prints its full parameter types, names
/// are AL-quoted, dependency objects carry their number): measured explain
/// IR 136 lines / 39,169 B, RR 145 / 45,058; digest human IR 120 / 36,991,
/// RR 126 / 42,077 (of RR's explain growth, 5,295 B are parameter lists,
/// ~700 B dependency numbers, ~670 B quotes). Lines did not grow.
fn ratchet(label: &str, call: &str) -> Budget {
    let (lines, bytes) = match (label, call) {
        // Output validation V5 (§7.5, owner decision 2026-11-06): the path
        // segment listing adds lines while removing bytes (one line per
        // shared run, each path printing `[Sn]` instead of its hops):
        // IssueReminder 142 lines / 32,926 B, RunReportID 155 / 37,461 B
        // (were 140 / 43,000 and 150 / 49,500).
        // Round-2 W4 (G41, G45): object names AL-quoted everywhere, the
        // `calls:` line in the one display with `called at`, path hops with
        // their location's role: IssueReminder 142 lines / 34,031 B,
        // RunReportID 155 / 38,844 B (2026-11-07).
        // r3 §7 R1, R4, R5 (2026-11-08): the publisher assumption in one
        // sentence (its universe and the site it rules out, +~180 B), the
        // replayed routes' guard counts in place of class labels on the
        // `COMMIT at` and kind-family places, and `starts by:` printing whole
        // statements: RunReportID 152 lines / 39,049 B (was 38,706).
        // r4 final c05 (2026-11-09): a route's guard words count the
        // enclosing conditions (loops included) and the earlier exits apart
        // (`(14 guards on the route, 0 evaluated; 3 earlier exits, 1
        // evaluated)`), so the tools agree with `prove --site`'s count:
        // RunReportID 152 lines / 39,763 B.
        // ENG-10 (2026-11-12): one `not raised: 12 try calls' write-refusal
        // errors` line, the 12 refusal rows no try call may raise counted
        // apart from the caught errors: IssueReminder 34,585 B (was 34,480).
        // ENG-159 (2026-11-20): the sound rule for records kept elsewhere (owner-approved
        // precision drop) — IssueReminder may write x2.1 the tables, and literal arguments
        // rule none out, so more reach is listed: 144 lines, 37,933 B. ENG-161's escape facts
        // should win the tables back; bring this down then.
        // ENG-762 (2026-12-22): the configured-workflow block +1,786 B; the
        // callers assumption in the analysis line +271 B; everything else
        // -696 B. 39,407 B.
        // ENG-1026 (2026-12-24): one table's insert is on a record a caller handed over as
        // temporary, so the card names the table's other write, whose path is longer.
        // Room of 2 % (2026-12-26): 39,765 B.
        ("IssueReminder", "explain human") => (145, 40_600),
        // ENG-762 (2026-12-22): the configured-workflow block +1,485 B; the
        // callers assumption in the analysis line +271 B; everything else
        // +1,068 B: two commit paths are longer without the workflow's
        // edges, and the errors only a workflow lets out get a line.
        // 161 lines, 42,621 B.
        // 2026-12-26: 160 lines, 42,695 B. The bytes are bounded by the inline cap's margin
        // (`cdo_explain_cards_stay_inline_with_a_margin`), not by measured + 2 %.
        ("RunReportID", "explain human") => (164, 43_000),
        (_, "explain human") => (30, 2_500),
        ("IssueReminder", "query effects human") => (70, 23_000),
        ("RunReportID", "query effects human") => (80, 27_000),
        (_, "query effects human") => (20, 2_000),
        // Callers through dependency code (design 2026-11-06 r2): RunReportID's
        // touches now lists its 2 code callers through Document Sending
        // Profile with folded witnesses, and the configured count (16 lines,
        // 3,683 B on 2026-11-06; before 11 / 2.2 KB).
        // Output validation V2: the tier words (`[via-dependency]`,
        // `[via-configuration]` and why a configured caller is a candidate)
        // add ~100 B (4,201 B on 2026-11-06).
        // Round-2 fix, RecordRef on a literal table (2026-11-07): `CDO File`'s
        // `GetNextEntryNo` read joins the rows (its RecordRef now has a
        // table): 15 lines, 4,581 B.
        ("RunReportID", "query touches human") => (20, 4_800),
        // ENG-714 (2026-12-19): the callers line names "the handlers a test runs" (+25 B):
        // IssueReminder's touches 3,294 -> 3,319 B (orchestrator's yes, ~1 % margin).
        ("IssueReminder", "query touches human") => (20, 3_350),
        // Output validation V4 (§5.2): the four header lines (~450 B) where
        // the removed boilerplate was shorter: IssueReminder's touches 3,030
        // B, RunReportID's may-commit 2,179 B on 2026-11-06.
        (_, "query touches human") => (20, 3_300),
        // r3 E2 (2026-11-08): the witness's `condition:` line names the
        // route's guards (4 of 14 shown, with the full count) instead of a
        // class label: RunReportID's may-commit 2,428 B. r4 final c05
        // (2026-11-09): the earlier exits counted apart and the shown count
        // in prove's words (`… shown (4 of 9 enclosing conditions and 6
        // earlier exits)`): 2,547 B. r4 final (m02, c15, 2026-11-09): one
        // `fixed by literal arguments:` line for the interface calls
        // (codeunit "CDO Module Manager") every route fixes by an
        // enum literal (2,515 B alone); both together measured on the merge.
        // ENG-762 (2026-12-22): three lines on the places only a configured
        // workflow runs, less a shorter code list: +232 B, 2,908 B.
        // Room of 2 % (2026-12-26): 2,908 B.
        ("RunReportID", "prove may-commit human") => (20, 2_970),
        // Engine limits wave 2 (2026-11-10): the first COMMIT row used to print
        // a route that ended at another site; it now prints the real route to
        // its own site, the long way through `RunReportID` (3,346 B).
        // ENG-762 (2026-12-22): as for RunReportID above: +232 B, 3,542 B.
        // Room of 2 % (2026-12-26): 3,542 B.
        ("IssueReminder", "prove may-commit human") => (20, 3_620),
        (_, "prove may-commit human") => (20, 2_400),
        ("RunReportID", "prove writes-table human") => (20, 5_000),
        (_, "prove writes-table human") => (20, 2_500),
        // Final CDO review, item 1: IssueReminder's blockers fold by
        // kind (22 lines, 2,061 B on 2026-11-05; before 47,875 B).
        // RunReportID answers `yes` with 5 evidence rows and their paths
        // (17 lines, 7,366 B). r4 final (m02, c15, 2026-11-09): the
        // `fixed by literal arguments:` line, 21 lines.
        // ENG-762 (2026-12-22): code writes the table on fewer routes, and four
        // lines name what only a configured workflow writes: 23 lines, 4,492 B.
        // Room of 2 % (2026-12-26): 23 lines, 4,492 B.
        ("RunReportID", "prove writes-table data-exch human") => (24, 4_600),
        // Round-2 fix, table events on temporary records (2026-11-07):
        // IssueReminder's `yes` ran through `Reminder-Issue`'s
        // `TempGenJnlLine` insert into a subscriber that exits on
        // `Rec.IsTemporary()`; without it the answer is `unknown` with its
        // blockers folded by kind (25 lines, 3,199 B). Round-4 literal
        // routes (2026-11-08): fewer blockers and one line for the call
        // sites the literal arguments rule out (26 lines, 3,429 B). r4 final
        // (m02, c15, 2026-11-09): fewer again and one line for the
        // interface calls every route fixes by an enum literal (3,573 B).
        // Engine limits wave 2 (2026-11-10): report saves now run the report's
        // triggers, so the answer is a real `yes` with two evidence rows sharing
        // a 33-hop route (4,568 B), not `unknown` with folded blockers.
        // ENG-159 (2026-11-20): the sound rule (as for explain above): 22 lines, 7,446 B.
        // ENG-161 should bring it back down.
        // ENG-1056 (2026-12-23): that `yes` was wrong: its route runs only for a
        // posted sales document. The answer is `unknown` and lists its blockers by
        // kind, the check on the lost record among them: 38 lines, 5,201 B.
        ("IssueReminder", "prove writes-table data-exch human") => (40, 5_400),
        // Any other routine's answer is short: the two above name what only a
        // configured workflow writes (ENG-762, 2026-12-22).
        (_, "prove writes-table data-exch human") => (30, 3_000),
        // ENG-159 (2026-11-20): the sound rule (as for explain above): 128 lines, 35,129 B.
        // ENG-161 should bring it back down.
        ("IssueReminder", "digest human") => (130, 40_700),
        // ENG-10 (2026-11-12): the same `not raised:` line: 136 lines.
        // ENG-19 (2026-11-14): `Report.RunRequestPage` with a run-time report id
        // (codeunit "CDO E-Mail Template Management") is an open run, one more
        // workspace gap line: 137 lines, 35,898 B.
        // ENG-762 (2026-12-22): the configured-workflow block and the errors only
        // a workflow lets out.
        // Room of 2 % (2026-12-26): 141 lines, 39,024 B.
        ("RunReportID", "digest human") => (144, 46_300),
        (_, "digest human") => (30, 2_500),
        _ => (150, 40 * 1024),
    };
    Budget { lines, bytes }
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
fn stamp_matches(ws: &std::path::Path) -> bool {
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
    let minted: Value = store
        .read("STAMP.json")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);
    if minted == now {
        return true;
    }
    let why = format!(
        "the CDO workspace drifted from the rendering goldens' stamp: minted {minted}, now {now}"
    );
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
/// two identical lines, and each stays within its ratchet ([`ratchet`]:
/// lines AND bytes of the whole output; every line ≤ 2,000 characters),
/// pinned to the CDO input stamps. Formatting checks: no discrimination
/// proof (the fixture twin is `output_invariants_w3::
/// human_outputs_are_clean_and_within_budget`).
#[test]
fn cdo_human_outputs_are_clean_and_within_their_ratchets() {
    let Some(a) = cdo_answers() else { return };
    if !stamp_matches(&a.ws) {
        return;
    }
    let mut failures = Vec::new();
    for (label, ..) in ROUTINES {
        for (call, _) in RENDERED {
            let key = format!("{label} {call}");
            let text = &a.answers[&key].stdout;
            eprintln!(
                "{key}: {} lines, {} bytes",
                text.lines().count(),
                text.len()
            );
            failures.extend(hygiene_failures(&key, text));
            failures.extend(size_failures(&key, text, Some(ratchet(label, call))));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Output validation V3 (§2.1, §12.1): every CDO workspace routine's
/// `selector` and display, and every `selector` in the CDO rendering
/// goldens, resolve to their own stable id (`cli_selector_round_trip`).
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
/// a text block) under its 50,000 characters. RunReportID's is the largest
/// (42,621 bytes over MCP on 2026-12-22, structuredContent 43,506
/// characters; IssueReminder 39,407 and 40,232). A card that grows into the
/// margin fails here: shorten the card, do not raise the cap without the
/// owner. The cap's history is on the constant.
///
/// Discrimination (ENG-762): with the cap set back to 40 KiB the 42,621-byte
/// card goes to a file, so this fails at "RunReportID: the card went to a
/// file" (break patch kept; it needs a CDO run).
#[test]
fn cdo_explain_cards_stay_inline_with_a_margin() {
    let Some(a) = cdo_answers() else { return };
    const MARGIN: usize = 1024;
    let cap = al_sem::mcp::tools::MCP_DEFAULT_INLINE_BYTES as usize;
    let mut failures = Vec::new();
    for label in ["IssueReminder", "RunReportID"] {
        let ans = &a.answers[&format!("{label} explain human")];
        let bytes = ans.stdout.len();
        eprintln!(
            "{label}: explain card {bytes} bytes, margin {}",
            cap - bytes
        );
        if !ans.envelope["stdoutText"].is_string() {
            failures.push(format!("{label}: the card went to a file ({bytes} bytes)"));
        }
        // The structuredContent Claude Code checks; the result also carries
        // the card as a text block.
        let result: Value = serde_json::from_str(&ans.result_text).unwrap();
        let chars = result["structuredContent"]
            .to_string()
            .encode_utf16()
            .count();
        eprintln!("{label}: structuredContent {chars} characters");
        if chars >= al_sem::mcp::tools::MCP_CLIENT_BUDGET_CHARS {
            failures.push(format!("{label}: structuredContent of {chars} characters"));
        }
        if bytes + MARGIN > cap {
            failures.push(format!(
                "{label}: {bytes} bytes leaves less than {MARGIN} of the {cap}-byte cap"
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
/// profile): five crossings per root entered an overload
/// (`CTS-CDN Network Doc. Mgt.::SendNetworkDocument` twice, `Email
/// Message::AddAttachment`, `CTS-SYS Telemetry::LogMessage`, `Regex::Match`)
/// and printed the bare name while the routine table printed the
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
/// "" fails at "IssueReminder digest human: … +2 publishers with no full
/// count" (and the callees lines); restored, passes. Before the fix this
/// test also failed on the fields lines (`… +4 fields`), which now state
/// `(not operation-specific; 10 fields)`.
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

/// T-W2-14 on CDO: RunReportID is reached from hundreds of page actions;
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
                    "{name}: differs (REGEN_TEMP_GOLDENS=1 with CDO_WS writes a new blob and its manifest line; diff the two blobs)"
                )),
                Err(e) => failures.push(e),
            }
        }
    }
    if regen {
        store.retain(|n| rendered.contains(n));
    } else {
        failures.extend(store.names().filter(|n| !rendered.contains(*n)).map(|n| {
            format!(
                "{n}: in the manifest but no longer rendered (REGEN_TEMP_GOLDENS=1 drops its line)"
            )
        }));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Final CDO review, item 2 on CDO: every table record under `writes in
/// workspace code` in each routine's explain card and digest (human) has a
/// `path:` line or `no path kept: <reason>`. And IssueReminder's `CDO Queue
/// Entry` Insert (in the document template line table) is a conditional
/// row with its path (ENG-762); as a code write it was this suite's one
/// searched witness, whose text
/// `an_own_row_whose_listed_paths_cannot_run_gets_a_searched_witness` now pins.
#[test]
fn cdo_write_lines_have_a_path_or_a_reason() {
    let Some(a) = cdo_answers() else { return };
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
    // ENG-762: IssueReminder queues a document only when a configured workflow runs: its own
    // route passes `DocHandle(false, ..)`, and the other senders hang on sales and service
    // posting. So the insert is a conditional row with its path, and no code write.
    let card = &a.answers["IssueReminder explain human"].stdout;
    if let Some(l) = card
        .lines()
        .find(|l| l.trim_start().starts_with("CDO Queue Entry: Insert"))
    {
        failures.push(format!("CDO Queue Entry is a code write again: {l}"));
    }
    // The card folds the conditional rows of workspace code into one line; `--detail` prints each
    // with its path.
    if !card.lines().any(|l| {
        l.trim_start().starts_with("in workspace code: ") && l.contains("CDO Queue Entry (ws:")
    }) {
        failures.push("the card's conditional block does not name CDO Queue Entry".to_string());
    }
    let detail = &a.answers["IssueReminder explain detail"].stdout;
    if !detail.lines().any(|l| {
        l.trim_start().starts_with("DB_INSERT CDO Queue Entry at ")
            && l.contains(" path: IssueReminder → ")
    }) {
        failures.push("CDO Queue Entry has no conditional row with a path".to_string());
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Final CDO review, item 3 on CDO: for each routine, the scope line's
/// entry points are the `writes beyond` section's plus the temporary-only
/// ones, its sites the union of both sets' sites (read off the `--detail`
/// card), in explain and digest (human); query effects states the same
/// section counts. Measured 2026-11-05 on `bc3ccb18`: more
/// than half of IssueReminder's entry points write temporary records only;
/// before, the scope line counted the writing crossings alone, as many
/// entry points as sites (their sites summed).
///
/// Discrimination (2026-11-05, cdo profile): restoring the old totals
/// (`entry_points` = the writing crossings, `crossing_sites` their summed
/// sites) fails at "IssueReminder: scope says <n> entry points, the sections
/// <n> + <n>"; restored, passes.
///
/// Round-2 c11 (2026-11-07): the lines say "dependency routines entered",
/// so the counts are distinct routines (a multi-target entry point enters
/// several). Discrimination (cdo profile): counting entry points again
/// (`EntryCount::routines` = the points, `routines_entered` = the entry
/// points) fails here at "IssueReminder: scope says <n> routines entered at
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
/// (`cli_commit_sites_up_chain::cdo_run_report_id_lists_calc_sales_disc_commits`),
/// here so `cdo-gate` runs it: it said so in its doc but sat outside the filter.
#[test]
fn cdo_run_report_id_lists_calc_sales_disc_commits() {
    crate::cli_commit_sites_up_chain::cdo_run_report_id_lists_calc_sales_disc_commits();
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
/// the tables, so such a pair would share one baseline entry. (Findings sharing a fingerprint WITH equal tables,
/// d22's and d14's few, are one problem reported twice and allowed.) Census 2 found zero on CDO.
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
    // Was 30_000: ENG-753 stopped d14 from judging dependency routines.
    // Was 10_000: ENG-746 made d43 report once per call site and subscriber, not once per table.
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
