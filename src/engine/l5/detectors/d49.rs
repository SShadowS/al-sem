//! D49 — uncommitted write before a window-opening UI call.
//! Port of al-sem `src/detectors/d49-uncommitted-write-before-ui.ts`.
//!
//! Consumes the L4.5 ordering facts, grades each WRITE_PENDING_AT_UI fact via
//! `grade_guarantee`, emits a `high` finding for non-none/suppressed grades.
//! Witness path: write anchor → UI-sink anchor. Sort by `compareStrings(id)`,
//! dedup by id.

use std::collections::HashSet;

use crate::engine::l5::confidence::to_confidence;
use crate::engine::l5::detector_context::DetectorContext;
use crate::engine::l5::detectors::anchor_of;
use crate::engine::l5::finding::{Evidence, EvidenceStep, Finding, FixOption, SourceAnchor};
use crate::engine::l5::fingerprint::FingerprintIndex;
use crate::engine::l5::ordering_facts::{
    OrderingFact, OrderingFacts, grade_guarantee, is_reportable_routine,
    stable_routine_id_for_routine, to_severity,
};
use crate::engine::l5::registry::{DetectorError, DetectorOutput, DetectorStats};
use crate::program::model::workspace::{Model, ModelRoutine};

pub(crate) const DETECTOR: &str = "d49-uncommitted-write-before-ui";

fn to_src(
    contract: Option<&crate::engine::l5::digest::ProjectedEvidence>,
    routine: &ModelRoutine,
) -> Option<SourceAnchor> {
    crate::engine::l5::ordering_facts::to_source_anchor(contract, &routine.id)
}

fn build_d49_finding(
    fp: &FingerprintIndex,
    routine: &ModelRoutine,
    of: &OrderingFacts,
    fact: &OrderingFact,
    sev: &str,
) -> Finding {
    let ui_anchor = to_src(Some(&fact.io_anchor), routine);
    let write_anchor = to_src(fact.write_anchor.as_ref(), routine);

    let ui_label = &fact.io_type;

    let mut evidence_path: Vec<EvidenceStep> = Vec::new();
    if let Some(wa) = &write_anchor {
        evidence_path.push(EvidenceStep {
            routine_id: routine.id.clone(),
            operation_id: None,
            callsite_id: None,
            loop_id: None,
            source_anchor: wa.clone(),
            note: "DB write — transaction now dirty".to_string(),
        });
    }
    evidence_path.push(EvidenceStep {
        routine_id: routine.id.clone(),
        operation_id: None,
        callsite_id: None,
        loop_id: None,
        source_anchor: ui_anchor
            .clone()
            .unwrap_or_else(|| anchor_of(&routine.source_anchor, routine)),
        note: format!("{ui_label} call inside open write transaction (window-opening UI)"),
    });

    let primary_location = ui_anchor
        .clone()
        .unwrap_or_else(|| anchor_of(&routine.source_anchor, routine));

    let title = "Uncommitted write before window-opening UI".to_string();

    let root_cause = format!(
        "{} opens a window-opening UI ({ui_label}) while a database write is still pending \
         (uncommitted). BC's runtime throws \"you cannot open a window after modifying the \
         database\" — the write transaction must be committed or rolled back before opening a \
         window.",
        routine.name
    );

    let fix_options = vec![FixOption {
        description:
            "Add a Commit() call before the window-opening UI call, or restructure the code so \
             the UI interaction happens outside the write transaction. Alternatively, consider \
             whether the write can be deferred until after the user interaction."
                .into(),
        safety: "medium".into(),
    }];

    let mut finding = Finding {
        id: format!("d49/{}/{}", of.routine_id, fact.key),
        root_cause_key: format!("d49/{}", of.routine_id),
        detector: DETECTOR.to_string(),
        title: title.into(),
        root_cause,
        severity: sev.to_string(),
        confidence: to_confidence(&[], "likely"),
        primary_location,
        evidence_path,
        additional_paths: None,
        affected_objects: vec![routine.object_id.as_str().into()],
        affected_tables: Vec::new(),
        fix_options,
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
    finding.fingerprint = Some(fp.fingerprint_of(&finding));
    finding
}

pub fn detect_d49(
    resolved: &Model,
    ctx: &DetectorContext,
) -> Result<DetectorOutput, DetectorError> {
    let ws = &resolved.workspace;
    let fp = &ctx.fingerprint_index;
    let ordering_facts = ctx.get_ordering_facts();

    let mut findings: Vec<Finding> = Vec::new();
    let mut candidates_considered = 0usize;

    for routine in &ws.routines {
        if !is_reportable_routine(routine) {
            continue;
        }
        let Some(of) = ordering_facts.get(&stable_routine_id_for_routine(routine)) else {
            continue;
        };
        candidates_considered += 1;

        for fact in &of.facts {
            if fact.guarantee.label != "WRITE_PENDING_AT_UI" {
                continue;
            }
            let graded = grade_guarantee(&fact.guarantee, &fact.io_type, &fact.io_detail);
            let Some(sev) = to_severity(graded.grade) else {
                continue;
            };
            findings.push(build_d49_finding(fp, routine, of, fact, sev));
        }
    }

    findings.sort_by(|a, b| a.id.cmp(&b.id));
    let mut seen: HashSet<String> = HashSet::new();
    let mut emitted: Vec<Finding> = Vec::new();
    for f in findings {
        if seen.insert(f.id.clone()) {
            emitted.push(f);
        }
    }

    let count = emitted.len();
    Ok(DetectorOutput {
        findings: emitted,
        stats: DetectorStats::new(DETECTOR, candidates_considered, count),
        diagnostics: vec![],
        d1_cohort_index: None,
    })
}

/// ENG-446: a `repeat` loop's body runs before its `until` condition, so the
/// ordering readers must see body sites ordered before the condition's sites.
#[cfg(test)]
mod repeat_until_order_tests {
    use crate::program::body::features::PCFNNode;
    use crate::program::model::workspace::{Model, ModelRoutine};
    use al_syntax::IdentifierFoldExt;

    const TABLE: &str = r#"
table 50100 "D49 Rec"
{
    fields
    {
        field(1; "No."; Integer) { }
        field(2; "Name"; Text[50]) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
"#;

    const SENDER: &str = r#"
codeunit 50000 "D49 Repeat Sender"
{
    procedure CommitInBody()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Get(1);
        Rec.Modify();
        repeat
            Commit();
        until not Confirm('Again?');
    end;

    procedure NoCommit()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Get(1);
        Rec.Modify();
        repeat
            Sleep(10);
        until not Confirm('Again?');
    end;

    procedure PostUntilCommit()
    var
        Client: HttpClient;
        Content: HttpContent;
        Resp: HttpResponseMessage;
    begin
        repeat
            Client.Post('https://example.test/events', Content, Resp);
        until DoCommit();
    end;

    local procedure DoCommit(): Boolean
    begin
        Commit();
        exit(true);
    end;
}
"#;

    fn model() -> Model {
        let files = vec![
            ("src/Rec.Table.al".to_string(), TABLE.to_string()),
            ("src/Sender.Codeunit.al".to_string(), SENDER.to_string()),
        ];
        crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &files,
            "11111111-0000-0000-0000-00000000e446",
        )
    }

    fn routine<'m>(m: &'m Model, name: &str) -> &'m ModelRoutine {
        m.workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("routine {name} in the model"))
    }

    fn find_repeat(n: &PCFNNode) -> Option<&PCFNNode> {
        if n.kind == "repeat" {
            return Some(n);
        }
        let kids = n.children.iter().flatten();
        let elses = n.else_children.iter().flatten();
        let conds = n.condition_leaves.iter().flatten();
        kids.chain(elses).chain(conds).find_map(find_repeat)
    }

    /// Every operation and call-site id in `nodes` and below.
    fn ids_under(nodes: &[PCFNNode], out: &mut Vec<String>) {
        for n in nodes {
            out.extend(n.operation_id.iter().cloned());
            out.extend(n.callsite_id.iter().cloned());
            for sub in [&n.children, &n.else_children, &n.condition_leaves]
                .into_iter()
                .flatten()
            {
                ids_under(sub, out);
            }
        }
    }

    /// Precondition, by site id: the call to `cond_callee` is a condition leaf of
    /// the routine's `repeat`, and the call to `body_callee` is in its body.
    fn assert_repeat_shape(r: &ModelRoutine, body_callee: &str, cond_callee: &str) {
        let tree = r.statement_tree.as_ref().expect("statement tree");
        let rep = find_repeat(tree).expect("a repeat node");
        let (mut cond_ids, mut body_ids) = (Vec::new(), Vec::new());
        ids_under(
            rep.condition_leaves.as_deref().unwrap_or_default(),
            &mut cond_ids,
        );
        ids_under(rep.children.as_deref().unwrap_or_default(), &mut body_ids);
        // `callee` is the method name (`Post` matches `Client.Post`), or the kind of
        // an operation site (`Commit()` is an operation site of kind `commit`).
        let holds = |ids: &[String], callee: &str| {
            r.call_sites.iter().any(|cs| {
                let method = cs.callee_text.rsplit('.').next().unwrap_or_default();
                method.eq_fold_identifier(callee)
                    && (ids.contains(&cs.id) || ids.contains(&cs.operation_id))
            }) || r
                .operation_sites
                .iter()
                .any(|op| op.kind.eq_fold_identifier(callee) && ids.contains(&op.id))
        };
        assert!(
            holds(&cond_ids, cond_callee),
            "{}: {cond_callee} must be an until leaf",
            r.name
        );
        assert!(
            holds(&body_ids, body_callee),
            "{}: {body_callee} must be in the repeat body",
            r.name
        );
    }

    fn d49_findings_for(m: &Model, name: &str) -> usize {
        let d49: Vec<_> = crate::engine::l5::detectors::registered_detectors()
            .into_iter()
            .filter(|d| d.name == super::DETECTOR)
            .collect();
        assert_eq!(d49.len(), 1, "d49 registered once");
        let out = crate::engine::l5::registry::run_detectors(m, &d49);
        out.findings
            .iter()
            .filter(|f| f.detector == super::DETECTOR)
            .filter(|f| f.root_cause.starts_with(&format!("{name} ")))
            .count()
    }

    /// Modify, then `repeat Commit(); until not Confirm(..)`: the commit runs before
    /// the Confirm on every pass, so the write is never pending at the UI.
    #[test]
    fn d49_repeat_commit_in_body_clears_write_before_until_confirm() {
        let m = model();
        assert_repeat_shape(routine(&m, "CommitInBody"), "Commit", "Confirm");
        assert_repeat_shape(routine(&m, "NoCommit"), "Sleep", "Confirm");
        assert_eq!(
            d49_findings_for(&m, "CommitInBody"),
            0,
            "the body's Commit runs before the until's Confirm"
        );
        // Control: the same shape without the commit is reported, so d49 does see
        // a Confirm that sits in an `until`.
        assert_eq!(
            d49_findings_for(&m, "NoCommit"),
            1,
            "write pending at Confirm"
        );
    }

    /// `repeat Post(..); until DoCommit()`: the HTTP call runs before the commit
    /// reached through the `until`, so EXTERNAL_IO_BEFORE_COMMIT holds.
    #[test]
    fn d49_repeat_io_in_body_is_before_commit_in_until() {
        let m = model();
        let r = routine(&m, "PostUntilCommit");
        assert_repeat_shape(r, "Post", "DoCommit");
        let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(&m);
        let sid = crate::engine::l5::ordering_facts::stable_routine_id_for_routine(r);
        let labels: Vec<&str> = facts
            .get(&sid)
            .map(|of| of.facts.iter().map(|f| f.guarantee.label).collect())
            .unwrap_or_default();
        assert!(
            labels.contains(&"EXTERNAL_IO_BEFORE_COMMIT"),
            "expected EXTERNAL_IO_BEFORE_COMMIT, got {labels:?}"
        );
    }
}
