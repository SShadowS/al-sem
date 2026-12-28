//! D70 — hard-coded object id (ENG-718). A primary-app call that names an
//! object by its number instead of by name: `Codeunit.Run(50000)`,
//! `Page.RunModal(21, Rec)`, `StartSession(S, 50000)`, `RecRef.Open(18)`.
//!
//! **Forms** come from the engine's own catalogs, never a detector list:
//! - the object keyword forms `Codeunit|Page|Report|XmlPort|Query.<method>`
//!   that start an object (`dataset::keyword_run_kind`; `X.Run` arrives as a
//!   `PCallee::ObjectRun`, the others as a member call on the keyword);
//! - the background starts (`background::STARTERS`, via `starter_of_site`),
//!   the id at the starter's `codeunit_arg`, kind codeunit;
//! - `RecordRef.Open(N[, ..])` on a variable the routine's scope declares a
//!   `RecordRef`, kind table.
//!
//! The id argument must be an integer literal (its trimmed text parses).
//! Id 0 never fires: `Page.Run(0, Rec)` / `Report.Run(0)` run the platform's
//! default object (`idZero` skip).
//!
//! **Resolution.** The id is looked up among the loaded program's objects OF
//! THE FORM'S KIND (workspace and dependencies). Resolved: the finding names
//! the object (`Codeunit::"Name"`), low, confirmed. Not resolved: "not in the
//! workspace or its dependencies", ALWAYS low, possible: an installed app
//! outside the closure may hold it, so this is never "does not exist".
//!
//! **Overlap.** LinterCop LC0012 reports hard-coded ids in `Codeunit.Run()`;
//! the projection's `overlaps_rule` table tags every d70 finding with it so a
//! user running LinterCop can drop the duplicates.

use std::collections::HashMap;

use al_syntax::IdentifierFoldExt;
use al_syntax::ir::ObjectKind;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, id_list};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::body::features::{PCallSite, PCallee};
use crate::program::model::recref_alias::HolderScope;
use crate::program::model::role::Role;
use crate::program::model::workspace::Model;
use crate::program::resolve::background::starter_of_site;
use crate::program::resolve::dataset::keyword_run_kind;

pub(crate) const DETECTOR: &str = "d70-hard-coded-object-id";

/// The model's object type (folded) and the AL keyword that names an object of
/// that kind in source (`Codeunit::"X"`; a table is `Database::"X"`).
fn kind_names(kind: ObjectKind) -> (&'static str, &'static str) {
    match kind {
        ObjectKind::Codeunit => ("codeunit", "Codeunit"),
        ObjectKind::Page => ("page", "Page"),
        ObjectKind::Report => ("report", "Report"),
        ObjectKind::XmlPort => ("xmlport", "XmlPort"),
        ObjectKind::Query => ("query", "Query"),
        _ => ("table", "Database"),
    }
}

/// One hard-coded-id site: the form (stable lowercase spelling), the object
/// kind its id names, and the argument index holding the id.
struct Site {
    form: String,
    kind: ObjectKind,
    arg: usize,
}

/// The form of call `cs`, read in its routine's `scope`, if it is one D70 reads (module doc).
fn site_of(cs: &PCallSite, scope: HolderScope<'_>) -> Option<Site> {
    if let Some(s) = starter_of_site(cs) {
        return Some(Site {
            form: match s.receiver {
                Some(rcv) => format!("{rcv}.{}", s.method),
                None => s.method.to_string(),
            },
            kind: ObjectKind::Codeunit,
            arg: s.codeunit_arg,
        });
    }
    match &cs.callee {
        // `Codeunit|Page|Report.Run(..)` on the keyword (the walk's object-run upgrade).
        PCallee::ObjectRun { object_kind, .. } => {
            let kind_lc = object_kind.fold_identifier();
            let kind = keyword_run_kind(&kind_lc, "run")?;
            Some(Site {
                form: format!("{kind_lc}.run"),
                kind,
                arg: 0,
            })
        }
        PCallee::Member { receiver, method } => {
            let method_lc = method.fold_identifier();
            // A RecordRef variable's `Open(N)`.
            if method_lc == "open"
                && let Some(h) = scope.text(receiver)
            {
                let ty = scope.variable(h.key).declared_type.trim().fold_identifier();
                let ty = ty.rsplit(" of ").next().unwrap_or(&ty).trim();
                return (ty == "recordref").then(|| Site {
                    form: "recordref.open".to_string(),
                    kind: ObjectKind::Table,
                    arg: 0,
                });
            }
            // The object keyword itself (`Page.RunModal(..)`), never a variable so named,
            // nor a call a declaration takes.
            if !cs.platform_firm() || scope.text(receiver).is_some() {
                return None;
            }
            let receiver_lc = receiver.trim().fold_identifier();
            let kind = keyword_run_kind(&receiver_lc, &method_lc)?;
            Some(Site {
                form: format!("{receiver_lc}.{method_lc}"),
                kind,
                arg: 0,
            })
        }
        _ => None,
    }
}

pub fn detect_d70(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp_index = &ctx.fingerprint_index;

    // (model type folded, number) -> (object id, name), over every loaded object;
    // tables also from the table rows (a symbol-only table). First one wins.
    let mut objects: HashMap<(String, i64), (&str, &str)> = HashMap::new();
    for o in &ws.objects {
        objects
            .entry((o.object_type.fold_identifier(), o.object_number))
            .or_insert((o.id.as_str(), o.name.as_str()));
    }
    for t in &ws.tables {
        objects
            .entry(("table".to_string(), t.table_number))
            .or_insert((t.id.as_str(), t.name.as_str()));
    }

    let unread = !(ctx.event_graph.lost_code.cut_headers(None)).is_empty();
    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates = 0usize;
    let mut skipped_parse_incomplete = 0u64;
    let mut skipped_id_zero = 0u64;

    for routine in &ws.routines {
        if resolved.routine_role(routine) != Role::Primary || !routine.body_available {
            continue;
        }
        if routine.parse_incomplete {
            skipped_parse_incomplete += 1;
            continue;
        }
        let scope = HolderScope::of(routine);
        for cs in &routine.call_sites {
            let Some(site) = site_of(cs, scope) else {
                continue;
            };
            let Some(id) = cs
                .argument_texts
                .get(site.arg)
                .and_then(|t| t.trim().parse::<i64>().ok())
            else {
                continue;
            };
            if id < 0 {
                continue;
            }
            candidates += 1;
            if id == 0 {
                skipped_id_zero += 1;
                continue;
            }
            let (type_lc, keyword) = kind_names(site.kind);
            let target = objects.get(&(type_lc.to_string(), id)).copied();
            let (root_cause, fix, confidence) = match target {
                Some((_, name)) => {
                    let named = format!("{keyword}::\"{}\"", name.replace('"', "\"\""));
                    (
                        format!(
                            "{} uses object id {id} where it could name {named}.",
                            routine.name
                        ),
                        format!("Name the object: replace {id} with {named}."),
                        "confirmed",
                    )
                }
                None => (
                    format!(
                        "{} uses object id {id}: object id {id} is not {} the workspace or its \
                         dependencies.",
                        routine.name,
                        // ENG-1237: an object that is not read may have it.
                        if unread {
                            "among the objects that al-sem read in"
                        } else {
                            "in"
                        }
                    ),
                    format!(
                        "Check the id, and name the object with {keyword}::\"<name>\" so the \
                         compiler checks it."
                    ),
                    "possible",
                ),
            };
            let anchor = anchor_of(&cs.source_anchor, routine);
            let mut affected = vec![routine.object_id.as_str()];
            if let Some((oid, _)) = target {
                affected.push(oid);
            }
            let mut finding = Finding {
                id: format!("d70/{}/{}", routine.id, cs.id),
                root_cause_key: format!("d70/{}/{}/{}", site.form, routine.id, cs.id),
                detector: DETECTOR.to_string(),
                title: "Hard-coded object id".into(),
                root_cause,
                severity: "low".to_string(),
                confidence: to_confidence(&[], confidence),
                primary_location: anchor.clone(),
                evidence_path: vec![EvidenceStep {
                    routine_id: routine.id.clone(),
                    operation_id: None,
                    callsite_id: Some(cs.id.clone()),
                    loop_id: None,
                    source_anchor: anchor,
                    note: format!("{} with object id {id}", cs.callee_text),
                }],
                additional_paths: None,
                affected_objects: id_list(affected),
                affected_tables: Vec::new(),
                fix_options: vec![FixOption {
                    description: fix.into(),
                    safety: "high".into(),
                }],
                provenance: vec![Evidence {
                    source: "tree-sitter",
                    note: None,
                }],
                actionable_anchor: None,
                fingerprint: None,
                event_kind: None,
                cross_extension_subscribers: None,
                cohort_contexts: None,
                loose_subject: None,
            };
            finding.fingerprint = Some(fp_index.fingerprint_of(&finding));
            findings.push(finding);
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let emitted = findings.len();
    let mut stats = DetectorStats::new(DETECTOR, candidates, emitted);
    stats.add_skip("parseIncomplete", skipped_parse_incomplete);
    stats.add_skip("idZero", skipped_id_zero);
    Ok(DetectorOutput::no_diag(findings, stats))
}
