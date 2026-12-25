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
use crate::engine::l5::ui_call::{RequestPage, WindowCall, window_call};
use crate::program::body::features::PCallSite;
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
    sink: SinkCall<'_>,
    sev: &str,
) -> Finding {
    let window = sink.window;
    let ui_anchor = to_src(Some(&fact.io_anchor), routine);
    let write_anchor = to_src(fact.write_anchor.as_ref(), routine);

    let ui_label: &str = fact.io_type.as_str();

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

    // ENG-487, measured on BC 28.4 with no test handler (MEASURED.md round 2): with a
    // write pending BC refuses `Page.RunModal` (H4) and a report run that shows its
    // request page (H6, R1, R4); the test runner does not refuse Message, Confirm,
    // StrMenu or `Page.Run` (H1-H3, H5). The call kind is read off the sink's own
    // call site (`ui_call::window_call`).
    const REFUSED: &str = "the call fails at once with \"An error occurred and the transaction \
                           is stopped.\"";
    let name = &routine.name;
    // A sink held by a called routine: "<root> reaches X (in <callee>)".
    let callee = sink
        .holder
        .filter(|h| h.id != routine.id)
        .map(|h| format!(" (in {})", h.name));
    let (calls, inn) = match &callee {
        None => ("calls", ""),
        Some(inn) => ("reaches", inn.as_str()),
    };
    let runs_a_report = if callee.is_some() {
        format!("reaches a report run{inn}")
    } else {
        "runs a report".to_string()
    };
    let (title, root_cause, fix) = match window {
        // A report run with its request page provably off: master's (c6015bdad)
        // finding, byte for byte. BC runs it (H7, H8), but its triggers run with the
        // write pending (S2) and may reach a refused call; reading that reach is
        // ENG-553. A window sink whose call d49 cannot read (no call site id, or an
        // id the rows of one routine declared twice disagree on) may be such a run,
        // so it keeps master's finding too.
        Some(WindowCall::Report(RequestPage::Off)) | None if ui_label == "UI_WINDOW_OPEN" => (
            "Uncommitted write before window-opening UI",
            format!(
                "{name} opens a window-opening UI ({ui_label}) while a database write is still \
                 pending (uncommitted). BC's runtime throws \"you cannot open a window after \
                 modifying the database\" — the write transaction must be committed or rolled \
                 back before opening a window."
            ),
            "Add a Commit() call before the window-opening UI call, or restructure the code so \
             the UI interaction happens outside the write transaction. Alternatively, consider \
             whether the write can be deferred until after the user interaction."
                .to_string(),
        ),
        Some(WindowCall::PageRunModal) => (
            "Page.RunModal inside an open write transaction",
            format!(
                "{name} {calls} Page.RunModal{inn} ({ui_label}) while a database write is still \
                 pending (uncommitted). BC refuses Page.RunModal while a write transaction is \
                 open: {REFUSED}"
            ),
            "Call Commit() before Page.RunModal, or open the page before the first write."
                .to_string(),
        ),
        Some(WindowCall::Report(rp)) => (
            "Report request page inside an open write transaction",
            if rp == RequestPage::Shown {
                format!(
                    "{name} {runs_a_report} that shows its request page ({ui_label}) while a \
                     database write is still pending (uncommitted). BC refuses to show a \
                     report's request page while a write transaction is open: {REFUSED}, \
                     before any report trigger runs."
                )
            } else {
                format!(
                    "{name} {runs_a_report} that may show its request page ({ui_label}) while a \
                     database write is still pending (uncommitted). BC refuses to show a \
                     report's request page while a write transaction is open: if it shows, \
                     {REFUSED}, before any report trigger runs."
                )
            },
            "Call Commit() before the report run, or run the report without its request page \
             (Report.Run(Id, false), or UseRequestPage(false) right before the variable's one \
             run) when the request page is not needed."
                .to_string(),
        ),
        _ => {
            let x = match (ui_label, window) {
                ("UI_MESSAGE", _) => "Message",
                ("UI_CONFIRM", _) => "Confirm",
                (_, Some(WindowCall::StrMenu)) => "StrMenu",
                (_, Some(WindowCall::PageRun)) => "Page.Run",
                // Unreachable for a window sink: one `window_call` does not read takes
                // the first arm (master's text).
                _ => "the call",
            };
            (
                "Uncommitted write before window-opening UI",
                format!(
                    "{name} {calls} {x}{inn} ({ui_label}) while a database write is still pending \
                     (uncommitted). BC's test runner does not refuse {x} here; an interactive \
                     client is not measured yet (ENG-515). If {x} waits for the user, the \
                     write's locks stay held meanwhile."
                ),
                format!("Call Commit() before {x}, or make the call before the first write."),
            )
        }
    };

    let fix_options = vec![FixOption {
        description: fix.into(),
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

/// The sink's own call, found by its evidence call site id.
#[derive(Clone, Copy, Default)]
struct SinkCall<'m> {
    /// The routine whose body holds the call; `None` when the call site is not in
    /// the model.
    holder: Option<&'m ModelRoutine>,
    /// The window-opening call, for a UI_WINDOW_OPEN sink `window_call` reads.
    window: Option<WindowCall>,
}

fn sink_call<'m>(
    ws: &'m crate::program::model::workspace::ModelEntities,
    fact: &OrderingFact,
) -> SinkCall<'m> {
    let Some(id) = fact.io_callsite_id.as_deref() else {
        return SinkCall::default();
    };
    let window = |r: &ModelRoutine, cs: &PCallSite| {
        (fact.io_type == "UI_WINDOW_OPEN")
            .then(|| window_call(cs, r))
            .flatten()
    };
    // A routine declared in several `#if` arms is several rows with one id (#103),
    // so their call site ids (`{routine_id}/cs{N}`) can name different calls. When
    // they read differently, the sink's call is not known: no window.
    let mut sites = ws.routines.iter().filter_map(|r| {
        let cs = r.call_sites.iter().find(|c| c.id == id)?;
        Some((r, window(r, cs)))
    });
    let Some((holder, first)) = sites.next() else {
        return SinkCall::default();
    };
    SinkCall {
        holder: Some(holder),
        window: first.filter(|w| sites.all(|(_, o)| o == Some(*w))),
    }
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
            // Every graded fact is a finding, as on master; only its wording reads
            // the sink's call (a provably-off report run keeps master's, ENG-553).
            let sink = sink_call(ws, fact);
            findings.push(build_d49_finding(fp, routine, of, fact, sink, sev));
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

    /// ENG-345: the ordering engine reads no implicit error, so no path to one is searched
    /// (searching each place of each one made every detector together cost x1.4).
    #[test]
    fn the_ordering_facts_search_no_path_to_an_implicit_error() {
        let m = model();
        let id = &routine(&m, "PostUntilCommit").stable_routine_id;
        let effects =
            crate::engine::l5::digest::compute_digest_effects_for_ordering_with(&m, |e| e)
                .into_iter()
                .find(|e| e.routine_id == *id)
                .expect("the root's entry")
                .effects;
        let paths = |ty: &str| -> Vec<usize> {
            let of_type = effects.iter().filter(|e| e.effect_type == ty);
            of_type.map(|e| e.via_paths.len()).collect()
        };
        assert_eq!(paths("HTTP"), [1], "`Post` reaches the call");
        assert_eq!(paths("ERROR_IMPLICIT"), [0], "which raises an error too");
    }
}

/// ENG-487: the measured rows (BC 28.4 sidecar, test runner, no handler;
/// `/work/.al-sem/engine-notes/eng487/bc-probe/MEASURED.md` round 2, ENG-188 P17/P22,
/// ENG-165 T18). After an uncommitted write BC refuses `Page.RunModal` (H4, T18) and
/// a report run that shows its request page (H6, P17); one with the request page off
/// runs (H7, H8), but `UseRequestPage(false)` holds for one run only (R1, R4) and
/// `ClearAll` does not reset it (R3). The runner does not refuse Message, Confirm,
/// StrMenu or `Page.Run` (H1-H3, H5).
#[cfg(test)]
mod request_page_tests {
    use crate::engine::l5::finding::Finding;
    use crate::program::body::features::PCallee;
    use crate::program::model::workspace::{Model, ModelRoutine};
    use al_syntax::IdentifierFoldExt;

    const TABLE: &str = r#"
table 50100 "D49 Rec"
{
    fields
    {
        field(1; "No."; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}
"#;

    const REPORT: &str = r#"
report 50110 "D49 Rep"
{
    ProcessingOnly = true;
    dataset
    {
    }
}
"#;

    const PAGE: &str = r#"
page 50120 "D49 Card"
{
    SourceTable = "D49 Rec";
}
"#;

    // sol r1: reports whose OnPreReport calls Page.RunModal, Page.Run, a codeunit
    // run by a variable id, an event whose subscriber calls Page.RunModal, or
    // inserts into a table whose OnAfterInsertEvent subscriber calls it (its own
    // table, so the other rows' inserts stay as they are). Run off, each gives
    // master's finding (reading the report's reach is ENG-553).
    const BATCHES: &str = r#"
report 50111 "D49 Batch"
{
    ProcessingOnly = true;
    dataset
    {
    }

    trigger OnPreReport()
    begin
        Page.RunModal(Page::"D49 Card");
    end;
}

report 50112 "D49 Batch PageRun"
{
    ProcessingOnly = true;
    dataset
    {
    }

    trigger OnPreReport()
    begin
        Page.Run(Page::"D49 Card");
    end;
}

report 50113 "D49 Batch Dynamic"
{
    ProcessingOnly = true;
    dataset
    {
    }

    trigger OnPreReport()
    var
        CodeunitId: Integer;
    begin
        Codeunit.Run(CodeunitId);
    end;
}

report 50114 "D49 Batch Event"
{
    ProcessingOnly = true;
    dataset
    {
    }

    trigger OnPreReport()
    var
        Pub: Codeunit "D49 Pub";
    begin
        Pub.OnBatch();
    end;
}

codeunit 50001 "D49 Pub"
{
    [IntegrationEvent(false, false)]
    procedure OnBatch()
    begin
    end;
}

table 50101 "D49 Log"
{
    fields
    {
        field(1; "No."; Integer) { }
    }
    keys
    {
        key(PK; "No.") { Clustered = true; }
    }
}

report 50115 "D49 Batch TableEvent"
{
    ProcessingOnly = true;
    dataset
    {
    }

    trigger OnPreReport()
    var
        Log: Record "D49 Log";
    begin
        Log.Insert();
    end;
}

codeunit 50003 "D49 Log Sub"
{
    [EventSubscriber(ObjectType::Table, Database::"D49 Log", 'OnAfterInsertEvent', '', false, false)]
    local procedure HandleLogInserted(var Rec: Record "D49 Log"; RunTrigger: Boolean)
    begin
        Page.RunModal(Page::"D49 Card");
    end;
}

codeunit 50002 "D49 Sub"
{
    [EventSubscriber(ObjectType::Codeunit, Codeunit::"D49 Pub", 'OnBatch', '', false, false)]
    local procedure HandleOnBatch()
    begin
        Page.RunModal(Page::"D49 Card");
    end;
}
"#;

    // Every routine writes first (Insert, never committed), then makes its calls.
    const SENDER: &str = r#"
codeunit 50000 "D49 RP Sender"
{
    var
        GlobalR: Report "D49 Rep";

    procedure RunTrue()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.Run(50110, true);
    end;

    procedure RunDefaulted()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.Run(50110);
    end;

    procedure RunModalDefaulted()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.RunModal(50110);
    end;

    procedure VarRun()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.Run();
    end;

    procedure RunModalFalse()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.RunModal(50110, false);
    end;

    procedure RunFalse()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.Run(50110, false);
    end;

    procedure VarOff()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.Run();
    end;

    procedure VarOffConditional(B: Boolean)
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        if B then
            R.UseRequestPage(false);
        R.Run();
    end;

    procedure VarOffThenOn()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.UseRequestPage(true);
        R.Run();
    end;

    procedure VarOffThenCleared()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        Clear(R);
        R.Run();
    end;

    procedure MessageAfter()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Message('x');
    end;

    procedure ConfirmAfter()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        if Confirm('x') then;
    end;

    procedure StrMenuAfter()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        if StrMenu('a,b') = 1 then;
    end;

    procedure PageRunModalAfter()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Page.RunModal(Page::"D49 Card");
    end;

    procedure PageVarRunModalAfter()
    var
        Rec: Record "D49 Rec";
        P: Page "D49 Card";
    begin
        Rec.Insert();
        P.RunModal();
    end;

    procedure PageRunAfter()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Page.Run(Page::"D49 Card");
    end;

    procedure RunWithVar(B: Boolean)
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.Run(50110, B);
    end;

    procedure VarRunTwice()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.Run();
        R.Run();
    end;

    procedure VarRunInLoop()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
        I: Integer;
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        for I := 1 to 2 do
            R.Run();
    end;

    procedure VarGlobal()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        GlobalR.UseRequestPage(false);
        GlobalR.Run();
    end;

    procedure VarRunBeforeSet()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.Run();
        R.UseRequestPage(false);
    end;

    procedure VarAssigned()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
        R2: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R := R2;
        R.Run();
    end;

    procedure VarOffClearAll()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        ClearAll();
        R.Run();
    end;

    procedure VarSavedThenRun(F: Text)
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.SaveAsPdf(F);
        R.Run();
    end;

    procedure OffThenPageRunModal()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.Run(50110, false);
        Page.RunModal(Page::"D49 Card");
    end;

    procedure VarOffThenPageRun()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.Run();
        Page.Run(Page::"D49 Card");
    end;

    procedure VarOffThenPageRunModal()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.Run();
        Page.RunModal(Page::"D49 Card");
    end;

    procedure VarOffThenConfirm()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.Run();
        if Confirm('x') then;
    end;

    procedure VarOffCommitThenPageRunModal()
    var
        Rec: Record "D49 Rec";
        R: Report "D49 Rep";
    begin
        Rec.Insert();
        R.UseRequestPage(false);
        R.Run();
        Commit();
        Page.RunModal(Page::"D49 Card");
    end;

    procedure HelperBoth()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Page.RunModal(Page::"D49 Card");
    end;

    procedure CallsHelperBoth()
    begin
        HelperBoth();
    end;

    procedure OffRunReachesRunModal()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.RunModal(Report::"D49 Batch", false);
    end;

    procedure OffRunReachesPageRun()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.RunModal(Report::"D49 Batch PageRun", false);
    end;

    procedure OffRunReachesDynamic()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.RunModal(Report::"D49 Batch Dynamic", false);
    end;

    procedure OffRunReachesEvent()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.RunModal(Report::"D49 Batch Event", false);
    end;

    procedure OffRunReachesTableEvent()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.RunModal(Report::"D49 Batch TableEvent", false);
    end;

    procedure OffRunInLoop()
    var
        Rec: Record "D49 Rec";
        I: Integer;
    begin
        Rec.Insert();
        for I := 1 to 2 do
            Report.Run(50110, false);
    end;

    procedure TwoOffRuns()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        Report.Run(50110, false);
        Report.Run(50110, false);
    end;

    procedure HelperOff()
    begin
        Report.Run(50110, false);
    end;

    procedure CallsHelperOff()
    var
        Rec: Record "D49 Rec";
    begin
        Rec.Insert();
        HelperOff();
    end;
}
"#;

    fn model() -> Model {
        let files = vec![
            ("src/Rec.Table.al".to_string(), TABLE.to_string()),
            ("src/Rep.Report.al".to_string(), REPORT.to_string()),
            ("src/Card.Page.al".to_string(), PAGE.to_string()),
            ("src/Batches.Report.al".to_string(), BATCHES.to_string()),
            ("src/Sender.Codeunit.al".to_string(), SENDER.to_string()),
        ];
        crate::program::model::program_calls::assemble_and_resolve_inline_program_default(
            &files,
            "11111111-0000-0000-0000-00000000e487",
        )
    }

    fn routine<'m>(m: &'m Model, name: &str) -> &'m ModelRoutine {
        m.workspace
            .routines
            .iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("routine {name} in the model"))
    }

    /// The detector's own grades: a report shows at most `medium` (`cap_severity`).
    fn d49(m: &Model) -> Vec<Finding> {
        use crate::engine::l5::registry::substrate;
        let owned = crate::engine::l5::detector_context::build_detector_context(
            m,
            substrate::ALL | substrate::ORDERING_FACTS,
        );
        super::detect_d49(m, &owned.ctx())
            .expect("d49 runs")
            .findings
    }

    fn for_routine<'f>(fs: &'f [Finding], name: &str) -> Vec<&'f Finding> {
        fs.iter()
            .filter(|f| f.detector == super::DETECTOR)
            .filter(|f| f.root_cause.starts_with(&format!("{name} ")))
            .collect()
    }

    /// Precondition, by hand: the routine's call to `method` has these argument
    /// texts, and (for the UseRequestPage rows) the control context named.
    fn assert_call(r: &ModelRoutine, method: &str, args: &[&str], ctx: Option<&str>) {
        let cs = r
            .call_sites
            .iter()
            .find(|cs| {
                let m = match &cs.callee {
                    PCallee::Member { method, .. } => method.clone(),
                    PCallee::ObjectRun { .. } => "Run".to_string(),
                    PCallee::Bare { name } => name.clone(),
                    PCallee::Unknown => String::new(),
                };
                m.eq_fold_identifier(method) && cs.argument_texts == args
            })
            .unwrap_or_else(|| panic!("{}: a {method}{args:?} call", r.name));
        if let Some(ctx) = ctx {
            assert_eq!(cs.control_context.as_deref(), Some(ctx), "{}", r.name);
        }
    }

    const REFUSED: &str = "\"An error occurred and the transaction is stopped.\"";

    /// The one d49 finding of `name`, high, naming the refusal.
    fn refused<'f>(fs: &'f [Finding], name: &str, ty: &str) -> &'f Finding {
        let got = for_routine(fs, name);
        assert_eq!(got.len(), 1, "{name}: one d49 finding, got {got:#?}");
        let f = got[0];
        assert_eq!(f.severity, "high", "{name}");
        assert!(
            f.root_cause.contains(&format!("({ty})")),
            "{name}: {}",
            f.root_cause
        );
        assert!(f.root_cause.contains(REFUSED), "{name}: {}", f.root_cause);
        assert!(!f.root_cause.contains("locks stay held"), "{name}");
        f
    }

    fn variable_scope(r: &ModelRoutine, name: &str) -> Option<String> {
        r.variables
            .iter()
            .find(|v| v.name.eq_fold_identifier(name))
            .and_then(|v| v.scope.clone())
    }

    fn runs_of<'r>(
        r: &'r ModelRoutine,
        var: &str,
    ) -> Vec<&'r crate::program::body::features::PCallSite> {
        r.call_sites
            .iter()
            .filter(|cs| {
                matches!(&cs.callee, PCallee::Member { receiver, method }
                    if receiver.eq_fold_identifier(var) && method.eq_fold_identifier("Run"))
            })
            .collect()
    }

    #[test]
    fn d49_request_page_shown_or_may_show_is_refused_with_the_measured_error() {
        let m = model();
        assert_call(routine(&m, "RunTrue"), "Run", &["50110", "true"], None);
        assert_call(routine(&m, "RunDefaulted"), "Run", &["50110"], None);
        assert_call(
            routine(&m, "RunModalDefaulted"),
            "RunModal",
            &["50110"],
            None,
        );
        assert_call(routine(&m, "VarRun"), "Run", &[], None);
        assert_call(
            routine(&m, "VarOffConditional"),
            "UseRequestPage",
            &["false"],
            Some("conditional"),
        );
        assert_call(routine(&m, "RunWithVar"), "Run", &["50110", "B"], None);
        let fs = d49(&m);
        // "shows" only for the literal `true` or the argument left out.
        for name in ["RunTrue", "RunDefaulted", "RunModalDefaulted"] {
            let f = refused(&fs, name, "UI_WINDOW_OPEN");
            assert!(
                f.root_cause.contains("that shows its request page"),
                "{name}: {}",
                f.root_cause
            );
        }
        for name in ["VarRun", "RunWithVar"] {
            let f = refused(&fs, name, "UI_WINDOW_OPEN");
            assert!(
                f.root_cause.contains("that may show its request page"),
                "{name}: {}",
                f.root_cause
            );
        }
    }

    /// The variable rule's limits, one row each: a state the rule cannot prove
    /// keeps the run a (may-show) request page.
    #[test]
    fn d49_request_page_variable_rule_keeps_what_it_cannot_prove() {
        let m = model();
        // Preconditions, by hand.
        assert_call(
            routine(&m, "VarOffConditional"),
            "UseRequestPage",
            &["false"],
            Some("conditional"),
        );
        assert_eq!(
            routine(&m, "VarOffThenOn")
                .call_sites
                .iter()
                .filter(|cs| matches!(&cs.callee, PCallee::Member { method, .. }
                    if method.eq_fold_identifier("UseRequestPage")))
                .count(),
            2,
            "VarOffThenOn: two UseRequestPage calls"
        );
        assert_call(routine(&m, "VarOffThenCleared"), "Clear", &["R"], None);
        let twice = runs_of(routine(&m, "VarRunTwice"), "R");
        assert_eq!(twice.len(), 2, "VarRunTwice: two runs of R");
        assert!(
            twice.iter().all(|cs| cs.loop_stack.is_empty()),
            "VarRunTwice: no loop"
        );
        let looped = runs_of(routine(&m, "VarRunInLoop"), "R");
        assert_eq!(looped.len(), 1, "VarRunInLoop: one run of R");
        assert!(
            !looped[0].loop_stack.is_empty(),
            "VarRunInLoop: the run is in a loop"
        );
        assert_eq!(
            variable_scope(routine(&m, "VarGlobal"), "GlobalR").as_deref(),
            Some("global")
        );
        assert_eq!(
            variable_scope(routine(&m, "VarOff"), "R").as_deref(),
            Some("local")
        );
        let before = routine(&m, "VarRunBeforeSet");
        let at = |cs: &crate::program::body::features::PCallSite| {
            (cs.source_anchor.start_line, cs.source_anchor.start_column)
        };
        let set_at = before
            .call_sites
            .iter()
            .find(|cs| {
                matches!(&cs.callee, PCallee::Member { method, .. }
                if method.eq_fold_identifier("UseRequestPage"))
            })
            .map(at)
            .expect("VarRunBeforeSet: a UseRequestPage call");
        assert!(
            at(runs_of(before, "R")[0]) < set_at,
            "VarRunBeforeSet: the run comes first"
        );
        assert_call(routine(&m, "VarSavedThenRun"), "SaveAsPdf", &["F"], None);
        assert!(
            routine(&m, "VarAssigned")
                .var_assignments
                .iter()
                .any(|a| a.lhs_name.eq_fold_identifier("R")),
            "VarAssigned: R is assigned"
        );

        let fs = d49(&m);
        for name in [
            "VarOffConditional",
            "VarOffThenOn",
            "VarOffThenCleared",
            "VarGlobal",
            "VarRunBeforeSet",
            "VarAssigned",
        ] {
            let f = refused(&fs, name, "UI_WINDOW_OPEN");
            assert!(
                f.root_cause.contains("that may show its request page"),
                "{name}"
            );
        }
        // R1: the first run after `UseRequestPage(false)` is off, the second may show
        // its request page. R4: a run in a loop may show it (its second pass). Read at
        // d49's classifier: the ordering engine grades a UI sink after a report run
        // (an earlier pass included) as suppressed (the run is a boundary its
        // refutation does not cross). R1's first, off run gives master's finding (see
        // d49_off_report_run_gives_masters_finding); R4 has none (ENG-516).
        use crate::engine::l5::ui_call::{RequestPage::*, WindowCall::Report};
        assert_eq!(
            run_calls(routine(&m, "VarRunTwice"), "R"),
            [Report(Off), Report(MayShow)],
            "VarRunTwice"
        );
        assert_eq!(
            run_calls(routine(&m, "VarRunInLoop"), "R"),
            [Report(MayShow)],
            "VarRunInLoop"
        );
        // An earlier SaveAsPdf may run the report and use up its one
        // UseRequestPage(false) (REPORT_RUN_METHODS, conservative). Read at the
        // classifier too: the ordering engine suppresses this sink as it does R1's.
        assert_eq!(
            run_calls(routine(&m, "VarSavedThenRun"), "R"),
            [Report(MayShow)],
            "VarSavedThenRun"
        );
    }

    /// d49's reading (`ui_call::window_call`) of each run of `var`, in source order.
    fn run_calls(r: &ModelRoutine, var: &str) -> Vec<crate::engine::l5::ui_call::WindowCall> {
        runs_of(r, var)
            .iter()
            .map(|cs| crate::engine::l5::ui_call::window_call(cs, r).expect("a window call"))
            .collect()
    }

    #[test]
    fn d49_request_page_provably_off_is_read_as_off() {
        let m = model();
        assert_call(
            routine(&m, "RunModalFalse"),
            "RunModal",
            &["50110", "false"],
            None,
        );
        assert_call(routine(&m, "RunFalse"), "Run", &["50110", "false"], None);
        assert_call(
            routine(&m, "VarOff"),
            "UseRequestPage",
            &["false"],
            Some("top-level"),
        );
        // R3: `ClearAll` is no reset the rule reads; the local R stays off (measured).
        assert_call(routine(&m, "VarOffClearAll"), "ClearAll", &[], None);
        // Their findings are master's (d49_off_report_run_gives_masters_finding).
        use crate::engine::l5::ui_call::{RequestPage::Off, WindowCall::Report, window_call};
        for name in ["RunModalFalse", "RunFalse"] {
            let r = routine(&m, name);
            let calls: Vec<_> = r
                .call_sites
                .iter()
                .filter_map(|cs| window_call(cs, r))
                .collect();
            assert_eq!(calls, [Report(Off)], "{name}");
        }
        for name in ["VarOff", "VarOffClearAll"] {
            assert_eq!(run_calls(routine(&m, name), "R"), [Report(Off)], "{name}");
        }
    }

    /// H4, T18: `Page.RunModal`, keyword or `Page` variable, is refused.
    #[test]
    fn d49_page_runmodal_is_refused_with_the_measured_error() {
        let m = model();
        assert_call(routine(&m, "PageVarRunModalAfter"), "RunModal", &[], None);
        let fs = d49(&m);
        for name in ["PageRunModalAfter", "PageVarRunModalAfter"] {
            let f = refused(&fs, name, "UI_WINDOW_OPEN");
            assert!(
                f.root_cause.contains("calls Page.RunModal"),
                "{name}: {}",
                f.root_cause
            );
            assert_eq!(
                &*f.title, "Page.RunModal inside an open write transaction",
                "{name}"
            );
        }
    }

    /// H1-H3, H5: not refused by the runner; the text says only that.
    #[test]
    fn d49_message_confirm_strmenu_page_run_keep_high_with_the_runner_wording() {
        let m = model();
        let fs = d49(&m);
        for (name, ty, x) in [
            ("MessageAfter", "UI_MESSAGE", "Message"),
            ("ConfirmAfter", "UI_CONFIRM", "Confirm"),
            ("StrMenuAfter", "UI_WINDOW_OPEN", "StrMenu"),
            ("PageRunAfter", "UI_WINDOW_OPEN", "Page.Run"),
        ] {
            let got = for_routine(&fs, name);
            assert_eq!(got.len(), 1, "{name}: one d49 finding, got {got:#?}");
            let f = got[0];
            assert_eq!(f.severity, "high", "{name}");
            let want = format!(
                "{name} calls {x} ({ty}) while a database write is still pending (uncommitted). \
                 BC's test runner does not refuse {x} here; an interactive client is not \
                 measured yet (ENG-515). If {x} waits for the user, the write's locks stay \
                 held meanwhile."
            );
            assert_eq!(f.root_cause, want, "{name}");
            assert!(!f.root_cause.contains("transaction is stopped"), "{name}");
            assert_eq!(
                &*f.fix_options[0].description,
                format!("Call Commit() before {x}, or make the call before the first write."),
                "{name}"
            );
        }
    }

    /// Whether the ordering engine grades the routine's LAST window call (in source
    /// order) a reportable WRITE_PENDING_AT_UI sink of its own.
    fn last_window_sink_is_reported(m: &Model, name: &str) -> bool {
        use crate::engine::l5::ordering_facts::{grade_guarantee, to_severity};
        let r = routine(m, name);
        let last = r
            .call_sites
            .iter()
            .filter(|cs| crate::engine::l5::ui_call::window_call(cs, r).is_some())
            .max_by_key(|cs| (cs.source_anchor.start_line, cs.source_anchor.start_column))
            .expect("a window call");
        let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(m);
        facts.get(&r.stable_routine_id).is_some_and(|of| {
            of.facts.iter().any(|f| {
                f.guarantee.label == "WRITE_PENDING_AT_UI"
                    && f.io_callsite_id.as_deref() == Some(last.id.as_str())
                    && to_severity(grade_guarantee(&f.guarantee, &f.io_type, &f.io_detail).grade)
                        .is_some()
            })
        })
    }

    /// After an off run, a later call the engine reports itself keeps the new
    /// wording (the off run's own finding is master's: see
    /// d49_off_report_run_gives_masters_finding). R4: a run in a loop is never
    /// provably off and the engine suppresses its own sink: no finding (ENG-516).
    #[test]
    fn d49_a_later_call_after_an_off_run_keeps_its_own_wording() {
        let m = model();
        let fs = d49(&m);
        // Precondition: the keyword's off run, then Page.RunModal, which the
        // engine reports itself.
        assert_call(
            routine(&m, "OffThenPageRunModal"),
            "Run",
            &["50110", "false"],
            None,
        );
        assert!(last_window_sink_is_reported(&m, "OffThenPageRunModal"));
        let got = for_routine(&fs, "OffThenPageRunModal");
        let modal: Vec<_> = got
            .iter()
            .filter(|f| &*f.title == "Page.RunModal inside an open write transaction")
            .collect();
        assert_eq!(modal.len(), 1, "{got:#?}");
        assert!(
            modal[0]
                .root_cause
                .starts_with("OffThenPageRunModal calls Page.RunModal (UI_WINDOW_OPEN)")
                && modal[0].root_cause.contains(REFUSED),
            "{}",
            modal[0].root_cause
        );
        assert_eq!(for_routine(&fs, "VarRunInLoop").len(), 0);
    }

    /// A sink held by a called routine is named with its holder: "<root> reaches X
    /// (in <callee>)". Built from the root's real fact for the callee's sink; the
    /// ordering engine grades that fact suppressed today (an owning-routine fact),
    /// so this reads the wording d49 gives such a fact once it is reported.
    #[test]
    fn d49_callee_held_sink_names_the_callee() {
        let m = model();
        let root = routine(&m, "CallsHelperBoth");
        let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(&m);
        let of = facts.get(&root.stable_routine_id).expect("ordering facts");
        let fact = of
            .facts
            .iter()
            .find(|f| f.guarantee.label == "WRITE_PENDING_AT_UI")
            .expect("a UI fact");
        // Precondition: the sink's call is held by the callee, not the root.
        let sink = super::sink_call(&m.workspace, fact);
        assert_eq!(sink.holder.map(|h| h.name.as_str()), Some("HelperBoth"));
        assert!(
            root.call_sites
                .iter()
                .all(|cs| crate::engine::l5::ui_call::window_call(cs, root).is_none()),
            "CallsHelperBoth: no window call of its own"
        );
        let fp = crate::engine::l5::fingerprint::FingerprintIndex::build(
            &m.workspace.routines,
            &m.workspace.objects,
        );
        let f = super::build_d49_finding(&fp, root, of, fact, sink, "high");
        assert!(
            f.root_cause.starts_with(
                "CallsHelperBoth reaches Page.RunModal (in HelperBoth) (UI_WINDOW_OPEN)"
            ) && f.root_cause.contains(REFUSED),
            "{}",
            f.root_cause
        );
        // The holder's own finding keeps "calls".
        let fs = d49(&m);
        assert!(
            refused(&fs, "HelperBoth", "UI_WINDOW_OPEN")
                .root_cause
                .starts_with("HelperBoth calls Page.RunModal (UI_WINDOW_OPEN)")
        );
    }

    /// ENG-382: a `Page`/`Report` keyword window site the resolver leaves UNDECIDED
    /// (it may be a user procedure) is not firm, so `window_call` reads no window, as
    /// the cone does, and d49 gives master's finding. Built by hand: the real sites of
    /// PageRunModalAfter (`Page.RunModal`) and RunTrue (`Report.Run(.., true)`),
    /// whose firm reading has the new wording, set `Undecided` by assignment.
    #[test]
    fn d49_undecided_keyword_window_site_gets_masters_finding() {
        use crate::engine::l5::ui_call::{RequestPage, WindowCall, window_call};
        use crate::program::body::features::PlatformBinding;
        let m = model();
        let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(&m);
        let fp = crate::engine::l5::fingerprint::FingerprintIndex::build(
            &m.workspace.routines,
            &m.workspace.objects,
        );
        for (name, firm) in [
            ("PageRunModalAfter", WindowCall::PageRunModal),
            ("RunTrue", WindowCall::Report(RequestPage::Shown)),
        ] {
            let r = routine(&m, name);
            let of = facts.get(&r.stable_routine_id).expect("ordering facts");
            let fact = of
                .facts
                .iter()
                .find(|f| {
                    f.guarantee.label == "WRITE_PENDING_AT_UI" && f.io_type == "UI_WINDOW_OPEN"
                })
                .unwrap_or_else(|| panic!("{name}: a window fact"));
            let id = fact.io_callsite_id.as_deref().expect("a call site id");
            // Precondition: the site is firm and reads as `firm` (the new wording).
            let site = r.call_sites.iter().find(|c| c.id == id).expect("the site");
            assert!(site.platform_firm(), "{name}: firm");
            assert_eq!(window_call(site, r), Some(firm), "{name}");
            let mut ws = m.workspace.clone();
            let row = ws
                .routines
                .iter_mut()
                .find(|x| x.id == r.id)
                .expect("the row");
            let cs = row
                .call_sites
                .iter_mut()
                .find(|c| c.id == id)
                .expect("the site");
            cs.platform = PlatformBinding::Undecided;
            assert!(!cs.platform_firm(), "{name}: undecided is not firm");
            let row = ws.routines.iter().find(|x| x.id == r.id).expect("the row");
            let cs = row
                .call_sites
                .iter()
                .find(|c| c.id == id)
                .expect("the site");
            assert_eq!(window_call(cs, row), None, "{name}: no window");
            let built =
                super::build_d49_finding(&fp, row, of, fact, super::sink_call(&ws, fact), "high");
            assert_eq!(
                built,
                master_d49_finding(&fp, r, of, fact, "high"),
                "{name}"
            );
        }
    }

    /// A window sink whose call site is not in the model may be a provably-off
    /// report run: it keeps master's finding, whole.
    #[test]
    fn d49_window_sink_without_its_call_site_gets_masters_finding() {
        let m = model();
        let r = routine(&m, "PageRunModalAfter");
        let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(&m);
        let of = facts.get(&r.stable_routine_id).expect("ordering facts");
        let mut fact = of
            .facts
            .iter()
            .find(|f| f.guarantee.label == "WRITE_PENDING_AT_UI")
            .expect("a UI fact")
            .clone();
        let fp = crate::engine::l5::fingerprint::FingerprintIndex::build(
            &m.workspace.routines,
            &m.workspace.objects,
        );
        // No id; and an id no workspace routine holds (a dependency-held sink's,
        // by assignment: the inline fixtures load no dependency).
        for id in [None, Some("dependency-app/routine/cs0".to_string())] {
            fact.io_callsite_id = id.clone();
            // Precondition: the call site cannot be found.
            assert!(
                m.workspace
                    .routines
                    .iter()
                    .all(|r| r.call_sites.iter().all(|c| Some(&c.id) != id.as_ref())),
                "{id:?}"
            );
            let sink = super::sink_call(&m.workspace, &fact);
            assert!(sink.holder.is_none() && sink.window.is_none(), "{id:?}");
            let f = super::build_d49_finding(&fp, r, of, &fact, sink, "high");
            assert_eq!(f, master_d49_finding(&fp, r, of, &fact, "high"), "{id:?}");
        }
    }

    /// Master's (c6015bdad) `build_d49_finding`, copied verbatim: the finding
    /// master emits for a graded WRITE_PENDING_AT_UI fact.
    fn master_d49_finding(
        fp: &crate::engine::l5::fingerprint::FingerprintIndex,
        routine: &ModelRoutine,
        of: &crate::engine::l5::ordering_facts::OrderingFacts,
        fact: &crate::engine::l5::ordering_facts::OrderingFact,
        sev: &str,
    ) -> Finding {
        use crate::engine::l5::finding::{Evidence, EvidenceStep, FixOption};
        let ui_anchor = super::to_src(Some(&fact.io_anchor), routine);
        let write_anchor = super::to_src(fact.write_anchor.as_ref(), routine);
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
                .unwrap_or_else(|| super::anchor_of(&routine.source_anchor, routine)),
            note: format!("{ui_label} call inside open write transaction (window-opening UI)"),
        });
        let primary_location = ui_anchor
            .clone()
            .unwrap_or_else(|| super::anchor_of(&routine.source_anchor, routine));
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
            detector: super::DETECTOR.to_string(),
            title: title.into(),
            root_cause,
            severity: sev.to_string(),
            confidence: crate::engine::l5::confidence::to_confidence(&[], "likely"),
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

    /// ENG-487 (orchestrator ruling after sol r1 and Fable): a report run with its
    /// request page provably off gives master's (c6015bdad) finding, the whole
    /// `Finding` (id, fingerprint, location, title, root cause, fix, evidence,
    /// severity). BC runs such a report (H7, H8), but its triggers run with the
    /// write pending (S2) and may reach a refused call; telling those apart is
    /// ENG-553. Rows: the keyword's and the variable's off runs alone, the old
    /// keep-rule rows (a later call after the run, a Commit after it, R1), and
    /// reports whose OnPreReport calls Page.RunModal, Page.Run, a dynamic codeunit
    /// run, an event or a table event; a literal off run in a loop, two in one
    /// routine, and one held by a called routine.
    #[test]
    fn d49_off_report_run_gives_masters_finding() {
        use crate::engine::l5::ordering_facts::{grade_guarantee, to_severity};
        use crate::engine::l5::ui_call::{RequestPage::Off, WindowCall::Report, window_call};
        let m = model();
        let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(&m);
        let fp = crate::engine::l5::fingerprint::FingerprintIndex::build(
            &m.workspace.routines,
            &m.workspace.objects,
        );
        let fs = d49(&m);
        // (row, the routine holding its off runs, how many, whether the ordering
        // engine grades a fact at them reportable). Graded: master's finding, whole.
        // Not graded: no finding with its id, as on master (master emits only
        // graded facts). None: no fact at the run at all.
        let mut wrong: Vec<String> = Vec::new();
        let g = Some(true);
        for (name, holder, count, graded) in [
            ("RunModalFalse", "RunModalFalse", 1, g),
            ("RunFalse", "RunFalse", 1, g),
            ("VarOff", "VarOff", 1, g),
            ("VarOffClearAll", "VarOffClearAll", 1, g),
            ("VarOffThenPageRunModal", "VarOffThenPageRunModal", 1, g),
            ("VarOffThenPageRun", "VarOffThenPageRun", 1, g),
            ("VarOffThenConfirm", "VarOffThenConfirm", 1, g),
            (
                "VarOffCommitThenPageRunModal",
                "VarOffCommitThenPageRunModal",
                1,
                g,
            ),
            ("VarRunTwice", "VarRunTwice", 1, g),
            ("OffThenPageRunModal", "OffThenPageRunModal", 1, g),
            ("OffRunReachesRunModal", "OffRunReachesRunModal", 1, g),
            ("OffRunReachesPageRun", "OffRunReachesPageRun", 1, g),
            ("OffRunReachesDynamic", "OffRunReachesDynamic", 1, g),
            ("OffRunReachesEvent", "OffRunReachesEvent", 1, g),
            ("OffRunReachesTableEvent", "OffRunReachesTableEvent", 1, g),
            ("OffRunInLoop", "OffRunInLoop", 1, None),
            ("TwoOffRuns", "TwoOffRuns", 2, g),
            ("CallsHelperOff", "HelperOff", 1, None),
        ] {
            let r = routine(&m, name);
            let h = routine(&m, holder);
            // Preconditions, by hand: the holder's off runs, each with at least one
            // WRITE_PENDING_AT_UI fact of the row's routine, graded as the row says.
            let runs: Vec<_> = h
                .call_sites
                .iter()
                .filter(|cs| window_call(cs, h) == Some(Report(Off)))
                .collect();
            assert_eq!(runs.len(), count, "{name}: {count} off report run(s)");
            let of = facts.get(&r.stable_routine_id);
            let at_runs: Vec<_> = of
                .into_iter()
                .flat_map(|of| &of.facts)
                .filter(|f| f.guarantee.label == "WRITE_PENDING_AT_UI")
                .filter(|f| {
                    runs.iter()
                        .any(|cs| f.io_callsite_id.as_deref() == Some(&*cs.id))
                })
                .collect();
            let Some(graded) = graded else {
                // No fact at the run: the engine reports no sink there, so neither
                // master nor d49 has a finding for the routine.
                if !at_runs.is_empty() || !for_routine(&fs, name).is_empty() {
                    wrong.push(format!("{name}: facts {} at the run", at_runs.len()));
                }
                continue;
            };
            let Some(of) = of else {
                wrong.push(format!("{name}: no ordering facts"));
                continue;
            };
            if runs.iter().any(|cs| {
                !at_runs
                    .iter()
                    .any(|f| f.io_callsite_id.as_deref() == Some(&*cs.id))
            }) {
                wrong.push(format!("{name}: an off run with no fact"));
                continue;
            }
            let sevs: Vec<_> = at_runs
                .iter()
                .map(|f| to_severity(grade_guarantee(&f.guarantee, &f.io_type, &f.io_detail).grade))
                .collect();
            if sevs.iter().any(Option::is_some) != graded {
                wrong.push(format!("{name}: graded {sevs:?}"));
                continue;
            }
            for (fact, sev) in at_runs.into_iter().zip(sevs) {
                // The builder gives master's finding for every fact at an off run,
                // graded or not (a callee-held run included).
                let built = super::build_d49_finding(
                    &fp,
                    r,
                    of,
                    fact,
                    super::sink_call(&m.workspace, fact),
                    "high",
                );
                if built != master_d49_finding(&fp, r, of, fact, "high") {
                    wrong.push(format!("{name}: built, not master's: {built:#?}"));
                }
                let id = format!("d49/{}/{}", of.routine_id, fact.key);
                let got = fs.iter().find(|f| f.id == id);
                match sev {
                    Some(sev) => {
                        let master = master_d49_finding(&fp, r, of, fact, sev);
                        if got != Some(&master) {
                            wrong.push(format!("{name}: not master's finding: {got:#?}"));
                        }
                    }
                    None if got.is_some() => wrong.push(format!("{name}: a finding: {got:#?}")),
                    None => {}
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// An off run held by a called routine gets master's text with the root's name
    /// (the engine makes no such fact in the inline fixture, CallsHelperOff, so it is
    /// built by hand): RunFalse's real off-run fact, its call site id set to
    /// HelperOff's off run.
    #[test]
    fn d49_callee_held_off_run_gets_masters_finding() {
        use crate::engine::l5::ui_call::{RequestPage::Off, WindowCall::Report, window_call};
        let m = model();
        let r = routine(&m, "RunFalse");
        let helper = routine(&m, "HelperOff");
        let facts = crate::engine::l5::ordering_facts::compute_ordering_facts(&m);
        let of = facts.get(&r.stable_routine_id).expect("ordering facts");
        let mut fact = of
            .facts
            .iter()
            .find(|f| f.guarantee.label == "WRITE_PENDING_AT_UI" && f.io_type == "UI_WINDOW_OPEN")
            .expect("RunFalse's window fact")
            .clone();
        let run = helper
            .call_sites
            .iter()
            .find(|cs| window_call(cs, helper) == Some(Report(Off)))
            .expect("HelperOff's off run");
        fact.io_callsite_id = Some(run.id.clone());
        // Precondition: the sink is held by HelperOff and read as off.
        let sink = super::sink_call(&m.workspace, &fact);
        assert_eq!(sink.holder.map(|h| h.name.as_str()), Some("HelperOff"));
        assert_eq!(sink.window, Some(Report(Off)));
        let fp = crate::engine::l5::fingerprint::FingerprintIndex::build(
            &m.workspace.routines,
            &m.workspace.objects,
        );
        let built = super::build_d49_finding(&fp, r, of, &fact, sink, "high");
        assert_eq!(built, master_d49_finding(&fp, r, of, &fact, "high"));
    }

    /// A routine declared twice (two `#if` arms) is two rows with one id, so a call
    /// site id can name different calls (#103). Built by hand: RunFalse's real off-run
    /// fact, and a row of the same id put first whose call site with that id is a
    /// `Page.RunModal`. The sink's call is not known: master's finding.
    #[test]
    fn d49_ambiguous_sink_call_site_gets_masters_finding() {
        use crate::engine::l5::ordering_facts::compute_ordering_facts;
        let m = model();
        let r = routine(&m, "RunFalse");
        let facts = compute_ordering_facts(&m);
        let of = facts.get(&r.stable_routine_id).expect("ordering facts");
        let fact = of
            .facts
            .iter()
            .find(|f| f.guarantee.label == "WRITE_PENDING_AT_UI" && f.io_type == "UI_WINDOW_OPEN")
            .expect("RunFalse's window fact");
        let id = fact.io_callsite_id.clone().expect("a call site id");
        let modal = routine(&m, "PageRunModalAfter")
            .call_sites
            .iter()
            .find(|cs| {
                crate::engine::l5::ui_call::window_call(cs, routine(&m, "PageRunModalAfter"))
                    == Some(crate::engine::l5::ui_call::WindowCall::PageRunModal)
            })
            .expect("a Page.RunModal call");
        let mut twin = r.clone();
        let mut cs = modal.clone();
        cs.id = id.clone();
        twin.call_sites = vec![cs];
        let mut ws = m.workspace.clone();
        ws.routines.insert(0, twin);
        // Precondition: two rows hold the id, and they read differently.
        let reads: Vec<_> = ws
            .routines
            .iter()
            .filter_map(|row| {
                let cs = row.call_sites.iter().find(|c| c.id == id)?;
                Some(crate::engine::l5::ui_call::window_call(cs, row))
            })
            .collect();
        assert_eq!(reads.len(), 2, "{reads:?}");
        assert_ne!(reads[0], reads[1], "{reads:?}");
        let fp = crate::engine::l5::fingerprint::FingerprintIndex::build(
            &m.workspace.routines,
            &m.workspace.objects,
        );
        let built = super::build_d49_finding(&fp, r, of, fact, super::sink_call(&ws, fact), "high");
        assert_eq!(built, master_d49_finding(&fp, r, of, fact, "high"));
    }
}
