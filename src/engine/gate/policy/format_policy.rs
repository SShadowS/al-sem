//! Policy output formatters — port of al-sem `src/cli/format-policy.ts`.
//!
//! Three formats over a [`PolicyRunResult`]:
//!   - `json`: the `policy.check` envelope (insertion-order) with a POLICY-SPECIFIC
//!     Finding serializer (insertion-order, `fingerprint` LAST, optionals
//!     skip-if-none). NOT the gate stable projection. A `dependencies` statement
//!     follows `kind` (#70).
//!   - `sarif`: reuses the gate SARIF shape (driver + rules + results), fingerprints
//!     skip-if-none. No dependencies statement (no consumer reads one).
//!   - `human`: literal TAB-indented summary + findings list (the caller prepends
//!     the dependencies line).

use std::collections::BTreeSet;

use crate::engine::gate::ordered_json::{Jv, serialize_jv};
use crate::engine::gate::policy::policy_engine::{
    MAY_RAISE, MAY_SEND, PolicyRunResult, SENDS, WorkflowCalls,
};
use crate::engine::gate::policy::policy_types::{NotJudged, RuleRunSummary};
use crate::engine::l5::finding::{EvidenceStep, Finding, SourceAnchor};
use crate::engine::line_base::{LINE_BASE, shown};
use crate::program::impact_graph::configured_dispatch::DISPATCHER;

// ---------------------------------------------------------------------------
// Finding serializer (policy-specific — insertion order, fingerprint LAST).
// ---------------------------------------------------------------------------

/// Serialize the INTERNAL `SourceAnchor` to `{ sourceUnitId, range{…},
/// enclosingRoutineId, syntaxKind }`. Optional hash tails are skip-if-none (always
/// none for policy findings). Mirrors al-sem `SourceAnchor` JSON.stringify order.
///
/// Lines are 1-based (#368; the document says `lineBase: 1`), converted here, where
/// they leave the engine; columns stay 0-based ([`crate::engine::line_base`]).
fn anchor_to_jv(a: &SourceAnchor) -> Jv {
    let mut pairs: Vec<(String, Jv)> = vec![
        ("sourceUnitId".to_string(), Jv::s(&a.source_unit_id)),
        (
            "range".to_string(),
            Jv::Obj(vec![
                ("startLine".to_string(), Jv::Num(shown(a.start_line) as i64)),
                ("startColumn".to_string(), Jv::Num(a.start_column as i64)),
                ("endLine".to_string(), Jv::Num(shown(a.end_line) as i64)),
                ("endColumn".to_string(), Jv::Num(a.end_column as i64)),
            ]),
        ),
        (
            "enclosingRoutineId".to_string(),
            Jv::s(&a.enclosing_routine_id),
        ),
        ("syntaxKind".to_string(), Jv::s(&a.syntax_kind)),
    ];
    if let Some(h) = &a.normalized_text_hash {
        pairs.push(("normalizedTextHash".to_string(), Jv::s(h)));
    }
    if let Some(h) = &a.leading_context_hash {
        pairs.push(("leadingContextHash".to_string(), Jv::s(h)));
    }
    if let Some(h) = &a.trailing_context_hash {
        pairs.push(("trailingContextHash".to_string(), Jv::s(h)));
    }
    Jv::Obj(pairs)
}

/// Serialize an `EvidenceStep`: `{ routineId, sourceAnchor, note, [operationId],
/// [callsiteId], [loopId] }`. Optionals skip-if-none (al-sem order: operationId
/// then callsiteId).
fn evidence_step_to_jv(e: &EvidenceStep) -> Jv {
    let mut pairs: Vec<(String, Jv)> = vec![
        ("routineId".to_string(), Jv::s(&e.routine_id)),
        ("sourceAnchor".to_string(), anchor_to_jv(&e.source_anchor)),
        ("note".to_string(), Jv::s(&e.note)),
    ];
    if let Some(op) = &e.operation_id {
        pairs.push(("operationId".to_string(), Jv::s(op)));
    }
    if let Some(cs) = &e.callsite_id {
        pairs.push(("callsiteId".to_string(), Jv::s(cs)));
    }
    if let Some(lp) = &e.loop_id {
        pairs.push(("loopId".to_string(), Jv::s(lp)));
    }
    Jv::Obj(pairs)
}

/// `configuredWorkflow` of a finding: the workflow's codeunit, and the methods it sends.
fn workflow_to_jv(calls: &WorkflowCalls) -> Jv {
    let methods = |of: &BTreeSet<String>| Jv::Arr(of.iter().map(|m| Jv::s(m)).collect());
    let mut pairs = vec![
        ("name".to_string(), Jv::s(DISPATCHER)),
        ("sends".to_string(), methods(&calls.sends)),
    ];
    if !calls.may_send.is_empty() {
        pairs.push(("maySend".to_string(), methods(&calls.may_send)));
    }
    Jv::Obj(pairs)
}

/// Serialize a policy `Finding` in al-sem construction order, fingerprint LAST.
fn finding_to_jv(f: &Finding, workflow: Option<&WorkflowCalls>) -> Jv {
    let confidence = Jv::Obj(vec![
        ("level".to_string(), Jv::s(&f.confidence.level)),
        (
            "evidence".to_string(),
            Jv::Arr(
                f.confidence
                    .evidence
                    .iter()
                    .map(|e| {
                        // `source` is not stored on a `ConfidenceEvidence` — it is
                        // the one engine-wide constant, re-materialised here
                        // exactly as the R4 projection does.
                        let mut p = vec![(
                            "source".to_string(),
                            Jv::s(crate::engine::l5::finding::EVIDENCE_SOURCE),
                        )];
                        if let Some(n) = &e.note {
                            p.push(("note".to_string(), Jv::s(n)));
                        }
                        Jv::Obj(p)
                    })
                    .collect(),
            ),
        ),
    ]);

    let provenance = Jv::Arr(
        f.provenance
            .iter()
            .map(|e| {
                let mut p = vec![("source".to_string(), Jv::s(e.source))];
                if let Some(n) = &e.note {
                    p.push(("note".to_string(), Jv::s(n)));
                }
                Jv::Obj(p)
            })
            .collect(),
    );

    let mut pairs: Vec<(String, Jv)> = vec![
        ("id".to_string(), Jv::s(&f.id)),
        ("rootCauseKey".to_string(), Jv::s(&f.root_cause_key)),
        ("detector".to_string(), Jv::s(&f.detector)),
        ("title".to_string(), Jv::s(&f.title)),
        ("rootCause".to_string(), Jv::s(&f.root_cause)),
        ("severity".to_string(), Jv::s(&f.severity)),
        ("confidence".to_string(), confidence),
        (
            "primaryLocation".to_string(),
            anchor_to_jv(&f.primary_location),
        ),
        (
            "evidencePath".to_string(),
            Jv::Arr(
                crate::engine::l5::finding::evidence_path_of(f)
                    .iter()
                    .map(evidence_step_to_jv)
                    .collect(),
            ),
        ),
        (
            "affectedObjects".to_string(),
            Jv::Arr(f.affected_objects.iter().map(|s| Jv::s(s)).collect()),
        ),
        (
            "affectedTables".to_string(),
            Jv::Arr(f.affected_tables.iter().map(|s| Jv::s(s)).collect()),
        ),
        (
            "fixOptions".to_string(),
            Jv::Arr(
                f.fix_options
                    .iter()
                    .map(|fo| {
                        Jv::Obj(vec![
                            ("description".to_string(), Jv::s(&fo.description)),
                            ("safety".to_string(), Jv::s(&fo.safety)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("provenance".to_string(), provenance),
    ];
    if let Some(calls) = workflow {
        pairs.push(("configuredWorkflow".to_string(), workflow_to_jv(calls)));
    }
    // fingerprint LAST (skip-if-none — always present for policy findings).
    if let Some(fp) = &f.fingerprint {
        pairs.push(("fingerprint".to_string(), Jv::s(fp)));
    }
    Jv::Obj(pairs)
}

fn rule_summary_to_jv(s: &RuleRunSummary) -> Jv {
    let mut pairs: Vec<(String, Jv)> = vec![
        ("ruleId".to_string(), Jv::s(&s.rule_id)),
        (
            "routinesEvaluated".to_string(),
            Jv::Num(s.routines_evaluated as i64),
        ),
        (
            "routinesMatched".to_string(),
            Jv::Num(s.routines_matched as i64),
        ),
        (
            "routinesSkippedCoverage".to_string(),
            Jv::Num(s.routines_skipped_coverage as i64),
        ),
        (
            "routinesSkippedUnknown".to_string(),
            Jv::Num(s.routines_skipped_unknown as i64),
        ),
        (
            "routinesPassed".to_string(),
            Jv::Num(s.routines_passed as i64),
        ),
        (
            "findingsEmitted".to_string(),
            Jv::Num(s.findings_emitted as i64),
        ),
    ];
    if s.routines_matched_possible > 0 {
        pairs.push((
            "routinesMatchedPossible".to_string(),
            Jv::Num(s.routines_matched_possible as i64),
        ));
    }
    if let Some(errs) = &s.errors {
        pairs.push((
            "errors".to_string(),
            Jv::Arr(errs.iter().map(|e| Jv::s(e)).collect()),
        ));
    }
    for (key, names) in [
        ("unknownTables", &s.unknown.tables),
        ("unknownFields", &s.unknown.fields),
    ] {
        if !names.is_empty() {
            let names = names.iter().map(|n| Jv::s(n)).collect();
            pairs.push((key.to_string(), Jv::Arr(names)));
        }
    }
    if s.not_checked() {
        pairs.push(("notChecked".to_string(), Jv::Bool(true)));
    } else if let Some(seen) = s.passed_not_fully_seen.to_jv() {
        pairs.push(("passedNotFullySeen".to_string(), seen));
    }
    Jv::Obj(pairs)
}

/// The lines under a rule's own line in the text. The SARIF has only the first kind: a notification there is
/// a warning, and a pass that wasn't fully seen is common.
fn notes_of(s: &RuleRunSummary) -> Vec<String> {
    let mut notes = s.unknown.notes.clone();
    if !s.not_checked() {
        notes.extend(s.passed_not_fully_seen.note(s.routines_passed));
    }
    notes
}

// ---------------------------------------------------------------------------
// Public formatters.
// ---------------------------------------------------------------------------

/// `formatPolicy(result, { format: "json", deterministic, alsemVersion })`.
pub fn format_policy_json(
    result: &PolicyRunResult,
    dependencies: &crate::program::resolve::full::LoadedDependencies,
    driver_version: &str,
    deterministic: bool,
) -> String {
    // al-sem: deterministic → "0"; else `new Date().toISOString()` (ms `.sssZ`).
    let generated_at = if deterministic {
        "0".to_string()
    } else {
        crate::engine::gate::format_json::pinned_or_now_iso8601(false)
    };
    let mut pairs = vec![
        ("al_sem_version".to_string(), Jv::s(driver_version)),
        // ENG-154: the scheme of every `fingerprint` below.
        (
            "fingerprint_scheme".to_string(),
            Jv::s(crate::engine::l5::fingerprint::FINGERPRINT_SCHEME),
        ),
        ("generated_at".to_string(), Jv::s(&generated_at)),
        ("kind".to_string(), Jv::s("policy.check")),
        (
            "dependencies".to_string(),
            Jv::from_json(&dependencies.to_json()),
        ),
        // #368: every `startLine`/`endLine` below is 1-based.
        ("lineBase".to_string(), Jv::Num(i64::from(LINE_BASE))),
        ("policySource".to_string(), Jv::s(&result.policy_source)),
        ("policyVersion".to_string(), Jv::Num(result.policy_version)),
        (
            "ruleSummaries".to_string(),
            Jv::Arr(
                result
                    .rule_summaries
                    .iter()
                    .map(rule_summary_to_jv)
                    .collect(),
            ),
        ),
        (
            "findings".to_string(),
            Jv::Arr(
                (result.findings.iter())
                    .map(|f| finding_to_jv(f, result.workflow.get(&f.root_cause_key)))
                    .collect(),
            ),
        ),
        (
            "diagnostics".to_string(),
            Jv::Arr(
                result
                    .diagnostics
                    .iter()
                    .map(|d| {
                        Jv::Obj(vec![
                            ("severity".to_string(), Jv::s(&d.severity)),
                            ("stage".to_string(), Jv::s(&d.stage)),
                            ("message".to_string(), Jv::s(&d.message)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ];
    let open = not_judged(result);
    if !open.is_empty() {
        let first = open.iter().take(MAX_NOT_JUDGED).map(|(rule, n)| {
            let mut row = vec![("ruleId".to_string(), Jv::s(rule))];
            if let Some((routine, location)) = &n.at {
                row.push(("routine".to_string(), Jv::s(routine)));
                row.push(("primaryLocation".to_string(), anchor_to_jv(location)));
            }
            row.push(("reason".to_string(), Jv::s(&n.reason)));
            if n.also_violated {
                row.push(("alsoViolated".to_string(), Jv::Bool(true)));
            }
            Jv::Obj(row)
        });
        let v = Jv::Obj(vec![
            ("total".to_string(), Jv::Num(open.len() as i64)),
            ("first".to_string(), Jv::Arr(first.collect())),
        ]);
        pairs.push(("notJudged".to_string(), v));
    }
    serialize_jv(&Jv::Obj(pairs))
}

/// How many entries of what could not be judged the JSON and SARIF list, and the text.
const MAX_NOT_JUDGED: usize = 100;
const MAX_NOT_JUDGED_LINES: usize = 20;

/// Everything the rules could not judge and no finding tells of, with the rule's id.
fn not_judged(result: &PolicyRunResult) -> Vec<(&str, &NotJudged)> {
    (result.rule_summaries.iter())
        .flat_map(|s| s.not_judged.iter().map(|n| (s.rule_id.as_str(), n)))
        .collect()
}

/// The SARIF location of `a`. Its regions are 1-based in line AND column (SARIF 2.1.0 §3.30.5-6), as
/// the analyze SARIF writes them (#368).
fn sarif_locations(a: &SourceAnchor) -> Jv {
    let region = vec![
        ("startLine".to_string(), Jv::Num(shown(a.start_line) as i64)),
        (
            "startColumn".to_string(),
            Jv::Num(a.start_column as i64 + 1),
        ),
    ];
    let artifact = Jv::Obj(vec![("uri".to_string(), Jv::s(&a.source_unit_id))]);
    Jv::Arr(vec![Jv::Obj(vec![(
        "physicalLocation".to_string(),
        Jv::Obj(vec![
            ("artifactLocation".to_string(), artifact),
            ("region".to_string(), Jv::Obj(region)),
        ]),
    )])])
}

/// What could not be judged, as notifications of the run: a reader of SARIF counts each result as a
/// finding. `unknown`: per rule, what it says of the names that aren't found.
fn sarif_invocations(open: &[(&str, &NotJudged)], unknown: &[(&str, String)]) -> Jv {
    let text = |t: &str| Jv::Obj(vec![("text".to_string(), Jv::s(t))]);
    let mut notes: Vec<Jv> = (open.iter().take(MAX_NOT_JUDGED))
        .map(|(rule, n)| {
            let id = Jv::s(&format!("policy-{rule}"));
            let what = n.at.as_ref().map_or("The rule", |(routine, _)| routine);
            let mut note = vec![
                (
                    "associatedRule".to_string(),
                    Jv::Obj(vec![("id".to_string(), id)]),
                ),
                ("level".to_string(), Jv::s("warning")),
                (
                    "message".to_string(),
                    text(&format!("{what} could not be judged: {}", n.reason)),
                ),
            ];
            if let Some((_, location)) = &n.at {
                note.push(("locations".to_string(), sarif_locations(location)));
            }
            Jv::Obj(note)
        })
        .collect();
    if open.len() > MAX_NOT_JUDGED {
        let more = format!(
            "{} more could not be judged ({} in all).",
            open.len() - MAX_NOT_JUDGED,
            open.len()
        );
        notes.push(Jv::Obj(vec![
            ("level".to_string(), Jv::s("warning")),
            ("message".to_string(), text(&more)),
        ]));
    }
    for (rule, note) in unknown {
        let id = Jv::s(&format!("policy-{rule}"));
        notes.push(Jv::Obj(vec![
            (
                "associatedRule".to_string(),
                Jv::Obj(vec![("id".to_string(), id)]),
            ),
            ("level".to_string(), Jv::s("warning")),
            ("message".to_string(), text(note)),
        ]));
    }
    Jv::Arr(vec![Jv::Obj(vec![
        ("executionSuccessful".to_string(), Jv::Bool(true)),
        ("toolExecutionNotifications".to_string(), Jv::Arr(notes)),
    ])])
}

/// SARIF severity → level (al-sem ternary): info/low → note, medium → warning, else error.
fn sarif_level(severity: &str) -> &'static str {
    match severity {
        "info" | "low" => "note",
        "medium" => "warning",
        _ => "error",
    }
}

/// `formatPolicy(result, { format: "sarif", … })`. Reuses the gate SARIF shape.
pub fn format_policy_sarif(result: &PolicyRunResult, driver_version: &str) -> String {
    let rules = Jv::Arr(
        result
            .rule_summaries
            .iter()
            .map(|s| {
                Jv::Obj(vec![
                    ("id".to_string(), Jv::s(&format!("policy-{}", s.rule_id))),
                    ("name".to_string(), Jv::s(&s.rule_id)),
                ])
            })
            .collect(),
    );

    let results = Jv::Arr(
        result
            .findings
            .iter()
            .map(|f| {
                let mut pairs: Vec<(String, Jv)> = vec![
                    ("ruleId".to_string(), Jv::s(&f.detector)),
                    (
                        "message".to_string(),
                        Jv::Obj(vec![("text".to_string(), Jv::s(&f.root_cause))]),
                    ),
                    ("level".to_string(), Jv::s(sarif_level(&f.severity))),
                    (
                        "locations".to_string(),
                        sarif_locations(&f.primary_location),
                    ),
                ];
                // fingerprints: skip-if-none.
                if let Some(fp) = &f.fingerprint {
                    pairs.push((
                        "fingerprints".to_string(),
                        Jv::Obj(vec![(
                            crate::engine::l5::fingerprint::FINGERPRINT_SCHEME.to_string(),
                            Jv::s(fp),
                        )]),
                    ));
                }
                Jv::Obj(pairs)
            })
            .collect(),
    );

    let mut run = vec![
        (
            "tool".to_string(),
            Jv::Obj(vec![(
                "driver".to_string(),
                Jv::Obj(vec![
                    ("name".to_string(), Jv::s("al-sem")),
                    ("version".to_string(), Jv::s(driver_version)),
                    ("rules".to_string(), rules),
                ]),
            )]),
        ),
        ("results".to_string(), results),
    ];
    let open = not_judged(result);
    let unknown: Vec<(&str, String)> = (result.rule_summaries.iter())
        .flat_map(|s| {
            let not_checked = (s.not_checked()).then(|| "The rule was not checked.".to_string());
            (not_checked
                .into_iter()
                .chain(s.unknown.notes.iter().cloned()))
            .map(|note| (s.rule_id.as_str(), note))
        })
        .collect();
    if !open.is_empty() || !unknown.is_empty() {
        run.push((
            "invocations".to_string(),
            sarif_invocations(&open, &unknown),
        ));
    }
    let envelope = Jv::Obj(vec![
        (
            "$schema".to_string(),
            Jv::s("https://json.schemastore.org/sarif-2.1.0.json"),
        ),
        ("version".to_string(), Jv::s("2.1.0")),
        ("runs".to_string(), Jv::Arr(vec![Jv::Obj(run)])),
    ]);
    serialize_jv(&envelope)
}

/// `formatPolicy(result, { format: "human", … })`. Literal TAB-indented.
pub fn format_policy_human(result: &PolicyRunResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("Policy check — {}", result.policy_source));
    lines.push(String::new());
    lines.push("Rule summaries:".to_string());
    for s in &result.rule_summaries {
        let possible = match s.routines_matched_possible {
            0 => String::new(),
            n if n == s.routines_matched => " (all only possible)".to_string(),
            n => format!(" ({n} only possible)"),
        };
        lines.push(if s.not_checked() {
            format!("\t{}: not checked", s.rule_id)
        } else {
            format!(
                "\t{}: evaluated={} matched={}{possible} passed={} skipped(coverage)={} skipped(unknown)={} findings={}",
                s.rule_id,
                s.routines_evaluated,
                s.routines_matched,
                s.routines_passed,
                s.routines_skipped_coverage,
                s.routines_skipped_unknown,
                s.findings_emitted
            )
        });
        lines.extend(notes_of(s).iter().map(|n| format!("\t\t{n}")));
    }
    lines.push(String::new());
    let open = not_judged(result);
    if result.findings.is_empty() {
        let checked = if result.diagnostics.is_empty() {
            "No policy findings"
        } else {
            "No policy findings in the code that could be checked"
        };
        // Never the all-clear alone while something is open, or a rule was not checked.
        lines.push(if !open.is_empty() {
            format!("{checked}, but not everything could be judged.")
        } else if result.rule_summaries.iter().any(|s| s.not_checked()) {
            format!("{checked}, but not every rule was checked.")
        } else {
            format!("{checked}.")
        });
    } else {
        lines.push(format!("Findings ({}):", result.findings.len()));
        for f in &result.findings {
            let label: &str = if !f.title.is_empty() {
                &f.title
            } else {
                &f.root_cause
            };
            // One that `fail-closed` made of "not judged" says so, with the reason and the place.
            let key = f.root_cause_key.strip_prefix(&*f.detector);
            let not_judged =
                key.is_some_and(|k| k.starts_with("/unknown/") || k.starts_with("/coverage/"));
            let why = if not_judged {
                let at = &f.primary_location;
                let line = shown(at.start_line);
                format!(" ({}:{line}): {}", at.source_unit_id, f.root_cause)
            } else {
                // ENG-809, ENG-1384: one that is only possible says so, and one that only a workflow sends.
                let notes = f
                    .confidence
                    .evidence
                    .iter()
                    .filter_map(|e| e.note.as_deref());
                notes
                    .filter(|n| {
                        [MAY_SEND, MAY_RAISE, SENDS]
                            .iter()
                            .any(|s| n.starts_with(s))
                    })
                    .map(|n| format!(" [{n}]"))
                    .collect()
            };
            lines.push(format!("\t[{}] {} — {label}{why}", f.severity, f.detector));
        }
    }
    if !open.is_empty() {
        lines.push(format!("Not judged ({}):", open.len()));
        for (rule, n) in open.iter().take(MAX_NOT_JUDGED_LINES) {
            let place = n.at.as_ref().map_or_else(String::new, |(routine, at)| {
                let line = shown(at.start_line);
                format!(" — {routine} ({}:{line})", at.source_unit_id)
            });
            lines.push(format!("\tpolicy-{rule}{place}: {}", n.reason));
        }
        if open.len() > MAX_NOT_JUDGED_LINES {
            lines.push(format!(
                "\t... and {} more",
                open.len() - MAX_NOT_JUDGED_LINES
            ));
        }
    }
    for d in &result.diagnostics {
        lines.push(format!("{}: {}", d.severity, d.message));
    }
    format!("{}\n", lines.join("\n"))
}
